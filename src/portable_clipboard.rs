//! Best-effort Linux/macOS alpha clipboard adapter. Native testing is still required.
use std::borrow::Cow;
use std::sync::Mutex;

use egui::ColorImage;

use crate::clipboard::{
    ClipboardError, ClipboardSnapshot, MAX_CLIPBOARD_INPUT_BYTES, PortableClipboardPayload,
    portable_clipboard_payload,
};

// Linux serves clipboard selections from the owning process. Keep the arboard connection
// alive across individual jobs and pipeline instances, including synchronous UI copies.
struct ClipboardOwner {
    clipboard: Option<arboard::Clipboard>,
    shutting_down: bool,
}

static CLIPBOARD: Mutex<ClipboardOwner> =
    Mutex::new(ClipboardOwner { clipboard: None, shutting_down: false });

pub(crate) fn shutdown() {
    #[cfg(test)]
    if crate::native_test_io_disabled() {
        return;
    }
    if let Ok(mut owner) = CLIPBOARD.lock() {
        owner.shutting_down = true;
        owner.clipboard.take();
    }
}

fn with_clipboard<T>(
    operation: impl FnOnce(&mut arboard::Clipboard) -> Result<T, ClipboardError>,
) -> Result<T, ClipboardError> {
    #[cfg(test)]
    if crate::native_test_io_disabled() {
        return Err(ClipboardError::NativeError(
            "Native clipboard access is disabled by the restricted test runner".into(),
        ));
    }
    let mut owner = CLIPBOARD
        .lock()
        .map_err(|_| ClipboardError::NativeError("Clipboard owner lock is poisoned".into()))?;
    if owner.shutting_down {
        return Err(ClipboardError::NativeError("Soul Snip is shutting down".into()));
    }
    // A failed initialization stays retryable, for example after a display reconnect.
    if owner.clipboard.is_none() {
        owner.clipboard = Some(arboard::Clipboard::new().map_err(native_error)?);
    }
    operation(
        owner
            .clipboard
            .as_mut()
            .ok_or_else(|| ClipboardError::NativeError("Clipboard owner is unavailable".into()))?,
    )
}

fn native_error(error: arboard::Error) -> ClipboardError {
    ClipboardError::NativeError(error.to_string())
}

pub(crate) fn write_snapshot(snapshot: &ClipboardSnapshot) -> Result<(), ClipboardError> {
    // Unsupported multi-format requests fail before acquiring or modifying the clipboard.
    let payload = portable_clipboard_payload(snapshot)?;
    match payload {
        PortableClipboardPayload::Text(text) => {
            with_clipboard(|clipboard| clipboard.set_text(text).map_err(native_error))
        }
        PortableClipboardPayload::Files(paths) => {
            // arboard can skip paths it cannot canonicalize. Preflight every required attachment
            // and verify the native list so a partial list never produces a success receipt.
            let files = paths
                .iter()
                .map(|path| {
                    let file = path
                        .canonicalize()
                        .map_err(|error| ClipboardError::InvalidPath(error.to_string()))?;
                    if !file.is_file() {
                        return Err(ClipboardError::InvalidPath(
                            "A clipboard attachment is missing. Export again.".into(),
                        ));
                    }
                    Ok(file)
                })
                .collect::<Result<Vec<_>, ClipboardError>>()?;
            with_clipboard(|clipboard| {
                clipboard.set().file_list(&files).map_err(native_error)?;
                let published = clipboard.get().file_list().map_err(native_error)?;
                let published = published
                    .iter()
                    .map(|path| {
                        path.canonicalize()
                            .map_err(|error| ClipboardError::InvalidPath(error.to_string()))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                if published != files {
                    return Err(ClipboardError::FormatMismatch(
                        "The native clipboard did not retain every required file attachment".into(),
                    ));
                }
                Ok(())
            })
        }
        PortableClipboardPayload::Image => {
            let image = snapshot
                .png_bytes
                .as_deref()
                .ok_or_else(|| ClipboardError::FormatMismatch("Missing encoded image".into()))?;
            let image = crate::smart_png::decode_color_image_from_png(image)
                .map_err(|error| ClipboardError::FormatMismatch(error.to_string()))?;
            let rgba: Vec<u8> =
                image.pixels.iter().flat_map(|pixel| pixel.to_srgba_unmultiplied()).collect();
            with_clipboard(|clipboard| {
                clipboard
                    .set_image(arboard::ImageData {
                        width: image.size[0],
                        height: image.size[1],
                        bytes: Cow::Owned(rgba),
                    })
                    .map_err(native_error)
            })
        }
    }
}

pub(crate) fn read_image() -> Result<Option<ColorImage>, ClipboardError> {
    with_clipboard(|clipboard| {
        let image = match clipboard.get_image() {
            Ok(image) => image,
            Err(arboard::Error::ContentNotAvailable) => return Ok(None),
            Err(error) => return Err(native_error(error)),
        };
        let pixels = crate::smart_png::validate_image_dimensions(image.width, image.height)
            .map_err(|error| ClipboardError::FormatMismatch(error.to_string()))?;
        let byte_len = pixels.checked_mul(4).ok_or_else(|| {
            ClipboardError::FormatMismatch("Clipboard image size overflow".into())
        })?;
        if byte_len > MAX_CLIPBOARD_INPUT_BYTES || image.bytes.len() != byte_len {
            return Err(ClipboardError::FormatMismatch(
                "Invalid or oversized native clipboard image".into(),
            ));
        }
        Ok(Some(ColorImage::from_rgba_unmultiplied(
            [image.width, image.height],
            image.bytes.as_ref(),
        )))
    })
}
