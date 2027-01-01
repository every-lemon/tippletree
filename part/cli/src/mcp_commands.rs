use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::time::Duration;

use tipple_config::{Config, McpServerConfig};
use tipple_tools::{McpClient, McpError};

use crate::{load_config, McpAction, McpArgs, Output};

pub fn format_mcp_servers(config: &Config) -> String {
    if config.mcp.servers.is_empty() {
        return "no MCP servers configured\n".to_string();
    }
    let mut out = String::new();
    for (name, server) in &config.mcp.servers {
        let status = if server.enabled {
            "enabled"
        } else {
            "disabled"
        };
        let transport = if server.is_http() { "http" } else { "stdio" };
        let endpoint = if server.is_http() {
            server.url.clone()
        } else if server.command.trim().is_empty() {
            "(no command)".to_string()
        } else {
            let mut parts = vec![server.command.clone()];
            parts.extend(server.args.iter().cloned());
            parts.join(" ")
        };
        let timeout = server
            .timeout_ms
            .map(|ms| format!(" timeout={ms}ms"))
            .unwrap_or_default();
        let _ = writeln!(out, "{name}  {status}  {transport}  {endpoint}{timeout}");
    }
    out
}

fn parse_pairs(items: &[String], kind: &str) -> Result<BTreeMap<String, String>, String> {
    let mut map = BTreeMap::new();
    for item in items {
        let Some((key, value)) = item.split_once('=') else {
            return Err(format!("{kind}: expected KEY=VALUE, got `{item}`"));
        };
        let key = key.trim();
        if key.is_empty() {
            return Err(format!("{kind}: key cannot be empty in `{item}`"));
        }
        map.insert(key.to_string(), value.to_string());
    }
    Ok(map)
}

fn validate_name(name: &str) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("server name cannot be empty".to_string());
    }
    if name == "servers" {
        return Err("server name `servers` is reserved".to_string());
    }
    if !name
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
    {
        return Err(format!(
            "invalid server name `{name}`: use letters, digits, `-`, or `_`"
        ));
    }
    Ok(())
}

pub fn add_mcp_server(
    config: &mut Config,
    name: &str,
    command: Vec<String>,
    env: Vec<String>,
    url: Option<String>,
    headers: Vec<String>,
) -> Result<String, String> {
    let name = name.trim();
    validate_name(name)?;
    if config.mcp.servers.contains_key(name) {
        return Err(format!(
            "MCP server `{name}` already exists (remove it first with `tipple mcp remove {name}`)"
        ));
    }
    let url = url
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    if url.is_some() && !command.is_empty() {
        return Err("use either --url or -- <command>, not both".to_string());
    }
    if url.is_none() && command.is_empty() {
        return Err("provide a command after `--` or a --url".to_string());
    }
    let env = parse_pairs(&env, "env")?;
    let headers = parse_pairs(&headers, "header")?;
    let (command, args, transport, url) = if let Some(url) = url {
        (String::new(), Vec::new(), "http".to_string(), url)
    } else {
        let mut iter = command.into_iter();
        let command = iter.next().unwrap_or_default();
        (
            command,
            iter.collect::<Vec<_>>(),
            "stdio".to_string(),
            String::new(),
        )
    };
    config.mcp.servers.insert(
        name.to_string(),
        McpServerConfig {
            command,
            args,
            env,
            enabled: true,
            transport,
            url,
            headers,
            bearer_token: None,
            timeout_ms: None,
        },
    );
    let detail = if config.mcp.servers[name].is_http() {
        "http".to_string()
    } else {
        "stdio".to_string()
    };
    Ok(format!("added MCP server {name} ({detail})"))
}

pub fn remove_mcp_server(config: &mut Config, name: &str) -> Result<String, String> {
    let name = name.trim();
    if config.mcp.servers.remove(name).is_some() {
        Ok(format!("removed MCP server {name}"))
    } else {
        Err(format!("no MCP server named `{name}`"))
    }
}

