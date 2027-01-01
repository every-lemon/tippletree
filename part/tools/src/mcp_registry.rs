#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpRegistryEntry {
    pub name: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub transport: &'static str,
    pub command: &'static str,
    pub args: &'static [&'static str],
    pub url: &'static str,
    pub headers: &'static [(&'static str, &'static str)],
    pub required_env: &'static [&'static str],
    pub tags: &'static [&'static str],
}

impl McpRegistryEntry {
    pub fn is_http(&self) -> bool {
        self.transport == "http"
    }

    pub fn matches(&self, needle: &str) -> bool {
        self.name.to_ascii_lowercase().contains(needle)
            || self.title.to_ascii_lowercase().contains(needle)
            || self.description.to_ascii_lowercase().contains(needle)
            || self
                .tags
                .iter()
                .any(|tag| tag.to_ascii_lowercase().contains(needle))
    }

    pub fn env_names(&self) -> Vec<&'static str> {
        let mut names: Vec<&'static str> = self.required_env.to_vec();
        for value in self
            .args
            .iter()
            .copied()
            .chain(std::iter::once(self.url))
            .chain(
                self.headers
                    .iter()
                    .flat_map(|(key, value)| [*key, *value].into_iter()),
            )
        {
            for name in placeholders(value) {
                if !names.contains(&name) {
                    names.push(name);
                }
            }
        }
        names
    }
}

pub fn placeholders(value: &str) -> Vec<&str> {
    let mut names = Vec::new();
    let mut rest = value;
    while let Some(start) = rest.find("${") {
        let after = &rest[start + 2..];
        let Some(end) = after.find('}') else {
            break;
        };
        let name = &after[..end];
        if !name.is_empty() && !names.contains(&name) {
            names.push(name);
        }
        rest = &after[end + 1..];
    }
    names
}

pub const MCP_REGISTRY: &[McpRegistryEntry] = &[
    McpRegistryEntry {
        name: "filesystem",
        title: "Filesystem",
        description: "Read and write files inside the directories you allow",
        transport: "stdio",
        command: "npx",
        args: &["-y", "@modelcontextprotocol/server-filesystem", "."],
        url: "",
        headers: &[],
        required_env: &[],
        tags: &["files", "local", "reference"],
    },
    McpRegistryEntry {
        name: "git",
        title: "Git",
        description: "Inspect repositories: status, diffs, log, show, and commits",
        transport: "stdio",
        command: "uvx",
        args: &["mcp-server-git", "--repository", "."],
        url: "",
        headers: &[],
        required_env: &[],
        tags: &["git", "vcs", "local", "reference"],
    },
    McpRegistryEntry {
        name: "memory",
        title: "Memory",
        description: "Persistent knowledge graph memory across sessions",
        transport: "stdio",
        command: "npx",
        args: &["-y", "@modelcontextprotocol/server-memory"],
        url: "",
        headers: &[],
        required_env: &[],
        tags: &["memory", "knowledge", "local", "reference"],
    },
    McpRegistryEntry {
        name: "sequential-thinking",
        title: "Sequential thinking",
        description: "Step-by-step reasoning scaffold for complex problems",
        transport: "stdio",
        command: "npx",
        args: &["-y", "@modelcontextprotocol/server-sequential-thinking"],
        url: "",
        headers: &[],
        required_env: &[],
        tags: &["reasoning", "planning", "reference"],
    },
    McpRegistryEntry {
        name: "time",
        title: "Time",
        description: "Current time and timezone conversions",
        transport: "stdio",
        command: "uvx",
        args: &["mcp-server-time"],
        url: "",
        headers: &[],
        required_env: &[],
        tags: &["time", "utility", "reference"],
    },
    McpRegistryEntry {
        name: "fetch",
        title: "Fetch",
        description: "Fetch web pages and convert them to markdown for the model",
        transport: "stdio",
        command: "uvx",
        args: &["mcp-server-fetch"],
        url: "",
        headers: &[],
        required_env: &[],
        tags: &["web", "http", "scrape", "reference"],
    },
    McpRegistryEntry {
        name: "everything",
        title: "Everything",
        description: "Reference server exposing tools, resources, and prompts for testing clients",
        transport: "stdio",
        command: "npx",
        args: &["-y", "@modelcontextprotocol/server-everything"],
        url: "",
        headers: &[],
        required_env: &[],
        tags: &["test", "debug", "reference"],
    },
    McpRegistryEntry {
        name: "playwright",
        title: "Playwright",
        description: "Drive a real browser: navigate, click, type, and take screenshots",
        transport: "stdio",
        command: "npx",
        args: &["-y", "@playwright/mcp@latest"],
        url: "",
        headers: &[],
        required_env: &[],
        tags: &["browser", "web", "automation", "screenshots"],
    },
    McpRegistryEntry {
        name: "brave-search",
        title: "Brave Search",
        description: "Web and local search through the Brave Search API",
        transport: "stdio",
        command: "npx",
        args: &[
            "-y",
            "@brave/brave-search-mcp-server",
            "--transport",
            "stdio",
        ],
        url: "",
        headers: &[],
        required_env: &["BRAVE_API_KEY"],
        tags: &["search", "web"],
    },
    McpRegistryEntry {
        name: "github",
        title: "GitHub",
        description: "GitHub repositories, issues, and pull requests over the hosted MCP endpoint",
        transport: "http",
        command: "",
        args: &[],
        url: "https://api.githubcopilot.com/mcp/",
        headers: &[("Authorization", "Bearer ${GITHUB_TOKEN}")],
        required_env: &["GITHUB_TOKEN"],
        tags: &["github", "issues", "pull requests", "hosted"],
    },
    McpRegistryEntry {
        name: "sentry",
        title: "Sentry",
        description: "Search issues and events from Sentry",
        transport: "stdio",
        command: "npx",
        args: &["-y", "@sentry/mcp-server"],
        url: "",
        headers: &[],
        required_env: &["SENTRY_AUTH_TOKEN"],
        tags: &["errors", "monitoring", "observability"],
    },
    McpRegistryEntry {
        name: "slack",
        title: "Slack",
        description: "Read channels and post messages in a Slack workspace",
        transport: "stdio",
        command: "npx",
        args: &["-y", "@modelcontextprotocol/server-slack"],
        url: "",
        headers: &[],
        required_env: &["SLACK_BOT_TOKEN", "SLACK_TEAM_ID"],
        tags: &["chat", "messaging", "team"],
    },
];

