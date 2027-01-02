use std::fs;

use serde_json::{json, Value};

use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};
use crate::util::path_to_display;
use tipple_provider::{ImageContent, MAX_IMAGE_BYTES};
use tipple_sandbox::PathMode;

pub struct ReadImageTool;

#[async_trait::async_trait]
impl Tool for ReadImageTool {
    fn name(&self) -> &str {
        "read_image"
    }

    fn description(&self) -> &str {
        "Read a local image file (png, jpeg, gif, webp) and attach it as an image content block"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {"type": "string", "description": "Path to the image file"}
            },
            "required": ["path"]
        })
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let path = input
            .get("path")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidArgs("missing path".to_string()))?;
        let full_path = ctx.check_path(path, PathMode::Read)?;
        let metadata = match fs::metadata(&full_path) {
            Ok(metadata) => metadata,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Ok(ToolOutput::error(
                    ToolKind::Read,
                    path.to_string(),
                    format!("file not found: {path}"),
                ));
            }
            Err(err) => return Err(ToolError::Io(err.to_string())),
        };
        if metadata.len() as usize > MAX_IMAGE_BYTES {
            return Ok(ToolOutput::error(
                ToolKind::Read,
                path.to_string(),
                format!(
                    "image is {} bytes, limit is {MAX_IMAGE_BYTES} bytes",
                    metadata.len()
                ),
            ));
        }
        let bytes = tipple_sandbox::read_file_no_follow(&full_path)
            .map_err(|err| ToolError::Io(err.to_string()))?;
        let image = match ImageContent::from_file(path, &bytes, MAX_IMAGE_BYTES) {
            Ok(image) => image,
            Err(message) => {
                return Ok(ToolOutput::error(ToolKind::Read, path.to_string(), message));
            }
        };
        let content = format!(
            "attached image {path} ({}, {} bytes)",
            image.media_type,
            bytes.len()
        );
        let mut output = ToolOutput::new(
            content,
            ToolDisplay::new(ToolKind::Read, path_to_display(&full_path))
                .with_preview(format!("image {}", image.media_type)),
        );
        output.images.push(image);
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const PNG: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tipple-read-image-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[tokio::test]
    async fn reads_supported_image_and_attaches_block() {
        let dir = temp_dir("ok");
        fs::write(dir.join("pixel.png"), PNG).unwrap();
        let ctx = ToolContext::new(&dir);
        let output = ReadImageTool
            .execute(json!({"path": "pixel.png"}), &ctx)
            .await
            .unwrap();
        assert!(!output.is_error);
        assert_eq!(output.images.len(), 1);
        assert_eq!(output.images[0].media_type, "image/png");
        assert!(output.images[0].hash.is_some());
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn rejects_unsupported_and_oversized_files() {
        let dir = temp_dir("bad");
        fs::write(dir.join("notes.txt"), b"not an image").unwrap();
        fs::write(dir.join("huge.png"), vec![0u8; MAX_IMAGE_BYTES + 1]).unwrap();
        let ctx = ToolContext::new(&dir);
        let unsupported = ReadImageTool
            .execute(json!({"path": "notes.txt"}), &ctx)
            .await
            .unwrap();
        assert!(unsupported.is_error);
        let oversized = ReadImageTool
            .execute(json!({"path": "huge.png"}), &ctx)
            .await
            .unwrap();
        assert!(oversized.is_error);
        assert!(oversized.content.contains("limit"));
        let _ = fs::remove_dir_all(&dir);
    }
}
