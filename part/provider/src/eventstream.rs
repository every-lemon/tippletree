pub const MAX_EVENT_FRAME_BYTES: usize = 16 * 1024 * 1024;
const MAX_EVENT_BUFFER_BYTES: usize = MAX_EVENT_FRAME_BYTES + 64 * 1024;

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
            let total_length = u32::from_be_bytes([
                self.buffer[0],
                self.buffer[1],
                self.buffer[2],
                self.buffer[3],
            ]) as usize;
            let headers_length = u32::from_be_bytes([
                self.buffer[4],
                self.buffer[5],
                self.buffer[6],
                self.buffer[7],
            ]) as usize;
            if total_length < 16
                || headers_length + 16 > total_length
                || total_length > MAX_EVENT_FRAME_BYTES
            {
                self.buffer.clear();
                break;
            }
            if self.buffer.len() < total_length {
                break;
            }
            let frame: Vec<u8> = self.buffer.drain(..total_length).collect();
            let payload_start = 12 + headers_length;
            let payload_end = total_length - 4;
            let expected_crc = u32::from_be_bytes([
                frame[payload_end],
                frame[payload_end + 1],
                frame[payload_end + 2],
                frame[payload_end + 3],
            ]);
            let mut hasher = crc32fast::Hasher::new();
            hasher.update(&frame[..payload_end]);
            if hasher.finalize() != expected_crc {
                continue;
            }
            if let Some(payload) = frame.get(payload_start..payload_end) {
                payloads.push(payload.to_vec());
            }
        }
        if self.buffer.len() > MAX_EVENT_BUFFER_BYTES {
            self.buffer.clear();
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
        stream.extend(build_frame(
            &string_header(":event-type", "chunk"),
            b"{\"a\":1}",
        ));
        stream.extend(build_frame(
            &string_header(":event-type", "chunk"),
            b"{\"b\":2}",
        ));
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

    #[test]
    fn rejects_oversized_frame_header_and_recovers() {
        let mut decoder = EventStreamDecoder::new();
        let mut frame = Vec::new();
        frame.extend_from_slice(&((MAX_EVENT_FRAME_BYTES + 1) as u32).to_be_bytes());
        frame.extend_from_slice(&0u32.to_be_bytes());
        frame.extend_from_slice(&0u32.to_be_bytes());
        assert!(decoder.push(&frame).is_empty());
        let valid = build_frame(&string_header(":event-type", "chunk"), b"ok");
        let payloads = decoder.push(&valid);
        assert_eq!(payloads, vec![b"ok".to_vec()]);
    }

    #[test]
    fn rejects_frames_with_bad_checksum_and_recovers() {
        let mut decoder = EventStreamDecoder::new();
        let mut bad = build_frame(&string_header(":event-type", "chunk"), b"{\"bad\":1}");
        let last = bad.len() - 1;
        bad[last] ^= 0xff;
        assert!(decoder.push(&bad).is_empty());
        let good = build_frame(&string_header(":event-type", "chunk"), b"ok");
        let payloads = decoder.push(&good);
        assert_eq!(payloads, vec![b"ok".to_vec()]);
    }

    #[test]
    fn drops_oversized_partial_buffer() {
        let mut decoder = EventStreamDecoder::new();
        let mut frame = Vec::new();
        frame.extend_from_slice(&100u32.to_be_bytes());
        frame.extend_from_slice(&0u32.to_be_bytes());
        frame.extend_from_slice(&0u32.to_be_bytes());
        assert!(decoder.push(&frame).is_empty());
        let _ = decoder.push(&vec![b'x'; MAX_EVENT_BUFFER_BYTES + 1]);
        let valid = build_frame(&string_header(":event-type", "chunk"), b"ok");
        let payloads = decoder.push(&valid);
        assert_eq!(payloads, vec![b"ok".to_vec()]);
    }
}
