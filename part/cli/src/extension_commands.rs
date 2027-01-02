use std::fmt::Write as _;
use std::path::PathBuf;

use crate::{Output, PluginsAction, PluginsArgs, SkillsAction};

fn config_dir() -> PathBuf {
    tipple_config::paths().config_dir
}

fn short_commit(commit: &str) -> String {
    commit.chars().take(12).collect()
}

pub fn skills_action(action: SkillsAction) -> Option<Output> {
    match action {
        SkillsAction::List => None,
        SkillsAction::Show { name } => {
            let _ = name;
            None
        }
        SkillsAction::Add {
            url,
            git_ref,
            force,
        } => Some(add_skills(&url, git_ref.as_deref(), force)),
        SkillsAction::Remove { name } => Some(remove_skill(&name)),
        SkillsAction::Update { name } => Some(update_skills(name.as_deref())),
    }
}

fn add_skills(url: &str, git_ref: Option<&str>, force: bool) -> Output {
    match tipple_config::install_skill_repo(&config_dir(), url, git_ref, force) {
        Ok(outcomes) => {
            let mut out = String::new();
            for outcome in outcomes {
                let _ = writeln!(
                    out,
                    "installed skill {} at {} ({})",
                    outcome.name,
                    short_commit(&outcome.commit),
                    outcome.installed_dir.display()
                );
            }
            Output::ok(out)
        }
        Err(err) => Output::error(format!("tipple skills: {err}")),
    }
}

fn remove_skill(name: &str) -> Output {
    match tipple_config::remove_skill(&config_dir(), name) {
        Ok(message) => Output::ok(format!("{message}\n")),
        Err(err) => Output::error(format!("tipple skills: {err}")),
    }
}

fn update_skills(name: Option<&str>) -> Output {
    let results = tipple_config::update_skill(&config_dir(), name);
    if results.is_empty() {
        return Output::ok("no installed skills to update\n".to_string());
    }
    let mut out = String::new();
    let mut failed = false;
    for result in results {
        match result {
            Ok(outcome) => {
                let _ = writeln!(
                    out,
                    "updated skill {} to {}",
                    outcome.name,
                    short_commit(&outcome.commit)
                );
            }
            Err(err) => {
                failed = true;
                let _ = writeln!(out, "failed: {err}");
            }
        }
    }
    if failed {
        Output {
            stdout: String::new(),
            stderr: format!("tipple skills: {out}"),
            code: 1,
        }
    } else {
        Output::ok(out)
    }
}

pub fn format_plugins(plugins: &[tipple_config::PluginSummary]) -> String {
    if plugins.is_empty() {
        return "no plugins installed\n".to_string();
    }
    let mut out = String::new();
    for plugin in plugins {
        let state = if plugin.enabled {
            "enabled"
        } else {
            "disabled"
        };
        let skills = plugin
            .skills_dir
            .as_ref()
            .map(|dir| dir.display().to_string())
            .unwrap_or_else(|| "none".to_string());
        let _ = writeln!(
            out,
            "{}  {}  v{}  {} at {}  skills={}  hooks={}",
            plugin.name,
            state,
            plugin.version,
            plugin.source,
            short_commit(&plugin.commit),
            skills,
            plugin.hook_count
        );
        if let Some(error) = &plugin.error {
            let _ = writeln!(out, "  manifest error: {error}");
        }
    }
    out
}

fn add_plugin(url: &str, git_ref: Option<&str>, force: bool) -> Output {
    match tipple_config::install_plugin_repo(&config_dir(), url, git_ref, force) {
        Ok(outcome) => Output::ok(format!(
            "installed plugin {} v{} at {} ({})\n",
            outcome.name,
            outcome.version,
            short_commit(&outcome.commit),
            outcome.installed_dir.display()
        )),
        Err(err) => Output::error(format!("tipple plugins: {err}")),
    }
}

fn plugins_list() -> Output {
    match tipple_config::list_plugins(&config_dir()) {
        Ok(plugins) => Output::ok(format_plugins(&plugins)),
        Err(err) => Output::error(format!("tipple plugins: {err}")),
    }
}

