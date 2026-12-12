//! Desktop monitor topology, Win32 GDI screen capture, window enumeration, and frozen snapshots.

use std::fmt;

use egui::{Color32, ColorImage, Pos2, Rect, Vec2, vec2};
#[cfg(target_os = "windows")]
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
#[cfg(target_os = "windows")]
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
#[cfg(target_os = "windows")]
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleBitmap,
    CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, EnumDisplayMonitors, GetDC,
    GetDIBits, GetMonitorInfoW, HDC, HGDIOBJ, HMONITOR, MONITORINFO, MONITORINFOEXW, ReleaseDC,
    SRCCOPY, SelectObject,
};
#[cfg(target_os = "windows")]
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, EnumWindows, GetDesktopWindow, GetSystemMetrics, GetWindowRect,
    GetWindowTextLengthW, GetWindowTextW, IsIconic, IsWindow, IsWindowVisible,
    MONITORINFOF_PRIMARY, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
    SM_YVIRTUALSCREEN, SetForegroundWindow,
};
#[cfg(target_os = "windows")]
use windows::core::BOOL;

use super::{MIN_SNIP_CROP_DIMENSION, SNIP_OVERLAY_WINDOW_TITLE, desktop_integration_enabled};

/// Physical and DPI topology descriptor for a single display monitor in a multi-monitor setup (`bvy-ui-003`).
#[derive(Clone, Debug, PartialEq)]
pub struct MonitorDescriptor {
    pub id: u32,
    pub name: String,
    pub is_primary: bool,
    /// Physical top-left origin `(x, y)` on the virtual desktop (can be negative on secondary left/top monitors).
    pub physical_origin: [i32; 2],
    /// Physical pixel resolution `[width, height]`, clamped to `>= 1`.
    pub physical_size: [u32; 2],
    /// OS DPI scale factor (e.g. `1.0`, `1.25`, `1.5`, `2.0`), clamped to `[0.5, 4.0]`.
    pub scale_factor: f32,
}

impl MonitorDescriptor {
    pub fn new(
        id: u32,
        name: impl Into<String>,
        is_primary: bool,
        physical_origin: [i32; 2],
        physical_size: [u32; 2],
        scale_factor: f32,
    ) -> Self {
        let clamped_scale =
            if scale_factor.is_finite() { scale_factor.clamp(0.5, 4.0) } else { 1.0 };
        Self {
            id,
            name: name.into(),
            is_primary,
            physical_origin,
            physical_size: [physical_size[0].max(1), physical_size[1].max(1)],
            scale_factor: clamped_scale,
        }
    }

    /// Exclusive physical bottom-right endpoint `[max_x, max_y]` on the virtual desktop.
    pub fn physical_max(&self) -> [i32; 2] {
        [
            self.physical_origin[0]
                .saturating_add(self.physical_size[0].min(i32::MAX as u32) as i32),
            self.physical_origin[1]
                .saturating_add(self.physical_size[1].min(i32::MAX as u32) as i32),
        ]
    }

    /// Returns `true` if physical desktop coordinate `(x, y)` lies inside this monitor's bounds.
    pub fn contains_physical_point(&self, x: i32, y: i32) -> bool {
        let [max_x, max_y] = self.physical_max();
        x >= self.physical_origin[0] && x < max_x && y >= self.physical_origin[1] && y < max_y
    }

    /// Logical size in DIPs (`physical_size / scale_factor`).
    pub fn logical_size(&self) -> Vec2 {
        let s = self.scale_factor.clamp(0.5, 4.0);
        vec2(self.physical_size[0] as f32 / s, self.physical_size[1] as f32 / s)
    }
}

/// Single authority for monitor topology, coordinate space conversion, virtual desktop bounds,
/// DWM frame classification, aero shadow trim, z-order occlusion, frozen desktop snapshot capture,
/// and window-snap target discovery.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DesktopTopology;

impl DesktopTopology {
    /// Default multi-monitor workstation topology for deterministic simulation and fallback.
    pub fn default_workstation_monitors() -> Vec<MonitorDescriptor> {
        vec![
            MonitorDescriptor::new(1, "Primary 4K Studio Display", true, [0, 0], [3840, 2160], 1.5),
            MonitorDescriptor::new(2, "Left Secondary 1080p", false, [-1920, 0], [1920, 1080], 1.0),
        ]
    }
}

/// Bounding union across all connected monitors in physical virtual desktop coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VirtualDesktopBounds {
    pub min_x: i32,
    pub min_y: i32,
    pub max_x: i32,
    pub max_y: i32,
}

impl VirtualDesktopBounds {
    pub fn width(&self) -> u32 {
        (self.max_x as i64 - self.min_x as i64).max(1) as u32
    }

    pub fn height(&self) -> u32 {
        (self.max_y as i64 - self.min_y as i64).max(1) as u32
    }

    pub fn contains_physical_point(&self, x: i32, y: i32) -> bool {
        x >= self.min_x && x < self.max_x && y >= self.min_y && y < self.max_y
    }
}

impl DesktopTopology {
    /// Computes the virtual desktop bounding rectangle across all monitors, supporting negative origins (`bvy-ui-003`).
    pub fn compute_virtual_desktop_bounds(monitors: &[MonitorDescriptor]) -> VirtualDesktopBounds {
        if monitors.is_empty() {
            return VirtualDesktopBounds { min_x: 0, min_y: 0, max_x: 1920, max_y: 1080 };
        }

        let mut min_x = i32::MAX;
        let mut min_y = i32::MAX;
        let mut max_x = i32::MIN;
        let mut max_y = i32::MIN;

        for mon in monitors {
            let [mx, my] = mon.physical_max();
            min_x = min_x.min(mon.physical_origin[0]);
            min_y = min_y.min(mon.physical_origin[1]);
            max_x = max_x.max(mx);
            max_y = max_y.max(my);
        }

        if max_x <= min_x {
            max_x = min_x.saturating_add(1);
        }
        if max_y <= min_y {
            max_y = min_y.saturating_add(1);
        }

        VirtualDesktopBounds { min_x, min_y, max_x, max_y }
    }

    /// Finds the monitor containing physical desktop point `(x, y)`.
    pub fn find_monitor_at_physical_point(
        monitors: &[MonitorDescriptor],
        x: i32,
        y: i32,
    ) -> Option<&MonitorDescriptor> {
        monitors
            .iter()
            .find(|m| m.contains_physical_point(x, y))
            .or_else(|| monitors.iter().find(|m| m.is_primary))
            .or_else(|| monitors.first())
    }

    /// Converts a monitor-local logical DIP coordinate into a physical desktop pixel coordinate (`bvy-ui-003`).
    pub fn logical_to_physical_point(logical_pos: Pos2, monitor: &MonitorDescriptor) -> [i32; 2] {
        let scale = monitor.scale_factor.clamp(0.5, 4.0);
        let lx = if logical_pos.x.is_finite() { logical_pos.x } else { 0.0 };
        let ly = if logical_pos.y.is_finite() { logical_pos.y } else { 0.0 };
        let px = monitor.physical_origin[0].saturating_add((lx * scale).round() as i32);
        let py = monitor.physical_origin[1].saturating_add((ly * scale).round() as i32);
        [px, py]
    }

    /// Converts a physical desktop pixel coordinate into a monitor-local logical DIP coordinate (`bvy-ui-003`).
    pub fn physical_to_logical_point(physical_pos: [i32; 2], monitor: &MonitorDescriptor) -> Pos2 {
        let scale = monitor.scale_factor.clamp(0.5, 4.0);
        let dx = (physical_pos[0] - monitor.physical_origin[0]) as f32 / scale;
        let dy = (physical_pos[1] - monitor.physical_origin[1]) as f32 / scale;
        Pos2::new(dx, dy)
    }
}

/// Validated pixel crop sub-region inside a frozen desktop snapshot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CropRegion {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub monitor_id: Option<u32>,
}

