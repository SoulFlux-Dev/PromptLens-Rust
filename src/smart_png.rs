//! Smart PNG container format embedding editable annotations, Markdown manifests, and voice memos in standard PNG chunks.

mod chunks;
#[path = "smart_png_comments.rs"]
mod comments;
mod export;
mod json;
mod metadata;

pub use crate::manifest::{
    NORMALIZED_COORD_SCALE, denormalize_coord_1000, normalize_coord_1000, normalize_coords_px_1000,
    normalize_point_1000, normalize_rect_1000,
};
pub(crate) use chunks::validate_image_dimensions;
pub use chunks::{
    build_itxt_chunk, build_text_chunk, build_ztxt_chunk, compress_zlib, compute_chunk_crc32,
    decode_base64, decode_color_image_from_png, decode_text_chunk, encode_base64,
    encode_color_image_to_png, encode_png_chunks, iter_png_chunks_crc_verified,
    safe_decompress_zlib,
};
use chunks::{png_image_dimensions, preflight_nested_png, validate_png_input_size};
#[cfg(test)]
use export::configured_save_filename;
pub(crate) use export::manifest_canvas_for_image;
pub use export::{
    ExportCoordinator, QuickCopyExportReceipt, ReviewExportIdentity, build_smart_png_manifest,
    render_markdown_manifest_links,
};
pub(crate) use json::{
    JsonValue, parse_json_value, parse_json_value_with_limit, push_json_escaped_str,
};
use json::{format_json_f32, push_json_kv_str};
pub use metadata::{
    annotation_to_record, parse_voice_memos_json, record_to_annotation, serialize_voice_memos_json,
};

use std::io::Read;
use std::path::Path;

#[cfg(test)]
use egui::Color32;
use egui::{ColorImage, Pos2, Rect};

use crate::canvas::{AnnotationId, AnnotationItem, AnnotationKind, CanvasState};
#[cfg(test)]
use crate::canvas::{RedactionMode, StatusStampKind};

/// Standard 8-byte ISO/IEC 15948 PNG file signature.
pub const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1A, b'\n'];

/// Schema version embedded inside `SmartCapture:Version` and `SmartPngMetadata`.
pub const SMART_PNG_VERSION: &str = "1.0";

/// Ancillary `tEXt` chunk keyword storing the Smart PNG format version (`1.0`).
pub const CHUNK_VERSION: &str = "SmartCapture:Version";

/// Ancillary `iTXt` chunk keyword storing the UTF-8 Markdown review manifest.
pub const CHUNK_MANIFEST: &str = "SmartCapture:Manifest";

/// Ancillary `zTXt` fallback chunk keyword storing zlib+Base64 UTF-8 Markdown review manifest.
pub const CHUNK_MANIFEST_ZTXT: &str = "SmartCapture:ManifestZ";

/// Primary ancillary `iTXt` chunk keyword storing deflate-compressed UTF-8 JSON metadata.
pub const CHUNK_STATE_ITXT: &str = "SmartCapture:State";

/// Secondary ancillary `zTXt` fallback chunk keyword storing zlib+Base64 JSON metadata.
pub const CHUNK_STATE_ZTXT: &str = "SmartCapture:StateZ";

/// Primary ancillary `iTXt` chunk keyword storing deflate-compressed UTF-8 JSON voice memo audio tracks (`16 kHz` mono `32 kbps` MP3).
pub const CHUNK_AUDIO_ITXT: &str = "SmartCapture:Audio";

/// Secondary ancillary `zTXt` fallback chunk keyword storing zlib+Base64 voice memo audio tracks.
pub const CHUNK_AUDIO_ZTXT: &str = "SmartCapture:AudioZ";

/// Canonical standard PNG file extension enforced for all Smart PNG exports.
pub const STANDARD_PNG_EXTENSION: &str = ".png";

/// Per-chunk decompressed byte ceiling (16 MiB) per `agd-lfb-003`.
pub const MAX_STATE_DECOMPRESSED_BYTES: usize = 16 * 1024 * 1024;

/// Aggregate decompressed text-chunk memory ceiling (64 MiB) across a single PNG container.
pub const MAX_TOTAL_TEXT_MEMORY: usize = 64 * 1024 * 1024;

