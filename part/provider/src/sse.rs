#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    pub event: Option<String>,
    pub data: String,
}

pub const MAX_SSE_BUFFER_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_SSE_EVENT_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, Default)]
pub struct SseParser {
    buffer: Vec<u8>,
    event: Option<String>,
    data_lines: Vec<String>,
    data_bytes: usize,
}

impl SseParser {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push_bytes(&mut self, chunk: &[u8]) -> Vec<SseEvent> {
        self.buffer.extend_from_slice(chunk);
        let mut events = Vec::new();
        while let Some(position) = self.buffer.iter().position(|byte| *byte == b'\n') {
            let mut line: Vec<u8> = self.buffer.drain(..=position).collect();
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            let text = String::from_utf8_lossy(&line).into_owned();
            self.process_line(&text, &mut events);
        }
        if self.buffer.len() > MAX_SSE_BUFFER_BYTES {
            self.buffer.clear();
            self.reset_event();
        }
        events
    }

    pub fn push_str(&mut self, chunk: &str) -> Vec<SseEvent> {
        self.push_bytes(chunk.as_bytes())
    }

    pub fn finish(&mut self) -> Vec<SseEvent> {
        let mut events = Vec::new();
        if !self.buffer.is_empty() {
            if self.buffer.len() > MAX_SSE_BUFFER_BYTES {
                self.buffer.clear();
                self.reset_event();
            } else {
                let remaining = String::from_utf8_lossy(&self.buffer).into_owned();
                self.buffer.clear();
                for line in remaining.split('\n') {
                    let trimmed = line.strip_suffix('\r').unwrap_or(line);
                    self.process_line(trimmed, &mut events);
                }
            }
        }
        self.flush(&mut events);
        events
    }

    fn process_line(&mut self, line: &str, events: &mut Vec<SseEvent>) {
        if line.is_empty() {
            self.flush(events);
            return;
        }
        if line.starts_with(':') {
            return;
        }
        let (field, value) = match line.split_once(':') {
            Some((field, value)) => (field, value.strip_prefix(' ').unwrap_or(value)),
            None => (line, ""),
        };
        match field {
            "event" => self.event = Some(value.to_string()),
            "data" => {
                let next = self.data_bytes.saturating_add(value.len() + 1);
                if next > MAX_SSE_EVENT_BYTES {
                    self.reset_event();
                } else {
                    self.data_bytes = next;
                    self.data_lines.push(value.to_string());
                }
            }
            _ => {}
        }
    }

    fn reset_event(&mut self) {
        self.event = None;
        self.data_lines.clear();
        self.data_bytes = 0;
    }

    fn flush(&mut self, events: &mut Vec<SseEvent>) {
        if self.data_lines.is_empty() && self.event.is_none() {
            return;
        }
        let data = self.data_lines.join("\n");
        let event = self.event.take();
        self.data_lines.clear();
        self.data_bytes = 0;
        if data.is_empty() && event.is_none() {
            return;
        }
        events.push(SseEvent { event, data });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_simple_events() {
        let mut parser = SseParser::new();
        let events = parser.push_str("data: hello\n\ndata: world\n\n");
        assert_eq!(
            events,
            vec![
                SseEvent {
                    event: None,
                    data: "hello".to_string()
                },
                SseEvent {
                    event: None,
                    data: "world".to_string()
                },
            ]
        );
    }

    #[test]
    fn joins_multiline_data_frames() {
        let mut parser = SseParser::new();
        let events = parser.push_str("event: message\ndata: line one\ndata: line two\n\n");
        assert_eq!(
            events,
            vec![SseEvent {
                event: Some("message".to_string()),
                data: "line one\nline two".to_string()
            }]
        );
    }

    #[test]
    fn handles_crlf_and_comments() {
        let mut parser = SseParser::new();
        let events = parser.push_str(": keepalive\r\nevent: ping\r\ndata: ok\r\n\r\n");
        assert_eq!(
            events,
            vec![SseEvent {
                event: Some("ping".to_string()),
                data: "ok".to_string()
            }]
        );
    }

    #[test]
    fn buffers_partial_chunks() {
        let mut parser = SseParser::new();
        assert!(parser.push_str("data: par").is_empty());
        let events = parser.push_str("tial\n\n");
        assert_eq!(
            events,
            vec![SseEvent {
                event: None,
                data: "partial".to_string()
            }]
        );
    }

    #[test]
    fn finish_flushes_unterminated_frame() {
        let mut parser = SseParser::new();
        assert!(parser.push_str("data: [DONE]").is_empty());
        let events = parser.finish();
        assert_eq!(
            events,
            vec![SseEvent {
                event: None,
                data: "[DONE]".to_string()
            }]
        );
    }

    #[test]
    fn preserves_multi_byte_characters_across_chunks() {
        let mut parser = SseParser::new();
        let bytes = "data: héllo 世界\n\n".as_bytes();
        let split = 9;
        assert!(parser.push_bytes(&bytes[..split]).is_empty());
        let events = parser.push_bytes(&bytes[split..]);
        assert_eq!(
            events,
            vec![SseEvent {
                event: None,
                data: "héllo 世界".to_string()
            }]
        );
    }

    #[test]
    fn drops_oversized_unterminated_buffer_and_recovers() {
        let mut parser = SseParser::new();
        assert!(parser
            .push_bytes(&vec![b'a'; MAX_SSE_BUFFER_BYTES + 1])
            .is_empty());
        let events = parser.push_str("data: ok\n\n");
        assert_eq!(
            events,
            vec![SseEvent {
                event: None,
                data: "ok".to_string()
            }]
        );
    }

    #[test]
    fn drops_oversized_event_data_and_recovers() {
        let mut parser = SseParser::new();
        let line = format!("data: {}\n", "x".repeat(1024 * 1024));
        for _ in 0..8 {
            assert!(parser.push_str(&line).is_empty());
        }
        let events = parser.push_str("data: ok\n\n");
        assert_eq!(
            events,
            vec![SseEvent {
                event: None,
                data: "ok".to_string()
            }]
        );
    }
}
