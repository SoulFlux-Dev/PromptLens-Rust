//! Platform clipboard I/O wrappers isolating Win32 FFI transactions.

#[cfg(target_os = "windows")]
use std::sync::Mutex;
#[cfg(target_os = "windows")]
use std::thread;

use egui::ColorImage;

#[cfg(target_os = "windows")]
use super::{
    CF_DIB_ID, CF_HDROP_ID, CF_IMAGE_PNG_MIME_NAME, CF_PNG_FORMAT_NAME, CF_UNICODETEXT_ID,
    CLIPBOARD_RETRY_BACKOFF_MS, MAX_CLIPBOARD_OPEN_RETRIES, decode_cf_dib_to_color_image,
    validate_clipboard_input_size,
};
use super::{ClipboardError, ClipboardSnapshot};
#[cfg(target_os = "windows")]
use crate::smart_png::decode_color_image_from_png;

#[cfg(target_os = "windows")]
static WIN32_CLIPBOARD_LOCK: Mutex<()> = Mutex::new(());

#[cfg(target_os = "windows")]
mod win32_ffi {
    use std::ffi::c_void;

    pub const GMEM_MOVEABLE: u32 = 0x0002;
    pub const GMEM_ZEROINIT: u32 = 0x0040;
    pub const GHND: u32 = GMEM_MOVEABLE | GMEM_ZEROINIT;

    #[link(name = "user32")]
    // SAFETY: Standard Win32 user32 clipboard ABI declarations.
    unsafe extern "system" {
        pub fn OpenClipboard(h_wnd_new_owner: *mut c_void) -> i32;
        pub fn CloseClipboard() -> i32;
        pub fn EmptyClipboard() -> i32;
        pub fn SetClipboardData(u_format: u32, h_mem: *mut c_void) -> *mut c_void;
        pub fn GetClipboardData(u_format: u32) -> *mut c_void;
        pub fn IsClipboardFormatAvailable(format: u32) -> i32;
        pub fn RegisterClipboardFormatW(lpsz_format: *const u16) -> u32;
        pub fn GetDesktopWindow() -> *mut c_void;
    }

    #[link(name = "kernel32")]
    // SAFETY: Standard Win32 kernel32 global heap ABI declarations.
    unsafe extern "system" {
        pub fn GlobalAlloc(u_flags: u32, dw_bytes: usize) -> *mut c_void;
        pub fn GlobalLock(h_mem: *mut c_void) -> *mut c_void;
        pub fn GlobalUnlock(h_mem: *mut c_void) -> i32;
        pub fn GlobalSize(h_mem: *mut c_void) -> usize;
        pub fn GlobalFree(h_mem: *mut c_void) -> *mut c_void;
    }
}

