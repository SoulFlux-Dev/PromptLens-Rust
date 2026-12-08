//! Cross-platform clipboard payload construction, format verification, and background publication.

mod formats;
mod pipeline;
mod win32;

pub use formats::{
    decode_cf_dib_to_color_image, decode_cf_hdrop, decode_cf_unicodetext, encode_cf_hdrop,
    encode_cf_unicodetext, encode_color_image_to_cf_dib, inspect_cf_dib_header,
};
pub use pipeline::{
    ClipboardBackendKind, ClipboardJob, ClipboardPipeline, shutdown_native_clipboard,
};
#[cfg(any(not(windows), test))]
pub(crate) use pipeline::{PortableClipboardPayload, portable_clipboard_payload};
pub use win32::{read_win32_clipboard_image, write_win32_clipboard_snapshot};

use std::fmt;
use std::path::{Path, PathBuf};

use egui::ColorImage;

use crate::config::{QuickSnipClipboardMode, strip_verbatim_prefix};
use crate::smart_png::encode_color_image_to_png;

/// Maximum bytes copied from any external Win32 clipboard allocation.
pub const MAX_CLIPBOARD_INPUT_BYTES: usize = 128 * 1024 * 1024;

fn validate_clipboard_input_size(byte_len: usize) -> Result<(), ClipboardError> {
    if byte_len > MAX_CLIPBOARD_INPUT_BYTES {
        return Err(ClipboardError::FormatMismatch(
            "Clipboard payload exceeds the 128 MiB input limit".to_owned(),
        ));
    }
    Ok(())
}

fn validate_dib_dimensions(width: usize, height: usize) -> Result<usize, ClipboardError> {
    crate::smart_png::validate_image_dimensions(width, height)
        .map_err(|err| ClipboardError::InvalidDibHeader(err.to_string()))
}

/// Standard Win32 `CF_TEXT` clipboard format identifier (`1`).
pub const CF_TEXT_ID: u32 = 1;

/// Standard Win32 `CF_BITMAP` clipboard format identifier (`2`).
pub const CF_BITMAP_ID: u32 = 2;

/// Standard Win32 `CF_DIB` Device-Independent Bitmap clipboard format identifier (`8`).
pub const CF_DIB_ID: u32 = 8;

/// Standard Win32 `CF_UNICODETEXT` UTF-16LE clipboard format identifier (`13`).
pub const CF_UNICODETEXT_ID: u32 = 13;

/// Standard Win32 `CF_HDROP` shell file drop format identifier (`15` - forbidden in `Path` mode).
pub const CF_HDROP_ID: u32 = 15;

/// Registered Win32 clipboard format name for lossless PNG streams.
pub const CF_PNG_FORMAT_NAME: &str = "PNG";

/// Registered MIME clipboard format name for lossless PNG streams in Chromium/Electron apps.
pub const CF_IMAGE_PNG_MIME_NAME: &str = "image/png";

/// Byte size of a standard Win32 `BITMAPINFOHEADER` (`40` bytes).
pub const DIB_BITMAPINFOHEADER_SIZE: usize = 40;

/// Byte size of a standalone `.bmp` `BITMAPFILEHEADER` (`14` bytes), which MUST be stripped from `CF_DIB` payloads.
pub const BMP_FILE_HEADER_SIZE: usize = 14;

/// Maximum non-blocking attempts to acquire `OpenClipboard` before returning `ClipboardBusy` so the UI thread never stalls.
pub const MAX_CLIPBOARD_OPEN_RETRIES: u32 = 10;

/// Short backoff sleep in milliseconds between `OpenClipboard` attempts when another window or `ClipSVC` transiently holds the lock.
pub const CLIPBOARD_RETRY_BACKOFF_MS: u64 = 2;

/// Errors produced by the Windows clipboard pipeline and format encoders/verifiers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClipboardError {
    EmptyPath,
    InvalidPath(String),
    EmptyImage,
    InvalidDibHeader(String),
    MalformedUnicodeText(String),
    FormatMismatch(String),
    ForbiddenFormatPresent(String),
    ClipboardBusy(String),
    Win32Error(String),
    NativeError(String),
    Unsupported(String),
    WorkerDisconnected(String),
}

