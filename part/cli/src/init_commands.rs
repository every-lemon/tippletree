use std::fs;
use std::path::{Path, PathBuf};

use crate::InitArgs;

fn normalize_path(path: PathBuf) -> PathBuf {
    path.components()
        .filter(|component| !matches!(component, std::path::Component::CurDir))
        .collect()
}

fn ensure_dir(path: &Path, created: &mut Vec<String>) -> Result<(), String> {
    if path.is_dir() {
        return Ok(());
    }
    fs::create_dir_all(path).map_err(|err| format!("cannot create {}: {err}", path.display()))?;
    created.push(format!("{}", path.display()));
    Ok(())
}

fn ensure_file(
    path: &Path,
    content: &str,
    force: bool,
    created: &mut Vec<String>,
    skipped: &mut Vec<String>,
) -> Result<(), String> {
    if path.exists() && !force {
        skipped.push(format!("{}", path.display()));
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        ensure_dir(parent, created)?;
    }
    let existed = path.exists();
    fs::write(path, content).map_err(|err| format!("cannot write {}: {err}", path.display()))?;
    created.push(format!(
        "{}{}",
        path.display(),
        if existed { " (overwritten)" } else { "" }
    ));
    Ok(())
}

pub fn init_command(args: InitArgs) -> crate::Output {
    match run_init(&args) {
        Ok(out) => crate::Output::ok(out),
        Err(err) => crate::Output::error(format!("tipple init: {err}")),
    }
}

fn run_init(args: &InitArgs) -> Result<String, String> {
    let mut created = Vec::new();
    let mut skipped = Vec::new();
    if args.global {
        let paths = tipple_config::paths();
        let root = &paths.config_dir;
        ensure_dir(&root.join("agents"), &mut created)?;
        ensure_dir(&root.join("commands"), &mut created)?;
        ensure_dir(&root.join("skills"), &mut created)?;
        ensure_file(
            &root.join("TIPPLE.md"),
            "# Global instructions\n\nAdd standing instructions for every TippleTree session here.\n",
            args.force,
            &mut created,
            &mut skipped,
        )?;
        if !paths.config_file.exists() || args.force {
            let template = tipple_config::Config::default();
            let body = toml::to_string_pretty(&template)
                .map_err(|err| format!("cannot render config template: {err}"))?;
            ensure_file(
                &paths.config_file,
                &body,
                args.force,
                &mut created,
                &mut skipped,
            )?;
        }
    } else {
        let root = if args.path.is_absolute() {
            args.path.clone()
        } else {
            normalize_path(
                std::env::current_dir()
                    .unwrap_or_else(|_| PathBuf::from("."))
                    .join(&args.path),
            )
        };
        fs::create_dir_all(&root)
            .map_err(|err| format!("cannot create {}: {err}", root.display()))?;
        let scope = root.join(".tippletree");
        ensure_dir(&scope.join("agents"), &mut created)?;
        ensure_dir(&scope.join("commands"), &mut created)?;
        ensure_dir(&scope.join("skills"), &mut created)?;
        ensure_file(
            &scope.join("memory.md"),
            "# Project memory\n",
            args.force,
            &mut created,
            &mut skipped,
        )?;
        ensure_file(
            &scope.join("env.md"),
            "# Environment recipes\n\n## Setup\nDescribe how to prepare this environment.\n\n```sh\n```\n\n## Test\nDescribe how to run the test suite.\n\n```sh\n```\n",
            args.force,
            &mut created,
            &mut skipped,
        )?;
        ensure_file(
            &root.join("TIPPLE.md"),
            "# Project instructions\n\nDescribe build commands, conventions, and constraints for this workspace.\n",
            args.force,
            &mut created,
            &mut skipped,
        )?;
    }
    let mut out = String::new();
    if args.global {
        out.push_str("initialized global TippleTree configuration\n");
    } else {
        out.push_str("initialized TippleTree project\n");
    }
    for path in &created {
        out.push_str(&format!("created {path}\n"));
    }
    for path in &skipped {
        out.push_str(&format!("kept existing {path}\n"));
    }
    out.push_str(
        "templates: see examples/ in https://github.com/every-lemon/tippletree for agents, commands, env recipes, and a commented config.toml\n",
    );
    Ok(out)
}