fn mcp_error_output(name: &str, error: &McpError) -> Output {
    let text = format!("MCP server {name}: {error}");
    let friendly = tipple_tui::errors::classify_error(&text, Some("mcp"));
    Output {
        stdout: String::new(),
        stderr: format!("tipple mcp: {}\n", friendly.one_line()),
        code: friendly.class.exit_code().max(1),
    }
}

async fn test_mcp_server(name: &str, config: &Config) -> Output {
    let name = name.trim();
    let Some(server) = config.mcp.servers.get(name) else {
        return Output::error(format!("tipple mcp: no MCP server named `{name}`"));
    };
    let timeout = server
        .timeout_ms
        .map(Duration::from_millis)
        .unwrap_or_else(|| Duration::from_secs(10));
    let client = match McpClient::connect(name, server, timeout).await {
        Ok(client) => client,
        Err(error) => return mcp_error_output(name, &error),
    };
    let tools = match client.list_tools().await {
        Ok(tools) => tools,
        Err(error) => {
            client.shutdown().await;
            return mcp_error_output(name, &error);
        }
    };
    let mut out = format!(
        "MCP server {name} connected: {} tool{}\n",
        tools.len(),
        if tools.len() == 1 { "" } else { "s" }
    );
    for tool in &tools {
        let _ = writeln!(out, "  mcp__{name}__{} - {}", tool.name, tool.description);
    }
    client.shutdown().await;
    Output::ok(out)
}

pub async fn mcp_command(args: McpArgs) -> Output {
    let action = args.action.unwrap_or(McpAction::List);
    match action {
        McpAction::List => match load_config() {
            Ok(config) => Output::ok(format_mcp_servers(&config)),
            Err(output) => output,
        },
        McpAction::Add {
            name,
            url,
            headers,
            env,
            command,
        } => {
            let mut config = match load_config() {
                Ok(config) => config,
                Err(output) => return output,
            };
            let message = match add_mcp_server(&mut config, &name, command, env, url, headers) {
                Ok(message) => message,
                Err(error) => return Output::error(format!("tipple mcp: {error}")),
            };
            match tipple_config::save(&config) {
                Ok(()) => Output::ok(format!("{message}\n")),
                Err(error) => Output::error(format!("tipple mcp: {error}")),
            }
        }
        McpAction::Remove { name } => {
            let mut config = match load_config() {
                Ok(config) => config,
                Err(output) => return output,
            };
            let message = match remove_mcp_server(&mut config, &name) {
                Ok(message) => message,
                Err(error) => return Output::error(format!("tipple mcp: {error}")),
            };
            match tipple_config::save(&config) {
                Ok(()) => Output::ok(format!("{message}\n")),
                Err(error) => Output::error(format!("tipple mcp: {error}")),
            }
        }
        McpAction::Test { name } => match load_config() {
            Ok(config) => test_mcp_server(&name, &config).await,
            Err(output) => output,
        },
        McpAction::Catalog { query, json } => catalog_command(query.as_deref(), json),
        McpAction::Install { name, alias, env } => match load_config() {
            Ok(mut config) => {
                let values = match parse_pairs(&env, "env") {
                    Ok(values) => values,
                    Err(error) => return Output::error(format!("tipple mcp: {error}")),
                };
                let message =
                    match install_mcp_registry_entry(&mut config, &name, alias.as_deref(), &values)
                    {
                        Ok(message) => message,
                        Err(error) => return Output::error(format!("tipple mcp: {error}")),
                    };
                match tipple_config::save(&config) {
                    Ok(()) => Output::ok(format!("{message}\n")),
                    Err(error) => Output::error(format!("tipple mcp: {error}")),
                }
            }
            Err(output) => output,
        },
    }
}

fn catalog_command(query: Option<&str>, json: bool) -> Output {
    let entries = tipple_tools::search_mcp_registry(query.unwrap_or(""));
    if json {
        let payload: Vec<serde_json::Value> = entries
            .iter()
            .map(|entry| {
                serde_json::json!({
                    "name": entry.name,
                    "title": entry.title,
                    "description": entry.description,
                    "transport": entry.transport,
                    "command": entry.command,
                    "args": entry.args,
                    "url": entry.url,
                    "env": entry.env_names(),
                    "tags": entry.tags,
                })
            })
            .collect();
        return Output::ok(format!("{}\n", serde_json::Value::Array(payload)));
    }
    Output::ok(tipple_tools::format_mcp_registry(&entries))
}

