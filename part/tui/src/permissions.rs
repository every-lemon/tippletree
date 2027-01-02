use serde_json::Value;

pub const RISK_READ: &str = "read";
pub const RISK_WRITE: &str = "write";
pub const RISK_EXEC: &str = "exec";
pub const RISK_NETWORK: &str = "network";

pub fn risk_for(tool: &str) -> &'static str {
    match tool {
        "shell" => RISK_EXEC,
        "write" | "edit" | "apply_patch" | "patch" | "todo" | "memory" => RISK_WRITE,
        "web_fetch" | "web_search" => RISK_NETWORK,
        _ => RISK_READ,
    }
}

fn parse_args(input: &str) -> Option<Value> {
    serde_json::from_str::<Value>(input.trim()).ok()
}

fn string_arg<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    for key in keys {
        if let Some(text) = value.get(*key).and_then(Value::as_str) {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                return Some(trimmed);
            }
        }
    }
    None
}

pub fn argument_details(tool: &str, input: &str) -> Vec<(String, String)> {
    let Some(value) = parse_args(input) else {
        let trimmed = input.trim();
        return vec![("args".to_string(), trimmed.to_string())];
    };
    let mut details: Vec<(String, String)> = Vec::new();
    let mut push = |label: &str, value: Option<&str>| {
        if let Some(text) = value {
            details.push((label.to_string(), text.to_string()));
        }
    };
    if tool == "safeguard" || value.get("safeguard").and_then(Value::as_bool) == Some(true) {
        push("tool", string_arg(&value, &["tool"]));
        push("rule", string_arg(&value, &["rule"]));
        push("category", string_arg(&value, &["category"]));
        push("reason", string_arg(&value, &["reason"]));
        push("alternative", string_arg(&value, &["alternative"]));
        return details;
    }
    match tool {
        "shell" => {
            push("command", string_arg(&value, &["command"]));
            push("cwd", string_arg(&value, &["cwd"]));
        }
        "read" | "read_image" | "write" | "edit" => {
            push("path", string_arg(&value, &["path", "file"]));
        }
        "apply_patch" | "patch" => {
            push("path", string_arg(&value, &["path", "file"]));
            let patch = string_arg(&value, &["patch", "input"]);
            if let Some(patch) = patch {
                let first = patch.lines().next().unwrap_or("").trim();
                let files: Vec<&str> = patch
                    .lines()
                    .filter_map(|line| {
                        line.trim()
                            .strip_prefix("*** Update File: ")
                            .or_else(|| line.trim().strip_prefix("*** Add File: "))
                            .or_else(|| line.trim().strip_prefix("*** Delete File: "))
                    })
                    .collect();
                if !files.is_empty() {
                    push("files", Some(&files.join(", ")));
                } else if !first.is_empty() {
                    push("patch", Some(first));
                }
            }
        }
        "glob" | "grep" => {
            push("pattern", string_arg(&value, &["pattern"]));
            push("path", string_arg(&value, &["path"]));
        }
        "web_fetch" => push("url", string_arg(&value, &["url"])),
        "safeguard" => {
            push("rule", string_arg(&value, &["rule"]));
            push("category", string_arg(&value, &["category"]));
            push("reason", string_arg(&value, &["reason"]));
            push("alternative", string_arg(&value, &["alternative"]));
        }
        "web_search" => push("query", string_arg(&value, &["query"])),
        "memory" => {
            push("action", string_arg(&value, &["action"]));
            push("content", string_arg(&value, &["content", "text", "entry"]));
        }
        "todo" => {
            push("action", string_arg(&value, &["action"]));
            push("content", string_arg(&value, &["content", "text"]));
        }
        _ => {}
    }
    if details.is_empty() {
        if let Some(object) = value.as_object() {
            for (key, item) in object.iter().take(3) {
                let text = match item {
                    Value::String(text) => text.clone(),
                    other => other.to_string(),
                };
                details.push((key.clone(), text));
            }
        }
        if details.is_empty() {
            details.push(("args".to_string(), value.to_string()));
        }
    }
    details
}

pub fn compact_input(input: &str, limit: usize) -> String {
    let collapsed = input.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= limit {
        collapsed
    } else {
        let truncated: String = collapsed.chars().take(limit.saturating_sub(1)).collect();
        format!("{truncated}…")
    }
}