// Import budgets permit tall captures while bounding hostile container and raster allocations.
pub const MAX_PNG_INPUT_BYTES: usize = 128 * 1024 * 1024;
const MAX_PNG_CHUNKS: usize = 16_384;
pub const MAX_IMAGE_SIDE: usize = 32_768;
pub const MAX_IMAGE_PIXELS: usize = 32 * 1024 * 1024;
const MAX_DECODED_IMAGE_BYTES: usize = MAX_IMAGE_PIXELS * 4;
// Combined flattened, clean, and pasted source images, before canvas working copies.
const MAX_TOTAL_RASTER_PIXELS: usize = 64 * 1024 * 1024;
const MAX_JSON_DEPTH: usize = 32;
const MAX_JSON_NODES: usize = 100_000;

/// A single length-typed-CRC32 PNG chunk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PngChunk {
    pub chunk_type: [u8; 4],
    pub data: Vec<u8>,
    pub crc32: u32,
}

impl PngChunk {
    /// Creates a new `PngChunk` and computes its IEEE 802.3 CRC32 over `chunk_type` and `data`.
    pub fn new(chunk_type: [u8; 4], data: Vec<u8>) -> Self {
        let crc32 = compute_chunk_crc32(&chunk_type, &data);
        Self { chunk_type, data, crc32 }
    }

    /// Returns the 4-character ASCII chunk type string if valid UTF-8.
    pub fn chunk_type_str(&self) -> &str {
        std::str::from_utf8(&self.chunk_type).unwrap_or("????")
    }
}

/// Deterministic error taxonomy for Smart PNG parsing, decompression, and serialization.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SmartPngError {
    InvalidSignature,
    TruncatedChunk,
    MissingIend,
    TrailingBytesAfterIend,
    CrcMismatch { chunk_type: [u8; 4], expected: u32, actual: u32 },
    DecompressedLimitExceeded { max_bytes: usize },
    TotalTextMemoryExceeded { max_bytes: usize },
    InvalidZlibStream(String),
    InvalidBase64(String),
    InvalidUtf8(String),
    InvalidJson(String),
    MissingStateChunk,
    InvalidFileExtension(String),
    IoError(String),
    PngCodecError(String),
    ImportLimitExceeded(String),
}

impl std::fmt::Display for SmartPngError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidSignature => write!(f, "Invalid PNG signature"),
            Self::TruncatedChunk => write!(f, "Truncated PNG chunk"),
            Self::MissingIend => write!(f, "Missing IEND chunk in PNG stream"),
            Self::TrailingBytesAfterIend => write!(f, "Trailing bytes after IEND chunk"),
            Self::CrcMismatch { chunk_type, expected, actual } => write!(
                f,
                "CRC32 mismatch in PNG chunk {:?}: expected 0x{:08x}, got 0x{:08x}",
                std::str::from_utf8(chunk_type).unwrap_or("????"),
                expected,
                actual
            ),
            Self::DecompressedLimitExceeded { max_bytes } => {
                write!(f, "Decompressed Smart PNG chunk exceeds limit ({max_bytes} bytes)")
            }
            Self::TotalTextMemoryExceeded { max_bytes } => {
                write!(f, "Aggregate Smart PNG text chunks exceed limit ({max_bytes} bytes)")
            }
            Self::InvalidZlibStream(msg) => write!(f, "Invalid zlib stream: {msg}"),
            Self::InvalidBase64(msg) => write!(f, "Invalid base64 payload: {msg}"),
            Self::InvalidUtf8(msg) => write!(f, "Invalid UTF-8 string: {msg}"),
            Self::InvalidJson(msg) => write!(f, "Invalid Smart PNG JSON metadata: {msg}"),
            Self::MissingStateChunk => write!(f, "No SmartCapture state chunks found in PNG"),
            Self::InvalidFileExtension(msg) => {
                write!(f, "Invalid Smart PNG file extension (must be .png): {msg}")
            }
            Self::IoError(msg) => write!(f, "Smart PNG file I/O error: {msg}"),
            Self::PngCodecError(msg) => write!(f, "PNG codec error: {msg}"),
            Self::ImportLimitExceeded(msg) => write!(f, "Smart PNG import limit exceeded: {msg}"),
        }
    }
}

impl std::error::Error for SmartPngError {}

