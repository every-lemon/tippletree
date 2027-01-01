use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use tipple_tools::http_client::{format_response, response_json, send, HttpRequestSpec};

use crate::{HttpAction, Output};

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct SavedRequestEntry {
    pub description: String,
    pub params: BTreeMap<String, String>,
    #[serde(flatten)]
    pub spec: HttpRequestSpec,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct SavedRequestFile {
    requests: BTreeMap<String, SavedRequestEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedRequestRecord {
    pub name: String,
    pub source: PathBuf,
    pub entry: SavedRequestEntry,
}

pub fn requests_file_paths(config_dir: &Path, project_root: &Path) -> Vec<PathBuf> {
    vec![
        config_dir.join("requests.toml"),
        project_root.join(".tippletree").join("requests.toml"),
    ]
}

pub fn load_requests(
    config_dir: &Path,
    project_root: &Path,
) -> Result<Vec<SavedRequestRecord>, String> {
    let mut by_name: BTreeMap<String, SavedRequestRecord> = BTreeMap::new();
    for path in requests_file_paths(config_dir, project_root) {
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => return Err(format!("cannot read {}: {err}", path.display())),
        };
        let file: SavedRequestFile = toml::from_str(&text)
            .map_err(|err| format!("cannot parse {}: {err}", path.display()))?;
        for (name, entry) in file.requests {
            by_name.insert(
                name.clone(),
                SavedRequestRecord {
                    name,
                    source: path.clone(),
                    entry,
                },
            );
        }
    }
    Ok(by_name.into_values().collect())
}

fn is_placeholder_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'
}

pub fn substitute(text: &str, values: &BTreeMap<String, String>) -> Result<String, Vec<String>> {
    let mut out = String::new();
    let mut missing: Vec<String> = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '{' {
            out.push(ch);
            continue;
        }
        let mut name = String::new();
        let mut closed = false;
        while let Some(next) = chars.peek().copied() {
            if next == '}' {
                chars.next();
                closed = true;
                break;
            }
            if !is_placeholder_char(next) {
                break;
            }
            name.push(next);
            chars.next();
        }
        if closed && !name.is_empty() {
            match values.get(&name) {
                Some(value) => out.push_str(value),
                None => {
                    if !missing.contains(&name) {
                        missing.push(name);
                    }
                    out.push('{');
                    out.push_str(&name);
                    out.push('}');
                }
            }
        } else {
            out.push('{');
            out.push_str(&name);
        }
    }
    if missing.is_empty() {
        Ok(out)
    } else {
        Err(missing)
    }
}

pub fn resolve_entry(
    record: &SavedRequestRecord,
    overrides: &BTreeMap<String, String>,
) -> Result<HttpRequestSpec, String> {
    let mut values = record.entry.params.clone();
    for (key, value) in overrides {
        values.insert(key.clone(), value.clone());
    }
    let mut spec = record.entry.spec.clone();
    let missing = |names: Vec<String>, field: &str| -> String {
        format!(
            "request `{}` needs {field} parameters: {}",
            record.name,
            names.join(", ")
        )
    };
    spec.url = substitute(&spec.url, &values).map_err(|names| missing(names, "url"))?;
    if let Some(body) = &spec.body {
        spec.body = Some(substitute(body, &values).map_err(|names| missing(names, "body"))?);
    }
    for (key, value) in spec.headers.iter_mut() {
        *value = substitute(value, &values).map_err(|names| missing(names, "header"))?;
        let _ = key;
    }
    for value in spec.query.values_mut() {
        *value = substitute(value, &values).map_err(|names| missing(names, "query"))?;
    }
    for value in spec.form.values_mut() {
        *value = substitute(value, &values).map_err(|names| missing(names, "form"))?;
    }
    Ok(spec)
}

fn format_entry(record: &SavedRequestRecord) -> String {
    let spec = &record.entry.spec;
    let method = if spec.method.trim().is_empty() {
        "GET"
    } else {
        spec.method.as_str()
    };
    let mut out = format!("{} {method} {}\n", record.name, spec.url);
    if !record.entry.description.trim().is_empty() {
        out.push_str(&format!("  {}\n", record.entry.description.trim()));
    }
    for (key, value) in &record.entry.params {
        out.push_str(&format!("  param {key} = {value}\n"));
    }
    out.push_str(&format!("  from {}\n", record.source.display()));
    out
}