fn plugin_enable(name: &str, enable: bool) -> Output {
    match tipple_config::set_plugin_enabled(&config_dir(), name, enable) {
        Ok(message) => Output::ok(format!("{message}\n")),
        Err(err) => Output::error(format!("tipple plugins: {err}")),
    }
}

fn plugin_remove(name: &str) -> Output {
    match tipple_config::remove_plugin(&config_dir(), name) {
        Ok(message) => Output::ok(format!("{message}\n")),
        Err(err) => Output::error(format!("tipple plugins: {err}")),
    }
}

pub async fn plugins_command(args: PluginsArgs) -> Output {
    match args.action.unwrap_or(PluginsAction::List) {
        PluginsAction::List => plugins_list(),
        PluginsAction::Add {
            url,
            git_ref,
            force,
        } => add_plugin(&url, git_ref.as_deref(), force),
        PluginsAction::Remove { name } => plugin_remove(&name),
        PluginsAction::Enable { name } => plugin_enable(&name, true),
        PluginsAction::Disable { name } => plugin_enable(&name, false),
        PluginsAction::Validate { dir, json } => {
            crate::marketplace_author::plugins_validate(&dir, json)
        }
        PluginsAction::Pack { dir, output, json } => {
            crate::marketplace_author::plugins_pack(&dir, output.as_deref(), json)
        }
        PluginsAction::Search { query, index, json } => {
            crate::marketplace_commands::marketplace_search(
                query.as_deref(),
                index.as_deref(),
                json,
            )
            .await
        }
        PluginsAction::Verify {
            index,
            public_key,
            json,
        } => {
            crate::marketplace_commands::marketplace_verify(
                index.as_deref(),
                public_key.as_deref(),
                json,
            )
            .await
        }
        PluginsAction::Update { name, index, json } => {
            crate::marketplace_install::marketplace_update(name.as_deref(), index.as_deref(), json)
                .await
        }
        PluginsAction::Install {
            name,
            index,
            force,
            json,
        } => {
            crate::marketplace_install::marketplace_install(&name, index.as_deref(), force, json)
                .await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plugin(name: &str, enabled: bool) -> tipple_config::PluginSummary {
        tipple_config::PluginSummary {
            name: name.to_string(),
            version: "1.2.3".to_string(),
            enabled,
            source: "github:owner/repo".to_string(),
            commit: "abcdef1234567890".to_string(),
            skills_dir: None,
            hook_count: 0,
            error: None,
        }
    }

    #[test]
    fn short_commit_truncates_to_twelve_characters() {
        assert_eq!(short_commit("abcdef1234567890"), "abcdef123456");
        assert_eq!(short_commit("abc"), "abc");
        assert_eq!(short_commit(""), "");
    }

    #[test]
    fn format_plugins_reports_when_empty() {
        assert_eq!(format_plugins(&[]), "no plugins installed\n");
    }

    #[test]
    fn format_plugins_renders_state_source_and_skills() {
        let mut first = plugin("alpha", true);
        first.skills_dir = Some(PathBuf::from("/plugins/alpha/skills"));
        first.hook_count = 2;
        let second = plugin("beta", false);
        let text = format_plugins(&[first, second]);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines[0],
            "alpha  enabled  v1.2.3  github:owner/repo at abcdef123456  skills=/plugins/alpha/skills  hooks=2"
        );
        assert_eq!(
            lines[1],
            "beta  disabled  v1.2.3  github:owner/repo at abcdef123456  skills=none  hooks=0"
        );
    }

    #[test]
    fn format_plugins_appends_manifest_error_line() {
        let mut broken = plugin("broken", false);
        broken.error = Some("missing plugin.toml".to_string());
        let text = format_plugins(&[broken]);
        assert!(text.contains("  manifest error: missing plugin.toml\n"));
    }

    #[test]
    fn list_and_show_skills_actions_defer_to_the_skills_command() {
        assert!(skills_action(SkillsAction::List).is_none());
        assert!(skills_action(SkillsAction::Show {
            name: "demo".to_string()
        })
        .is_none());
    }
}