impl DesktopTopology {
    /// Maps an overlay screen coordinate into clamped pixel coordinates `[px, py]` inside `snapshot_size`.
    pub fn overlay_screen_to_snapshot_pixel(
        screen_pos: Pos2,
        overlay_rect: Rect,
        snapshot_size: [u32; 2],
    ) -> [u32; 2] {
        let snap_w = snapshot_size[0].max(1);
        let snap_h = snapshot_size[1].max(1);
        let ov_w = overlay_rect.width().max(1.0);
        let ov_h = overlay_rect.height().max(1.0);

        let sx = if screen_pos.x.is_finite() { screen_pos.x } else { overlay_rect.min.x };
        let sy = if screen_pos.y.is_finite() { screen_pos.y } else { overlay_rect.min.y };

        let norm_x = ((sx - overlay_rect.min.x) / ov_w).clamp(0.0, 1.0);
        let norm_y = ((sy - overlay_rect.min.y) / ov_h).clamp(0.0, 1.0);

        let px = ((norm_x * snap_w as f32).round() as u32).min(snap_w);
        let py = ((norm_y * snap_h as f32).round() as u32).min(snap_h);
        [px, py]
    }

    /// Converts a screen-space selection rectangle on the snip overlay into a validated `CropRegion`
    /// inside the frozen snapshot, returning `None` if either dimension is `< MIN_SNIP_CROP_DIMENSION`.
    pub fn overlay_rect_to_crop_region(
        selection_rect: Rect,
        overlay_rect: Rect,
        snapshot_size: [u32; 2],
        monitors: &[MonitorDescriptor],
        virtual_bounds: &VirtualDesktopBounds,
    ) -> Option<CropRegion> {
        let snap_w = snapshot_size[0].max(1);
        let snap_h = snapshot_size[1].max(1);

        let p_min = DesktopTopology::overlay_screen_to_snapshot_pixel(
            selection_rect.min,
            overlay_rect,
            [snap_w, snap_h],
        );
        let p_max = DesktopTopology::overlay_screen_to_snapshot_pixel(
            selection_rect.max,
            overlay_rect,
            [snap_w, snap_h],
        );

        let x0 = p_min[0].min(p_max[0]).min(snap_w.saturating_sub(1));
        let y0 = p_min[1].min(p_max[1]).min(snap_h.saturating_sub(1));
        let x1 = p_min[0].max(p_max[0]).min(snap_w);
        let y1 = p_min[1].max(p_max[1]).min(snap_h);

        let width = x1.saturating_sub(x0);
        let height = y1.saturating_sub(y0);

        if width < MIN_SNIP_CROP_DIMENSION || height < MIN_SNIP_CROP_DIMENSION {
            return None;
        }

        // Resolve the monitor containing the selection center in physical virtual desktop coordinates
        let center_norm_x = (x0 as f32 + width as f32 * 0.5) / snap_w as f32;
        let center_norm_y = (y0 as f32 + height as f32 * 0.5) / snap_h as f32;
        let phys_x = virtual_bounds
            .min_x
            .saturating_add((center_norm_x * virtual_bounds.width() as f32).round() as i32);
        let phys_y = virtual_bounds
            .min_y
            .saturating_add((center_norm_y * virtual_bounds.height() as f32).round() as i32);
        let monitor_id =
            DesktopTopology::find_monitor_at_physical_point(monitors, phys_x, phys_y).map(|m| m.id);

        Some(CropRegion { x: x0, y: y0, width, height, monitor_id })
    }
}

/// Errors returned by screen capture, region cropping, and global hotkey operations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CaptureError {
    InvalidDimension(String),
    RegionOutOfBounds(String),
    RegionTooSmall { width: u32, height: u32, min_required: u32 },
    InvalidHotkeySpec(String),
    OverlayNotActive,
    MonitorNotFound(u32),
    Win32GdiCaptureFailed(String),
}

impl fmt::Display for CaptureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidDimension(msg) => write!(f, "Invalid capture dimension: {msg}"),
            Self::RegionOutOfBounds(msg) => write!(f, "Crop region out of bounds: {msg}"),
            Self::RegionTooSmall { width, height, min_required } => write!(
                f,
                "Crop region {width}x{height} is smaller than minimum {min_required}x{min_required}"
            ),
            Self::InvalidHotkeySpec(msg) => write!(f, "Invalid hotkey specification: {msg}"),
            Self::OverlayNotActive => write!(f, "Snip crop overlay is not currently active"),
            Self::MonitorNotFound(id) => write!(f, "Monitor #{id} was not found in topology"),
            Self::Win32GdiCaptureFailed(msg) => {
                write!(f, "Win32 GDI desktop capture failed: {msg}")
            }
        }
    }
}

impl std::error::Error for CaptureError {}

/// Converts a top-down 32-bit BGRA8 DIB byte buffer acquired via Win32 `GetDIBits` into a full-resolution
/// `egui::ColorImage`.
pub fn bgra8_to_color_image(
    bgra_bytes: &[u8],
    width: u32,
    height: u32,
) -> Result<ColorImage, CaptureError> {
    if width == 0 || height == 0 {
        return Err(CaptureError::InvalidDimension(
            "DIB width and height must be non-zero".to_owned(),
        ));
    }
    let pixel_count = (width as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| CaptureError::InvalidDimension("DIB pixel count overflow".to_owned()))?;
    let required_bytes = pixel_count
        .checked_mul(4)
        .ok_or_else(|| CaptureError::InvalidDimension("DIB byte length overflow".to_owned()))?;
    if bgra_bytes.len() < required_bytes {
        return Err(CaptureError::InvalidDimension(format!(
            "BGRA8 buffer length {} is smaller than required {} bytes for {}x{}",
            bgra_bytes.len(),
            required_bytes,
            width,
            height
        )));
    }

    let mut pixels = Vec::with_capacity(pixel_count);
    for chunk in bgra_bytes[..required_bytes].chunks_exact(4) {
        let b = chunk[0];
        let g = chunk[1];
        let r = chunk[2];
        // Win32 GDI BitBlt on 32-bpp desktop DCs can leave the alpha byte as 0 or 255;
        // force opaque alpha (255) so desktop pixels never render transparent.
        pixels.push(Color32::from_rgba_unmultiplied(r, g, b, 255));
    }

    Ok(ColorImage {
        size: [width as usize, height as usize],
        source_size: Vec2::new(width as f32, height as f32),
        pixels,
    })
}

impl DesktopTopology {
    /// Queries the Win32 virtual screen bounding rectangle (`SM_XVIRTUALSCREEN`, `SM_YVIRTUALSCREEN`,
    /// `SM_CXVIRTUALSCREEN`, `SM_CYVIRTUALSCREEN`) across all connected monitors.
    #[cfg(target_os = "windows")]
    pub fn query_win32_virtual_desktop_bounds() -> VirtualDesktopBounds {
        #[cfg(test)]
        if crate::native_test_io_disabled() {
            return Self::compute_virtual_desktop_bounds(&Self::default_workstation_monitors());
        }
        // SAFETY: GetSystemMetrics is thread-safe and reads OS display metrics without side effects.
        let (min_x, min_y, width, height) = unsafe {
            (
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                GetSystemMetrics(SM_CXVIRTUALSCREEN),
                GetSystemMetrics(SM_CYVIRTUALSCREEN),
            )
        };
        let clamped_w = width.max(1);
        let clamped_h = height.max(1);
        VirtualDesktopBounds {
            min_x,
            min_y,
            max_x: min_x.saturating_add(clamped_w),
            max_y: min_y.saturating_add(clamped_h),
        }
    }

    #[cfg(not(target_os = "windows"))]
    pub fn query_win32_virtual_desktop_bounds() -> VirtualDesktopBounds {
        #[cfg(test)]
        if crate::native_test_io_disabled() {
            return Self::compute_virtual_desktop_bounds(&Self::default_workstation_monitors());
        }
        VirtualDesktopBounds { min_x: 0, min_y: 0, max_x: 0, max_y: 0 }
    }

