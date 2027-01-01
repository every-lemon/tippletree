#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let _ = tipple_config::policy_layers::parse_policy_document(text);
    let _ = tipple_config::policy_layers::parse_policy_overlay(text);
});