/// Serializable vector annotation record with both pixel coordinates and `[0, 1000]` normalized coordinates.
#[derive(Clone, Debug, PartialEq)]
pub struct SmartPngAnnotationRecord {
    pub id: AnnotationId,
    pub badge_number: u32,
    pub marker_tag: String,
    pub sequence_number: u32,
    pub kind: String,
    pub coords_px: [f32; 4],
    pub coords_norm_1000: [u32; 4],
    pub leader_target_px: Option<[f32; 2]>,
    pub leader_target_norm_1000: Option<[u32; 2]>,
    pub redaction_mode: Option<String>,
    pub redaction_block_size: Option<u32>,
    pub stamp_kind: Option<String>,
    pub stroke_width: f32,
    pub scale: f32,
    pub color_rgba: [u8; 4],
    pub comment: String,
    pub group_id: Option<AnnotationId>,
    pub has_comment_box: bool,
    pub linked_to_overview: bool,
}

/// Serializable voice memo audio track descriptor embedded inside `SmartPngMetadata` (ready for ).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SmartPngVoiceMemoTrack {
    pub track_id: String,
    pub format: String,
    pub sample_rate: u32,
    pub channels: u16,
    pub duration_ms: u64,
    pub data_b64: String,
}

/// Serializable movable pasted image layer record embedded inside `SmartPngMetadata`.
#[derive(Clone, Debug, PartialEq)]
pub struct SmartPngPastedLayerRecord {
    pub id: AnnotationId,
    pub rect_px: [f32; 4],
    pub image_png_b64: String,
}

/// Complete re-editable workspace session metadata embedded inside a Smart PNG container.
#[derive(Clone, Debug, PartialEq)]
pub struct SmartPngMetadata {
    pub flattened_image_targets: Vec<crate::canvas::FlattenedImageTarget>,
    pub attached_comments: Vec<crate::canvas::AttachedComment>,
    pub version: String,
    pub document_name: String,
    pub image_width: u32,
    pub image_height: u32,
    pub zoom: f32,
    pub pan_offset: [f32; 2],
    pub annotations: Vec<SmartPngAnnotationRecord>,
    pub overview_notes: String,
    pub clean_png_b64: Option<String>,
    pub voice_memos: Vec<SmartPngVoiceMemoTrack>,
    pub pasted_layers: Vec<SmartPngPastedLayerRecord>,
}

/// Parsed Smart PNG document containing the decoded `ColorImage`, version, optional Markdown manifest, and metadata.
#[derive(Clone, Debug, PartialEq)]
pub struct SmartPngDocument {
    pub image: ColorImage,
    pub version: String,
    pub manifest_md: Option<String>,
    pub metadata: SmartPngMetadata,
}

/// Structural and integrity inspection receipt for a complete Smart PNG container.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SmartPngContainerReceipt {
    pub valid_png_signature: bool,
    pub width: u32,
    pub height: u32,
    pub chunk_count: usize,
    pub idat_chunk_count: usize,
    pub has_version_chunk: bool,
    pub has_manifest_itxt: bool,
    pub has_manifest_ztxt: bool,
    pub has_state_itxt: bool,
    pub has_state_ztxt: bool,
    pub has_audio_itxt: bool,
    pub has_audio_ztxt: bool,
    pub annotation_count: usize,
    pub voice_memo_count: usize,
    pub total_decompressed_text_bytes: usize,
    pub standard_viewer_compatible: bool,
}

