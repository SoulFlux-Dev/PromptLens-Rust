//! Low-level PNG chunk framing, CRC32 verification, bounded zlib decompression, base64, and pixel codecs.

use std::io::Write;

use egui::{Color32, ColorImage, Vec2};
use flate2::{Compression, Decompress, FlushDecompress, Status, write::ZlibEncoder};

use super::{
    MAX_DECODED_IMAGE_BYTES, MAX_IMAGE_PIXELS, MAX_IMAGE_SIDE, MAX_PNG_CHUNKS, MAX_PNG_INPUT_BYTES,
    MAX_TOTAL_RASTER_PIXELS, PNG_SIGNATURE, PngChunk, SmartPngError,
};

/// Computes the IEEE 802.3 CRC32 checksum for a PNG chunk over `chunk_type` followed by `data`.
pub fn compute_chunk_crc32(chunk_type: &[u8; 4], data: &[u8]) -> u32 {
    let mut hasher = crc32fast::Hasher::new();
    hasher.update(chunk_type);
    hasher.update(data);
    hasher.finalize()
}

/// Parses a raw PNG byte stream into CRC32-verified chunks.
/// Rejects invalid PNG signatures, truncated chunks, CRC32 mismatches, missing `IEND`, and trailing bytes.
pub fn iter_png_chunks_crc_verified(raw_png: &[u8]) -> Result<Vec<PngChunk>, SmartPngError> {
    validate_png_input_size(raw_png.len())?;
    if raw_png.len() < PNG_SIGNATURE.len() || raw_png[..8] != PNG_SIGNATURE {
        return Err(SmartPngError::InvalidSignature);
    }

    let mut pos = PNG_SIGNATURE.len();
    let mut chunks = Vec::new();
    let mut saw_iend = false;

    while pos < raw_png.len() {
        if chunks.len() >= MAX_PNG_CHUNKS {
            return Err(SmartPngError::ImportLimitExceeded("PNG chunk count".to_owned()));
        }
        if pos + 8 > raw_png.len() {
            return Err(SmartPngError::TruncatedChunk);
        }
        let length = u32::from_be_bytes([
            raw_png[pos],
            raw_png[pos + 1],
            raw_png[pos + 2],
            raw_png[pos + 3],
        ]) as usize;
        let chunk_type = [raw_png[pos + 4], raw_png[pos + 5], raw_png[pos + 6], raw_png[pos + 7]];
        pos += 8;

        let Some(end_data) = pos.checked_add(length) else {
            return Err(SmartPngError::TruncatedChunk);
        };
        let Some(end_crc) = end_data.checked_add(4) else {
            return Err(SmartPngError::TruncatedChunk);
        };
        if end_crc > raw_png.len() {
            return Err(SmartPngError::TruncatedChunk);
        }

        let data = &raw_png[pos..end_data];
        let expected_crc = u32::from_be_bytes([
            raw_png[end_data],
            raw_png[end_data + 1],
            raw_png[end_data + 2],
            raw_png[end_data + 3],
        ]);
        pos = end_crc;

        let actual_crc = compute_chunk_crc32(&chunk_type, data);
        if actual_crc != expected_crc {
            return Err(SmartPngError::CrcMismatch {
                chunk_type,
                expected: expected_crc,
                actual: actual_crc,
            });
        }

        let is_iend = &chunk_type == b"IEND";
        chunks.push(PngChunk { chunk_type, data: data.to_vec(), crc32: expected_crc });

        if is_iend {
            saw_iend = true;
            if pos != raw_png.len() {
                return Err(SmartPngError::TrailingBytesAfterIend);
            }
            break;
        }
    }

    if !saw_iend {
        return Err(SmartPngError::MissingIend);
    }

    Ok(chunks)
}

