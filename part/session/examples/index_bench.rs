use std::time::Instant;

use tipple_provider::{Content, Message, Role};
use tipple_session::{SessionIndex, SessionStore};

const MESSAGES: usize = 400;

fn message(index: usize) -> Message {
    Message::new(
        Role::User,
        vec![Content::Text {
            text: format!("benchmark message {index} about caching, indexing and session search"),
        }],
    )
}

fn main() {
    let root = std::env::temp_dir().join(format!("tipple-index-bench-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let store = SessionStore::new(&root);
    let session = store.create("/tmp", "model").unwrap();
    for index in 0..MESSAGES {
        session.append_message(&message(index)).unwrap();
    }
    let index = SessionIndex::new(&root);

    session.append_message(&message(MESSAGES)).unwrap();
    let start = Instant::now();
    index.reindex().unwrap();
    let full = start.elapsed();

    let mut incremental = Vec::new();
    for offset in 0..5 {
        session
            .append_message(&message(MESSAGES + 1 + offset))
            .unwrap();
        let start = Instant::now();
        index.refresh_session(session.id()).unwrap();
        incremental.push(start.elapsed());
    }
    let average = incremental.iter().sum::<std::time::Duration>() / incremental.len() as u32;

    let stats = index.read_stats();
    println!(
        "session with {MESSAGES} messages: full reindex {:?}, incremental refresh {:?} (avg of {})",
        full,
        average,
        incremental.len()
    );
    println!(
        "index holds {} sessions, {} documents, {} terms",
        stats.sessions, stats.documents, stats.terms
    );
    let _ = std::fs::remove_dir_all(&root);
}
