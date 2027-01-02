use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};
use tipple_sandbox::WebPolicy;

use crate::builtins::web_fetch::html_to_text;
use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};
use crate::util::{first_lines, truncate_output};

const DEFAULT_MAX_CHARS: usize = 6_000;
const MAX_MAX_CHARS: usize = 20_000;
const MAX_DOWNLOAD_BYTES: usize = 800_000;
const MAX_PROJECT_FILES: usize = 2_000;
const MAX_PROJECT_FILE_BYTES: u64 = 2 * 1024 * 1024;
const KIND_ORDER: [&str; 9] = [
    "struct", "enum", "trait", "fn", "macro", "type", "constant", "union", "mod",
];

const PRELUDE_PATHS: [(&str, &str); 31] = [
    ("Vec", "vec/struct.Vec.html"),
    ("String", "string/struct.String.html"),
    ("Option", "option/enum.Option.html"),
    ("Result", "result/enum.Result.html"),
    ("Box", "boxed/struct.Box.html"),
    ("Rc", "rc/struct.Rc.html"),
    ("Arc", "sync/struct.Arc.html"),
    ("HashMap", "collections/struct.HashMap.html"),
    ("HashSet", "collections/struct.HashSet.html"),
    ("BTreeMap", "collections/struct.BTreeMap.html"),
    ("BTreeSet", "collections/struct.BTreeSet.html"),
    ("VecDeque", "collections/struct.VecDeque.html"),
    ("Iterator", "iter/trait.Iterator.html"),
    ("IntoIterator", "iter/trait.IntoIterator.html"),
    ("Display", "fmt/trait.Display.html"),
    ("Debug", "fmt/trait.Debug.html"),
    ("Clone", "clone/trait.Clone.html"),
    ("Copy", "marker/trait.Copy.html"),
    ("Default", "default/trait.Default.html"),
    ("Send", "marker/trait.Send.html"),
    ("Sync", "marker/trait.Sync.html"),
    ("Path", "path/struct.Path.html"),
    ("PathBuf", "path/struct.PathBuf.html"),
    ("File", "fs/struct.File.html"),
    ("Read", "io/trait.Read.html"),
    ("Write", "io/trait.Write.html"),
    ("Duration", "time/struct.Duration.html"),
    ("Instant", "time/struct.Instant.html"),
    ("Mutex", "sync/struct.Mutex.html"),
    ("RwLock", "sync/struct.RwLock.html"),
    ("Command", "process/struct.Command.html"),
];

pub struct DocsLookupTool;

fn extract_tag(html: &str, tag: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let open = format!("<{tag}");
    let start = lower.find(&open)?;
    let body_start = lower.get(start..)?.find('>')? + start + 1;
    let close = format!("</{tag}>");
    let end = lower.get(body_start..)?.find(&close)? + body_start;
    html.get(body_start..end).map(str::to_string)
}

fn extract_title(html: &str) -> Option<String> {
    extract_tag(html, "title").map(|title| {
        title
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .trim()
            .to_string()
    })
}

fn extract_main_text(html: &str) -> String {
    let body = extract_tag(html, "main")
        .or_else(|| extract_tag(html, "body"))
        .unwrap_or_else(|| html.to_string());
    html_to_text(&body)
}

fn kind_candidates(module_prefix: &str, name: &str, suffix: &str) -> Vec<String> {
    KIND_ORDER
        .iter()
        .map(|kind| {
            if module_prefix.is_empty() {
                format!("{kind}.{name}{suffix}")
            } else {
                format!("{module_prefix}/{kind}.{name}{suffix}")
            }
        })
        .collect()
}

fn std_candidates(query: &str) -> Result<Vec<String>, String> {
    let trimmed = query.trim().trim_start_matches("std::");
    if trimmed.is_empty() {
        return Err("missing item path".to_string());
    }
    if !trimmed.contains("::") {
        if let Some((_, path)) = PRELUDE_PATHS.iter().find(|(name, _)| *name == trimmed) {
            return Ok(vec![format!("https://doc.rust-lang.org/std/{path}")]);
        }
        let lower = trimmed.to_ascii_lowercase();
        if let Some((_, path)) = PRELUDE_PATHS
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(&lower))
        {
            return Ok(vec![format!("https://doc.rust-lang.org/std/{path}")]);
        }
    }
    let segments: Vec<&str> = trimmed
        .split("::")
        .filter(|part| !part.is_empty())
        .collect();
    let Some((name, module_segments)) = segments.split_last() else {
        return Err("missing item path".to_string());
    };
    let module = module_segments.join("/");
    Ok(kind_candidates(&module, name, ".html")
        .into_iter()
        .map(|path| format!("https://doc.rust-lang.org/std/{path}"))
        .collect())
}