/// Serializes a slice of `PngChunk` items into a complete PNG byte stream starting with `PNG_SIGNATURE`.
pub fn encode_png_chunks(chunks: &[PngChunk]) -> Vec<u8> {
    let payload_bytes: usize = chunks.iter().map(|c| 12 + c.data.len()).sum();
    let mut out = Vec::with_capacity(PNG_SIGNATURE.len() + payload_bytes);
    out.extend_from_slice(&PNG_SIGNATURE);
    for chunk in chunks {
        let len_u32 = chunk.data.len() as u32;
        out.extend_from_slice(&len_u32.to_be_bytes());
        out.extend_from_slice(&chunk.chunk_type);
        out.extend_from_slice(&chunk.data);
        let crc = compute_chunk_crc32(&chunk.chunk_type, &chunk.data);
        out.extend_from_slice(&crc.to_be_bytes());
    }
    out
}

/// Compresses `input` using zlib (RFC 1950) at best compression level.
pub fn compress_zlib(input: &[u8]) -> Result<Vec<u8>, SmartPngError> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::best());
    encoder.write_all(input).map_err(|e| SmartPngError::InvalidZlibStream(e.to_string()))?;
    encoder.finish().map_err(|e| SmartPngError::InvalidZlibStream(e.to_string()))
}

/// Decompresses a complete zlib stream with a strict upper bound `max_bytes`.
/// Rejects oversized outputs (`> max_bytes`), truncated streams (`!StreamEnd`), corrupted streams,
/// and trailing unconsumed garbage bytes after the zlib stream end.
pub fn safe_decompress_zlib(
    compressed_bytes: &[u8],
    max_bytes: usize,
) -> Result<Vec<u8>, SmartPngError> {
    if compressed_bytes.is_empty() {
        return Err(SmartPngError::InvalidZlibStream("Empty zlib stream".to_owned()));
    }

    let mut decomp = Decompress::new(true);
    let mut out: Vec<u8> = Vec::new();
    let mut in_pos = 0usize;

    loop {
        let before_in = decomp.total_in() as usize;
        let before_out = decomp.total_out() as usize;

        let remaining_allowed = (max_bytes.saturating_add(1)).saturating_sub(out.len());
        let step_cap = remaining_allowed.clamp(64, 64 * 1024);
        out.reserve(step_cap);

        let input_slice = &compressed_bytes[in_pos..];
        let flush =
            if input_slice.is_empty() { FlushDecompress::Finish } else { FlushDecompress::None };

        let status = decomp
            .decompress_vec(input_slice, &mut out, flush)
            .map_err(|e| SmartPngError::InvalidZlibStream(e.to_string()))?;

        let consumed = (decomp.total_in() as usize).saturating_sub(before_in);
        let produced = (decomp.total_out() as usize).saturating_sub(before_out);
        in_pos = in_pos.saturating_add(consumed);

        if out.len() > max_bytes {
            return Err(SmartPngError::DecompressedLimitExceeded { max_bytes });
        }

        match status {
            Status::StreamEnd => {
                if in_pos != compressed_bytes.len() {
                    return Err(SmartPngError::InvalidZlibStream(
                        "Trailing unconsumed garbage after zlib stream".to_owned(),
                    ));
                }
                return Ok(out);
            }
            Status::Ok | Status::BufError => {
                if consumed == 0 && produced == 0 {
                    if in_pos < compressed_bytes.len() {
                        return Err(SmartPngError::DecompressedLimitExceeded { max_bytes });
                    } else {
                        return Err(SmartPngError::InvalidZlibStream(
                            "Truncated zlib stream before EOF".to_owned(),
                        ));
                    }
                }
            }
        }
    }
}

const BASE64_ALPHABET: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Encodes arbitrary bytes into standard RFC 4648 Base64 ASCII.
pub fn encode_base64(input: &[u8]) -> String {
    if input.is_empty() {
        return String::new();
    }
    let mut out = Vec::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;

        out.push(BASE64_ALPHABET[((triple >> 18) & 0x3F) as usize]);
        out.push(BASE64_ALPHABET[((triple >> 12) & 0x3F) as usize]);
        if chunk.len() > 1 {
            out.push(BASE64_ALPHABET[((triple >> 6) & 0x3F) as usize]);
        } else {
            out.push(b'=');
        }
        if chunk.len() > 2 {
            out.push(BASE64_ALPHABET[(triple & 0x3F) as usize]);
        } else {
            out.push(b'=');
        }
    }
    String::from_utf8(out).unwrap_or_default()
}