/// the flattened `IDAT` image is emitted.
pub fn serialize_smart_png(
    image: &ColorImage,
    metadata: &SmartPngMetadata,
    manifest_md: &str,
    sanitize_for_sharing: bool,
) -> Result<Vec<u8>, SmartPngError> {
    if !sanitize_for_sharing {
        metadata.validate_geometry()?;
        metadata.validate_attached_comments()?;
        metadata.validate_recovery_budget(image.size)?;
    }
    let base_png = encode_color_image_to_png(image)?;
    if sanitize_for_sharing {
        return Ok(base_png);
    }

    let state_json = metadata.to_json_string();
    let state_json_bytes = state_json.as_bytes();
    if state_json_bytes.len() > MAX_STATE_DECOMPRESSED_BYTES {
        return Err(SmartPngError::ImportLimitExceeded(
            "Workspace metadata exceeds import limit".to_owned(),
        ));
    }
    let state_z_compressed = compress_zlib(state_json_bytes)?;
    let state_z_b64 = encode_base64(&state_z_compressed);
    let manifest_bytes = manifest_md.as_bytes();
    let manifest_z_b64 = if !manifest_md.is_empty() {
        let manifest_z_compressed = compress_zlib(manifest_bytes)?;
        encode_base64(&manifest_z_compressed)
    } else {
        String::new()
    };

    let (audio_json, audio_z_b64) = if !metadata.voice_memos.is_empty() {
        let json = serialize_voice_memos_json(&metadata.voice_memos);
        let compressed = compress_zlib(json.as_bytes())?;
        let b64 = encode_base64(&compressed);
        (json, b64)
    } else {
        (String::new(), String::new())
    };

    if state_json_bytes.len() > MAX_STATE_DECOMPRESSED_BYTES
        || state_z_b64.len() > MAX_STATE_DECOMPRESSED_BYTES
        || manifest_bytes.len() > MAX_STATE_DECOMPRESSED_BYTES
        || manifest_z_b64.len() > MAX_STATE_DECOMPRESSED_BYTES
        || audio_json.len() > MAX_STATE_DECOMPRESSED_BYTES
        || audio_z_b64.len() > MAX_STATE_DECOMPRESSED_BYTES
    {
        return Err(SmartPngError::DecompressedLimitExceeded {
            max_bytes: MAX_STATE_DECOMPRESSED_BYTES,
        });
    }

    let total_text_bytes = SMART_PNG_VERSION.len()
        + manifest_bytes.len()
        + manifest_z_b64.len()
        + state_json_bytes.len()
        + state_z_b64.len()
        + audio_json.len()
        + audio_z_b64.len();
    if total_text_bytes > MAX_TOTAL_TEXT_MEMORY {
        return Err(SmartPngError::TotalTextMemoryExceeded { max_bytes: MAX_TOTAL_TEXT_MEMORY });
    }

    let mut chunks = iter_png_chunks_crc_verified(&base_png)?;
    let iend_pos =
        chunks.iter().position(|c| &c.chunk_type == b"IEND").ok_or(SmartPngError::MissingIend)?;

    let mut ancillary = Vec::with_capacity(7);
    ancillary.push(build_text_chunk(CHUNK_VERSION, SMART_PNG_VERSION));
    if !manifest_md.is_empty() {
        ancillary.push(build_itxt_chunk(CHUNK_MANIFEST, manifest_md, true)?);
        ancillary.push(build_ztxt_chunk(CHUNK_MANIFEST_ZTXT, &manifest_z_b64)?);
    }
    ancillary.push(build_itxt_chunk(CHUNK_STATE_ITXT, &state_json, true)?);
    ancillary.push(build_ztxt_chunk(CHUNK_STATE_ZTXT, &state_z_b64)?);
    if !metadata.voice_memos.is_empty() {
        ancillary.push(build_itxt_chunk(CHUNK_AUDIO_ITXT, &audio_json, true)?);
        ancillary.push(build_ztxt_chunk(CHUNK_AUDIO_ZTXT, &audio_z_b64)?);
    }

    chunks.splice(iend_pos..iend_pos, ancillary);
    Ok(encode_png_chunks(&chunks))
}

/// Extracts the embedded Markdown manifest from a Smart PNG byte stream with deterministic precedence
/// (`SmartCapture:Manifest` `iTXt` over `SmartCapture:ManifestZ` `zTXt`).
pub fn extract_smart_png_manifest(
    raw_png: &[u8],
    force_ztxt_fallback: bool,
) -> Result<Option<String>, SmartPngError> {
    let chunks = iter_png_chunks_crc_verified(raw_png)?;
    let mut total_text_memory = 0usize;
    let mut itxt_manifest: Option<String> = None;
    let mut ztxt_manifest_b64: Option<String> = None;

    for chunk in &chunks {
        if let Some((keyword, text, decompressed_len)) =
            decode_text_chunk(chunk, MAX_STATE_DECOMPRESSED_BYTES)?
        {
            total_text_memory = total_text_memory.saturating_add(decompressed_len);
            if total_text_memory > MAX_TOTAL_TEXT_MEMORY {
                return Err(SmartPngError::TotalTextMemoryExceeded {
                    max_bytes: MAX_TOTAL_TEXT_MEMORY,
                });
            }
            if keyword == CHUNK_MANIFEST {
                itxt_manifest = Some(text);
            } else if keyword == CHUNK_MANIFEST_ZTXT {
                ztxt_manifest_b64 = Some(text);
            }
        }
    }

    if !force_ztxt_fallback && let Some(md) = itxt_manifest {
        return Ok(Some(md));
    }

    if let Some(b64_str) = ztxt_manifest_b64 {
        let inner_zlib = decode_base64(&b64_str)?;
        let inner_utf8 = safe_decompress_zlib(&inner_zlib, MAX_STATE_DECOMPRESSED_BYTES)?;
        let md =
            String::from_utf8(inner_utf8).map_err(|e| SmartPngError::InvalidUtf8(e.to_string()))?;
        return Ok(Some(md));
    }

    Ok(None)
}

