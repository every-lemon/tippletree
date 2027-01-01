use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-triage-cli-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(root.join("config").join("tippletree")).unwrap();
    fs::create_dir_all(root.join("state")).unwrap();
    fs::create_dir_all(root.join("work")).unwrap();
    fs::create_dir_all(root.join("fixtures")).unwrap();
    root
}

fn run_tipple(root: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_tipple"))
        .args(args)
        .current_dir(root.join("work"))
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("TIPPLETREE_GH_BIN", root.join("gh"))
        .env("TIPPLETREE_GH_LOG", root.join("gh.log"))
        .output()
        .unwrap()
}

fn stdout(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn write_gh_fixture(root: &Path) {
    let fixtures = root.join("fixtures");
    fs::write(
        fixtures.join("list.json"),
        r#"[{"number":12,"title":"Parser crashes on empty input","state":"OPEN","author":{"login":"alice"},"labels":[],"assignees":[],"url":"https://github.com/acme/demo/issues/12","updatedAt":"2027-01-01T00:00:00Z"},{"number":7,"title":"Parser crash on empty input","state":"OPEN","author":{"login":"bob"},"labels":[{"name":"bug"}],"assignees":[{"login":"bob"}],"url":"https://github.com/acme/demo/issues/7","updatedAt":"2027-01-01T00:00:00Z"}]"#,
    )
    .unwrap();
    fs::write(
        fixtures.join("view-12.json"),
        r#"{"number":12,"title":"Parser crashes on empty input","body":"Crashes in src/parser.rs when the input is empty","state":"OPEN","author":{"login":"alice"},"labels":[],"assignees":[],"url":"https://github.com/acme/demo/issues/12","updatedAt":"2027-01-01T00:00:00Z","comments":[]}"#,
    )
    .unwrap();
    fs::write(
        fixtures.join("view-7.json"),
        r#"{"number":7,"title":"Parser crash on empty input","body":"Parser crashes on empty input in src/parser.rs","state":"OPEN","author":{"login":"bob"},"labels":[{"name":"bug"}],"assignees":[{"login":"bob"}],"url":"https://github.com/acme/demo/issues/7","updatedAt":"2027-01-01T00:00:00Z","comments":[]}"#,
    )
    .unwrap();
    let script = root.join("gh");
    let body = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$@\" >> \"$TIPPLETREE_GH_LOG\"\nif [ \"$1\" = \"auth\" ]; then exit 0; fi\nFIXTURES=\"{}\"\nif [ \"$1\" = \"issue\" ] && [ \"$2\" = \"list\" ]; then cat \"$FIXTURES/list.json\"; exit 0; fi\nif [ \"$1\" = \"issue\" ] && [ \"$2\" = \"view\" ]; then cat \"$FIXTURES/view-$3.json\"; exit 0; fi\nif [ \"$1\" = \"issue\" ] && [ \"$2\" = \"comment\" ]; then\n  n=\"$3\"\n  shift 3\n  printf '%s\\n' \"$*\" >> \"$FIXTURES/comments.log\"\n  echo \"https://github.com/acme/demo/issues/$n#issuecomment-1\"\n  exit 0\nfi\nif [ \"$1\" = \"issue\" ] && [ \"$2\" = \"edit\" ]; then echo \"updated\"; exit 0; fi\necho \"unsupported gh call: $*\" >&2\nexit 1\n",
        fixtures.display()
    );
    fs::write(&script, body).unwrap();
    let mut permissions = fs::metadata(&script).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&script, permissions).unwrap();
}

fn write_config(root: &Path) {
    fs::write(
        root.join("config").join("tippletree").join("config.toml"),
        r#"[issues]
repo = "acme/demo"

[issues.triage]
assignees = ["alice", "bob"]
duplicate_threshold = 0.4
comment = true
limit = 10

[[issues.triage.rules]]
label = "bug"
keywords = ["crash"]
paths = ["src/parser.rs"]
"#,
    )
    .unwrap();
}

#[test]
fn triage_cli_dry_run_json_and_apply() {
    let root = temp_root("apply");
    write_gh_fixture(&root);
    write_config(&root);

    let dry = run_tipple(&root, &["issue", "triage", "--json"]);
    assert_eq!(dry.status.code(), Some(0), "stderr: {}", stderr(&dry));
    let report: Value = serde_json::from_str(&stdout(&dry)).unwrap();
    assert_eq!(report["applied"], false);
    let decisions = report["decisions"].as_array().unwrap();
    assert_eq!(decisions.len(), 2);
    let target = decisions
        .iter()
        .find(|decision| decision["issue"]["number"] == 12)
        .unwrap();
    assert_eq!(target["labels"], serde_json::json!(["bug"]));
    assert_eq!(target["assignee"], "alice");
    assert_eq!(target["duplicates"][0]["number"], 7);
    assert!(target["plan"]
        .as_str()
        .unwrap()
        .contains("Triage plan for #12"));
    let log = fs::read_to_string(root.join("gh.log")).unwrap_or_default();
    assert!(!log.contains("--add-label"), "dry run wrote labels: {log}");
    assert!(
        !root.join("fixtures").join("comments.log").exists(),
        "dry run commented"
    );

    let text = run_tipple(&root, &["issue", "triage"]);
    assert_eq!(text.status.code(), Some(0), "stderr: {}", stderr(&text));
    let rendered = stdout(&text);
    assert!(
        rendered.contains("Triage (dry run) — 2 issue(s)"),
        "{rendered}"
    );
    assert!(
        rendered.contains("#12 Parser crashes on empty input"),
        "{rendered}"
    );
    assert!(rendered.contains("duplicates: #7"), "{rendered}");

    let applied = run_tipple(&root, &["issue", "triage", "--apply"]);
    assert_eq!(
        applied.status.code(),
        Some(0),
        "stderr: {}",
        stderr(&applied)
    );
    assert!(stdout(&applied).contains("Triage (applied)"));
    let log = fs::read_to_string(root.join("gh.log")).unwrap();
    assert!(log.contains("--add-label\nbug"), "log: {log}");
    assert!(log.contains("--add-assignee\nalice"), "log: {log}");
    let comments = fs::read_to_string(root.join("fixtures").join("comments.log")).unwrap();
    assert!(comments.contains("Triage plan for #12"), "{comments}");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn triage_cli_reports_provider_errors() {
    let root = temp_root("errors");
    write_config(&root);
    let output = run_tipple(&root, &["issue", "--provider", "bogus", "triage"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("unknown issue tracker provider"),
        "stderr: {}",
        stderr(&output)
    );
    let _ = fs::remove_dir_all(&root);
}
