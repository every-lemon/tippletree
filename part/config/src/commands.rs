use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use crate::frontmatter::parse_document;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandTemplate {
    pub name: String,
    pub description: String,
    pub agent: Option<String>,
    pub model: Option<String>,
    pub template: String,
    pub source: PathBuf,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommandLoadReport {
    pub commands: Vec<CommandTemplate>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandInvocation {
    pub name: String,
    pub description: String,
    pub agent: Option<String>,
    pub model: Option<String>,
    pub prompt: String,
    pub source: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandError {
    MissingName,
    Unknown(String),
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingName => write!(f, "command name is missing"),
            Self::Unknown(name) => write!(f, "unknown command: /{name}"),
        }
    }
}

impl std::error::Error for CommandError {}

#[derive(Debug, Clone)]
pub struct CommandLoader {
    config_dir: PathBuf,
    cwd: PathBuf,
}

impl CommandLoader {
    pub fn new(home: impl Into<PathBuf>, cwd: impl Into<PathBuf>) -> Self {
        Self {
            config_dir: home.into().join(".config").join("tippletree"),
            cwd: cwd.into(),
        }
    }

    pub fn from_env(cwd: impl Into<PathBuf>) -> Self {
        Self {
            config_dir: crate::paths().config_dir,
            cwd: cwd.into(),
        }
    }

    pub fn global_dir(&self) -> PathBuf {
        self.config_dir.join("commands")
    }

    pub fn project_dir(&self) -> PathBuf {
        self.cwd.join(".tippletree").join("commands")
    }

    pub fn load(&self) -> CommandLoadReport {
        let mut warnings = Vec::new();
        let mut commands: BTreeMap<String, CommandTemplate> = BTreeMap::new();
        self.load_dir(&self.global_dir(), &mut commands, &mut warnings);
        self.load_dir(&self.project_dir(), &mut commands, &mut warnings);
        CommandLoadReport {
            commands: commands.into_values().collect(),
            warnings,
        }
    }

    fn load_dir(
        &self,
        dir: &Path,
        commands: &mut BTreeMap<String, CommandTemplate>,
        warnings: &mut Vec<String>,
    ) {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return,
            Err(err) => {
                warnings.push(format!("failed to read {}: {err}", dir.display()));
                return;
            }
        };
        let mut paths: Vec<PathBuf> = entries
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("md"))
            .collect();
        paths.sort();
        let mut local: BTreeMap<String, CommandTemplate> = BTreeMap::new();
        for path in paths {
            match load_command_file(&path) {
                Ok(command) => {
                    if local.contains_key(&command.name) {
                        warnings.push(format!(
                            "{}: duplicate command name `{}` ignored",
                            path.display(),
                            command.name
                        ));
                    } else {
                        local.insert(command.name.clone(), command);
                    }
                }
                Err(message) => warnings.push(format!("{}: {message}", path.display())),
            }
        }
        for (name, command) in local {
            commands.insert(name, command);
        }
    }

    pub fn resolver(&self) -> CommandResolver {
        CommandResolver::from_templates(self.load().commands)
    }
}

pub fn load_command_file(path: &Path) -> Result<CommandTemplate, String> {
    let text = fs::read_to_string(path).map_err(|err| format!("read failed: {err}"))?;
    parse_command(&text, path)
}

pub fn parse_command(text: &str, source: &Path) -> Result<CommandTemplate, String> {
    let (front, body) = parse_document(text)?;
    let fallback_name = source
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("")
        .to_string();
    let name = front
        .scalar("name")
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(&fallback_name)
        .trim_start_matches('/')
        .to_string();
    if name.is_empty() {
        return Err("command needs a name".to_string());
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(format!("invalid command name: {name}"));
    }
    Ok(CommandTemplate {
        name,
        description: front.scalar("description").unwrap_or("").trim().to_string(),
        agent: non_empty(front.scalar("agent")),
        model: non_empty(front.scalar("model")),
        template: body.trim().to_string(),
        source: source.to_path_buf(),
    })
}

