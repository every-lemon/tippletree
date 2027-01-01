use std::fs;
use std::path::Path;

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use serde::{Deserialize, Serialize};

pub const MAX_IMAGE_BYTES: usize = 5 * 1024 * 1024;
pub const MAX_SESSION_INLINE_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageMediaType {
    Png,
    Jpeg,
    Gif,
    Webp,
}

impl ImageMediaType {
    pub fn mime(&self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Gif => "image/gif",
            Self::Webp => "image/webp",
        }
    }

    pub fn extension(&self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Gif => "gif",
            Self::Webp => "webp",
        }
    }

    pub fn from_mime(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "image/png" => Some(Self::Png),
            "image/jpeg" | "image/jpg" => Some(Self::Jpeg),
            "image/gif" => Some(Self::Gif),
            "image/webp" => Some(Self::Webp),
            _ => None,
        }
    }

    pub fn sniff(bytes: &[u8]) -> Option<Self> {
        if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            return Some(Self::Png);
        }
        if bytes.starts_with(b"\xff\xd8\xff") {
            return Some(Self::Jpeg);
        }
        if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
            return Some(Self::Gif);
        }
        if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
            return Some(Self::Webp);
        }
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ImageSource {
    Path { path: String },
    Base64 { data: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageContent {
    pub media_type: String,
    pub source: ImageSource,
    #[serde(default)]
    pub hash: Option<String>,
    #[serde(default)]
    pub size_bytes: Option<usize>,
}

impl ImageContent {
    pub fn from_file(
        path: impl Into<String>,
        bytes: &[u8],
        max_bytes: usize,
    ) -> Result<Self, String> {
        if bytes.len() > max_bytes {
            return Err(format!(
                "image is {} bytes, limit is {max_bytes} bytes",
                bytes.len()
            ));
        }
        let media = ImageMediaType::sniff(bytes).ok_or_else(|| {
            "unsupported image type (expected png, jpeg, gif, or webp)".to_string()
        })?;
        Ok(Self {
            media_type: media.mime().to_string(),
            source: ImageSource::Path { path: path.into() },
            hash: Some(content_hash(bytes)),
            size_bytes: Some(bytes.len()),
        })
    }

    pub fn from_bytes(
        bytes: &[u8],
        media_type: Option<&str>,
        max_bytes: usize,
    ) -> Result<Self, String> {
        if bytes.len() > max_bytes {
            return Err(format!(
                "image is {} bytes, limit is {max_bytes} bytes",
                bytes.len()
            ));
        }
        let media = match media_type {
            Some(mime) => ImageMediaType::from_mime(mime)
                .ok_or_else(|| format!("unsupported image media type: {mime}"))?,
            None => ImageMediaType::sniff(bytes).ok_or_else(|| {
                "unsupported image type (expected png, jpeg, gif, or webp)".to_string()
            })?,
        };
        Ok(Self {
            media_type: media.mime().to_string(),
            source: ImageSource::Base64 {
                data: STANDARD.encode(bytes),
            },
            hash: Some(content_hash(bytes)),
            size_bytes: Some(bytes.len()),
        })
    }

    pub fn from_path(path: &Path, max_bytes: usize) -> Result<Self, String> {
        let metadata = fs::metadata(path).map_err(|err| format!("read failed: {err}"))?;
        if metadata.len() as usize > max_bytes {
            return Err(format!(
                "image is {} bytes, limit is {max_bytes} bytes",
                metadata.len()
            ));
        }
        let bytes = fs::read(path).map_err(|err| format!("read failed: {err}"))?;
        Self::from_file(path.to_string_lossy().to_string(), &bytes, max_bytes)
    }

    pub fn bytes(&self) -> Result<Vec<u8>, String> {
        match &self.source {
            ImageSource::Base64 { data } => STANDARD
                .decode(data)
                .map_err(|err| format!("invalid base64 image: {err}")),
            ImageSource::Path { path } => {
                if path.is_empty() {
                    return Err("image path is empty".to_string());
                }
                fs::read(path).map_err(|err| format!("failed to read image {path}: {err}"))
            }
        }
    }

    pub fn base64(&self) -> Result<String, String> {
        match &self.source {
            ImageSource::Base64 { data } => Ok(data.clone()),
            ImageSource::Path { .. } => Ok(STANDARD.encode(self.bytes()?)),
        }
    }

    pub fn bounded_for_session(&self, max_inline_bytes: usize) -> Self {
        match &self.source {
            ImageSource::Base64 { data } if data.len() > max_inline_bytes => Self {
                media_type: self.media_type.clone(),
                source: ImageSource::Path {
                    path: String::new(),
                },
                hash: self.hash.clone(),
                size_bytes: self.size_bytes,
            },
            _ => self.clone(),
        }
    }

    pub fn sanitize_for_session(&self) -> Self {
        self.bounded_for_session(MAX_SESSION_INLINE_BYTES)
    }

    pub fn dimensions(&self) -> Option<(u32, u32)> {
        let bytes = self.bytes().ok()?;
        image_dimensions(&bytes)
    }
}

pub fn image_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() >= 24 && bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        return Some((width, height));
    }
    if bytes.len() >= 10 && (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        let width = u16::from_le_bytes([bytes[6], bytes[7]]) as u32;
        let height = u16::from_le_bytes([bytes[8], bytes[9]]) as u32;
        return Some((width, height));
    }
    if bytes.len() >= 4 && bytes[0] == 0xff && bytes[1] == 0xd8 {
        let mut index = 2usize;
        while index + 9 < bytes.len() {
            if bytes[index] != 0xff {
                index += 1;
                continue;
            }
            let marker = bytes[index + 1];
            index += 2;
            if marker == 0xd8 || marker == 0xd9 || marker == 0x01 || (0xd0..=0xd7).contains(&marker)
            {
                continue;
            }
            if index + 2 > bytes.len() {
                break;
            }
            let length = u16::from_be_bytes([bytes[index], bytes[index + 1]]) as usize;
            if matches!(
                marker,
                0xc0 | 0xc1
                    | 0xc2
                    | 0xc3
                    | 0xc5
                    | 0xc6
                    | 0xc7
                    | 0xc9
                    | 0xca
                    | 0xcb
                    | 0xcd
                    | 0xce
                    | 0xcf
            ) {
                if index + 7 <= bytes.len() {
                    let height = u16::from_be_bytes([bytes[index + 3], bytes[index + 4]]) as u32;
                    let width = u16::from_be_bytes([bytes[index + 5], bytes[index + 6]]) as u32;
                    return Some((width, height));
                }
                break;
            }
            if length < 2 {
                break;
            }
            index += length;
        }
    }
    if bytes.len() >= 30 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        match &bytes[12..16] {
            b"VP8X" => {
                let width =
                    1 + (bytes[24] as u32 | (bytes[25] as u32) << 8 | (bytes[26] as u32) << 16);
                let height =
                    1 + (bytes[27] as u32 | (bytes[28] as u32) << 8 | (bytes[29] as u32) << 16);
                return Some((width, height));
            }
            b"VP8 " if bytes.len() >= 30 => {
                let width = u16::from_le_bytes([bytes[26], bytes[27]]) as u32 & 0x3fff;
                let height = u16::from_le_bytes([bytes[28], bytes[29]]) as u32 & 0x3fff;
                return Some((width, height));
            }
            _ => {}
        }
    }
    None
}

