use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-profiles-cli-{label}-{}-{}",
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
        .env("TIPPLETREE_KEYCHAIN", "off")
        .env_remove("TIPPLETREE_PROFILE")
        .env_remove("TIPPLETREE_SECRETS_FILE")
        .env_remove("TIPPLETREE_KEYCHAIN_PROGRAM")
        .env_remove("ANTHROPIC_API_KEY")
        .env_remove("OPENAI_API_KEY")
        .output()
        .unwrap()
}

fn run_with_env(root: &Path, args: &[&str], extra: &[(&str, &str)]) -> std::process::Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tipple"));
    command
        .args(args)
        .current_dir(root.join("work"))
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("TIPPLETREE_KEYCHAIN", "off")
        .env_remove("TIPPLETREE_PROFILE")
        .env_remove("TIPPLETREE_SECRETS_FILE")
        .env_remove("TIPPLETREE_KEYCHAIN_PROGRAM")
        .env_remove("ANTHROPIC_API_KEY")
        .env_remove("OPENAI_API_KEY");
    for (key, value) in extra {
        command.env(key, value);
    }
    command.output().unwrap()
}

fn stdout(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn config_dir(root: &Path) -> PathBuf {
    root.join("config").join("tippletree")
}

#[test]
fn auth_keys_use_secure_fallback_store_not_plaintext_config() {
    let root = temp_root("auth-fallback");
    let set = run_tipple(&root, &["auth", "set", "anthropic", "sk-ant-secret"]);
    assert!(set.status.success(), "{}", stderr(&set));
    assert!(
        stdout(&set).contains("saved API key for anthropic"),
        "{}",
        stdout(&set)
    );
    let secrets = config_dir(&root).join("secrets.toml");
    assert!(secrets.is_file());
    let contents = fs::read_to_string(&secrets).unwrap();
    assert!(contents.contains("sk-ant-secret"), "{contents}");
    let config_file = config_dir(&root).join("config.toml");
    if config_file.is_file() {
        let config_text = fs::read_to_string(&config_file).unwrap();
        assert!(!config_text.contains("sk-ant-secret"), "{config_text}");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&secrets).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    let status = run_tipple(&root, &["auth", "status"]);
    assert!(status.status.success(), "{}", stderr(&status));
    let line = stdout(&status)
        .lines()
        .find(|line| line.starts_with("anthropic"))
        .unwrap_or_default()
        .to_string();
    assert!(line.contains("file"), "{line}");

    let removed = run_tipple(&root, &["auth", "remove", "anthropic"]);
    assert!(removed.status.success(), "{}", stderr(&removed));
    assert!(stdout(&removed).contains("removed API key for anthropic"));
    let status = run_tipple(&root, &["auth", "status"]);
    let line = stdout(&status)
        .lines()
        .find(|line| line.starts_with("anthropic"))
        .unwrap_or_default()
        .to_string();
    assert!(line.contains("not set"), "{line}");
}

#[test]
fn auth_migrate_moves_plaintext_keys_to_store() {
    let root = temp_root("auth-migrate");
    fs::create_dir_all(config_dir(&root)).unwrap();
    fs::write(
        config_dir(&root).join("config.toml"),
        "[providers.anthropic]\napi_key = \"sk-plain\"\n\n[providers.openai]\napi_key = \"sk-openai\"\n",
    )
    .unwrap();
    let status = run_tipple(&root, &["auth", "status"]);
    assert!(stdout(&status).contains("config"), "{}", stdout(&status));
    let migrated = run_tipple(&root, &["auth", "migrate"]);
    assert!(migrated.status.success(), "{}", stderr(&migrated));
    assert!(
        stdout(&migrated).contains("moved 2 API key(s)"),
        "{}",
        stdout(&migrated)
    );
    let config_text = fs::read_to_string(config_dir(&root).join("config.toml")).unwrap();
    assert!(!config_text.contains("sk-plain"), "{config_text}");
    assert!(!config_text.contains("sk-openai"), "{config_text}");
    let secrets = fs::read_to_string(config_dir(&root).join("secrets.toml")).unwrap();
    assert!(secrets.contains("sk-plain"));
    assert!(secrets.contains("sk-openai"));
    let status = run_tipple(&root, &["auth", "status"]);
    let anthropic = stdout(&status)
        .lines()
        .find(|line| line.starts_with("anthropic"))
        .unwrap_or_default()
        .to_string();
    assert!(anthropic.contains("file"), "{anthropic}");
    let again = run_tipple(&root, &["auth", "migrate"]);
    assert!(stdout(&again).contains("no plaintext API keys"));
}

fn write_fake_keychain(root: &Path) -> PathBuf {
    let bin = root.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let script = bin.join("secret-tool");
    fs::write(
        &script,
        "#!/bin/sh\n\
data=\"$(dirname \"$0\")/keychain.db\"\n\
cmd=\"$1\"; shift\n\
acct=\"\"\n\
while [ $# -gt 0 ]; do\n\
  case \"$1\" in\n\
    account) acct=\"$2\"; shift 2;;\n\
    *) shift;;\n\
  esac\n\
done\n\
case \"$cmd\" in\n\
  store) cat > \"$data.$acct\";;\n\
  lookup) [ -f \"$data.$acct\" ] || exit 1; cat \"$data.$acct\";;\n\
  clear) rm -f \"$data.$acct\";;\n\
esac\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    }
    script
}

#[test]
fn auth_keys_use_os_keychain_when_available() {
    let root = temp_root("auth-keychain");
    let script = write_fake_keychain(&root);
    let program = script.display().to_string();
    let set = run_with_env(
        &root,
        &["auth", "set", "openai", "sk-openai-keychain"],
        &[
            ("TIPPLETREE_KEYCHAIN", "on"),
            ("TIPPLETREE_KEYCHAIN_PROGRAM", &program),
        ],
    );
    assert!(set.status.success(), "{}", stderr(&set));
    assert!(stdout(&set).contains("system keychain"), "{}", stdout(&set));
    assert!(!config_dir(&root).join("secrets.toml").exists());
    let status = run_with_env(
        &root,
        &["auth", "status"],
        &[
            ("TIPPLETREE_KEYCHAIN", "on"),
            ("TIPPLETREE_KEYCHAIN_PROGRAM", &program),
        ],
    );
    let line = stdout(&status)
        .lines()
        .find(|line| line.starts_with("openai"))
        .unwrap_or_default()
        .to_string();
    assert!(line.contains("keychain"), "{line}");
    let removed = run_with_env(
        &root,
        &["auth", "remove", "openai"],
        &[
            ("TIPPLETREE_KEYCHAIN", "on"),
            ("TIPPLETREE_KEYCHAIN_PROGRAM", &program),
        ],
    );
    assert!(removed.status.success(), "{}", stderr(&removed));
    assert!(stdout(&removed).contains("removed API key for openai"));
    assert!(!root.join("bin").join("keychain.db.openai").exists());
}

#[test]
fn profiles_select_per_project_and_apply_overrides() {
    let root = temp_root("profiles");
    let created = run_tipple(&root, &["config", "profile", "create", "work"]);
    assert!(created.status.success(), "{}", stderr(&created));
    assert!(stdout(&created).contains("created profile work"));
    assert!(config_dir(&root)
        .join("profiles")
        .join("work.toml")
        .is_file());

    let set = run_tipple(
        &root,
        &["config", "profile", "set", "work", "general.theme", "dark"],
    );
    assert!(set.status.success(), "{}", stderr(&set));
    assert!(
        stdout(&set).contains("general.theme = dark"),
        "{}",
        stdout(&set)
    );

    let before = run_tipple(&root, &["config", "show"]);
    assert!(
        !stdout(&before).contains("theme = \"dark\""),
        "{}",
        stdout(&before)
    );

    let used = run_tipple(&root, &["config", "profile", "use", "work"]);
    assert!(used.status.success(), "{}", stderr(&used));
    assert!(root
        .join("work")
        .join(".tippletree")
        .join("profile")
        .is_file());

    let report = run_tipple(&root, &["config"]);
    assert!(
        stdout(&report).contains("profile: work"),
        "{}",
        stdout(&report)
    );
    let show = run_tipple(&root, &["config", "show"]);
    assert!(
        stdout(&show).contains("theme = \"dark\""),
        "{}",
        stdout(&show)
    );

    let listed = run_tipple(&root, &["config", "profile", "list"]);
    assert!(stdout(&listed).contains("* work"), "{}", stdout(&listed));

    let validated = run_tipple(&root, &["config", "validate"]);
    assert!(validated.status.success(), "{}", stdout(&validated));

    let subdir = root.join("work").join("nested");
    fs::create_dir_all(&subdir).unwrap();
    let nested = Command::new(env!("CARGO_BIN_EXE_tipple"))
        .args(["config", "show"])
        .current_dir(&subdir)
        .env("HOME", &root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("TIPPLETREE_KEYCHAIN", "off")
        .env_remove("TIPPLETREE_PROFILE")
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&nested.stdout).contains("theme = \"dark\""),
        "{}",
        String::from_utf8_lossy(&nested.stdout)
    );

    let off = run_tipple(&root, &["config", "profile", "off"]);
    assert!(off.status.success(), "{}", stderr(&off));
    assert!(!root
        .join("work")
        .join(".tippletree")
        .join("profile")
        .exists());
    let show = run_tipple(&root, &["config", "show"]);
    assert!(
        !stdout(&show).contains("theme = \"dark\""),
        "{}",
        stdout(&show)
    );
}

#[test]
fn profile_flag_overrides_selection_and_reports_errors() {
    let root = temp_root("profile-flag");
    for name in ["work", "studio"] {
        let created = run_tipple(&root, &["config", "profile", "create", name]);
        assert!(created.status.success(), "{}", stderr(&created));
    }
    assert!(run_tipple(
        &root,
        &["config", "profile", "set", "work", "general.theme", "dark"]
    )
    .status
    .success());
    assert!(run_tipple(
        &root,
        &[
            "config",
            "profile",
            "set",
            "studio",
            "general.theme",
            "forest"
        ]
    )
    .status
    .success());
    assert!(run_tipple(&root, &["config", "profile", "use", "work"])
        .status
        .success());
    let flagged = run_tipple(&root, &["--profile", "studio", "config", "show"]);
    assert!(
        stdout(&flagged).contains("theme = \"forest\""),
        "{}",
        stdout(&flagged)
    );
    let disabled = run_tipple(&root, &["--profile", "none", "config", "show"]);
    assert!(!stdout(&disabled).contains("theme = \"forest\""));
    assert!(!stdout(&disabled).contains("theme = \"dark\""));

    let missing = run_tipple(&root, &["config", "profile", "use", "ghost"]);
    assert!(!missing.status.success());
    let message = stderr(&missing);
    assert!(message.contains("profile not found"), "{message}");
    assert!(
        message.contains("available profiles: studio, work"),
        "{message}"
    );

    let deleted = run_tipple(&root, &["config", "profile", "delete", "studio"]);
    assert!(deleted.status.success(), "{}", stderr(&deleted));
    assert!(!config_dir(&root)
        .join("profiles")
        .join("studio.toml")
        .exists());
}

#[test]
fn deleting_active_profile_clears_project_and_global_selections() {
    let root = temp_root("delete-clears-selection");
    for name in ["work", "studio"] {
        let created = run_tipple(&root, &["config", "profile", "create", name]);
        assert!(created.status.success(), "{}", stderr(&created));
    }
    let use_work = run_tipple(&root, &["config", "profile", "use", "work"]);
    assert!(use_work.status.success(), "{}", stderr(&use_work));
    let project_profile = root.join("work").join(".tippletree").join("profile");
    assert!(project_profile.is_file());

    let deleted = run_tipple(&root, &["config", "profile", "delete", "work"]);
    assert!(deleted.status.success(), "{}", stderr(&deleted));
    assert!(!project_profile.exists());
    assert!(stdout(&deleted).contains("cleared project selection"));

    let use_global = run_tipple(&root, &["config", "profile", "use", "studio", "--global"]);
    assert!(use_global.status.success(), "{}", stderr(&use_global));
    let deleted = run_tipple(&root, &["config", "profile", "delete", "studio"]);
    assert!(deleted.status.success(), "{}", stderr(&deleted));
    assert!(stdout(&deleted).contains("cleared global default"));
    let config = fs::read_to_string(config_dir(&root).join("config.toml")).unwrap();
    assert!(!config.contains("profile = \"studio\""), "{config}");
    let show = run_tipple(&root, &["config", "show"]);
    assert!(show.status.success(), "{}", stderr(&show));
}

#[test]
fn serve_reloads_config_changes_and_reports_invalid_edits() {
    use std::io::{BufRead, BufReader, Write};
    use std::process::Stdio;
    use std::time::Duration;

    let root = temp_root("serve-reload");
    let config_file = config_dir(&root).join("config.toml");
    fs::create_dir_all(config_dir(&root)).unwrap();
    fs::write(&config_file, "[general]\ntheme = \"forest\"\n").unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_tipple"))
        .args(["--demo", "serve"])
        .current_dir(root.join("work"))
        .env("HOME", &root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("TIPPLETREE_KEYCHAIN", "off")
        .env_remove("TIPPLETREE_PROFILE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let send = |stdin: &mut std::process::ChildStdin, id: u64, method: &str| {
        let line = format!(
            "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"method\":\"{method}\",\"params\":{{}}}}\n"
        );
        let _ = stdin.write_all(line.as_bytes());
        let _ = stdin.flush();
    };
    let read_until = |reader: &mut BufReader<std::process::ChildStdout>, needle: &str| {
        let mut seen = String::new();
        for _ in 0..8 {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                break;
            }
            seen.push_str(&line);
            if line.contains(needle) {
                break;
            }
        }
        seen
    };
    send(&mut stdin, 1, "initialize");
    let init = read_until(&mut reader, "\"id\":1");
    assert!(init.contains("protocolVersion"), "{init}");

    std::thread::sleep(Duration::from_millis(20));
    fs::write(&config_file, "[general]\ntheme = \"light\"\n").unwrap();
    send(&mut stdin, 2, "models/list");
    let reloaded = read_until(&mut reader, "\"id\":2");
    assert!(reloaded.contains("config/reloaded"), "{reloaded}");
    assert!(reloaded.contains("\"id\":2"), "{reloaded}");

    std::thread::sleep(Duration::from_millis(20));
    fs::write(&config_file, "[general\ntheme = ").unwrap();
    send(&mut stdin, 3, "models/list");
    let invalid = read_until(&mut reader, "\"id\":3");
    assert!(invalid.contains("config/error"), "{invalid}");
    assert!(invalid.contains("parse"), "{invalid}");

    std::thread::sleep(Duration::from_millis(20));
    fs::write(&config_file, "[general]\ntheme = \"dark\"\n").unwrap();
    send(&mut stdin, 4, "models/list");
    let fixed = read_until(&mut reader, "\"id\":4");
    assert!(fixed.contains("config/reloaded"), "{fixed}");

    drop(stdin);
    let status = child.wait().unwrap();
    assert!(status.success() || status.code().is_some());
}