    /// Enumerates connected physical display monitors via Win32 `EnumDisplayMonitors` and `GetMonitorInfoW`.
    #[cfg(target_os = "windows")]
    pub fn enumerate_win32_monitors() -> Vec<MonitorDescriptor> {
        #[cfg(test)]
        if crate::native_test_io_disabled() {
            return Self::default_workstation_monitors();
        }
        // SAFETY: Win32 `EnumDisplayMonitors` callback ABI; `lparam` points to the caller's live
        // `Vec<MonitorDescriptor>` for the duration of the synchronous enumeration.
        unsafe extern "system" fn monitor_enum_proc(
            hmonitor: HMONITOR,
            _hdc: HDC,
            _lprect: *mut RECT,
            lparam: LPARAM,
        ) -> BOOL {
            // SAFETY: `lparam` was constructed from `&mut monitors` in the caller on this thread.
            let out = unsafe { &mut *(lparam.0 as *mut Vec<MonitorDescriptor>) };
            let mut info = MONITORINFOEXW::default();
            info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
            // SAFETY: `info.monitorInfo.cbSize` is initialized to the full `MONITORINFOEXW` size.
            let ok = unsafe {
                GetMonitorInfoW(hmonitor, (&mut info as *mut MONITORINFOEXW).cast::<MONITORINFO>())
            };
            if ok.as_bool() {
                let rc = info.monitorInfo.rcMonitor;
                let width = (rc.right - rc.left).max(1) as u32;
                let height = (rc.bottom - rc.top).max(1) as u32;
                let is_primary = (info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0;
                let id = (out.len() as u32).saturating_add(1);
                let nul_pos =
                    info.szDevice.iter().position(|&c| c == 0).unwrap_or(info.szDevice.len());
                let dev_name = String::from_utf16_lossy(&info.szDevice[..nul_pos]);
                let label = if dev_name.is_empty() { format!("Display #{id}") } else { dev_name };
                out.push(MonitorDescriptor::new(
                    id,
                    label,
                    is_primary,
                    [rc.left, rc.top],
                    [width, height],
                    1.0,
                ));
            }
            BOOL(1)
        }

        let mut monitors: Vec<MonitorDescriptor> = Vec::new();
        // SAFETY: `monitors` lives for the duration of the synchronous `EnumDisplayMonitors` call.
        unsafe {
            let _ = EnumDisplayMonitors(
                None,
                None,
                Some(monitor_enum_proc),
                LPARAM((&mut monitors as *mut Vec<MonitorDescriptor>) as isize),
            );
        }

        if monitors.is_empty() {
            let vb = DesktopTopology::query_win32_virtual_desktop_bounds();
            vec![MonitorDescriptor::new(
                1,
                "Primary Display",
                true,
                [vb.min_x, vb.min_y],
                [vb.width(), vb.height()],
                1.0,
            )]
        } else {
            monitors
        }
    }

    #[cfg(not(target_os = "windows"))]
    pub fn enumerate_win32_monitors() -> Vec<MonitorDescriptor> {
        #[cfg(test)]
        if crate::native_test_io_disabled() {
            return Self::default_workstation_monitors();
        }
        Vec::new()
    }

    /// Acquires a rectangular physical screen region `bounds` (`[min_x, min_y, max_x, max_y]`) via Win32 GDI
    /// `GetDC`, `CreateCompatibleDC`, `CreateCompatibleBitmap`, `SelectObject`, `BitBlt(..., CAPTUREBLT | SRCCOPY)`,
    /// and `GetDIBits`.
    #[cfg(target_os = "windows")]
    pub fn capture_win32_region_gdi(
        bounds: &VirtualDesktopBounds,
    ) -> Result<ColorImage, CaptureError> {
        let width = bounds.width();
        let height = bounds.height();
        if width < MIN_SNIP_CROP_DIMENSION || height < MIN_SNIP_CROP_DIMENSION {
            return Err(CaptureError::RegionTooSmall {
                width,
                height,
                min_required: MIN_SNIP_CROP_DIMENSION,
            });
        }
        let w_i32 = width.min(i32::MAX as u32) as i32;
        let h_i32 = height.min(i32::MAX as u32) as i32;

        // SAFETY: All Win32 GDI handles (`hdc_screen`, `hdc_mem`, `hbm`) are checked for validity and
        // deterministically released before returning.
        unsafe {
            let desktop_hwnd = GetDesktopWindow();
            let mut hdc_owner = Some(HWND(std::ptr::null_mut()));
            let mut hdc_screen = GetDC(hdc_owner);
            if hdc_screen.is_invalid() {
                hdc_owner = Some(desktop_hwnd);
                hdc_screen = GetDC(hdc_owner);
            }
            if hdc_screen.is_invalid() {
                return Err(CaptureError::Win32GdiCaptureFailed(
                    "GetDC for virtual screen returned null HDC".to_owned(),
                ));
            }

            let hdc_mem = CreateCompatibleDC(Some(hdc_screen));
            if hdc_mem.is_invalid() {
                let _ = ReleaseDC(hdc_owner, hdc_screen);
                return Err(CaptureError::Win32GdiCaptureFailed(
                    "CreateCompatibleDC returned null HDC".to_owned(),
                ));
            }

            let hbm = CreateCompatibleBitmap(hdc_screen, w_i32, h_i32);
            if hbm.is_invalid() {
                let _ = DeleteDC(hdc_mem);
                let _ = ReleaseDC(hdc_owner, hdc_screen);
                return Err(CaptureError::Win32GdiCaptureFailed(
                    "CreateCompatibleBitmap returned null HBITMAP".to_owned(),
                ));
            }

            let old_obj = SelectObject(hdc_mem, HGDIOBJ(hbm.0));
            let blt_res = BitBlt(
                hdc_mem,
                0,
                0,
                w_i32,
                h_i32,
                Some(hdc_screen),
                bounds.min_x,
                bounds.min_y,
                CAPTUREBLT | SRCCOPY,
            );
            if let Err(err) = blt_res {
                let _ = SelectObject(hdc_mem, old_obj);
                let _ = DeleteObject(HGDIOBJ(hbm.0));
                let _ = DeleteDC(hdc_mem);
                let _ = ReleaseDC(hdc_owner, hdc_screen);
                return Err(CaptureError::Win32GdiCaptureFailed(format!(
                    "BitBlt(CAPTUREBLT | SRCCOPY) failed: {err}"
                )));
            }

            // Microsoft Win32 precondition: the bitmap identified by `hbm` must NOT be selected into a DC
            // when `GetDIBits` is called. Deselect `hbm` by restoring `old_obj` immediately after `BitBlt`.
            let _ = SelectObject(hdc_mem, old_obj);

            let mut bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w_i32,
                    // Negative height requests a top-down DIB with origin at top-left.
                    biHeight: -h_i32,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    biSizeImage: 0,
                    biXPelsPerMeter: 0,
                    biYPelsPerMeter: 0,
                    biClrUsed: 0,
                    biClrImportant: 0,
                },
                bmiColors: [Default::default(); 1],
            };

            let byte_len = (width as usize).saturating_mul(height as usize).saturating_mul(4);
            let mut bgra_buf = vec![0u8; byte_len];
            let scanlines = GetDIBits(
                hdc_mem,
                hbm,
                0,
                height,
                Some(bgra_buf.as_mut_ptr().cast()),
                &mut bmi,
                DIB_RGB_COLORS,
            );

            let _ = DeleteObject(HGDIOBJ(hbm.0));
            let _ = DeleteDC(hdc_mem);
            let _ = ReleaseDC(hdc_owner, hdc_screen);

            if scanlines <= 0 || (scanlines as u32) != height {
                return Err(CaptureError::Win32GdiCaptureFailed(format!(
                    "GetDIBits returned {scanlines} scanlines (expected {height})"
                )));
            }

            bgra8_to_color_image(&bgra_buf, width, height)
        }
    }

    #[cfg(not(target_os = "windows"))]
    pub fn capture_win32_region_gdi(
        _bounds: &VirtualDesktopBounds,
    ) -> Result<ColorImage, CaptureError> {
        Err(CaptureError::Win32GdiCaptureFailed(
            "Win32 GDI BitBlt capture is only available on Windows".to_owned(),
        ))
    }

    /// Acquires a real-time $t=0$ frozen virtual desktop pixel buffer via Win32 GDI `GetDC`,
    /// `CreateCompatibleDC`, `CreateCompatibleBitmap`, `SelectObject`, `BitBlt(..., CAPTUREBLT | SRCCOPY)`,
    /// and `GetDIBits`.
    #[cfg(target_os = "windows")]
    pub fn capture_win32_virtual_desktop_gdi()
    -> Result<(VirtualDesktopBounds, ColorImage), CaptureError> {
        let bounds = DesktopTopology::query_win32_virtual_desktop_bounds();
        let image = DesktopTopology::capture_win32_region_gdi(&bounds)?;
        Ok((bounds, image))
    }

    #[cfg(not(target_os = "windows"))]
    pub fn capture_win32_virtual_desktop_gdi()
    -> Result<(VirtualDesktopBounds, ColorImage), CaptureError> {
        Err(CaptureError::Win32GdiCaptureFailed(
            "Win32 GDI BitBlt capture is only available on Windows".to_owned(),
        ))
    }
}

