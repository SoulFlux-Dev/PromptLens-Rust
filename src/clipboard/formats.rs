//! Clipboard payload encoders and decoders for CF_HDROP, CF_UNICODETEXT, and CF_DIB.

use std::path::PathBuf;

use egui::{Color32, ColorImage, Vec2};

use super::{
    ClipboardError, DIB_BITMAPINFOHEADER_SIZE, DibHeaderReceipt, is_windows_drive_path,
    normalize_clean_clipboard_path, validate_clipboard_input_size, validate_dib_dimensions,
};

pub fn encode_cf_hdrop(paths: &[PathBuf]) -> Result<Vec<u8>, ClipboardError> {
    if paths.is_empty() {
        return Err(ClipboardError::EmptyPath);
    }
    let mut bytes = vec![0u8; 20];
    bytes[0..4].copy_from_slice(&20u32.to_le_bytes());
    bytes[16..20].copy_from_slice(&1u32.to_le_bytes());
    for path in paths {
        let raw = path.to_string_lossy();
        if !(path.is_absolute() || is_windows_drive_path(&raw) || raw.starts_with(r"\\"))
            || raw.chars().any(|ch| ch < ' ')
        {
            return Err(ClipboardError::InvalidPath(
                "File attachments require absolute paths without control characters".into(),
            ));
        }
        let clean = normalize_clean_clipboard_path(path)?;
        for unit in clean.encode_utf16().chain(Some(0)) {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
    }
    bytes.extend_from_slice(&0u16.to_le_bytes());
    validate_clipboard_input_size(bytes.len())?;
    Ok(bytes)
}

pub fn decode_cf_hdrop(bytes: &[u8]) -> Result<Vec<PathBuf>, ClipboardError> {
    validate_clipboard_input_size(bytes.len())?;
    if bytes.len() < 24
        || !bytes.len().is_multiple_of(2)
        || bytes[..4] != 20u32.to_le_bytes()
        || bytes[4..16].iter().any(|byte| *byte != 0)
        || bytes[16..20] != 1u32.to_le_bytes()
    {
        return Err(ClipboardError::FormatMismatch("Invalid Unicode DROPFILES header".into()));
    }
    let units: Vec<u16> =
        bytes[20..].chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect();
    if units.len() < 2 || units[units.len() - 2..] != [0, 0] {
        return Err(ClipboardError::FormatMismatch(
            "DROPFILES list must end with two NUL units".into(),
        ));
    }
    let paths = units[..units.len() - 1]
        .split(|unit| *unit == 0)
        .filter(|part| !part.is_empty())
        .map(|part| {
            String::from_utf16(part).map(PathBuf::from).map_err(|_| {
                ClipboardError::FormatMismatch("Invalid UTF-16 file attachment".into())
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    if encode_cf_hdrop(&paths)? != bytes {
        return Err(ClipboardError::FormatMismatch(
            "DROPFILES paths or terminators are not canonical".into(),
        ));
    }
    Ok(paths)
}

/// Encodes a UTF-8 string into a NUL-terminated UTF-16LE byte buffer for Win32 `CF_UNICODETEXT` (`Format 13`).
pub fn encode_cf_unicodetext(text: &str) -> Vec<u8> {
    let mut utf16_units: Vec<u16> = text.encode_utf16().collect();
    utf16_units.push(0); // Mandatory trailing UTF-16 NUL terminator
    let mut bytes = Vec::with_capacity(utf16_units.len() * 2);
    for unit in utf16_units {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    bytes
}

/// Decodes a Win32 `CF_UNICODETEXT` UTF-16LE byte buffer back into a Rust `String`, validating NUL termination and surrogate pairs.
pub fn decode_cf_unicodetext(bytes: &[u8]) -> Result<String, ClipboardError> {
    if bytes.len() < 2 || !bytes.len().is_multiple_of(2) {
        return Err(ClipboardError::MalformedUnicodeText(format!(
            "CF_UNICODETEXT buffer length {} must be even and >= 2 bytes",
            bytes.len()
        )));
    }

    let mut units = Vec::with_capacity(bytes.len() / 2);
    let mut found_nul = false;
    for chunk in bytes.chunks_exact(2) {
        let u = u16::from_le_bytes([chunk[0], chunk[1]]);
        if u == 0 {
            found_nul = true;
            break;
        }
        units.push(u);
    }

    if !found_nul {
        return Err(ClipboardError::MalformedUnicodeText(
            "CF_UNICODETEXT buffer is missing trailing 0x0000 NUL terminator".to_owned(),
        ));
    }

    String::from_utf16(&units)
        .map_err(|e| ClipboardError::MalformedUnicodeText(format!("Invalid UTF-16 sequence: {e}")))
}

/// Encodes an `egui::ColorImage` into a standard Win32 `CF_DIB` (`Format 8`) byte buffer consisting of
/// a 40-byte `BITMAPINFOHEADER` (`biBitCount = 32`, `BI_RGB = 0`, bottom-up scanlines) followed by
/// 32-bpp `BGRA8` pixels without a 14-byte `BITMAPFILEHEADER`.
pub fn encode_color_image_to_cf_dib(image: &ColorImage) -> Result<Vec<u8>, ClipboardError> {
    let width = image.size[0];
    let height = image.size[1];
    if width == 0 || height == 0 {
        return Err(ClipboardError::EmptyImage);
    }
    let expected_pixels = width
        .checked_mul(height)
        .ok_or_else(|| ClipboardError::InvalidDibHeader("Image pixel count overflow".to_owned()))?;
    if image.pixels.len() < expected_pixels {
        return Err(ClipboardError::InvalidDibHeader(format!(
            "ColorImage pixel buffer length {} is smaller than {}x{}",
            image.pixels.len(),
            width,
            height
        )));
    }

    let image_byte_len = expected_pixels
        .checked_mul(4)
        .ok_or_else(|| ClipboardError::InvalidDibHeader("DIB byte size overflow".to_owned()))?;
    let total_len = DIB_BITMAPINFOHEADER_SIZE + image_byte_len;
    let mut buf = Vec::with_capacity(total_len);

    // 40-byte BITMAPINFOHEADER (little-endian)
    buf.extend_from_slice(&(DIB_BITMAPINFOHEADER_SIZE as u32).to_le_bytes()); // biSize = 40
    buf.extend_from_slice(&(width as i32).to_le_bytes()); // biWidth
    buf.extend_from_slice(&(height as i32).to_le_bytes()); // biHeight > 0 (standard bottom-up DIB)
    buf.extend_from_slice(&1u16.to_le_bytes()); // biPlanes = 1
    buf.extend_from_slice(&32u16.to_le_bytes()); // biBitCount = 32 (BGRA8)
    buf.extend_from_slice(&0u32.to_le_bytes()); // biCompression = BI_RGB (0)
    buf.extend_from_slice(&(image_byte_len as u32).to_le_bytes()); // biSizeImage
    buf.extend_from_slice(&3780i32.to_le_bytes()); // biXPelsPerMeter (~96 DPI)
    buf.extend_from_slice(&3780i32.to_le_bytes()); // biYPelsPerMeter (~96 DPI)
    buf.extend_from_slice(&0u32.to_le_bytes()); // biClrUsed = 0
    buf.extend_from_slice(&0u32.to_le_bytes()); // biClrImportant = 0

    // Write scanlines in standard bottom-up order (row height - 1 down to 0) in BGRA8 format
    for y in (0..height).rev() {
        let row_start = y * width;
        for x in 0..width {
            let [r, g, b, a] = image.pixels[row_start + x].to_srgba_unmultiplied();
            buf.push(b);
            buf.push(g);
            buf.push(r);
            buf.push(a);
        }
    }

    Ok(buf)
}

/// Inspects and validates the 40-byte `BITMAPINFOHEADER` and payload bounds of a `CF_DIB` buffer.
pub fn inspect_cf_dib_header(dib_bytes: &[u8]) -> Result<DibHeaderReceipt, ClipboardError> {
    validate_clipboard_input_size(dib_bytes.len())?;
    if dib_bytes.len() >= 2 && dib_bytes[0] == b'B' && dib_bytes[1] == b'M' {
        return Err(ClipboardError::InvalidDibHeader(
            "CF_DIB buffer must not start with 14-byte 'BM' BITMAPFILEHEADER".to_owned(),
        ));
    }
    if dib_bytes.len() < DIB_BITMAPINFOHEADER_SIZE {
        return Err(ClipboardError::InvalidDibHeader(format!(
            "CF_DIB buffer length {} is smaller than 40-byte BITMAPINFOHEADER",
            dib_bytes.len()
        )));
    }

    let header_size = u32::from_le_bytes([dib_bytes[0], dib_bytes[1], dib_bytes[2], dib_bytes[3]]);
    if header_size != DIB_BITMAPINFOHEADER_SIZE as u32 {
        return Err(ClipboardError::InvalidDibHeader(format!(
            "Expected biSize = 40, got {header_size}"
        )));
    }

    let width_i32 = i32::from_le_bytes([dib_bytes[4], dib_bytes[5], dib_bytes[6], dib_bytes[7]]);
    let height_i32 = i32::from_le_bytes([dib_bytes[8], dib_bytes[9], dib_bytes[10], dib_bytes[11]]);
    let planes = u16::from_le_bytes([dib_bytes[12], dib_bytes[13]]);
    let bit_count = u16::from_le_bytes([dib_bytes[14], dib_bytes[15]]);
    let compression =
        u32::from_le_bytes([dib_bytes[16], dib_bytes[17], dib_bytes[18], dib_bytes[19]]);

    if width_i32 <= 0 || height_i32 == 0 || height_i32 == i32::MIN {
        return Err(ClipboardError::InvalidDibHeader(format!(
            "Invalid DIB dimensions: width={width_i32}, height={height_i32}"
        )));
    }
    if planes != 1 {
        return Err(ClipboardError::InvalidDibHeader(format!(
            "Expected biPlanes = 1, got {planes}"
        )));
    }
    if bit_count != 32 {
        return Err(ClipboardError::InvalidDibHeader(format!(
            "Expected 32-bpp BGRA CF_DIB, got {bit_count}-bpp"
        )));
    }
    if compression != 0 {
        return Err(ClipboardError::InvalidDibHeader(format!(
            "Expected BI_RGB (0) compression, got {compression}"
        )));
    }

    let width = width_i32 as u32;
    let height = height_i32.unsigned_abs();
    let pixel_count = validate_dib_dimensions(width as usize, height as usize)?;
    let bottom_up = height_i32 > 0;
    let image_byte_len = pixel_count
        .checked_mul(4)
        .ok_or_else(|| ClipboardError::InvalidDibHeader("DIB image size overflow".to_owned()))?;

    let required_total = DIB_BITMAPINFOHEADER_SIZE
        .checked_add(image_byte_len)
        .ok_or_else(|| ClipboardError::InvalidDibHeader("DIB total size overflow".to_owned()))?;
    if dib_bytes.len() < required_total {
        return Err(ClipboardError::InvalidDibHeader(format!(
            "CF_DIB buffer truncated: got {} bytes, need at least {required_total}",
            dib_bytes.len()
        )));
    }

    Ok(DibHeaderReceipt {
        header_size,
        width,
        height,
        bottom_up,
        planes,
        bit_count,
        compression,
        image_byte_len,
        total_byte_len: dib_bytes.len(),
    })
}

/// Decodes a `CF_DIB` (`Format 8`) byte buffer back into an `egui::ColorImage`.
pub fn decode_cf_dib_to_color_image(dib_bytes: &[u8]) -> Result<ColorImage, ClipboardError> {
    validate_clipboard_input_size(dib_bytes.len())?;
    if let Ok(header) = inspect_cf_dib_header(dib_bytes) {
        let width = header.width as usize;
        let height = header.height as usize;
        let pixel_slice = &dib_bytes
            [DIB_BITMAPINFOHEADER_SIZE..DIB_BITMAPINFOHEADER_SIZE + header.image_byte_len];

        let mut pixels = vec![Color32::BLACK; width * height];
        let mut any_nonzero_alpha = false;
        let mut any_nonzero_rgb = false;
        for src_row in 0..height {
            let dst_y = if header.bottom_up { height - 1 - src_row } else { src_row };
            let src_offset = src_row * width * 4;
            let dst_offset = dst_y * width;
            for x in 0..width {
                let p = src_offset + x * 4;
                let b = pixel_slice[p];
                let g = pixel_slice[p + 1];
                let r = pixel_slice[p + 2];
                let a = pixel_slice[p + 3];
                if a != 0 {
                    any_nonzero_alpha = true;
                }
                if r != 0 || g != 0 || b != 0 {
                    any_nonzero_rgb = true;
                }
                pixels[dst_offset + x] = Color32::from_rgba_unmultiplied(r, g, b, a);
            }
        }

        if !any_nonzero_alpha && any_nonzero_rgb {
            for px in &mut pixels {
                let [r, g, b, _] = px.to_srgba_unmultiplied();
                *px = Color32::from_rgb(r, g, b);
            }
        }

        return Ok(ColorImage {
            size: [width, height],
            source_size: Vec2::new(width as f32, height as f32),
            pixels,
        });
    }

    // Fallback decoder for external Win32 CF_DIB variants (e.g., BITMAPV4HEADER/BITMAPV5HEADER,
    // BI_BITFIELDS = 3 with 12-byte color masks, or 24-bpp BGR scanlines).
    if dib_bytes.len() < DIB_BITMAPINFOHEADER_SIZE {
        return Err(ClipboardError::InvalidDibHeader(
            "CF_DIB buffer smaller than 40-byte header".to_owned(),
        ));
    }
    let header_size =
        u32::from_le_bytes([dib_bytes[0], dib_bytes[1], dib_bytes[2], dib_bytes[3]]) as usize;
    if header_size < DIB_BITMAPINFOHEADER_SIZE || dib_bytes.len() < header_size {
        return Err(ClipboardError::InvalidDibHeader(format!(
            "Unsupported DIB header size {header_size}"
        )));
    }
    let width_i32 = i32::from_le_bytes([dib_bytes[4], dib_bytes[5], dib_bytes[6], dib_bytes[7]]);
    let height_i32 = i32::from_le_bytes([dib_bytes[8], dib_bytes[9], dib_bytes[10], dib_bytes[11]]);
    let planes = u16::from_le_bytes([dib_bytes[12], dib_bytes[13]]);
    let bit_count = u16::from_le_bytes([dib_bytes[14], dib_bytes[15]]);
    let compression =
        u32::from_le_bytes([dib_bytes[16], dib_bytes[17], dib_bytes[18], dib_bytes[19]]);

    if width_i32 <= 0 || height_i32 == 0 || height_i32 == i32::MIN {
        return Err(ClipboardError::InvalidDibHeader(format!(
            "Invalid DIB dimensions: width={width_i32}, height={height_i32}"
        )));
    }
    if planes != 1 {
        return Err(ClipboardError::InvalidDibHeader("Expected biPlanes = 1".to_owned()));
    }
    if compression != 0 && compression != 3 {
        return Err(ClipboardError::InvalidDibHeader(format!(
            "Unsupported DIB compression {compression}"
        )));
    }
    if bit_count != 32 && bit_count != 24 {
        return Err(ClipboardError::InvalidDibHeader(format!(
            "Unsupported DIB bit depth {bit_count}"
        )));
    }

    let width = width_i32 as usize;
    let height = height_i32.unsigned_abs() as usize;
    let pixel_count = validate_dib_dimensions(width, height)?;
    let bottom_up = height_i32 > 0;
    let mask_extra =
        if compression == 3 && header_size == DIB_BITMAPINFOHEADER_SIZE { 12usize } else { 0usize };
    let pixel_offset = header_size
        .checked_add(mask_extra)
        .ok_or_else(|| ClipboardError::InvalidDibHeader("DIB pixel offset overflow".to_owned()))?;
    let row_stride = width
        .checked_mul(bit_count as usize)
        .and_then(|bits| bits.checked_add(31))
        .and_then(|bits| (bits / 32).checked_mul(4))
        .ok_or_else(|| ClipboardError::InvalidDibHeader("DIB stride overflow".to_owned()))?;
    let required_bytes = pixel_offset
        .checked_add(
            row_stride.checked_mul(height).ok_or_else(|| {
                ClipboardError::InvalidDibHeader("DIB stride overflow".to_owned())
            })?,
        )
        .ok_or_else(|| ClipboardError::InvalidDibHeader("DIB total size overflow".to_owned()))?;
    if dib_bytes.len() < required_bytes {
        return Err(ClipboardError::InvalidDibHeader(format!(
            "CF_DIB truncated: got {}, need {required_bytes}",
            dib_bytes.len()
        )));
    }

    let pixel_slice = &dib_bytes[pixel_offset..required_bytes];
    let mut pixels = vec![Color32::BLACK; pixel_count];
    let mut any_nonzero_alpha = false;
    let mut any_nonzero_rgb = false;

    for src_row in 0..height {
        let dst_y = if bottom_up { height - 1 - src_row } else { src_row };
        let src_offset = src_row * row_stride;
        let dst_offset = dst_y * width;
        for x in 0..width {
            if bit_count == 32 {
                let p = src_offset + x * 4;
                let b = pixel_slice[p];
                let g = pixel_slice[p + 1];
                let r = pixel_slice[p + 2];
                let a = pixel_slice[p + 3];
                if a != 0 {
                    any_nonzero_alpha = true;
                }
                if r != 0 || g != 0 || b != 0 {
                    any_nonzero_rgb = true;
                }
                pixels[dst_offset + x] = Color32::from_rgba_unmultiplied(r, g, b, a);
            } else {
                let p = src_offset + x * 3;
                let b = pixel_slice[p];
                let g = pixel_slice[p + 1];
                let r = pixel_slice[p + 2];
                any_nonzero_alpha = true;
                pixels[dst_offset + x] = Color32::from_rgb(r, g, b);
            }
        }
    }

    if !any_nonzero_alpha && any_nonzero_rgb {
        for px in &mut pixels {
            let [r, g, b, _] = px.to_srgba_unmultiplied();
            *px = Color32::from_rgb(r, g, b);
        }
    }

    Ok(ColorImage {
        size: [width, height],
        source_size: Vec2::new(width as f32, height as f32),
        pixels,
    })
}
