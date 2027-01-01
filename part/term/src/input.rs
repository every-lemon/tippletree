#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Modifiers {
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

impl Modifiers {
    pub fn none() -> Self {
        Self::default()
    }

    pub fn from_param(param: u16) -> Self {
        let bits = param.saturating_sub(1);
        Self {
            shift: bits & 1 != 0,
            alt: bits & 2 != 0,
            ctrl: bits & 4 != 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyCode {
    Char(char),
    Enter,
    Esc,
    Backspace,
    Tab,
    BackTab,
    Insert,
    Delete,
    Home,
    End,
    PageUp,
    PageDown,
    Up,
    Down,
    Left,
    Right,
    F(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyEvent {
    pub code: KeyCode,
    pub modifiers: Modifiers,
}

impl KeyEvent {
    pub fn new(code: KeyCode, modifiers: Modifiers) -> Self {
        Self { code, modifiers }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    Other(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseEventKind {
    Down(MouseButton),
    Up(MouseButton),
    Drag(MouseButton),
    Move,
    ScrollUp,
    ScrollDown,
    ScrollLeft,
    ScrollRight,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MouseEvent {
    pub kind: MouseEventKind,
    pub column: u16,
    pub row: u16,
    pub modifiers: Modifiers,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResizeEvent {
    pub width: u16,
    pub height: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputEvent {
    Key(KeyEvent),
    Mouse(MouseEvent),
    Resize(ResizeEvent),
    Paste(String),
}

enum Utf8Prefix {
    Complete(char, usize),
    Incomplete,
    Invalid,
}

fn decode_utf8_prefix(bytes: &[u8]) -> Utf8Prefix {
    match std::str::from_utf8(bytes) {
        Ok(text) => match text.chars().next() {
            Some(character) => Utf8Prefix::Complete(character, character.len_utf8()),
            None => Utf8Prefix::Incomplete,
        },
        Err(error) => {
            let valid = error.valid_up_to();
            if valid > 0 {
                if let Ok(prefix) = std::str::from_utf8(&bytes[..valid]) {
                    if let Some(character) = prefix.chars().next() {
                        return Utf8Prefix::Complete(character, character.len_utf8());
                    }
                }
            }
            if error.error_len().is_none() {
                Utf8Prefix::Incomplete
            } else {
                Utf8Prefix::Invalid
            }
        }
    }
}

fn button_from_code(code: u16) -> MouseButton {
    match code & 3 {
        0 => MouseButton::Left,
        1 => MouseButton::Middle,
        2 => MouseButton::Right,
        other => MouseButton::Other(other as u8),
    }
}

fn modifiers_from_mouse(code: u16) -> Modifiers {
    Modifiers {
        shift: code & 4 != 0,
        alt: code & 8 != 0,
        ctrl: code & 16 != 0,
    }
}

fn sgr_mouse(params: &[u16], release: bool) -> Option<MouseEvent> {
    if params.len() < 3 {
        return None;
    }
    let code = params[0];
    let column = params[1].saturating_sub(1);
    let row = params[2].saturating_sub(1);
    let modifiers = modifiers_from_mouse(code);
    let kind = if code & 64 != 0 {
        match code & 3 {
            0 => MouseEventKind::ScrollUp,
            1 => MouseEventKind::ScrollDown,
            2 => MouseEventKind::ScrollLeft,
            _ => MouseEventKind::ScrollRight,
        }
    } else if release {
        MouseEventKind::Up(button_from_code(code))
    } else if code & 32 != 0 {
        if code & 3 == 3 {
            MouseEventKind::Move
        } else {
            MouseEventKind::Drag(button_from_code(code))
        }
    } else {
        MouseEventKind::Down(button_from_code(code))
    };
    Some(MouseEvent {
        kind,
        column,
        row,
        modifiers,
    })
}

fn tilde_function_key(code: u16) -> Option<KeyCode> {
    match code {
        11 => Some(KeyCode::F(1)),
        12 => Some(KeyCode::F(2)),
        13 => Some(KeyCode::F(3)),
        14 => Some(KeyCode::F(4)),
        15 => Some(KeyCode::F(5)),
        17 => Some(KeyCode::F(6)),
        18 => Some(KeyCode::F(7)),
        19 => Some(KeyCode::F(8)),
        20 => Some(KeyCode::F(9)),
        21 => Some(KeyCode::F(10)),
        23 => Some(KeyCode::F(11)),
        24 => Some(KeyCode::F(12)),
        _ => None,
    }
}

pub struct InputParser {
    buffer: Vec<u8>,
    in_paste: bool,
    paste_buffer: Vec<u8>,
}

impl Default for InputParser {
    fn default() -> Self {
        Self::new()
    }
}

impl InputParser {
    pub fn new() -> Self {
        Self {
            buffer: Vec::new(),
            in_paste: false,
            paste_buffer: Vec::new(),
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Vec<InputEvent> {
        self.buffer.extend_from_slice(bytes);
        self.process()
    }

    pub fn finish(&mut self) -> Vec<InputEvent> {
        let mut events = self.process();
        if self.in_paste {
            if !self.paste_buffer.is_empty() || !self.buffer.is_empty() {
                self.paste_buffer.append(&mut self.buffer);
                let text = String::from_utf8_lossy(&self.paste_buffer).into_owned();
                self.paste_buffer.clear();
                events.push(InputEvent::Paste(text));
            }
            self.in_paste = false;
        }
        if self.buffer == [0x1b] {
            self.buffer.clear();
            events.push(InputEvent::Key(KeyEvent::new(
                KeyCode::Esc,
                Modifiers::none(),
            )));
        } else if self.buffer == [0x1b, b'O'] {
            self.buffer.clear();
            events.push(InputEvent::Key(KeyEvent::new(
                KeyCode::Char('O'),
                Modifiers {
                    alt: true,
                    ..Modifiers::default()
                },
            )));
        }
        self.buffer.clear();
        events
    }

    fn process(&mut self) -> Vec<InputEvent> {
        let mut events = Vec::new();
        loop {
            if self.buffer.is_empty() {
                break;
            }
            if self.in_paste {
                if let Some(position) = find_bytes(&self.buffer, b"\x1b[201~") {
                    self.paste_buffer
                        .extend_from_slice(&self.buffer[..position]);
                    self.buffer.drain(..position + 6);
                    let text = String::from_utf8_lossy(&self.paste_buffer).into_owned();
                    self.paste_buffer.clear();
                    self.in_paste = false;
                    events.push(InputEvent::Paste(text));
                    continue;
                }
                let keep = 5.min(self.buffer.len());
                let append = self.buffer.len() - keep;
                if append > 0 {
                    self.paste_buffer.extend_from_slice(&self.buffer[..append]);
                    self.buffer.drain(..append);
                }
                break;
            }
            let first = self.buffer[0];
            if first == 0x1b {
                if self.buffer.len() == 1 {
                    break;
                }
                let second = self.buffer[1];
                if second == b'[' {
                    if let Some(end) = self.find_csi_end() {
                        let sequence = self.buffer[..=end].to_vec();
                        self.buffer.drain(..=end);
                        if let Some(event) = self.parse_csi(&sequence) {
                            events.push(event);
                        }
                    } else {
                        break;
                    }
                    continue;
                }
                if second == b'O' {
                    if self.buffer.len() < 3 {
                        break;
                    }
                    let third = self.buffer[2];
                    if let Some(code) = match third {
                        b'A' => Some(KeyCode::Up),
                        b'B' => Some(KeyCode::Down),
                        b'C' => Some(KeyCode::Right),
                        b'D' => Some(KeyCode::Left),
                        b'H' => Some(KeyCode::Home),
                        b'F' => Some(KeyCode::End),
                        b'P' => Some(KeyCode::F(1)),
                        b'Q' => Some(KeyCode::F(2)),
                        b'R' => Some(KeyCode::F(3)),
                        b'S' => Some(KeyCode::F(4)),
                        _ => None,
                    } {
                        self.buffer.drain(..3);
                        events.push(InputEvent::Key(KeyEvent::new(code, Modifiers::none())));
                    } else {
                        self.buffer.drain(..2);
                        events.push(InputEvent::Key(KeyEvent::new(
                            KeyCode::Char('O'),
                            Modifiers {
                                alt: true,
                                ..Modifiers::default()
                            },
                        )));
                    }
                    continue;
                }
                if second == 0x1b {
                    self.buffer.drain(..1);
                    events.push(InputEvent::Key(KeyEvent::new(
                        KeyCode::Esc,
                        Modifiers::none(),
                    )));
                    continue;
                }
                if second < 0x80 {
                    self.buffer.drain(..2);
                    let code = ascii_key(second).unwrap_or(KeyCode::Char(second as char));
                    events.push(InputEvent::Key(KeyEvent::new(
                        code,
                        Modifiers {
                            alt: true,
                            ..Modifiers::default()
                        },
                    )));
                    continue;
                }
                match decode_utf8_prefix(&self.buffer[1..]) {
                    Utf8Prefix::Complete(character, length) => {
                        self.buffer.drain(..1 + length);
                        events.push(InputEvent::Key(KeyEvent::new(
                            KeyCode::Char(character),
                            Modifiers {
                                alt: true,
                                ..Modifiers::default()
                            },
                        )));
                    }
                    Utf8Prefix::Incomplete => break,
                    Utf8Prefix::Invalid => {
                        self.buffer.drain(..2);
                    }
                }
                continue;
            }
            if first >= 0x80 {
                match decode_utf8_prefix(&self.buffer) {
                    Utf8Prefix::Complete(character, length) => {
                        self.buffer.drain(..length);
                        events.push(InputEvent::Key(KeyEvent::new(
                            KeyCode::Char(character),
                            Modifiers::none(),
                        )));
                    }
                    Utf8Prefix::Incomplete => break,
                    Utf8Prefix::Invalid => {
                        self.buffer.drain(..1);
                    }
                }
                continue;
            }
            self.buffer.drain(..1);
            if let Some(event) = ascii_event(first) {
                events.push(event);
            }
        }
        events
    }

    fn find_csi_end(&self) -> Option<usize> {
        for index in 2..self.buffer.len() {
            let byte = self.buffer[index];
            if (0x40..=0x7e).contains(&byte) {
                return Some(index);
            }
        }
        None
    }

    fn parse_csi(&mut self, sequence: &[u8]) -> Option<InputEvent> {
        let final_byte = *sequence.last()?;
        let body = &sequence[2..sequence.len() - 1];
        if body.first() == Some(&b'<') {
            let params: Vec<u16> = body[1..]
                .split(|byte| *byte == b';')
                .map(|part| {
                    std::str::from_utf8(part)
                        .ok()
                        .and_then(|text| text.parse::<u16>().ok())
                        .unwrap_or(0)
                })
                .collect();
            return sgr_mouse(&params, final_byte == b'm').map(InputEvent::Mouse);
        }
        let params: Vec<u16> = if body.is_empty() {
            Vec::new()
        } else {
            body.split(|byte| *byte == b';')
                .map(|part| {
                    std::str::from_utf8(part)
                        .ok()
                        .and_then(|text| text.parse::<u16>().ok())
                        .unwrap_or(0)
                })
                .collect()
        };
        let modifier = params
            .get(1)
            .copied()
            .filter(|value| *value > 1)
            .map(Modifiers::from_param)
            .unwrap_or_default();
        match final_byte {
            b'~' => {
                let code = params.first().copied().unwrap_or(0);
                if code == 200 {
                    self.in_paste = true;
                    self.paste_buffer.clear();
                    return None;
                }
                if code == 201 {
                    return None;
                }
                if code == 27 && params.len() >= 3 {
                    let character = char::from_u32(params[2] as u32)?;
                    return Some(InputEvent::Key(KeyEvent::new(
                        KeyCode::Char(character),
                        Modifiers::from_param(params[1]),
                    )));
                }
                let key = match code {
                    1 | 7 => KeyCode::Home,
                    2 => KeyCode::Insert,
                    3 => KeyCode::Delete,
                    4 | 8 => KeyCode::End,
                    5 => KeyCode::PageUp,
                    6 => KeyCode::PageDown,
                    11..=24 => tilde_function_key(code)?,
                    _ => return None,
                };
                Some(InputEvent::Key(KeyEvent::new(key, modifier)))
            }
            b'A' => Some(InputEvent::Key(KeyEvent::new(KeyCode::Up, modifier))),
            b'B' => Some(InputEvent::Key(KeyEvent::new(KeyCode::Down, modifier))),
            b'C' => Some(InputEvent::Key(KeyEvent::new(KeyCode::Right, modifier))),
            b'D' => Some(InputEvent::Key(KeyEvent::new(KeyCode::Left, modifier))),
            b'H' => Some(InputEvent::Key(KeyEvent::new(KeyCode::Home, modifier))),
            b'F' => Some(InputEvent::Key(KeyEvent::new(KeyCode::End, modifier))),
            b'P' => Some(InputEvent::Key(KeyEvent::new(KeyCode::F(1), modifier))),
            b'Q' => Some(InputEvent::Key(KeyEvent::new(KeyCode::F(2), modifier))),
            b'R' => Some(InputEvent::Key(KeyEvent::new(KeyCode::F(3), modifier))),
            b'S' => Some(InputEvent::Key(KeyEvent::new(KeyCode::F(4), modifier))),
            b'Z' => Some(InputEvent::Key(KeyEvent::new(
                KeyCode::BackTab,
                Modifiers {
                    shift: true,
                    ..Modifiers::default()
                },
            ))),
            b't' => {
                if params.first().copied() == Some(8) && params.len() >= 3 {
                    Some(InputEvent::Resize(ResizeEvent {
                        height: params[1],
                        width: params[2],
                    }))
                } else {
                    None
                }
            }
            _ => None,
        }
    }
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn ascii_key(byte: u8) -> Option<KeyCode> {
    match byte {
        b'\r' | b'\n' => Some(KeyCode::Enter),
        b'\t' => Some(KeyCode::Tab),
        0x7f | 0x08 => Some(KeyCode::Backspace),
        0x20..=0x7e => Some(KeyCode::Char(byte as char)),
        _ => None,
    }
}

fn ascii_event(byte: u8) -> Option<InputEvent> {
    if let Some(code) = ascii_key(byte) {
        return Some(InputEvent::Key(KeyEvent::new(code, Modifiers::none())));
    }
    match byte {
        0 => Some(InputEvent::Key(KeyEvent::new(
            KeyCode::Char(' '),
            Modifiers {
                ctrl: true,
                ..Modifiers::default()
            },
        ))),
        1..=26 => {
            let letter = (b'a' + byte - 1) as char;
            Some(InputEvent::Key(KeyEvent::new(
                KeyCode::Char(letter),
                Modifiers {
                    ctrl: true,
                    ..Modifiers::default()
                },
            )))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(parser: &mut InputParser, bytes: &[u8]) -> Vec<InputEvent> {
        parser.feed(bytes)
    }

    #[test]
    fn parses_plain_and_utf8_keys() {
        let mut parser = InputParser::new();
        assert_eq!(
            keys(&mut parser, b"a"),
            vec![InputEvent::Key(KeyEvent::new(
                KeyCode::Char('a'),
                Modifiers::none()
            ))]
        );
        assert_eq!(
            keys(&mut parser, "é".as_bytes()),
            vec![InputEvent::Key(KeyEvent::new(
                KeyCode::Char('é'),
                Modifiers::none()
            ))]
        );
        assert_eq!(
            keys(&mut parser, b"\r\x7f\t"),
            vec![
                InputEvent::Key(KeyEvent::new(KeyCode::Enter, Modifiers::none())),
                InputEvent::Key(KeyEvent::new(KeyCode::Backspace, Modifiers::none())),
                InputEvent::Key(KeyEvent::new(KeyCode::Tab, Modifiers::none())),
            ]
        );
        assert_eq!(
            keys(&mut parser, &[0x03]),
            vec![InputEvent::Key(KeyEvent::new(
                KeyCode::Char('c'),
                Modifiers {
                    ctrl: true,
                    ..Modifiers::default()
                }
            ))]
        );
    }

    #[test]
    fn parses_arrows_home_end_and_function_keys() {
        let mut parser = InputParser::new();
        let events = keys(
            &mut parser,
            b"\x1b[A\x1b[B\x1b[C\x1b[D\x1b[H\x1b[F\x1bOP\x1b[15~",
        );
        let codes: Vec<KeyCode> = events
            .into_iter()
            .filter_map(|event| match event {
                InputEvent::Key(key) => Some(key.code),
                _ => None,
            })
            .collect();
        assert_eq!(
            codes,
            vec![
                KeyCode::Up,
                KeyCode::Down,
                KeyCode::Right,
                KeyCode::Left,
                KeyCode::Home,
                KeyCode::End,
                KeyCode::F(1),
                KeyCode::F(5),
            ]
        );
    }

    #[test]
    fn parses_modifiers_and_modified_function_keys() {
        let mut parser = InputParser::new();
        let events = keys(&mut parser, b"\x1b[1;5A\x1b[1;2C\x1b[5;3~\x1ba");
        assert_eq!(
            events,
            vec![
                InputEvent::Key(KeyEvent::new(
                    KeyCode::Up,
                    Modifiers {
                        ctrl: true,
                        ..Modifiers::default()
                    }
                )),
                InputEvent::Key(KeyEvent::new(
                    KeyCode::Right,
                    Modifiers {
                        shift: true,
                        ..Modifiers::default()
                    }
                )),
                InputEvent::Key(KeyEvent::new(
                    KeyCode::PageUp,
                    Modifiers {
                        alt: true,
                        ..Modifiers::default()
                    }
                )),
                InputEvent::Key(KeyEvent::new(
                    KeyCode::Char('a'),
                    Modifiers {
                        alt: true,
                        ..Modifiers::default()
                    }
                )),
            ]
        );
    }

    #[test]
    fn parses_sgr_mouse_press_drag_release_and_wheel() {
        let mut parser = InputParser::new();
        let events = keys(
            &mut parser,
            b"\x1b[<0;10;5M\x1b[<32;11;6M\x1b[<0;10;5m\x1b[<65;4;2M\x1b[<64;4;2M",
        );
        assert_eq!(
            events,
            vec![
                InputEvent::Mouse(MouseEvent {
                    kind: MouseEventKind::Down(MouseButton::Left),
                    column: 9,
                    row: 4,
                    modifiers: Modifiers::none(),
                }),
                InputEvent::Mouse(MouseEvent {
                    kind: MouseEventKind::Drag(MouseButton::Left),
                    column: 10,
                    row: 5,
                    modifiers: Modifiers::none(),
                }),
                InputEvent::Mouse(MouseEvent {
                    kind: MouseEventKind::Up(MouseButton::Left),
                    column: 9,
                    row: 4,
                    modifiers: Modifiers::none(),
                }),
                InputEvent::Mouse(MouseEvent {
                    kind: MouseEventKind::ScrollDown,
                    column: 3,
                    row: 1,
                    modifiers: Modifiers::none(),
                }),
                InputEvent::Mouse(MouseEvent {
                    kind: MouseEventKind::ScrollUp,
                    column: 3,
                    row: 1,
                    modifiers: Modifiers::none(),
                }),
            ]
        );
    }

    #[test]
    fn parses_bracketed_paste_and_split_chunks() {
        let mut parser = InputParser::new();
        assert!(parser.feed(b"\x1b[200~hel").is_empty());
        let events = parser.feed(b"lo\x1b[201~!");
        assert_eq!(
            events,
            vec![
                InputEvent::Paste("hello".to_string()),
                InputEvent::Key(KeyEvent::new(KeyCode::Char('!'), Modifiers::none())),
            ]
        );
    }

    #[test]
    fn parses_resize_and_split_escape_sequences() {
        let mut parser = InputParser::new();
        assert!(parser.feed(b"\x1b[").is_empty());
        let events = parser.feed(b"1;5A\x1b[8;40;120t");
        assert_eq!(
            events,
            vec![
                InputEvent::Key(KeyEvent::new(
                    KeyCode::Up,
                    Modifiers {
                        ctrl: true,
                        ..Modifiers::default()
                    }
                )),
                InputEvent::Resize(ResizeEvent {
                    width: 120,
                    height: 40,
                }),
            ]
        );
    }

    #[test]
    fn alt_o_without_ss3_final_does_not_swallow_following_keys() {
        let alt_o = InputEvent::Key(KeyEvent::new(
            KeyCode::Char('O'),
            Modifiers {
                alt: true,
                ..Modifiers::default()
            },
        ));
        let mut parser = InputParser::new();
        assert!(parser.feed(b"\x1bO").is_empty());
        assert_eq!(
            parser.feed(b"a"),
            vec![
                alt_o.clone(),
                InputEvent::Key(KeyEvent::new(KeyCode::Char('a'), Modifiers::none())),
            ]
        );
        let mut lone = InputParser::new();
        assert!(lone.feed(b"\x1bO").is_empty());
        assert_eq!(lone.finish(), vec![alt_o]);
        let mut ss3 = InputParser::new();
        assert_eq!(
            ss3.feed(b"\x1bOP\x1bOA"),
            vec![
                InputEvent::Key(KeyEvent::new(KeyCode::F(1), Modifiers::none())),
                InputEvent::Key(KeyEvent::new(KeyCode::Up, Modifiers::none())),
            ]
        );
    }

    #[test]
    fn flushes_pending_escape_and_backtab() {
        let mut parser = InputParser::new();
        assert!(parser.feed(b"\x1b").is_empty());
        assert_eq!(
            parser.finish(),
            vec![InputEvent::Key(KeyEvent::new(
                KeyCode::Esc,
                Modifiers::none()
            ))]
        );
        assert_eq!(
            parser.feed(b"\x1b[Z"),
            vec![InputEvent::Key(KeyEvent::new(
                KeyCode::BackTab,
                Modifiers {
                    shift: true,
                    ..Modifiers::default()
                }
            ))]
        );
    }

    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn below(&mut self, limit: usize) -> usize {
            (self.next() % limit as u64) as usize
        }
    }

    fn drain_all(parser: &mut InputParser, chunks: &[&[u8]]) -> Vec<InputEvent> {
        let mut events = Vec::new();
        for chunk in chunks {
            events.extend(parser.feed(chunk));
        }
        events.extend(parser.finish());
        events
    }

    #[test]
    fn property_chunk_splits_never_change_events() {
        let alphabet: &[u8] = &[
            b'a', b'1', b';', b'~', b'[', b'O', b'M', b'm', b'<', 0x1b, 0xc3, 0xa9, 0x80, 0x7f,
            b'A', b't',
        ];
        let mut rng = Rng(0x5eed_1234_9abc_def1);
        for _ in 0..400 {
            let length = rng.below(14) + 1;
            let data: Vec<u8> = (0..length)
                .map(|_| alphabet[rng.below(alphabet.len())])
                .collect();
            let whole = drain_all(&mut InputParser::new(), &[&data]);
            let mut singles = Vec::new();
            for byte in &data {
                singles.push(std::slice::from_ref(byte));
            }
            assert_eq!(drain_all(&mut InputParser::new(), &singles), whole);
            for split in 1..data.len() {
                let parts = &[&data[..split], &data[split..]];
                assert_eq!(drain_all(&mut InputParser::new(), parts), whole);
            }
        }
    }

    #[test]
    fn property_arbitrary_bytes_leave_no_state_behind() {
        let mut rng = Rng(0x0d15_ea5e_1234_5678);
        for _ in 0..400 {
            let length = rng.below(40);
            let data: Vec<u8> = (0..length).map(|_| rng.below(256) as u8).collect();
            let mut parser = InputParser::new();
            let mut events = parser.feed(&data);
            events.extend(parser.finish());
            assert_eq!(
                parser.feed(b"z"),
                vec![InputEvent::Key(KeyEvent::new(
                    KeyCode::Char('z'),
                    Modifiers::none()
                ))]
            );
            assert!(events.len() <= data.len() + 1);
        }
    }

    #[test]
    fn property_printable_bytes_are_plain_characters() {
        let mut rng = Rng(0x00c0_ffee_0000_0001);
        for _ in 0..200 {
            let length = rng.below(24) + 1;
            let data: Vec<u8> = (0..length).map(|_| 0x20 + rng.below(0x5f) as u8).collect();
            let mut parser = InputParser::new();
            let events = parser.feed(&data);
            let expected: Vec<InputEvent> = data
                .iter()
                .map(|byte| {
                    InputEvent::Key(KeyEvent::new(
                        KeyCode::Char(*byte as char),
                        Modifiers::none(),
                    ))
                })
                .collect();
            assert_eq!(events, expected);
        }
    }

    #[test]
    fn property_bracketed_paste_round_trips_any_printable_text() {
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        for _ in 0..200 {
            let length = rng.below(30);
            let text: String = (0..length)
                .map(|_| (0x20 + rng.below(0x5f) as u8) as char)
                .collect();
            let mut wire = b"\x1b[200~".to_vec();
            wire.extend_from_slice(text.as_bytes());
            wire.extend_from_slice(b"\x1b[201~");
            let mut parser = InputParser::new();
            let events = parser.feed(&wire);
            assert_eq!(events, vec![InputEvent::Paste(text)]);
        }
    }
}
