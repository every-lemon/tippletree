use serde_json::json;
use tipple_config::{Config, TeamConfig, TeamMemberConfig};

use crate::{Output, TeamAction, TeamArgs};

pub fn team_command(args: TeamArgs) -> Output {
    let config = match tipple_config::load() {
        Ok(config) => config,
        Err(err) => return Output::error(format!("tipple: {err}")),
    };
    match args.action.unwrap_or(TeamAction::List { json: false }) {
        TeamAction::List { json } => list_teams(&config, json),
        TeamAction::Show { name } => show_team(&config, &name),
    }
}

fn member_json(member: &TeamMemberConfig) -> serde_json::Value {
    json!({
        "name": member.name,
        "agent": if member.agent.trim().is_empty() { "general" } else { member.agent.trim() },
        "description": member.description,
        "model": member.model,
        "max_turns": member.max_turns,
    })
}

fn team_json(name: &str, team: &TeamConfig) -> serde_json::Value {
    json!({
        "name": name,
        "description": team.description,
        "members": team.members.iter().map(member_json).collect::<Vec<_>>(),
    })
}

fn list_teams(config: &Config, as_json: bool) -> Output {
    if as_json {
        let payload = json!({
            "teams": config
                .teams
                .iter()
                .map(|(name, team)| team_json(name, team))
                .collect::<Vec<_>>(),
        });
        return Output::ok(format!("{payload}\n"));
    }
    if config.teams.is_empty() {
        return Output::ok(
            "no agent teams configured (add [teams.<name>] with [[teams.<name>.members]] to config.toml)\n"
                .to_string(),
        );
    }
    let mut out = String::new();
    for (name, team) in &config.teams {
        let members = team.member_names().join(", ");
        out.push_str(&format!(
            "{name}\t{} members\t{}{}\n",
            team.members.len(),
            if team.description.trim().is_empty() {
                "(no description)"
            } else {
                team.description.trim()
            },
            if members.is_empty() {
                String::new()
            } else {
                format!("\tmembers: {members}")
            }
        ));
    }
    Output::ok(out)
}

