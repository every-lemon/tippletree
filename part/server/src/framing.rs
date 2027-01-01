use std::io;

use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt};

pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;
const MAX_HEADER_BYTES: usize = 64 * 1024;

pub(crate) async fn read_line_limited<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
) -> io::Result<Option<String>> {
    let mut buffer = Vec::new();
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            if buffer.is_empty() {
                return Ok(None);
            }
            return Ok(Some(String::from_utf8_lossy(&buffer).into_owned()));
        }
        if let Some(position) = available.iter().position(|byte| *byte == b'\n') {
            if buffer.len() + position + 1 > max_bytes {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "header line exceeds size limit",
                ));
            }
            buffer.extend_from_slice(&available[..=position]);
            reader.consume(position + 1);
            return Ok(Some(String::from_utf8_lossy(&buffer).into_owned()));
        }
        if buffer.len() + available.len() > max_bytes {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "header line exceeds size limit",
            ));
        }
        buffer.extend_from_slice(available);
        let consumed = available.len();
        reader.consume(consumed);
    }
}

pub async fn read_message<R: AsyncBufRead + Unpin>(reader: &mut R) -> io::Result<Option<String>> {
    loop {
        let line = match read_line_limited(reader, MAX_HEADER_BYTES).await? {
            Some(line) => line,
            None => return Ok(None),
        };
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            continue;
        }
        if let Some(length) = parse_content_length(trimmed) {
            if length > MAX_FRAME_BYTES {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "frame exceeds size limit",
                ));
            }
            loop {
                let header = match read_line_limited(reader, MAX_HEADER_BYTES).await? {
                    Some(header) => header,
                    None => return Ok(None),
                };
                let header = header.trim_end_matches(['\r', '\n']);
                if header.is_empty() {
                    break;
                }
            }
            let mut body = vec![0u8; length];
            reader.read_exact(&mut body).await?;
            return Ok(Some(String::from_utf8_lossy(&body).into_owned()));
        }
        return Ok(Some(trimmed.to_string()));
    }
}

fn parse_content_length(header: &str) -> Option<usize> {
    let (name, value) = header.split_once(':')?;
    if !name.trim().eq_ignore_ascii_case("content-length") {
        return None;
    }
    value.trim().parse::<usize>().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::BufReader;

    #[tokio::test]
    async fn reads_ndjson_and_content_length_frames() {
        let input = b"{\"a\":1}\nContent-Length: 7\r\nX-Test: 1\r\n\r\n{\"b\":2}";
        let mut reader = BufReader::new(&input[..]);
        assert_eq!(
            read_message(&mut reader).await.unwrap().unwrap(),
            "{\"a\":1}"
        );
        assert_eq!(
            read_message(&mut reader).await.unwrap().unwrap(),
            "{\"b\":2}"
        );
        assert!(read_message(&mut reader).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn rejects_oversized_content_length() {
        let input = format!("Content-Length: {}\r\n\r\n", MAX_FRAME_BYTES + 1);
        let mut reader = BufReader::new(input.as_bytes());
        let error = read_message(&mut reader).await.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }

    #[tokio::test]
    async fn rejects_oversized_header_line() {
        let input = vec![b'a'; MAX_HEADER_BYTES + 1];
        let mut reader = BufReader::new(&input[..]);
        let error = read_message(&mut reader).await.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn parse_content_length_accepts_case_and_spacing_variants() {
        assert_eq!(parse_content_length("Content-Length: 5"), Some(5));
        assert_eq!(parse_content_length("content-length: 10"), Some(10));
        assert_eq!(parse_content_length(" Content-Length : 7 "), Some(7));
        assert_eq!(parse_content_length("Content-Length: 0"), Some(0));
        assert_eq!(parse_content_length("Content-Length: abc"), None);
        assert_eq!(parse_content_length("Content-Type: 5"), None);
        assert_eq!(parse_content_length("no colon"), None);
    }

    #[tokio::test]
    async fn skips_blank_lines_and_handles_trailing_lines_without_newline() {
        let input = b"\n\n{\"a\":1}\r\n\n{\"b\":2}\n{\"c\":3}";
        let mut reader = BufReader::new(&input[..]);
        assert_eq!(
            read_message(&mut reader).await.unwrap().unwrap(),
            "{\"a\":1}"
        );
        assert_eq!(
            read_message(&mut reader).await.unwrap().unwrap(),
            "{\"b\":2}"
        );
        assert_eq!(
            read_message(&mut reader).await.unwrap().unwrap(),
            "{\"c\":3}"
        );
        assert!(read_message(&mut reader).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn handles_zero_length_frames_and_truncated_bodies() {
        let mut reader = BufReader::new(&b"Content-Length: 0\r\n\r\n"[..]);
        assert_eq!(read_message(&mut reader).await.unwrap().unwrap(), "");
        assert!(read_message(&mut reader).await.unwrap().is_none());
        let mut reader = BufReader::new(&b"Content-Length: 10\r\n\r\nshort"[..]);
        let error = read_message(&mut reader).await.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
    }
}