/// Extracts embedded `16 kHz` mono `32 kbps` MP3 (or legacy WAV) voice memo tracks from `SmartCapture:Audio` / `SmartCapture:AudioZ`
/// with deterministic `iTXt` precedence over `zTXt` fallback.
pub fn extract_smart_png_audio_tracks(
    raw_png: &[u8],
    force_ztxt_fallback: bool,
) -> Result<Vec<SmartPngVoiceMemoTrack>, SmartPngError> {
    let chunks = iter_png_chunks_crc_verified(raw_png)?;
    let mut total_text_memory = 0usize;
    let mut itxt_audio_json: Option<String> = None;
    let mut ztxt_audio_b64: Option<String> = None;

    for chunk in &chunks {
        if let Some((keyword, text, decompressed_len)) =
            decode_text_chunk(chunk, MAX_STATE_DECOMPRESSED_BYTES)?
        {
            total_text_memory = total_text_memory.saturating_add(decompressed_len);
            if total_text_memory > MAX_TOTAL_TEXT_MEMORY {
                return Err(SmartPngError::TotalTextMemoryExceeded {
                    max_bytes: MAX_TOTAL_TEXT_MEMORY,
                });
            }
            if keyword == CHUNK_AUDIO_ITXT {
                itxt_audio_json = Some(text);
            } else if keyword == CHUNK_AUDIO_ZTXT {
                ztxt_audio_b64 = Some(text);
            }
        }
    }

    if !force_ztxt_fallback && let Some(json_str) = itxt_audio_json {
        return parse_voice_memos_json(&json_str);
    }

    if let Some(b64_str) = ztxt_audio_b64 {
        let inner_zlib = decode_base64(&b64_str)?;
        let inner_utf8 = safe_decompress_zlib(&inner_zlib, MAX_STATE_DECOMPRESSED_BYTES)?;
        let json_str =
            String::from_utf8(inner_utf8).map_err(|e| SmartPngError::InvalidUtf8(e.to_string()))?;
        return parse_voice_memos_json(&json_str);
    }

    Ok(Vec::new())
}