impl fmt::Display for ClipboardError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyPath => write!(f, "Clipboard file path cannot be empty"),
            Self::InvalidPath(msg) => write!(f, "Invalid clipboard file path: {msg}"),
            Self::EmptyImage => write!(f, "Clipboard image dimensions must be non-zero"),
            Self::InvalidDibHeader(msg) => write!(f, "Invalid CF_DIB BITMAPINFOHEADER: {msg}"),
            Self::MalformedUnicodeText(msg) => {
                write!(f, "Malformed CF_UNICODETEXT payload: {msg}")
            }
            Self::FormatMismatch(msg) => write!(f, "Clipboard format verification failed: {msg}"),
            Self::ForbiddenFormatPresent(msg) => {
                write!(f, "Forbidden clipboard format present: {msg}")
            }
            Self::ClipboardBusy(msg) => write!(f, "OS clipboard is currently locked: {msg}"),
            Self::Win32Error(msg) => write!(f, "Win32 clipboard operation failed: {msg}"),
            Self::NativeError(msg) => write!(f, "Native clipboard operation failed: {msg}"),
            Self::Unsupported(msg) => write!(f, "Clipboard operation unavailable: {msg}"),
            Self::WorkerDisconnected(msg) => {
                write!(f, "Background clipboard worker disconnected: {msg}")
            }
        }
    }
}

impl std::error::Error for ClipboardError {}

/// Validated metadata extracted from a `CF_DIB` (`BITMAPINFOHEADER`) byte buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DibHeaderReceipt {
    pub header_size: u32,
    pub width: u32,
    pub height: u32,
    pub bottom_up: bool,
    pub planes: u16,
    pub bit_count: u16,
    pub compression: u32,
    pub image_byte_len: usize,
    pub total_byte_len: usize,
}

/// Typed Unicode DROPFILES payload. File attachments do not advertise bitmap or text alternatives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileDropPayload {
    pub paths: Vec<PathBuf>,
    pub bytes: Vec<u8>,
}

pub fn build_file_drop_snapshot(
    sequence_number: u64,
    paths: &[PathBuf],
) -> Result<(ClipboardSnapshot, ClipboardReceipt), ClipboardError> {
    if paths.iter().any(|path| !path.is_file()) {
        return Err(ClipboardError::InvalidPath(
            "A clipboard attachment is missing. Export again.".into(),
        ));
    }
    let bytes = encode_cf_hdrop(paths)?;
    let normalized = decode_cf_hdrop(&bytes)?;
    #[cfg(not(windows))]
    if normalized != paths {
        return Err(ClipboardError::InvalidPath(
            "These file names cannot be represented losslessly by the clipboard export format"
                .into(),
        ));
    }
    let snapshot = ClipboardSnapshot {
        sequence_number,
        mode: QuickSnipClipboardMode::Both,
        file_drop: Some(FileDropPayload { paths: normalized, bytes }),
        has_cf_hdrop: true,
        ..Default::default()
    };
    let receipt = snapshot.verify_file_drop(paths.len())?;
    Ok((snapshot, receipt))
}

/// Complete multi-format clipboard state snapshot produced by a single atomic clipboard transaction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipboardSnapshot {
    pub file_drop: Option<FileDropPayload>,
    pub sequence_number: u64,
    pub mode: QuickSnipClipboardMode,
    pub plain_text: Option<String>,
    pub cf_unicodetext_bytes: Option<Vec<u8>>,
    pub cf_dib_bytes: Option<Vec<u8>>,
    pub png_bytes: Option<Vec<u8>>,
    /// Must always be `false` in `QuickSnipClipboardMode::Path` so `Ctrl+V` pastes text instead of a file attachment.
    pub has_cf_hdrop: bool,
}

