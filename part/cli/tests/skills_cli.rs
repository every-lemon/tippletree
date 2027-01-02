use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-skills-cli-{label}-{}-{}",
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

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn write_files(root: &Path, files: &[(&str, &str)]) {
    for (path, content) in files {
        let full = root.join(path);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(full, content).unwrap();
    }
}

fn make_repo(root: &Path, name: &str, files: &[(&str, &str)]) -> PathBuf {
    let repo = root.join(name);
    fs::create_dir_all(&repo).unwrap();
    write_files(&repo, files);
    git(&repo, &["init", "-q"]);
    git(&repo, &["config", "user.name", "Test"]);
    git(&repo, &["config", "user.email", "test@example.invalid"]);
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "initial"]);
    repo
}

fn commit_change(repo: &Path, files: &[(&str, &str)]) -> String {
    write_files(repo, files);
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "-q", "-m", "change"]);
    git(repo, &["rev-parse", "HEAD"])
}

fn stdout(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn config_skills(root: &Path) -> PathBuf {
    root.join("config").join("tippletree").join("skills")
}

#[test]
fn skills_add_list_update_remove_round_trip() {
    let root = temp_root("roundtrip");
    let repo = make_repo(
        &root,
        "repo",
        &[
            (
                "skills/deploy/SKILL.md",
                "---\nname: deploy\ndescription: Deploy the app\n---\nRun the deploy steps.\n",
            ),
            (
                "skills/review/SKILL.md",
                "---\nname: review\ndescription: Review a diff\n---\nReview carefully.\n",
            ),
        ],
    );
    let repo_url = repo.display().to_string();
    let added = run_tipple(&root, &["skills", "add", &repo_url]);
    assert!(added.status.success(), "{}", stderr(&added));
    assert!(
        stdout(&added).contains("installed skill deploy"),
        "{}",
        stdout(&added)
    );
    assert!(stdout(&added).contains("installed skill review"));
    assert!(config_skills(&root)
        .join("deploy")
        .join("SKILL.md")
        .is_file());
    assert!(config_skills(&root)
        .join("review")
        .join("SKILL.md")
        .is_file());
    let head = git(&repo, &["rev-parse", "HEAD"]);
    let registry = fs::read_to_string(root.join("config/tippletree/installed.json")).unwrap();
    assert!(registry.contains(&head), "{registry}");
    assert!(registry.contains("\"skills\""));
    assert!(!config_skills(&root).join("deploy").join(".git").exists());

    let listed = run_tipple(&root, &["skills"]);
    assert!(listed.status.success());
    assert!(stdout(&listed).contains("deploy"));
    assert!(stdout(&listed).contains("Deploy the app"));

    let listed_explicit = run_tipple(&root, &["skills", "list"]);
    assert!(listed_explicit.status.success());
    assert!(stdout(&listed_explicit).contains("review"));

    let next = commit_change(
        &repo,
        &[(
            "skills/deploy/SKILL.md",
            "---\nname: deploy\ndescription: Deploy the app\n---\nRun the v2 deploy steps.\n",
        )],
    );
    let updated = run_tipple(&root, &["skills", "update"]);
    assert!(updated.status.success(), "{}", stderr(&updated));
    assert!(
        stdout(&updated).contains("updated skill deploy"),
        "{}",
        stdout(&updated)
    );
    let body = fs::read_to_string(config_skills(&root).join("deploy").join("SKILL.md")).unwrap();
    assert!(body.contains("v2 deploy steps"));
    let registry = fs::read_to_string(root.join("config/tippletree/installed.json")).unwrap();
    assert!(registry.contains(&next));
    assert!(!registry.contains(&head));

    let removed = run_tipple(&root, &["skills", "remove", "deploy"]);
    assert!(removed.status.success(), "{}", stderr(&removed));
    assert!(!config_skills(&root).join("deploy").exists());
    let after = run_tipple(&root, &["skills"]);
    assert!(!stdout(&after).contains("deploy"));
    assert!(stdout(&after).contains("review"));
    let missing = run_tipple(&root, &["skills", "remove", "deploy"]);
    assert!(!missing.status.success());
    assert!(stderr(&missing).contains("no skill named"));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn skills_add_validates_frontmatter_and_paths() {
    let root = temp_root("invalid");
    let no_desc = make_repo(
        &root,
        "nodesc",
        &[(
            "skills/broken/SKILL.md",
            "---\nname: broken\n---\nBody without description.\n",
        )],
    );
    let output = run_tipple(&root, &["skills", "add", &no_desc.display().to_string()]);
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("description"),
        "{}",
        stderr(&output)
    );
    assert!(!config_skills(&root).join("broken").exists());

    let escape = make_repo(
        &root,
        "escape",
        &[(
            "SKILL.md",
            "---\nname: ../escape\ndescription: escapes\n---\nBody.\n",
        )],
    );
    let output = run_tipple(&root, &["skills", "add", &escape.display().to_string()]);
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("invalid skill name"),
        "{}",
        stderr(&output)
    );
    assert!(!root.join("config/tippletree/escape").exists());

    let empty = make_repo(&root, "empty", &[("README.md", "nothing here\n")]);
    let output = run_tipple(&root, &["skills", "add", &empty.display().to_string()]);
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("no SKILL.md found"),
        "{}",
        stderr(&output)
    );

    let traversal = run_tipple(&root, &["skills", "remove", "../escape"]);
    assert!(!traversal.status.success());
    assert!(stderr(&traversal).contains("invalid skill name"));

    let missing = run_tipple(&root, &["skills", "add", "/nonexistent/tipple-skill-repo"]);
    assert!(!missing.status.success());
    assert!(
        stderr(&missing).contains("tipple skills:"),
        "{}",
        stderr(&missing)
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn skills_add_handles_ref_pins_and_force() {
    let root = temp_root("ref");
    let repo = make_repo(
        &root,
        "repo",
        &[(
            "SKILL.md",
            "---\nname: manual\ndescription: Root skill\n---\nVersion one.\n",
        )],
    );
    git(&repo, &["tag", "v1"]);
    commit_change(
        &repo,
        &[(
            "SKILL.md",
            "---\nname: manual\ndescription: Root skill\n---\nVersion two.\n",
        )],
    );
    let url = repo.display().to_string();
    let pinned = run_tipple(&root, &["skills", "add", &url, "--ref", "v1"]);
    assert!(pinned.status.success(), "{}", stderr(&pinned));
    let body = fs::read_to_string(config_skills(&root).join("manual").join("SKILL.md")).unwrap();
    assert!(body.contains("Version one"));

    let bad_ref = run_tipple(&root, &["skills", "add", &url, "--ref", "nope"]);
    assert!(!bad_ref.status.success());

    let manual = config_skills(&root).join("untracked");
    fs::create_dir_all(&manual).unwrap();
    fs::write(
        manual.join("SKILL.md"),
        "---\nname: untracked\ndescription: Hand made\n---\nMine.\n",
    )
    .unwrap();
    let untracked_repo = make_repo(
        &root,
        "untracked-repo",
        &[(
            "SKILL.md",
            "---\nname: untracked\ndescription: From repo\n---\nRepo body.\n",
        )],
    );
    let conflict = run_tipple(
        &root,
        &["skills", "add", &untracked_repo.display().to_string()],
    );
    assert!(!conflict.status.success());
    assert!(
        stderr(&conflict).contains("already exists"),
        "{}",
        stderr(&conflict)
    );
    let forced = run_tipple(
        &root,
        &[
            "skills",
            "add",
            &untracked_repo.display().to_string(),
            "--force",
        ],
    );
    assert!(forced.status.success(), "{}", stderr(&forced));
    let body = fs::read_to_string(manual.join("SKILL.md")).unwrap();
    assert!(body.contains("Repo body"));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn plugin_install_enable_disable_remove() {
    let root = temp_root("plugins");
    let repo = make_repo(
        &root,
        "kit",
        &[
            (
                ".tipple-plugin.toml",
                "name = \"kit\"\nversion = \"0.3.0\"\ndescription = \"Deploy helpers\"\nskills = \"skills\"\n\n[[hooks]]\nevent = \"agent_stop\"\ncommand = \"hooks/stop.sh\"\n",
            ),
            (
                "skills/deploy/SKILL.md",
                "---\nname: deploy\ndescription: Plugin deploy\n---\nPlugin steps.\n",
            ),
            ("hooks/stop.sh", "#!/bin/sh\nexit 0\n"),
        ],
    );
    let url = repo.display().to_string();
    let added = run_tipple(&root, &["plugins", "add", &url]);
    assert!(added.status.success(), "{}", stderr(&added));
    assert!(
        stdout(&added).contains("installed plugin kit v0.3.0"),
        "{}",
        stdout(&added)
    );
    let plugins_dir = root.join("config/tippletree/plugins/kit");
    assert!(plugins_dir.join(".tipple-plugin.toml").is_file());
    assert!(!plugins_dir.join(".git").exists());

    let listed = run_tipple(&root, &["plugins", "list"]);
    assert!(listed.status.success());
    assert!(
        stdout(&listed).contains("kit  enabled  v0.3.0"),
        "{}",
        stdout(&listed)
    );
    assert!(stdout(&listed).contains("hooks=1"));

    let skills = run_tipple(&root, &["skills"]);
    assert!(
        stdout(&skills).contains("Plugin deploy"),
        "{}",
        stdout(&skills)
    );
    let hooks = run_tipple(&root, &["hooks", "list"]);
    assert!(hooks.status.success(), "{}", stderr(&hooks));
    assert!(stdout(&hooks).contains("agent_stop"), "{}", stdout(&hooks));

    let disabled = run_tipple(&root, &["plugins", "disable", "kit"]);
    assert!(disabled.status.success());
    let listed = run_tipple(&root, &["plugins", "list"]);
    assert!(stdout(&listed).contains("kit  disabled"));
    let skills = run_tipple(&root, &["skills"]);
    assert!(!stdout(&skills).contains("Plugin deploy"));
    let hooks = run_tipple(&root, &["hooks", "list"]);
    assert!(!stdout(&hooks).contains("agent_stop"));

    let enabled = run_tipple(&root, &["plugins", "enable", "kit"]);
    assert!(enabled.status.success());
    let skills = run_tipple(&root, &["skills"]);
    assert!(stdout(&skills).contains("Plugin deploy"));

    let unknown = run_tipple(&root, &["plugins", "enable", "missing"]);
    assert!(!unknown.status.success());
    assert!(stderr(&unknown).contains("no plugin named"));

    let removed = run_tipple(&root, &["plugins", "remove", "kit"]);
    assert!(removed.status.success());
    assert!(!plugins_dir.exists());
    let listed = run_tipple(&root, &["plugins", "list"]);
    assert!(stdout(&listed).contains("no plugins installed"));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn plugin_install_rejects_bad_manifests() {
    let root = temp_root("badplugins");
    let missing = make_repo(&root, "missing", &[("README.md", "no manifest\n")]);
    let output = run_tipple(&root, &["plugins", "add", &missing.display().to_string()]);
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains(".tipple-plugin.toml"),
        "{}",
        stderr(&output)
    );

    let unsafe_path = make_repo(
        &root,
        "unsafe",
        &[(
            ".tipple-plugin.toml",
            "name = \"bad\"\nversion = \"1.0.0\"\nskills = \"../outside\"\n",
        )],
    );
    let output = run_tipple(
        &root,
        &["plugins", "add", &unsafe_path.display().to_string()],
    );
    assert!(!output.status.success());
    assert!(stderr(&output).contains(".."), "{}", stderr(&output));
    assert!(!root.join("config/tippletree/plugins/bad").exists());

    let bad_event = make_repo(
        &root,
        "badevent",
        &[(
            ".tipple-plugin.toml",
            "name = \"bad\"\nversion = \"1.0.0\"\n[[hooks]]\nevent = \"whenever\"\ncommand = \"run.sh\"\n",
        )],
    );
    let output = run_tipple(&root, &["plugins", "add", &bad_event.display().to_string()]);
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("unknown hook event"),
        "{}",
        stderr(&output)
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn skills_update_accepts_a_case_renamed_skill() {
    let root = temp_root("case-rename");
    let repo = make_repo(
        &root,
        "repo",
        &[(
            "skills/deploy/SKILL.md",
            "---\nname: deploy\ndescription: Deploy the app\n---\nRun the deploy steps.\n",
        )],
    );
    let added = run_tipple(&root, &["skills", "add", &repo.display().to_string()]);
    assert!(added.status.success(), "{}", stderr(&added));
    assert!(config_skills(&root)
        .join("deploy")
        .join("SKILL.md")
        .is_file());

    commit_change(
        &repo,
        &[(
            "skills/deploy/SKILL.md",
            "---\nname: Deploy\ndescription: Deploy the app\n---\nRun the v2 deploy steps.\n",
        )],
    );
    let updated = run_tipple(&root, &["skills", "update", "deploy"]);
    assert!(updated.status.success(), "{}", stderr(&updated));
    assert!(
        stdout(&updated).contains("updated skill Deploy"),
        "{}",
        stdout(&updated)
    );
    assert!(config_skills(&root)
        .join("Deploy")
        .join("SKILL.md")
        .is_file());
    assert!(!config_skills(&root).join("deploy").exists());
    let registry = fs::read_to_string(root.join("config/tippletree/installed.json")).unwrap();
    assert!(registry.contains("\"Deploy\""), "{registry}");
    assert!(!registry.contains("\"deploy\""), "{registry}");
    let _ = fs::remove_dir_all(&root);
}