/// Extracts `SmartPngMetadata` from a raw PNG byte stream with deterministic precedence
/// (`SmartCapture:State` `iTXt` over `SmartCapture:StateZ` `zTXt`), CRC32 verification on every chunk,
/// and strict per-chunk (`16 MiB`) and aggregate (`64 MiB`) decompressed text memory budgets.
pub fn extract_smart_png_metadata(
    raw_png: &[u8],
    force_ztxt_fallback: bool,
) -> Result<SmartPngMetadata, SmartPngError> {
    let chunks = iter_png_chunks_crc_verified(raw_png)?;
    let mut total_text_memory = 0usize;
    let mut itxt_json: Option<String> = None;
    let mut ztxt_b64: Option<String> = None;
    let mut itxt_audio_json: Option<String> = None;
    let mut ztxt_audio_b64: Option<String> = None;

    for chunk in &chunks {
        if let Some((keyword, text, decompressed_len)) =
            decode_text_chunk(chunk, MAX_STATE_DECOMPRESSED_BYTES)?
        {
            total_text_memory = total_text_memory.saturating_add(decompressed_len);
            if total_text_memory > MAX_TOTAL_TEXT_MEMORY {
                return Err(SmartPngError::TotalTextMemoryExceeded {
                    max_bytes: MAX_TOTAL_TEXT_MEMORY,
                });
            }
            match keyword.as_str() {
                CHUNK_STATE_ITXT => itxt_json = Some(text),
                CHUNK_STATE_ZTXT => ztxt_b64 = Some(text),
                CHUNK_AUDIO_ITXT => itxt_audio_json = Some(text),
                CHUNK_AUDIO_ZTXT => ztxt_audio_b64 = Some(text),
                _ => {}
            }
        }
    }

    let mut metadata = if !force_ztxt_fallback && let Some(json_str) = itxt_json {
        SmartPngMetadata::from_json_str(&json_str)?
    } else if let Some(b64_str) = ztxt_b64 {
        let inner_zlib = decode_base64(&b64_str)?;
        let inner_utf8 = safe_decompress_zlib(&inner_zlib, MAX_STATE_DECOMPRESSED_BYTES)?;
        let json_str =
            String::from_utf8(inner_utf8).map_err(|e| SmartPngError::InvalidUtf8(e.to_string()))?;
        SmartPngMetadata::from_json_str(&json_str)?
    } else {
        return Err(SmartPngError::MissingStateChunk);
    };

    if metadata.voice_memos.is_empty() {
        if !force_ztxt_fallback {
            if let Some(audio_json) = itxt_audio_json {
                metadata.voice_memos = parse_voice_memos_json(&audio_json)?;
            } else if let Some(audio_b64) = ztxt_audio_b64 {
                let inner_zlib = decode_base64(&audio_b64)?;
                let inner_utf8 = safe_decompress_zlib(&inner_zlib, MAX_STATE_DECOMPRESSED_BYTES)?;
                let json_str = String::from_utf8(inner_utf8)
                    .map_err(|e| SmartPngError::InvalidUtf8(e.to_string()))?;
                metadata.voice_memos = parse_voice_memos_json(&json_str)?;
            }
        } else if let Some(audio_b64) = ztxt_audio_b64 {
            let inner_zlib = decode_base64(&audio_b64)?;
            let inner_utf8 = safe_decompress_zlib(&inner_zlib, MAX_STATE_DECOMPRESSED_BYTES)?;
            let json_str = String::from_utf8(inner_utf8)
                .map_err(|e| SmartPngError::InvalidUtf8(e.to_string()))?;
            metadata.voice_memos = parse_voice_memos_json(&json_str)?;
        }
    }

    Ok(metadata)
}

/// Parses a complete `SmartPngDocument` (decoded `ColorImage`, version, optional Markdown manifest, and `SmartPngMetadata`).
pub fn parse_smart_png(raw_png: &[u8]) -> Result<SmartPngDocument, SmartPngError> {
    let chunks = iter_png_chunks_crc_verified(raw_png)?;
    let mut total_text_memory = 0usize;
    let mut version: Option<String> = None;
    let mut manifest_itxt: Option<String> = None;
    let mut manifest_ztxt_b64: Option<String> = None;
    let mut itxt_json: Option<String> = None;
    let mut ztxt_b64: Option<String> = None;
    let mut itxt_audio_json: Option<String> = None;
    let mut ztxt_audio_b64: Option<String> = None;

    for chunk in &chunks {
        if let Some((keyword, text, decompressed_len)) =
            decode_text_chunk(chunk, MAX_STATE_DECOMPRESSED_BYTES)?
        {
            total_text_memory = total_text_memory.saturating_add(decompressed_len);
            if total_text_memory > MAX_TOTAL_TEXT_MEMORY {
                return Err(SmartPngError::TotalTextMemoryExceeded {
                    max_bytes: MAX_TOTAL_TEXT_MEMORY,
                });
            }
            match keyword.as_str() {
                CHUNK_VERSION => version = Some(text),
                CHUNK_MANIFEST => manifest_itxt = Some(text),
                CHUNK_MANIFEST_ZTXT => manifest_ztxt_b64 = Some(text),
                CHUNK_STATE_ITXT => itxt_json = Some(text),
                CHUNK_STATE_ZTXT => ztxt_b64 = Some(text),
                CHUNK_AUDIO_ITXT => itxt_audio_json = Some(text),
                CHUNK_AUDIO_ZTXT => ztxt_audio_b64 = Some(text),
                _ => {}
            }
        }
    }

    let manifest_md = if let Some(md) = manifest_itxt {
        Some(md)
    } else if let Some(b64_str) = manifest_ztxt_b64 {
        let inner_zlib = decode_base64(&b64_str)?;
        let inner_utf8 = safe_decompress_zlib(&inner_zlib, MAX_STATE_DECOMPRESSED_BYTES)?;
        let md =
            String::from_utf8(inner_utf8).map_err(|e| SmartPngError::InvalidUtf8(e.to_string()))?;
        Some(md)
    } else {
        None
    };

    let mut metadata = if let Some(json_str) = itxt_json {
        SmartPngMetadata::from_json_str(&json_str)?
    } else if let Some(b64_str) = ztxt_b64 {
        let inner_zlib = decode_base64(&b64_str)?;
        let inner_utf8 = safe_decompress_zlib(&inner_zlib, MAX_STATE_DECOMPRESSED_BYTES)?;
        let json_str =
            String::from_utf8(inner_utf8).map_err(|e| SmartPngError::InvalidUtf8(e.to_string()))?;
        SmartPngMetadata::from_json_str(&json_str)?
    } else {
        return Err(SmartPngError::MissingStateChunk);
    };

    if metadata.voice_memos.is_empty() {
        if let Some(audio_json) = itxt_audio_json {
            metadata.voice_memos = parse_voice_memos_json(&audio_json)?;
        } else if let Some(audio_b64) = ztxt_audio_b64 {
            let inner_zlib = decode_base64(&audio_b64)?;
            let inner_utf8 = safe_decompress_zlib(&inner_zlib, MAX_STATE_DECOMPRESSED_BYTES)?;
            let json_str = String::from_utf8(inner_utf8)
                .map_err(|e| SmartPngError::InvalidUtf8(e.to_string()))?;
            metadata.voice_memos = parse_voice_memos_json(&json_str)?;
        }
    }

    let image = decode_color_image_from_png(raw_png)?;
    let resolved_version = version.unwrap_or_else(|| metadata.version.clone());

    Ok(SmartPngDocument { image, version: resolved_version, manifest_md, metadata })
}

