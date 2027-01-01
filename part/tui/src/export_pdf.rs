use tipple_session::SessionState;

use crate::state::{Part, Role, TuiState};

const PAGE_WIDTH: f32 = 595.0;
const PAGE_HEIGHT: f32 = 842.0;
const MARGIN: f32 = 50.0;
const LEADING: f32 = 13.0;
const FONT_SIZE: f32 = 10.0;
const MAX_COLUMNS: usize = 92;
const MAX_LINES_PER_PAGE: usize = 58;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PdfLine {
    pub bold: bool,
    pub text: String,
}

impl PdfLine {
    pub fn new(bold: bool, text: impl Into<String>) -> Self {
        Self {
            bold,
            text: text.into(),
        }
    }

    pub fn heading(text: impl Into<String>) -> Self {
        Self::new(true, text)
    }

    pub fn body(text: impl Into<String>) -> Self {
        Self::new(false, text)
    }

    pub fn blank() -> Self {
        Self::new(false, String::new())
    }
}

fn wrap_line(text: &str, width: usize) -> Vec<String> {
    if text.chars().count() <= width {
        return vec![text.to_string()];
    }
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut current_len = 0usize;
    for word in text.split_whitespace() {
        let word_len = word.chars().count();
        if current_len > 0 && current_len + 1 + word_len > width {
            lines.push(current.clone());
            current.clear();
            current_len = 0;
        }
        if word_len > width {
            if current_len > 0 {
                lines.push(current.clone());
                current.clear();
            }
            let mut chunk = String::new();
            let mut chunk_len = 0usize;
            for ch in word.chars() {
                chunk.push(ch);
                chunk_len += 1;
                if chunk_len == width {
                    lines.push(chunk.clone());
                    chunk.clear();
                    chunk_len = 0;
                }
            }
            current = chunk;
            current_len = chunk_len;
            continue;
        }
        if current_len > 0 {
            current.push(' ');
            current_len += 1;
        }
        current.push_str(word);
        current_len += word_len;
    }
    if !current.is_empty() || lines.is_empty() {
        lines.push(current);
    }
    lines
}

fn pdf_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '(' => out.push_str("\\("),
            ')' => out.push_str("\\)"),
            '\t' => out.push(' '),
            ch if (ch as u32) < 32 => out.push(' '),
            ch if (ch as u32) <= 126 => out.push(ch),
            ch if (ch as u32) <= 255 => out.push_str(&format!("\\{:03o}", ch as u32)),
            _ => out.push('?'),
        }
    }
    out
}

fn content_stream(page: &[(bool, String)]) -> String {
    let mut content = String::new();
    content.push_str("BT\n");
    content.push_str(&format!("/F1 {FONT_SIZE} Tf\n"));
    content.push_str(&format!("{LEADING} TL\n"));
    content.push_str(&format!("1 0 0 1 {MARGIN} {} Tm\n", PAGE_HEIGHT - MARGIN));
    let mut bold = false;
    for (is_bold, text) in page {
        if *is_bold != bold {
            bold = *is_bold;
            let font = if bold { "/F2" } else { "/F1" };
            content.push_str(&format!("{font} {FONT_SIZE} Tf\n"));
        }
        content.push_str(&format!("({}) Tj T*\n", pdf_escape(text)));
    }
    content.push_str("ET\n");
    content
}

pub fn render_pdf(title: &str, lines: &[PdfLine]) -> Vec<u8> {
    let mut wrapped: Vec<(bool, String)> = vec![(true, title.to_string()), (false, String::new())];
    for line in lines {
        if line.text.trim().is_empty() {
            wrapped.push((false, String::new()));
            continue;
        }
        for piece in wrap_line(&line.text, MAX_COLUMNS) {
            wrapped.push((line.bold, piece));
        }
    }
    let pages: Vec<&[(bool, String)]> = wrapped.chunks(MAX_LINES_PER_PAGE).collect();
    let page_count = pages.len().max(1);
    let mut objects: Vec<String> = Vec::new();
    objects.push("<< /Type /Catalog /Pages 2 0 R >>".to_string());
    objects.push(String::new());
    objects.push(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"
            .to_string(),
    );
    objects.push(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>"
            .to_string(),
    );
    for (index, page) in pages.iter().enumerate() {
        let content = content_stream(page);
        let content_id = 5 + index * 2;
        objects.push(format!(
            "<< /Length {} >>\nstream\n{}endstream",
            content.len(),
            content
        ));
        objects.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {PAGE_WIDTH} {PAGE_HEIGHT}] /Resources << /Font << /F1 3 0 R /F2 4 0 R >> >> /Contents {content_id} 0 R >>"
        ));
    }
    let kids: Vec<String> = (0..page_count)
        .map(|index| format!("{} 0 R", 6 + index * 2))
        .collect();
    objects[1] = format!(
        "<< /Type /Pages /Kids [{}] /Count {page_count} >>",
        kids.join(" ")
    );
    let mut out: Vec<u8> = Vec::new();
    out.extend_from_slice(b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n");
    let mut offsets: Vec<usize> = Vec::new();
    for (index, object) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{}\nendobj\n", index + 1, object).as_bytes());
    }
    let xref_start = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n", objects.len() + 1).as_bytes());
    out.extend_from_slice(b"0000000000 65535 f \n");
    for offset in &offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_start}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    out
}

