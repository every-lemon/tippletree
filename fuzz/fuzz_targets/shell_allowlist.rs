#![no_main]

use libfuzzer_sys::fuzz_target;
use tipple_config::SafeguardConfig;
use tipple_safeguard::{Safeguard, Surface};

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let safeguard = Safeguard::from_config(&SafeguardConfig::default());
    let _ = safeguard.evaluate(Surface::Tool, Some("shell"), text);
    let _ = safeguard.evaluate(Surface::Prompt, None, text);
});
