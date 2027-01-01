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
