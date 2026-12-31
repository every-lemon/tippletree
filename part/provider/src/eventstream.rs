#[derive(Debug, Default)]
pub struct EventStreamDecoder {
    buffer: Vec<u8>,
}

impl EventStreamDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, chunk: &[u8]) -> Vec<Vec<u8>> {
        self.buffer.extend_from_slice(chunk);
        let mut payloads = Vec::new();
        loop {
            if self.buffer.len() < 12 {
                break;
            }
            let total_length =
                u32::from_be_bytes([self.buffer[0], self.buffer[1], self.buffer[2], self.buffer[3]])
                    as usize;
            let headers_length = u32::from_be_bytes([
                self.buffer[4],
                self.buffer[5],
                self.buffer[6],
                self.buffer[7],
            ]) as usize;
            if total_length < 16 || headers_length + 16 > total_length {
                self.buffer.clear();
                break;
            }
            if self.buffer.len() < total_length {
                break;
            }
            let frame: Vec<u8> = self.buffer.drain(..total_length).collect();
            let payload_start = 12 + headers_length;
            let payload_end = total_length - 4;
            payloads.push(frame[payload_start..payload_end].to_vec());
        }
        payloads
    }

    pub fn finish(&mut self) -> Vec<Vec<u8>> {
        self.buffer.clear();
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_frame(headers: &[u8], payload: &[u8]) -> Vec<u8> {
        let total = 16 + headers.len() + payload.len();
        let mut frame = Vec::new();
        frame.extend_from_slice(&(total as u32).to_be_bytes());
        frame.extend_from_slice(&(headers.len() as u32).to_be_bytes());
        frame.extend_from_slice(&0u32.to_be_bytes());
        frame.extend_from_slice(headers);
        frame.extend_from_slice(payload);
        let mut hasher = crc32fast::Hasher::new();
        hasher.update(&frame);
        frame.extend_from_slice(&hasher.finalize().to_be_bytes());
        frame
    }

    fn string_header(name: &str, value: &str) -> Vec<u8> {
        let mut header = Vec::new();
        header.push(name.len() as u8);
        header.extend_from_slice(name.as_bytes());
        header.push(7);
        header.extend_from_slice(&(value.len() as u16).to_be_bytes());
        header.extend_from_slice(value.as_bytes());
        header
    }

    #[test]
    fn decodes_multiple_frames() {
        let mut decoder = EventStreamDecoder::new();
        let mut stream = Vec::new();
        stream.extend(build_frame(&string_header(":event-type", "chunk"), b"{\"a\":1}"));
        stream.extend(build_frame(&string_header(":event-type", "chunk"), b"{\"b\":2}"));
        let payloads = decoder.push(&stream);
        assert_eq!(payloads.len(), 2);
        assert_eq!(payloads[0], b"{\"a\":1}".to_vec());
        assert_eq!(payloads[1], b"{\"b\":2}".to_vec());
    }

    #[test]
    fn handles_partial_frames() {
        let mut decoder = EventStreamDecoder::new();
        let frame = build_frame(&string_header(":event-type", "chunk"), b"{\"chunk\":true}");
        let split = frame.len() / 2;
        assert!(decoder.push(&frame[..split]).is_empty());
        let payloads = decoder.push(&frame[split..]);
        assert_eq!(payloads.len(), 1);
        assert_eq!(payloads[0], b"{\"chunk\":true}".to_vec());
    }
}
