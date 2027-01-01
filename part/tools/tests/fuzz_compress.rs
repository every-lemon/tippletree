use std::collections::BTreeSet;

use tipple_tools::{compress_output, CompressConfig, OutputStore};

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
        "a",
        "row",
        " ",
        "\n",
        "\r\n",
        "\t",
        "é",
        "中文",
        "😀",
        "0",
        "[compressed]",
        "\\",
        "\"",
    ];
    let length = rng.below(400) as usize;
    let mut text = String::new();
    for _ in 0..length {
        text.push_str(pieces[rng.below(pieces.len() as u64) as usize]);
    }
    text
}

#[test]
fn compressed_output_stays_within_budget_and_keeps_the_pointer() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    for _ in 0..300 {
        let text = random_text(&mut rng);
        let max_chars = 1 + rng.below(400) as usize;
        let config = CompressConfig {
            max_chars,
            head_lines: rng.below(12) as usize,
            tail_lines: rng.below(12) as usize,
        };
        let id = format!("out-{:x}", rng.next());
        let compressed = compress_output(&text, &id, &config);
        if text.chars().count() <= max_chars {
            assert_eq!(compressed, text);
            continue;
        }
        assert!(compressed.contains(&id), "missing pointer to {id}");
        assert!(compressed.contains("tool output compressed"));
        assert!(
            compressed.chars().count() <= max_chars + 600,
            "compressed {} chars for budget {max_chars}",
            compressed.chars().count()
        );
    }
}

#[test]
fn compression_never_splits_a_character() {
    let text = "é".repeat(9_000);
    let config = CompressConfig {
        max_chars: 40,
        head_lines: 3,
        tail_lines: 3,
    };
    let compressed = compress_output(&text, "out-unicode", &config);
    assert!(compressed.contains("out-unicode"));
    assert!(compressed.chars().count() < 700);
    let emoji = "😀".repeat(4_000);
    let compressed = compress_output(&emoji, "out-emoji", &config);
    assert!(compressed.contains("out-emoji"));
    assert!(compressed.chars().count() < 700);
}

#[test]
fn output_store_round_trips_random_unicode_and_unique_ids() {
    let root = std::env::temp_dir().join(format!("tipple-fuzz-output-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let store = OutputStore::new(&root);
    let mut rng = Rng(0xdead_beef_cafe_f00d);
    let mut ids = BTreeSet::new();
    for _ in 0..30 {
        let text = random_text(&mut rng);
        let stored = store.save(&text).unwrap();
        assert!(ids.insert(stored.id.clone()), "duplicate id {}", stored.id);
        assert_eq!(stored.chars, text.chars().count());
        assert_eq!(stored.lines, text.lines().count());
        assert_eq!(store.load(&stored.id).unwrap(), text);
    }
    assert_eq!(store.list().len(), ids.len());
    for bad in ["../escape", "out/other", "", "out 1", ".", "out-1.txt"] {
        assert!(store.load(bad).is_err(), "accepted bad id {bad:?}");
    }
    let _ = std::fs::remove_dir_all(&root);
}