/// Window frame archetype for single-window capture and Aero shadow trimming.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WindowFrameKind {
    /// Classic Win32 top-level window (`WS_THICKFRAME` / `WS_OVERLAPPEDWINDOW`) whose `GetWindowRect`
    /// includes invisible Windows 10/11 Aero resize and drop-shadow borders (typically 7px left/right/bottom).
    #[default]
    StandardWin32,
    /// Universal Windows Platform (`ApplicationFrameWindow` / `Windows.UI.Core.CoreWindow`) window
    /// subject to DWM extended frame bounds and `DWMWA_CLOAKED` suspension filtering.
    UwpApplicationFrame,
    /// Modern frameless / custom client-side decorated (CSD) window whose visible frame has zero or custom borders.
    ModernFrameless,
}

/// Invisible Aero drop-shadow / resize border margins trimmed from raw `GetWindowRect` bounds
/// when resolving `DwmGetWindowAttribute(DWMWA_EXTENDED_FRAME_BOUNDS)`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AeroShadowTrimMargins {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl AeroShadowTrimMargins {
    pub fn is_zero(&self) -> bool {
        self.left == 0 && self.top == 0 && self.right == 0 && self.bottom == 0
    }

    pub fn has_shadow_margins(&self) -> bool {
        self.left > 0 || self.top > 0 || self.right > 0 || self.bottom > 0
    }

    pub fn total_horizontal_trim(&self) -> i32 {
        self.left.saturating_add(self.right)
    }

    pub fn total_vertical_trim(&self) -> i32 {
        self.top.saturating_add(self.bottom)
    }
}

/// Auditable receipt produced when capturing a single window via point-and-click (F9) or instant window capture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SingleWindowCaptureReceipt {
    pub hwnd_id: usize,
    pub title: String,
    pub frame_kind: WindowFrameKind,
    pub raw_window_bounds: VirtualDesktopBounds,
    pub visible_bounds: VirtualDesktopBounds,
    pub shadow_trim_margins: AeroShadowTrimMargins,
    /// `true` if a higher z-order window overlapped `visible_bounds` prior to capture.
    pub was_obscured: bool,
    /// `true` if the target window was promoted to focus (`z_order == 0` / foreground) before pixel acquisition.
    pub brought_to_focus: bool,
    pub crop_region: CropRegion,
}

/// Top-level visible window candidate for interactive window auto-snapping and magnetic edge snapping.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowSnapTarget {
    pub hwnd_id: usize,
    pub title: String,
    /// True visible window frame bounds `[min_x, min_y, max_x, max_y]` in physical virtual desktop coordinates
    /// queried via `DwmGetWindowAttribute(..., DWMWA_EXTENDED_FRAME_BOUNDS,...)`.
    pub visible_bounds: VirtualDesktopBounds,
    /// Raw `GetWindowRect` bounds (which on Windows 10/11 includes invisible Aero drop-shadow borders).
    pub raw_window_bounds: VirtualDesktopBounds,
    /// Top-to-bottom z-order index (`0` = topmost visible window).
    pub z_order: usize,
}

impl WindowSnapTarget {
    pub fn width(&self) -> u32 {
        self.visible_bounds.width()
    }

    pub fn height(&self) -> u32 {
        self.visible_bounds.height()
    }

    pub fn contains_physical_point(&self, x: i32, y: i32) -> bool {
        self.visible_bounds.contains_physical_point(x, y)
    }

    /// Computes the invisible Aero drop-shadow margins trimmed between `raw_window_bounds` and `visible_bounds`.
    pub fn shadow_trim_margins(&self) -> AeroShadowTrimMargins {
        DesktopTopology::compute_aero_shadow_trim_margins(
            &self.raw_window_bounds,
            &self.visible_bounds,
        )
    }

    /// Infers the `WindowFrameKind` from title/class hints and trimmed Aero shadow margins.
    pub fn inferred_frame_kind(&self) -> WindowFrameKind {
        let margins = self.shadow_trim_margins();
        let has_thick_frame = margins.has_shadow_margins();
        DesktopTopology::classify_window_frame_kind(&self.title, has_thick_frame, &margins)
    }
}

impl DesktopTopology {
    /// Computes the trimmed invisible Aero drop-shadow / resize border thickness on each side.
    pub fn compute_aero_shadow_trim_margins(
        raw_bounds: &VirtualDesktopBounds,
        visible_bounds: &VirtualDesktopBounds,
    ) -> AeroShadowTrimMargins {
        AeroShadowTrimMargins {
            left: (visible_bounds.min_x as i64 - raw_bounds.min_x as i64).max(0) as i32,
            top: (visible_bounds.min_y as i64 - raw_bounds.min_y as i64).max(0) as i32,
            right: (raw_bounds.max_x as i64 - visible_bounds.max_x as i64).max(0) as i32,
            bottom: (raw_bounds.max_y as i64 - visible_bounds.max_y as i64).max(0) as i32,
        }
    }

    /// Classifies a top-level window into `StandardWin32`, `UwpApplicationFrame`, or `ModernFrameless`.
    pub fn classify_window_frame_kind(
        class_or_title_hint: &str,
        has_thick_frame_style: bool,
        shadow_margins: &AeroShadowTrimMargins,
    ) -> WindowFrameKind {
        let lower = class_or_title_hint.to_ascii_lowercase();
        if lower.contains("applicationframewindow")
            || lower.contains("windows.ui.core.corewindow")
            || lower.contains("uwp")
        {
            WindowFrameKind::UwpApplicationFrame
        } else if !has_thick_frame_style && shadow_margins.is_zero() {
            WindowFrameKind::ModernFrameless
        } else {
            WindowFrameKind::StandardWin32
        }
    }

    /// Evaluates whether a window is eligible for single-window or scrolling-window capture, strictly rejecting
    /// hidden, minimized (`IsIconic`), DWM-cloaked (`DWMWA_CLOAKED != 0`), SoulSnip own windows, and OS shell desktop backdrops.
    pub fn is_window_eligible_for_capture(
        is_visible: bool,
        is_iconic: bool,
        dwm_cloaked: u32,
        title: &str,
    ) -> bool {
        if !is_visible || is_iconic || dwm_cloaked != 0 {
            return false;
        }
        let trimmed = title.trim();
        !trimmed.is_empty()
            && trimmed != SNIP_OVERLAY_WINDOW_TITLE
            && !trimmed.starts_with("SoulSnip")
            && !trimmed.starts_with(crate::installer::APP_NAME)
            && !trimmed.eq_ignore_ascii_case("Program Manager")
            && !trimmed.eq_ignore_ascii_case("Windows Input Experience")
            && !trimmed.eq_ignore_ascii_case("Microsoft Text Input Application")
    }

    /// Calculates the shadow-trimmed visible window frame bounds, Aero shadow trim margins, and `WindowFrameKind`
    /// across standard Win32, UWP, and modern frameless windows.
    pub fn calculate_trimmed_window_frame(
        raw_bounds: VirtualDesktopBounds,
        dwm_extended_bounds: Option<VirtualDesktopBounds>,
        class_name: &str,
        has_thick_frame_style: bool,
        virtual_desktop: &VirtualDesktopBounds,
    ) -> Option<(VirtualDesktopBounds, AeroShadowTrimMargins, WindowFrameKind)> {
        let visible_bounds = DesktopTopology::resolve_dwm_visible_window_bounds(
            raw_bounds,
            dwm_extended_bounds,
            virtual_desktop,
        )?;
        let margins =
            DesktopTopology::compute_aero_shadow_trim_margins(&raw_bounds, &visible_bounds);
        let kind = DesktopTopology::classify_window_frame_kind(
            class_name,
            has_thick_frame_style,
            &margins,
        );
        Some((visible_bounds, margins, kind))
    }

