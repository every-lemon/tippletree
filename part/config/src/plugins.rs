use std::collections::BTreeMap;
use std::fs;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::hooks::{default_hook_timeout, HookEntry, HookEvent};

pub const MANIFEST_FILE: &str = ".tipple-plugin.toml";
pub const REGISTRY_FILE: &str = "installed.json";
pub const PLUGINS_DIR: &str = "plugins";
pub const SKILLS_DIR: &str = "skills";

pub fn validate_extension_name(kind: &str, name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed != name {
        return Err(format!(
            "invalid {kind} name `{name}`: leading or trailing whitespace is not allowed"
        ));
    }
    if trimmed.is_empty() {
        return Err(format!("{kind} name cannot be empty"));
    }
    if name == "." || name == ".." {
        return Err(format!("invalid {kind} name `{name}`"));
    }
    if !name
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
    {
        return Err(format!(
            "invalid {kind} name `{name}`: use letters, digits, `-`, or `_`"
        ));
    }
    Ok(name.to_string())
}

pub fn safe_relative_path(kind: &str, raw: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(format!("{kind} path cannot be empty"));
    }
    let path = Path::new(trimmed);
    if path.is_absolute() {
        return Err(format!("{kind} path `{trimmed}` must be relative"));
    }
    let mut clean = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => {}
            _ => {
                return Err(format!(
                    "{kind} path `{trimmed}` cannot contain `..` or a root"
                ))
            }
        }
    }
    if clean.as_os_str().is_empty() {
        return Err(format!("{kind} path `{trimmed}` must name a directory"));
    }
    Ok(clean)
}