fn substitute_placeholders(value: &str, values: &BTreeMap<String, String>) -> String {
    let mut out = String::new();
    let mut rest = value;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after.find('}') {
            Some(end) => {
                let name = &after[..end];
                match values.get(name) {
                    Some(found) => out.push_str(found),
                    None => out.push_str(&rest[start..start + 2 + end + 1]),
                }
                rest = &after[end + 1..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

pub fn install_mcp_registry_entry(
    config: &mut Config,
    entry_name: &str,
    alias: Option<&str>,
    values: &BTreeMap<String, String>,
) -> Result<String, String> {
    let entry = tipple_tools::find_mcp_registry_entry(entry_name).ok_or_else(|| {
        format!("`{entry_name}` is not in the catalog; run `tipple mcp catalog` to browse")
    })?;
    let name = alias.unwrap_or(entry.name).trim().to_string();
    validate_name(&name)?;
    if config.mcp.servers.contains_key(&name) {
        return Err(format!(
            "MCP server `{name}` already exists (remove it first with `tipple mcp remove {name}`)"
        ));
    }
    let missing: Vec<&str> = entry
        .env_names()
        .into_iter()
        .filter(|required| !values.contains_key(*required))
        .collect();
    if !missing.is_empty() {
        let hints: Vec<String> = missing
            .iter()
            .map(|key| format!("--env {key}=<value>"))
            .collect();
        return Err(format!("missing values: pass {}", hints.join(" ")));
    }
    let args: Vec<String> = entry
        .args
        .iter()
        .map(|arg| substitute_placeholders(arg, values))
        .collect();
    let headers: BTreeMap<String, String> = entry
        .headers
        .iter()
        .map(|(key, value)| (key.to_string(), substitute_placeholders(value, values)))
        .collect();
    let env: BTreeMap<String, String> = if entry.is_http() {
        BTreeMap::new()
    } else {
        entry
            .env_names()
            .into_iter()
            .filter_map(|key| {
                values
                    .get(key)
                    .map(|value| (key.to_string(), value.clone()))
            })
            .collect()
    };
    config.mcp.servers.insert(
        name.clone(),
        McpServerConfig {
            command: if entry.is_http() {
                String::new()
            } else {
                entry.command.to_string()
            },
            args,
            env,
            enabled: true,
            transport: entry.transport.to_string(),
            url: substitute_placeholders(entry.url, values),
            headers,
            bearer_token: None,
            timeout_ms: None,
        },
    );
    Ok(format!(
        "added MCP server {name} ({}) from the catalog",
        entry.transport
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_list_remove_round_trip() {
        let mut config = Config::default();
        assert!(format_mcp_servers(&config).contains("no MCP servers configured"));
        let message = add_mcp_server(
            &mut config,
            "docs",
            vec!["npx".to_string(), "-y".to_string(), "server".to_string()],
            vec!["TOKEN=value".to_string()],
            None,
            Vec::new(),
        )
        .unwrap();
        assert!(message.contains("added MCP server docs"));
        let server = config.mcp.servers.get("docs").unwrap();
        assert_eq!(server.command, "npx");
        assert_eq!(server.args, vec!["-y", "server"]);
        assert_eq!(server.env.get("TOKEN").map(String::as_str), Some("value"));
        assert_eq!(server.transport, "stdio");
        let listing = format_mcp_servers(&config);
        assert!(listing.contains("docs  enabled  stdio  npx -y server"));
        assert!(add_mcp_server(
            &mut config,
            "docs",
            vec!["x".to_string()],
            Vec::new(),
            None,
            Vec::new()
        )
        .unwrap_err()
        .contains("already exists"));
        let removed = remove_mcp_server(&mut config, "docs").unwrap();
        assert!(removed.contains("removed MCP server docs"));
        assert!(config.mcp.servers.is_empty());
        assert!(remove_mcp_server(&mut config, "docs")
            .unwrap_err()
            .contains("no MCP server"));
    }

    #[test]
    fn install_from_registry_writes_server_config() {
        let mut config = Config::default();
        let message =
            install_mcp_registry_entry(&mut config, "filesystem", None, &BTreeMap::new()).unwrap();
        assert!(message.contains("added MCP server filesystem"));
        let server = config.mcp.servers.get("filesystem").unwrap();
        assert_eq!(server.command, "npx");
        assert_eq!(server.args[0], "-y");
        assert_eq!(server.transport, "stdio");
        let message = install_mcp_registry_entry(
            &mut config,
            "github",
            Some("gh"),
            &BTreeMap::from([("GITHUB_TOKEN".to_string(), "ghp_test".to_string())]),
        )
        .unwrap();
        assert!(message.contains("added MCP server gh"));
        let server = config.mcp.servers.get("gh").unwrap();
        assert!(server.is_http());
        assert_eq!(server.url, "https://api.githubcopilot.com/mcp/");
        assert_eq!(
            server.headers.get("Authorization").map(String::as_str),
            Some("Bearer ghp_test")
        );
    }

    #[test]
    fn install_from_registry_reports_missing_values_and_unknown_entries() {
        let mut config = Config::default();
        let error =
            install_mcp_registry_entry(&mut config, "slack", None, &BTreeMap::new()).unwrap_err();
        assert!(error.contains("--env SLACK_BOT_TOKEN=<value>"));
        assert!(error.contains("--env SLACK_TEAM_ID=<value>"));
        assert!(config.mcp.servers.is_empty());
        let error =
            install_mcp_registry_entry(&mut config, "nope", None, &BTreeMap::new()).unwrap_err();
        assert!(error.contains("tipple mcp catalog"));
        install_mcp_registry_entry(&mut config, "filesystem", None, &BTreeMap::new()).unwrap();
        let error = install_mcp_registry_entry(&mut config, "filesystem", None, &BTreeMap::new())
            .unwrap_err();
        assert!(error.contains("already exists"));
    }

    #[test]
    fn add_http_server_and_validate_inputs() {
        let mut config = Config::default();
        add_mcp_server(
            &mut config,
            "remote",
            Vec::new(),
            Vec::new(),
            Some("https://mcp.example.test/mcp".to_string()),
            vec!["Authorization=Bearer x".to_string()],
        )
        .unwrap();
        let server = config.mcp.servers.get("remote").unwrap();
        assert!(server.is_http());
        assert_eq!(server.transport, "http");
        assert_eq!(
            server.headers.get("Authorization").map(String::as_str),
            Some("Bearer x")
        );
        assert!(format_mcp_servers(&config)
            .contains("remote  enabled  http  https://mcp.example.test/mcp"));
        assert!(add_mcp_server(
            &mut config,
            "bad name",
            vec!["x".to_string()],
            Vec::new(),
            None,
            Vec::new()
        )
        .unwrap_err()
        .contains("invalid server name"));
        assert!(add_mcp_server(
            &mut config,
            "servers",
            vec!["x".to_string()],
            Vec::new(),
            None,
            Vec::new()
        )
        .unwrap_err()
        .contains("reserved"));
        assert!(add_mcp_server(
            &mut config,
            "empty",
            Vec::new(),
            Vec::new(),
            None,
            Vec::new()
        )
        .unwrap_err()
        .contains("provide a command"));
        assert!(add_mcp_server(
            &mut config,
            "badenv",
            vec!["x".to_string()],
            vec!["NOEQUALS".to_string()],
            None,
            Vec::new()
        )
        .unwrap_err()
        .contains("KEY=VALUE"));
        assert!(add_mcp_server(
            &mut config,
            "both",
            vec!["x".to_string()],
            Vec::new(),
            Some("https://x".to_string()),
            Vec::new()
        )
        .unwrap_err()
        .contains("not both"));
        let mut disabled = Config::default();
        disabled.mcp.servers.insert(
            "off".to_string(),
            McpServerConfig {
                command: "x".to_string(),
                enabled: false,
                ..Default::default()
            },
        );
        assert!(format_mcp_servers(&disabled).contains("off  disabled  stdio  x"));
    }
}
