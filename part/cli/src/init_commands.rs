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
    match if args.wizard {
        run_wizard_command(&args)
    } else {
        run_init(&args)
    } {
        Ok(out) => crate::Output::ok(out),
        Err(err) => crate::Output::error(format!("tipple init: {err}")),
    }
}

fn resolve_project_root(path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        normalize_path(
            std::env::current_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join(path),
        )
    }
}

fn run_wizard_command(args: &InitArgs) -> Result<String, String> {
    let paths = tipple_config::paths();
    let defaults = tipple_config::load().unwrap_or_default();
    let workspace = resolve_project_root(&args.path);
    let stdin = std::io::stdin();
    let mut reader = stdin.lock();
    let mut writer = std::io::stdout();
    let plan = crate::init_wizard::run_wizard(&mut reader, &mut writer, &defaults, &workspace)?;
    crate::init_wizard::write_wizard_config(&plan, &paths.config_file)?;
    let scaffold = run_init(&InitArgs {
        path: plan.workspace.clone(),
        global: false,
        force: args.force,
        wizard: false,
    })?;
    let mut out = crate::init_wizard::describe_plan(&plan, &paths.config_file);
    out.push_str(&scaffold);
    Ok(out)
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
            "# Global instructions\n\nAdd standing instructions for every Tipple session here.\n",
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
        let root = resolve_project_root(&args.path);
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
        out.push_str("initialized global Tipple configuration\n");
    } else {
        out.push_str("initialized Tipple project\n");
    }
    for path in &created {
        out.push_str(&format!("created {path}\n"));
    }
    for path in &skipped {
        out.push_str(&format!("kept existing {path}\n"));
    }
    out.push_str(
        "templates: see examples/ in https://github.com/tipplelabs/tippleagent for agents, commands, env recipes, and a commented config.toml\n",
    );
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tipple-init-cli-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        dir
    }

    #[test]
    fn normalize_path_drops_current_dir_components() {
        assert_eq!(
            normalize_path(PathBuf::from("./a/./b/./c")),
            PathBuf::from("a/b/c")
        );
        assert_eq!(normalize_path(PathBuf::from("a/b")), PathBuf::from("a/b"));
    }

    #[test]
    fn ensure_dir_creates_missing_directory_once() {
        let dir = temp_dir("dir");
        let target = dir.join("nested").join("scope");
        let mut created = Vec::new();
        ensure_dir(&target, &mut created).unwrap();
        assert!(target.is_dir());
        assert_eq!(created, vec![target.display().to_string()]);
        ensure_dir(&target, &mut created).unwrap();
        assert_eq!(created.len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ensure_file_skips_existing_then_overwrites_with_force() {
        let dir = temp_dir("file");
        let path = dir.join("TIPPLE.md");
        let mut created = Vec::new();
        let mut skipped = Vec::new();
        ensure_file(&path, "first\n", false, &mut created, &mut skipped).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "first\n");
        assert!(skipped.is_empty());
        ensure_file(&path, "second\n", false, &mut created, &mut skipped).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "first\n");
        assert_eq!(skipped, vec![path.display().to_string()]);
        ensure_file(&path, "second\n", true, &mut created, &mut skipped).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "second\n");
        assert!(created.last().unwrap().ends_with(" (overwritten)"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn run_init_creates_project_files_and_keeps_existing_on_rerun() {
        let root = temp_dir("project");
        let args = InitArgs {
            path: root.clone(),
            global: false,
            force: false,
            wizard: false,
        };
        let out = run_init(&args).unwrap();
        assert!(out.contains("initialized Tipple project\n"));
        assert!(out.contains("created "));
        assert!(
            out.contains("templates: see examples/ in https://github.com/tipplelabs/tippleagent")
        );
        for relative in [
            ".tippletree/agents",
            ".tippletree/commands",
            ".tippletree/skills",
            ".tippletree/memory.md",
            ".tippletree/env.md",
            "TIPPLE.md",
        ] {
            assert!(root.join(relative).exists(), "missing {relative}");
        }
        fs::write(root.join("TIPPLE.md"), "custom\n").unwrap();
        let rerun = run_init(&args).unwrap();
        assert!(rerun.contains("kept existing "));
        assert!(!rerun.contains(&format!("created {}", root.join("TIPPLE.md").display())));
        assert_eq!(
            fs::read_to_string(root.join("TIPPLE.md")).unwrap(),
            "custom\n"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn run_init_force_overwrites_existing_project_files() {
        let root = temp_dir("force");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("TIPPLE.md"), "custom\n").unwrap();
        let args = InitArgs {
            path: root.clone(),
            global: false,
            force: true,
            wizard: false,
        };
        let out = run_init(&args).unwrap();
        assert!(out.contains("(overwritten)"));
        assert!(fs::read_to_string(root.join("TIPPLE.md"))
            .unwrap()
            .contains("# Project instructions"));
        let _ = fs::remove_dir_all(&root);
    }
}
