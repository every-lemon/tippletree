use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-agents-cli-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(root.join("config").join("tippletree").join("agents")).unwrap();
    fs::create_dir_all(root.join("config").join("tippletree").join("commands")).unwrap();
    fs::create_dir_all(root.join("state")).unwrap();
    fs::create_dir_all(root.join("work").join(".tippletree").join("agents")).unwrap();
    fs::create_dir_all(root.join("work").join(".tippletree").join("commands")).unwrap();
    root
}

fn run_tipple(root: &PathBuf, cwd: &PathBuf, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_tipple"))
        .args(args)
        .current_dir(cwd)
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .output()
        .unwrap()
}

#[test]
fn agent_list_show_warnings_and_project_precedence() {
    let root = temp_root("agent-cli");
    let work = root.join("work");
    fs::write(
        root.join("config")
            .join("tippletree")
            .join("agents")
            .join("reviewer.md"),
        "---\nname: reviewer\ndescription: global reviewer\nmodel: gpt-5\nprovider: openai\n---\nglobal prompt\n",
    )
    .unwrap();
    fs::write(
        work.join(".tippletree")
            .join("agents")
            .join("reviewer.md"),
        "---\nname: reviewer\ndescription: project reviewer\nmodel: claude-sonnet\nprovider: anthropic\ntools: [read, grep]\nmode: primary\n---\nProject prompt body\n",
    )
    .unwrap();
    fs::write(
        root.join("config")
            .join("tippletree")
            .join("agents")
            .join("broken.md"),
        "this file has no frontmatter\n",
    )
    .unwrap();

    let listed = run_tipple(&root, &work, &["agent", "list"]);
    assert!(listed.status.success());
    let stdout = String::from_utf8_lossy(&listed.stdout);
    let stderr = String::from_utf8_lossy(&listed.stderr);
    assert!(stdout.contains("general\tbuiltin"), "stdout: {stdout}");
    assert!(stdout.contains("reviewer"), "stdout: {stdout}");
    assert!(stdout.contains("project reviewer"), "stdout: {stdout}");
    assert!(
        stdout.contains("model=claude-sonnet provider=anthropic"),
        "stdout: {stdout}"
    );
    assert!(stderr.contains("broken.md"), "stderr: {stderr}");
    assert!(stderr.contains("frontmatter"), "stderr: {stderr}");

    let shown = run_tipple(&root, &work, &["agent", "show", "reviewer"]);
    assert!(shown.status.success());
    let text = String::from_utf8_lossy(&shown.stdout);
    assert!(text.contains("name: reviewer"), "show: {text}");
    assert!(
        text.contains("description: project reviewer"),
        "show: {text}"
    );
    assert!(text.contains("model: claude-sonnet"), "show: {text}");
    assert!(text.contains("provider: anthropic"), "show: {text}");
    assert!(text.contains("tools: read, grep"), "show: {text}");
    assert!(text.contains("Project prompt body"), "show: {text}");

    let builtin = run_tipple(&root, &work, &["agent", "show", "plan"]);
    assert!(builtin.status.success());
    let text = String::from_utf8_lossy(&builtin.stdout);
    assert!(text.contains("builtin"), "show: {text}");
    assert!(text.contains("read-only"), "show: {text}");

    let missing = run_tipple(&root, &work, &["agent", "show", "nope"]);
    assert!(!missing.status.success());
    let stderr = String::from_utf8_lossy(&missing.stderr);
    assert!(stderr.contains("no agent named `nope`"), "stderr: {stderr}");
    assert!(stderr.contains("general"), "stderr: {stderr}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn run_resolves_custom_slash_command_with_agent_and_arguments() {
    let root = temp_root("run-command");
    let work = root.join("work");
    fs::write(
        work.join(".tippletree").join("agents").join("reviewer.md"),
        "---\nname: reviewer\ndescription: project reviewer\n---\nReview carefully.\n",
    )
    .unwrap();
    fs::write(
        work.join(".tippletree")
            .join("commands")
            .join("review.md"),
        "---\ndescription: review code\nagent: reviewer\n---\nReview $1 carefully. Full: $ARGUMENTS\n",
    )
    .unwrap();
    let output = run_tipple(&root, &work, &["--demo", "run", "/review", "src/main.rs"]);
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let sessions = root.join("state").join("tippletree").join("sessions");
    let mut contents = String::new();
    for entry in fs::read_dir(&sessions).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|ext| ext.to_str()) == Some("jsonl") {
            contents.push_str(&fs::read_to_string(path).unwrap());
        }
    }
    assert!(
        contents.contains("Review src/main.rs carefully. Full: src/main.rs"),
        "session: {contents}"
    );
    assert!(
        contents.contains("\"mode\":\"reviewer\""),
        "session: {contents}"
    );
    let _ = fs::remove_dir_all(&root);
}
