use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::{CustomCommand, CustomToolConfig, Permission};

pub const TOOLS_DIR: &str = "tools";
pub const PROJECT_DIR: &str = ".tippletree";

#[derive(Debug, Clone, PartialEq)]
pub struct CustomToolFile {
    pub name: String,
    pub path: PathBuf,
    pub definition: CustomToolConfig,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
struct ToolFile {
    name: Option<String>,
    description: String,
    command: CustomCommand,
    parameters: serde_json::Value,
    timeout: u64,
    permission: Permission,
    env_allowlist: Vec<String>,
}

impl Default for ToolFile {
    fn default() -> Self {
        let base = CustomToolConfig::default();
        Self {
            name: None,
            description: base.description,
            command: base.command,
            parameters: base.parameters,
            timeout: base.timeout,
            permission: base.permission,
            env_allowlist: base.env_allowlist,
        }
    }
}

impl From<ToolFile> for CustomToolConfig {
    fn from(file: ToolFile) -> Self {
        Self {
            description: file.description,
            command: file.command,
            parameters: file.parameters,
            timeout: file.timeout,
            permission: file.permission,
            env_allowlist: file.env_allowlist,
        }
    }
}

pub fn tool_dirs(config_dir: &Path, cwd: &Path) -> Vec<PathBuf> {
    vec![
        config_dir.join(TOOLS_DIR),
        cwd.join(PROJECT_DIR).join(TOOLS_DIR),
    ]
}

pub fn load_tool_files(config_dir: &Path, cwd: &Path) -> (Vec<CustomToolFile>, Vec<String>) {
    let mut files: BTreeMap<String, CustomToolFile> = BTreeMap::new();
    let mut warnings = Vec::new();
    for dir in tool_dirs(config_dir, cwd) {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let mut paths: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension().and_then(|value| value.to_str()) == Some("toml"))
            .collect();
        paths.sort();
        for path in paths {
            match parse_tool_file(&path) {
                Ok(file) => {
                    files.insert(file.name.clone(), file);
                }
                Err(message) => warnings.push(format!("{}: {message}", path.display())),
            }
        }
    }
    (files.into_values().collect(), warnings)
}

pub fn parse_tool_file(path: &Path) -> Result<CustomToolFile, String> {
    let text = fs::read_to_string(path).map_err(|err| err.to_string())?;
    let parsed: ToolFile = toml::from_str(&text).map_err(|err| err.to_string())?;
    let name = match parsed.name.as_deref() {
        Some(value) if !value.trim().is_empty() => value.trim().to_string(),
        _ => path
            .file_stem()
            .and_then(|value| value.to_str())
            .unwrap_or_default()
            .to_string(),
    };
    validate_tool_name(&name)?;
    let definition: CustomToolConfig = parsed.into();
    if definition.description.trim().is_empty() {
        return Err("custom tool needs a description".to_string());
    }
    let argv = match &definition.command {
        CustomCommand::Argv(argv) => argv.clone(),
        CustomCommand::Shell(command) => crate::split_arguments(command),
    };
    if argv.is_empty() || argv[0].trim().is_empty() {
        return Err("custom tool needs a command".to_string());
    }
    Ok(CustomToolFile {
        name,
        path: path.to_path_buf(),
        definition,
    })
}

pub fn validate_tool_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || !name.chars().all(|character| {
            character.is_ascii_alphanumeric() || character == '-' || character == '_'
        })
    {
        return Err(format!("invalid custom tool name: {name}"));
    }
    Ok(())
}

pub fn render_tool_file(name: &str) -> String {
    format!(
        "description = \"Describe what the {name} tool does\"\ncommand = [\"echo\", \"<text>\"]\nparameters = {{ type = \"object\", properties = {{ text = {{ type = \"string\", description = \"text to echo\" }} }}, required = [\"text\"] }}\ntimeout = 30000\npermission = \"ask\"\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_root(label: &str) -> PathBuf {
        let id = COUNTER.fetch_add(1, Ordering::SeqCst);
        let root = std::env::temp_dir().join(format!(
            "tipple-tool-files-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("config").join(TOOLS_DIR)).unwrap();
        fs::create_dir_all(root.join("work").join(PROJECT_DIR).join(TOOLS_DIR)).unwrap();
        root
    }

    #[test]
    fn loads_global_and_project_tool_files() {
        let root = temp_root("load");
        let global = root.join("config").join(TOOLS_DIR).join("hello.toml");
        fs::write(&global, render_tool_file("hello")).unwrap();
        let project = root
            .join("work")
            .join(PROJECT_DIR)
            .join(TOOLS_DIR)
            .join("deploy.toml");
        fs::write(
            &project,
            "description = \"Deploy\"\ncommand = [\"make\", \"deploy\"]\npermission = \"deny\"\n",
        )
        .unwrap();
        let (files, warnings) = load_tool_files(&root.join("config"), &root.join("work"));
        assert!(warnings.is_empty(), "{warnings:?}");
        let names: Vec<&str> = files.iter().map(|file| file.name.as_str()).collect();
        assert_eq!(names, vec!["deploy", "hello"]);
        let deploy = files.iter().find(|file| file.name == "deploy").unwrap();
        assert_eq!(deploy.definition.permission, Permission::Deny);
        assert_eq!(deploy.definition.timeout, 30_000);
    }

    #[test]
    fn project_file_overrides_global_file() {
        let root = temp_root("override");
        fs::write(
            root.join("config").join(TOOLS_DIR).join("hello.toml"),
            "description = \"global\"\ncommand = [\"echo\", \"global\"]\n",
        )
        .unwrap();
        fs::write(
            root.join("work")
                .join(PROJECT_DIR)
                .join(TOOLS_DIR)
                .join("hello.toml"),
            "description = \"project\"\ncommand = [\"echo\", \"project\"]\n",
        )
        .unwrap();
        let (files, _) = load_tool_files(&root.join("config"), &root.join("work"));
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].definition.description, "project");
    }

    #[test]
    fn broken_tool_file_reports_a_warning() {
        let root = temp_root("broken");
        fs::write(
            root.join("config").join(TOOLS_DIR).join("bad.toml"),
            "description = \"no command\"\n",
        )
        .unwrap();
        let (files, warnings) = load_tool_files(&root.join("config"), &root.join("work"));
        assert!(files.is_empty());
        assert!(warnings.iter().any(|warning| warning.contains("bad.toml")));
    }

    #[test]
    fn rejects_invalid_tool_names() {
        assert!(validate_tool_name("good-name_1").is_ok());
        assert!(validate_tool_name("bad name").is_err());
        assert!(validate_tool_name("").is_err());
    }
}
