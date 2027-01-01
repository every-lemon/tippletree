use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-workspace-cli-{label}-{}-{}",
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

fn run_as(root: &Path, user: &str, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_tipple"))
        .args(args)
        .current_dir(root.join("work"))
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("TIPPLE_WORKSPACE_USER", user)
        .env("TIPPLETREE_KEYCHAIN", "off")
        .output()
        .unwrap()
}

fn stdout(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn workspace_cli_roles_guard_shared_memory_and_members() {
    let root = temp_root("roles");
    let init = run_as(&root, "alice", &["workspace", "init", "acme"]);
    assert_eq!(init.status.code(), Some(0), "stderr: {}", stderr(&init));

    let owner_status = run_as(&root, "alice", &["workspace", "status"]);
    assert_eq!(owner_status.status.code(), Some(0));
    assert!(stdout(&owner_status).contains("user: alice (owner)"));

    let outsider = run_as(&root, "mallory", &["workspace", "status"]);
    assert_eq!(outsider.status.code(), Some(1));
    assert!(stderr(&outsider).contains("not a member"));

    let add_editor = run_as(
        &root,
        "alice",
        &["workspace", "members", "add", "bob", "editor"],
    );
    assert_eq!(
        add_editor.status.code(),
        Some(0),
        "stderr: {}",
        stderr(&add_editor)
    );
    let add_viewer = run_as(
        &root,
        "alice",
        &["workspace", "members", "add", "carol", "viewer"],
    );
    assert_eq!(add_viewer.status.code(), Some(0));

    let listed = run_as(&root, "carol", &["workspace", "members"]);
    assert_eq!(listed.status.code(), Some(0));
    assert!(stdout(&listed).contains("bob\teditor"));
    assert!(stdout(&listed).contains("carol\tviewer\t(you)"));

    let viewer_write = run_as(
        &root,
        "carol",
        &["workspace", "memory", "--add", "viewers cannot write"],
    );
    assert_eq!(viewer_write.status.code(), Some(1));
    assert!(stderr(&viewer_write).contains("requires editor"));

    let editor_write = run_as(
        &root,
        "bob",
        &["workspace", "memory", "--add", "editors can write"],
    );
    assert_eq!(
        editor_write.status.code(),
        Some(0),
        "stderr: {}",
        stderr(&editor_write)
    );

    let editor_set_permissions = run_as(
        &root,
        "bob",
        &["workspace", "permissions", "write", "allow"],
    );
    assert_eq!(editor_set_permissions.status.code(), Some(1));
    assert!(stderr(&editor_set_permissions).contains("requires owner"));

    let owner_set_permissions = run_as(
        &root,
        "alice",
        &["workspace", "permissions", "write", "allow"],
    );
    assert_eq!(
        owner_set_permissions.status.code(),
        Some(0),
        "stderr: {}",
        stderr(&owner_set_permissions)
    );

    let editor_manage = run_as(
        &root,
        "bob",
        &["workspace", "members", "add", "dave", "viewer"],
    );
    assert_eq!(editor_manage.status.code(), Some(1));
    assert!(stderr(&editor_manage).contains("requires owner"));

    let last_owner = run_as(&root, "alice", &["workspace", "members", "remove", "alice"]);
    assert_eq!(last_owner.status.code(), Some(1));
    assert!(stderr(&last_owner).contains("last owner"));

    let promote = run_as(
        &root,
        "alice",
        &["workspace", "members", "set", "bob", "owner"],
    );
    assert_eq!(promote.status.code(), Some(0));
    let remove = run_as(&root, "bob", &["workspace", "members", "remove", "alice"]);
    assert_eq!(remove.status.code(), Some(0), "stderr: {}", stderr(&remove));

    let denied = run_as(&root, "alice", &["workspace", "status"]);
    assert_eq!(denied.status.code(), Some(1));
    assert!(stderr(&denied).contains("not a member"));
}
