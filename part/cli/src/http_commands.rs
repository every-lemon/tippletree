use std::path::PathBuf;

use tipple_sandbox::WebPolicy;
use tipple_tools::http_client::{
    format_response, is_sensitive_header, parse_param_overrides, resolve_saved_request,
    send_with_policy, SavedRequest, SavedRequestLoader, SavedRequestReport,
};
use tipple_tools::http_mock::{MockRouteTable, MockServer};

use crate::{load_config, HttpAction, HttpArgs, Output};

fn method_of(saved: &SavedRequest) -> String {
    let method = saved.spec.method.trim();
    if method.is_empty() {
        "GET".to_string()
    } else {
        method.to_ascii_uppercase()
    }
}

pub fn format_request_list(report: &SavedRequestReport) -> String {
    if report.requests.is_empty() {
        return "no saved requests (add a TOML file under .tippletree/http-requests/)\n"
            .to_string();
    }
    let mut out = String::new();
    for (name, saved) in &report.requests {
        let description = saved.description.trim();
        if description.is_empty() {
            out.push_str(&format!(
                "{}\t{}\t{}\n",
                name,
                method_of(saved),
                saved.spec.url
            ));
        } else {
            out.push_str(&format!(
                "{}\t{}\t{}\t{}\n",
                name,
                method_of(saved),
                saved.spec.url,
                description
            ));
        }
    }
    out
}

pub fn format_request_show(name: &str, saved: &SavedRequest) -> String {
    let mut out = format!("name: {name}\n");
    out.push_str(&format!("method: {}\n", method_of(saved)));
    out.push_str(&format!("url: {}\n", saved.spec.url));
    if !saved.description.trim().is_empty() {
        out.push_str(&format!("description: {}\n", saved.description.trim()));
    }
    if !saved.params.is_empty() {
        out.push_str("params:\n");
        for (key, value) in &saved.params {
            out.push_str(&format!("  {key}: {value}\n"));
        }
    }
    if !saved.spec.query.is_empty() {
        out.push_str("query:\n");
        for (key, value) in &saved.spec.query {
            out.push_str(&format!("  {key}: {value}\n"));
        }
    }
    if !saved.spec.headers.is_empty() {
        out.push_str("headers:\n");
        for (key, value) in &saved.spec.headers {
            let shown = if is_sensitive_header(key) {
                "***"
            } else {
                value.as_str()
            };
            out.push_str(&format!("  {key}: {shown}\n"));
        }
    }
    if let Some(auth) = &saved.spec.auth {
        out.push_str(&format!("auth: {} ({})\n", auth.kind, auth.secret));
    }
    if let Some(body) = &saved.spec.body {
        out.push_str("body:\n");
        for line in body.lines() {
            out.push_str(&format!("  {line}\n"));
        }
    }
    if let Some(json) = &saved.spec.json {
        out.push_str("json:\n");
        let text = serde_json::to_string_pretty(json).unwrap_or_else(|_| "{}".to_string());
        for line in text.lines() {
            out.push_str(&format!("  {line}\n"));
        }
    }
    if !saved.spec.form.is_empty() {
        out.push_str("form:\n");
        for (key, value) in &saved.spec.form {
            out.push_str(&format!("  {key}: {value}\n"));
        }
    }
    out
}

fn unknown_request_error(report: &SavedRequestReport, name: &str) -> Output {
    if report.requests.is_empty() {
        return Output::error(format!(
            "tipple: http: no saved request named `{}` (add one under .tippletree/http-requests/)",
            name.trim()
        ));
    }
    Output::error(format!(
        "tipple: http: no saved request named `{}` (available: {})",
        name.trim(),
        report.names().join(", ")
    ))
}