pub fn resolve_within(root: &Path, kind: &str, raw: &str) -> Result<PathBuf, String> {
    let relative = safe_relative_path(kind, raw)?;
    Ok(root.join(relative))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginHook {
    pub event: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub matcher: String,
    #[serde(default = "default_hook_timeout")]
    pub timeout: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PluginTool {
    pub name: String,
    pub description: String,
    pub wasm: String,
    #[serde(default)]
    pub input_schema: Option<toml::Value>,
    #[serde(default = "default_tool_timeout")]
    pub timeout_ms: u64,
}

fn default_tool_timeout() -> u64 {
    5000
}

#[derive(Debug, Clone, PartialEq)]
pub struct PluginToolSpec {
    pub plugin: String,
    pub name: String,
    pub description: String,
    pub wasm_path: PathBuf,
    pub input_schema: Option<serde_json::Value>,
    pub timeout_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PluginManifest {
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub skills: Option<String>,
    #[serde(default)]
    pub hooks: Vec<PluginHook>,
    #[serde(default)]
    pub tools: Vec<PluginTool>,
}

impl PluginManifest {
    pub fn parse(text: &str) -> Result<Self, String> {
        let manifest: Self =
            toml::from_str(text).map_err(|err| format!("cannot parse {MANIFEST_FILE}: {err}"))?;
        manifest.validate()?;
        Ok(manifest)
    }

    pub fn load(plugin_dir: &Path) -> Result<Self, String> {
        let path = plugin_dir.join(MANIFEST_FILE);
        let text = fs::read_to_string(&path)
            .map_err(|err| format!("cannot read {}: {err}", path.display()))?;
        Self::parse(&text)
    }

    pub fn validate(&self) -> Result<(), String> {
        validate_extension_name("plugin", &self.name)?;
        if self.version.trim().is_empty() {
            return Err("plugin manifest needs a version".to_string());
        }
        if let Some(skills) = &self.skills {
            safe_relative_path("skills", skills)?;
        }
        for hook in &self.hooks {
            if HookEvent::parse(&hook.event).is_none() {
                return Err(format!(
                    "unknown hook event `{}`: expected one of {}",
                    hook.event,
                    crate::hooks::HOOK_EVENTS.join(", ")
                ));
            }
            safe_relative_path("hook command", &hook.command)?;
            if hook.timeout == 0 {
                return Err("hook timeout must be at least 1 ms".to_string());
            }
        }
        for tool in &self.tools {
            validate_extension_name("tool", &tool.name)?;
            if tool.description.trim().is_empty() {
                return Err(format!("tool `{}` needs a description", tool.name));
            }
            safe_relative_path("wasm", &tool.wasm)?;
            if tool.timeout_ms == 0 {
                return Err("tool timeout must be at least 1 ms".to_string());
            }
            if let Some(schema) = &tool.input_schema {
                if !schema.is_table() {
                    return Err(format!("tool `{}` input_schema must be a table", tool.name));
                }
            }
        }
        Ok(())
    }

    pub fn skills_dir(&self, plugin_dir: &Path) -> Option<Result<PathBuf, String>> {
        self.skills
            .as_ref()
            .map(|raw| resolve_within(plugin_dir, "skills", raw))
    }

    pub fn hook_entries(&self, plugin_dir: &Path) -> Vec<HookEntry> {
        let mut entries = Vec::new();
        for hook in &self.hooks {
            let Some(event) = HookEvent::parse(&hook.event) else {
                continue;
            };
            let Ok(script) = resolve_within(plugin_dir, "hook command", &hook.command) else {
                continue;
            };
            let script = absolute_path(script);
            if !script.is_file() {
                continue;
            }
            let script = std::fs::canonicalize(&script).unwrap_or(script);
            let mut command = shell_quote(&script.display().to_string());
            for arg in &hook.args {
                command.push(' ');
                command.push_str(&shell_quote(arg));
            }
            entries.push(HookEntry {
                event,
                matcher: hook.matcher.clone(),
                command,
                timeout: hook.timeout,
            });
        }
        entries
    }
}

fn absolute_path(path: PathBuf) -> PathBuf {
    if path.is_absolute() {
        path
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(&path))
            .unwrap_or(path)
    }
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledSkill {
    pub source: String,
    pub commit: String,
    #[serde(default)]
    pub git_ref: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledPlugin {
    pub source: String,
    pub commit: String,
    pub enabled: bool,
    #[serde(default)]
    pub git_ref: Option<String>,
    #[serde(default)]
    pub version: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallRegistry {
    #[serde(default)]
    pub skills: BTreeMap<String, InstalledSkill>,
    #[serde(default)]
    pub plugins: BTreeMap<String, InstalledPlugin>,
}

impl InstallRegistry {
    pub fn path(config_dir: &Path) -> PathBuf {
        config_dir.join(REGISTRY_FILE)
    }

    pub fn load(config_dir: &Path) -> Self {
        let path = Self::path(config_dir);
        let Ok(text) = fs::read_to_string(&path) else {
            return Self::default();
        };
        serde_json::from_str(&text).unwrap_or_default()
    }

    pub fn load_checked(config_dir: &Path) -> Result<Self, String> {
        let path = Self::path(config_dir);
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(err) => return Err(format!("cannot read {}: {err}", path.display())),
        };
        serde_json::from_str(&text).map_err(|err| {
            format!(
                "cannot parse {}: {err}; fix or delete the registry file to continue",
                path.display()
            )
        })
    }

    pub fn save(&self, config_dir: &Path) -> Result<(), String> {
        fs::create_dir_all(config_dir)
            .map_err(|err| format!("cannot create {}: {err}", config_dir.display()))?;
        let path = Self::path(config_dir);
        let body = serde_json::to_string_pretty(self)
            .map_err(|err| format!("cannot render {}: {err}", path.display()))?;
        fs::write(&path, format!("{body}\n"))
            .map_err(|err| format!("cannot write {}: {err}", path.display()))
    }
}

pub fn effective_hooks(hooks: &crate::HooksConfig, config_dir: &Path) -> crate::HooksConfig {
    let mut combined = hooks.clone();
    combined.entries.extend(plugin_hooks(config_dir));
    combined
}

pub fn plugin_tool_specs(config_dir: &Path) -> Vec<PluginToolSpec> {
    let registry = InstallRegistry::load(config_dir);
    let mut specs = Vec::new();
    for (name, record) in &registry.plugins {
        if !record.enabled {
            continue;
        }
        let plugin_dir = config_dir.join(PLUGINS_DIR).join(name);
        let Ok(manifest) = PluginManifest::load(&plugin_dir) else {
            continue;
        };
        if !manifest.name.eq_ignore_ascii_case(name) {
            continue;
        }
        for tool in &manifest.tools {
            let Ok(wasm_path) = resolve_within(&plugin_dir, "wasm", &tool.wasm) else {
                continue;
            };
            let wasm_path = absolute_path(wasm_path);
            if !wasm_path.is_file() {
                continue;
            }
            let input_schema = tool
                .input_schema
                .as_ref()
                .and_then(|value| serde_json::to_value(value).ok());
            specs.push(PluginToolSpec {
                plugin: name.clone(),
                name: tool.name.clone(),
                description: tool.description.clone(),
                wasm_path,
                input_schema,
                timeout_ms: tool.timeout_ms,
            });
        }
    }
    specs
}

pub fn plugin_hooks(config_dir: &Path) -> Vec<HookEntry> {
    let registry = InstallRegistry::load(config_dir);
    let mut entries = Vec::new();
    for (name, record) in &registry.plugins {
        if !record.enabled {
            continue;
        }
        let plugin_dir = config_dir.join(PLUGINS_DIR).join(name);
        let Ok(manifest) = PluginManifest::load(&plugin_dir) else {
            continue;
        };
        if !manifest.name.eq_ignore_ascii_case(name) {
            continue;
        }
        entries.extend(manifest.hook_entries(&plugin_dir));
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "tipple-plugins-{label}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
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

    #[test]
    fn parses_manifest_with_skills_and_hooks() {
        let manifest = PluginManifest::parse(
            "name = \"deploy-kit\"\nversion = \"0.2.0\"\ndescription = \"deploy helpers\"\nskills = \"skills\"\n\n[[hooks]]\nevent = \"agent_stop\"\ncommand = \"hooks/stop.sh\"\nargs = [\"--strict\", \"it's fine\"]\nmatcher = \"\"\ntimeout = 500\n",
        )
        .unwrap();
        assert_eq!(manifest.name, "deploy-kit");
        assert_eq!(manifest.version, "0.2.0");
        assert_eq!(manifest.skills.as_deref(), Some("skills"));
        assert_eq!(manifest.hooks.len(), 1);
        let dir = TempDir::new("hooks");
        let hook_dir = dir.path.join("hooks");
        fs::create_dir_all(&hook_dir).unwrap();
        let script = hook_dir.join("stop.sh");
        fs::write(&script, "#!/bin/sh\nexit 0\n").unwrap();
        let entries = manifest.hook_entries(&dir.path);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].event, HookEvent::AgentStop);
        assert_eq!(entries[0].timeout, 500);
        assert!(entries[0].command.contains("stop.sh"));
        assert!(entries[0].command.contains("'--strict'"));
        assert!(entries[0].command.contains("it'\\''s fine"));
        fs::remove_file(&script).unwrap();
        assert!(manifest.hook_entries(&dir.path).is_empty());
    }

    #[test]
    fn resolves_hooks_from_a_relative_plugin_dir_to_absolute_paths() {
        let manifest = PluginManifest::parse(
            "name = \"deploy-kit\"\nversion = \"0.2.0\"\n\n[[hooks]]\nevent = \"agent_stop\"\ncommand = \"hooks/stop.sh\"\ntimeout = 500\n",
        )
        .unwrap();
        let cwd = std::env::current_dir().unwrap();
        let name = format!(
            ".tipple-plugins-rel-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let dir = cwd.join(&name);
        fs::create_dir_all(dir.join("hooks")).unwrap();
        let script = dir.join("hooks").join("stop.sh");
        fs::write(&script, "#!/bin/sh\nexit 0\n").unwrap();
        let entries = manifest.hook_entries(Path::new(&name));
        assert_eq!(entries.len(), 1);
        let absolute = fs::canonicalize(&script).unwrap();
        assert_eq!(
            entries[0].command,
            shell_quote(&absolute.display().to_string())
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn relative_plugin_dir_still_yields_absolute_wasm_paths() {
        let name = format!(".tipple-plugin-tool-path-{}", std::process::id());
        let config_dir = PathBuf::from(name);
        let absolute_dir = std::env::current_dir().unwrap().join(&config_dir);
        let _ = fs::remove_dir_all(&absolute_dir);
        let plugin_dir = absolute_dir.join(PLUGINS_DIR).join("kit");
        fs::create_dir_all(&plugin_dir).unwrap();
        fs::write(
            plugin_dir.join(MANIFEST_FILE),
            "name = \"kit\"\nversion = \"1.0.0\"\n[[tools]]\nname = \"echo_wasm\"\ndescription = \"echo\"\nwasm = \"tool.wasm\"\n",
        )
        .unwrap();
        fs::write(plugin_dir.join("tool.wasm"), b"wasm").unwrap();
        let mut registry = InstallRegistry::default();
        registry.plugins.insert(
            "kit".to_string(),
            InstalledPlugin {
                source: "https://example.invalid/kit.git".to_string(),
                commit: "abc123".to_string(),
                enabled: true,
                git_ref: None,
                version: "1.0.0".to_string(),
            },
        );
        registry.save(&config_dir).unwrap();
        let specs = plugin_tool_specs(&config_dir);
        assert_eq!(specs.len(), 1);
        assert!(specs[0].wasm_path.is_absolute());
        assert_eq!(specs[0].wasm_path, plugin_dir.join("tool.wasm"));
        let _ = fs::remove_dir_all(&absolute_dir);
    }

    #[test]
    fn relative_plugin_dir_still_yields_absolute_hook_commands() {
        let name = format!(".tipple-plugin-hook-path-{}", std::process::id());
        let plugin_dir = PathBuf::from(name);
        let absolute_dir = std::env::current_dir().unwrap().join(&plugin_dir);
        let _ = fs::remove_dir_all(&absolute_dir);
        fs::create_dir_all(absolute_dir.join("hooks")).unwrap();
        fs::write(
            absolute_dir.join(MANIFEST_FILE),
            "name = \"kit\"\nversion = \"1.0.0\"\n[[hooks]]\nevent = \"agent_stop\"\ncommand = \"hooks/stop.sh\"\n",
        )
        .unwrap();
        fs::write(absolute_dir.join("hooks").join("stop.sh"), "#!/bin/sh\n").unwrap();
        let manifest = PluginManifest::load(&plugin_dir).unwrap();
        let entries = manifest.hook_entries(&plugin_dir);
        assert_eq!(entries.len(), 1);
        let expected = absolute_dir.join("hooks").join("stop.sh");
        assert!(
            entries[0]
                .command
                .contains(expected.to_string_lossy().as_ref()),
            "{}",
            entries[0].command
        );
        let _ = fs::remove_dir_all(&absolute_dir);
    }

    #[test]
    fn rejects_unsafe_manifest_values() {
        assert!(PluginManifest::parse("name = \"../evil\"\nversion = \"1.0.0\"\n").is_err());
        assert!(PluginManifest::parse("name = \" padded \"\nversion = \"1.0.0\"\n").is_err());
        assert!(validate_extension_name("plugin", " padded ").is_err());
        assert!(PluginManifest::parse(
            "name = \"ok\"\nversion = \"1.0.0\"\nskills = \"../shared\"\n"
        )
        .is_err());
        assert!(
            PluginManifest::parse("name = \"ok\"\nversion = \"1.0.0\"\nskills = \"/etc\"\n")
                .is_err()
        );
        assert!(PluginManifest::parse("name = \"ok\"\nversion = \"\"\n").is_err());
        assert!(PluginManifest::parse(
            "name = \"ok\"\nversion = \"1\"\n[[hooks]]\nevent = \"nope\"\ncommand = \"run.sh\"\n"
        )
        .is_err());
        assert!(PluginManifest::parse(
            "name = \"ok\"\nversion = \"1\"\n[[hooks]]\nevent = \"agent_stop\"\ncommand = \"../run.sh\"\n"
        )
        .is_err());
    }

    #[test]
    fn registry_round_trips_and_filters_disabled_plugins() {
        let dir = TempDir::new("registry");
        let cfg = dir.path.join("config");
        let plugin_dir = cfg.join(PLUGINS_DIR).join("kit");
        fs::create_dir_all(plugin_dir.join("hooks")).unwrap();
        fs::write(
            plugin_dir.join(MANIFEST_FILE),
            "name = \"kit\"\nversion = \"1.0.0\"\n[[hooks]]\nevent = \"session_start\"\ncommand = \"hooks/start.sh\"\n",
        )
        .unwrap();
        fs::write(plugin_dir.join("hooks").join("start.sh"), "#!/bin/sh\n").unwrap();
        let mut registry = InstallRegistry::default();
        registry.plugins.insert(
            "kit".to_string(),
            InstalledPlugin {
                source: "https://example.invalid/kit.git".to_string(),
                commit: "abc123".to_string(),
                enabled: true,
                git_ref: None,
                version: "1.0.0".to_string(),
            },
        );
        registry.save(&cfg).unwrap();
        let loaded = InstallRegistry::load(&cfg);
        assert_eq!(loaded.plugins["kit"].commit, "abc123");
        assert_eq!(plugin_hooks(&cfg).len(), 1);
        let mut disabled = loaded.clone();
        disabled.plugins.get_mut("kit").unwrap().enabled = false;
        disabled.save(&cfg).unwrap();
        assert!(plugin_hooks(&cfg).is_empty());
    }

    #[test]
    fn checked_registry_load_reports_a_corrupt_file() {
        let dir = TempDir::new("registry-corrupt");
        let cfg = dir.path.join("config");
        assert!(InstallRegistry::load_checked(&cfg)
            .unwrap()
            .plugins
            .is_empty());

        fs::create_dir_all(&cfg).unwrap();
        fs::write(InstallRegistry::path(&cfg), "{\"plugins\": {").unwrap();
        let error = InstallRegistry::load_checked(&cfg).err().unwrap();
        assert!(error.contains("cannot parse"), "{error}");
        assert!(error.contains("installed.json"), "{error}");
        assert!(InstallRegistry::load(&cfg).plugins.is_empty());

        InstallRegistry::default().save(&cfg).unwrap();
        assert!(InstallRegistry::load_checked(&cfg)
            .unwrap()
            .plugins
            .is_empty());
    }

    #[test]
    fn skill_loader_includes_enabled_plugin_skills() {
        let dir = TempDir::new("plugin-skills");
        let home = dir.path.join("home");
        let cwd = dir.path.join("project");
        let config_dir = home.join(".config").join("tippletree");
        let plugin_dir = config_dir.join(PLUGINS_DIR).join("kit");
        fs::create_dir_all(plugin_dir.join("skills").join("deploy")).unwrap();
        fs::write(
            plugin_dir.join(MANIFEST_FILE),
            "name = \"kit\"\nversion = \"1.0.0\"\nskills = \"skills\"\n",
        )
        .unwrap();
        fs::write(
            plugin_dir.join("skills").join("deploy").join("SKILL.md"),
            "---\nname: deploy\ndescription: plugin deploy\n---\nplugin steps\n",
        )
        .unwrap();
        let global_skill = config_dir.join("skills").join("deploy");
        fs::create_dir_all(&global_skill).unwrap();
        fs::write(
            global_skill.join("SKILL.md"),
            "---\nname: deploy\ndescription: global deploy\n---\nglobal steps\n",
        )
        .unwrap();
        let mut registry = InstallRegistry::default();
        registry.plugins.insert(
            "kit".to_string(),
            InstalledPlugin {
                source: "https://example.invalid/kit.git".to_string(),
                commit: "abc123".to_string(),
                enabled: true,
                git_ref: None,
                version: "1.0.0".to_string(),
            },
        );
        registry.save(&config_dir).unwrap();
        let loader = crate::skills::SkillLoader::new(&home, &cwd);
        let report = loader.load();
        assert_eq!(report.get("deploy").unwrap().description, "plugin deploy");
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);
        let mut disabled = registry.clone();
        disabled.plugins.get_mut("kit").unwrap().enabled = false;
        disabled.save(&config_dir).unwrap();
        let report = loader.load();
        assert_eq!(report.get("deploy").unwrap().description, "global deploy");
    }
}