impl Default for ClipboardSnapshot {
    fn default() -> Self {
        Self {
            file_drop: None,
            sequence_number: 0,
            mode: QuickSnipClipboardMode::Path,
            plain_text: None,
            cf_unicodetext_bytes: None,
            cf_dib_bytes: None,
            png_bytes: None,
            has_cf_hdrop: false,
        }
    }
}

impl ClipboardSnapshot {
    pub fn verify_file_drop(
        &self,
        expected_count: usize,
    ) -> Result<ClipboardReceipt, ClipboardError> {
        let payload = self
            .file_drop
            .as_ref()
            .ok_or_else(|| ClipboardError::FormatMismatch("Missing CF_HDROP payload".into()))?;
        let paths = decode_cf_hdrop(&payload.bytes)?;
        if self.mode != QuickSnipClipboardMode::Both
            || !self.has_cf_hdrop
            || paths != payload.paths
            || paths.len() != expected_count
            || expected_count == 0
            || self.plain_text.is_some()
            || self.cf_unicodetext_bytes.is_some()
            || self.cf_dib_bytes.is_some()
            || self.png_bytes.is_some()
        {
            return Err(ClipboardError::FormatMismatch(
                "Invalid file-only clipboard transaction".into(),
            ));
        }
        Ok(ClipboardReceipt {
            file_paths: paths,
            sequence_number: self.sequence_number,
            mode: self.mode,
            copied_plain_text: None,
            utf16le_byte_len: 0,
            dib_header: None,
            png_byte_len: 0,
            has_cf_hdrop: true,
            non_blocking_dispatched: false,
        })
    }
    /// Returns `true` if the specified standard Win32 format ID (`CF_UNICODETEXT_ID`, `CF_DIB_ID`, `CF_HDROP_ID`) is present.
    pub fn has_format(&self, format_id: u32) -> bool {
        match format_id {
            CF_UNICODETEXT_ID | CF_TEXT_ID => self.cf_unicodetext_bytes.is_some(),
            CF_DIB_ID | CF_BITMAP_ID => self.cf_dib_bytes.is_some(),
            CF_HDROP_ID => self.has_cf_hdrop,
            _ => false,
        }
    }

    /// Verifies that this clipboard snapshot strictly satisfies the format contract for `expected_mode`.
    pub fn verify_for_mode(
        &self,
        expected_mode: QuickSnipClipboardMode,
    ) -> Result<ClipboardReceipt, ClipboardError> {
        verify_clipboard_snapshot_for_mode(self, expected_mode)
    }
}

/// Auditable verification receipt returned when a clipboard copy or auto-copy-on-save transaction completes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipboardReceipt {
    pub file_paths: Vec<PathBuf>,
    pub sequence_number: u64,
    pub mode: QuickSnipClipboardMode,
    pub copied_plain_text: Option<String>,
    pub utf16le_byte_len: usize,
    pub dib_header: Option<DibHeaderReceipt>,
    pub png_byte_len: usize,
    pub has_cf_hdrop: bool,
    pub non_blocking_dispatched: bool,
}

/// Normalizes a filesystem path into a clean absolute path string suitable for plain-text clipboard publishing.
///
/// - Windows rejects whitespace-only paths and strips quote/whitespace wrappers.
/// - Unix preserves literal whitespace and quotes and rejects non-UTF-8 paths.
/// - Converts relative paths into absolute paths using `std::env::current_dir()`.
/// - Strips Windows extended-length verbatim prefixes (`\\?\UNC\` and `\\?\`).
#[cfg(windows)]
pub fn normalize_clean_clipboard_path(path: &Path) -> Result<String, ClipboardError> {
    let raw_str = path.to_string_lossy();
    let trimmed = raw_str.trim().trim_matches('"').trim_end_matches(['\r', '\n']).trim();

    if trimmed.is_empty() {
        return Err(ClipboardError::EmptyPath);
    }
    if trimmed.contains('\0') {
        return Err(ClipboardError::InvalidPath(
            "Clipboard path must not contain interior NUL bytes".to_owned(),
        ));
    }

    let candidate = PathBuf::from(trimmed);
    let abs_path = if candidate.is_absolute()
        || trimmed.starts_with(r"\\")
        || is_windows_drive_path(trimmed)
    {
        strip_verbatim_prefix(&candidate)
    } else {
        let base = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        strip_verbatim_prefix(&base.join(&candidate))
    };

    let cleaned = abs_path.to_string_lossy().trim().to_owned();
    #[cfg(windows)]
    let cleaned = cleaned.replace('/', "\\");

    if cleaned.is_empty() {
        return Err(ClipboardError::EmptyPath);
    }

    Ok(cleaned)
}