/// Writes a validated `ClipboardSnapshot` to the native Windows clipboard in a single atomic
/// `OpenClipboard` -> `EmptyClipboard` -> `SetClipboardData` -> `CloseClipboard` transaction
/// with bounded non-blocking open attempts.
#[cfg(target_os = "windows")]
pub fn write_win32_clipboard_snapshot(snapshot: &ClipboardSnapshot) -> Result<(), ClipboardError> {
    #[cfg(test)]
    if crate::native_test_io_disabled() {
        return Err(ClipboardError::Win32Error(
            "Native clipboard writes are disabled by the restricted test runner".into(),
        ));
    }
    if let Some(payload) = &snapshot.file_drop {
        snapshot.verify_file_drop(payload.paths.len())?;
    }
    use win32_ffi::*;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, HWND_MESSAGE, WINDOW_EX_STYLE, WINDOW_STYLE,
    };
    use windows::core::w;

    // SAFETY: Caller must hold the open Win32 clipboard lock on the current thread.
    unsafe fn alloc_and_set_clipboard_bytes(
        format_id: u32,
        payload: &[u8],
    ) -> Result<(), ClipboardError> {
        if format_id == 0 || payload.is_empty() {
            return Ok(());
        }
        // SAFETY: Allocates a moveable Win32 global buffer of exact payload length, copies
        // non-overlapping bytes while locked, unlocks before handing off to SetClipboardData,
        // and frees the handle on any failure path.
        unsafe {
            let h_mem = GlobalAlloc(GHND, payload.len());
            if h_mem.is_null() {
                return Err(ClipboardError::Win32Error("GlobalAlloc returned NULL".to_owned()));
            }
            let ptr = GlobalLock(h_mem);
            if ptr.is_null() {
                let _ = GlobalFree(h_mem);
                return Err(ClipboardError::Win32Error("GlobalLock returned NULL".to_owned()));
            }
            std::ptr::copy_nonoverlapping(payload.as_ptr(), ptr.cast::<u8>(), payload.len());
            let _ = GlobalUnlock(h_mem);

            let placed = SetClipboardData(format_id, h_mem);
            if placed.is_null() {
                // OS takes ownership of h_mem ONLY when SetClipboardData succeeds.
                let _ = GlobalFree(h_mem);
                return Err(ClipboardError::Win32Error(format!(
                    "SetClipboardData(format={format_id}) returned NULL"
                )));
            }
            Ok(())
        }
    }

    fn register_format_wide(name: &str) -> u32 {
        let mut wide: Vec<u16> = name.encode_utf16().collect();
        wide.push(0);
        // SAFETY: `wide` is NUL-terminated UTF-16 and lives across the Win32 call.
        unsafe { RegisterClipboardFormatW(wide.as_ptr()) }
    }

    let _guard = WIN32_CLIPBOARD_LOCK.lock().ok();

    // EmptyClipboard requires a non-null owner before SetClipboardData can publish.
    // Own the window on this calling thread, including background worker transactions.
    struct ClipboardOwner(HWND);
    impl Drop for ClipboardOwner {
        fn drop(&mut self) {
            // SAFETY: `self.0` is a message-only HWND created on this thread and destroyed once.
            unsafe {
                let _ = DestroyWindow(self.0);
            }
        }
    }
    // SAFETY: Creates a thread-local message-only STATIC window with valid static UTF-16 literals.
    let owner_window = ClipboardOwner(unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("STATIC"),
            w!("SoulSnip clipboard"),
            WINDOW_STYLE::default(),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            None,
            None,
        )
        .map_err(|error| {
            ClipboardError::Win32Error(format!("Cannot create clipboard owner: {error}"))
        })?
    });

    // Bounded try-open with micro-backoff so transient winit/ClipSVC locks do not drop Cut/Copy writes.
    let mut opened = false;
    // SAFETY: `owner` is a live HWND owned by this thread for the duration of the clipboard transaction.
    unsafe {
        let owner = owner_window.0.0;
        for attempt in 0..MAX_CLIPBOARD_OPEN_RETRIES {
            if OpenClipboard(owner) != 0 {
                opened = true;
                break;
            }
            if attempt + 1 < MAX_CLIPBOARD_OPEN_RETRIES {
                thread::sleep(std::time::Duration::from_millis(CLIPBOARD_RETRY_BACKOFF_MS));
            }
        }
    }

    if !opened {
        return Err(ClipboardError::ClipboardBusy(
            "OpenClipboard failed after bounded non-blocking retries".to_owned(),
        ));
    }

    // SAFETY: The clipboard was opened above on this thread and will be closed before returning.
    let result = unsafe {
        if EmptyClipboard() == 0 {
            Err(ClipboardError::Win32Error("EmptyClipboard failed".to_owned()))
        } else {
            let mut op_res = Ok(());
            if let Some(payload) = &snapshot.file_drop {
                op_res = alloc_and_set_clipboard_bytes(CF_HDROP_ID, &payload.bytes);
            }
            if let Some(utf16_bytes) = &snapshot.cf_unicodetext_bytes {
                op_res = alloc_and_set_clipboard_bytes(CF_UNICODETEXT_ID, utf16_bytes);
            }
            if op_res.is_ok()
                && let Some(dib_bytes) = &snapshot.cf_dib_bytes
            {
                op_res = alloc_and_set_clipboard_bytes(CF_DIB_ID, dib_bytes);
            }
            if op_res.is_ok()
                && let Some(png_bytes) = &snapshot.png_bytes
            {
                let cf_png = register_format_wide(CF_PNG_FORMAT_NAME);
                let cf_mime = register_format_wide(CF_IMAGE_PNG_MIME_NAME);
                op_res = if cf_png == 0 || cf_mime == 0 {
                    Err(ClipboardError::Win32Error("Cannot register PNG clipboard formats".into()))
                } else {
                    alloc_and_set_clipboard_bytes(cf_png, png_bytes)
                        .and_then(|_| alloc_and_set_clipboard_bytes(cf_mime, png_bytes))
                };
            }
            op_res
        }
    };

    // SAFETY: Balances the successful `OpenClipboard` call on this thread.
    unsafe {
        let _ = CloseClipboard();
    }

    result
}

