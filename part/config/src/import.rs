use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{Config, McpServerConfig};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportAction {
    pub kind: String,
    pub action: String,
    pub source: String,
    pub target: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportReport {
    pub applied: bool,
    pub tipple_md: PathBuf,
    pub config_file: PathBuf,
    pub actions: Vec<ImportAction>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportOptions {
    pub root: PathBuf,
    pub tipple_md: PathBuf,
    pub config_file: PathBuf,
    pub apply: bool,
    pub force: bool,
    pub global: bool,
}

fn sorted_files(dir: &Path, accept: &dyn Fn(&str) -> bool) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .map(accept)
                .unwrap_or(false)
        })
        .collect();
    files.sort();
    files
}

fn instruction_sources(options: &ImportOptions) -> Vec<PathBuf> {
    let root = &options.root;
    let mut sources: Vec<PathBuf> = if options.global {
        vec![
            root.join(".claude").join("CLAUDE.md"),
            root.join(".codex").join("AGENTS.md"),
            root.join(".config").join("tippletree").join("AGENTS.md"),
            root.join(".cursorrules"),
        ]
    } else {
        let mut list = vec![
            root.join("CLAUDE.md"),
            root.join("CLAUDE.local.md"),
            root.join(".claude").join("CLAUDE.md"),
            root.join("AGENTS.md"),
            root.join(".cursorrules"),
        ];
        list.extend(sorted_files(&root.join(".cursor").join("rules"), &|name| {
            name.ends_with(".mdc") || name.ends_with(".md")
        }));
        list.push(root.join(".github").join("copilot-instructions.md"));
        list.extend(sorted_files(
            &root.join(".github").join("instructions"),
            &|name| name.ends_with(".md"),
        ));
        list
    };
    sources.retain(|path| path.is_file());
    sources
}

fn codex_config_sources(options: &ImportOptions) -> Vec<PathBuf> {
    let mut sources = vec![options.root.join(".codex").join("config.toml")];
    if !options.global {
        sources.push(options.root.join("codex.toml"));
    }
    sources.retain(|path| path.is_file());
    sources
}

fn source_label(path: &Path, root: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .display()
        .to_string()
}

fn plan_instructions(options: &ImportOptions) -> (Option<String>, Vec<ImportAction>) {
    let sources = instruction_sources(options);
    if sources.is_empty() {
        return (None, Vec::new());
    }
    let existing = fs::read_to_string(&options.tipple_md).unwrap_or_default();
    let existing_trim = existing.trim();
    let header = if options.global {
        "# Global instructions"
    } else {
        "# Project instructions"
    };
    let mut body = if options.force || existing_trim.is_empty() {
        header.to_string()
    } else {
        existing_trim.to_string()
    };
    let mut actions = Vec::new();
    let mut changed = options.force && !existing_trim.is_empty();
    for path in sources {
        let label = source_label(&path, &options.root);
        let content = match fs::read_to_string(&path) {
            Ok(content) => content.trim().to_string(),
            Err(_) => continue,
        };
        if content.is_empty() {
            actions.push(ImportAction {
                kind: "instructions".to_string(),
                action: "skip".to_string(),
                source: label,
                target: options.tipple_md.display().to_string(),
                detail: "empty file".to_string(),
            });
            continue;
        }
        if !options.force && (body.contains(&content) || existing_trim.contains(&content)) {
            actions.push(ImportAction {
                kind: "instructions".to_string(),
                action: "skip".to_string(),
                source: label.clone(),
                target: options.tipple_md.display().to_string(),
                detail: "already present".to_string(),
            });
            continue;
        }
        body.push_str(&format!("\n\n## Imported from {label}\n\n{content}"));
        changed = true;
        actions.push(ImportAction {
            kind: "instructions".to_string(),
            action: if existing_trim.is_empty() {
                "create".to_string()
            } else if options.force {
                "overwrite".to_string()
            } else {
                "append".to_string()
            },
            source: label,
            target: options.tipple_md.display().to_string(),
            detail: format!("{} line(s)", content.lines().count()),
        });
    }
    if !changed {
        return (None, actions);
    }
    let mut rendered = body.trim_end().to_string();
    rendered.push('\n');
    (Some(rendered), actions)
}

