use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-upgrades-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(root.join("config").join("tippletree")).unwrap();
    fs::create_dir_all(root.join("state")).unwrap();
    fs::create_dir_all(root.join("bin")).unwrap();
    root
}

fn script(bin: &Path, name: &str, body: &str) {
    let path = bin.join(name);
    fs::write(&path, body).unwrap();
    let mut permissions = fs::metadata(&path).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&path, permissions).unwrap();
}

fn run(root: &Path, project: &Path, args: &[&str]) -> Output {
    let path = format!(
        "{}:{}",
        root.join("bin").display(),
        std::env::var("PATH").unwrap_or_default()
    );
    Command::new(env!("CARGO_BIN_EXE_tipple"))
        .args(args)
        .current_dir(project)
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("PATH", path)
        .env_remove("ANTHROPIC_API_KEY")
        .output()
        .unwrap()
}

#[test]
fn upgrades_apply_json_exits_nonzero_when_an_update_fails() {
    let root = temp_root("apply-failure");
    let project = root.join("project");
    fs::create_dir_all(&project).unwrap();
    fs::write(
        project.join("Cargo.toml"),
        "[workspace]\nmembers = []\n\n[package]\nname = \"demo\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    script(
        &root.join("bin"),
        "cargo",
        "#!/bin/sh\n\
         case \"$1\" in\n\
           update)\n\
             case \"$*\" in\n\
               *--dry-run*) printf '    Updating serde v1.0.0 -> v1.0.1\\n'; exit 0 ;;\n\
               *) echo 'fake update failure' >&2; exit 1 ;;\n\
             esac ;;\n\
           test) exit 0 ;;\n\
           *) exit 1 ;;\n\
         esac\n",
    );
    let output = run(&root, &project, &["upgrades", "--apply", "--json"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(1),
        "stdout={stdout} stderr={stderr}"
    );
    let value: serde_json::Value = serde_json::from_str(stdout.trim()).unwrap();
    assert_eq!(
        value.get("ok").and_then(serde_json::Value::as_bool),
        Some(false)
    );
    assert_eq!(
        value
            .pointer("/applied/0/name")
            .and_then(serde_json::Value::as_str),
        Some("serde")
    );
    let _ = fs::remove_dir_all(&root);
}