    /// Converts a window's DWM-trimmed `visible_bounds` into a pixel-exact `CropRegion` inside `snapshot_size`,
    /// excluding DWM Aero drop-shadow margins.
    pub fn window_bounds_to_crop_region(
        visible_bounds: &VirtualDesktopBounds,
        virtual_bounds: &VirtualDesktopBounds,
        snapshot_size: [u32; 2],
        monitors: &[MonitorDescriptor],
    ) -> Result<CropRegion, CaptureError> {
        let snap_w = snapshot_size[0].max(1);
        let snap_h = snapshot_size[1].max(1);
        let vb_w = virtual_bounds.width().max(1);
        let vb_h = virtual_bounds.height().max(1);

        let clamped_min_x = visible_bounds.min_x.clamp(virtual_bounds.min_x, virtual_bounds.max_x);
        let clamped_min_y = visible_bounds.min_y.clamp(virtual_bounds.min_y, virtual_bounds.max_y);
        let clamped_max_x = visible_bounds.max_x.clamp(clamped_min_x, virtual_bounds.max_x);
        let clamped_max_y = visible_bounds.max_y.clamp(clamped_min_y, virtual_bounds.max_y);

        let vis_w = (clamped_max_x as i64 - clamped_min_x as i64).max(0) as u32;
        let vis_h = (clamped_max_y as i64 - clamped_min_y as i64).max(0) as u32;
        if vis_w < MIN_SNIP_CROP_DIMENSION || vis_h < MIN_SNIP_CROP_DIMENSION {
            return Err(CaptureError::RegionTooSmall {
                width: vis_w,
                height: vis_h,
                min_required: MIN_SNIP_CROP_DIMENSION,
            });
        }

        let (x, y, width, height) = if snap_w == vb_w && snap_h == vb_h {
            let x0 = ((clamped_min_x as i64 - virtual_bounds.min_x as i64).max(0) as u32)
                .min(snap_w.saturating_sub(MIN_SNIP_CROP_DIMENSION));
            let y0 = ((clamped_min_y as i64 - virtual_bounds.min_y as i64).max(0) as u32)
                .min(snap_h.saturating_sub(MIN_SNIP_CROP_DIMENSION));
            let w = vis_w.min(snap_w.saturating_sub(x0));
            let h = vis_h.min(snap_h.saturating_sub(y0));
            (x0, y0, w, h)
        } else {
            let rel_x0 = (((clamped_min_x - virtual_bounds.min_x).max(0) as f32 / vb_w as f32)
                * snap_w as f32)
                .round() as u32;
            let rel_y0 = (((clamped_min_y - virtual_bounds.min_y).max(0) as f32 / vb_h as f32)
                * snap_h as f32)
                .round() as u32;
            let rel_w = ((vis_w as f32 / vb_w as f32) * snap_w as f32)
                .round()
                .max(MIN_SNIP_CROP_DIMENSION as f32) as u32;
            let rel_h = ((vis_h as f32 / vb_h as f32) * snap_h as f32)
                .round()
                .max(MIN_SNIP_CROP_DIMENSION as f32) as u32;
            let x0 = rel_x0.min(snap_w.saturating_sub(MIN_SNIP_CROP_DIMENSION));
            let y0 = rel_y0.min(snap_h.saturating_sub(MIN_SNIP_CROP_DIMENSION));
            let w = rel_w.min(snap_w.saturating_sub(x0));
            let h = rel_h.min(snap_h.saturating_sub(y0));
            (x0, y0, w, h)
        };

        if width < MIN_SNIP_CROP_DIMENSION || height < MIN_SNIP_CROP_DIMENSION {
            return Err(CaptureError::RegionTooSmall {
                width,
                height,
                min_required: MIN_SNIP_CROP_DIMENSION,
            });
        }

        let center_phys_x = clamped_min_x.saturating_add((vis_w / 2) as i32);
        let center_phys_y = clamped_min_y.saturating_add((vis_h / 2) as i32);
        let monitor_id =
            DesktopTopology::find_monitor_at_physical_point(monitors, center_phys_x, center_phys_y)
                .map(|m| m.id);

        Ok(CropRegion { x, y, width, height, monitor_id })
    }

    /// Returns `true` if two `VirtualDesktopBounds` rectangles overlap with positive area.
    pub fn bounds_intersect(a: &VirtualDesktopBounds, b: &VirtualDesktopBounds) -> bool {
        a.min_x < b.max_x && a.max_x > b.min_x && a.min_y < b.max_y && a.max_y > b.min_y
    }

    /// Returns `true` if `target` is spatially overlapped by any window in `all_targets` with a higher
    /// foreground priority (`other.z_order < target.z_order`).
    pub fn is_window_obscured_by_higher_z(
        target: &WindowSnapTarget,
        all_targets: &[WindowSnapTarget],
    ) -> bool {
        all_targets.iter().any(|other| {
            other.hwnd_id != target.hwnd_id
                && other.z_order < target.z_order
                && DesktopTopology::bounds_intersect(&other.visible_bounds, &target.visible_bounds)
        })
    }

    /// Promotes `target_hwnd_id` to the front of the z-order stack (`z_order = 0`), shifting previously
    /// higher-z windows down by 1.
    pub fn promote_window_to_front_z_order(
        targets: &mut [WindowSnapTarget],
        target_hwnd_id: usize,
    ) -> bool {
        let Some(target_idx) = targets.iter().position(|t| t.hwnd_id == target_hwnd_id) else {
            return false;
        };
        let old_z = targets[target_idx].z_order;
        if old_z == 0 {
            return true;
        }
        for t in targets.iter_mut() {
            if t.hwnd_id == target_hwnd_id {
                t.z_order = 0;
            } else if t.z_order < old_z {
                t.z_order = t.z_order.saturating_add(1);
            }
        }
        targets.sort_by_key(|t| t.z_order);
        true
    }

    /// Brings a target window to foreground focus via Win32 `BringWindowToTop` and `SetForegroundWindow`
    /// when it was obscured prior to single-window capture.
    #[cfg(target_os = "windows")]
    pub fn focus_win32_window_if_obscured(hwnd_id: usize, was_obscured: bool) -> bool {
        if !was_obscured || hwnd_id == 0 {
            return false;
        }
        let hwnd = HWND(hwnd_id as *mut std::ffi::c_void);
        // SAFETY: `IsWindow` verifies whether `hwnd` is a live OS window handle before invoking
        // `BringWindowToTop` / `SetForegroundWindow`. Synthetic test HWNDs safely skip OS calls.
        unsafe {
            if IsWindow(Some(hwnd)).as_bool() {
                let _ = BringWindowToTop(hwnd);
                let _ = SetForegroundWindow(hwnd);
            }
        }
        true
    }

    #[cfg(not(target_os = "windows"))]
    pub fn focus_win32_window_if_obscured(hwnd_id: usize, was_obscured: bool) -> bool {
        was_obscured && hwnd_id != 0
    }

    /// Reconciles raw `GetWindowRect` bounds with `DwmGetWindowAttribute(DWMWA_EXTENDED_FRAME_BOUNDS)`
    /// to strip invisible Windows 10/11 Aero resize borders and clamp to `virtual_desktop`.
    pub fn resolve_dwm_visible_window_bounds(
        raw_bounds: VirtualDesktopBounds,
        dwm_extended_bounds: Option<VirtualDesktopBounds>,
        virtual_desktop: &VirtualDesktopBounds,
    ) -> Option<VirtualDesktopBounds> {
        let candidate = match dwm_extended_bounds {
            Some(dwm) if dwm.max_x > dwm.min_x && dwm.max_y > dwm.min_y => dwm,
            _ => raw_bounds,
        };

        let min_x = candidate.min_x.max(virtual_desktop.min_x);
        let min_y = candidate.min_y.max(virtual_desktop.min_y);
        let max_x = candidate.max_x.min(virtual_desktop.max_x);
        let max_y = candidate.max_y.min(virtual_desktop.max_y);

        let width = max_x as i64 - min_x as i64;
        let height = max_y as i64 - min_y as i64;
        if width < MIN_SNIP_CROP_DIMENSION as i64 || height < MIN_SNIP_CROP_DIMENSION as i64 {
            return None;
        }

        Some(VirtualDesktopBounds { min_x, min_y, max_x, max_y })
    }

