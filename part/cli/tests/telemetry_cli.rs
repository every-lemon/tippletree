use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-telemetry-cli-{label}-{}-{}",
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

fn events_path(root: &Path) -> PathBuf {
    root.join("state")
        .join("tippletree")
        .join("telemetry")
        .join("events.jsonl")
}

#[test]
fn telemetry_clear_reports_when_there_was_nothing_to_clear() {
    let root = temp_root("clear");
    let first = run_tipple(&root, &["telemetry", "clear"]);
    assert!(first.status.success());
    assert!(
        String::from_utf8_lossy(&first.stdout).contains("no telemetry events at"),
        "stdout: {}",
        String::from_utf8_lossy(&first.stdout)
    );

    fs::create_dir_all(events_path(&root).parent().unwrap()).unwrap();
    fs::write(
        events_path(&root),
        "{\"ts\":1,\"kind\":\"command\",\"name\":\"hit\"}\n",
    )
    .unwrap();
    let second = run_tipple(&root, &["telemetry", "clear"]);
    assert!(second.status.success());
    assert!(
        String::from_utf8_lossy(&second.stdout).contains("cleared "),
        "stdout: {}",
        String::from_utf8_lossy(&second.stdout)
    );
    assert!(!events_path(&root).exists());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn telemetry_summary_counts_the_recorded_events() {
    let root = temp_root("summary");
    fs::create_dir_all(events_path(&root).parent().unwrap()).unwrap();
    fs::write(
        events_path(&root),
        "{\"ts\":10,\"kind\":\"command\",\"name\":\"hit\"}\n{\"ts\":20,\"kind\":\"command\",\"name\":\"hit\"}\nbad line\n",
    )
    .unwrap();
    let summary = run_tipple(&root, &["telemetry", "summary", "--json"]);
    assert!(summary.status.success());
    let json: serde_json::Value =
        serde_json::from_slice(&summary.stdout).expect("summary json parses");
    assert_eq!(json["total"], 2);
    assert_eq!(json["kinds"][0]["name"], "command");
    assert_eq!(json["kinds"][0]["count"], 2);
    assert_eq!(json["names"][0]["name"], "command:hit");
    assert_eq!(json["first_ts"], 10);
    assert_eq!(json["last_ts"], 20);
    let _ = fs::remove_dir_all(&root);
}
