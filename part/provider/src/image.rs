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
        let media = ImageMediaType::sniff(bytes)
            .ok_or_else(|| "unsupported image type (expected png, jpeg, gif, or webp)".to_string())?;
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
            None => ImageMediaType::sniff(bytes)
                .ok_or_else(|| "unsupported image type (expected png, jpeg, gif, or webp)".to_string())?,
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
    fn session_sanitization_bounds_inline_bytes() {
        let mut bytes = PNG.to_vec();
        bytes.extend(std::iter::repeat(0u8).take(64));
        let image = ImageContent::from_bytes(&bytes, None, 1024).unwrap();
        let bounded = image.bounded_for_session(16);
        assert!(matches!(bounded.source, ImageSource::Path { .. }));
        assert_eq!(bounded.hash, image.hash);
    }
}