pub fn transcript_pdf_lines(state: &TuiState) -> Vec<PdfLine> {
    let mut lines = Vec::new();
    if let Some(title) = state.session_title() {
        lines.push(PdfLine::body(format!("Session: {title}")));
    }
    lines.push(PdfLine::body(format!(
        "Model: {}/{}    Workspace: {}",
        state.provider, state.model, state.cwd
    )));
    lines.push(PdfLine::blank());
    for message in &state.messages {
        let label = match message.role {
            Role::User => "User",
            Role::Assistant => "Assistant",
            Role::System => "System",
            Role::Tool => "Tool",
            Role::Divider => continue,
        };
        lines.push(PdfLine::heading(label));
        for part in &message.parts {
            match part {
                Part::Text(text) => {
                    for line in text.lines() {
                        lines.push(PdfLine::body(line));
                    }
                }
                Part::Reasoning(text) => {
                    for line in text.lines() {
                        lines.push(PdfLine::body(format!("[reasoning] {line}")));
                    }
                }
                Part::Tool(call) => {
                    lines.push(PdfLine::body(format!(
                        "[tool] {} {}",
                        call.name, call.summary
                    )));
                }
                Part::Subagent(subagent) => {
                    lines.push(PdfLine::body(format!(
                        "[subagent {}] {}",
                        subagent.id, subagent.text
                    )));
                }
            }
        }
        lines.push(PdfLine::blank());
    }
    lines.push(PdfLine::body(format!(
        "Tokens: {} in / {} out    Cost: ${:.4}",
        state.input_tokens,
        state.output_tokens,
        state.cost_micros as f64 / 1_000_000.0
    )));
    lines
}

pub fn session_pdf_lines(state: &SessionState) -> Vec<PdfLine> {
    let mut lines = Vec::new();
    lines.push(PdfLine::body(format!(
        "Session: {}    Model: {}    Workspace: {}",
        state.id, state.model, state.cwd
    )));
    lines.push(PdfLine::blank());
    for message in &state.messages {
        let label = match message.role {
            tipple_provider::Role::User => "User",
            tipple_provider::Role::Assistant => "Assistant",
            tipple_provider::Role::System => "System",
            tipple_provider::Role::Tool => "Tool",
        };
        lines.push(PdfLine::heading(label));
        for block in &message.content {
            match block {
                tipple_provider::Content::Text { text } => {
                    for line in text.lines() {
                        lines.push(PdfLine::body(line));
                    }
                }
                tipple_provider::Content::Thinking { thinking, .. } => {
                    for line in thinking.lines() {
                        lines.push(PdfLine::body(format!("[reasoning] {line}")));
                    }
                }
                tipple_provider::Content::ToolUse { name, input, .. } => {
                    lines.push(PdfLine::body(format!("[tool] {name} {input}")));
                }
                tipple_provider::Content::ToolResult {
                    content, is_error, ..
                } => {
                    let tag = if *is_error { "error" } else { "result" };
                    lines.push(PdfLine::body(format!("[{tag}] {content}")));
                }
                tipple_provider::Content::Image(image) => {
                    lines.push(PdfLine::body(format!(
                        "[image attachment: {}]",
                        image.media_type
                    )));
                }
            }
        }
        lines.push(PdfLine::blank());
    }
    lines.push(PdfLine::body(format!(
        "Tokens: {} in / {} out    Cost: ${:.4}",
        state.usage.input_tokens,
        state.usage.output_tokens,
        state.cost_usd.unwrap_or(0.0)
    )));
    lines
}

pub fn render_transcript_pdf(state: &TuiState) -> Vec<u8> {
    let title = state
        .session_title()
        .unwrap_or_else(|| "TippleTree transcript".to_string());
    render_pdf(&title, &transcript_pdf_lines(state))
}

pub fn render_session_pdf(state: &SessionState) -> Vec<u8> {
    let title = state
        .title
        .clone()
        .unwrap_or_else(|| format!("Session {}", state.id));
    render_pdf(&title, &session_pdf_lines(state))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pdf_contains_header_fonts_trailer_and_xref() {
        let lines = vec![
            PdfLine::heading("User"),
            PdfLine::body("hello (world) \\ test"),
            PdfLine::blank(),
            PdfLine::body("a".repeat(200)),
        ];
        let pdf = render_pdf("Transcript", &lines);
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.starts_with("%PDF-1.4\n"));
        assert!(text.contains("/Type /Catalog /Pages 2 0 R"));
        assert!(text.contains("/BaseFont /Helvetica"));
        assert!(text.contains("/BaseFont /Helvetica-Bold"));
        assert!(text.contains("hello \\(world\\) \\\\ test"));
        assert!(text.contains("xref\n"));
        assert!(text.contains("startxref\n"));
        assert!(text.trim_end().ends_with("%%EOF"));
        let marker = b"startxref\n";
        let xref_at = pdf
            .windows(marker.len())
            .position(|window| window == marker)
            .unwrap()
            + marker.len();
        let offset: usize = String::from_utf8_lossy(&pdf[xref_at..])
            .lines()
            .next()
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert!(pdf[offset..].starts_with(b"xref\n"));
        assert!(text.contains("/Type /Page "));
    }

    #[test]
    fn long_transcripts_paginate_and_escape_non_ascii() {
        let mut lines = Vec::new();
        for index in 0..140 {
            lines.push(PdfLine::body(format!("line {index} — café")));
        }
        let pdf = render_pdf("Long", &lines);
        let text = String::from_utf8_lossy(&pdf);
        let pages = text.matches("/Type /Page ").count();
        assert!(pages >= 3, "expected multiple pages, got {pages}");
        assert!(text.contains("caf\\351"));
        assert!(text.matches("/Type /Pages").count() == 1);
    }

    #[test]
    fn wraps_words_and_splits_oversized_tokens() {
        let wrapped = wrap_line("one two three four", 8);
        assert_eq!(wrapped, vec!["one two", "three", "four"]);
        let long = wrap_line(&"x".repeat(25), 10);
        assert_eq!(long.len(), 3);
        assert!(long.iter().all(|line| line.chars().count() <= 10));
    }
}
