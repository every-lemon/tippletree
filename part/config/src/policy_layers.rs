use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{PolicyConfig, PolicyRuleConfig, PROJECT_DIR};

pub const POLICY_DIR: &str = "policy";
pub const ORG_POLICY_FILE: &str = "org.toml";
pub const PROJECT_POLICY_FILE: &str = "policy.toml";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PolicySource {
    Org,
    Project,
    User,
}

impl PolicySource {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Org => "org",
            Self::Project => "project",
            Self::User => "user",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PolicyOverlay {
    pub preset: Option<String>,
    pub shell_allowlist_mode: Option<bool>,
    pub shell_allowlist: Option<Vec<String>>,
    pub rules: Vec<PolicyRuleConfig>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PolicyDocument {
    pub policy: PolicyOverlay,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyLayer {
    pub source: PolicySource,
    pub origin: String,
    pub overlay: PolicyOverlay,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayeredRule {
    pub source: PolicySource,
    pub origin: String,
    pub rule: PolicyRuleConfig,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectivePolicy {
    pub policy: PolicyConfig,
    pub rules: Vec<LayeredRule>,
    pub sources: Vec<PolicySource>,
}

pub fn parse_policy_document(text: &str) -> Result<PolicyDocument, String> {
    toml::from_str::<PolicyDocument>(text).map_err(|err| err.to_string())
}

pub fn parse_policy_overlay(text: &str) -> Result<PolicyOverlay, String> {
    parse_policy_document(text).map(|document| document.policy)
}

pub fn org_policy_path(config_dir: &Path) -> PathBuf {
    config_dir.join(POLICY_DIR).join(ORG_POLICY_FILE)
}

pub fn project_policy_path(root: &Path) -> PathBuf {
    root.join(PROJECT_DIR).join(PROJECT_POLICY_FILE)
}

pub fn find_project_policy(cwd: &Path) -> Option<PathBuf> {
    cwd.ancestors()
        .map(project_policy_path)
        .find(|candidate| candidate.is_file())
}

pub fn rule_key(rule: &PolicyRuleConfig) -> String {
    match rule.name.as_deref() {
        Some(name) if !name.trim().is_empty() => format!("name:{}", name.trim()),
        _ => format!("{}/{}", rule.action.trim(), rule.pattern.trim()),
    }
}

pub fn effective_policy(layers: &[PolicyLayer], user: &PolicyConfig) -> EffectivePolicy {
    let mut ordered: Vec<LayeredRule> = Vec::new();
    let mut preset = crate::PolicyPreset::default();
    let mut shell_allowlist_mode = false;
    let mut shell_allowlist: Vec<String> = Vec::new();
    let mut sources = Vec::new();

    for layer in layers {
        sources.push(layer.source);
        if let Some(value) = layer.overlay.preset.as_deref() {
            if let Some(parsed) = crate::PolicyPreset::parse(value) {
                preset = parsed;
            }
        }
        if let Some(value) = layer.overlay.shell_allowlist_mode {
            shell_allowlist_mode = value;
        }
        if let Some(value) = &layer.overlay.shell_allowlist {
            shell_allowlist = value.clone();
        }
        for rule in &layer.overlay.rules {
            apply_rule(&mut ordered, layer.source, &layer.origin, rule);
        }
    }

    if user.preset != crate::PolicyPreset::default() {
        preset = user.preset;
    }
    if user.shell_allowlist_mode {
        shell_allowlist_mode = true;
    }
    if !user.shell_allowlist.is_empty() {
        shell_allowlist = user.shell_allowlist.clone();
    }

    for rule in &user.rules {
        apply_rule(&mut ordered, PolicySource::User, "config.toml", rule);
    }

    EffectivePolicy {
        policy: PolicyConfig {
            preset,
            rules: ordered.iter().map(|entry| entry.rule.clone()).collect(),
            shell_allowlist_mode,
            shell_allowlist,
        },
        rules: ordered,
        sources,
    }
}

fn apply_rule(
    rules: &mut Vec<LayeredRule>,
    source: PolicySource,
    origin: &str,
    rule: &PolicyRuleConfig,
) {
    let key = rule_key(rule);
    if let Some(existing) = rules.iter_mut().find(|entry| rule_key(&entry.rule) == key) {
        existing.source = source;
        existing.origin = origin.to_string();
        existing.rule = rule.clone();
        return;
    }
    rules.push(LayeredRule {
        source,
        origin: origin.to_string(),
        rule: rule.clone(),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(name: Option<&str>, action: &str, pattern: &str, decision: &str) -> PolicyRuleConfig {
        PolicyRuleConfig {
            name: name.map(str::to_string),
            action: action.to_string(),
            pattern: pattern.to_string(),
            decision: decision.to_string(),
            reason: None,
        }
    }

    fn layer(source: PolicySource, origin: &str, rules: Vec<PolicyRuleConfig>) -> PolicyLayer {
        PolicyLayer {
            source,
            origin: origin.to_string(),
            overlay: PolicyOverlay {
                rules,
                ..PolicyOverlay::default()
            },
        }
    }

    #[test]
    fn parses_a_policy_document_and_rejects_garbage() {
        let document = parse_policy_document(
            "[policy]\npreset = \"strict\"\n\n[[policy.rules]]\nname = \"no-env\"\naction = \"read\"\npattern = \"**/.env\"\ndecision = \"deny\"\n",
        )
        .unwrap();
        assert_eq!(document.policy.preset.as_deref(), Some("strict"));
        assert_eq!(document.policy.rules.len(), 1);
        assert_eq!(document.policy.rules[0].pattern, "**/.env");
        assert!(parse_policy_document("[policy]\npreset = ").is_err());
    }

    #[test]
    fn later_layers_override_earlier_layers_with_the_same_rule() {
        let layers = vec![
            layer(
                PolicySource::Org,
                "org.toml",
                vec![
                    rule(Some("no-secrets"), "read", "**/.env", "deny"),
                    rule(Some("no-curl"), "exec", "curl *", "deny"),
                ],
            ),
            layer(
                PolicySource::Project,
                ".tippletree/policy.toml",
                vec![rule(Some("no-curl"), "exec", "curl *", "ask")],
            ),
        ];
        let user = PolicyConfig {
            rules: vec![rule(Some("no-secrets"), "read", "**/.env", "ask")],
            ..PolicyConfig::default()
        };
        let effective = effective_policy(&layers, &user);
        assert_eq!(effective.policy.rules.len(), 2);
        let secrets = effective
            .rules
            .iter()
            .find(|entry| entry.rule.name.as_deref() == Some("no-secrets"))
            .unwrap();
        assert_eq!(secrets.source, PolicySource::User);
        assert_eq!(secrets.rule.decision, "ask");
        let curl = effective
            .rules
            .iter()
            .find(|entry| entry.rule.name.as_deref() == Some("no-curl"))
            .unwrap();
        assert_eq!(curl.source, PolicySource::Project);
        assert_eq!(curl.rule.decision, "ask");
    }

    #[test]
    fn names_rules_without_a_name_by_action_and_pattern() {
        let key = rule_key(&rule(None, "write", "src/**", "deny"));
        assert_eq!(key, "write/src/**");
        let named = rule_key(&rule(Some("  guarded  "), "write", "src/**", "deny"));
        assert_eq!(named, "name:guarded");
    }

    #[test]
    fn layer_scalars_follow_the_same_precedence() {
        let layers = vec![
            PolicyLayer {
                source: PolicySource::Org,
                origin: "org.toml".to_string(),
                overlay: PolicyOverlay {
                    preset: Some("strict".to_string()),
                    shell_allowlist_mode: Some(true),
                    shell_allowlist: Some(vec!["cargo test".to_string()]),
                    rules: Vec::new(),
                },
            },
            PolicyLayer {
                source: PolicySource::Project,
                origin: ".tippletree/policy.toml".to_string(),
                overlay: PolicyOverlay {
                    preset: Some("balanced".to_string()),
                    shell_allowlist_mode: None,
                    shell_allowlist: None,
                    rules: Vec::new(),
                },
            },
        ];
        let user = PolicyConfig {
            shell_allowlist: vec!["ls".to_string()],
            ..PolicyConfig::default()
        };
        let effective = effective_policy(&layers, &user);
        assert_eq!(effective.policy.preset, crate::PolicyPreset::Balanced);
        assert!(effective.policy.shell_allowlist_mode);
        assert_eq!(effective.policy.shell_allowlist, vec!["ls".to_string()]);
    }

    #[test]
    fn user_scalar_settings_win_over_weaker_layers() {
        let layers = vec![PolicyLayer {
            source: PolicySource::Org,
            origin: "org.toml".to_string(),
            overlay: PolicyOverlay {
                preset: Some("strict".to_string()),
                shell_allowlist_mode: Some(true),
                shell_allowlist: Some(vec!["cargo test".to_string()]),
                rules: Vec::new(),
            },
        }];
        let default_user = PolicyConfig::default();
        let untouched = effective_policy(&layers, &default_user);
        assert_eq!(untouched.policy.preset, crate::PolicyPreset::Strict);
        assert!(untouched.policy.shell_allowlist_mode);
        assert_eq!(
            untouched.policy.shell_allowlist,
            vec!["cargo test".to_string()]
        );

        let mut user = PolicyConfig::default();
        user.preset = crate::PolicyPreset::Yolo;
        user.shell_allowlist = vec!["git status".to_string()];
        let overridden = effective_policy(&layers, &user);
        assert_eq!(overridden.policy.preset, crate::PolicyPreset::Yolo);
        assert!(overridden.policy.shell_allowlist_mode);
        assert_eq!(
            overridden.policy.shell_allowlist,
            vec!["git status".to_string()]
        );
    }

    #[test]
    fn stronger_layer_allowlist_replaces_weaker_list() {
        let layers = vec![
            PolicyLayer {
                source: PolicySource::Org,
                origin: "org.toml".to_string(),
                overlay: PolicyOverlay {
                    shell_allowlist: Some(vec![
                        "cargo test".to_string(),
                        "cargo build".to_string(),
                    ]),
                    ..PolicyOverlay::default()
                },
            },
            PolicyLayer {
                source: PolicySource::Project,
                origin: ".tippletree/policy.toml".to_string(),
                overlay: PolicyOverlay {
                    shell_allowlist: Some(vec!["git status".to_string()]),
                    ..PolicyOverlay::default()
                },
            },
        ];
        let effective = effective_policy(&layers, &PolicyConfig::default());
        assert_eq!(
            effective.policy.shell_allowlist,
            vec!["git status".to_string()]
        );
    }
}
