use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use tipple_provider::{Content, Message, Role, TokenUsage};
use tipple_session::{SessionStore, SessionTodo};

static DIR_COUNTER: AtomicUsize = AtomicUsize::new(0);

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn below(&mut self, bound: u64) -> u64 {
        if bound == 0 {
            0
        } else {
            self.next() % bound
        }
    }
}

fn random_text(rng: &mut Rng) -> String {
    let pieces = [
        "turn",
        "é",
        "中文",
        "😀",
        "\n",
        "  ",
        "\"quoted\"",
        "\\",
        "\t",
        "x",
    ];
    let length = rng.below(60) as usize;
    let mut text = String::new();
    for _ in 0..length {
        text.push_str(pieces[rng.below(pieces.len() as u64) as usize]);
    }
    text
}

fn temp_dir(label: &str) -> PathBuf {
    let id = DIR_COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "tipple-fuzz-session-{label}-{}-{id}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn session_store_round_trips_random_events() {
    let dir = temp_dir("roundtrip");
    let store = SessionStore::new(&dir);
    let mut rng = Rng(0x1111_2222_3333_4444);
    for _ in 0..20 {
        let session = store.create("/work/é 😀", "model-中文").unwrap();
        let mut expected = Vec::new();
        let turns = 1 + rng.below(4);
        for turn in 0..turns {
            let user = format!("{turn} {}", random_text(&mut rng));
            session
                .append_message(&Message::user(user.clone()))
                .unwrap();
            expected.push((Role::User, user));
            let reply = format!("reply {}", random_text(&mut rng));
            session
                .append_message(&Message::new(
                    Role::Assistant,
                    vec![Content::text(reply.clone())],
                ))
                .unwrap();
            expected.push((Role::Assistant, reply));
        }
        let todos = vec![
            SessionTodo {
                id: "a".to_string(),
                content: format!("first {}", random_text(&mut rng)),
                status: "pending".to_string(),
                depends_on: Vec::new(),
            },
            SessionTodo {
                id: "b".to_string(),
                content: "second".to_string(),
                status: "in_progress".to_string(),
                depends_on: vec!["a".to_string()],
            },
        ];
        session.set_todos(&todos).unwrap();
        session.set_title("title é😀").unwrap();
        session
            .append_usage(&TokenUsage::default(), Some(0.25))
            .unwrap();
        let state = store.load(session.id()).unwrap();
        assert_eq!(state.messages.len(), expected.len());
        for (index, (role, text)) in expected.iter().enumerate() {
            assert_eq!(state.messages[index].role, *role);
            assert_eq!(&state.messages[index].text(), text);
        }
        assert_eq!(state.todos, todos);
        assert_eq!(state.title.as_deref(), Some("title é😀"));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn rewind_keeps_exactly_the_requested_turns() {
    let dir = temp_dir("rewind");
    let store = SessionStore::new(&dir);
    let mut rng = Rng(0x5555_6666_7777_8888);
    for _ in 0..20 {
        let session = store.create("/work", "model").unwrap();
        let turns = 1 + rng.below(5) as usize;
        for turn in 0..turns {
            session
                .append_message(&Message::user(format!("turn {turn}")))
                .unwrap();
            session
                .append_message(&Message::new(
                    Role::Assistant,
                    vec![Content::text(format!("reply {turn}"))],
                ))
                .unwrap();
        }
        let keep = rng.below(turns as u64 + 2) as usize;
        let outcome = session.rewind_to_turn(keep).unwrap();
        let kept = keep.min(turns);
        assert_eq!(outcome.kept_turns, kept);
        assert_eq!(outcome.removed_turns, turns - kept);
        assert_eq!(outcome.removed_messages, 2 * (turns - kept));
        let state = store.load(session.id()).unwrap();
        assert_eq!(state.messages.len(), 2 * kept);
        for turn in 0..kept {
            assert_eq!(state.messages[turn * 2].text(), format!("turn {turn}"));
            assert_eq!(state.messages[turn * 2 + 1].text(), format!("reply {turn}"));
        }
        let again = session.rewind_to_turn(keep).unwrap();
        assert_eq!(again.removed_messages, 0);
        assert!(again.cutoff_ts.is_none());
        assert_eq!(session.turns().unwrap().len(), kept);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn garbage_lines_are_skipped_and_partial_tails_are_tolerated() {
    let dir = temp_dir("garbage");
    let store = SessionStore::new(&dir);
    let session = store.create("/work", "model").unwrap();
    session.append_message(&Message::user("first")).unwrap();
    session
        .append_message(&Message::new(Role::Assistant, vec![Content::text("reply")]))
        .unwrap();
    let mut file = OpenOptions::new()
        .append(true)
        .open(session.path())
        .unwrap();
    file.write_all(b"{not json\n\n{\"type\":\"message\"}\n")
        .unwrap();
    file.write_all("{\"type\":\"message\",\"ts\":1,\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"text\",\"text\":\"partial".as_bytes())
        .unwrap();
    drop(file);
    let state = store.load(session.id()).unwrap();
    assert_eq!(state.messages.len(), 2);
    assert_eq!(state.messages[0].text(), "first");
    let turns = session.turns().unwrap();
    assert_eq!(turns.len(), 1);
    assert_eq!(session.truncate_user_messages(1).unwrap(), 0);
    assert_eq!(session.truncate_messages(2).unwrap(), 0);
    assert_eq!(store.load(session.id()).unwrap().messages.len(), 2);
    let _ = std::fs::remove_dir_all(&dir);
}