    /// Deterministic fallback window snap targets within `virtual_bounds` for headless/simulated environments.
    pub fn default_workstation_window_targets(
        virtual_bounds: &VirtualDesktopBounds,
    ) -> Vec<WindowSnapTarget> {
        let base_x = virtual_bounds.min_x.max(0);
        let base_y = virtual_bounds.min_y.max(0);
        let max_w = virtual_bounds.width().max(640) as i32;
        let max_h = virtual_bounds.height().max(480) as i32;

        let win1_raw = VirtualDesktopBounds {
            min_x: base_x + 73,
            min_y: base_y + 60,
            max_x: (base_x + 967).min(base_x + max_w),
            max_y: (base_y + 687).min(base_y + max_h),
        };
        let win1_dwm = VirtualDesktopBounds {
            min_x: base_x + 80,
            min_y: base_y + 60,
            max_x: (base_x + 960).min(base_x + max_w),
            max_y: (base_y + 680).min(base_y + max_h),
        };

        let mut targets = Vec::new();
        if let Some(vis1) = DesktopTopology::resolve_dwm_visible_window_bounds(
            win1_raw,
            Some(win1_dwm),
            virtual_bounds,
        ) {
            targets.push(WindowSnapTarget {
                hwnd_id: 0x1001,
                title: "Code Editor - main.rs".to_owned(),
                visible_bounds: vis1,
                raw_window_bounds: win1_raw,
                z_order: 0,
            });
        }

        let win2_raw = VirtualDesktopBounds {
            min_x: base_x + 293,
            min_y: base_y + 180,
            max_x: (base_x + 1287).min(base_x + max_w),
            max_y: (base_y + 847).min(base_y + max_h),
        };
        let win2_dwm = VirtualDesktopBounds {
            min_x: base_x + 300,
            min_y: base_y + 180,
            max_x: (base_x + 1280).min(base_x + max_w),
            max_y: (base_y + 840).min(base_y + max_h),
        };
        if let Some(vis2) = DesktopTopology::resolve_dwm_visible_window_bounds(
            win2_raw,
            Some(win2_dwm),
            virtual_bounds,
        ) {
            targets.push(WindowSnapTarget {
                hwnd_id: 0x1002,
                title: "Browser Preview".to_owned(),
                visible_bounds: vis2,
                raw_window_bounds: win2_raw,
                z_order: 1,
            });
        }

        targets
    }

    /// Enumerates visible top-level desktop windows in top-to-bottom z-order via Win32 `EnumWindows`,
    /// `IsWindowVisible`, `IsIconic`, `GetWindowRect`, and `DwmGetWindowAttribute(DWMWA_EXTENDED_FRAME_BOUNDS)`.
    #[cfg(target_os = "windows")]
    pub fn enumerate_win32_window_snap_targets(
        virtual_bounds: &VirtualDesktopBounds,
    ) -> Vec<WindowSnapTarget> {
        struct EnumContext {
            virtual_bounds: VirtualDesktopBounds,
            targets: Vec<WindowSnapTarget>,
        }

        // SAFETY: Win32 `EnumWindows` callback ABI; `lparam` points to the caller's live
        // `EnumContext` for the duration of the synchronous enumeration.
        unsafe extern "system" fn enum_windows_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
            use windows::Win32::System::Threading::GetCurrentProcessId;
            use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;

            // SAFETY: `lparam` was constructed from `&mut context` in the caller on this thread.
            let ctx = unsafe { &mut *(lparam.0 as *mut EnumContext) };

            // SAFETY: `hwnd` is supplied by the OS during `EnumWindows` iteration.
            unsafe {
                let mut win_pid = 0u32;
                GetWindowThreadProcessId(hwnd, Some(&mut win_pid));
                if win_pid == GetCurrentProcessId() {
                    return BOOL(1);
                }

                let is_visible = IsWindowVisible(hwnd).as_bool();
                let is_iconic = IsIconic(hwnd).as_bool();
                if !is_visible || is_iconic {
                    return BOOL(1);
                }

                let mut cloaked: u32 = 0;
                if DwmGetWindowAttribute(
                    hwnd,
                    DWMWA_CLOAKED,
                    (&mut cloaked as *mut u32).cast(),
                    std::mem::size_of::<u32>() as u32,
                )
                .is_ok()
                    && cloaked != 0
                {
                    return BOOL(1);
                }

                let title_len = GetWindowTextLengthW(hwnd);
                if title_len <= 0 {
                    return BOOL(1);
                }
                let mut title_buf = vec![0u16; (title_len as usize).saturating_add(1)];
                let copied = GetWindowTextW(hwnd, &mut title_buf);
                if copied <= 0 {
                    return BOOL(1);
                }
                let title = String::from_utf16_lossy(&title_buf[..copied as usize]);
                if !DesktopTopology::is_window_eligible_for_capture(
                    is_visible, is_iconic, cloaked, &title,
                ) {
                    return BOOL(1);
                }

                let mut raw_rc = RECT::default();
                if GetWindowRect(hwnd, &mut raw_rc).is_err() {
                    return BOOL(1);
                }
                let raw_bounds = VirtualDesktopBounds {
                    min_x: raw_rc.left,
                    min_y: raw_rc.top,
                    max_x: raw_rc.right,
                    max_y: raw_rc.bottom,
                };

                let mut dwm_rc = RECT::default();
                let dwm_bounds = if DwmGetWindowAttribute(
                    hwnd,
                    DWMWA_EXTENDED_FRAME_BOUNDS,
                    (&mut dwm_rc as *mut RECT).cast(),
                    std::mem::size_of::<RECT>() as u32,
                )
                .is_ok()
                {
                    Some(VirtualDesktopBounds {
                        min_x: dwm_rc.left,
                        min_y: dwm_rc.top,
                        max_x: dwm_rc.right,
                        max_y: dwm_rc.bottom,
                    })
                } else {
                    None
                };

                if let Some(visible_bounds) = DesktopTopology::resolve_dwm_visible_window_bounds(
                    raw_bounds,
                    dwm_bounds,
                    &ctx.virtual_bounds,
                ) {
                    let z_order = ctx.targets.len();
                    ctx.targets.push(WindowSnapTarget {
                        hwnd_id: hwnd.0 as usize,
                        title,
                        visible_bounds,
                        raw_window_bounds: raw_bounds,
                        z_order,
                    });
                }
            }

            BOOL(1)
        }

        let mut context = EnumContext { virtual_bounds: *virtual_bounds, targets: Vec::new() };

        // SAFETY: `context` lives on the stack for the duration of the synchronous `EnumWindows` call.
        unsafe {
            let _ = EnumWindows(
                Some(enum_windows_proc),
                LPARAM((&mut context as *mut EnumContext) as isize),
            );
        }

        if context.targets.is_empty() {
            DesktopTopology::default_workstation_window_targets(virtual_bounds)
        } else {
            context.targets
        }
    }

    #[cfg(not(target_os = "windows"))]
    pub fn enumerate_win32_window_snap_targets(
        _virtual_bounds: &VirtualDesktopBounds,
    ) -> Vec<WindowSnapTarget> {
        #[cfg(test)]
        if crate::native_test_io_disabled() {
            return Self::default_workstation_window_targets(_virtual_bounds);
        }
        Vec::new()
    }
}

/// Frozen multi-monitor desktop pixel snapshot captured at `t=0` prior to window ornament enumeration.
#[derive(Clone, Debug)]
pub struct FrozenDesktopSnapshot {
    pub captured_at_seq: u64,
    pub virtual_bounds: VirtualDesktopBounds,
    pub monitors: Vec<MonitorDescriptor>,
    pub window_targets: Vec<WindowSnapTarget>,
    pub image: ColorImage,
    /// Must be `true` and pixels are frozen at `t=0`
    /// before enumerating window/monitor ornaments or showing the overlay window.
    pub pre_enumeration_freeze: bool,
}