/// Normalizes a file name or path string to a standard `.png` extension,
/// replacing non-standard extensions (e.g., `.smartpng`, `.json`, `.mp3`, `.wav`) or appending `.png`.
pub fn ensure_standard_png_filename(name_or_path: &str) -> String {
    let trimmed = name_or_path.trim();
    if trimmed.is_empty() {
        return format!("Untitled Capture{STANDARD_PNG_EXTENSION}");
    }
    let path = Path::new(trimmed);
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        if ext.eq_ignore_ascii_case("png") {
            return trimmed.to_owned();
        }
        let stem_len = trimmed.len().saturating_sub(ext.len() + 1);
        return format!("{}{STANDARD_PNG_EXTENSION}", &trimmed[..stem_len]);
    }
    format!("{trimmed}{STANDARD_PNG_EXTENSION}")
}

/// Validates that `path` ends with a standard `.png` extension.
/// Rejects custom or sidecar extensions (`.smartpng`, `.json`, `.mp3`, `.wav`, etc.).
pub fn validate_standard_png_filename(path: &Path) -> Result<(), SmartPngError> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or_default();
    if ext.eq_ignore_ascii_case("png") {
        Ok(())
    } else {
        Err(SmartPngError::InvalidFileExtension(path.display().to_string()))
    }
}

