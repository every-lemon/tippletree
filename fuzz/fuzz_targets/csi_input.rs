#![no_main]

use libfuzzer_sys::fuzz_target;
use tipple_term::InputParser;

fuzz_target!(|data: &[u8]| {
    let Some((&stride, body)) = data.split_first() else {
        return;
    };
    let mut chunked = InputParser::new();
    let mut events = Vec::new();
    for chunk in body.chunks(usize::from(stride).max(1)) {
        events.extend(chunked.feed(chunk));
    }
    events.extend(chunked.finish());
    let mut whole = InputParser::new();
    let mut single = whole.feed(body);
    single.extend(whole.finish());
    assert_eq!(events, single);
});