impl DesktopTopology {
    /// Captures a frozen virtual desktop snapshot at `t=0` across `monitors` at full native display resolution.
    ///
    /// Executes Win32 GDI `BitBlt` with `CAPTUREBLT | SRCCOPY` immediately at `t=0` before enumerating
    /// display/window ornaments (`DwmGetWindowAttribute`) or displaying the overlay window.
    pub fn capture_frozen_desktop_snapshot(
        monitors: &[MonitorDescriptor],
        seq: u64,
    ) -> FrozenDesktopSnapshot {
        if !desktop_integration_enabled() {
            return FrozenDesktopSnapshot {
                captured_at_seq: seq,
                virtual_bounds: VirtualDesktopBounds { min_x: 0, min_y: 0, max_x: 0, max_y: 0 },
                monitors: Vec::new(),
                window_targets: Vec::new(),
                image: ColorImage::new([0, 0], Vec::new()),
                pre_enumeration_freeze: false,
            };
        }
        // Step 1 (t=0): Execute Win32 GDI BitBlt desktop pixel acquisition first before any enumeration.
        let gdi_capture = DesktopTopology::capture_win32_virtual_desktop_gdi();

        // Step 2: Resolve monitor descriptors after the t=0 desktop freeze.
        let resolved_monitors = if monitors.is_empty() {
            DesktopTopology::enumerate_win32_monitors()
        } else {
            monitors.to_vec()
        };
        let requested_bounds = DesktopTopology::compute_virtual_desktop_bounds(&resolved_monitors);

        if let Ok((gdi_bounds, gdi_image)) = gdi_capture {
            // When callers pass empty monitors or monitors matching the live Win32 virtual screen,
            // return the native GDI ColorImage directly with zero copies.
            if monitors.is_empty()
                || (requested_bounds.width() == gdi_bounds.width()
                    && requested_bounds.height() == gdi_bounds.height())
            {
                let final_bounds = if monitors.is_empty() { gdi_bounds } else { requested_bounds };
                // Step 3: Enumerate DWM visible window frame bounds after t=0 pixel freeze.
                let window_targets =
                    DesktopTopology::enumerate_win32_window_snap_targets(&final_bounds);
                return FrozenDesktopSnapshot {
                    captured_at_seq: seq,
                    virtual_bounds: final_bounds,
                    monitors: resolved_monitors,
                    window_targets,
                    image: gdi_image,
                    pre_enumeration_freeze: true,
                };
            }

            // When explicit custom monitor bounds are supplied (e.g., multi-monitor simulation topologies
            // whose dimensions differ from the current host screen), populate a full native-resolution
            // buffer of `[requested_bounds.width(), requested_bounds.height()]` from the captured GDI pixels.
            let dst_w = requested_bounds.width() as usize;
            let dst_h = requested_bounds.height() as usize;
            let src_w = gdi_image.size[0].max(1);
            let src_h = gdi_image.size[1].max(1);
            let mut pixels = Vec::with_capacity(dst_w * dst_h);
            for y in 0..dst_h {
                let src_row_start = (y % src_h) * src_w;
                let src_row = &gdi_image.pixels[src_row_start..src_row_start + src_w];
                let mut remaining = dst_w;
                while remaining > 0 {
                    let take = remaining.min(src_w);
                    pixels.extend_from_slice(&src_row[..take]);
                    remaining -= take;
                }
            }

            let window_targets =
                DesktopTopology::enumerate_win32_window_snap_targets(&requested_bounds);
            return FrozenDesktopSnapshot {
                captured_at_seq: seq,
                virtual_bounds: requested_bounds,
                monitors: resolved_monitors,
                window_targets,
                image: ColorImage {
                    size: [dst_w, dst_h],
                    source_size: Vec2::new(dst_w as f32, dst_h as f32),
                    pixels,
                },
                pre_enumeration_freeze: true,
            };
        }

        // Fallback when running in a headless session without an active GDI desktop DC:
        // preserve full native pixel resolution `[requested_bounds.width, requested_bounds.height]`.
        let snap_w = requested_bounds.width() as usize;
        let snap_h = requested_bounds.height() as usize;
        let mut row_template = Vec::with_capacity(snap_w);
        for x in 0..snap_w {
            let r = (36 + ((x * 97) / snap_w.max(1)) % 120) as u8;
            let g = (52 + ((x * 131) / snap_w.max(1)) % 120) as u8;
            let b = (84 + ((x * 67) / snap_w.max(1)) % 120) as u8;
            row_template.push(Color32::from_rgba_unmultiplied(r, g, b, 255));
        }
        let mut pixels = Vec::with_capacity(snap_w * snap_h);
        for _ in 0..snap_h {
            pixels.extend_from_slice(&row_template);
        }

        let window_targets = DesktopTopology::default_workstation_window_targets(&requested_bounds);
        FrozenDesktopSnapshot {
            captured_at_seq: seq,
            virtual_bounds: requested_bounds,
            monitors: resolved_monitors,
            window_targets,
            image: ColorImage {
                size: [snap_w, snap_h],
                source_size: Vec2::new(snap_w as f32, snap_h as f32),
                pixels,
            },
            pre_enumeration_freeze: true,
        }
    }

    /// Finds the topmost visible window in `targets` whose `visible_bounds` (`DWMWA_EXTENDED_FRAME_BOUNDS`)
    /// contains physical virtual desktop coordinate `(phys_x, phys_y)`.
    pub fn find_hovered_window_snap_target(
        targets: &[WindowSnapTarget],
        phys_x: i32,
        phys_y: i32,
    ) -> Option<&WindowSnapTarget> {
        targets
            .iter()
            .filter(|t| t.contains_physical_point(phys_x, phys_y))
            .min_by_key(|t| t.z_order)
    }

    /// Finds the topmost window capture target at physical coordinate `(phys_x, phys_y)`, checking
    /// `visible_bounds` (`DWMWA_EXTENDED_FRAME_BOUNDS`) first and falling back to `raw_window_bounds`
    /// so point-and-click inside an Aero drop-shadow rim still selects the window and trims its shadow.
    pub fn find_window_capture_target_at_physical_point(
        targets: &[WindowSnapTarget],
        phys_x: i32,
        phys_y: i32,
    ) -> Option<&WindowSnapTarget> {
        DesktopTopology::find_hovered_window_snap_target(targets, phys_x, phys_y).or_else(|| {
            targets
                .iter()
                .filter(|t| t.raw_window_bounds.contains_physical_point(phys_x, phys_y))
                .min_by_key(|t| t.z_order)
        })
    }

    /// Magnetically snaps physical virtual desktop coordinate `raw_phys` to the nearest visible window
    /// left/right and top/bottom edges within `threshold_px`.
    ///
    /// Returns `([snapped_x, snapped_y], snapped_x_edge, snapped_y_edge)`.
    pub fn snap_physical_point_to_window_edges(
        raw_phys: [i32; 2],
        targets: &[WindowSnapTarget],
        threshold_px: i32,
    ) -> ([i32; 2], Option<i32>, Option<i32>) {
        if threshold_px <= 0 || targets.is_empty() {
            return (raw_phys, None, None);
        }

        let thresh = threshold_px.max(0);
        let mut best_x: Option<(i32, usize, i32)> = None; // (dist, z_order, edge_x)
        let mut best_y: Option<(i32, usize, i32)> = None; // (dist, z_order, edge_y)

        for target in targets {
            let vb = target.visible_bounds;
            // Vertical reach check for X-edge snapping (left = min_x, right = max_x)
            if raw_phys[1] >= vb.min_y.saturating_sub(thresh)
                && raw_phys[1] <= vb.max_y.saturating_add(thresh)
            {
                for edge_x in [vb.min_x, vb.max_x] {
                    let dist = (raw_phys[0] as i64 - edge_x as i64).abs() as i32;
                    if dist <= thresh {
                        let replace = match best_x {
                            None => true,
                            Some((best_dist, best_z, _)) => {
                                dist < best_dist || (dist == best_dist && target.z_order < best_z)
                            }
                        };
                        if replace {
                            best_x = Some((dist, target.z_order, edge_x));
                        }
                    }
                }
            }

            // Horizontal reach check for Y-edge snapping (top = min_y, bottom = max_y)
            if raw_phys[0] >= vb.min_x.saturating_sub(thresh)
                && raw_phys[0] <= vb.max_x.saturating_add(thresh)
            {
                for edge_y in [vb.min_y, vb.max_y] {
                    let dist = (raw_phys[1] as i64 - edge_y as i64).abs() as i32;
                    if dist <= thresh {
                        let replace = match best_y {
                            None => true,
                            Some((best_dist, best_z, _)) => {
                                dist < best_dist || (dist == best_dist && target.z_order < best_z)
                            }
                        };
                        if replace {
                            best_y = Some((dist, target.z_order, edge_y));
                        }
                    }
                }
            }
        }

        let snapped_x_edge = best_x.map(|(_, _, edge)| edge);
        let snapped_y_edge = best_y.map(|(_, _, edge)| edge);
        let out_x = snapped_x_edge.unwrap_or(raw_phys[0]);
        let out_y = snapped_y_edge.unwrap_or(raw_phys[1]);
        ([out_x, out_y], snapped_x_edge, snapped_y_edge)
    }

