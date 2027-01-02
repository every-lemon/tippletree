use std::fs;
use std::io::{Read, Write};

use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use flate2::Compression;
use serde_json::{json, Value};
use tipple_provider::MAX_IMAGE_BYTES;
use tipple_sandbox::PathMode;

use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};

const PNG_SIGNATURE: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];
const DEFAULT_THRESHOLD: f64 = 0.01;

pub struct ScreenshotCompareTool;

struct DecodedImage {
    width: usize,
    height: usize,
    rgba: Vec<u8>,
}

#[async_trait::async_trait]
impl Tool for ScreenshotCompareTool {
    fn name(&self) -> &str {
        "screenshot_compare"
    }

    fn description(&self) -> &str {
        "Compare two PNG screenshots pixel by pixel and report whether the fraction of differing pixels exceeds a threshold, optionally writing a diff PNG"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "baseline": {"type": "string", "description": "Path to the baseline PNG screenshot"},
                "current": {"type": "string", "description": "Path to the current PNG screenshot"},
                "threshold": {
                    "type": "number",
                    "description": "Maximum fraction of differing pixels allowed, from 0 to 1 (default 0.01)"
                },
                "diff_path": {
                    "type": "string",
                    "description": "Optional path to write a diff PNG with differing pixels highlighted in red"
                }
            },
            "required": ["baseline", "current"]
        })
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let baseline_path = input
            .get("baseline")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidArgs("missing baseline".to_string()))?;
        let current_path = input
            .get("current")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidArgs("missing current".to_string()))?;
        let threshold = match input.get("threshold") {
            None | Some(Value::Null) => DEFAULT_THRESHOLD,
            Some(value) => value
                .as_f64()
                .ok_or_else(|| ToolError::InvalidArgs("threshold must be a number".to_string()))?,
        };
        if !(0.0..=1.0).contains(&threshold) {
            return Err(ToolError::InvalidArgs(
                "threshold must be between 0 and 1".to_string(),
            ));
        }
        let baseline = match load_image(ctx, baseline_path) {
            Ok(image) => image,
            Err(message) => {
                return Ok(ToolOutput::error(
                    ToolKind::Read,
                    "screenshot_compare",
                    message,
                ))
            }
        };
        let current = match load_image(ctx, current_path) {
            Ok(image) => image,
            Err(message) => {
                return Ok(ToolOutput::error(
                    ToolKind::Read,
                    "screenshot_compare",
                    message,
                ))
            }
        };
        if baseline.width != current.width || baseline.height != current.height {
            return Ok(ToolOutput::error(
                ToolKind::Read,
                "screenshot_compare",
                format!(
                    "size mismatch: baseline is {}x{}, current is {}x{}",
                    baseline.width, baseline.height, current.width, current.height
                ),
            ));
        }
        let total = baseline.width * baseline.height;
        let mut different = 0usize;
        let mut diff = Vec::with_capacity(baseline.rgba.len());
        for (left, right) in baseline
            .rgba
            .chunks_exact(4)
            .zip(current.rgba.chunks_exact(4))
        {
            if left == right {
                let shade = ((left[0] as u16 + left[1] as u16 + left[2] as u16) / 12) as u8;
                diff.extend_from_slice(&[shade, shade, shade, 255]);
            } else {
                different += 1;
                diff.extend_from_slice(&[255, 0, 0, 255]);
            }
        }
        if let Some(diff_path) = input.get("diff_path").and_then(Value::as_str) {
            let resolved = ctx.check_path(diff_path, PathMode::Write)?;
            if let Some(parent) = resolved.parent() {
                fs::create_dir_all(parent).map_err(|err| ToolError::Io(err.to_string()))?;
            }
            let png = encode_png(baseline.width, baseline.height, &diff)
                .map_err(|message| ToolError::Io(message))?;
            tipple_sandbox::write_file_no_follow(&resolved, &png)
                .map_err(|err| ToolError::Io(err.to_string()))?;
        }
        let fraction = if total == 0 {
            0.0
        } else {
            different as f64 / total as f64
        };
        let summary = format!(
            "{} vs {}: {}x{}, {} of {} pixels differ ({:.4}%), threshold {:.2}%",
            baseline_path,
            current_path,
            baseline.width,
            baseline.height,
            different,
            total,
            fraction * 100.0,
            threshold * 100.0
        );
        let display = ToolDisplay::new(ToolKind::Read, "screenshot_compare").with_preview(format!(
            "{} differing pixels ({:.4}%)",
            different,
            fraction * 100.0
        ));
        if fraction > threshold {
            return Ok(ToolOutput::error(
                ToolKind::Read,
                "screenshot_compare",
                format!("screenshots differ beyond threshold: {summary}"),
            ));
        }
        Ok(ToolOutput::new(
            format!("screenshots match within threshold: {summary}"),
            display,
        ))
    }
}