pub fn save_attachment(bytes: &[u8], media_type: Option<&str>) -> Result<ImageContent, String> {
    let image = ImageContent::from_bytes(bytes, media_type, MAX_IMAGE_BYTES)?;
    let media = ImageMediaType::from_mime(&image.media_type)
        .ok_or_else(|| "unsupported image type".to_string())?;
    let hash = image.hash.clone().unwrap_or_else(|| content_hash(bytes));
    let dir = tipple_config::paths().state_dir.join("attachments");
    fs::create_dir_all(&dir).map_err(|err| format!("cannot create attachment dir: {err}"))?;
    let path = dir.join(format!("{hash}.{}", media.extension()));
    if !path.is_file() {
        fs::write(&path, bytes).map_err(|err| format!("cannot save attachment: {err}"))?;
    }
    Ok(ImageContent {
        media_type: image.media_type,
        source: ImageSource::Path {
            path: path.to_string_lossy().to_string(),
        },
        hash: Some(hash),
        size_bytes: Some(bytes.len()),
    })
}

pub fn image_from_base64(data: &str, media_type: Option<&str>) -> Result<ImageContent, String> {
    let bytes = STANDARD
        .decode(data.trim())
        .map_err(|err| format!("invalid base64 image: {err}"))?;
    save_attachment(&bytes, media_type)
}

pub fn clipboard_image() -> Result<(Vec<u8>, String), String> {
    let attempts: [(&str, &[&str]); 4] = [
        ("wl-paste", &["--no-newline", "--type", "image/png"]),
        ("wl-paste", &["--no-newline", "--type", "image/jpeg"]),
        (
            "xclip",
            &["-selection", "clipboard", "-t", "image/png", "-o"],
        ),
        (
            "xclip",
            &["-selection", "clipboard", "-t", "image/jpeg", "-o"],
        ),
    ];
    for (program, args) in attempts {
        if let Ok(output) = std::process::Command::new(program).args(args).output() {
            if output.status.success() && !output.stdout.is_empty() {
                let bytes = output.stdout;
                if let Some(media) = ImageMediaType::sniff(&bytes) {
                    return Ok((bytes, media.mime().to_string()));
                }
            }
        }
    }
    Err("no image in clipboard (tried wl-paste and xclip)".to_string())
}