pub fn parse_params(raw: &[String]) -> Result<BTreeMap<String, String>, String> {
    let mut params = BTreeMap::new();
    for item in raw {
        let Some((key, value)) = item.split_once('=') else {
            return Err(format!("parameter `{item}` must look like name=value"));
        };
        let key = key.trim();
        if key.is_empty() {
            return Err(format!("parameter `{item}` has an empty name"));
        }
        params.insert(key.to_string(), value.to_string());
    }
    Ok(params)
}

fn find_record<'a>(
    records: &'a [SavedRequestRecord],
    name: &str,
) -> Result<&'a SavedRequestRecord, String> {
    records
        .iter()
        .find(|record| record.name == name)
        .ok_or_else(|| {
            let mut message = format!("no saved request named `{name}`");
            if !records.is_empty() {
                let names: Vec<&str> = records.iter().map(|record| record.name.as_str()).collect();
                message.push_str(&format!(" (saved: {})", names.join(", ")));
            }
            message
        })
}

fn project_root() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

pub async fn http_command(action: HttpAction) -> Output {
    let config_dir = tipple_config::paths().config_dir;
    let records = match load_requests(&config_dir, &project_root()) {
        Ok(records) => records,
        Err(err) => return Output::error(format!("tipple http: {err}")),
    };
    match action {
        HttpAction::List { json } => {
            if json {
                let items: Vec<serde_json::Value> = records
                    .iter()
                    .map(|record| {
                        let method = if record.entry.spec.method.trim().is_empty() {
                            "GET"
                        } else {
                            record.entry.spec.method.as_str()
                        };
                        serde_json::json!({
                            "name": record.name,
                            "method": method,
                            "url": record.entry.spec.url,
                            "description": record.entry.description,
                            "params": record.entry.params,
                            "source": record.source.display().to_string(),
                        })
                    })
                    .collect();
                let body =
                    serde_json::to_string_pretty(&items).unwrap_or_else(|_| "[]".to_string());
                return Output::ok(format!("{body}\n"));
            }
            if records.is_empty() {
                return Output::ok(format!(
                    "no saved requests; add them to {}\n",
                    config_dir.join("requests.toml").display()
                ));
            }
            let mut out = String::new();
            for record in &records {
                out.push_str(&format_entry(record));
            }
            Output::ok(out)
        }
        HttpAction::Show { name, json } => match find_record(&records, &name) {
            Ok(record) => {
                if json {
                    let value = serde_json::json!({
                        "name": record.name,
                        "description": record.entry.description,
                        "params": record.entry.params,
                        "request": record.entry.spec,
                        "source": record.source.display().to_string(),
                    });
                    let body = serde_json::to_string_pretty(&value).unwrap_or_default();
                    return Output::ok(format!("{body}\n"));
                }
                Output::ok(format_entry(record))
            }
            Err(err) => Output::error(format!("tipple http: {err}")),
        },
        HttpAction::Run { name, params, json } => {
            let record = match find_record(&records, &name) {
                Ok(record) => record,
                Err(err) => return Output::error(format!("tipple http: {err}")),
            };
            let overrides = match parse_params(&params) {
                Ok(overrides) => overrides,
                Err(err) => return Output::error(format!("tipple http: {err}")),
            };
            let spec = match resolve_entry(record, &overrides) {
                Ok(spec) => spec,
                Err(err) => return Output::error(format!("tipple http: {err}")),
            };
            let config = match tipple_config::load() {
                Ok(config) => config,
                Err(err) => return Output::error(format!("tipple http: {err}")),
            };
            match send(&spec, &config).await {
                Ok(response) => {
                    if json {
                        let value = response_json(&response);
                        let body = serde_json::to_string_pretty(&value).unwrap_or_default();
                        return Output::ok(format!("{body}\n"));
                    }
                    Output::ok(format!("{}\n", format_response(&response)))
                }
                Err(err) => Output::error(format!("tipple http: {err}")),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_root(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "tipple-http-requests-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn write_file(path: &Path, body: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, body).unwrap();
    }

    #[test]
    fn loads_project_requests_and_overrides_user_ones() {
        let root = temp_root("load");
        let config_dir = root.join("config");
        let project = root.join("project");
        write_file(
            &config_dir.join("requests.toml"),
            "[requests.pulls]\nurl = \"https://api.example.test/pulls\"\nmethod = \"GET\"\ndescription = \"user copy\"\n[requests.pulls.params]\nrepo = \"user/repo\"\n\n[requests.health]\nurl = \"https://api.example.test/health\"\n",
        );
        write_file(
            &project.join(".tippletree").join("requests.toml"),
            "[requests.pulls]\nurl = \"https://api.example.test/repos/{repo}/pulls\"\nmethod = \"GET\"\ndescription = \"project copy\"\n[requests.pulls.params]\nrepo = \"every-lemon/tippletree\"\n",
        );
        let records = load_requests(&config_dir, &project).unwrap();
        let names: Vec<&str> = records.iter().map(|record| record.name.as_str()).collect();
        assert_eq!(names, vec!["health", "pulls"]);
        let pulls = find_record(&records, "pulls").unwrap();
        assert_eq!(pulls.entry.description, "project copy");
        assert_eq!(
            pulls.entry.spec.url,
            "https://api.example.test/repos/{repo}/pulls"
        );
        assert_eq!(
            pulls.entry.params.get("repo").map(String::as_str),
            Some("every-lemon/tippletree")
        );
        assert_eq!(
            pulls.source,
            project.join(".tippletree").join("requests.toml")
        );
        let text = format_entry(pulls);
        assert!(
            text.starts_with("pulls GET https://api.example.test/repos/{repo}/pulls"),
            "{text}"
        );
        assert!(
            text.contains("param repo = every-lemon/tippletree"),
            "{text}"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_malformed_files_and_reports_unknown_names() {
        let root = temp_root("bad");
        let config_dir = root.join("config");
        let project = root.join("project");
        write_file(&config_dir.join("requests.toml"), "[requests.broken\n");
        let err = load_requests(&config_dir, &project).unwrap_err();
        assert!(err.contains("cannot parse"), "{err}");
        fs::remove_file(config_dir.join("requests.toml")).unwrap();
        let records = load_requests(&config_dir, &project).unwrap();
        assert!(records.is_empty());
        let err = find_record(&records, "nope").unwrap_err();
        assert!(err.contains("no saved request named `nope`"), "{err}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn substitutes_parameters_into_urls_headers_and_bodies() {
        let root = temp_root("subst");
        let config_dir = root.join("config");
        let project = root.join("project");
        write_file(
            &config_dir.join("requests.toml"),
            "[requests.create-issue]\nmethod = \"POST\"\nurl = \"https://api.example.test/repos/{repo}/issues\"\nheaders = { Accept = \"application/vnd.github+json\", X-Repo = \"{repo}\" }\nbody = \"{\\\"title\\\": \\\"{title}\\\", \\\"body\\\": \\\"literal {braces} here\\\"}\"\n[requests.create-issue.params]\nrepo = \"every-lemon/tippletree\"\n",
        );
        let records = load_requests(&config_dir, &project).unwrap();
        let record = find_record(&records, "create-issue").unwrap();
        let spec = resolve_entry(record, &BTreeMap::new()).unwrap();
        assert_eq!(
            spec.url,
            "https://api.example.test/repos/every-lemon/tippletree/issues"
        );
        assert_eq!(
            spec.headers.get("X-Repo").map(String::as_str),
            Some("every-lemon/tippletree")
        );
        let body = spec.body.unwrap();
        assert!(body.contains("literal {braces} here"), "{body}");
        let mut overrides = BTreeMap::new();
        overrides.insert("title".to_string(), "Fix login".to_string());
        let spec = resolve_entry(record, &overrides).unwrap();
        assert!(spec.body.unwrap().contains("Fix login"));
        let err = resolve_entry(record, &BTreeMap::new()).unwrap_err();
        assert!(
            err.contains("needs url parameters: title")
                || err.contains("needs body parameters: title"),
            "{err}"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn parses_parameters_and_rejects_bad_shapes() {
        let params = parse_params(&["a=1".to_string(), "b=x=y".to_string()]).unwrap();
        assert_eq!(params.get("a").map(String::as_str), Some("1"));
        assert_eq!(params.get("b").map(String::as_str), Some("x=y"));
        assert!(parse_params(&["nope".to_string()])
            .unwrap_err()
            .contains("name=value"));
        assert!(parse_params(&["=v".to_string()])
            .unwrap_err()
            .contains("empty name"));
        let mut values = BTreeMap::new();
        values.insert("name".to_string(), "world".to_string());
        assert_eq!(substitute("hi {name}!", &values).unwrap(), "hi world!");
        assert_eq!(
            substitute("plain {not-closed", &values).unwrap(),
            "plain {not-closed"
        );
        assert_eq!(substitute("open {a b}", &values).unwrap(), "open {a b}");
    }
}