/// Inspects a raw Smart PNG byte stream and returns a `SmartPngContainerReceipt` summarizing
/// standard PNG viewer compatibility (`IHDR`, `IDAT`, `IEND`), CRC32 integrity, and embedded
/// `iTXt`/`zTXt` recovery chunks.
pub fn inspect_smart_png_container(
    raw_png: &[u8],
) -> Result<SmartPngContainerReceipt, SmartPngError> {
    let chunks = iter_png_chunks_crc_verified(raw_png)?;
    let mut total_decompressed_text_bytes = 0usize;
    let mut idat_chunk_count = 0usize;
    let mut has_version_chunk = false;
    let mut has_manifest_itxt = false;
    let mut has_manifest_ztxt = false;
    let mut has_state_itxt = false;
    let mut has_state_ztxt = false;
    let mut has_audio_itxt = false;
    let mut has_audio_ztxt = false;

    for chunk in &chunks {
        if &chunk.chunk_type == b"IDAT" {
            idat_chunk_count += 1;
        }
        if let Some((keyword, _text, decompressed_len)) =
            decode_text_chunk(chunk, MAX_STATE_DECOMPRESSED_BYTES)?
        {
            total_decompressed_text_bytes =
                total_decompressed_text_bytes.saturating_add(decompressed_len);
            if total_decompressed_text_bytes > MAX_TOTAL_TEXT_MEMORY {
                return Err(SmartPngError::TotalTextMemoryExceeded {
                    max_bytes: MAX_TOTAL_TEXT_MEMORY,
                });
            }
            match keyword.as_str() {
                CHUNK_VERSION => has_version_chunk = true,
                CHUNK_MANIFEST => has_manifest_itxt = true,
                CHUNK_MANIFEST_ZTXT => has_manifest_ztxt = true,
                CHUNK_STATE_ITXT => has_state_itxt = true,
                CHUNK_STATE_ZTXT => has_state_ztxt = true,
                CHUNK_AUDIO_ITXT => has_audio_itxt = true,
                CHUNK_AUDIO_ZTXT => has_audio_ztxt = true,
                _ => {}
            }
        }
    }

    let decoded_image = decode_color_image_from_png(raw_png)?;
    let (width, height, annotation_count, voice_memo_count) = if has_state_itxt || has_state_ztxt {
        let meta = extract_smart_png_metadata(raw_png, false)?;
        (meta.image_width, meta.image_height, meta.annotations.len(), meta.voice_memos.len())
    } else {
        (decoded_image.size[0] as u32, decoded_image.size[1] as u32, 0, 0)
    };

    let standard_viewer_compatible = idat_chunk_count > 0
        && decoded_image.size[0] > 0
        && decoded_image.size[1] > 0
        && width > 0
        && height > 0
        && chunks.first().map(|c| &c.chunk_type == b"IHDR").unwrap_or(false)
        && chunks.last().map(|c| &c.chunk_type == b"IEND").unwrap_or(false);

    Ok(SmartPngContainerReceipt {
        valid_png_signature: true,
        width,
        height,
        chunk_count: chunks.len(),
        idat_chunk_count,
        has_version_chunk,
        has_manifest_itxt,
        has_manifest_ztxt,
        has_state_itxt,
        has_state_ztxt,
        has_audio_itxt,
        has_audio_ztxt,
        annotation_count,
        voice_memo_count,
        total_decompressed_text_bytes,
        standard_viewer_compatible,
    })
}

/// Exports `canvas` as a single self-contained `.png` file on disk.
/// Enforces a standard `.png` extension and writes zero sidecar `.json`, `.mp3`, or `.wav` files.
pub fn export_smart_png_to_path(
    canvas: &CanvasState,
    target_png_path: &Path,
    sanitize_for_sharing: bool,
) -> Result<SmartPngContainerReceipt, SmartPngError> {
    validate_standard_png_filename(target_png_path)?;
    let doc_name =
        target_png_path.file_name().and_then(|n| n.to_str()).unwrap_or(&canvas.document_name);
    let png_bytes = canvas.export_smart_png(doc_name, sanitize_for_sharing)?;
    let receipt = inspect_smart_png_container(&png_bytes)?;
    if let Some(parent) = target_png_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|e| SmartPngError::IoError(e.to_string()))?;
    }
    std::fs::write(target_png_path, &png_bytes)
        .map_err(|e| SmartPngError::IoError(e.to_string()))?;
    Ok(receipt)
}

/// Imports a Smart PNG container from `source_png_path` on disk and restores the complete editable
/// workspace state onto `canvas`.
pub fn import_smart_png_from_path(
    canvas: &mut CanvasState,
    source_png_path: &Path,
) -> Result<SmartPngDocument, SmartPngError> {
    validate_standard_png_filename(source_png_path)?;
    let file =
        std::fs::File::open(source_png_path).map_err(|e| SmartPngError::IoError(e.to_string()))?;
    let file_len = file.metadata().map_err(|e| SmartPngError::IoError(e.to_string()))?.len();
    if file_len > MAX_PNG_INPUT_BYTES as u64 {
        return Err(SmartPngError::ImportLimitExceeded("PNG input bytes".to_owned()));
    }
    let mut raw_png = Vec::new();
    file.take(MAX_PNG_INPUT_BYTES as u64 + 1)
        .read_to_end(&mut raw_png)
        .map_err(|e| SmartPngError::IoError(e.to_string()))?;
    validate_png_input_size(raw_png.len())?;
    canvas.import_smart_png(&raw_png)
}

#[cfg(test)]
#[path = "smart_png_tests.rs"]
mod tests;
