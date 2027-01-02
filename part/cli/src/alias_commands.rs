use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::Path;

use clap::CommandFactory;

use crate::{AliasAction, AliasArgs, Cli, Output};

const MAX_ALIAS_DEPTH: usize = 8;
const VALUE_FLAGS: [&str; 5] = ["--agent", "--theme", "--cwd", "--log-level", "--profile"];

pub fn command_position(args: &[OsString]) -> Option<usize> {
    let mut index = 1;
    while index < args.len() {
        let text = args[index].to_str()?;
        if text == "--" {
            return None;
        }
        if text.starts_with('-') {
            if VALUE_FLAGS.contains(&text) {
                index += 2;
                continue;
            }
            index += 1;
            continue;
        }
        return Some(index);
    }
    None
}

pub fn expand_aliases_in(
    args: Vec<OsString>,
    aliases: &BTreeMap<String, String>,
) -> Result<Vec<OsString>, String> {
    if aliases.is_empty() {
        return Ok(args);
    }
    let mut args = args;
    let mut seen: Vec<String> = Vec::new();
    loop {
        let Some(index) = command_position(&args) else {
            break;
        };
        let name = args[index].to_string_lossy().into_owned();
        let Some(expansion) = aliases.get(&name) else {
            break;
        };
        seen.push(name.clone());
        if seen.iter().filter(|entry| *entry == &name).count() > 1 {
            return Err(format!("alias loop detected: {}", seen.join(" -> ")));
        }
        if seen.len() > MAX_ALIAS_DEPTH {
            return Err(format!("alias chain too deep: {}", seen.join(" -> ")));
        }
        let replacement: Vec<OsString> = expansion.split_whitespace().map(OsString::from).collect();
        if replacement.is_empty() {
            return Err(format!("alias `{name}` expands to nothing"));
        }
        args.splice(index..=index, replacement);
    }
    Ok(args)
}

pub fn expand_aliases(args: Vec<OsString>) -> Result<Vec<OsString>, String> {
    match tipple_config::load() {
        Ok(config) => expand_aliases_in(args, &config.aliases),
        Err(_) => Ok(args),
    }
}

pub fn is_builtin_command(name: &str) -> bool {
    Cli::command()
        .get_subcommands()
        .any(|sub| sub.get_name() == name || sub.get_all_aliases().any(|alias| alias == name))
}

pub fn validate_alias_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("alias name cannot be empty".to_string());
    }
    if name.starts_with('-') {
        return Err(format!("alias name `{name}` cannot start with `-`"));
    }
    if !name
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
    {
        return Err(format!(
            "alias name `{name}` may only use letters, digits, `-`, and `_`"
        ));
    }
    if is_builtin_command(name) {
        return Err(format!(
            "`{name}` is a built-in tipple command and cannot be aliased"
        ));
    }
    Ok(())
}

pub fn check_alias_cycle(aliases: &BTreeMap<String, String>, name: &str) -> Result<(), String> {
    let mut current = name.to_string();
    let mut seen = vec![current.clone()];
    while let Some(value) = aliases.get(&current) {
        let Some(next) = value.split_whitespace().next() else {
            break;
        };
        if seen.iter().any(|entry| entry == next) {
            seen.push(next.to_string());
            return Err(format!("alias loop detected: {}", seen.join(" -> ")));
        }
        seen.push(next.to_string());
        if seen.len() > MAX_ALIAS_DEPTH {
            return Err(format!("alias chain too deep: {}", seen.join(" -> ")));
        }
        current = next.to_string();
    }
    Ok(())
}

pub fn load_aliases(path: &Path) -> Result<BTreeMap<String, String>, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(err) => return Err(format!("{}: {err}", path.display())),
    };
    let value: toml::Value = match toml::from_str(&text) {
        Ok(value) => value,
        Err(err) => return Err(format!("{}: {err}", path.display())),
    };
    let mut aliases = BTreeMap::new();
    if let Some(table) = value.get("aliases").and_then(|entry| entry.as_table()) {
        for (name, command) in table {
            if let Some(command) = command.as_str() {
                aliases.insert(name.clone(), command.to_string());
            }
        }
    }
    Ok(aliases)
}

