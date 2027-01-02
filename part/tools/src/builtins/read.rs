use std::fs;

use serde_json::{json, Value};

use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};
use crate::util::{first_lines, path_to_display, truncate_output};
use tipple_config::Permission;
use tipple_sandbox::PathMode;

const MAX_CONTENT_CHARS: usize = 100_000;
const MAX_LINE_CHARS: usize = 2000;

fn clip_line(line: &str) -> String {
    let total = line.chars().count();
    if total <= MAX_LINE_CHARS {
        return line.to_string();
    }
    let mut clipped: String = line.chars().take(MAX_LINE_CHARS).collect();
    clipped.push_str(&format!(" … [line truncated: {total} chars]"));
    clipped
}

pub struct ReadTool;

#[async_trait::async_trait]
impl Tool for ReadTool {
    fn name(&self) -> &str {
        "read"
    }

    fn description(&self) -> &str {
        "Read a file, optionally limited to a 1-based inclusive line range"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {"type": "string", "description": "Path to the file"},
                "start_line": {"type": "integer", "description": "First line to read, 1-based"},
                "end_line": {"type": "integer", "description": "Last line to read, inclusive"}
            },
            "required": ["path"]
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Allow)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let path = input
            .get("path")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidArgs("missing path".to_string()))?;
        let full_path = ctx.check_path(path, PathMode::Read)?;
        let content = match tipple_sandbox::read_file_no_follow(&full_path).and_then(|bytes| {
            String::from_utf8(bytes).map_err(|_| {
                std::io::Error::new(std::io::ErrorKind::InvalidData, "file is not valid utf-8")
            })
        }) {
            Ok(content) => content,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Ok(ToolOutput::error(
                    ToolKind::Read,
                    path.to_string(),
                    format!("file not found: {path}"),
                ));
            }
            Err(err) if err.kind() == std::io::ErrorKind::InvalidData => {
                let size = fs::metadata(&full_path)
                    .map(|meta| meta.len())
                    .unwrap_or_default();
                return Ok(ToolOutput::error(
                    ToolKind::Read,
                    path.to_string(),
                    format!("binary file: {path} is not valid UTF-8 ({size} bytes)"),
                ));
            }
            Err(err) => return Err(ToolError::Io(err.to_string())),
        };
        let lines: Vec<&str> = content.lines().collect();
        let total = lines.len();
        let start = match input.get("start_line") {
            None | Some(Value::Null) => 1,
            Some(value) => match value.as_u64() {
                Some(number) => number as usize,
                None => {
                    return Ok(ToolOutput::error(
                        ToolKind::Read,
                        path.to_string(),
                        "start_line must be a non-negative integer".to_string(),
                    ));
                }
            },
        };
        let end = match input.get("end_line") {
            None | Some(Value::Null) => total.max(start),
            Some(value) => match value.as_u64() {
                Some(number) => number as usize,
                None => {
                    return Ok(ToolOutput::error(
                        ToolKind::Read,
                        path.to_string(),
                        "end_line must be a non-negative integer".to_string(),
                    ));
                }
            },
        };
        if start == 0 || end < start {
            return Ok(ToolOutput::error(
                ToolKind::Read,
                path.to_string(),
                format!("invalid line range {start}..{end}"),
            ));
        }
        if total > 0 && start > total {
            return Ok(ToolOutput::error(
                ToolKind::Read,
                path.to_string(),
                format!("line {start} is past the end of the file ({total} lines)"),
            ));
        }
        let start_index = start.saturating_sub(1).min(total);
        let end_index = end.min(total);
        let mut numbered = String::new();
        for (offset, line) in lines[start_index..end_index].iter().enumerate() {
            numbered.push_str(&format!(
                "{:>5}\t{}\n",
                start_index + offset + 1,
                clip_line(line)
            ));
        }
        let numbered = truncate_output(&numbered, MAX_CONTENT_CHARS);
        ctx.record_content(&full_path, &content);
        let preview = first_lines(&numbered, 12);
        let source = path_to_display(&full_path);
        let guarded = crate::injection::annotate_untrusted(&numbered, &source);
        Ok(ToolOutput::new(
            guarded,
            ToolDisplay::new(ToolKind::Read, source).with_preview(preview),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn reads_line_ranges() {
        let dir = std::env::temp_dir().join(format!("tipple-read-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("sample.txt");
        fs::write(&file, "one\ntwo\nthree\nfour\n").unwrap();
        let ctx = ToolContext::new(&dir);
        let tool = ReadTool;
        let output = tool
            .execute(
                json!({"path": "sample.txt", "start_line": 2, "end_line": 3}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(!output.is_error);
        assert!(!output.content.contains("2\tone"));
        assert!(output.content.contains("    2\ttwo"));
        assert!(output.content.contains("    3\tthree"));
        assert!(!output.content.contains("four"));
        assert_eq!(output.display.kind, ToolKind::Read);
        let past_end = tool
            .execute(json!({"path": "sample.txt", "start_line": 9}), &ctx)
            .await
            .unwrap();
        assert!(past_end.is_error);
        assert!(past_end
            .content
            .contains("line 9 is past the end of the file (4 lines)"));
        let invalid = tool
            .execute(
                json!({"path": "sample.txt", "start_line": 3, "end_line": 2}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(invalid.is_error);
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn clips_a_very_long_line() {
        let dir = std::env::temp_dir().join(format!("tipple-read-long-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let long = "é".repeat(5000);
        fs::write(dir.join("min.js"), format!("{long}\nshort line\n")).unwrap();
        let ctx = ToolContext::new(&dir);
        let output = ReadTool
            .execute(json!({"path": "min.js"}), &ctx)
            .await
            .unwrap();
        assert!(!output.is_error);
        assert!(output.content.contains("[line truncated: 5000 chars]"));
        assert!(output.content.contains("    2\tshort line"));
        let first = output.content.lines().next().unwrap();
        assert!(first.chars().count() < 2100);
        let preview = output.display.preview.clone().unwrap_or_default();
        for line in preview.lines() {
            assert!(line.chars().count() <= 201);
        }
        assert!(preview.lines().next().unwrap().ends_with('…'));
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn binary_file_is_flagged() {
        let dir = std::env::temp_dir().join(format!("tipple-read-binary-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("blob.bin"), [0x89u8, 0x50, 0x4e, 0x47, 0xff, 0xfe]).unwrap();
        let ctx = ToolContext::new(&dir);
        let output = ReadTool
            .execute(json!({"path": "blob.bin"}), &ctx)
            .await
            .unwrap();
        assert!(output.is_error);
        assert!(output.content.contains("binary file: blob.bin"));
        let empty = {
            fs::write(dir.join("empty.txt"), "").unwrap();
            ReadTool
                .execute(json!({"path": "empty.txt", "start_line": 1}), &ctx)
                .await
                .unwrap()
        };
        assert!(!empty.is_error);
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn rejects_negative_and_non_integer_line_bounds() {
        let dir = std::env::temp_dir().join(format!("tipple-read-bounds-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("sample.txt"), "one\ntwo\nthree\n").unwrap();
        let ctx = ToolContext::new(&dir);
        let tool = ReadTool;
        let negative_start = tool
            .execute(json!({"path": "sample.txt", "start_line": -1}), &ctx)
            .await
            .unwrap();
        assert!(negative_start.is_error);
        assert!(negative_start.content.contains("start_line"));
        let string_end = tool
            .execute(json!({"path": "sample.txt", "end_line": "2"}), &ctx)
            .await
            .unwrap();
        assert!(string_end.is_error);
        assert!(string_end.content.contains("end_line"));
        let float_start = tool
            .execute(json!({"path": "sample.txt", "start_line": 1.5}), &ctx)
            .await
            .unwrap();
        assert!(float_start.is_error);
        assert!(float_start.content.contains("start_line"));
        let _ = fs::remove_dir_all(&dir);
    }
}