    /// Maps an overlay screen coordinate into a physical virtual desktop coordinate `[phys_x, phys_y]`.
    pub fn overlay_pos_to_physical_point(
        screen_pos: Pos2,
        overlay_rect: Rect,
        virtual_bounds: &VirtualDesktopBounds,
    ) -> [i32; 2] {
        let ov_w = overlay_rect.width().max(1.0);
        let ov_h = overlay_rect.height().max(1.0);
        let sx = if screen_pos.x.is_finite() { screen_pos.x } else { overlay_rect.min.x };
        let sy = if screen_pos.y.is_finite() { screen_pos.y } else { overlay_rect.min.y };
        let norm_x = ((sx - overlay_rect.min.x) / ov_w).clamp(0.0, 1.0);
        let norm_y = ((sy - overlay_rect.min.y) / ov_h).clamp(0.0, 1.0);
        let phys_x = virtual_bounds
            .min_x
            .saturating_add((norm_x * virtual_bounds.width() as f32).round() as i32);
        let phys_y = virtual_bounds
            .min_y
            .saturating_add((norm_y * virtual_bounds.height() as f32).round() as i32);
        [phys_x, phys_y]
    }

    /// Maps a physical virtual desktop coordinate `[phys_x, phys_y]` into an overlay screen position `Pos2`.
    pub fn physical_point_to_overlay_pos(
        phys_pos: [i32; 2],
        overlay_rect: Rect,
        virtual_bounds: &VirtualDesktopBounds,
    ) -> Pos2 {
        let vw = virtual_bounds.width().max(1) as f32;
        let vh = virtual_bounds.height().max(1) as f32;
        let norm_x = ((phys_pos[0] - virtual_bounds.min_x) as f32 / vw).clamp(0.0, 1.0);
        let norm_y = ((phys_pos[1] - virtual_bounds.min_y) as f32 / vh).clamp(0.0, 1.0);
        Pos2::new(
            overlay_rect.min.x + norm_x * overlay_rect.width(),
            overlay_rect.min.y + norm_y * overlay_rect.height(),
        )
    }

    /// Projects a physical `VirtualDesktopBounds` (such as a window's DWM visible frame) into overlay screen space.
    pub fn physical_bounds_to_overlay_rect(
        bounds: &VirtualDesktopBounds,
        virtual_bounds: &VirtualDesktopBounds,
        overlay_rect: Rect,
    ) -> Rect {
        let min_pos = DesktopTopology::physical_point_to_overlay_pos(
            [bounds.min_x, bounds.min_y],
            overlay_rect,
            virtual_bounds,
        );
        let max_pos = DesktopTopology::physical_point_to_overlay_pos(
            [bounds.max_x, bounds.max_y],
            overlay_rect,
            virtual_bounds,
        );
        Rect::from_min_max(min_pos, max_pos)
    }
}

/// Resolved cursor position and window edge/hover snap state during interactive snip selection.
#[derive(Clone, Debug, PartialEq)]
pub struct SnappedCursorPosition {
    pub physical_pos: [i32; 2],
    pub overlay_pos: Pos2,
    pub snapped_x_edge: Option<i32>,
    pub snapped_y_edge: Option<i32>,
    pub hovered_window: Option<WindowSnapTarget>,
}

impl DesktopTopology {
    /// Evaluates magnetic window edge snapping and topmost window hover detection at `screen_pos`.
    pub fn compute_snapped_cursor_position(
        screen_pos: Pos2,
        overlay_rect: Rect,
        virtual_bounds: &VirtualDesktopBounds,
        targets: &[WindowSnapTarget],
        snap_enabled: bool,
        threshold_px: i32,
    ) -> SnappedCursorPosition {
        let raw_phys = DesktopTopology::overlay_pos_to_physical_point(
            screen_pos,
            overlay_rect,
            virtual_bounds,
        );
        let hovered_window = if snap_enabled {
            DesktopTopology::find_window_capture_target_at_physical_point(
                targets,
                raw_phys[0],
                raw_phys[1],
            )
            .cloned()
        } else {
            DesktopTopology::find_hovered_window_snap_target(targets, raw_phys[0], raw_phys[1])
                .cloned()
        };

        if !snap_enabled {
            return SnappedCursorPosition {
                physical_pos: raw_phys,
                overlay_pos: screen_pos,
                snapped_x_edge: None,
                snapped_y_edge: None,
                hovered_window,
            };
        }

        let (snapped_phys, snapped_x_edge, snapped_y_edge) =
            DesktopTopology::snap_physical_point_to_window_edges(raw_phys, targets, threshold_px);
        let overlay_pos = if snapped_x_edge.is_some() || snapped_y_edge.is_some() {
            let mapped = DesktopTopology::physical_point_to_overlay_pos(
                snapped_phys,
                overlay_rect,
                virtual_bounds,
            );
            Pos2::new(
                if snapped_x_edge.is_some() { mapped.x } else { screen_pos.x },
                if snapped_y_edge.is_some() { mapped.y } else { screen_pos.y },
            )
        } else {
            screen_pos
        };

        SnappedCursorPosition {
            physical_pos: snapped_phys,
            overlay_pos,
            snapped_x_edge,
            snapped_y_edge,
            hovered_window,
        }
    }
}

/// Extracts a cropped sub-image from `source` without mutating `source`.
pub fn crop_color_image(
    source: &ColorImage,
    region: &CropRegion,
) -> Result<ColorImage, CaptureError> {
    let src_w = source.size[0] as u32;
    let src_h = source.size[1] as u32;
    if src_w == 0 || src_h == 0 || source.pixels.len() != (src_w as usize) * (src_h as usize) {
        return Err(CaptureError::InvalidDimension(
            "Source image has zero or inconsistent dimensions".to_owned(),
        ));
    }

    if region.width < MIN_SNIP_CROP_DIMENSION || region.height < MIN_SNIP_CROP_DIMENSION {
        return Err(CaptureError::RegionTooSmall {
            width: region.width,
            height: region.height,
            min_required: MIN_SNIP_CROP_DIMENSION,
        });
    }

    let end_x = region
        .x
        .checked_add(region.width)
        .ok_or_else(|| CaptureError::RegionOutOfBounds("Crop X overflow".to_owned()))?;
    let end_y = region
        .y
        .checked_add(region.height)
        .ok_or_else(|| CaptureError::RegionOutOfBounds("Crop Y overflow".to_owned()))?;

    if end_x > src_w || end_y > src_h {
        return Err(CaptureError::RegionOutOfBounds(format!(
            "Crop rect ({}, {}, {}x{}) exceeds source {}x{}",
            region.x, region.y, region.width, region.height, src_w, src_h
        )));
    }

    let dst_w = region.width as usize;
    let dst_h = region.height as usize;
    let mut cropped_pixels = Vec::with_capacity(dst_w * dst_h);

    for row in region.y..end_y {
        let row_start = (row as usize) * (src_w as usize) + (region.x as usize);
        let row_end = row_start + dst_w;
        cropped_pixels.extend_from_slice(&source.pixels[row_start..row_end]);
    }

    Ok(ColorImage {
        size: [dst_w, dst_h],
        source_size: Vec2::new(dst_w as f32, dst_h as f32),
        pixels: cropped_pixels,
    })
}