fn show_team(config: &Config, name: &str) -> Output {
    let Some((team_name, team)) = config
        .teams
        .iter()
        .find(|(team_name, _)| team_name.eq_ignore_ascii_case(name.trim()))
    else {
        let available = if config.teams.is_empty() {
            "none".to_string()
        } else {
            config.teams.keys().cloned().collect::<Vec<_>>().join(", ")
        };
        return Output::error(format!(
            "tipple: unknown team: {name} (available: {available})"
        ));
    };
    let mut out = String::new();
    out.push_str(&format!("name: {team_name}\n"));
    out.push_str(&format!(
        "description: {}\n",
        if team.description.trim().is_empty() {
            "(none)"
        } else {
            team.description.trim()
        }
    ));
    out.push_str(&format!("members: {}\n", team.members.len()));
    for member in &team.members {
        out.push_str(&format!(
            "  - {} [{}] {}\n",
            member.name,
            if member.agent.trim().is_empty() {
                "general"
            } else {
                member.agent.trim()
            },
            if member.description.trim().is_empty() {
                "(no description)"
            } else {
                member.description.trim()
            }
        ));
        if let Some(model) = &member.model {
            out.push_str(&format!("      model: {model}\n"));
        }
        if let Some(max_turns) = member.max_turns {
            out.push_str(&format!("      max_turns: {max_turns}\n"));
        }
    }
    Output::ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn member(name: &str, agent: &str, description: &str) -> TeamMemberConfig {
        TeamMemberConfig {
            name: name.to_string(),
            agent: agent.to_string(),
            description: description.to_string(),
            model: None,
            max_turns: None,
        }
    }

    fn config_with(teams: Vec<(&str, TeamConfig)>) -> Config {
        Config {
            teams: teams
                .into_iter()
                .map(|(name, team)| (name.to_string(), team))
                .collect::<BTreeMap<_, _>>(),
            ..Config::default()
        }
    }

    fn team(description: &str, members: Vec<TeamMemberConfig>) -> TeamConfig {
        TeamConfig {
            description: description.to_string(),
            members,
        }
    }

    #[test]
    fn member_json_defaults_blank_agent_and_trims_whitespace() {
        let blank = member_json(&member("scout", "   ", "looks around"));
        assert_eq!(blank["name"], "scout");
        assert_eq!(blank["agent"], "general");
        assert_eq!(blank["description"], "looks around");
        assert!(blank["model"].is_null());
        assert!(blank["max_turns"].is_null());

        let mut trimmed = member("planner", "  planner  ", "");
        trimmed.model = Some("gpt-5".to_string());
        trimmed.max_turns = Some(4);
        let payload = member_json(&trimmed);
        assert_eq!(payload["agent"], "planner");
        assert_eq!(payload["model"], "gpt-5");
        assert_eq!(payload["max_turns"], 4);
    }

    #[test]
    fn team_json_carries_description_and_members() {
        let payload = team_json(
            "core",
            &team(
                "core crew",
                vec![member("a", "general", ""), member("b", "", "")],
            ),
        );
        assert_eq!(payload["name"], "core");
        assert_eq!(payload["description"], "core crew");
        let members = payload["members"].as_array().unwrap();
        assert_eq!(members.len(), 2);
        assert_eq!(members[0]["name"], "a");
        assert_eq!(members[1]["agent"], "general");
    }

    #[test]
    fn list_teams_as_json_wraps_teams_object() {
        let config = config_with(vec![("core", team("core crew", vec![member("a", "", "")]))]);
        let output = list_teams(&config, true);
        assert_eq!(output.code, 0);
        assert!(output.stderr.is_empty());
        let payload: serde_json::Value = serde_json::from_str(&output.stdout).unwrap();
        let teams = payload["teams"].as_array().unwrap();
        assert_eq!(teams.len(), 1);
        assert_eq!(teams[0]["name"], "core");
        assert_eq!(teams[0]["description"], "core crew");
        assert_eq!(teams[0]["members"][0]["name"], "a");
    }

    #[test]
    fn list_teams_as_json_is_empty_object_when_no_teams() {
        let output = list_teams(&Config::default(), true);
        assert_eq!(output.code, 0);
        let payload: serde_json::Value = serde_json::from_str(&output.stdout).unwrap();
        assert!(payload["teams"].as_array().unwrap().is_empty());
    }

    #[test]
    fn list_teams_text_explains_when_none_configured() {
        let output = list_teams(&Config::default(), false);
        assert_eq!(output.code, 0);
        assert_eq!(
            output.stdout,
            "no agent teams configured (add [teams.<name>] with [[teams.<name>.members]] to config.toml)\n"
        );
    }

    #[test]
    fn list_teams_text_shows_counts_descriptions_and_member_names() {
        let config = config_with(vec![
            (
                "core",
                team(
                    "  core crew  ",
                    vec![member("alpha", "", ""), member("beta", "", "")],
                ),
            ),
            ("empty", team("   ", vec![])),
        ]);
        let output = list_teams(&config, false);
        assert_eq!(output.code, 0);
        assert_eq!(
            output.stdout,
            "core\t2 members\tcore crew\tmembers: alpha, beta\nempty\t0 members\t(no description)\n"
        );
    }

    #[test]
    fn show_team_matches_name_case_insensitively_and_trims_input() {
        let config = config_with(vec![(
            "Core",
            team(" core crew ", vec![member("alpha", "", "leads the review")]),
        )]);
        let output = show_team(&config, "  core  ");
        assert_eq!(output.code, 0);
        assert_eq!(
            output.stdout,
            "name: Core\ndescription: core crew\nmembers: 1\n  - alpha [general] leads the review\n"
        );
    }

    #[test]
    fn show_team_prints_model_and_max_turns_when_set() {
        let mut configured = member("alpha", " planner ", "plans");
        configured.model = Some("gpt-5".to_string());
        configured.max_turns = Some(6);
        let blank = member("beta", "", "  ");
        let config = config_with(vec![("core", team("", vec![configured, blank]))]);
        let output = show_team(&config, "core");
        assert_eq!(output.code, 0);
        assert_eq!(
            output.stdout,
            "name: core\ndescription: (none)\nmembers: 2\n  - alpha [planner] plans\n      model: gpt-5\n      max_turns: 6\n  - beta [general] (no description)\n"
        );
    }

    #[test]
    fn show_team_unknown_lists_available_teams() {
        let config = config_with(vec![("core", team("", vec![])), ("ops", team("", vec![]))]);
        let output = show_team(&config, "missing");
        assert_eq!(output.code, 1);
        assert!(output.stdout.is_empty());
        assert_eq!(
            output.stderr,
            "tipple: unknown team: missing (available: core, ops)\n"
        );
    }

    #[test]
    fn show_team_unknown_reports_none_when_no_teams_configured() {
        let output = show_team(&Config::default(), "missing");
        assert_eq!(output.code, 1);
        assert_eq!(
            output.stderr,
            "tipple: unknown team: missing (available: none)\n"
        );
    }

    #[test]
    fn team_action_list_defaults_to_text_output() {
        let config = config_with(vec![("core", team("core crew", vec![]))]);
        let action = TeamAction::List { json: false };
        let output = match action {
            TeamAction::List { json } => list_teams(&config, json),
            TeamAction::Show { name } => show_team(&config, &name),
        };
        assert_eq!(output.code, 0);
        assert_eq!(output.stdout, "core\t0 members\tcore crew\n");
    }
}