pub fn mcp_registry() -> &'static [McpRegistryEntry] {
    MCP_REGISTRY
}

pub fn find_mcp_registry_entry(name: &str) -> Option<&'static McpRegistryEntry> {
    let key = name.trim().to_ascii_lowercase();
    MCP_REGISTRY
        .iter()
        .find(|entry| entry.name == key || entry.title.to_ascii_lowercase() == key)
}

pub fn search_mcp_registry(query: &str) -> Vec<&'static McpRegistryEntry> {
    let needle = query.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return MCP_REGISTRY.iter().collect();
    }
    MCP_REGISTRY
        .iter()
        .filter(|entry| entry.matches(&needle))
        .collect()
}

pub fn format_mcp_registry(entries: &[&McpRegistryEntry]) -> String {
    if entries.is_empty() {
        return "no MCP servers match\n".to_string();
    }
    let mut out = String::new();
    for entry in entries {
        out.push_str(&format!(
            "{}  {}  {}\n",
            entry.name, entry.transport, entry.description
        ));
        let target = if entry.is_http() {
            entry.url.to_string()
        } else {
            let mut parts = vec![entry.command.to_string()];
            parts.extend(entry.args.iter().map(|arg| (*arg).to_string()));
            parts.join(" ")
        };
        out.push_str(&format!("  {target}\n"));
        let env = entry.env_names();
        if !env.is_empty() {
            out.push_str(&format!("  env: {}\n", env.join(", ")));
        }
        if !entry.tags.is_empty() {
            out.push_str(&format!("  tags: {}\n", entry.tags.join(", ")));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_names_are_unique() {
        let mut names: Vec<&str> = mcp_registry().iter().map(|entry| entry.name).collect();
        names.sort_unstable();
        let before = names.len();
        names.dedup();
        assert_eq!(before, names.len());
    }

    #[test]
    fn entries_are_consistent() {
        for entry in mcp_registry() {
            assert!(
                !entry.description.is_empty(),
                "{} has no description",
                entry.name
            );
            if entry.is_http() {
                assert!(
                    entry.url.starts_with("https://"),
                    "{} needs an https url",
                    entry.name
                );
            } else {
                assert!(!entry.command.is_empty(), "{} has no command", entry.name);
            }
        }
    }

    #[test]
    fn finds_entries_by_name_and_title() {
        assert_eq!(
            find_mcp_registry_entry("Filesystem").map(|e| e.name),
            Some("filesystem")
        );
        assert_eq!(
            find_mcp_registry_entry("brave-search").map(|e| e.name),
            Some("brave-search")
        );
        assert!(find_mcp_registry_entry("not-a-server").is_none());
    }

    #[test]
    fn search_matches_tags_and_descriptions() {
        let hits = search_mcp_registry("screenshots");
        assert!(hits.iter().any(|entry| entry.name == "playwright"));
        let hits = search_mcp_registry("github");
        assert!(hits.iter().any(|entry| entry.name == "github"));
        assert_eq!(search_mcp_registry("").len(), mcp_registry().len());
        assert!(search_mcp_registry("zzz-nothing").is_empty());
    }

    #[test]
    fn placeholders_report_required_env() {
        assert_eq!(placeholders("Bearer ${GITHUB_TOKEN}"), vec!["GITHUB_TOKEN"]);
        assert!(placeholders("no vars").is_empty());
        let github = find_mcp_registry_entry("github").expect("github entry");
        assert_eq!(github.env_names(), vec!["GITHUB_TOKEN"]);
        let slack = find_mcp_registry_entry("slack").expect("slack entry");
        assert_eq!(slack.env_names(), vec!["SLACK_BOT_TOKEN", "SLACK_TEAM_ID"]);
    }

    #[test]
    fn renders_entries_for_the_cli() {
        let entry = find_mcp_registry_entry("filesystem").expect("filesystem entry");
        let text = format_mcp_registry(&[entry]);
        assert!(text.contains("filesystem  stdio"));
        assert!(text.contains("npx -y @modelcontextprotocol/server-filesystem ."));
        assert!(text.contains("tags: files, local, reference"));
        let empty = format_mcp_registry(&[]);
        assert!(empty.contains("no MCP servers match"));
    }
}
