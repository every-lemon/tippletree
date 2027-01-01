use std::collections::BTreeMap;
use std::process::Command;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SecretsConfig {
    pub provider: String,
    pub refs: BTreeMap<String, String>,
}

impl Default for SecretsConfig {
    fn default() -> Self {
        Self {
            provider: "auto".to_string(),
            refs: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretManager {
    OnePassword,
    Bitwarden,
}

impl SecretManager {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "onepassword" | "1password" | "op" => Some(Self::OnePassword),
            "bitwarden" | "bw" => Some(Self::Bitwarden),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::OnePassword => "1password",
            Self::Bitwarden => "bitwarden",
        }
    }

    pub fn program(self) -> &'static str {
        match self {
            Self::OnePassword => "op",
            Self::Bitwarden => "bw",
        }
    }
}

pub enum SecretQuery {
    OnePasswordRead(String),
    BitwardenField { field: String, item: String },
}

impl SecretQuery {
    pub fn manager(&self) -> SecretManager {
        match self {
            Self::OnePasswordRead(_) => SecretManager::OnePassword,
            Self::BitwardenField { .. } => SecretManager::Bitwarden,
        }
    }

    pub fn program(&self) -> &'static str {
        self.manager().program()
    }

    pub fn args(&self) -> Vec<String> {
        match self {
            Self::OnePasswordRead(reference) => {
                vec!["read".to_string(), reference.clone()]
            }
            Self::BitwardenField { field, item } => {
                vec!["get".to_string(), field.clone(), item.clone()]
            }
        }
    }
}

pub fn parse_reference(reference: &str) -> Result<SecretQuery, String> {
    let reference = reference.trim();
    if let Some(rest) = reference.strip_prefix("op://") {
        if rest.trim().is_empty() {
            return Err("1Password reference is missing its path after op://".to_string());
        }
        return Ok(SecretQuery::OnePasswordRead(reference.to_string()));
    }
    if let Some(rest) = reference
        .strip_prefix("bw:")
        .or_else(|| reference.strip_prefix("bitwarden:"))
    {
        let rest = rest.trim();
        if rest.is_empty() {
            return Err("Bitwarden reference is missing an item name after bw:".to_string());
        }
        return Ok(match rest.rsplit_once(':') {
            Some((item, field)) if !item.is_empty() && !field.is_empty() => {
                SecretQuery::BitwardenField {
                    field: field.to_string(),
                    item: item.to_string(),
                }
            }
            _ => SecretQuery::BitwardenField {
                field: "password".to_string(),
                item: rest.to_string(),
            },
        });
    }
    Err(format!(
        "unsupported secret reference `{reference}` (use op://vault/item/field or bw:<item>)"
    ))
}

pub fn manager_allowed(config: &SecretsConfig, manager: SecretManager) -> bool {
    match config.provider.trim().to_ascii_lowercase().as_str() {
        "off" | "none" => false,
        "" | "auto" => true,
        other => SecretManager::parse(other) == Some(manager),
    }
}

