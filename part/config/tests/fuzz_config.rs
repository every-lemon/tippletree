use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use tipple_config::{load_from, save_to, Config};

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

fn temp_dir(label: &str) -> PathBuf {
    let id = DIR_COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "tipple-fuzz-config-{label}-{}-{id}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn malformed_config_text_never_panics() {
    let dir = temp_dir("malformed");
    let path = dir.join("config.toml");
    let pieces = [
        "[tools]\n",
        "[tools.tool_output]\n",
        "max_chars = \"many\"\n",
        "max_chars = -5\n",
        "max_chars = 999999999999999999999999999\n",
        "head_lines = 1.5\n",
        "compress = maybe\n",
        "default = \"allow\"\n",
        "default = \"ALWAYS\"\n",
        "[models]\n",
        "model = \"\"\n",
        "[[[",
        "]]]",
        "=",
        "\"",
        "é😀中文",
        "\u{0}",
        "# comment\n",
        "\n",
        "\r\n",
        "\\",
    ];
    let mut rng = Rng(0xabcd_ef01_2345_6789);
    for _ in 0..400 {
        let length = rng.below(10);
        let mut text = String::new();
        for _ in 0..length {
            text.push_str(pieces[rng.below(pieces.len() as u64) as usize]);
        }
        std::fs::write(&path, &text).unwrap();
        let result = load_from(&path);
        if let Ok(config) = result {
            assert!(config.config_version > 0);
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn invalid_field_values_are_errors_not_defaults() {
    let dir = temp_dir("invalid");
    let path = dir.join("config.toml");
    for text in [
        "[tools.tool_output]\nmax_chars = \"many\"\n",
        "[tools.tool_output]\nmax_chars = -5\n",
        "[tools.tool_output]\ncompress = \"yes\"\n",
        "[general]\ndefault_model = 12\n",
    ] {
        std::fs::write(&path, text).unwrap();
        assert!(load_from(&path).is_err(), "accepted invalid config: {text}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn config_round_trips_through_disk_with_unicode_values() {
    let dir = temp_dir("roundtrip");
    let path = dir.join("config.toml");
    let mut config = Config::default();
    config.general.default_model = Some("model-é😀".to_string());
    config.general.default_provider = Some("anthropic".to_string());
    config.tools.tool_output.max_chars = 12_345;
    config.tools.tool_output.head_lines = 7;
    save_to(&config, &path).unwrap();
    let loaded = load_from(&path).unwrap();
    assert_eq!(loaded.general.default_model.as_deref(), Some("model-é😀"));
    assert_eq!(loaded.tools.tool_output.max_chars, 12_345);
    assert_eq!(loaded.tools.tool_output.head_lines, 7);
    let defaults = Config::default();
    let default_path = dir.join("default.toml");
    save_to(&defaults, &default_path).unwrap();
    let reloaded = load_from(&default_path).unwrap();
    assert_eq!(
        reloaded.tools.tool_output, defaults.tools.tool_output,
        "default tool output config did not round trip"
    );
    assert_eq!(
        reloaded.general.default_provider,
        defaults.general.default_provider
    );
    let _ = std::fs::remove_dir_all(&dir);
}