pub fn suggest_pattern(tool: &str, input: &str) -> String {
    let value = parse_args(input);
    let fallback = || "*".to_string();
    match tool {
        "shell" => {
            let Some(command) = value
                .as_ref()
                .and_then(|value| string_arg(value, &["command"]))
            else {
                return fallback();
            };
            let mut words = command.split_whitespace();
            let Some(first) = words.next() else {
                return fallback();
            };
            if words.next().is_some() {
                format!("{first} *")
            } else {
                first.to_string()
            }
        }
        "read" | "read_image" | "write" | "edit" | "apply_patch" | "patch" => value
            .as_ref()
            .and_then(|value| string_arg(value, &["path", "file"]))
            .map(str::to_string)
            .unwrap_or_else(fallback),
        "glob" | "grep" => value
            .as_ref()
            .and_then(|value| string_arg(value, &["pattern", "path"]))
            .map(str::to_string)
            .unwrap_or_else(fallback),
        "web_fetch" => value
            .as_ref()
            .and_then(|value| string_arg(value, &["url"]))
            .map(str::to_string)
            .unwrap_or_else(fallback),
        "web_search" => {
            let Some(query) = value
                .as_ref()
                .and_then(|value| string_arg(value, &["query"]))
            else {
                return fallback();
            };
            let mut words = query.split_whitespace();
            let Some(first) = words.next() else {
                return fallback();
            };
            if words.next().is_some() {
                format!("{first} *")
            } else {
                first.to_string()
            }
        }
        _ => value
            .as_ref()
            .and_then(|value| string_arg(value, &["path", "command", "query", "url", "content"]))
            .map(str::to_string)
            .unwrap_or_else(fallback),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn risk_badges_cover_read_write_exec_and_network() {
        assert_eq!(risk_for("read"), RISK_READ);
        assert_eq!(risk_for("grep"), RISK_READ);
        assert_eq!(risk_for("write"), RISK_WRITE);
        assert_eq!(risk_for("apply_patch"), RISK_WRITE);
        assert_eq!(risk_for("shell"), RISK_EXEC);
        assert_eq!(risk_for("web_fetch"), RISK_NETWORK);
        assert_eq!(risk_for("web_search"), RISK_NETWORK);
    }

    #[test]
    fn pattern_suggestions_match_the_tool_arguments() {
        assert_eq!(
            suggest_pattern("shell", r#"{"command":"cargo test --workspace"}"#),
            "cargo *"
        );
        assert_eq!(suggest_pattern("shell", r#"{"command":"pwd"}"#), "pwd");
        assert_eq!(
            suggest_pattern("write", r#"{"path":"src/lib.rs","content":"x"}"#),
            "src/lib.rs"
        );
        assert_eq!(
            suggest_pattern("web_fetch", r#"{"url":"https://example.com/a"}"#),
            "https://example.com/a"
        );
        assert_eq!(suggest_pattern("unknown", r#"{"other":1}"#), "*");
        assert_eq!(suggest_pattern("shell", "not json"), "*");
    }

    #[test]
    fn argument_details_show_concrete_values() {
        let shell = argument_details("shell", r#"{"command":"cargo test","cwd":"/tmp"}"#);
        assert_eq!(
            shell,
            vec![
                ("command".to_string(), "cargo test".to_string()),
                ("cwd".to_string(), "/tmp".to_string())
            ]
        );
        let read = argument_details("read", r#"{"path":"src/main.rs"}"#);
        assert_eq!(read, vec![("path".to_string(), "src/main.rs".to_string())]);
        let search = argument_details("web_search", r#"{"query":"rust ascii"}"#);
        assert_eq!(
            search,
            vec![("query".to_string(), "rust ascii".to_string())]
        );
        let raw = argument_details("read", "truncated raw input");
        assert_eq!(
            raw,
            vec![("args".to_string(), "truncated raw input".to_string())]
        );
        let patch = argument_details(
            "apply_patch",
            r#"{"patch":"*** Begin Patch\n*** Update File: src/lib.rs\n*** End Patch"}"#,
        );
        assert!(patch
            .iter()
            .any(|(label, value)| label == "files" && value == "src/lib.rs"));
    }

    #[test]
    fn compact_input_collapses_whitespace_and_truncates() {
        assert_eq!(compact_input("a\n  b   c", 20), "a b c");
        let long = compact_input(&"x".repeat(100), 10);
        assert_eq!(long.chars().count(), 10);
        assert!(long.ends_with('…'));
    }
}