fn edit_config<F>(path: &Path, edit: F) -> Result<(), String>
where
    F: FnOnce(&mut toml::Table) -> Result<(), String>,
{
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => return Err(format!("{}: {err}", path.display())),
    };
    let mut root: toml::Value = if text.trim().is_empty() {
        toml::Value::Table(toml::Table::new())
    } else {
        toml::from_str(&text).map_err(|err| format!("{}: {err}", path.display()))?
    };
    let table = root
        .as_table_mut()
        .ok_or_else(|| format!("{}: expected a TOML table", path.display()))?;
    edit(table)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|err| format!("{}: {err}", parent.display()))?;
    }
    let rendered = toml::to_string_pretty(&root).map_err(|err| err.to_string())?;
    std::fs::write(path, rendered).map_err(|err| format!("{}: {err}", path.display()))?;
    Ok(())
}

pub fn list_aliases(path: &Path, json: bool) -> Output {
    let aliases = match load_aliases(path) {
        Ok(aliases) => aliases,
        Err(err) => return Output::error(format!("tipple alias: {err}")),
    };
    if json {
        let mut map = serde_json::Map::new();
        for (name, command) in &aliases {
            map.insert(name.clone(), serde_json::Value::String(command.clone()));
        }
        let value = serde_json::json!({ "aliases": serde_json::Value::Object(map) });
        return Output::ok(
            serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".to_string()),
        );
    }
    if aliases.is_empty() {
        return Output::ok("No aliases defined".to_string());
    }
    let mut out = String::new();
    for (name, command) in &aliases {
        out.push_str(&format!("{name} = {command}\n"));
    }
    Output::ok(out.trim_end().to_string())
}

pub fn set_alias(path: &Path, name: &str, command: &str) -> Output {
    let name = name.trim();
    if let Err(err) = validate_alias_name(name) {
        return Output::usage(format!("tipple alias: {err}"));
    }
    let command = command.trim();
    if command.is_empty() {
        return Output::usage(format!("tipple alias: alias `{name}` needs a command line"));
    }
    let mut aliases = match load_aliases(path) {
        Ok(aliases) => aliases,
        Err(err) => return Output::error(format!("tipple alias: {err}")),
    };
    aliases.insert(name.to_string(), command.to_string());
    if let Err(err) = check_alias_cycle(&aliases, name) {
        return Output::usage(format!("tipple alias: {err}"));
    }
    let command_value = command.to_string();
    let alias_name = name.to_string();
    if let Err(err) = edit_config(path, move |table| {
        let aliases = table
            .entry("aliases".to_string())
            .or_insert_with(|| toml::Value::Table(toml::Table::new()));
        let aliases = aliases
            .as_table_mut()
            .ok_or_else(|| "`aliases` must be a table".to_string())?;
        aliases.insert(alias_name, toml::Value::String(command_value));
        Ok(())
    }) {
        return Output::error(format!("tipple alias: {err}"));
    }
    Output::ok(format!("{name} = {command}"))
}

pub fn remove_alias(path: &Path, name: &str) -> Output {
    let name = name.trim();
    let mut aliases = match load_aliases(path) {
        Ok(aliases) => aliases,
        Err(err) => return Output::error(format!("tipple alias: {err}")),
    };
    if aliases.remove(name).is_none() {
        return Output::error(format!("tipple alias: no alias named `{name}`"));
    }
    let alias_name = name.to_string();
    if let Err(err) = edit_config(path, move |table| {
        if let Some(toml::Value::Table(aliases)) = table.get_mut("aliases") {
            aliases.remove(&alias_name);
            if aliases.is_empty() {
                table.remove("aliases");
            }
        }
        Ok(())
    }) {
        return Output::error(format!("tipple alias: {err}"));
    }
    Output::ok(format!("removed alias `{name}`"))
}

pub fn run_action_with_path(action: AliasAction, path: &Path) -> Output {
    match action {
        AliasAction::List { json } => list_aliases(path, json),
        AliasAction::Set { name, command } => set_alias(path, &name, &command.join(" ")),
        AliasAction::Rm { name } => remove_alias(path, &name),
    }
}