pub fn http_command(args: HttpArgs) -> Output {
    let action = args.action.unwrap_or(HttpAction::List);
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let report = SavedRequestLoader::from_env(&cwd).load();
    let warnings = if report.warnings.is_empty() {
        String::new()
    } else {
        format!("{}\n", report.warnings.join("\n"))
    };
    match action {
        HttpAction::List => {
            let mut output = Output::ok(format_request_list(&report));
            output.stderr = warnings;
            output
        }
        HttpAction::Show { name } => match report.get(&name) {
            Some(saved) => {
                let label = report.name_of(&name).unwrap_or_else(|| name.clone());
                let mut output = Output::ok(format_request_show(&label, saved));
                output.stderr = warnings;
                output
            }
            None => unknown_request_error(&report, &name),
        },
        HttpAction::Run {
            name,
            params,
            allow_private,
        } => {
            let overrides = match parse_param_overrides(&params) {
                Ok(values) => values,
                Err(message) => return Output::error(format!("tipple: http: {message}")),
            };
            let spec = match resolve_saved_request(&report, &name, &overrides) {
                Ok(spec) => spec,
                Err(message) => {
                    if report.get(&name).is_none() {
                        return unknown_request_error(&report, &name);
                    }
                    return Output::error(format!("tipple: http: {message}"));
                }
            };
            let config = match load_config() {
                Ok(config) => config,
                Err(output) => return output,
            };
            if tipple_config::offline_mode(&config) {
                return Output::error(
                    "tipple: http: offline mode: network access is disabled".to_string(),
                );
            }
            let policy = WebPolicy::default().allow_private(allow_private);
            if let Err(err) = policy.check_url(&spec.url) {
                return Output::error(format!(
                    "tipple: http: {err} (pass --allow-private to allow local and private hosts)"
                ));
            }
            crate::with_runtime(async move {
                match send_with_policy(&spec, &config, &policy).await {
                    Ok(response) => Output::ok(format_response(&response)),
                    Err(message) => Output::error(format!("tipple: http: {message}")),
                }
            })
        }
        HttpAction::Mock { routes, port } => {
            let text = match std::fs::read_to_string(&routes) {
                Ok(text) => text,
                Err(err) => {
                    return Output::error(format!(
                        "tipple: http: cannot read {}: {err}",
                        routes.display()
                    ))
                }
            };
            let routes = match MockRouteTable::parse(&text) {
                Ok(routes) => routes,
                Err(message) => return Output::error(format!("tipple: http: {message}")),
            };
            let addr = format!("127.0.0.1:{}", port.unwrap_or(0));
            let server = match MockServer::start_on(&addr, routes) {
                Ok(server) => server,
                Err(message) => return Output::error(format!("tipple: http: {message}")),
            };
            eprintln!("tipple: mock server listening on {}", server.base_url());
            loop {
                std::thread::sleep(std::time::Duration::from_secs(3600));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use tipple_tools::http_client::HttpAuth;

    fn saved(method: &str, url: &str) -> SavedRequest {
        SavedRequest {
            description: String::new(),
            params: BTreeMap::new(),
            spec: tipple_tools::http_client::HttpRequestSpec {
                method: method.to_string(),
                url: url.to_string(),
                ..Default::default()
            },
        }
    }

    #[test]
    fn method_defaults_to_get_and_uppercases() {
        assert_eq!(method_of(&saved("", "https://example.test")), "GET");
        assert_eq!(method_of(&saved("post", "https://example.test")), "POST");
    }

    #[test]
    fn list_formats_empty_report_with_hint() {
        let report = SavedRequestReport::default();
        let text = format_request_list(&report);
        assert!(text.contains("no saved requests"));
    }

    #[test]
    fn list_prints_name_method_url_and_optional_description() {
        let mut report = SavedRequestReport::default();
        report.requests.insert(
            "create".to_string(),
            saved("post", "https://api.example.test/items"),
        );
        let mut described = saved("get", "https://api.example.test/items");
        described.description = "  List items  ".to_string();
        report.requests.insert("list".to_string(), described);
        let text = format_request_list(&report);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "create\tPOST\thttps://api.example.test/items");
        assert_eq!(
            lines[1],
            "list\tGET\thttps://api.example.test/items\tList items"
        );
    }

    #[test]
    fn show_renders_metadata_and_redacts_sensitive_headers() {
        let mut request = saved("post", "https://api.example.test/items");
        request.description = "Create an item".to_string();
        request.params.insert("env".to_string(), "prod".to_string());
        request
            .spec
            .query
            .insert("dry_run".to_string(), "1".to_string());
        request
            .spec
            .headers
            .insert("Authorization".to_string(), "Bearer secret".to_string());
        request
            .spec
            .headers
            .insert("Accept".to_string(), "application/json".to_string());
        request.spec.auth = Some(HttpAuth {
            kind: "bearer".to_string(),
            secret: "token-value".to_string(),
            username: None,
            header: None,
        });
        request.spec.body = Some("line one\nline two".to_string());
        request
            .spec
            .form
            .insert("field".to_string(), "value".to_string());
        let text = format_request_show("create", &request);
        assert!(
            text.starts_with("name: create\nmethod: POST\nurl: https://api.example.test/items\n")
        );
        assert!(text.contains("description: Create an item\n"));
        assert!(text.contains("params:\n  env: prod\n"));
        assert!(text.contains("query:\n  dry_run: 1\n"));
        assert!(text.contains("headers:\n"));
        assert!(!text.contains("Bearer secret"));
        assert!(text.contains("  Accept: application/json\n"));
        assert!(text.contains("auth: bearer (token-value)\n"));
        assert!(text.contains("body:\n  line one\n  line two\n"));
        assert!(text.contains("form:\n  field: value\n"));
    }

    #[test]
    fn show_pretty_prints_json_and_skips_empty_sections() {
        let mut request = saved("put", "https://api.example.test/items/1");
        request.spec.json = Some(serde_json::json!({"a": 1}));
        let text = format_request_show("update", &request);
        assert!(!text.contains("description:"));
        assert!(!text.contains("params:"));
        assert!(!text.contains("query:"));
        assert!(!text.contains("headers:"));
        assert!(!text.contains("auth:"));
        assert!(!text.contains("body:"));
        assert!(!text.contains("form:"));
        assert!(text.contains("json:\n  {\n    \"a\": 1\n  }\n"));
    }

    #[test]
    fn unknown_request_error_lists_available_names_or_add_hint() {
        let empty = SavedRequestReport::default();
        let output = unknown_request_error(&empty, " missing ");
        assert_eq!(output.code, 1);
        assert!(output.stderr.contains("no saved request named `missing`"));
        assert!(output.stderr.contains(".tippletree/http-requests/"));

        let mut report = SavedRequestReport::default();
        report
            .requests
            .insert("list".to_string(), saved("get", "https://api.example.test"));
        let output = unknown_request_error(&report, "missing");
        assert_eq!(output.code, 1);
        assert!(output.stderr.contains("(available: list)"));
    }
}
