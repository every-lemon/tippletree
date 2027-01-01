use std::fs;
use std::path::PathBuf;

use tipple_tui::snapshot;
use tipple_tui::state::{Message, Role, TuiState};

fn snapshot_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("snapshots")
}

fn captures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("docs")
        .join("screenshots")
}

fn update_requested() -> bool {
    std::env::var("TIPPLE_UPDATE_SNAPSHOTS").is_ok()
}

fn first_difference(expected: &str, actual: &str) -> String {
    let expected_lines: Vec<&str> = expected.lines().collect();
    let actual_lines: Vec<&str> = actual.lines().collect();
    let rows = expected_lines.len().max(actual_lines.len());
    for row in 0..rows {
        let left = expected_lines.get(row).copied().unwrap_or("<missing>");
        let right = actual_lines.get(row).copied().unwrap_or("<missing>");
        if left != right {
            return format!(
                "line {} differs\n  snapshot: {left}\n  rendered: {right}",
                row + 1
            );
        }
    }
    "snapshot and render are equal".to_string()
}

#[test]
fn screens_match_golden_snapshots() {
    let dir = snapshot_dir();
    let update = update_requested();
    let mut report = String::new();
    for (name, build) in snapshot::screens() {
        let mut state = build();
        let rendered = snapshot::render_text(&mut state, snapshot::WIDTH, snapshot::HEIGHT);
        let path = dir.join(format!("{name}.txt"));
        if update {
            fs::create_dir_all(&dir).expect("create snapshot dir");
            fs::write(&path, format!("{rendered}\n")).expect("write snapshot");
            continue;
        }
        let expected = fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("missing snapshot {}: {error}", path.display()));
        let expected = expected.strip_suffix('\n').unwrap_or(&expected);
        if expected != rendered {
            report.push_str(&format!(
                "\n{name}: {}\n",
                first_difference(expected, &rendered)
            ));
        }
    }
    assert!(
        report.is_empty(),
        "TUI render snapshots changed; rerun with TIPPLE_UPDATE_SNAPSHOTS=1 to refresh:\n{report}"
    );
}

#[test]
fn readme_captures_match_golden_ansi() {
    let dir = captures_dir();
    let update = update_requested();
    let mut report = String::new();
    for (name, build) in snapshot::captures() {
        let mut state = build();
        let rendered = snapshot::render_ansi(&mut state, snapshot::WIDTH, snapshot::HEIGHT);
        let path = dir.join(format!("{name}.ansi"));
        if update {
            fs::create_dir_all(&dir).expect("create captures dir");
            fs::write(&path, &rendered).expect("write capture");
            continue;
        }
        let expected = fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("missing capture {}: {error}", path.display()));
        if expected != rendered {
            report.push_str(&format!(
                "\n{name}: {}\n",
                first_difference(expected.trim_end(), rendered.trim_end())
            ));
        }
    }
    assert!(
        report.is_empty(),
        "TUI ANSI captures changed; rerun with TIPPLE_UPDATE_SNAPSHOTS=1 to refresh:\n{report}"
    );
}

#[test]
fn transcript_expands_tab_indentation_to_spaces() {
    let mut state = TuiState::new();
    state.had_user_message = true;
    state
        .messages
        .push(Message::new(Role::User, "```\nbefore\nafter\tcol\n```"));
    let rendered = snapshot::render_text(&mut state, snapshot::WIDTH, snapshot::HEIGHT);
    assert!(!rendered.contains('\t'), "tab left in render:\n{rendered}");
    assert!(
        rendered.contains("after   col"),
        "tab was dropped:\n{rendered}"
    );
}