#[cfg(not(windows))]
pub fn normalize_clean_clipboard_path(path: &Path) -> Result<String, ClipboardError> {
    let raw = path.to_str().ok_or_else(|| {
        ClipboardError::InvalidPath(
            "This path is not valid UTF-8 and cannot be copied losslessly as text".into(),
        )
    })?;
    if raw.is_empty() {
        return Err(ClipboardError::EmptyPath);
    }
    if raw.contains('\0') {
        return Err(ClipboardError::InvalidPath(
            "Clipboard path must not contain interior NUL bytes".into(),
        ));
    }
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|error| ClipboardError::InvalidPath(error.to_string()))?
            .join(path)
    };
    absolute.to_str().map(str::to_owned).ok_or_else(|| {
        ClipboardError::InvalidPath(
            "The absolute path is not valid UTF-8 and cannot be copied losslessly as text".into(),
        )
    })
}

fn is_windows_drive_path(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
}

/// Builds a validated `ClipboardSnapshot` and `ClipboardReceipt` for the requested `mode` (`QuickSnipClipboard=path|image|both`).
pub fn build_clipboard_snapshot(
    sequence_number: u64,
    mode: QuickSnipClipboardMode,
    text: Option<&str>,
    image: Option<&ColorImage>,
) -> Result<(ClipboardSnapshot, ClipboardReceipt), ClipboardError> {
    let mut snapshot = ClipboardSnapshot {
        file_drop: None,
        sequence_number,
        mode,
        plain_text: None,
        cf_unicodetext_bytes: None,
        cf_dib_bytes: None,
        png_bytes: None,
        has_cf_hdrop: false,
    };

    if mode.includes_text() {
        let raw_text = text.ok_or_else(|| {
            ClipboardError::FormatMismatch(format!(
                "Mode {:?} requires non-empty text/path payload",
                mode
            ))
        })?;
        let trimmed = raw_text.trim();
        if trimmed.is_empty() {
            return Err(ClipboardError::EmptyPath);
        }
        // Literal Unix paths can end in whitespace. Preserve text after the emptiness check.
        #[cfg(not(windows))]
        let trimmed = raw_text;
        snapshot.plain_text = Some(trimmed.to_owned());
        snapshot.cf_unicodetext_bytes = Some(encode_cf_unicodetext(trimmed));
    }

    if mode.includes_image() {
        let img = image.ok_or_else(|| {
            ClipboardError::FormatMismatch(format!("Mode {:?} requires an image payload", mode))
        })?;
        let dib = encode_color_image_to_cf_dib(img)?;
        let png = encode_color_image_to_png(img)
            .map_err(|e| ClipboardError::InvalidDibHeader(format!("PNG encode failed: {e}")))?;
        snapshot.cf_dib_bytes = Some(dib);
        snapshot.png_bytes = Some(png);
    }

    let receipt = verify_clipboard_snapshot_for_mode(&snapshot, mode)?;
    Ok((snapshot, receipt))
}

