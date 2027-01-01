use std::io::Read;

use base64::Engine;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ImageProtocol {
    #[default]
    Off,
    Kitty,
    Sixel,
}

impl ImageProtocol {
    pub fn detect() -> Self {
        Self::detect_with(|key| std::env::var(key).ok())
    }

    pub fn detect_with<F: Fn(&str) -> Option<String>>(env: F) -> Self {
        if let Some(raw) =
            env("TIPPLE_TREE_IMAGE_PROTOCOL").or_else(|| env("TIPPLETREE_IMAGE_PROTOCOL"))
        {
            match raw.trim().to_ascii_lowercase().as_str() {
                "kitty" => return Self::Kitty,
                "sixel" => return Self::Sixel,
                "off" | "none" | "0" | "false" | "no" => return Self::Off,
                _ => {}
            }
        }
        let term = env("TERM").unwrap_or_default().to_ascii_lowercase();
        let program = env("TERM_PROGRAM").unwrap_or_default().to_ascii_lowercase();
        if env("KITTY_WINDOW_ID").is_some()
            || env("WEZTERM_EXECUTABLE").is_some()
            || term.contains("kitty")
            || term.contains("ghostty")
            || program == "ghostty"
            || program == "wezterm"
        {
            return Self::Kitty;
        }
        if term.contains("sixel")
            || term.contains("foot")
            || term.contains("mlterm")
            || term.contains("yaft")
            || program == "foot"
        {
            return Self::Sixel;
        }
        Self::Off
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Kitty => "kitty",
            Self::Sixel => "sixel",
            Self::Off => "off",
        }
    }
}

pub const IMAGE_ID: u32 = 1;

pub fn is_png(bytes: &[u8]) -> bool {
    bytes.len() >= 8 && bytes.starts_with(b"\x89PNG\r\n\x1a\n")
}

pub fn png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if !is_png(bytes) || bytes.len() < 24 || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    if width == 0 || height == 0 {
        return None;
    }
    Some((width, height))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RgbImage {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u8>,
}

pub fn decode_png(bytes: &[u8]) -> Result<RgbImage, String> {
    if !is_png(bytes) {
        return Err("not a PNG file".to_string());
    }
    let mut pos = 8usize;
    let mut width = 0usize;
    let mut height = 0usize;
    let mut bit_depth = 0u8;
    let mut color_type = 0u8;
    let mut interlace = 0u8;
    let mut palette: Vec<[u8; 3]> = Vec::new();
    let mut data: Vec<u8> = Vec::new();
    while pos + 8 <= bytes.len() {
        let len = u32::from_be_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]])
            as usize;
        let kind = &bytes[pos + 4..pos + 8];
        let start = pos + 8;
        let end = start
            .checked_add(len)
            .ok_or_else(|| "truncated PNG chunk".to_string())?;
        if end + 4 > bytes.len() {
            return Err("truncated PNG chunk".to_string());
        }
        let payload = &bytes[start..end];
        match kind {
            b"IHDR" => {
                if payload.len() < 13 {
                    return Err("bad PNG header".to_string());
                }
                width =
                    u32::from_be_bytes([payload[0], payload[1], payload[2], payload[3]]) as usize;
                height =
                    u32::from_be_bytes([payload[4], payload[5], payload[6], payload[7]]) as usize;
                bit_depth = payload[8];
                color_type = payload[9];
                interlace = payload[12];
            }
            b"PLTE" => {
                palette = payload
                    .chunks_exact(3)
                    .map(|c| [c[0], c[1], c[2]])
                    .collect();
            }
            b"IDAT" => data.extend_from_slice(payload),
            b"IEND" => break,
            _ => {}
        }
        pos = end + 4;
    }
    if width == 0 || height == 0 {
        return Err("PNG has no dimensions".to_string());
    }
    if width > 8192 || height > 8192 {
        return Err("PNG is too large to decode".to_string());
    }
    if bit_depth != 8 {
        return Err(format!("unsupported PNG bit depth {bit_depth}"));
    }
    if interlace != 0 {
        return Err("interlaced PNGs are not supported".to_string());
    }
    let channels = match color_type {
        0 => 1usize,
        2 => 3,
        3 => 1,
        4 => 2,
        6 => 4,
        other => return Err(format!("unsupported PNG colour type {other}")),
    };
    if color_type == 3 && palette.is_empty() {
        return Err("palette PNG without a palette".to_string());
    }
    let stride = width * channels;
    let expected = (stride + 1) * height;
    let mut raw = Vec::new();
    let mut inflater = flate2::read::ZlibDecoder::new(&data[..]);
    inflater
        .by_ref()
        .take((expected as u64) + 1)
        .read_to_end(&mut raw)
        .map_err(|err| format!("PNG data is not valid zlib: {err}"))?;
    if raw.len() < expected {
        return Err("PNG pixel data is truncated".to_string());
    }
    if raw.len() > expected {
        return Err("PNG pixel data exceeds declared dimensions".to_string());
    }
    let mut rows = vec![0u8; stride * height];
    for y in 0..height {
        let filter = raw[y * (stride + 1)];
        let line = &raw[y * (stride + 1) + 1..(y + 1) * (stride + 1)];
        let out_start = y * stride;
        for x in 0..stride {
            let left = if x >= channels {
                rows[out_start + x - channels]
            } else {
                0
            };
            let up = if y > 0 {
                rows[out_start - stride + x]
            } else {
                0
            };
            let up_left = if y > 0 && x >= channels {
                rows[out_start - stride + x - channels]
            } else {
                0
            };
            let predicted = match filter {
                0 => 0,
                1 => left,
                2 => up,
                3 => ((left as u16 + up as u16) / 2) as u8,
                4 => {
                    let p = left as i32 + up as i32 - up_left as i32;
                    let pa = (p - left as i32).abs();
                    let pb = (p - up as i32).abs();
                    let pc = (p - up_left as i32).abs();
                    if pa <= pb && pa <= pc {
                        left
                    } else if pb <= pc {
                        up
                    } else {
                        up_left
                    }
                }
                other => return Err(format!("unsupported PNG filter {other}")),
            };
            rows[out_start + x] = line[x].wrapping_add(predicted);
        }
    }
    let mut pixels = Vec::with_capacity(width * height * 3);
    for y in 0..height {
        let row = &rows[y * stride..(y + 1) * stride];
        for x in 0..width {
            let (r, g, b) = match color_type {
                0 | 4 => {
                    let v = row[x * channels];
                    (v, v, v)
                }
                2 => {
                    let o = x * 3;
                    (row[o], row[o + 1], row[o + 2])
                }
                3 => {
                    let entry = palette.get(row[x] as usize).copied().unwrap_or([0, 0, 0]);
                    (entry[0], entry[1], entry[2])
                }
                _ => {
                    let o = x * 4;
                    (row[o], row[o + 1], row[o + 2])
                }
            };
            pixels.push(r);
            pixels.push(g);
            pixels.push(b);
        }
    }
    Ok(RgbImage {
        width,
        height,
        pixels,
    })
}