fn decode_base64_byte(b: u8) -> Option<u8> {
    match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

/// Decodes standard RFC 4648 Base64 ASCII into bytes, ignoring ASCII whitespace.
pub fn decode_base64(encoded: &str) -> Result<Vec<u8>, SmartPngError> {
    let filtered: Vec<u8> = encoded.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if filtered.is_empty() {
        return Ok(Vec::new());
    }
    if !filtered.len().is_multiple_of(4) {
        return Err(SmartPngError::InvalidBase64(
            "Base64 length is not a multiple of 4".to_owned(),
        ));
    }

    let mut out = Vec::with_capacity((filtered.len() / 4) * 3);
    for (quad_idx, quad) in filtered.chunks_exact(4).enumerate() {
        let is_last = quad_idx + 1 == filtered.len() / 4;
        let v0 = decode_base64_byte(quad[0]).ok_or_else(|| {
            SmartPngError::InvalidBase64(format!("Invalid Base64 character: {}", quad[0] as char))
        })?;
        let v1 = decode_base64_byte(quad[1]).ok_or_else(|| {
            SmartPngError::InvalidBase64(format!("Invalid Base64 character: {}", quad[1] as char))
        })?;

        match (quad[2], quad[3]) {
            (b'=', b'=') => {
                if !is_last {
                    return Err(SmartPngError::InvalidBase64(
                        "Unexpected padding before final Base64 quantum".to_owned(),
                    ));
                }
                let triple = ((v0 as u32) << 18) | ((v1 as u32) << 12);
                out.push(((triple >> 16) & 0xFF) as u8);
            }
            (c2, b'=') => {
                if !is_last {
                    return Err(SmartPngError::InvalidBase64(
                        "Unexpected padding before final Base64 quantum".to_owned(),
                    ));
                }
                let v2 = decode_base64_byte(c2).ok_or_else(|| {
                    SmartPngError::InvalidBase64(format!(
                        "Invalid Base64 character: {}",
                        c2 as char
                    ))
                })?;
                let triple = ((v0 as u32) << 18) | ((v1 as u32) << 12) | ((v2 as u32) << 6);
                out.push(((triple >> 16) & 0xFF) as u8);
                out.push(((triple >> 8) & 0xFF) as u8);
            }
            (b'=', _) => {
                return Err(SmartPngError::InvalidBase64(
                    "Invalid Base64 padding sequence".to_owned(),
                ));
            }
            (c2, c3) => {
                let v2 = decode_base64_byte(c2).ok_or_else(|| {
                    SmartPngError::InvalidBase64(format!(
                        "Invalid Base64 character: {}",
                        c2 as char
                    ))
                })?;
                let v3 = decode_base64_byte(c3).ok_or_else(|| {
                    SmartPngError::InvalidBase64(format!(
                        "Invalid Base64 character: {}",
                        c3 as char
                    ))
                })?;
                let triple =
                    ((v0 as u32) << 18) | ((v1 as u32) << 12) | ((v2 as u32) << 6) | (v3 as u32);
                out.push(((triple >> 16) & 0xFF) as u8);
                out.push(((triple >> 8) & 0xFF) as u8);
                out.push((triple & 0xFF) as u8);
            }
        }
    }
    Ok(out)
}

/// Builds a PNG `tEXt` chunk (`keyword\0text`).
pub fn build_text_chunk(keyword: &str, text: &str) -> PngChunk {
    let mut data = Vec::with_capacity(keyword.len() + 1 + text.len());
    data.extend_from_slice(keyword.as_bytes());
    data.push(0);
    data.extend_from_slice(text.as_bytes());
    PngChunk::new(*b"tEXt", data)
}

/// Builds a PNG `zTXt` chunk (`keyword\0\x00<zlib_compressed>`).
pub fn build_ztxt_chunk(keyword: &str, text: &str) -> Result<PngChunk, SmartPngError> {
    let compressed = compress_zlib(text.as_bytes())?;
    let mut data = Vec::with_capacity(keyword.len() + 2 + compressed.len());
    data.extend_from_slice(keyword.as_bytes());
    data.push(0); // null separator
    data.push(0); // compression method 0 (deflate/zlib)
    data.extend_from_slice(&compressed);
    Ok(PngChunk::new(*b"zTXt", data))
}

/// Builds a PNG `iTXt` chunk (`keyword\0<comp_flag>\x00\0\0<utf8_or_zlib>`).
pub fn build_itxt_chunk(
    keyword: &str,
    text: &str,
    compressed: bool,
) -> Result<PngChunk, SmartPngError> {
    let payload =
        if compressed { compress_zlib(text.as_bytes())? } else { text.as_bytes().to_vec() };
    let mut data = Vec::with_capacity(keyword.len() + 5 + payload.len());
    data.extend_from_slice(keyword.as_bytes());
    data.push(0); // null separator after keyword
    data.push(if compressed { 1 } else { 0 }); // compression flag
    data.push(0); // compression method 0
    data.push(0); // empty language tag + null separator
    data.push(0); // empty translated keyword + null separator
    data.extend_from_slice(&payload);
    Ok(PngChunk::new(*b"iTXt", data))
}

/// Decodes a `tEXt`, `zTXt`, or `iTXt` chunk into `(keyword, decoded_utf8_string, decompressed_len)`
/// while enforcing `max_chunk_bytes`.
pub fn decode_text_chunk(
    chunk: &PngChunk,
    max_chunk_bytes: usize,
) -> Result<Option<(String, String, usize)>, SmartPngError> {
    match &chunk.chunk_type {
        b"tEXt" => {
            let Some(null_pos) = chunk.data.iter().position(|&b| b == 0) else {
                return Err(SmartPngError::InvalidUtf8(
                    "Missing null separator in tEXt chunk".to_owned(),
                ));
            };
            let keyword = std::str::from_utf8(&chunk.data[..null_pos])
                .map_err(|e| SmartPngError::InvalidUtf8(e.to_string()))?
                .to_owned();
            let raw_text = &chunk.data[null_pos + 1..];
            if raw_text.len() > max_chunk_bytes {
                return Err(SmartPngError::DecompressedLimitExceeded {
                    max_bytes: max_chunk_bytes,
                });
            }
            let text = String::from_utf8(raw_text.to_vec())
                .map_err(|e| SmartPngError::InvalidUtf8(e.to_string()))?;
            Ok(Some((keyword, text, raw_text.len())))
        }
        b"zTXt" => {
            let Some(null_pos) = chunk.data.iter().position(|&b| b == 0) else {
                return Err(SmartPngError::InvalidUtf8(
                    "Missing null separator in zTXt chunk".to_owned(),
                ));
            };
            if null_pos + 2 > chunk.data.len() {
                return Err(SmartPngError::TruncatedChunk);
            }
            let keyword = std::str::from_utf8(&chunk.data[..null_pos])
                .map_err(|e| SmartPngError::InvalidUtf8(e.to_string()))?
                .to_owned();
            let comp_method = chunk.data[null_pos + 1];
            if comp_method != 0 {
                return Err(SmartPngError::InvalidZlibStream(format!(
                    "Unsupported zTXt compression method: {comp_method}"
                )));
            }
            let compressed = &chunk.data[null_pos + 2..];
            let decompressed = safe_decompress_zlib(compressed, max_chunk_bytes)?;
            let byte_len = decompressed.len();
            let text = String::from_utf8(decompressed)
                .map_err(|e| SmartPngError::InvalidUtf8(e.to_string()))?;
            Ok(Some((keyword, text, byte_len)))
        }
        b"iTXt" => {
            let Some(null_pos) = chunk.data.iter().position(|&b| b == 0) else {
                return Err(SmartPngError::InvalidUtf8(
                    "Missing keyword null separator in iTXt chunk".to_owned(),
                ));
            };
            if null_pos + 3 > chunk.data.len() {
                return Err(SmartPngError::TruncatedChunk);
            }
            let keyword = std::str::from_utf8(&chunk.data[..null_pos])
                .map_err(|e| SmartPngError::InvalidUtf8(e.to_string()))?
                .to_owned();
            let comp_flag = chunk.data[null_pos + 1];
            let comp_method = chunk.data[null_pos + 2];
            if comp_flag != 0 && comp_flag != 1 {
                return Err(SmartPngError::InvalidZlibStream(format!(
                    "Invalid iTXt compression flag: {comp_flag}"
                )));
            }
            if comp_flag == 1 && comp_method != 0 {
                return Err(SmartPngError::InvalidZlibStream(format!(
                    "Unsupported iTXt compression method: {comp_method}"
                )));
            }
            let after_flags = &chunk.data[null_pos + 3..];
            let Some(lang_null) = after_flags.iter().position(|&b| b == 0) else {
                return Err(SmartPngError::TruncatedChunk);
            };
            let after_lang = &after_flags[lang_null + 1..];
            let Some(tkey_null) = after_lang.iter().position(|&b| b == 0) else {
                return Err(SmartPngError::TruncatedChunk);
            };
            let payload = &after_lang[tkey_null + 1..];
            let utf8_bytes = if comp_flag == 1 {
                safe_decompress_zlib(payload, max_chunk_bytes)?
            } else {
                if payload.len() > max_chunk_bytes {
                    return Err(SmartPngError::DecompressedLimitExceeded {
                        max_bytes: max_chunk_bytes,
                    });
                }
                payload.to_vec()
            };
            let byte_len = utf8_bytes.len();
            let text = String::from_utf8(utf8_bytes)
                .map_err(|e| SmartPngError::InvalidUtf8(e.to_string()))?;
            Ok(Some((keyword, text, byte_len)))
        }
        _ => Ok(None),
    }
}

/// Encodes an `egui::ColorImage` into standard RGBA8 PNG bytes.
pub fn encode_color_image_to_png(image: &ColorImage) -> Result<Vec<u8>, SmartPngError> {
    let width = image.size[0].max(1) as u32;
    let height = image.size[1].max(1) as u32;
    let expected_pixels = (width as usize) * (height as usize);
    if image.pixels.len() != expected_pixels {
        return Err(SmartPngError::PngCodecError(format!(
            "ColorImage pixel count {} does not match dimensions {}x{}",
            image.pixels.len(),
            width,
            height
        )));
    }

    let mut raw_rgba = Vec::with_capacity(expected_pixels * 4);
    for px in &image.pixels {
        raw_rgba.extend_from_slice(&px.to_srgba_unmultiplied());
    }

    let mut png_bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png_bytes, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer =
            encoder.write_header().map_err(|e| SmartPngError::PngCodecError(e.to_string()))?;
        writer
            .write_image_data(&raw_rgba)
            .map_err(|e| SmartPngError::PngCodecError(e.to_string()))?;
    }
    Ok(png_bytes)
}

