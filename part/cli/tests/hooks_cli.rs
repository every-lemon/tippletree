use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-hooks-cli-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(root.join("config").join("tippletree")).unwrap();
    fs::create_dir_all(root.join("state")).unwrap();
    fs::create_dir_all(root.join("work")).unwrap();
    root
}

fn write_script(dir: &Path, name: &str, body: &str) -> String {
    let path = dir.join(name);
    fs::write(&path, body).unwrap();
    format!("bash {}", path.display())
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
fn hooks_test_runs_matching_hooks_and_reports_results() {
    let root = temp_root("results");
    let work = root.join("work");
    let pass_command = write_script(
        &work,
        "pass.sh",
        "cat >/dev/null\necho '{\"context\":\"sample context\"}'\n",
    );
    let block_command = write_script(
        &work,
        "block.sh",
        "cat >/dev/null\necho 'blocked by script' >&2\nexit 2\n",
    );
    fs::write(
        root.join("config").join("tippletree").join("config.toml"),
        format!(
            "[[hooks.entries]]\nevent = \"pre_tool_use\"\nmatcher = \"write*\"\ncommand = \"{pass_command}\"\ntimeout = 2000\n\n[[hooks.entries]]\nevent = \"pre_tool_use\"\nmatcher = \"write\"\ncommand = \"{block_command}\"\ntimeout = 2000\n"
        ),
    )
    .unwrap();

    let listed = run_tipple(&root, &["hooks", "list"]);
    assert!(listed.status.success());
    let list_out = String::from_utf8_lossy(&listed.stdout);
    assert!(list_out.contains("pre_tool_use"), "stdout: {list_out}");
    assert!(list_out.contains("write*"), "stdout: {list_out}");

    let tested = run_tipple(&root, &["hooks", "test", "pre_tool_use", "--tool", "write"]);
    assert!(tested.status.success());
    let stdout = String::from_utf8_lossy(&tested.stdout);
    assert!(stdout.contains("[pass]"), "stdout: {stdout}");
    assert!(stdout.contains("sample context"), "stdout: {stdout}");
    assert!(stdout.contains("[blocked]"), "stdout: {stdout}");
    assert!(stdout.contains("blocked by script"), "stdout: {stdout}");

    let filtered = run_tipple(&root, &["hooks", "test", "pre_tool_use", "--tool", "read"]);
    assert!(filtered.status.success());
    assert!(
        String::from_utf8_lossy(&filtered.stdout).contains("no matching hooks"),
        "stdout: {}",
        String::from_utf8_lossy(&filtered.stdout)
    );

    let invalid = run_tipple(&root, &["hooks", "test", "nope"]);
    assert!(!invalid.status.success());
    assert!(
        String::from_utf8_lossy(&invalid.stderr).contains("unknown event"),
        "stderr: {}",
        String::from_utf8_lossy(&invalid.stderr)
    );
    let _ = fs::remove_dir_all(&root);
}
