use std::io;

use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt};

pub async fn read_message<R: AsyncBufRead + Unpin>(reader: &mut R) -> io::Result<Option<String>> {
    loop {
        let mut line = String::new();
        let read = reader.read_line(&mut line).await?;
        if read == 0 {
            return Ok(None);
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            continue;
        }
        if let Some(length) = parse_content_length(trimmed) {
            loop {
                let mut header = String::new();
                let read = reader.read_line(&mut header).await?;
                if read == 0 {
                    return Ok(None);
                }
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