fn load_image(ctx: &ToolContext, path: &str) -> Result<DecodedImage, String> {
    let resolved = ctx
        .check_path(path, PathMode::Read)
        .map_err(|err| format!("cannot read {path}: {err}"))?;
    let metadata = fs::metadata(&resolved).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            format!("file not found: {path}")
        } else {
            format!("cannot read {path}: {err}")
        }
    })?;
    if metadata.len() as usize > MAX_IMAGE_BYTES {
        return Err(format!(
            "{path} is {} bytes, limit is {MAX_IMAGE_BYTES} bytes",
            metadata.len()
        ));
    }
    let bytes = tipple_sandbox::read_file_no_follow(&resolved)
        .map_err(|err| format!("cannot read {path}: {err}"))?;
    decode_png(&bytes).map_err(|err| format!("{path}: {err}"))
}

fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn decode_png(bytes: &[u8]) -> Result<DecodedImage, String> {
    if !bytes.starts_with(&PNG_SIGNATURE) {
        return Err("not a PNG file".to_string());
    }
    let mut offset = PNG_SIGNATURE.len();
    let mut header: Option<(usize, usize, u8, u8)> = None;
    let mut idat = Vec::new();
    let mut saw_end = false;
    while offset + 12 <= bytes.len() {
        let length = read_u32(bytes, offset).ok_or_else(|| "truncated PNG chunk".to_string())?;
        let length = length as usize;
        let chunk_type = bytes
            .get(offset + 4..offset + 8)
            .ok_or_else(|| "truncated PNG chunk".to_string())?;
        let data_start = offset + 8;
        let data_end = data_start
            .checked_add(length)
            .ok_or_else(|| "PNG chunk length overflow".to_string())?;
        let data = bytes
            .get(data_start..data_end)
            .ok_or_else(|| "truncated PNG chunk".to_string())?;
        let next = data_end
            .checked_add(4)
            .ok_or_else(|| "PNG chunk length overflow".to_string())?;
        if next > bytes.len() {
            return Err("truncated PNG chunk".to_string());
        }
        match chunk_type {
            b"IHDR" => {
                if data.len() != 13 {
                    return Err("invalid PNG header".to_string());
                }
                let width = read_u32(data, 0).ok_or_else(|| "invalid PNG header".to_string())?;
                let height = read_u32(data, 4).ok_or_else(|| "invalid PNG header".to_string())?;
                let bit_depth = data[8];
                let color_type = data[9];
                let compression = data[10];
                let filter = data[11];
                let interlace = data[12];
                if width == 0 || height == 0 {
                    return Err("invalid PNG dimensions".to_string());
                }
                if bit_depth != 8 || compression != 0 || filter != 0 || interlace != 0 {
                    return Err(
                        "unsupported PNG format: expected non-interlaced 8-bit pixels".to_string(),
                    );
                }
                if !matches!(color_type, 0 | 2 | 4 | 6) {
                    return Err(format!("unsupported PNG color type {color_type}"));
                }
                header = Some((width as usize, height as usize, bit_depth, color_type));
            }
            b"IDAT" => idat.extend_from_slice(data),
            b"IEND" => {
                saw_end = true;
                break;
            }
            _ => {}
        }
        offset = next;
    }
    if !saw_end {
        return Err("PNG is missing IEND".to_string());
    }
    let (width, height, _, color_type) = header.ok_or_else(|| "PNG is missing IHDR".to_string())?;
    let channels = match color_type {
        0 | 4 => 1,
        2 => 3,
        6 => 4,
        other => return Err(format!("unsupported PNG color type {other}")),
    };
    let bpp = match color_type {
        0 => 1,
        2 => 3,
        4 => 2,
        6 => 4,
        other => return Err(format!("unsupported PNG color type {other}")),
    };
    let stride = width
        .checked_mul(bpp)
        .ok_or_else(|| "PNG dimensions overflow".to_string())?;
    let raw_len = height
        .checked_mul(stride + 1)
        .ok_or_else(|| "PNG dimensions overflow".to_string())?;
    let mut decoder = ZlibDecoder::new(idat.as_slice());
    let mut raw = Vec::with_capacity(raw_len);
    decoder
        .read_to_end(&mut raw)
        .map_err(|err| format!("invalid PNG image data: {err}"))?;
    if raw.len() != raw_len {
        return Err("PNG image data has the wrong size".to_string());
    }
    let mut previous = vec![0u8; stride];
    let mut rows = Vec::with_capacity(height * stride);
    for y in 0..height {
        let start = y * (stride + 1);
        let filter_type = raw[start];
        let mut row = raw[start + 1..start + 1 + stride].to_vec();
        for x in 0..stride {
            let left = if x >= bpp { row[x - bpp] } else { 0 };
            let up = previous[x];
            let up_left = if x >= bpp { previous[x - bpp] } else { 0 };
            let predictor = match filter_type {
                0 => 0,
                1 => left,
                2 => up,
                3 => ((left as u16 + up as u16) / 2) as u8,
                4 => paeth(left, up, up_left),
                other => return Err(format!("unsupported PNG filter type {other}")),
            };
            row[x] = row[x].wrapping_add(predictor);
        }
        rows.extend_from_slice(&row);
        previous = row;
    }
    let pixel_count = width
        .checked_mul(height)
        .ok_or_else(|| "PNG dimensions overflow".to_string())?;
    let mut rgba = Vec::with_capacity(pixel_count * 4);
    for pixel in rows.chunks_exact(channels) {
        match color_type {
            0 => rgba.extend_from_slice(&[pixel[0], pixel[0], pixel[0], 255]),
            2 => rgba.extend_from_slice(&[pixel[0], pixel[1], pixel[2], 255]),
            4 => rgba.extend_from_slice(&[pixel[0], pixel[0], pixel[0], pixel[1]]),
            6 => rgba.extend_from_slice(&pixel[..4]),
            other => return Err(format!("unsupported PNG color type {other}")),
        }
    }
    Ok(DecodedImage {
        width,
        height,
        rgba,
    })
}