pub fn run_program(program: &str, args: &[String]) -> Result<String, String> {
    let output = Command::new(program)
        .args(args)
        .output()
        .map_err(|err| format!("cannot run `{program}`: {err}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let message = stderr.trim();
        return Err(if message.is_empty() {
            format!("`{program}` exited with {}", output.status)
        } else {
            format!("`{program}` failed: {message}")
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

pub type SecretCommandRunner<'a> = &'a dyn Fn(&str, &[String]) -> Result<String, String>;

pub fn lookup_secret_manager_with(
    config: &SecretsConfig,
    provider: &str,
    runner: SecretCommandRunner<'_>,
) -> Result<Option<String>, String> {
    let key = provider.trim().to_ascii_lowercase();
    let Some(reference) = config
        .refs
        .get(&key)
        .or_else(|| config.refs.get(provider.trim()))
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
    else {
        return Ok(None);
    };
    let query = parse_reference(reference)?;
    if !manager_allowed(config, query.manager()) {
        return Ok(None);
    }
    let value = runner(query.program(), &query.args())?;
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    Ok(Some(trimmed.to_string()))
}

pub fn lookup_secret_manager(
    config: &SecretsConfig,
    provider: &str,
) -> Result<Option<String>, String> {
    lookup_secret_manager_with(config, provider, &run_program)
}

pub fn secret_manager_installed(manager: SecretManager) -> bool {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).any(|dir| {
        let candidate = dir.join(manager.program());
        candidate.is_file()
    })
}

pub fn describe_reference(reference: &str) -> String {
    match parse_reference(reference) {
        Ok(query) => format!("{} ({})", query.manager().label(), reference.trim()),
        Err(_) => format!("invalid reference ({})", reference.trim()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config_with(entries: &[(&str, &str)]) -> SecretsConfig {
        let mut refs = BTreeMap::new();
        for (provider, reference) in entries {
            refs.insert((*provider).to_string(), (*reference).to_string());
        }
        SecretsConfig {
            provider: "auto".to_string(),
            refs,
        }
    }

    #[test]
    fn parses_one_password_and_bitwarden_references() {
        let query = parse_reference("op://Private/Anthropic/credential").expect("op ref");
        assert_eq!(query.manager(), SecretManager::OnePassword);
        assert_eq!(query.program(), "op");
        assert_eq!(
            query.args(),
            vec!["read", "op://Private/Anthropic/credential"]
        );
        let query = parse_reference("bw:openai-api-key").expect("bw ref");
        assert_eq!(query.manager(), SecretManager::Bitwarden);
        assert_eq!(query.args(), vec!["get", "password", "openai-api-key"]);
        let query = parse_reference("bw:openai:api-key").expect("bw field ref");
        assert_eq!(query.args(), vec!["get", "api-key", "openai"]);
        assert!(parse_reference("op://").is_err());
        assert!(parse_reference("bw:").is_err());
        assert!(parse_reference("plain-token").is_err());
    }

    #[test]
    fn lookup_runs_the_backend_command() {
        let config = config_with(&[("anthropic", "op://Private/Anthropic/credential")]);
        let value = lookup_secret_manager_with(&config, "anthropic", &|program, args| {
            assert_eq!(program, "op");
            assert_eq!(args[0], "read");
            Ok("  sk-ant-from-1password\n".to_string())
        })
        .unwrap();
        assert_eq!(value.as_deref(), Some("sk-ant-from-1password"));
        assert_eq!(
            lookup_secret_manager_with(&config, "openai", &|_, _| Ok("x".into())).unwrap(),
            None
        );
    }

    #[test]
    fn provider_setting_gates_backends() {
        let mut config = config_with(&[
            ("anthropic", "op://Private/Anthropic/credential"),
            ("openai", "bw:openai"),
        ]);
        config.provider = "bitwarden".to_string();
        let op =
            lookup_secret_manager_with(&config, "anthropic", &|_, _| Ok("x".to_string())).unwrap();
        assert_eq!(op, None);
        let bw = lookup_secret_manager_with(&config, "openai", &|program, args| {
            assert_eq!(program, "bw");
            assert_eq!(args, vec!["get", "password", "openai"]);
            Ok("sk-openai".to_string())
        })
        .unwrap();
        assert_eq!(bw.as_deref(), Some("sk-openai"));
        config.provider = "off".to_string();
        let off =
            lookup_secret_manager_with(&config, "openai", &|_, _| Ok("x".to_string())).unwrap();
        assert_eq!(off, None);
    }

    #[test]
    fn missing_command_surfaces_the_error() {
        let config = config_with(&[("openai", "bw:openai")]);
        let error =
            lookup_secret_manager_with(&config, "openai", &|_, _| Err("bw not found".to_string()))
                .unwrap_err();
        assert!(error.contains("bw not found"));
    }

    #[test]
    fn describes_references_for_display() {
        assert_eq!(
            describe_reference("op://Private/Anthropic/credential"),
            "1password (op://Private/Anthropic/credential)"
        );
        assert_eq!(describe_reference("bw:openai"), "bitwarden (bw:openai)");
        assert!(describe_reference("nope").starts_with("invalid reference"));
    }
}