pub fn alias_command(args: AliasArgs) -> Output {
    let path = tipple_config::paths().config_file;
    let action = args.action.unwrap_or(AliasAction::List { json: false });
    run_action_with_path(action, &path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    fn aliases(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(name, command)| (name.to_string(), command.to_string()))
            .collect()
    }

    fn temp_path(label: &str) -> std::path::PathBuf {
        let id = std::process::id();
        let dir = std::env::temp_dir().join(format!("tipple-alias-{label}-{id}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("config.toml")
    }

    #[test]
    fn expands_alias_before_dispatch() {
        let expanded = expand_aliases_in(
            args(&["tipple", "st", "--limit", "5"]),
            &aliases(&[("st", "stats --json")]),
        )
        .unwrap();
        assert_eq!(
            expanded,
            args(&["tipple", "stats", "--json", "--limit", "5"])
        );
    }

    #[test]
    fn skips_global_flags_before_the_command() {
        let expanded = expand_aliases_in(
            args(&["tipple", "--cwd", "/tmp", "--safe", "st"]),
            &aliases(&[("st", "stats")]),
        )
        .unwrap();
        assert_eq!(
            expanded,
            args(&["tipple", "--cwd", "/tmp", "--safe", "stats"])
        );
    }

    #[test]
    fn leaves_unknown_tokens_and_non_alias_commands_alone() {
        let map = aliases(&[("st", "stats")]);
        assert_eq!(
            expand_aliases_in(args(&["tipple", "stats", "st"]), &map).unwrap(),
            args(&["tipple", "stats", "st"])
        );
        assert_eq!(
            expand_aliases_in(args(&["tipple", "--help"]), &map).unwrap(),
            args(&["tipple", "--help"])
        );
    }

    #[test]
    fn rejects_self_reference_and_loops() {
        let self_ref = expand_aliases_in(args(&["tipple", "st"]), &aliases(&[("st", "st --json")]));
        let err = self_ref.unwrap_err();
        assert!(err.contains("alias loop detected"), "{err}");

        let looped = expand_aliases_in(
            args(&["tipple", "a"]),
            &aliases(&[("a", "b --x"), ("b", "a --y")]),
        );
        let err = looped.unwrap_err();
        assert!(err.contains("alias loop detected"), "{err}");
    }

    #[test]
    fn set_validates_against_builtins_and_cycles() {
        let path = temp_path("validate");
        let output = set_alias(&path, "stats", "stats --json");
        assert_ne!(output.code, 0);
        assert!(output.stderr.contains("built-in"), "{}", output.stderr);

        let output = set_alias(&path, "--weird", "stats");
        assert_ne!(output.code, 0);

        let output = set_alias(&path, "loop", "loop --json");
        assert_ne!(output.code, 0);
        assert!(output.stderr.contains("alias loop"), "{}", output.stderr);
        assert!(load_aliases(&path).unwrap().is_empty());
    }

    #[test]
    fn set_list_and_remove_round_trip() {
        let path = temp_path("roundtrip");
        let output = set_alias(&path, "st", "stats --json");
        assert_eq!(output.code, 0, "{}", output.stderr);
        let list = list_aliases(&path, false);
        assert_eq!(list.stdout, "st = stats --json");
        let json = list_aliases(&path, true);
        let value: serde_json::Value = serde_json::from_str(&json.stdout).unwrap();
        assert_eq!(value["aliases"]["st"], "stats --json");

        let output = remove_alias(&path, "st");
        assert_eq!(output.code, 0, "{}", output.stderr);
        assert!(load_aliases(&path).unwrap().is_empty());

        let output = remove_alias(&path, "st");
        assert_ne!(output.code, 0);
        assert!(
            output.stderr.contains("no alias named"),
            "{}",
            output.stderr
        );
    }

    #[test]
    fn set_rejects_chains_into_each_other() {
        let path = temp_path("chain");
        assert_eq!(set_alias(&path, "a", "b --x").code, 0);
        let output = set_alias(&path, "b", "a --y");
        assert_ne!(output.code, 0);
        assert!(output.stderr.contains("alias loop"), "{}", output.stderr);
        assert_eq!(load_aliases(&path).unwrap().len(), 1);
    }
}