fn cube_level(index: usize) -> usize {
    index * 255 / 5
}

fn scale_to_fit(image: &RgbImage, max_width: usize, max_height: usize) -> RgbImage {
    if image.width == 0 || image.height == 0 {
        return RgbImage {
            width: 1,
            height: 1,
            pixels: vec![0, 0, 0],
        };
    }
    if image.width <= max_width && image.height <= max_height {
        return image.clone();
    }
    let scale =
        (max_width as f64 / image.width as f64).min(max_height as f64 / image.height as f64);
    let width = ((image.width as f64 * scale).round() as usize).clamp(1, max_width.max(1));
    let height = ((image.height as f64 * scale).round() as usize).clamp(1, max_height.max(1));
    let mut pixels = Vec::with_capacity(width * height * 3);
    for y in 0..height {
        let sy = (y * image.height / height).min(image.height - 1);
        for x in 0..width {
            let sx = (x * image.width / width).min(image.width - 1);
            let offset = (sy * image.width + sx) * 3;
            pixels.extend_from_slice(&image.pixels[offset..offset + 3]);
        }
    }
    RgbImage {
        width,
        height,
        pixels,
    }
}

fn push_sixel_run(out: &mut String, ch: char, count: usize) {
    if count == 0 {
        return;
    }
    if count > 3 {
        out.push_str(&format!("!{count}{ch}"));
    } else {
        for _ in 0..count {
            out.push(ch);
        }
    }
}