fn paeth(left: u8, up: u8, up_left: u8) -> u8 {
    let estimate = left as i16 + up as i16 - up_left as i16;
    let left_delta = (estimate - left as i16).abs();
    let up_delta = (estimate - up as i16).abs();
    let up_left_delta = (estimate - up_left as i16).abs();
    if left_delta <= up_delta && left_delta <= up_left_delta {
        left
    } else if up_delta <= up_left_delta {
        up
    } else {
        up_left
    }
}

fn encode_png(width: usize, height: usize, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let stride = width
        .checked_mul(4)
        .ok_or_else(|| "PNG dimensions overflow".to_string())?;
    if rgba.len() != height * stride {
        return Err("PNG pixel buffer has the wrong size".to_string());
    }
    let mut raw = Vec::with_capacity(height * (stride + 1));
    for row in rgba.chunks_exact(stride) {
        raw.push(0);
        raw.extend_from_slice(row);
    }
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder
        .write_all(&raw)
        .map_err(|err| format!("cannot compress PNG: {err}"))?;
    let compressed = encoder
        .finish()
        .map_err(|err| format!("cannot compress PNG: {err}"))?;
    let mut png = Vec::new();
    png.extend_from_slice(&PNG_SIGNATURE);
    let mut header = Vec::with_capacity(13);
    header.extend_from_slice(&(width as u32).to_be_bytes());
    header.extend_from_slice(&(height as u32).to_be_bytes());
    header.extend_from_slice(&[8, 6, 0, 0, 0]);
    write_chunk(&mut png, b"IHDR", &header);
    write_chunk(&mut png, b"IDAT", &compressed);
    write_chunk(&mut png, b"IEND", &[]);
    Ok(png)
}

