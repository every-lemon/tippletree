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
    let document = toml::from_str::<PolicyDocument>(text).map_err(|err| err.to_string())?;
    if let Some(preset) = document.policy.preset.as_deref() {
        if crate::PolicyPreset::parse(preset).is_none() {
            return Err(format!(
                "unknown policy preset `{preset}`: expected strict, balanced, or yolo"
            ));
        }
    }
    Ok(document)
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

pub fn read_layer(path: &Path, source: PolicySource) -> Result<PolicyLayer, String> {
    let text = std::fs::read_to_string(path).map_err(|err| format!("{}: {err}", path.display()))?;
    let overlay =
        parse_policy_overlay(&text).map_err(|err| format!("{}: {err}", path.display()))?;
    Ok(PolicyLayer {
        source,
        origin: path.display().to_string(),
        overlay,
    })
}

pub fn load_layers(config_dir: &Path, cwd: &Path) -> Result<Vec<PolicyLayer>, String> {
    let mut layers = Vec::new();
    let org = org_policy_path(config_dir);
    if org.is_file() {
        layers.push(read_layer(&org, PolicySource::Org)?);
    }
    if let Some(project) = find_project_policy(cwd) {
        layers.push(read_layer(&project, PolicySource::Project)?);
    }
    Ok(layers)
}

pub const ORG_POLICY_LAST_GOOD_FILE: &str = "org.last-good.toml";

pub fn org_policy_last_good_path(state_dir: &Path) -> PathBuf {
    state_dir.join(POLICY_DIR).join(ORG_POLICY_LAST_GOOD_FILE)
}

fn org_layer(
    config_dir: &Path,
    last_good: &Path,
    warnings: &mut Vec<String>,
) -> Option<PolicyLayer> {
    let org = org_policy_path(config_dir);
    let good = read_layer(last_good, PolicySource::Org).ok();
    if org.is_file() {
        match read_layer(&org, PolicySource::Org) {
            Ok(layer) => {
                if let Some(parent) = last_good.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let _ = std::fs::copy(&org, last_good);
                return Some(layer);
            }
            Err(err) => {
                if let Some(layer) = good {
                    warnings.push(format!(
                        "org policy {err} is not usable; keeping the last good org policy from {}",
                        last_good.display()
                    ));
                    return Some(layer);
                }
                warnings.push(format!(
                    "ignoring org policy {err}: no last good copy at {}",
                    last_good.display()
                ));
                return None;
            }
        }
    }
    if let Some(layer) = good {
        warnings.push(format!(
            "org policy {} is missing; keeping the last good org policy from it (delete {} to drop the org policy)",
            org.display(),
            last_good.display()
        ));
        return Some(layer);
    }
    None
}

pub fn layered_policy_with_warnings(
    user: &PolicyConfig,
    config_dir: &Path,
    last_good: &Path,
    cwd: &Path,
) -> (EffectivePolicy, Vec<String>) {
    let mut layers = Vec::new();
    let mut warnings = Vec::new();
    if let Some(layer) = org_layer(config_dir, last_good, &mut warnings) {
        layers.push(layer);
    }
    if let Some(project) = find_project_policy(cwd) {
        match read_layer(&project, PolicySource::Project) {
            Ok(layer) => layers.push(layer),
            Err(err) => warnings.push(format!("ignoring project policy {err}")),
        }
    }
    (effective_policy(&layers, user), warnings)
}

