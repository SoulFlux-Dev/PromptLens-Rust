//! Native open, save, and image decoding dialogs across Windows, Linux, and macOS.

use std::path::{Path, PathBuf};

/// Native Save As adapter. The application supplies a separate headless selection seam.
#[cfg(windows)]
pub fn choose_png_save_path(suggested: &Path) -> Result<Option<PathBuf>, String> {
    #[cfg(test)]
    if crate::native_test_io_disabled() {
        return Err("Native dialogs are disabled by the restricted test runner".into());
    }
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows::Win32::{
        System::Com::*,
        UI::Shell::{Common::COMDLG_FILTERSPEC, *},
    };
    use windows::core::{PCWSTR, w};

    // SAFETY: Initializes STA COM for the modal Win32 Save As dialog and uninitializes on drop.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED)
            .ok()
            .map_err(|e| format!("Cannot open Save As: {e}"))?;
        struct ComGuard;
        impl Drop for ComGuard {
            fn drop(&mut self) {
                // SAFETY: Balances the successful `CoInitializeEx` call on this thread.
                unsafe {
                    CoUninitialize();
                }
            }
        }
        let _guard = ComGuard;
        let dialog: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| e.to_string())?;
        dialog
            .SetOptions(
                dialog.GetOptions().map_err(|e| e.to_string())?
                    | FOS_FORCEFILESYSTEM
                    | FOS_PATHMUSTEXIST
                    | FOS_OVERWRITEPROMPT,
            )
            .map_err(|e| e.to_string())?;
        dialog.SetTitle(w!("Save Smart PNG")).map_err(|e| e.to_string())?;
        let filters =
            [COMDLG_FILTERSPEC { pszName: w!("PNG Images (*.png)"), pszSpec: w!("*.png") }];
        dialog.SetFileTypes(&filters).map_err(|e| e.to_string())?;
        dialog.SetDefaultExtension(w!("png")).map_err(|e| e.to_string())?;
        let name = suggested.file_name().unwrap_or_else(|| std::ffi::OsStr::new("capture.png"));
        let wide_name: Vec<u16> = name.encode_wide().chain(Some(0)).collect();
        dialog.SetFileName(PCWSTR(wide_name.as_ptr())).map_err(|e| e.to_string())?;
        if let Some(parent) = suggested.parent().filter(|p| p.is_dir()) {
            let wide_parent: Vec<u16> = parent.as_os_str().encode_wide().chain(Some(0)).collect();
            let folder: IShellItem =
                SHCreateItemFromParsingName(PCWSTR(wide_parent.as_ptr()), None)
                    .map_err(|e| e.to_string())?;
            dialog.SetFolder(&folder).map_err(|e| e.to_string())?;
        }
        let owner = crate::capture::Win32StudioWindowController::find_main_studio_hwnd();
        if let Err(error) = dialog.Show(owner) {
            if error.code().0 as u32 == 0x800704c7 {
                return Ok(None);
            }
            return Err(error.to_string());
        }
        let path = dialog
            .GetResult()
            .and_then(|item| item.GetDisplayName(SIGDN_FILESYSPATH))
            .map_err(|e| e.to_string())?;
        let mut len = 0;
        while *path.0.add(len) != 0 {
            len += 1;
        }
        let result =
            PathBuf::from(std::ffi::OsString::from_wide(std::slice::from_raw_parts(path.0, len)));
        CoTaskMemFree(Some(path.0 as *const _));
        Ok(Some(result))
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn choose_png_save_path(suggested: &Path) -> Result<Option<PathBuf>, String> {
    #[cfg(test)]
    if crate::native_test_io_disabled() {
        return Err("Native dialogs are disabled by the restricted test runner".into());
    }
    let name = suggested.file_name().unwrap_or_else(|| std::ffi::OsStr::new("capture.png"));
    let mut dialog = rfd::FileDialog::new()
        .set_title("Save Smart PNG")
        .add_filter("PNG image", &["png"])
        .set_file_name(name.to_string_lossy());
    if let Some(parent) = suggested.parent().filter(|path| path.is_dir()) {
        dialog = dialog.set_directory(parent);
    }
    // rfd returns None for cancellation and backend failure, so no save success is
    // reported until the application actually writes the returned path.
    Ok(dialog.save_file())
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub fn choose_png_save_path(_suggested: &Path) -> Result<Option<PathBuf>, String> {
    Err("Native Save As is unavailable on this platform.".into())
}

/// Native Open Image / Soul Snip Document dialog on Windows (`IFileOpenDialog`).
#[cfg(windows)]
pub fn choose_image_open_path(initial_dir: Option<&Path>) -> Result<Option<PathBuf>, String> {
    #[cfg(test)]
    if crate::native_test_io_disabled() {
        return Err("Native dialogs are disabled by the restricted test runner".into());
    }
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows::Win32::{
        System::Com::*,
        UI::Shell::{Common::COMDLG_FILTERSPEC, *},
    };
    use windows::core::{PCWSTR, w};

    // SAFETY: Initializes STA COM for the modal Win32 Open dialog and uninitializes on drop.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED)
            .ok()
            .map_err(|e| format!("Cannot open file dialog: {e}"))?;
        struct ComGuard;
        impl Drop for ComGuard {
            fn drop(&mut self) {
                // SAFETY: Balances the successful `CoInitializeEx` call on this thread.
                unsafe {
                    CoUninitialize();
                }
            }
        }
        let _guard = ComGuard;
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| e.to_string())?;
        dialog
            .SetOptions(
                dialog.GetOptions().map_err(|e| e.to_string())?
                    | FOS_FORCEFILESYSTEM
                    | FOS_PATHMUSTEXIST
                    | FOS_FILEMUSTEXIST,
            )
            .map_err(|e| e.to_string())?;
        dialog.SetTitle(w!("Open Image or Soul Snip Document")).map_err(|e| e.to_string())?;
        let filters = [
            COMDLG_FILTERSPEC {
                pszName: w!("Images and Soul Snip Documents"),
                pszSpec: w!("*.png;*.jpg;*.jpeg;*.webp;*.bmp;*.gif;*.tif;*.tiff;*.md"),
            },
            COMDLG_FILTERSPEC { pszName: w!("PNG Images (*.png)"), pszSpec: w!("*.png") },
            COMDLG_FILTERSPEC { pszName: w!("Soul Snip Markdown (*.md)"), pszSpec: w!("*.md") },
            COMDLG_FILTERSPEC { pszName: w!("All Files (*.*)"), pszSpec: w!("*.*") },
        ];
        dialog.SetFileTypes(&filters).map_err(|e| e.to_string())?;
        if let Some(dir) = initial_dir.filter(|p| p.is_dir()) {
            let wide_dir: Vec<u16> = dir.as_os_str().encode_wide().chain(Some(0)).collect();
            if let Ok(folder) =
                SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(wide_dir.as_ptr()), None)
            {
                let _ = dialog.SetDefaultFolder(&folder);
            }
        }
        let owner = crate::capture::Win32StudioWindowController::find_main_studio_hwnd();
        if let Err(error) = dialog.Show(owner) {
            if error.code().0 as u32 == 0x800704c7 {
                return Ok(None);
            }
            return Err(error.to_string());
        }
        let path = dialog
            .GetResult()
            .and_then(|item| item.GetDisplayName(SIGDN_FILESYSPATH))
            .map_err(|e| e.to_string())?;
        let mut len = 0;
        while *path.0.add(len) != 0 {
            len += 1;
        }
        let result =
            PathBuf::from(std::ffi::OsString::from_wide(std::slice::from_raw_parts(path.0, len)));
        CoTaskMemFree(Some(path.0 as *const _));
        Ok(Some(result))
    }
}