pub(super) fn validate_png_input_size(bytes: usize) -> Result<(), SmartPngError> {
    if bytes > MAX_PNG_INPUT_BYTES {
        return Err(SmartPngError::ImportLimitExceeded("PNG input bytes".to_owned()));
    }
    Ok(())
}

pub(crate) fn validate_image_dimensions(
    width: usize,
    height: usize,
) -> Result<usize, SmartPngError> {
    let pixels = width.checked_mul(height).ok_or_else(|| {
        SmartPngError::ImportLimitExceeded("Image pixel count overflow".to_owned())
    })?;
    if width == 0
        || height == 0
        || width > MAX_IMAGE_SIDE
        || height > MAX_IMAGE_SIDE
        || pixels > MAX_IMAGE_PIXELS
    {
        return Err(SmartPngError::ImportLimitExceeded(
            "Image dimensions or pixel count".to_owned(),
        ));
    }
    Ok(pixels)
}

// Inspect IHDR before the codec may allocate rows or ancillary data.
pub(super) fn png_image_dimensions(png_bytes: &[u8]) -> Result<[usize; 2], SmartPngError> {
    validate_png_input_size(png_bytes.len())?;
    if !png_bytes.starts_with(&PNG_SIGNATURE) {
        return Err(SmartPngError::InvalidSignature);
    }
    if png_bytes.len() < 33
        || png_bytes[8..12] != 13u32.to_be_bytes()
        || &png_bytes[12..16] != b"IHDR"
    {
        return Err(SmartPngError::PngCodecError("Missing or invalid IHDR".to_owned()));
    }
    let width = u32::from_be_bytes(png_bytes[16..20].try_into().unwrap()) as usize;
    let height = u32::from_be_bytes(png_bytes[20..24].try_into().unwrap()) as usize;
    validate_image_dimensions(width, height)?;
    Ok([width, height])
}

