use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-init-cli-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(root.join("config")).unwrap();
    fs::create_dir_all(root.join("state")).unwrap();
    fs::create_dir_all(root.join("work")).unwrap();
    root
}

fn run_tipple(root: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_tipple"))
        .args(args)
        .current_dir(root.join("work"))
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .output()
        .unwrap()
}

#[test]
fn init_scaffolds_project_and_preserves_files_without_force() {
    let root = temp_root("project");
    let work = root.join("work");
    let output = run_tipple(&root, &["init"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("initialized TippleTree project"),
        "{stdout}"
    );
    assert!(stdout.contains("templates: see examples/"), "{stdout}");
    assert!(work.join(".tippletree").join("agents").is_dir());
    assert!(work.join(".tippletree").join("commands").is_dir());
    assert!(work.join(".tippletree").join("skills").is_dir());
    assert!(work.join(".tippletree").join("memory.md").is_file());
    let agents = work.join("TIPPLE.md");
    assert!(agents.is_file());
    fs::write(&agents, "custom instructions\n").unwrap();
    let second = run_tipple(&root, &["init"]);
    assert!(second.status.success());
    assert!(String::from_utf8_lossy(&second.stdout).contains("kept existing"));
    assert_eq!(
        fs::read_to_string(&agents).unwrap(),
        "custom instructions\n"
    );
    let forced = run_tipple(&root, &["init", "--force"]);
    assert!(forced.status.success());
    assert!(String::from_utf8_lossy(&forced.stdout).contains("overwritten"));
    assert!(fs::read_to_string(&agents)
        .unwrap()
        .contains("# Project instructions"));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn init_global_creates_config_and_directories() {
    let root = temp_root("global");
    let output = run_tipple(&root, &["init", "--global"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let config_dir = root.join("config").join("tippletree");
    assert!(config_dir.join("agents").is_dir());
    assert!(config_dir.join("commands").is_dir());
    assert!(config_dir.join("skills").is_dir());
    assert!(config_dir.join("TIPPLE.md").is_file());
    let config = fs::read_to_string(config_dir.join("config.toml")).unwrap();
    assert!(config.contains("config_version"));
    let _ = fs::remove_dir_all(&root);
}
