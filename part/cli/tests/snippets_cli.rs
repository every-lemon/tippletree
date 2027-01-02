use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-snippets-cli-{label}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(root.join("config").join("tippletree")).unwrap();
    fs::create_dir_all(root.join("state").join("tippletree")).unwrap();
    fs::create_dir_all(root.join("work")).unwrap();
    root
}

fn run_tipple(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tipple"))
        .args(args)
        .current_dir(root.join("work"))
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("TIPPLETREE_KEYCHAIN", "off")
        .env_remove("TIPPLETREE_PROFILE")
        .env_remove("TIPPLETREE_OFFLINE")
        .output()
        .unwrap()
}

#[test]
fn snippets_command_lists_and_shows_builtin_and_project_snippets() {
    let root = temp_root("list");
    let snippets_dir = root.join("work").join(".tippletree").join("snippets");
    fs::create_dir_all(&snippets_dir).unwrap();
    let deploy = snippets_dir.join("deploy.md");
    fs::write(
        &deploy,
        "---\nname: deploy\ndescription: Deploy the service\n---\nShip the service:\n\n$ARGUMENTS\n",
    )
    .unwrap();
    fs::write(
        snippets_dir.join("underscored.md"),
        "---\nname: release_check\n---\nCheck the release notes.\n",
    )
    .unwrap();
    fs::write(snippets_dir.join("broken.md"), "---\nname: broken\n---\n").unwrap();

    let listed = run_tipple(&root, &["snippets"]);
    let stdout = String::from_utf8_lossy(&listed.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&listed.stderr).into_owned();
    assert!(listed.status.success(), "stderr: {stderr}");
    assert!(
        stdout.contains("explain\tExplain code or a change in plain language\tbuiltin"),
        "{stdout}"
    );
    assert!(stdout.contains("commit\t"), "{stdout}");
    assert!(stdout.contains("deploy\tDeploy the service\t"), "{stdout}");
    assert!(
        stdout.contains("release_check\t(no description)\t"),
        "{stdout}"
    );
    assert!(stderr.contains("broken.md"), "stderr: {stderr}");
    assert!(
        stderr.contains("snippet needs a prompt body"),
        "stderr: {stderr}"
    );

    let explicit = run_tipple(&root, &["snippets", "list"]);
    let explicit_stdout = String::from_utf8_lossy(&explicit.stdout).into_owned();
    assert!(explicit.status.success());
    assert_eq!(explicit_stdout, stdout);

    let shown = run_tipple(&root, &["snippets", "show", "deploy"]);
    let stdout = String::from_utf8_lossy(&shown.stdout).into_owned();
    assert!(shown.status.success(), "stdout: {stdout}");
    assert!(stdout.contains("name: deploy"), "{stdout}");
    assert!(
        stdout.contains("description: Deploy the service"),
        "{stdout}"
    );
    assert!(
        stdout.contains(&format!("source: {}", deploy.display())),
        "{stdout}"
    );
    assert!(stdout.contains("prompt:\n  Ship the service:"), "{stdout}");
    assert!(stdout.contains("  $ARGUMENTS"), "{stdout}");

    let builtin = run_tipple(&root, &["snippets", "show", "review"]);
    let stdout = String::from_utf8_lossy(&builtin.stdout).into_owned();
    assert!(builtin.status.success());
    assert!(stdout.contains("source: builtin"), "{stdout}");
    assert!(stdout.contains("Review the following changes"), "{stdout}");

    let no_desc = run_tipple(&root, &["snippets", "show", "release_check"]);
    let stdout = String::from_utf8_lossy(&no_desc.stdout).into_owned();
    assert!(no_desc.status.success());
    assert!(stdout.contains("description: (none)"), "{stdout}");
    assert!(
        stdout.contains("prompt:\n  Check the release notes."),
        "{stdout}"
    );

    let missing = run_tipple(&root, &["snippets", "show", "nope"]);
    let stderr = String::from_utf8_lossy(&missing.stderr).into_owned();
    assert!(!missing.status.success());
    assert!(
        stderr.contains("no snippet named `nope`"),
        "stderr: {stderr}"
    );
    assert!(stderr.contains("deploy"), "stderr: {stderr}");
    assert!(stderr.contains("explain"), "stderr: {stderr}");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn snippets_command_reads_global_snippets_and_lets_the_project_override_them() {
    let root = temp_root("override");
    let global_dir = root.join("config").join("tippletree").join("snippets");
    let project_dir = root.join("work").join(".tippletree").join("snippets");
    fs::create_dir_all(&global_dir).unwrap();
    fs::create_dir_all(&project_dir).unwrap();
    fs::write(
        global_dir.join("notes.md"),
        "---\nname: notes\n---\nGlobal prompt.\n",
    )
    .unwrap();
    fs::write(
        project_dir.join("notes.md"),
        "---\nname: notes\ndescription: Project notes\n---\nProject prompt.\n",
    )
    .unwrap();

    let shown = run_tipple(&root, &["snippets", "show", "notes"]);
    let stdout = String::from_utf8_lossy(&shown.stdout).into_owned();
    assert!(shown.status.success(), "stdout: {stdout}");
    assert!(stdout.contains("description: Project notes"), "{stdout}");
    assert!(stdout.contains("Project prompt."), "{stdout}");
    assert!(!stdout.contains("Global prompt."), "{stdout}");

    let listed = run_tipple(&root, &["snippets", "list"]);
    let stdout = String::from_utf8_lossy(&listed.stdout).into_owned();
    assert!(listed.status.success());
    let mut notes_rows = stdout
        .lines()
        .filter(|line| line.starts_with("notes\t"))
        .collect::<Vec<_>>();
    assert_eq!(notes_rows.len(), 1, "{stdout}");
    assert!(notes_rows.remove(0).contains("Project notes"), "{stdout}");
    assert!(stdout.contains(&format!(
        "notes\tProject notes\t{}",
        project_dir.join("notes.md").display()
    )));
    let _ = fs::remove_dir_all(&root);
}