fn string_array(value: Option<&toml::Value>) -> Vec<String> {
    value
        .and_then(toml::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(toml::Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn string_map(value: Option<&toml::Value>) -> std::collections::BTreeMap<String, String> {
    value
        .and_then(toml::Value::as_table)
        .map(|table| {
            table
                .iter()
                .filter_map(|(key, value)| {
                    value.as_str().map(|text| (key.clone(), text.to_string()))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn codex_server(name: &str, table: &toml::value::Table) -> Option<McpServerConfig> {
    let mut server = McpServerConfig::default();
    if let Some(command) = table.get("command").and_then(toml::Value::as_str) {
        server.command = command.to_string();
    }
    server.args = string_array(table.get("args"));
    server.env = string_map(table.get("env"));
    if let Some(url) = table.get("url").and_then(toml::Value::as_str) {
        server.url = url.to_string();
        server.transport = "http".to_string();
    }
    server.headers = string_map(table.get("http_headers"));
    if let Some(token_env) = table
        .get("bearer_token_env_var")
        .and_then(toml::Value::as_str)
    {
        if let Ok(token) = std::env::var(token_env) {
            if !token.trim().is_empty() {
                server.bearer_token = Some(token);
            }
        }
    }
    if server.command.is_empty() && server.url.is_empty() {
        let _ = name;
        return None;
    }
    Some(server)
}

fn plan_codex_config(
    options: &ImportOptions,
    config: &mut Config,
    actions: &mut Vec<ImportAction>,
) -> bool {
    let mut changed = false;
    for source in codex_config_sources(options) {
        let label = source_label(&source, &options.root);
        let raw = match fs::read_to_string(&source) {
            Ok(raw) => raw,
            Err(_) => continue,
        };
        let parsed: toml::Value = match toml::from_str(&raw) {
            Ok(value) => value,
            Err(err) => {
                actions.push(ImportAction {
                    kind: "config".to_string(),
                    action: "skip".to_string(),
                    source: label,
                    target: options.config_file.display().to_string(),
                    detail: format!("invalid TOML: {err}"),
                });
                continue;
            }
        };
        let Some(table) = parsed.as_table() else {
            continue;
        };
        for (key, value) in table {
            match key.as_str() {
                "model" => {
                    let Some(model) = value.as_str() else {
                        continue;
                    };
                    if config.general.default_model.is_some() && !options.force {
                        actions.push(ImportAction {
                            kind: "config".to_string(),
                            action: "skip".to_string(),
                            source: label.clone(),
                            target: options.config_file.display().to_string(),
                            detail: "general.default_model already set".to_string(),
                        });
                        continue;
                    }
                    config.general.default_model = Some(model.to_string());
                    changed = true;
                    actions.push(ImportAction {
                        kind: "config".to_string(),
                        action: "set".to_string(),
                        source: label.clone(),
                        target: options.config_file.display().to_string(),
                        detail: format!("general.default_model = {model}"),
                    });
                }
                "model_provider" => {
                    let Some(provider) = value.as_str() else {
                        continue;
                    };
                    let provider = provider.trim().to_ascii_lowercase();
                    if provider.is_empty() {
                        continue;
                    }
                    if config.general.default_provider.is_some() && !options.force {
                        actions.push(ImportAction {
                            kind: "config".to_string(),
                            action: "skip".to_string(),
                            source: label.clone(),
                            target: options.config_file.display().to_string(),
                            detail: "general.default_provider already set".to_string(),
                        });
                        continue;
                    }
                    config.general.default_provider = Some(provider.clone());
                    changed = true;
                    actions.push(ImportAction {
                        kind: "config".to_string(),
                        action: "set".to_string(),
                        source: label.clone(),
                        target: options.config_file.display().to_string(),
                        detail: format!("general.default_provider = {provider}"),
                    });
                }
                "mcp_servers" => {
                    let Some(servers) = value.as_table() else {
                        continue;
                    };
                    for (name, server) in servers {
                        let Some(server_table) = server.as_table() else {
                            continue;
                        };
                        if config.mcp.servers.contains_key(name) && !options.force {
                            actions.push(ImportAction {
                                kind: "config".to_string(),
                                action: "skip".to_string(),
                                source: label.clone(),
                                target: options.config_file.display().to_string(),
                                detail: format!("mcp.{name} already configured"),
                            });
                            continue;
                        }
                        let Some(entry) = codex_server(name, server_table) else {
                            actions.push(ImportAction {
                                kind: "config".to_string(),
                                action: "skip".to_string(),
                                source: label.clone(),
                                target: options.config_file.display().to_string(),
                                detail: format!("mcp.{name} has no command or url"),
                            });
                            continue;
                        };
                        config.mcp.servers.insert(name.clone(), entry);
                        changed = true;
                        actions.push(ImportAction {
                            kind: "config".to_string(),
                            action: "add-server".to_string(),
                            source: label.clone(),
                            target: options.config_file.display().to_string(),
                            detail: format!("mcp.{name}"),
                        });
                    }
                }
                other => actions.push(ImportAction {
                    kind: "config".to_string(),
                    action: "skip".to_string(),
                    source: label.clone(),
                    target: options.config_file.display().to_string(),
                    detail: format!("{other} has no TippleTree equivalent"),
                }),
            }
        }
    }
    changed
}

pub fn import_from(options: &ImportOptions) -> Result<ImportReport, String> {
    let (instructions, mut actions) = plan_instructions(options);
    let path = options.config_file.clone();
    let mut config = crate::load_from(&path).unwrap_or_default();
    let config_changed = plan_codex_config(options, &mut config, &mut actions);
    if options.apply {
        if let Some(content) = instructions {
            if let Some(parent) = options.tipple_md.parent() {
                fs::create_dir_all(parent)
                    .map_err(|err| format!("cannot create {}: {err}", parent.display()))?;
            }
            fs::write(&options.tipple_md, content)
                .map_err(|err| format!("cannot write {}: {err}", options.tipple_md.display()))?;
        }
        if config_changed {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|err| format!("cannot create {}: {err}", parent.display()))?;
            }
            crate::save_to(&config, &path)
                .map_err(|err| format!("cannot write {}: {err}", path.display()))?;
        }
    }
    Ok(ImportReport {
        applied: options.apply,
        tipple_md: options.tipple_md.clone(),
        config_file: path,
        actions,
    })
}

pub fn format_import_report(report: &ImportReport) -> String {
    let mode = if report.applied { "applied" } else { "dry run" };
    let mut out = format!("Import ({mode})\n");
    out.push_str(&format!("  TIPPLE.md: {}\n", report.tipple_md.display()));
    out.push_str(&format!("  config: {}\n", report.config_file.display()));
    if report.actions.is_empty() {
        out.push_str(
            "  no CLAUDE.md, Cursor, AGENTS.md, Codex, or Copilot instruction sources found\n",
        );
        return out;
    }
    for action in &report.actions {
        out.push_str(&format!(
            "  {} [{}] {} ({})\n",
            action.action, action.kind, action.source, action.detail
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static DIRS: AtomicUsize = AtomicUsize::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let id = DIRS.fetch_add(1, Ordering::SeqCst);
            let path = std::env::temp_dir()
                .join(format!("tipple-import-{label}-{}-{id}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn write(path: &Path, content: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, content).unwrap();
    }

    #[test]
    fn project_instructions_merge_into_tipple_md_and_skip_duplicates() {
        let dir = TempDir::new("project");
        let root = dir.path.join("project");
        fs::create_dir_all(&root).unwrap();
        write(&root.join("CLAUDE.md"), "Use pnpm and run tests first.");
        write(&root.join("AGENTS.md"), "Never edit generated files.");
        write(&root.join(".cursorrules"), "Prefer small functions.");
        write(
            &root.join(".cursor").join("rules").join("rust.mdc"),
            "Use rustfmt before committing.",
        );
        write(
            &root.join(".github").join("copilot-instructions.md"),
            "Answer in concise bullet points.",
        );
        let tipple_md = root.join("TIPPLE.md");
        let config_file = dir.path.join("config.toml");
        let dry = ImportOptions {
            root: root.clone(),
            tipple_md: tipple_md.clone(),
            config_file: config_file.clone(),
            apply: false,
            force: false,
            global: false,
        };
        let report = import_from(&dry).unwrap();
        assert!(!report.applied);
        assert!(!tipple_md.exists());
        assert_eq!(report.actions.len(), 5);
        assert!(report
            .actions
            .iter()
            .all(|action| action.action == "create" && action.kind == "instructions"));
        let applied = ImportOptions {
            apply: true,
            ..dry.clone()
        };
        let report = import_from(&applied).unwrap();
        assert!(report.applied);
        let content = fs::read_to_string(&tipple_md).unwrap();
        assert!(content.starts_with("# Project instructions"));
        assert!(content.contains("## Imported from CLAUDE.md"));
        assert!(content.contains("Use pnpm and run tests first."));
        assert!(content.contains("Never edit generated files."));
        assert!(content.contains("Prefer small functions."));
        assert!(content.contains("Use rustfmt before committing."));
        assert!(content.contains("Answer in concise bullet points."));
        assert!(!config_file.exists());
        let report = import_from(&applied).unwrap();
        assert!(report
            .actions
            .iter()
            .all(|action| action.action == "skip" && action.detail == "already present"));
        let content_again = fs::read_to_string(&tipple_md).unwrap();
        assert_eq!(content, content_again);
    }

    #[test]
    fn codex_config_maps_model_and_mcp_servers_into_config() {
        let dir = TempDir::new("codex");
        let root = dir.path.join("project");
        fs::create_dir_all(&root).unwrap();
        write(
            &root.join(".codex").join("config.toml"),
            r#"model = "gpt-5-codex"
model_provider = "openai"
approval_policy = "on-request"

[mcp_servers.docs]
command = "npx"
args = ["-y", "@modelcontextprotocol/server-filesystem", "/tmp"]
env = { TOKEN = "abc" }

[mcp_servers.remote]
url = "https://mcp.example.test/mcp"
"#,
        );
        let tipple_md = root.join("TIPPLE.md");
        let config_file = dir.path.join("config.toml");
        write(
            &config_file,
            "config_version = 1\n\n[general]\ntheme = \"dark\"\n",
        );
        let options = ImportOptions {
            root: root.clone(),
            tipple_md: tipple_md.clone(),
            config_file: config_file.clone(),
            apply: true,
            force: false,
            global: false,
        };
        let report = import_from(&options).unwrap();
        assert!(report.applied);
        assert!(report.actions.iter().any(|action| action.action == "set"
            && action.detail == "general.default_model = gpt-5-codex"));
        assert!(report
            .actions
            .iter()
            .any(|action| action.action == "add-server" && action.detail == "mcp.docs"));
        assert!(report
            .actions
            .iter()
            .any(|action| action.action == "skip" && action.detail.contains("approval_policy")));
        let config = crate::load_from(&config_file).unwrap();
        assert_eq!(config.general.default_model.as_deref(), Some("gpt-5-codex"));
        assert_eq!(config.general.default_provider.as_deref(), Some("openai"));
        assert_eq!(config.general.theme, "dark");
        let docs = config.mcp.servers.get("docs").unwrap();
        assert_eq!(docs.command, "npx");
        assert_eq!(docs.args.len(), 3);
        assert_eq!(docs.env.get("TOKEN").map(String::as_str), Some("abc"));
        let remote = config.mcp.servers.get("remote").unwrap();
        assert_eq!(remote.url, "https://mcp.example.test/mcp");
        assert_eq!(remote.transport, "http");
        let report = import_from(&options).unwrap();
        assert!(report.actions.iter().any(|action| action.action == "skip"
            && action.detail == "general.default_model already set"));
        assert!(report.actions.iter().any(
            |action| action.action == "skip" && action.detail == "mcp.docs already configured"
        ));
    }

    #[test]
    fn format_report_shows_mode_actions_and_empty_message() {
        let report = ImportReport {
            applied: false,
            tipple_md: PathBuf::from("/tmp/TIPPLE.md"),
            config_file: PathBuf::from("/tmp/config.toml"),
            actions: Vec::new(),
        };
        let text = format_import_report(&report);
        assert!(text.contains("Import (dry run)"));
        assert!(text.contains("TIPPLE.md: /tmp/TIPPLE.md"));
        assert!(text.contains("no CLAUDE.md"));
        let report = ImportReport {
            applied: true,
            actions: vec![ImportAction {
                kind: "instructions".to_string(),
                action: "create".to_string(),
                source: "AGENTS.md".to_string(),
                target: "TIPPLE.md".to_string(),
                detail: "1 line(s)".to_string(),
            }],
            ..report
        };
        let text = format_import_report(&report);
        assert!(text.contains("Import (applied)"));
        assert!(text.contains("  create [instructions] AGENTS.md (1 line(s))"));
    }

    #[test]
    fn force_overwrites_existing_instructions_and_skips_empty_sources() {
        let dir = TempDir::new("force");
        let root = dir.path.join("project");
        fs::create_dir_all(&root).unwrap();
        write(&root.join("AGENTS.md"), "Rule from AGENTS.\n");
        write(&root.join("CLAUDE.md"), "   \n");
        let tipple_md = root.join("TIPPLE.md");
        let config_file = dir.path.join("config.toml");
        write(&tipple_md, "old content\n");
        let options = ImportOptions {
            root: root.clone(),
            tipple_md: tipple_md.clone(),
            config_file: config_file.clone(),
            apply: true,
            force: true,
            global: false,
        };
        let report = import_from(&options).unwrap();
        assert!(report.applied);
        assert!(report
            .actions
            .iter()
            .any(|action| action.action == "skip" && action.detail == "empty file"));
        assert!(report
            .actions
            .iter()
            .any(|action| action.action == "overwrite" && action.source == "AGENTS.md"));
        let content = fs::read_to_string(&tipple_md).unwrap();
        assert!(content.starts_with("# Project instructions"));
        assert!(content.contains("Rule from AGENTS."));
        assert!(!content.contains("old content"));
    }

    #[test]
    fn invalid_codex_toml_and_unknown_or_incomplete_servers_are_skipped() {
        let dir = TempDir::new("invalid");
        let root = dir.path.join("project");
        fs::create_dir_all(&root).unwrap();
        let codex = root.join(".codex").join("config.toml");
        write(&codex, "model = [not valid\n");
        let options = ImportOptions {
            root: root.clone(),
            tipple_md: root.join("TIPPLE.md"),
            config_file: dir.path.join("config.toml"),
            apply: false,
            force: false,
            global: false,
        };
        let report = import_from(&options).unwrap();
        assert!(report
            .actions
            .iter()
            .any(|action| action.detail.starts_with("invalid TOML:")));
        write(
            &codex,
            "approval_policy = \"on-request\"\n[mcp_servers.broken]\nargs = [\"x\"]\n",
        );
        let report = import_from(&options).unwrap();
        assert!(report.actions.iter().any(|action| action
            .detail
            .contains("approval_policy has no TippleTree equivalent")));
        assert!(report
            .actions
            .iter()
            .any(|action| action.detail == "mcp.broken has no command or url"));
    }

    #[test]
    fn global_import_reads_home_claude_and_codex_files() {
        let dir = TempDir::new("global");
        let home = dir.path.join("home");
        write(
            &home.join(".claude").join("CLAUDE.md"),
            "Global Claude rule.",
        );
        write(&home.join(".codex").join("config.toml"), "model = \"o3\"\n");
        let tipple_md = home.join(".config").join("tippletree").join("TIPPLE.md");
        let config_file = home.join(".config").join("tippletree").join("config.toml");
        let options = ImportOptions {
            root: home.clone(),
            tipple_md: tipple_md.clone(),
            config_file: config_file.clone(),
            apply: true,
            force: false,
            global: true,
        };
        let report = import_from(&options).unwrap();
        assert!(report.applied);
        let content = fs::read_to_string(&tipple_md).unwrap();
        assert!(content.starts_with("# Global instructions"));
        assert!(content.contains("Global Claude rule."));
        let config = crate::load_from(&config_file).unwrap();
        assert_eq!(config.general.default_model.as_deref(), Some("o3"));
    }
}