/// Decodes common Windows raster formats (`.jpg`, `.jpeg`, `.webp`, `.bmp`, `.gif`, `.tif`, `.tiff`)
/// into RGBA8 `egui::ColorImage` via Windows Imaging Component (WIC) with bounded pixel caps.
#[cfg(windows)]
pub(crate) fn decode_wic_raster_image(bytes: &[u8]) -> Result<egui::ColorImage, String> {
    use windows::Win32::{Graphics::Imaging::*, System::Com::*};

    if bytes.is_empty() || bytes.len() > crate::smart_png::MAX_PNG_INPUT_BYTES {
        return Err("Image file exceeds supported size bounds.".into());
    }

    // SAFETY: Initializes STA COM for WIC image decoding and uninitializes only if this call succeeded.
    unsafe {
        let com_init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let should_uninit = com_init.is_ok();
        struct ComGuard(bool);
        impl Drop for ComGuard {
            fn drop(&mut self) {
                if self.0 {
                    // SAFETY: Balances the successful `CoInitializeEx` call on this thread.
                    unsafe {
                        CoUninitialize();
                    }
                }
            }
        }
        let _guard = ComGuard(should_uninit);

        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| format!("WIC imaging factory unavailable: {e}"))?;
        let stream =
            factory.CreateStream().map_err(|e| format!("Failed to create image stream: {e}"))?;
        stream
            .InitializeFromMemory(bytes)
            .map_err(|e| format!("Failed to initialize image stream: {e}"))?;
        let decoder = factory
            .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
            .map_err(|e| format!("Unsupported or corrupted image file: {e}"))?;
        let frame =
            decoder.GetFrame(0).map_err(|e| format!("Failed to decode image frame: {e}"))?;
        let mut width = 0u32;
        let mut height = 0u32;
        frame
            .GetSize(&mut width, &mut height)
            .map_err(|e| format!("Failed to inspect image dimensions: {e}"))?;

        let w = width as usize;
        let h = height as usize;
        if w == 0
            || h == 0
            || w > crate::smart_png::MAX_IMAGE_SIDE
            || h > crate::smart_png::MAX_IMAGE_SIDE
        {
            return Err(format!("Image dimensions {w}x{h} are outside supported bounds."));
        }
        let total_pixels =
            w.checked_mul(h).ok_or_else(|| "Image pixel count overflow.".to_owned())?;
        if total_pixels > crate::smart_png::MAX_IMAGE_PIXELS {
            return Err("Image exceeds maximum supported pixel budget.".into());
        }
        let stride = width.checked_mul(4).ok_or_else(|| "Image row stride overflow.".to_owned())?;
        let total_bytes =
            total_pixels.checked_mul(4).ok_or_else(|| "Image buffer size overflow.".to_owned())?;

        let converter = factory
            .CreateFormatConverter()
            .map_err(|e| format!("Failed to create pixel converter: {e}"))?;
        converter
            .Initialize(
                &frame,
                &GUID_WICPixelFormat32bppRGBA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .map_err(|e| format!("Failed to convert image to RGBA8: {e}"))?;

        let mut rgba = vec![0u8; total_bytes];
        converter
            .CopyPixels(std::ptr::null(), stride, &mut rgba)
            .map_err(|e| format!("Failed to read decoded pixels: {e}"))?;

        Ok(egui::ColorImage::from_rgba_unmultiplied([w, h], &rgba))
    }
}

/// Portable alpha import entry point. Decoding and managed-file validation remain
/// owned by the existing document import pipeline after the user selects a path.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn choose_image_open_path(initial_dir: Option<&Path>) -> Result<Option<PathBuf>, String> {
    #[cfg(test)]
    if crate::native_test_io_disabled() {
        return Err("Native dialogs are disabled by the restricted test runner".into());
    }
    let mut dialog = rfd::FileDialog::new()
        .set_title("Open PNG or Soul Snip Markdown")
        .add_filter("PNG and Soul Snip Markdown", &["png", "md"]);
    if let Some(dir) = initial_dir.filter(|path| path.is_dir()) {
        dialog = dialog.set_directory(dir);
    }
    Ok(dialog.pick_file())
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub fn choose_image_open_path(_initial_dir: Option<&Path>) -> Result<Option<PathBuf>, String> {
    Err("Native Open is unavailable on this platform.".into())
}