fn crate_candidates(krate: &str, item: &str, version: &str) -> Vec<String> {
    let trimmed = item.trim();
    let stripped = trimmed
        .strip_prefix(krate)
        .map(|rest| rest.trim_start_matches("::"))
        .unwrap_or(trimmed);
    let segments: Vec<&str> = stripped
        .split("::")
        .filter(|part| !part.is_empty())
        .collect();
    if segments.is_empty() {
        return vec![format!(
            "https://docs.rs/{krate}/{version}/{krate}/index.html"
        )];
    }
    let Some((name, module_segments)) = segments.split_last() else {
        return Vec::new();
    };
    let module = module_segments.join("/");
    kind_candidates(&module, name, ".html")
        .into_iter()
        .map(|path| format!("https://docs.rs/{krate}/{version}/{krate}/{path}"))
        .collect()
}

fn apply_base(candidates: Vec<String>, base: Option<&str>, default_base: &str) -> Vec<String> {
    match base {
        Some(base) => {
            let base = base.trim_end_matches('/');
            candidates
                .into_iter()
                .map(|url| match url.strip_prefix(default_base) {
                    Some(rest) => format!("{base}{rest}"),
                    None => url,
                })
                .collect()
        }
        None => candidates,
    }
}

fn check_policy(ctx: &ToolContext, url: &str) -> Result<(), ToolError> {
    let result = match &ctx.sandbox {
        Some(sandbox) => sandbox.check_url(url),
        None => WebPolicy::default().check_url(url),
    };
    result.map_err(|err| ToolError::Denied(err.to_string()))
}

fn describe_error(err: reqwest::Error) -> String {
    let mut message = err.to_string();
    let mut source = std::error::Error::source(&err);
    while let Some(cause) = source {
        let text = cause.to_string();
        if !message.contains(&text) {
            message.push_str(&format!(": {text}"));
        }
        source = cause.source();
    }
    message
}

async fn fetch_doc(ctx: &ToolContext, candidates: &[String]) -> Result<(String, String), String> {
    let policy = ctx
        .sandbox
        .as_ref()
        .map(|sandbox| sandbox.web_policy().clone())
        .unwrap_or_default();
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() >= 4 {
                return attempt.error("too many redirects".to_string());
            }
            if let Err(err) = policy.check_url(attempt.url().as_str()) {
                return attempt.error(err.to_string());
            }
            attempt.follow()
        }))
        .build()
        .map_err(|err| err.to_string())?;
    let mut last_error = String::new();
    for url in candidates {
        if let Err(err) = check_policy(ctx, url) {
            return Err(err.to_string());
        }
        let response = match client
            .get(url)
            .header("user-agent", "tipple/0.0.1")
            .send()
            .await
        {
            Ok(response) => response,
            Err(err) => {
                last_error = format!("{url}: {}", describe_error(err));
                continue;
            }
        };
        let status = response.status();
        if status.as_u16() == 404 || status.as_u16() == 403 {
            last_error = format!("{url}: HTTP {}", status.as_u16());
            continue;
        }
        if !status.is_success() {
            last_error = format!("{url}: HTTP {}", status.as_u16());
            continue;
        }
        let body = match response.text().await {
            Ok(body) => body,
            Err(err) => {
                last_error = format!("{url}: {}", describe_error(err));
                continue;
            }
        };
        if body.len() > MAX_DOWNLOAD_BYTES {
            return Err(format!(
                "{url}: response larger than {MAX_DOWNLOAD_BYTES} bytes"
            ));
        }
        return Ok((url.clone(), body));
    }
    Err(if last_error.is_empty() {
        "no documentation page found".to_string()
    } else {
        format!("no documentation page found (last attempt: {last_error})")
    })
}