fn non_empty(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

#[derive(Debug, Clone, Default)]
pub struct CommandResolver {
    commands: BTreeMap<String, CommandTemplate>,
}

impl CommandResolver {
    pub fn from_templates(templates: Vec<CommandTemplate>) -> Self {
        let commands = templates
            .into_iter()
            .map(|template| (template.name.clone(), template))
            .collect();
        Self { commands }
    }

    pub fn load(home: impl Into<PathBuf>, cwd: impl Into<PathBuf>) -> Self {
        CommandLoader::new(home, cwd).resolver()
    }

    pub fn names(&self) -> Vec<String> {
        self.commands.keys().cloned().collect()
    }

    pub fn get(&self, name: &str) -> Option<&CommandTemplate> {
        self.commands.get(name)
    }

    pub fn resolve(&self, input: &str) -> Result<Option<CommandInvocation>, CommandError> {
        let trimmed = input.trim();
        let Some(rest) = trimmed.strip_prefix('/') else {
            return Ok(None);
        };
        let (name, arguments) = match rest.split_once(char::is_whitespace) {
            Some((name, arguments)) => (name, arguments.trim()),
            None => (rest, ""),
        };
        if name.is_empty() {
            return Err(CommandError::MissingName);
        }
        let template = self
            .commands
            .get(name)
            .ok_or_else(|| CommandError::Unknown(name.to_string()))?;
        Ok(Some(CommandInvocation {
            name: template.name.clone(),
            description: template.description.clone(),
            agent: template.agent.clone(),
            model: template.model.clone(),
            prompt: expand_template(&template.template, arguments),
            source: template.source.clone(),
        }))
    }
}

pub fn expand_template(template: &str, arguments: &str) -> String {
    let args = split_arguments(arguments);
    let mut expanded = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(position) = rest.find('$') {
        expanded.push_str(&rest[..position]);
        let tail = &rest[position + 1..];
        if let Some(after) = tail.strip_prefix("ARGUMENTS") {
            expanded.push_str(arguments.trim());
            rest = after;
            continue;
        }
        let digit = tail.chars().next();
        match digit {
            Some(character) if character.is_ascii_digit() && character != '0' => {
                let index = character.to_digit(10).unwrap_or(0) as usize;
                if let Some(value) = args.get(index.saturating_sub(1)) {
                    expanded.push_str(value);
                }
                rest = &tail[1..];
            }
            _ => {
                expanded.push('$');
                rest = tail;
            }
        }
    }
    expanded.push_str(rest);
    expanded
}

pub fn split_arguments(input: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut started = false;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for ch in input.chars() {
        if escaped {
            current.push(ch);
            started = true;
            escaped = false;
            continue;
        }
        if ch == '\\' && quote != Some('\'') {
            escaped = true;
            continue;
        }
        if let Some(active) = quote {
            if ch == active {
                quote = None;
            } else {
                current.push(ch);
            }
            started = true;
            continue;
        }
        if ch == '"' || ch == '\'' {
            quote = Some(ch);
            started = true;
        } else if ch.is_whitespace() {
            if started {
                args.push(std::mem::take(&mut current));
                started = false;
            }
        } else {
            current.push(ch);
            started = true;
        }
    }
    if started {
        args.push(current);
    }
    args
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let id = COUNTER.fetch_add(1, Ordering::SeqCst);
            let path = std::env::temp_dir().join(format!(
                "tipple-commands-{label}-{}-{id}",
                std::process::id()
            ));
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

    fn write_command(dir: &Path, file: &str, body: &str) {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join(file), body).unwrap();
    }

    #[test]
    fn loads_and_resolves_command_with_placeholders() {
        let root = TempDir::new("resolve");
        let home = root.path.join("home");
        let cwd = root.path.join("project");
        write_command(
            &home.join(".config").join("tippletree").join("commands"),
            "review.md",
            "---\ndescription: review changes\nagent: reviewer\nmodel: claude\n---\nReview $1 against $2. Full: $ARGUMENTS\n",
        );
        let report = CommandLoader::new(&home, &cwd).load();
        assert!(report.warnings.is_empty());
        assert_eq!(report.commands.len(), 1);
        let command = &report.commands[0];
        assert_eq!(command.description, "review changes");
        assert_eq!(command.agent.as_deref(), Some("reviewer"));
        assert_eq!(command.model.as_deref(), Some("claude"));
        let resolver = CommandResolver::from_templates(report.commands);
        let invocation = resolver
            .resolve("/review src/main.rs \"base branch\"")
            .unwrap()
            .unwrap();
        assert_eq!(invocation.name, "review");
        assert_eq!(invocation.agent.as_deref(), Some("reviewer"));
        assert_eq!(
            invocation.prompt,
            "Review src/main.rs against base branch. Full: src/main.rs \"base branch\""
        );
    }

    #[test]
    fn project_command_overrides_home() {
        let root = TempDir::new("override");
        let home = root.path.join("home");
        let cwd = root.path.join("project");
        write_command(
            &home.join(".config").join("tippletree").join("commands"),
            "fix.md",
            "---\ndescription: home fix\n---\nhome body\n",
        );
        write_command(
            &cwd.join(".tippletree").join("commands"),
            "fix.md",
            "---\ndescription: project fix\n---\nproject body\n",
        );
        let report = CommandLoader::new(&home, &cwd).load();
        assert_eq!(report.commands.len(), 1);
        assert_eq!(report.commands[0].description, "project fix");
        assert_eq!(report.commands[0].template, "project body");
    }

    #[test]
    fn malformed_commands_are_reported_and_skipped() {
        let root = TempDir::new("malformed");
        let home = root.path.join("home");
        let cwd = root.path.join("project");
        let project = cwd.join(".tippletree").join("commands");
        write_command(&project, "broken.md", "no frontmatter at all");
        write_command(
            &project,
            "good.md",
            "---\ndescription: ok\n---\nDo $ARGUMENTS\n",
        );
        let report = CommandLoader::new(&home, &cwd).load();
        assert_eq!(report.commands.len(), 1);
        assert_eq!(report.commands[0].name, "good");
        assert_eq!(report.warnings.len(), 1);
        assert!(report.warnings[0].contains("broken.md"));
    }

    #[test]
    fn resolve_returns_none_for_plain_messages_and_errors_for_unknown() {
        let resolver = CommandResolver::default();
        assert_eq!(resolver.resolve("just a message").unwrap(), None);
        assert_eq!(
            resolver.resolve("/missing arg").unwrap_err(),
            CommandError::Unknown("missing".to_string())
        );
        assert_eq!(
            resolver.resolve("/").unwrap_err(),
            CommandError::MissingName
        );
    }

    #[test]
    fn duplicate_command_names_warn_and_keep_first() {
        let root = TempDir::new("duplicates");
        let home = root.path.join("home");
        let cwd = root.path.join("project");
        let project = cwd.join(".tippletree").join("commands");
        write_command(
            &project,
            "a.md",
            "---\nname: same\ndescription: first\n---\none\n",
        );
        write_command(
            &project,
            "b.md",
            "---\nname: same\ndescription: second\n---\ntwo\n",
        );
        let report = CommandLoader::new(&home, &cwd).load();
        assert_eq!(report.commands.len(), 1);
        assert_eq!(report.commands[0].description, "first");
        assert!(report
            .warnings
            .iter()
            .any(|warning| warning.contains("duplicate command name `same`")));
    }

    #[test]
    fn expands_placeholders_without_reinterpreting_argument_text() {
        assert_eq!(
            expand_template("Review $1 against $2", "src/main.rs base"),
            "Review src/main.rs against base"
        );
        assert_eq!(
            expand_template("Run $ARGUMENTS now", "one two"),
            "Run one two now"
        );
        assert_eq!(
            expand_template("Only $1 and $3", "first second"),
            "Only first and "
        );
        assert_eq!(expand_template("Keep $0 literal", "x"), "Keep $0 literal");
        assert_eq!(expand_template("Args: $ARGUMENTS", "$2 $1"), "Args: $2 $1");
        assert_eq!(
            expand_template("Cost: $ARGUMENTS", "$100 and $1"),
            "Cost: $100 and $1"
        );
        assert_eq!(expand_template("Cost: $1", "$100"), "Cost: $100");
        assert_eq!(expand_template("Trailing $", "x"), "Trailing $");
    }

    #[test]
    fn splits_quoted_arguments() {
        assert_eq!(
            split_arguments("one \"two three\" 'four five'"),
            vec![
                "one".to_string(),
                "two three".to_string(),
                "four five".to_string()
            ]
        );
        assert_eq!(
            split_arguments("cmd \"\" '' x"),
            vec![
                "cmd".to_string(),
                String::new(),
                String::new(),
                "x".to_string()
            ]
        );
        assert_eq!(
            split_arguments("  spaced   out  "),
            vec!["spaced".to_string(), "out".to_string()]
        );
        assert!(split_arguments("").is_empty());
    }
}