fn write_chunk(out: &mut Vec<u8>, chunk_type: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(chunk_type);
    out.extend_from_slice(data);
    let mut crc_input = Vec::with_capacity(4 + data.len());
    crc_input.extend_from_slice(chunk_type);
    crc_input.extend_from_slice(data);
    out.extend_from_slice(&crc32(&crc_input).to_be_bytes());
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &byte in bytes {
        crc ^= byte as u32;
        for _ in 0..8 {
            if crc & 1 != 0 {
                crc = (crc >> 1) ^ 0xedb8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn write_to_dir(dir: &std::path::Path, name: &str, rgba: &[u8], width: usize, height: usize) {
        let png = encode_png(width, height, rgba).unwrap();
        fs::write(dir.join(name), png).unwrap();
    }

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tipple-screenshot-compare-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    const RED: [u8; 16] = [
        255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255,
    ];
    const BLUE: [u8; 16] = [
        0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255,
    ];

    #[tokio::test]
    async fn identical_screenshots_pass() {
        let dir = temp_dir("identical");
        write_to_dir(&dir, "a.png", &RED, 2, 2);
        write_to_dir(&dir, "b.png", &RED, 2, 2);
        let output = ScreenshotCompareTool
            .execute(
                json!({"baseline": "a.png", "current": "b.png"}),
                &ToolContext::new(&dir),
            )
            .await
            .unwrap();
        assert!(!output.is_error);
        assert!(output.content.contains("0 of 4 pixels differ"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn reports_threshold_and_writes_diff() {
        let dir = temp_dir("different");
        write_to_dir(&dir, "a.png", &RED, 2, 2);
        write_to_dir(&dir, "b.png", &BLUE, 2, 2);
        let ctx = ToolContext::new(&dir);
        let failing = ScreenshotCompareTool
            .execute(
                json!({"baseline": "a.png", "current": "b.png", "diff_path": "diff.png"}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(failing.is_error);
        assert!(failing.content.contains("4 of 4 pixels differ"));
        let diff = fs::read(dir.join("diff.png")).unwrap();
        let decoded = decode_png(&diff).unwrap();
        assert_eq!(decoded.rgba, vec![255, 0, 0, 255].repeat(4));

        let passing = ScreenshotCompareTool
            .execute(
                json!({"baseline": "a.png", "current": "b.png", "threshold": 1.0}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(!passing.is_error);
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn rejects_dimension_mismatch_and_bad_threshold() {
        let dir = temp_dir("mismatch");
        write_to_dir(&dir, "a.png", &RED, 2, 2);
        write_to_dir(&dir, "b.png", &RED[..4], 1, 1);
        let ctx = ToolContext::new(&dir);
        let mismatch = ScreenshotCompareTool
            .execute(json!({"baseline": "a.png", "current": "b.png"}), &ctx)
            .await
            .unwrap();
        assert!(mismatch.is_error);
        assert!(mismatch.content.contains("size mismatch"));
        let invalid = ScreenshotCompareTool
            .execute(
                json!({"baseline": "a.png", "current": "a.png", "threshold": 1.5}),
                &ctx,
            )
            .await;
        assert!(matches!(invalid, Err(ToolError::InvalidArgs(_))));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn decodes_rgb_and_round_trips_rgba() {
        let png = encode_png(1, 1, &[10, 20, 30, 40]).unwrap();
        let decoded = decode_png(&png).unwrap();
        assert_eq!((decoded.width, decoded.height), (1, 1));
        assert_eq!(decoded.rgba, vec![10, 20, 30, 40]);
        assert!(decode_png(b"not a png").is_err());
    }
}
