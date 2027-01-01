use std::path::PathBuf;

use tipple_provider::{Content, Message, Role};
use tipple_session::{SessionIndex, SessionSearchFilter, SessionStore};

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-index-incremental-{label}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

fn message(text: &str) -> Message {
    Message::new(
        Role::User,
        vec![Content::Text {
            text: text.to_string(),
        }],
    )
}

fn hits(index: &SessionIndex, query: &str) -> Vec<String> {
    index
        .search(query, &SessionSearchFilter::default(), 10)
        .unwrap()
        .into_iter()
        .map(|hit| hit.snippet)
        .collect()
}

#[test]
fn appended_messages_are_indexed_from_the_tail() {
    let root = temp_root("tail");
    let store = SessionStore::new(&root);
    let session = store.create("/tmp", "model").unwrap();
    session
        .append_message(&message("first zebra message"))
        .unwrap();
    session.append_message(&message("second message")).unwrap();
    let index = SessionIndex::new(&root);
    index.reindex().unwrap();
    let baseline = index.read_stats().documents;
    assert!(hits(&index, "zebra").len() == 1);

    session
        .append_message(&message("third message about flamingos"))
        .unwrap();
    index.refresh_session(session.id()).unwrap();
    assert_eq!(index.read_stats().documents, baseline + 1);
    assert_eq!(hits(&index, "flamingos").len(), 1);
    assert_eq!(hits(&index, "zebra").len(), 1);

    let incremental_docs = index.read_stats().documents;
    let rebuilt = index.reindex().unwrap();
    assert_eq!(rebuilt.documents, incremental_docs);
    assert_eq!(hits(&index, "flamingos").len(), 1);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn rewind_and_title_events_fall_back_to_a_full_rebuild() {
    let root = temp_root("fallback");
    let store = SessionStore::new(&root);
    let session = store.create("/tmp", "model").unwrap();
    session.append_message(&message("alpha one")).unwrap();
    session.append_message(&message("bravo two")).unwrap();
    let index = SessionIndex::new(&root);
    index.reindex().unwrap();
    assert_eq!(hits(&index, "bravo").len(), 1);

    session.set_title("Migration notes").unwrap();
    session.append_message(&message("charlie three")).unwrap();
    index.refresh_session(session.id()).unwrap();
    assert_eq!(hits(&index, "charlie").len(), 1);
    assert_eq!(hits(&index, "migration").len(), 1);

    session.rewind_to_turn(1).unwrap();
    index.refresh_session(session.id()).unwrap();
    assert!(hits(&index, "charlie").is_empty());
    assert_eq!(hits(&index, "alpha").len(), 1);
    let _ = std::fs::remove_dir_all(&root);
}