fn project_files(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut candidates = vec![
        root.join("README.md"),
        root.join("CHANGELOG.md"),
        root.join("TIPPLE.md"),
    ];
    let docs_root = root.join("docs");
    if docs_root.is_dir() {
        collect_markdown(&docs_root, &mut candidates, 0);
    }
    let tippletree = root.join(".tippletree");
    for sub in ["agents", "commands", "skills"] {
        let dir = tippletree.join(sub);
        if dir.is_dir() {
            collect_markdown(&dir, &mut candidates, 0);
        }
    }
    for path in candidates {
        if files.len() >= MAX_PROJECT_FILES {
            break;
        }
        if path.is_file() {
            files.push(path);
        }
    }
    files
}

fn collect_markdown(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 4 || out.len() >= MAX_PROJECT_FILES {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut children: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .map(|name| !name.to_string_lossy().starts_with('.'))
                .unwrap_or(false)
        })
        .collect();
    children.sort();
    for path in children {
        if path.is_dir() {
            collect_markdown(&path, out, depth + 1);
        } else if path.extension().map(|ext| ext == "md").unwrap_or(false) {
            out.push(path);
        }
    }
}

fn search_project(root: &Path, query: &str, limit: usize) -> Vec<String> {
    let terms: Vec<String> = query
        .split_whitespace()
        .map(|term| term.to_ascii_lowercase())
        .filter(|term| !term.is_empty())
        .collect();
    if terms.is_empty() {
        return Vec::new();
    }
    let mut hits = Vec::new();
    for path in project_files(root) {
        if hits.len() >= limit {
            break;
        }
        let Ok(metadata) = std::fs::metadata(&path) else {
            continue;
        };
        if metadata.len() > MAX_PROJECT_FILE_BYTES {
            continue;
        }
        let Ok(content) = std::fs::read_to_string(&path) else {
            continue;
        };
        let relative = path
            .strip_prefix(root)
            .map(|rel| rel.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|_| path.to_string_lossy().to_string());
        let mut heading = String::new();
        for (index, line) in content.lines().enumerate() {
            if line.starts_with('#') {
                heading = line.trim().to_string();
            }
            let lower = line.to_ascii_lowercase();
            if terms.iter().all(|term| lower.contains(term)) {
                let context = if heading.is_empty() {
                    String::new()
                } else {
                    format!(" ({heading})")
                };
                hits.push(format!(
                    "{relative}:{}{context}\n  {}",
                    index + 1,
                    line.trim()
                ));
                if hits.len() >= limit {
                    break;
                }
            }
        }
    }
    hits
}

async fn lookup_remote(
    ctx: &ToolContext,
    candidates: &[String],
    max_chars: usize,
) -> Result<String, String> {
    let (url, html) = fetch_doc(ctx, candidates).await?;
    let title = extract_title(&html);
    let text = extract_main_text(&html);
    let body = truncate_output(&text, max_chars);
    let mut out = format!("source: {url}\n");
    if let Some(title) = title {
        if !title.is_empty() {
            out.push_str(&format!("title: {title}\n"));
        }
    }
    out.push('\n');
    out.push_str(&body);
    Ok(out)
}

#[async_trait::async_trait]
impl Tool for DocsLookupTool {
    fn name(&self) -> &str {
        "docs_lookup"
    }