pub fn supports_images(provider: &str, model: &str) -> bool {
    let provider = provider.trim().to_ascii_lowercase();
    let model_lower = model.trim().to_ascii_lowercase();
    if matches!(
        model_lower.as_str(),
        "" | "default" | "mock" | "mock-1" | "mock-2" | "demo" | "model"
    ) {
        return matches!(
            provider.as_str(),
            "anthropic" | "openai" | "gemini" | "vertex" | "openrouter" | "bedrock" | "copilot"
        );
    }
    if model_lower.contains("gpt-3.5")
        || model_lower == "gpt-4"
        || model_lower.contains("text-only")
        || model_lower.contains("text-")
    {
        return false;
    }
    let provider_supports = matches!(
        provider.as_str(),
        "anthropic" | "openai" | "gemini" | "vertex" | "openrouter" | "bedrock" | "copilot"
    ) || (matches!(provider.as_str(), "mistral" | "xai" | "groq")
        && (model_lower.contains("vision") || model_lower.contains("pixtral")));
    provider_supports
        && (model_lower.contains("vision")
            || model_lower.contains("claude")
            || model_lower.contains("gpt-4o")
            || model_lower.contains("gpt-4.1")
            || model_lower.contains("gpt-5")
            || model_lower.contains("gemini")
            || model_lower.contains("pixtral")
            || model_lower.contains("llava")
            || model_lower.contains("qwen-vl")
            || model_lower.contains("llama-3.2")
            || model_lower.starts_with("o1")
            || model_lower.starts_with("o3")
            || model_lower.starts_with("o4")
            || matches!(provider.as_str(), "anthropic" | "gemini" | "vertex"))
}

pub fn content_hash(bytes: &[u8]) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in bytes {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];

    #[test]
    fn sniffs_supported_image_types() {
        assert_eq!(ImageMediaType::sniff(&PNG), Some(ImageMediaType::Png));
        assert_eq!(
            ImageMediaType::sniff(&[0xff, 0xd8, 0xff, 0xe0]),
            Some(ImageMediaType::Jpeg)
        );
        assert_eq!(
            ImageMediaType::sniff(b"GIF89a..."),
            Some(ImageMediaType::Gif)
        );
        assert_eq!(
            ImageMediaType::sniff(b"RIFF0000WEBP"),
            Some(ImageMediaType::Webp)
        );
        assert_eq!(ImageMediaType::sniff(b"not an image"), None);
    }

    #[test]
    fn enforces_size_limit_and_media_type() {
        assert!(ImageContent::from_bytes(&PNG, None, 4).is_err());
        assert!(ImageContent::from_bytes(b"not an image", None, 100).is_err());
        assert!(ImageContent::from_bytes(&PNG, Some("image/bmp"), 100).is_err());
        let image = ImageContent::from_bytes(&PNG, None, 100).unwrap();
        assert_eq!(image.media_type, "image/png");
        assert!(image.hash.is_some());
        assert_eq!(image.bytes().unwrap(), PNG.to_vec());
        assert_eq!(image.base64().unwrap(), STANDARD.encode(PNG));
    }

    #[test]
    fn reads_image_dimensions_and_model_vision_support() {
        let mut png = vec![0u8; 24];
        png[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
        png[16..20].copy_from_slice(&640u32.to_be_bytes());
        png[20..24].copy_from_slice(&480u32.to_be_bytes());
        assert_eq!(image_dimensions(&png), Some((640, 480)));
        assert!(supports_images("anthropic", "claude-sonnet-4-5"));
        assert!(supports_images("openai", "gpt-4o"));
        assert!(supports_images("gemini", "gemini-2.5-pro"));
        assert!(supports_images("openrouter", "gpt-4o"));
        assert!(supports_images("openai", "model"));
        assert!(!supports_images("openai", "gpt-3.5-turbo"));
        assert!(!supports_images("ollama", "llama3"));
    }

    #[test]
    fn base64_helper_rejects_invalid_data() {
        assert!(image_from_base64("not-base64!!!", None).is_err());
    }

    #[test]
    fn session_sanitization_bounds_inline_bytes() {
        let mut bytes = PNG.to_vec();
        bytes.extend(std::iter::repeat(0u8).take(64));
        let image = ImageContent::from_bytes(&bytes, None, 1024).unwrap();
        let bounded = image.bounded_for_session(16);
        assert!(matches!(bounded.source, ImageSource::Path { .. }));
        assert_eq!(bounded.hash, image.hash);
    }
}