pub(super) fn preflight_nested_png(
    encoded: &str,
    total_pixels: &mut usize,
) -> Result<Vec<u8>, SmartPngError> {
    validate_png_input_size(encoded.len())?;
    let bytes = decode_base64(encoded)?;
    let [width, height] = png_image_dimensions(&bytes)?;
    *total_pixels = total_pixels.checked_add(width * height).ok_or_else(|| {
        SmartPngError::ImportLimitExceeded("Aggregate raster pixels overflow".to_owned())
    })?;
    if *total_pixels > MAX_TOTAL_RASTER_PIXELS {
        return Err(SmartPngError::ImportLimitExceeded(
            "Aggregate decoded raster pixels".to_owned(),
        ));
    }
    Ok(bytes)
}

/// Decodes standard PNG bytes into an `egui::ColorImage` in RGBA8 space.
pub fn decode_color_image_from_png(png_bytes: &[u8]) -> Result<ColorImage, SmartPngError> {
    let dimensions = png_image_dimensions(png_bytes)?;
    let mut decoder = png::Decoder::new_with_limits(
        std::io::Cursor::new(png_bytes),
        png::Limits { bytes: MAX_DECODED_IMAGE_BYTES },
    );
    // Text is parsed separately with bounded decompression; pixel decoding must not repeat it.
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    decoder.set_transformations(
        png::Transformations::EXPAND | png::Transformations::ALPHA | png::Transformations::STRIP_16,
    );
    let mut reader =
        decoder.read_info().map_err(|e| SmartPngError::PngCodecError(e.to_string()))?;
    let buf_size = reader.output_buffer_size().ok_or_else(|| {
        SmartPngError::PngCodecError("PNG output buffer size overflow".to_owned())
    })?;
    if buf_size > MAX_DECODED_IMAGE_BYTES {
        return Err(SmartPngError::ImportLimitExceeded("PNG decoded buffer bytes".to_owned()));
    }
    let mut buf = vec![0u8; buf_size];
    let info =
        reader.next_frame(&mut buf).map_err(|e| SmartPngError::PngCodecError(e.to_string()))?;
    let bytes = &buf[..info.buffer_size()];
    let width = info.width as usize;
    let height = info.height as usize;
    if [width, height] != dimensions || info.bit_depth != png::BitDepth::Eight {
        return Err(SmartPngError::PngCodecError("Unexpected decoded PNG format".to_owned()));
    }

    let mut pixels = Vec::with_capacity(width * height);
    match info.color_type {
        png::ColorType::Rgba => {
            for rgba in bytes.chunks_exact(4) {
                pixels.push(Color32::from_rgba_unmultiplied(rgba[0], rgba[1], rgba[2], rgba[3]));
            }
        }
        png::ColorType::Rgb => {
            for rgb in bytes.chunks_exact(3) {
                pixels.push(Color32::from_rgb(rgb[0], rgb[1], rgb[2]));
            }
        }
        png::ColorType::GrayscaleAlpha => {
            for ga in bytes.chunks_exact(2) {
                pixels.push(Color32::from_rgba_unmultiplied(ga[0], ga[0], ga[0], ga[1]));
            }
        }
        png::ColorType::Grayscale => {
            for &g in bytes {
                pixels.push(Color32::from_rgb(g, g, g));
            }
        }
        other => {
            return Err(SmartPngError::PngCodecError(format!(
                "Unsupported decoded PNG color type: {other:?}"
            )));
        }
    }

    if pixels.len() != width * height {
        return Err(SmartPngError::PngCodecError("Decoded PNG pixel count mismatch".to_owned()));
    }
    Ok(ColorImage {
        size: [width, height],
        source_size: Vec2::new(width as f32, height as f32),
        pixels,
    })
}
