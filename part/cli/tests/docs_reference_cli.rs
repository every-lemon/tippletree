use std::path::PathBuf;
use std::process::Command;

#[test]
fn generated_docs_match_checked_in_reference() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let output = Command::new(env!("CARGO_BIN_EXE_tipple"))
        .args(["docs", "check", "--dir"])
        .arg(root.join("docs"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "generated docs are out of date; run `tipple docs generate --dir docs` and update docs/commands.md\n{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