#[cfg(not(target_os = "windows"))]
pub fn write_win32_clipboard_snapshot(snapshot: &ClipboardSnapshot) -> Result<(), ClipboardError> {
    #[cfg(test)]
    if crate::native_test_io_disabled() {
        return Err(ClipboardError::Win32Error(
            "Native clipboard writes are disabled by the restricted test runner".into(),
        ));
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    return crate::portable_clipboard::write_snapshot(snapshot);
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    Err(ClipboardError::Unsupported("No native clipboard adapter for this platform".into()))
}

/// Reads an image (`CF_DIB` Format 8 or registered `PNG` / `image/png`) directly from the native
/// Windows OS clipboard.
#[cfg(target_os = "windows")]
pub fn read_win32_clipboard_image() -> Result<Option<ColorImage>, ClipboardError> {
    #[cfg(test)]
    if crate::native_test_io_disabled() {
        return Err(ClipboardError::Win32Error(
            "Native clipboard reads are disabled by the restricted test runner".into(),
        ));
    }
    use std::ffi::c_void;
    use win32_ffi::*;

    fn register_format_wide(name: &str) -> u32 {
        let mut wide: Vec<u16> = name.encode_utf16().collect();
        wide.push(0);
        // SAFETY: `wide` is NUL-terminated UTF-16 and lives across the Win32 call.
        unsafe { RegisterClipboardFormatW(wide.as_ptr()) }
    }

    // SAFETY: Caller must hold the open Win32 clipboard lock on the current thread.
    unsafe fn read_clipboard_format_bytes(format_id: u32) -> Option<Vec<u8>> {
        if format_id == 0 {
            return None;
        }
        // SAFETY: Verifies format availability, bounds `GlobalSize` against `MAX_CLIPBOARD_INPUT_BYTES`,
        // copies bytes while `GlobalLock` is active, and unlocks before returning.
        unsafe {
            if IsClipboardFormatAvailable(format_id) == 0 {
                return None;
            }
            let h_mem = GetClipboardData(format_id);
            if h_mem.is_null() {
                return None;
            }
            let byte_len = GlobalSize(h_mem);
            if byte_len == 0 || validate_clipboard_input_size(byte_len).is_err() {
                return None;
            }
            let ptr = GlobalLock(h_mem);
            if ptr.is_null() {
                return None;
            }
            let slice = std::slice::from_raw_parts(ptr.cast::<u8>(), byte_len);
            let out = slice.to_vec();
            let _ = GlobalUnlock(h_mem);
            Some(out)
        }
    }

    let _guard = WIN32_CLIPBOARD_LOCK.lock().ok();

    let mut opened = false;
    // SAFETY: `GetDesktopWindow` returns a valid handle or null; `OpenClipboard` accepts both.
    unsafe {
        let owner: *mut c_void = GetDesktopWindow();
        for attempt in 0..MAX_CLIPBOARD_OPEN_RETRIES {
            if OpenClipboard(std::ptr::null_mut()) != 0 || OpenClipboard(owner) != 0 {
                opened = true;
                break;
            }
            if attempt + 1 < MAX_CLIPBOARD_OPEN_RETRIES {
                thread::sleep(std::time::Duration::from_millis(CLIPBOARD_RETRY_BACKOFF_MS));
            }
        }
    }

    if !opened {
        return Err(ClipboardError::ClipboardBusy(
            "OpenClipboard failed after bounded non-blocking retries".to_owned(),
        ));
    }

    // SAFETY: The clipboard was opened above on this thread and will be closed before returning.
    let result = unsafe {
        let mut decoded_img: Option<ColorImage> = None;

        // 1. Check standard CF_DIB (Format 8)
        if let Some(dib_bytes) = read_clipboard_format_bytes(CF_DIB_ID)
            && let Ok(img) = decode_cf_dib_to_color_image(&dib_bytes)
        {
            decoded_img = Some(img);
        }

        // 2. Fall back to registered "PNG" or "image/png" clipboard formats
        if decoded_img.is_none() {
            let cf_png = register_format_wide(CF_PNG_FORMAT_NAME);
            if let Some(png_bytes) = read_clipboard_format_bytes(cf_png)
                && let Ok(img) = decode_color_image_from_png(&png_bytes)
            {
                decoded_img = Some(img);
            }
        }
        if decoded_img.is_none() {
            let cf_mime = register_format_wide(CF_IMAGE_PNG_MIME_NAME);
            if let Some(png_bytes) = read_clipboard_format_bytes(cf_mime)
                && let Ok(img) = decode_color_image_from_png(&png_bytes)
            {
                decoded_img = Some(img);
            }
        }

        Ok(decoded_img)
    };

    // SAFETY: Balances the successful `OpenClipboard` call on this thread.
    unsafe {
        let _ = CloseClipboard();
    }

    result
}

#[cfg(not(target_os = "windows"))]
pub fn read_win32_clipboard_image() -> Result<Option<ColorImage>, ClipboardError> {
    #[cfg(test)]
    if crate::native_test_io_disabled() {
        return Err(ClipboardError::Win32Error(
            "Native clipboard reads are disabled by the restricted test runner".into(),
        ));
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    return crate::portable_clipboard::read_image();
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    Err(ClipboardError::Unsupported("No native clipboard adapter for this platform".into()))
}