pub fn sixel_encode(image: &RgbImage, max_width: usize, max_height: usize) -> String {
    let fitted = scale_to_fit(image, max_width.max(1), max_height.max(1));
    let width = fitted.width;
    let height = fitted.height;
    let mut out = String::new();
    out.push_str(&format!("\x1bPq\"1;1;{width};{height}"));
    for r in 0..6 {
        for g in 0..6 {
            for b in 0..6 {
                let index = r * 36 + g * 6 + b;
                let red = cube_level(r) * 100 / 255;
                let green = cube_level(g) * 100 / 255;
                let blue = cube_level(b) * 100 / 255;
                out.push_str(&format!("#{index};2;{red};{green};{blue}"));
            }
        }
    }
    let mut indices = vec![0u8; width * height];
    for (i, pixel) in fitted.pixels.chunks_exact(3).enumerate() {
        let r = (pixel[0] as usize * 5 + 127) / 255;
        let g = (pixel[1] as usize * 5 + 127) / 255;
        let b = (pixel[2] as usize * 5 + 127) / 255;
        indices[i] = (r * 36 + g * 6 + b) as u8;
    }
    for band in (0..height).step_by(6) {
        let mut present = [false; 216];
        for y in band..(band + 6).min(height) {
            for x in 0..width {
                present[indices[y * width + x] as usize] = true;
            }
        }
        let mut first = true;
        for colour in 0..216usize {
            if !present[colour] {
                continue;
            }
            if first {
                first = false;
            } else {
                out.push('$');
            }
            out.push_str(&format!("#{colour}"));
            let mut run_char: Option<char> = None;
            let mut run_count = 0usize;
            for x in 0..width {
                let mut bits = 0u8;
                for dy in 0..6 {
                    let y = band + dy;
                    if y < height && indices[y * width + x] as usize == colour {
                        bits |= 1 << dy;
                    }
                }
                let ch = (b'?' + bits) as char;
                if run_char == Some(ch) {
                    run_count += 1;
                } else {
                    if let Some(previous) = run_char {
                        push_sixel_run(&mut out, previous, run_count);
                    }
                    run_char = Some(ch);
                    run_count = 1;
                }
            }
            if let Some(previous) = run_char {
                push_sixel_run(&mut out, previous, run_count);
            }
        }
        if band + 6 < height {
            out.push('-');
        }
    }
    out.push_str("\x1b\\");
    out
}

pub fn kitty_place(png: &[u8], cols: u16, rows: u16, image_id: u32) -> Option<String> {
    if !is_png(png) {
        return None;
    }
    let encoded = base64::engine::general_purpose::STANDARD.encode(png);
    let mut out = String::new();
    let chunks: Vec<&[u8]> = encoded.as_bytes().chunks(4096).collect();
    for (index, chunk) in chunks.iter().enumerate() {
        let more = if index + 1 < chunks.len() { 1 } else { 0 };
        let text = std::str::from_utf8(chunk).ok()?;
        out.push_str("\x1b_G");
        if index == 0 {
            out.push_str(&format!(
                "a=T,f=100,q=2,i={image_id},c={cols},r={rows},m={more};"
            ));
        } else {
            out.push_str(&format!("m={more};"));
        }
        out.push_str(text);
        out.push_str("\x1b\\");
    }
    Some(out)
}

pub fn kitty_delete(image_id: u32) -> String {
    format!("\x1b_Ga=d,d=i,i={image_id}\x1b\\")
}

