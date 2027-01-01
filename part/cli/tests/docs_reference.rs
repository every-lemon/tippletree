use std::path::PathBuf;

use tipple_cli::docs_commands::{generated_docs, stale_generated_docs};

fn docs_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs")
}

#[test]
fn committed_reference_docs_match_generated_output() {
    let dir = docs_dir();
    let stale = stale_generated_docs(&dir);
    assert!(
        stale.is_empty(),
        "{}\nrun `tipple docs generate --dir docs` and commit docs/reference",
        stale.join("\n")
    );
}

#[test]
fn generated_docs_are_fresh_and_stable() {
    let first = generated_docs();
    let second = generated_docs();
    assert_eq!(first.len(), 3);
    for (left, right) in first.iter().zip(second.iter()) {
        assert_eq!(left.path, right.path);
        assert_eq!(left.content, right.content);
    }
}