/// Verifies that a `ClipboardSnapshot` satisfies all format invariants for `expected_mode`.
pub fn verify_clipboard_snapshot_for_mode(
    snapshot: &ClipboardSnapshot,
    expected_mode: QuickSnipClipboardMode,
) -> Result<ClipboardReceipt, ClipboardError> {
    if snapshot.mode != expected_mode {
        return Err(ClipboardError::FormatMismatch(format!(
            "Snapshot mode {:?} does not match expected mode {:?}",
            snapshot.mode, expected_mode
        )));
    }

    if snapshot.has_cf_hdrop || snapshot.file_drop.is_some() {
        return Err(ClipboardError::ForbiddenFormatPresent(
            "CF_HDROP (Format 15) must never be published in plain-text path or clipboard pipeline"
                .to_owned(),
        ));
    }

    let mut copied_plain_text = None;
    let mut utf16le_byte_len = 0;
    let mut dib_header = None;
    let mut png_byte_len = 0;

    match expected_mode {
        QuickSnipClipboardMode::Path => {
            if snapshot.cf_dib_bytes.is_some() || snapshot.png_bytes.is_some() {
                return Err(ClipboardError::ForbiddenFormatPresent(
                    "QuickSnipClipboard=path must not publish CF_DIB or PNG bitmap formats"
                        .to_owned(),
                ));
            }
            let utf16_bytes = snapshot.cf_unicodetext_bytes.as_ref().ok_or_else(|| {
                ClipboardError::FormatMismatch(
                    "QuickSnipClipboard=path missing CF_UNICODETEXT payload".to_owned(),
                )
            })?;
            let decoded = decode_cf_unicodetext(utf16_bytes)?;
            if decoded.trim().is_empty() {
                return Err(ClipboardError::EmptyPath);
            }
            if decoded.starts_with(r"\\?\") {
                return Err(ClipboardError::InvalidPath(
                    "Clipboard path must not contain verbatim \\\\?\\ prefix".to_owned(),
                ));
            }
            if let Some(expected_txt) = &snapshot.plain_text
                && expected_txt != &decoded
            {
                return Err(ClipboardError::FormatMismatch(
                    "Decoded CF_UNICODETEXT does not match plain_text".to_owned(),
                ));
            }
            utf16le_byte_len = utf16_bytes.len();
            copied_plain_text = Some(decoded);
        }
        QuickSnipClipboardMode::Image => {
            if snapshot.cf_unicodetext_bytes.is_some() || snapshot.plain_text.is_some() {
                return Err(ClipboardError::ForbiddenFormatPresent(
                    "QuickSnipClipboard=image must not publish CF_UNICODETEXT text format"
                        .to_owned(),
                ));
            }
            let dib_bytes = snapshot.cf_dib_bytes.as_ref().ok_or_else(|| {
                ClipboardError::FormatMismatch(
                    "QuickSnipClipboard=image missing CF_DIB payload".to_owned(),
                )
            })?;
            dib_header = Some(inspect_cf_dib_header(dib_bytes)?);
            if let Some(png) = &snapshot.png_bytes {
                png_byte_len = png.len();
            }
        }
        QuickSnipClipboardMode::Both => {
            let utf16_bytes = snapshot.cf_unicodetext_bytes.as_ref().ok_or_else(|| {
                ClipboardError::FormatMismatch(
                    "QuickSnipClipboard=both missing CF_UNICODETEXT payload".to_owned(),
                )
            })?;
            let decoded = decode_cf_unicodetext(utf16_bytes)?;
            if decoded.trim().is_empty() {
                return Err(ClipboardError::EmptyPath);
            }
            let dib_bytes = snapshot.cf_dib_bytes.as_ref().ok_or_else(|| {
                ClipboardError::FormatMismatch(
                    "QuickSnipClipboard=both missing CF_DIB payload".to_owned(),
                )
            })?;
            dib_header = Some(inspect_cf_dib_header(dib_bytes)?);
            utf16le_byte_len = utf16_bytes.len();
            copied_plain_text = Some(decoded);
            if let Some(png) = &snapshot.png_bytes {
                png_byte_len = png.len();
            }
        }
    }

    Ok(ClipboardReceipt {
        file_paths: Vec::new(),
        sequence_number: snapshot.sequence_number,
        mode: expected_mode,
        copied_plain_text,
        utf16le_byte_len,
        dib_header,
        png_byte_len,
        has_cf_hdrop: snapshot.has_cf_hdrop,
        non_blocking_dispatched: false,
    })
}

#[cfg(target_os = "windows")]
#[cfg(test)]
mod tests;