pub fn effective_config_policy(user: &PolicyConfig, cwd: &Path) -> EffectivePolicy {
    let paths = crate::paths();
    let last_good = org_policy_last_good_path(&paths.state_dir);
    let (policy, warnings) = layered_policy_with_warnings(user, &paths.config_dir, &last_good, cwd);
    for warning in warnings {
        eprintln!("warning: {warning}");
    }
    policy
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

    fn policy_temp_root(label: &str) -> std::path::PathBuf {
        let root =
            std::env::temp_dir().join(format!("tipple-policy-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn load_layers_reads_the_org_and_project_documents() {
        let root = policy_temp_root("load");
        let config_dir = root.join("config");
        let project = root.join("repo");
        std::fs::create_dir_all(org_policy_path(&config_dir).parent().unwrap()).unwrap();
        std::fs::create_dir_all(project.join(crate::PROJECT_DIR)).unwrap();
        std::fs::write(
            org_policy_path(&config_dir),
            "[policy]\npreset = \"strict\"\n",
        )
        .unwrap();
        std::fs::write(
            project_policy_path(&project),
            "[[policy.rules]]\naction = \"exec\"\npattern = \"curl *\"\ndecision = \"deny\"\n",
        )
        .unwrap();
        let layers = load_layers(&config_dir, &project.join("src")).unwrap();
        assert_eq!(layers.len(), 2);
        assert_eq!(layers[0].source, PolicySource::Org);
        assert_eq!(layers[1].source, PolicySource::Project);
        assert_eq!(layers[0].overlay.preset.as_deref(), Some("strict"));
        assert_eq!(layers[1].overlay.rules.len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_malformed_policy_layer_is_skipped_with_a_warning() {
        let root = policy_temp_root("warn");
        let config_dir = root.join("config");
        let project = root.join("repo");
        std::fs::create_dir_all(org_policy_path(&config_dir).parent().unwrap()).unwrap();
        std::fs::create_dir_all(project.join(crate::PROJECT_DIR)).unwrap();
        std::fs::write(org_policy_path(&config_dir), "[policy]\npreset = ").unwrap();
        std::fs::write(
            project_policy_path(&project),
            "[[policy.rules]]\naction = \"exec\"\npattern = \"curl *\"\ndecision = \"deny\"\n",
        )
        .unwrap();
        let user = PolicyConfig {
            rules: vec![rule(Some("keep-me"), "write", "src/**", "allow")],
            ..PolicyConfig::default()
        };
        let last_good = org_policy_last_good_path(&root.join("state"));
        let (effective, warnings) =
            layered_policy_with_warnings(&user, &config_dir, &last_good, &project);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("org.toml"), "{:?}", warnings[0]);
        let patterns: Vec<&str> = effective
            .rules
            .iter()
            .map(|entry| entry.rule.pattern.as_str())
            .collect();
        assert_eq!(patterns, vec!["curl *", "src/**"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    fn org_policy_fixture(
        label: &str,
    ) -> (std::path::PathBuf, std::path::PathBuf, std::path::PathBuf) {
        let root = policy_temp_root(label);
        let config_dir = root.join("config");
        let last_good = org_policy_last_good_path(&root.join("state"));
        std::fs::create_dir_all(org_policy_path(&config_dir).parent().unwrap()).unwrap();
        std::fs::write(
            org_policy_path(&config_dir),
            "[[policy.rules]]\nname = \"no-env\"\naction = \"read\"\npattern = \"**/.env\"\ndecision = \"deny\"\n",
        )
        .unwrap();
        let (_, warnings) =
            layered_policy_with_warnings(&PolicyConfig::default(), &config_dir, &last_good, &root);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(
            last_good.is_file(),
            "the good org policy should be remembered"
        );
        (root, config_dir, last_good)
    }

    fn org_rule_names(effective: &EffectivePolicy) -> Vec<String> {
        effective
            .rules
            .iter()
            .filter(|entry| entry.source == PolicySource::Org)
            .filter_map(|entry| entry.rule.name.clone())
            .collect()
    }

    #[test]
    fn a_missing_org_policy_after_a_good_one_keeps_enforcing_it() {
        let (root, config_dir, last_good) = org_policy_fixture("missing");
        std::fs::remove_file(org_policy_path(&config_dir)).unwrap();
        let (effective, warnings) =
            layered_policy_with_warnings(&PolicyConfig::default(), &config_dir, &last_good, &root);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("missing"), "{:?}", warnings[0]);
        assert_eq!(org_rule_names(&effective), vec!["no-env".to_string()]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_corrupt_org_policy_keeps_the_last_good_one() {
        let (root, config_dir, last_good) = org_policy_fixture("corrupt");
        std::fs::write(org_policy_path(&config_dir), b"\x00\x01not toml").unwrap();
        let (effective, warnings) =
            layered_policy_with_warnings(&PolicyConfig::default(), &config_dir, &last_good, &root);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("last good org policy"),
            "{:?}",
            warnings[0]
        );
        assert_eq!(org_rule_names(&effective), vec!["no-env".to_string()]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_unparsable_org_policy_keeps_the_last_good_one() {
        let (root, config_dir, last_good) = org_policy_fixture("unparsable");
        std::fs::write(
            org_policy_path(&config_dir),
            "[policy]\nrules = \"not a list\"\n",
        )
        .unwrap();
        let (effective, warnings) =
            layered_policy_with_warnings(&PolicyConfig::default(), &config_dir, &last_good, &root);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("last good org policy"),
            "{:?}",
            warnings[0]
        );
        assert_eq!(org_rule_names(&effective), vec!["no-env".to_string()]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn load_layers_reports_a_malformed_org_document() {
        let root = policy_temp_root("bad");
        let config_dir = root.join("config");
        std::fs::create_dir_all(org_policy_path(&config_dir).parent().unwrap()).unwrap();
        std::fs::write(org_policy_path(&config_dir), "[policy]\npreset = ").unwrap();
        let err = load_layers(&config_dir, &root).unwrap_err();
        assert!(err.contains("org.toml"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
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
        let err = parse_policy_document("[policy]\npreset = \"strcit\"\n").unwrap_err();
        assert!(err.contains("unknown policy preset `strcit`"), "{err}");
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
    fn user_scalars_win_over_layer_scalars_when_the_user_set_them() {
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
        let user = PolicyConfig {
            preset: crate::PolicyPreset::Yolo,
            shell_allowlist: vec!["ls".to_string()],
            ..PolicyConfig::default()
        };
        let effective = effective_policy(&layers, &user);
        assert_eq!(effective.policy.preset, crate::PolicyPreset::Yolo);
        assert_eq!(effective.policy.shell_allowlist, vec!["ls".to_string()]);
        assert!(effective.policy.shell_allowlist_mode);
    }

    #[test]
    fn default_user_scalars_do_not_clobber_layer_values() {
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
        let effective = effective_policy(&layers, &PolicyConfig::default());
        assert_eq!(effective.policy.preset, crate::PolicyPreset::Strict);
        assert!(effective.policy.shell_allowlist_mode);
        assert_eq!(
            effective.policy.shell_allowlist,
            vec!["cargo test".to_string()]
        );
    }

    #[test]
    fn project_layer_scalar_beats_the_org_layer() {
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
        let effective = effective_policy(&layers, &PolicyConfig::default());
        assert_eq!(effective.policy.preset, crate::PolicyPreset::Balanced);
        assert!(effective.policy.shell_allowlist_mode);
        assert_eq!(
            effective.policy.shell_allowlist,
            vec!["cargo test".to_string()]
        );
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