pub fn render_image(
    protocol: ImageProtocol,
    png: &[u8],
    cols: u16,
    rows: u16,
    image_id: u32,
) -> Option<String> {
    match protocol {
        ImageProtocol::Off => None,
        ImageProtocol::Kitty => kitty_place(png, cols, rows, image_id),
        ImageProtocol::Sixel => {
            let image = decode_png(png).ok()?;
            Some(sixel_encode(&image, cols as usize * 8, rows as usize * 16))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = 0xffff_ffffu32;
        for byte in bytes {
            crc ^= *byte as u32;
            for _ in 0..8 {
                if crc & 1 == 1 {
                    crc = (crc >> 1) ^ 0xedb8_8320;
                } else {
                    crc >>= 1;
                }
            }
        }
        !crc
    }

    fn chunk(kind: &[u8], payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(payload);
        let mut crc_input = kind.to_vec();
        crc_input.extend_from_slice(payload);
        out.extend_from_slice(&crc32(&crc_input).to_be_bytes());
        out
    }

    fn make_png(width: u32, height: u32, rgb: &[u8]) -> Vec<u8> {
        let mut png = vec![0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&width.to_be_bytes());
        ihdr.extend_from_slice(&height.to_be_bytes());
        ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
        png.extend_from_slice(&chunk(b"IHDR", &ihdr));
        let mut raw = Vec::new();
        for y in 0..height as usize {
            raw.push(0);
            let start = y * width as usize * 3;
            raw.extend_from_slice(&rgb[start..start + width as usize * 3]);
        }
        let mut encoder =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(&raw).unwrap();
        let compressed = encoder.finish().unwrap();
        png.extend_from_slice(&chunk(b"IDAT", &compressed));
        png.extend_from_slice(&chunk(b"IEND", &[]));
        png
    }

    fn make_inflated_png(width: u32, height: u32, extra: usize) -> Vec<u8> {
        let mut png = vec![0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&width.to_be_bytes());
        ihdr.extend_from_slice(&height.to_be_bytes());
        ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
        png.extend_from_slice(&chunk(b"IHDR", &ihdr));
        let mut raw = vec![0u8; (width as usize * 3 + 1) * height as usize];
        raw.extend(std::iter::repeat(0u8).take(extra));
        let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
        encoder.write_all(&raw).unwrap();
        let compressed = encoder.finish().unwrap();
        png.extend_from_slice(&chunk(b"IDAT", &compressed));
        png.extend_from_slice(&chunk(b"IEND", &[]));
        png
    }

    #[test]
    fn rejects_png_inflating_beyond_declared_dimensions() {
        let png = make_inflated_png(2, 1, 4 * 1024 * 1024);
        assert!(png.len() < 128 * 1024);
        assert_eq!(
            decode_png(&png).unwrap_err(),
            "PNG pixel data exceeds declared dimensions"
        );
    }

    #[test]
    fn detects_protocol_from_terminal_environment() {
        let env = |pairs: Vec<(&'static str, &'static str)>| {
            move |key: &str| {
                pairs
                    .iter()
                    .find(|(name, _)| *name == key)
                    .map(|(_, value)| value.to_string())
            }
        };
        assert_eq!(
            ImageProtocol::detect_with(env(vec![("TERM", "xterm-kitty")])),
            ImageProtocol::Kitty
        );
        assert_eq!(
            ImageProtocol::detect_with(env(vec![("TERM", "foot")])),
            ImageProtocol::Sixel
        );
        assert_eq!(
            ImageProtocol::detect_with(env(vec![("TERM", "xterm-256color")])),
            ImageProtocol::Off
        );
        assert_eq!(
            ImageProtocol::detect_with(env(vec![
                ("TERM", "xterm-kitty"),
                ("TIPPLE_TREE_IMAGE_PROTOCOL", "sixel")
            ])),
            ImageProtocol::Sixel
        );
        assert_eq!(
            ImageProtocol::detect_with(env(vec![
                ("TERM", "xterm-kitty"),
                ("TIPPLETREE_IMAGE_PROTOCOL", "off")
            ])),
            ImageProtocol::Off
        );
        assert_eq!(ImageProtocol::Kitty.label(), "kitty");
        assert_eq!(ImageProtocol::Sixel.label(), "sixel");
    }

    #[test]
    fn reads_png_dimensions_and_decodes_pixels() {
        let png = make_png(2, 1, &[255, 0, 0, 0, 255, 0]);
        assert!(is_png(&png));
        assert_eq!(png_dimensions(&png), Some((2, 1)));
        let image = decode_png(&png).unwrap();
        assert_eq!(image.width, 2);
        assert_eq!(image.height, 1);
        assert_eq!(image.pixels, vec![255, 0, 0, 0, 255, 0]);
        assert!(decode_png(b"not a png").is_err());
    }

    #[test]
    fn kitty_place_chunks_base64_and_rejects_non_png() {
        let png = make_png(1, 1, &[10, 20, 30]);
        let sequence = kitty_place(&png, 12, 6, IMAGE_ID).unwrap();
        assert!(sequence.starts_with("\x1b_Ga=T,f=100,q=2,i=1,c=12,r=6,m=0;"));
        assert!(sequence.ends_with("\x1b\\"));
        let mut pixels = Vec::with_capacity(64 * 64 * 3);
        let mut state = 12345u32;
        for _ in 0..64 * 64 * 3 {
            state = state.wrapping_mul(1103515245).wrapping_add(12345);
            pixels.push((state >> 16) as u8);
        }
        let big = make_png(64, 64, &pixels);
        assert!(big.len() > 3100);
        let chunked = kitty_place(&big, 12, 6, IMAGE_ID).unwrap();
        assert!(chunked.starts_with("\x1b_Ga=T,f=100,q=2,i=1,c=12,r=6,m=1;"));
        assert!(chunked.contains("\x1b_Gm=1;"));
        assert!(chunked.contains("\x1b_Gm=0;"));
        assert!(kitty_place(b"GIF89a", 4, 2, IMAGE_ID).is_none());
        assert_eq!(kitty_delete(IMAGE_ID), "\x1b_Ga=d,d=i,i=1\x1b\\");
    }

    #[test]
    fn sixel_encode_emits_palette_and_data() {
        let png = make_png(3, 1, &[255, 0, 0, 255, 0, 0, 0, 0, 255]);
        let image = decode_png(&png).unwrap();
        let sixel = sixel_encode(&image, 100, 100);
        assert!(sixel.starts_with("\x1bPq\"1;1;3;1"));
        assert!(sixel.ends_with("\x1b\\"));
        assert!(sixel.contains("#180;2;100;0;0"));
        assert!(sixel.contains("#5;2;0;0;100"));
        assert!(sixel.contains("#180"));
        assert!(sixel.contains('@') || sixel.contains('A') || sixel.contains('C'));
        assert!(render_image(ImageProtocol::Sixel, &png, 20, 10, IMAGE_ID).is_some());
        assert!(render_image(ImageProtocol::Off, &png, 20, 10, IMAGE_ID).is_none());
    }
}