    fn description(&self) -> &str {
        "Look up and cite documentation: Rust std items on doc.rust-lang.org, crate items on docs.rs, or sections of the project's own markdown docs"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "description": "Item path (std::collections::HashMap, serde::Serialize) or search words for project docs"
                },
                "source": {
                    "type": "string",
                    "enum": ["auto", "std", "crate", "project"],
                    "description": "Documentation source (auto by default: std:: or known std names go to std, other paths to crate, plain words to project docs)"
                },
                "crate": {"type": "string", "description": "Crate name for source=crate when the query is a bare item"},
                "version": {"type": "string", "description": "Crate documentation version (default latest)"},
                "base_url": {"type": "string", "description": "Override the documentation origin (for example a local rustdoc server or mirror)"},
                "limit": {"type": "integer", "description": "Maximum project documentation matches (default 8, max 25)"},
                "max_chars": {"type": "integer", "description": "Maximum characters of remote documentation to return (default 6000, max 20000)"}
            },
            "required": ["query"]
        })
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let query = input
            .get("query")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|query| !query.is_empty())
            .ok_or_else(|| ToolError::InvalidArgs("missing query".to_string()))?;
        let requested = input
            .get("source")
            .and_then(Value::as_str)
            .unwrap_or("auto");
        let crate_name = input.get("crate").and_then(Value::as_str);
        let version = input
            .get("version")
            .and_then(Value::as_str)
            .unwrap_or("latest");
        let base_url = input.get("base_url").and_then(Value::as_str);
        if let Some(base) = base_url {
            let lower = base.to_ascii_lowercase();
            if !(lower.starts_with("http://") || lower.starts_with("https://")) {
                return Err(ToolError::InvalidArgs(
                    "base_url must start with http:// or https://".to_string(),
                ));
            }
        }
        let limit = input
            .get("limit")
            .and_then(Value::as_u64)
            .map(|value| value as usize)
            .unwrap_or(8)
            .min(25);
        let max_chars = input
            .get("max_chars")
            .and_then(Value::as_u64)
            .map(|value| value as usize)
            .unwrap_or(DEFAULT_MAX_CHARS)
            .min(MAX_MAX_CHARS);
        let source = match requested {
            "auto" => {
                if query.starts_with("std::")
                    || PRELUDE_PATHS.iter().any(|(name, _)| *name == query)
                {
                    "std"
                } else if crate_name.is_some() || query.contains("::") {
                    "crate"
                } else {
                    "project"
                }
            }
            other => other,
        };
        let title = match source {
            "std" => query.to_string(),
            "crate" => crate_name.unwrap_or(query).to_string(),
            "project" => query.to_string(),
            other => {
                return Err(ToolError::InvalidArgs(format!(
                    "unknown source: {other} (use auto, std, crate, or project)"
                )));
            }
        };
        match source {
            "std" => {
                let candidates = apply_base(
                    std_candidates(query).map_err(ToolError::InvalidArgs)?,
                    base_url,
                    "https://doc.rust-lang.org",
                );
                match lookup_remote(ctx, &candidates, max_chars).await {
                    Ok(content) => Ok(ToolOutput {
                        is_error: false,
                        display: ToolDisplay::new(ToolKind::Other, format!("docs std {query}"))
                            .with_preview(first_lines(&content, 6)),
                        content,
                        images: Vec::new(),
                        usage: None,
                        cost_usd: None,
                    }),
                    Err(message) => Ok(ToolOutput::error(
                        ToolKind::Other,
                        format!("docs std {query}"),
                        message,
                    )),
                }
            }
            "crate" => {
                let krate = match crate_name {
                    Some(name) => name.to_string(),
                    None => query.split("::").next().unwrap_or(query).to_string(),
                };
                if krate.is_empty() || krate.contains('/') || krate.contains(' ') {
                    return Err(ToolError::InvalidArgs("invalid crate name".to_string()));
                }
                let candidates = apply_base(
                    crate_candidates(&krate, query, version),
                    base_url,
                    "https://docs.rs",
                );
                match lookup_remote(ctx, &candidates, max_chars).await {
                    Ok(content) => Ok(ToolOutput {
                        is_error: false,
                        display: ToolDisplay::new(ToolKind::Other, format!("docs crate {krate}"))
                            .with_preview(first_lines(&content, 6)),
                        content,
                        images: Vec::new(),
                        usage: None,
                        cost_usd: None,
                    }),
                    Err(message) => Ok(ToolOutput::error(
                        ToolKind::Other,
                        format!("docs crate {krate}"),
                        message,
                    )),
                }
            }
            "project" => {
                let root = match &ctx.sandbox {
                    Some(sandbox) => sandbox.workspace_root().to_path_buf(),
                    None => ctx.cwd.clone(),
                };
                let hits = search_project(&root, &title, limit);
                let content = if hits.is_empty() {
                    format!("no project documentation matched: {title}")
                } else {
                    format!(
                        "project docs: {} match(es) for \"{title}\"\n\n{}",
                        hits.len(),
                        hits.join("\n\n")
                    )
                };
                let content = truncate_output(&content, MAX_MAX_CHARS);
                Ok(ToolOutput {
                    is_error: false,
                    display: ToolDisplay::new(ToolKind::Read, format!("docs project {title}"))
                        .with_preview(first_lines(&content, 8)),
                    content,
                    images: Vec::new(),
                    usage: None,
                    cost_usd: None,
                })
            }
            _ => Err(ToolError::InvalidArgs(format!("unknown source: {source}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "tipple-docs-tool-{label}-{}-{nanos}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn builds_std_candidates_for_paths_and_prelude_names() {
        let map = std_candidates("HashMap").unwrap();
        assert_eq!(
            map,
            vec!["https://doc.rust-lang.org/std/collections/struct.HashMap.html".to_string()]
        );
        let option = std_candidates("std::option::Option").unwrap();
        assert_eq!(
            option[1],
            "https://doc.rust-lang.org/std/option/enum.Option.html"
        );
        assert!(option[0].ends_with("/option/struct.Option.html"));
        let spawn = std_candidates("std::thread::spawn").unwrap();
        assert!(spawn
            .iter()
            .any(|url| url.ends_with("/thread/fn.spawn.html")));
        assert!(std_candidates("").is_err());
    }

    #[test]
    fn builds_crate_candidates_with_and_without_prefix() {
        let bare = crate_candidates("serde", "Serialize", "latest");
        assert!(bare
            .iter()
            .any(|url| url == "https://docs.rs/serde/latest/serde/trait.Serialize.html"));
        let prefixed = crate_candidates("serde", "serde::Serialize", "1.0.200");
        assert!(prefixed
            .iter()
            .any(|url| { url == "https://docs.rs/serde/1.0.200/serde/trait.Serialize.html" }));
        let module = crate_candidates("tokio", "tokio::time::sleep", "latest");
        assert!(module
            .iter()
            .any(|url| url == "https://docs.rs/tokio/latest/tokio/time/fn.sleep.html"));
        let index = crate_candidates("serde", "serde", "latest");
        assert_eq!(
            index,
            vec!["https://docs.rs/serde/latest/serde/index.html".to_string()]
        );
    }

    #[test]
    fn extracts_title_and_main_content() {
        let html = "<html><head><title>HashMap in std::collections</title></head><body><nav>menu</nav><main><h1>HashMap</h1><p>A hash map.</p><pre>pub struct HashMap</pre></main></body></html>";
        assert_eq!(
            extract_title(html).as_deref(),
            Some("HashMap in std::collections")
        );
        let text = extract_main_text(html);
        assert!(text.contains("A hash map."));
        assert!(!text.contains("menu"));
    }

    #[tokio::test]
    async fn searches_project_docs_with_file_citations() {
        let root = temp_dir("project");
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::fs::write(
            root.join("docs/data.md"),
            "# Data tools\n\nRun SQL queries against a database.\n\n## CSV\n\nSummarize columns.\n",
        )
        .unwrap();
        std::fs::write(root.join("README.md"), "# Demo\n\nSee the data tools.\n").unwrap();
        let tool = DocsLookupTool;
        let ctx = ToolContext::new(&root);
        let output = tool
            .execute(
                json!({"query": "summarize columns", "source": "project"}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(!output.is_error);
        assert!(output.content.contains("docs/data.md:7 (## CSV)"));
        let missing = tool
            .execute(
                json!({"query": "unrelated words", "source": "project"}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(missing.content.contains("no project documentation matched"));
    }

    #[tokio::test]
    async fn auto_source_routes_queries() {
        let root = temp_dir("auto");
        std::fs::write(root.join("README.md"), "install guide\n").unwrap();
        let tool = DocsLookupTool;
        let ctx = ToolContext::new(&root);
        let project = tool
            .execute(json!({"query": "install guide"}), &ctx)
            .await
            .unwrap();
        assert!(project.content.contains("README.md:1"));
    }

    #[tokio::test]
    async fn redirect_to_host_outside_the_policy_is_refused() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            if let Ok((mut stream, _)) = listener.accept().await {
                let mut request = [0u8; 1024];
                let _ = stream.read(&mut request).await;
                let response = "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:9/secret\r\nContent-Length: 0\r\n\r\n";
                let _ = stream.write_all(response.as_bytes()).await;
                let _ = stream.flush().await;
            }
        });
        let root = temp_dir("redirect");
        let sandbox = std::sync::Arc::new(
            tipple_sandbox::Sandbox::new(&root).with_web_policy(
                tipple_sandbox::WebPolicy::default()
                    .allow_private(true)
                    .allow_hosts(vec!["localhost".to_string()]),
            ),
        );
        let ctx = ToolContext::new(&root).with_sandbox(sandbox);
        let url = format!("http://localhost:{}/doc", address.port());
        let error = fetch_doc(&ctx, &[url]).await.unwrap_err();
        assert!(error.contains("not in the allowlist"), "{error}");
        server.abort();
        let _ = std::fs::remove_dir_all(&root);
    }
}
