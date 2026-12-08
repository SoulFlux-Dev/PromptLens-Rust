//! Scrolling window capture engine, vertical displacement correlation, and global-canvas stitching.

use egui::{Color32, ColorImage, Vec2};
#[cfg(target_os = "windows")]
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
#[cfg(target_os = "windows")]
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
#[cfg(target_os = "windows")]
use windows::Win32::Graphics::Gdi::{DeleteObject, HGDIOBJ};
#[cfg(target_os = "windows")]
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
#[cfg(target_os = "windows")]
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, GetWindowTextLengthW, GetWindowTextW, HWND_TOPMOST, IsWindow, MSG, PM_REMOVE,
    PeekMessageW, SetWindowPos,
};

use super::{
    AnchorStripMatch, CaptureError, DEFAULT_ANCHOR_BOTTOM_OFFSET_PX,
    DEFAULT_ANCHOR_STRIP_HEIGHT_PX, DEFAULT_LEFT_BORDER_MASK_PX, DEFAULT_MAX_SCROLL_REWIND_STEPS,
    DEFAULT_MAX_SCROLL_SLICES, DEFAULT_MAX_STITCH_BYTES, DEFAULT_MAX_STITCH_HEIGHT_PX,
    DEFAULT_MAX_STRIP_MAD_THRESHOLD, DEFAULT_SCROLL_WHEEL_TICKS_PER_STEP, DesktopTopology,
    FrozenDesktopSnapshot, HotkeyChord, MIN_SNIP_CROP_DIMENSION, SCROLLBAR_RIGHT_MASK_PX,
    STUDIO_CAPTURE_RUNTIME, ScrollingStitchReceipt, StitchTerminationReason, VirtualDesktopBounds,
    WIN32_WHEEL_DELTA, Win32StudioWindowController,
};

/// Supported scroll axis direction for v0.1 scrolling window capture (`SCROLL-001`).
///
/// Horizontal 2D grid stitching is an explicit non-goal in v0.1 (`supports_horizontal_2d_grid() == false`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScrollCaptureDirection {
    #[default]
    VerticalDown,
}

impl ScrollCaptureDirection {
    /// Returns `false` in v0.1: horizontal 2D grid stitching is explicitly excluded by architectural boundary.
    pub fn supports_horizontal_2d_grid(self) -> bool {
        false
    }
}

/// Configuration parameters for scrolling window capture and inner-strip anchor stitching (`SCROLL-001`).
#[derive(Clone, Debug, PartialEq)]
pub struct ScrollingCaptureConfig {
    pub direction: ScrollCaptureDirection,
    pub wheel_ticks_per_step: u32,
    /// Rightmost margin in pixels masked during correlation (`>= SCROLLBAR_RIGHT_MASK_PX = 20`).
    pub right_scrollbar_mask_px: u32,
    pub left_border_mask_px: u32,
    pub anchor_strip_height_px: u32,
    pub anchor_bottom_offset_px: u32,
    /// Maximum vertical stitch height in pixels.
    pub max_stitch_height_px: u32,
    /// Maximum memory budget in bytes (`RGBA8` = 4 bytes/pixel) for the stitched bitmap.
    pub max_stitch_bytes: usize,
    pub max_slices: usize,
    /// Maximum upward wheel steps during scrollbar auto-capture rewind before anchoring at the reached position.
    pub max_rewind_steps: usize,
    pub max_mad_threshold: f32,
}

impl Default for ScrollingCaptureConfig {
    fn default() -> Self {
        Self {
            direction: ScrollCaptureDirection::VerticalDown,
            wheel_ticks_per_step: DEFAULT_SCROLL_WHEEL_TICKS_PER_STEP,
            right_scrollbar_mask_px: SCROLLBAR_RIGHT_MASK_PX,
            left_border_mask_px: DEFAULT_LEFT_BORDER_MASK_PX,
            anchor_strip_height_px: DEFAULT_ANCHOR_STRIP_HEIGHT_PX,
            anchor_bottom_offset_px: DEFAULT_ANCHOR_BOTTOM_OFFSET_PX,
            max_stitch_height_px: DEFAULT_MAX_STITCH_HEIGHT_PX,
            max_stitch_bytes: DEFAULT_MAX_STITCH_BYTES,
            max_slices: DEFAULT_MAX_SCROLL_SLICES,
            max_rewind_steps: DEFAULT_MAX_SCROLL_REWIND_STEPS,
            max_mad_threshold: DEFAULT_MAX_STRIP_MAD_THRESHOLD,
        }
    }
}

impl ScrollingCaptureConfig {
    /// Enforces the rightmost scrollbar mask is always at least `SCROLLBAR_RIGHT_MASK_PX` (20px).
    pub fn effective_right_scrollbar_mask_px(&self) -> u32 {
        self.right_scrollbar_mask_px.max(SCROLLBAR_RIGHT_MASK_PX)
    }
}

/// Receipt recording a single synthetic Win32 mouse wheel dispatch step (`SCROLL-001`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyntheticWheelDispatchReceipt {
    pub hwnd_id: usize,
    pub center_physical_point: [i32; 2],
    pub wheel_ticks: u32,
    /// Negative `WHEEL_DELTA` multiple (`-(wheel_ticks as i32) * 120`) for downward scrolling.
    pub wheel_delta: i32,
    pub wm_mousewheel_wparam: usize,
    pub wm_mousewheel_lparam: isize,
}

/// Single authority for Win32 synthetic mouse-wheel encoding/dispatch, inner-strip phase correlation,
/// scrolling slice stitching, scrollbar pane detection, hollow scroll frame geometry, bidirectional
/// viewport displacement, live manual scroll capture, and scrollbar auto-capture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScrollCaptureEngine;

impl ScrollCaptureEngine {
    /// Encodes Win32 `WM_MOUSEWHEEL` (`0x020A`) `WPARAM`, `LPARAM`, and signed `wheel_delta` for `wheel_ticks`
    /// downward notches at `physical_point` (`SCROLL-001`).
    pub fn encode_win32_mousewheel_params(
        wheel_ticks: u32,
        physical_point: [i32; 2],
    ) -> (usize, isize, i32) {
        let ticks = wheel_ticks.clamp(1, 64) as i32;
        ScrollCaptureEngine::encode_win32_mousewheel_params_signed(-ticks, physical_point)
    }

    /// Encodes Win32 `WM_MOUSEWHEEL` (`0x020A`) `WPARAM`, `LPARAM`, and signed `wheel_delta` for `signed_ticks`
    /// notches (`signed_ticks > 0` = upward scroll toward top, `signed_ticks < 0` = downward scroll toward bottom)
    /// at `physical_point`.
    pub fn encode_win32_mousewheel_params_signed(
        signed_ticks: i32,
        physical_point: [i32; 2],
    ) -> (usize, isize, i32) {
        let clamped = if signed_ticks == 0 { -1 } else { signed_ticks.clamp(-64, 64) };
        let wheel_delta = clamped.saturating_mul(WIN32_WHEEL_DELTA);
        let delta_i16 = (wheel_delta.clamp(i16::MIN as i32, i16::MAX as i32)) as i16 as u16;
        let wparam = (delta_i16 as usize) << 16;
        let x_u16 =
            (physical_point[0].clamp(i16::MIN as i32, i16::MAX as i32)) as i16 as u16 as isize;
        let y_u16 =
            (physical_point[1].clamp(i16::MIN as i32, i16::MAX as i32)) as i16 as u16 as isize;
        let lparam = (y_u16 << 16) | (x_u16 & 0xFFFF);
        (wparam, lparam, wheel_delta)
    }
}

impl DesktopTopology {
    /// Returns `true` if `hwnd_id` refers to a live OS window handle on the active Windows desktop,
    /// excluding synthetic unit-test handles (`0`, `1..=0x20FF`).
    #[cfg(target_os = "windows")]
    pub fn is_live_win32_window(hwnd_id: usize) -> bool {
        if hwnd_id <= 0x20FF {
            return false;
        }
        let hwnd = HWND(hwnd_id as *mut std::ffi::c_void);
        // SAFETY: `IsWindow` safely queries the OS window table without side effects.
        unsafe { IsWindow(Some(hwnd)).as_bool() }
    }

    #[cfg(not(target_os = "windows"))]
    pub fn is_live_win32_window(_hwnd_id: usize) -> bool {
        false
    }

    /// Queries the current physical desktop cursor coordinate `[x, y]` via Win32 `GetCursorPos`.
    #[cfg(target_os = "windows")]
    pub fn query_win32_cursor_physical_pos() -> Option<[i32; 2]> {
        use windows::Win32::Foundation::POINT;
        use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
        let mut pt = POINT::default();
        // SAFETY: `pt` is a valid stack `POINT` written by `GetCursorPos`.
        unsafe {
            if GetCursorPos(&mut pt).is_ok() {
                return Some([pt.x, pt.y]);
            }
        }
        None
    }

    #[cfg(not(target_os = "windows"))]
    pub fn query_win32_cursor_physical_pos() -> Option<[i32; 2]> {
        None
    }

    /// Queries the live DWM-trimmed `visible_bounds` (`DWMWA_EXTENDED_FRAME_BOUNDS`) of `hwnd_id` clamped to `virtual_bounds`.
    #[cfg(target_os = "windows")]
    pub fn query_win32_window_visible_bounds(
        hwnd_id: usize,
        virtual_bounds: &VirtualDesktopBounds,
    ) -> Option<VirtualDesktopBounds> {
        if !DesktopTopology::is_live_win32_window(hwnd_id) {
            return None;
        }
        let hwnd = HWND(hwnd_id as *mut std::ffi::c_void);
        // SAFETY: `is_live_win32_window` verified `hwnd` is a live OS window handle.
        unsafe {
            let mut raw_rc = RECT::default();
            if GetWindowRect(hwnd, &mut raw_rc).is_err() {
                return None;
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
            DesktopTopology::resolve_dwm_visible_window_bounds(
                raw_bounds,
                dwm_bounds,
                virtual_bounds,
            )
        }
    }

    #[cfg(not(target_os = "windows"))]
    pub fn query_win32_window_visible_bounds(
        _hwnd_id: usize,
        _virtual_bounds: &VirtualDesktopBounds,
    ) -> Option<VirtualDesktopBounds> {
        None
    }
}

impl ScrollCaptureEngine {
    /// Resolves the physical desktop point `[x, y]` inside `visible_bounds` where scroll wheel input
    /// should be delivered.
    ///
    /// If `cursor_phys` lies inside the scrollable client interior of `visible_bounds` (away from the
    /// title bar, resize borders, and bottom status bar), uses `cursor_phys` so hovering over a specific
    /// pane or split view scrolls that exact pane; otherwise returns the center of `visible_bounds`.
    pub fn resolve_scroll_target_point(
        visible_bounds: &VirtualDesktopBounds,
        cursor_phys: Option<[i32; 2]>,
    ) -> [i32; 2] {
        let center = [
            visible_bounds.min_x.saturating_add((visible_bounds.width() as i32) / 2),
            visible_bounds.min_y.saturating_add((visible_bounds.height() as i32) / 2),
        ];
        let Some([cx, cy]) = cursor_phys else {
            return center;
        };
        let margin_x = (visible_bounds.width() as i32 / 8).clamp(8, 24);
        let margin_top = (visible_bounds.height() as i32 / 6).clamp(12, 48);
        let margin_bottom = (visible_bounds.height() as i32 / 8).clamp(8, 32);
        if cx >= visible_bounds.min_x.saturating_add(margin_x)
            && cx < visible_bounds.max_x.saturating_sub(margin_x)
            && cy >= visible_bounds.min_y.saturating_add(margin_top)
            && cy < visible_bounds.max_y.saturating_sub(margin_bottom)
        {
            [cx, cy]
        } else {
            center
        }
    }

    /// Returns `true` when the physical `Escape` key is currently depressed on Windows.
    #[cfg(all(target_os = "windows", not(test)))]
    pub fn is_escape_physically_down() -> bool {
        use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE};
        // SAFETY: `GetAsyncKeyState` is a pure Win32 keyboard query; the high bit (`< 0` as `i16`) indicates key down.
        unsafe { GetAsyncKeyState(i32::from(VK_ESCAPE.0)) < 0 }
    }

    #[cfg(any(not(target_os = "windows"), test))]
    pub fn is_escape_physically_down() -> bool {
        false
    }

    /// Returns `true` when any hotkey modifier (`Ctrl`, `Shift`, or `Alt`) is currently physically held down.
    /// Holding `Ctrl` during `SendInput(MOUSEEVENTF_WHEEL)` causes browsers and editors to zoom instead of scroll.
    #[cfg(all(target_os = "windows", not(test)))]
    pub fn are_scroll_modifiers_physically_down() -> bool {
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            GetAsyncKeyState, VK_CONTROL, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_MENU, VK_RCONTROL,
            VK_RMENU, VK_RSHIFT, VK_SHIFT,
        };
        // SAFETY: `GetAsyncKeyState` queries physical modifier state without side effects.
        unsafe {
            GetAsyncKeyState(i32::from(VK_CONTROL.0)) < 0
                || GetAsyncKeyState(i32::from(VK_LCONTROL.0)) < 0
                || GetAsyncKeyState(i32::from(VK_RCONTROL.0)) < 0
                || GetAsyncKeyState(i32::from(VK_SHIFT.0)) < 0
                || GetAsyncKeyState(i32::from(VK_LSHIFT.0)) < 0
                || GetAsyncKeyState(i32::from(VK_RSHIFT.0)) < 0
                || GetAsyncKeyState(i32::from(VK_MENU.0)) < 0
                || GetAsyncKeyState(i32::from(VK_LMENU.0)) < 0
                || GetAsyncKeyState(i32::from(VK_RMENU.0)) < 0
        }
    }

    #[cfg(any(not(target_os = "windows"), test))]
    pub fn are_scroll_modifiers_physically_down() -> bool {
        false
    }

    /// Waits up to `timeout_ms` for hotkey modifiers (`Ctrl`, `Shift`, `Alt`) to be physically released
    /// before injecting mouse wheel input so `Ctrl+Shift+F9` never triggers `Ctrl+Wheel` browser zoom.
    /// Aborts immediately if `Escape` is pressed.
    pub fn wait_for_hotkey_modifiers_release_or_cancel(
        timeout_ms: u64,
    ) -> Result<(), CaptureError> {
        let poll_step_ms = 15u64;
        let mut elapsed_ms = 0u64;
        loop {
            if ScrollCaptureEngine::is_escape_physically_down() {
                return Err(CaptureError::Win32GdiCaptureFailed(
                    "Scrolling capture cancelled by Escape key".to_owned(),
                ));
            }
            if !ScrollCaptureEngine::are_scroll_modifiers_physically_down() {
                return Ok(());
            }
            if elapsed_ms >= timeout_ms {
                return Err(CaptureError::Win32GdiCaptureFailed(
                "Timed out waiting for hotkey modifiers (Ctrl/Shift/Alt) to be released before scrolling".to_owned(),
            ));
            }
            std::thread::sleep(std::time::Duration::from_millis(poll_step_ms));
            elapsed_ms = elapsed_ms.saturating_add(poll_step_ms);
        }
    }

    /// Dispatches `wheel_ticks` synthetic downward mouse wheel notches to `hwnd_id` at `center_physical_point`
    /// and returns a `SyntheticWheelDispatchReceipt` (`SCROLL-001`).
    pub fn dispatch_synthetic_mouse_wheel_ticks(
        hwnd_id: usize,
        center_physical_point: [i32; 2],
        wheel_ticks: u32,
    ) -> SyntheticWheelDispatchReceipt {
        let clamped_ticks = wheel_ticks.clamp(1, 64) as i32;
        ScrollCaptureEngine::dispatch_synthetic_mouse_wheel_signed(
            hwnd_id,
            center_physical_point,
            -clamped_ticks,
        )
    }

    /// Dispatches `signed_wheel_ticks` synthetic mouse wheel notches (`signed_wheel_ticks > 0` = scroll UP
    /// toward top of scrollbar range; `signed_wheel_ticks < 0` = scroll DOWN toward bottom of scrollbar range)
    /// at `center_physical_point`.
    pub fn dispatch_synthetic_mouse_wheel_signed(
        hwnd_id: usize,
        center_physical_point: [i32; 2],
        signed_wheel_ticks: i32,
    ) -> SyntheticWheelDispatchReceipt {
        let non_zero_ticks =
            if signed_wheel_ticks == 0 { -1 } else { signed_wheel_ticks.clamp(-64, 64) };
        let abs_ticks = non_zero_ticks.unsigned_abs().clamp(1, 64);
        let (wparam, lparam, wheel_delta) =
            ScrollCaptureEngine::encode_win32_mousewheel_params_signed(
                non_zero_ticks,
                center_physical_point,
            );

        #[cfg(all(target_os = "windows", not(test)))]
        {
            use windows::Win32::Foundation::{POINT, WPARAM};
            use windows::Win32::UI::Input::KeyboardAndMouse::{
                INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_WHEEL, MOUSEINPUT, SendInput,
            };
            use windows::Win32::UI::WindowsAndMessaging::{
                PostMessageW, SetCursorPos, WM_MOUSEWHEEL, WindowFromPoint,
            };

            let hwnd = HWND(hwnd_id as *mut std::ffi::c_void);
            // SAFETY: Positions the cursor over the verified scroll target and dispatches a wheel event.
            unsafe {
                let _ = SetCursorPos(center_physical_point[0], center_physical_point[1]);
                let sent = if !ScrollCaptureEngine::are_scroll_modifiers_physically_down() {
                    let input = INPUT {
                        r#type: INPUT_MOUSE,
                        Anonymous: INPUT_0 {
                            mi: MOUSEINPUT {
                                dx: 0,
                                dy: 0,
                                mouseData: wheel_delta as u32,
                                dwFlags: MOUSEEVENTF_WHEEL,
                                time: 0,
                                dwExtraInfo: 0,
                            },
                        },
                    };
                    SendInput(&[input], std::mem::size_of::<INPUT>() as i32)
                } else {
                    0
                };
                if sent == 0 {
                    let pt = POINT { x: center_physical_point[0], y: center_physical_point[1] };
                    let target_hwnd = {
                        let child = WindowFromPoint(pt);
                        if !child.is_invalid() && IsWindow(Some(child)).as_bool() {
                            child
                        } else if DesktopTopology::is_live_win32_window(hwnd_id) {
                            hwnd
                        } else {
                            HWND::default()
                        }
                    };
                    if !target_hwnd.is_invalid() {
                        let _ = PostMessageW(
                            Some(target_hwnd),
                            WM_MOUSEWHEEL,
                            WPARAM(wparam),
                            LPARAM(lparam),
                        );
                    }
                }
            }
        }

        SyntheticWheelDispatchReceipt {
            hwnd_id,
            center_physical_point,
            wheel_ticks: abs_ticks,
            wheel_delta,
            wm_mousewheel_wparam: wparam,
            wm_mousewheel_lparam: lparam,
        }
    }
}

/// Streaming scrolling-slice stitcher that enforces height (`16,384px`) and memory (`max_stitch_bytes`)
/// budgets incrementally as each slice arrives.
/// Used by both batch `stitch_scrolling_slices` and live `capture_live_win32_scrolling_slices` so live
/// acquisition never retains unbounded full-resolution frame histories in memory.
pub struct ScrollingStitchAccumulator {
    config: ScrollingCaptureConfig,
    target_hwnd_id: Option<usize>,
    width: u32,
    first_h: u32,
    right_mask: u32,
    max_rows_by_memory: u32,
    effective_max_height: u32,
    max_slices_limit: usize,
    stitched_pixels: Vec<Color32>,
    current_height: u32,
    memory_bounded_clamped: bool,
    termination_reason: StitchTerminationReason,
    slices_captured: usize,
    slices_stitched: usize,
    wheel_ticks_dispatched: u32,
    step_displacements_px: Vec<u32>,
    anchor_matches: Vec<AnchorStripMatch>,
    prev_slice: ColorImage,
}

impl ScrollingStitchAccumulator {
    pub fn new(
        first: &ColorImage,
        config: &ScrollingCaptureConfig,
        target_hwnd_id: Option<usize>,
    ) -> Result<Self, CaptureError> {
        Self::new_owned(first.clone(), config, target_hwnd_id)
    }

    pub fn new_owned(
        first: ColorImage,
        config: &ScrollingCaptureConfig,
        target_hwnd_id: Option<usize>,
    ) -> Result<Self, CaptureError> {
        let width = first.size[0] as u32;
        let first_h = first.size[1] as u32;
        if width == 0
            || first_h < MIN_SNIP_CROP_DIMENSION
            || first.pixels.len() != (width as usize) * (first_h as usize)
        {
            return Err(CaptureError::InvalidDimension(
                "Initial scrolling slice has invalid dimensions".to_owned(),
            ));
        }

        let right_mask = config.validate_slice_width_for_scrollbar_mask(width)?;

        let max_rows_by_memory = ((config.max_stitch_bytes
            / ((width as usize).saturating_mul(4).max(4)))
        .min(u32::MAX as usize)) as u32;
        let effective_max_height = ScrollCaptureEngine::compute_effective_max_stitch_height(
            width,
            config.max_stitch_height_px,
            config.max_stitch_bytes,
        );
        let max_slices_limit = config.max_slices.max(1);

        let initial_rows = first_h.min(effective_max_height);
        let initial_px_len = (width as usize) * (initial_rows as usize);
        let mut stitched_pixels: Vec<Color32> = Vec::new();
        stitched_pixels.reserve_exact(initial_px_len);
        stitched_pixels.extend_from_slice(&first.pixels[..initial_px_len]);
        let current_height = initial_rows;
        let memory_bounded_clamped =
            initial_rows < first_h || current_height >= effective_max_height;
        let termination_reason = if memory_bounded_clamped {
            if max_rows_by_memory < config.max_stitch_height_px {
                StitchTerminationReason::MaxStitchMemoryBounded
            } else {
                StitchTerminationReason::MaxStitchHeightBounded
            }
        } else if max_slices_limit <= 1 {
            StitchTerminationReason::MaxSlicesReached
        } else {
            StitchTerminationReason::CompletedAllSlices
        };

        Ok(Self {
            config: config.clone(),
            target_hwnd_id,
            width,
            first_h,
            right_mask,
            max_rows_by_memory,
            effective_max_height,
            max_slices_limit,
            stitched_pixels,
            current_height,
            memory_bounded_clamped,
            termination_reason,
            slices_captured: 1,
            slices_stitched: 1,
            wheel_ticks_dispatched: 0,
            step_displacements_px: Vec::new(),
            anchor_matches: Vec::new(),
            prev_slice: first,
        })
    }

    /// Read-only access to the single retained previous frame (`prev_slice`).
    pub fn prev_slice(&self) -> &ColorImage {
        &self.prev_slice
    }

    /// Returns `true` if the accumulator is already terminated (e.g. clamped on initial frame or max slices).
    pub fn is_terminated(&self) -> bool {
        self.memory_bounded_clamped
            || self.termination_reason != StitchTerminationReason::CompletedAllSlices
            || self.slices_captured >= self.max_slices_limit
    }

    /// Correlates and stitches `next` onto the running canvas.
    pub fn push_slice(&mut self, next: &ColorImage) -> Result<bool, CaptureError> {
        self.push_slice_owned(next.clone())
    }

    /// Correlates and stitches `next` onto the running canvas, moving `next` into `self.prev_slice`
    /// so only one previous frame is ever retained.
    /// Returns `Ok(true)` if scrolling can continue, or `Ok(false)` when a terminal condition
    /// (`EndOfScrollReached`, `NoAnchorCorrelation`, `MaxStitchHeightBounded`, `MaxStitchMemoryBounded`,
    /// or `MaxSlicesReached`) has been reached.
    pub fn push_slice_owned(&mut self, next: ColorImage) -> Result<bool, CaptureError> {
        if self.memory_bounded_clamped {
            return Ok(false);
        }
        if self.slices_captured >= self.max_slices_limit {
            self.termination_reason = StitchTerminationReason::MaxSlicesReached;
            return Ok(false);
        }

        self.slices_captured += 1;
        self.wheel_ticks_dispatched =
            self.wheel_ticks_dispatched.saturating_add(self.config.wheel_ticks_per_step.max(1));

        let Some(m) = ScrollCaptureEngine::compute_inner_strip_displacement(
            &self.prev_slice,
            &next,
            &self.config,
        )?
        else {
            self.termination_reason = StitchTerminationReason::NoAnchorCorrelation;
            return Ok(false);
        };

        if m.delta_y_px == 0 {
            self.anchor_matches.push(m);
            self.step_displacements_px.push(0);
            self.termination_reason = StitchTerminationReason::EndOfScrollReached;
            return Ok(false);
        }

        let prev_h = self.prev_slice.size[1] as u32;
        let next_h = next.size[1] as u32;
        let overlap_below_anchor = prev_h.saturating_sub(m.anchor_y_in_prev);
        let new_start_in_next = m.matched_y_in_next.saturating_add(overlap_below_anchor);
        let available_new_rows = next_h.saturating_sub(new_start_in_next);

        // Seamlessly refresh inner columns [0..inner_x_end) below the anchor strip from `next`
        // so any bottom status border / sticky footer in `prev` is replaced by scrolled document pixels.
        let seam_y_in_stitched = self.current_height.saturating_sub(overlap_below_anchor);
        let copy_inner_end = (m.inner_x_end as usize).min(self.width as usize);
        for r in 0..overlap_below_anchor {
            let dst_y = seam_y_in_stitched + r;
            let src_y = m.matched_y_in_next + r;
            if dst_y < self.current_height && src_y < next_h {
                let dst_row_start = (dst_y as usize) * (self.width as usize);
                let src_row_start = (src_y as usize) * (self.width as usize);
                self.stitched_pixels[dst_row_start..dst_row_start + copy_inner_end]
                    .copy_from_slice(&next.pixels[src_row_start..src_row_start + copy_inner_end]);
            }
        }

        let remaining_budget = self.effective_max_height.saturating_sub(self.current_height);
        let rows_to_append = available_new_rows.min(remaining_budget);
        if rows_to_append > 0 {
            let start_px = (new_start_in_next as usize) * (self.width as usize);
            let end_px = ((new_start_in_next + rows_to_append) as usize) * (self.width as usize);
            let append_len = end_px - start_px;
            let spare = self.stitched_pixels.capacity().saturating_sub(self.stitched_pixels.len());
            if append_len > spare {
                let max_total_px = (self.width as usize) * (self.effective_max_height as usize);
                let remaining_cap = max_total_px.saturating_sub(self.stitched_pixels.len());
                self.stitched_pixels.reserve_exact(append_len.min(remaining_cap));
            }
            self.stitched_pixels.extend_from_slice(&next.pixels[start_px..end_px]);
            self.current_height += rows_to_append;
            self.slices_stitched += 1;
        }

        self.step_displacements_px.push(m.delta_y_px);
        self.anchor_matches.push(m);
        self.prev_slice = next;

        if rows_to_append < available_new_rows || self.current_height >= self.effective_max_height {
            self.memory_bounded_clamped = true;
            self.termination_reason = if self.max_rows_by_memory < self.config.max_stitch_height_px
            {
                StitchTerminationReason::MaxStitchMemoryBounded
            } else {
                StitchTerminationReason::MaxStitchHeightBounded
            };
            return Ok(false);
        }

        if self.slices_captured >= self.max_slices_limit {
            self.termination_reason = StitchTerminationReason::MaxSlicesReached;
            return Ok(false);
        }

        Ok(true)
    }

    pub fn finish(self) -> (ColorImage, ScrollingStitchReceipt) {
        let stitched_bytes = self.stitched_pixels.len() * std::mem::size_of::<Color32>();
        let stitched_image = ColorImage {
            size: [self.width as usize, self.current_height as usize],
            source_size: Vec2::new(self.width as f32, self.current_height as f32),
            pixels: self.stitched_pixels,
        };
        let receipt = ScrollingStitchReceipt {
            target_hwnd_id: self.target_hwnd_id,
            slices_captured: self.slices_captured,
            slices_stitched: self.slices_stitched,
            wheel_ticks_dispatched: self.wheel_ticks_dispatched,
            rightmost_scrollbar_mask_px: self.right_mask,
            step_displacements_px: self.step_displacements_px,
            anchor_matches: self.anchor_matches,
            initial_slice_size: [self.width, self.first_h],
            stitched_size: [self.width, self.current_height],
            stitched_bytes,
            max_stitch_height_px: self.config.max_stitch_height_px,
            max_stitch_bytes: self.config.max_stitch_bytes,
            memory_bounded_clamped: self.memory_bounded_clamped,
            termination_reason: self.termination_reason,
        };
        (stitched_image, receipt)
    }
}

impl ScrollCaptureEngine {
    /// Stitches a sequence of vertically scrolled window slices into a single continuous bitmap using
    /// the pre-Rust global canvas stitcher (`ScrollingCaptureStitcher.stitch_frames_numpy` port:
    /// static top/bottom chrome stripping, bidirectional 32-bin + foreground-verified correlation,
    /// global canvas consistency validation with keyframe backtracking, and stationary floating corner
    /// widget + intermediate scrollbar masking; ).
    pub fn stitch_scrolling_slices(
        slices: &[ColorImage],
        config: &ScrollingCaptureConfig,
        target_hwnd_id: Option<usize>,
    ) -> Result<(ColorImage, ScrollingStitchReceipt), CaptureError> {
        ScrollCaptureEngine::stitch_scrolling_slices_global_canvas(
            slices,
            config,
            target_hwnd_id,
            false,
        )
    }

    /// Strict variant of [`stitch_scrolling_slices`] that returns `Err` when two or more non-identical
    /// slices are provided but zero slice pairs correlate (`StitchTerminationReason::NoAnchorCorrelation`),
    /// matching `ScrollingCaptureStitcher.stitch_frames_numpy` in `scrolling_capture.py`.
    pub fn stitch_scrolling_slices_strict(
        slices: &[ColorImage],
        config: &ScrollingCaptureConfig,
        target_hwnd_id: Option<usize>,
    ) -> Result<(ColorImage, ScrollingStitchReceipt), CaptureError> {
        ScrollCaptureEngine::stitch_scrolling_slices_global_canvas(
            slices,
            config,
            target_hwnd_id,
            true,
        )
    }

    /// Returns `true` if two `ColorImage` buffers have identical dimensions and pixel values.
    pub fn are_color_images_identical(a: &ColorImage, b: &ColorImage) -> bool {
        a.size == b.size && a.pixels == b.pixels
    }

    /// Computes the automatic scrollable client area inset `(x + 8, y + 36, w - 16, h - 44)` when a user
    /// single-clicks a window in `ScrollCaptureArea` selection mode, matching `SoulSnip.ahk:2450`.
    pub fn compute_scroll_capture_window_inset_bounds(
        visible_bounds: &VirtualDesktopBounds,
        virtual_bounds: &VirtualDesktopBounds,
    ) -> VirtualDesktopBounds {
        let raw_w = visible_bounds.width() as i32;
        let raw_h = visible_bounds.height() as i32;
        let inset_left = if raw_w > 96 { 8 } else { (raw_w / 12).max(0) };
        let inset_top = if raw_h > 144 { 36 } else { (raw_h / 6).max(0) };
        let inset_w = if raw_w > 96 {
            (raw_w - 16).max(80)
        } else {
            (raw_w - inset_left * 2).max(MIN_SNIP_CROP_DIMENSION as i32)
        };
        let inset_h = if raw_h > 144 {
            (raw_h - 44).max(100)
        } else {
            (raw_h - inset_top - inset_left).max(MIN_SNIP_CROP_DIMENSION as i32)
        };

        let min_x = (visible_bounds.min_x + inset_left).clamp(
            virtual_bounds.min_x,
            virtual_bounds.max_x.saturating_sub(MIN_SNIP_CROP_DIMENSION as i32),
        );
        let min_y = (visible_bounds.min_y + inset_top).clamp(
            virtual_bounds.min_y,
            virtual_bounds.max_y.saturating_sub(MIN_SNIP_CROP_DIMENSION as i32),
        );
        let max_x = (min_x.saturating_add(inset_w))
            .clamp(min_x + MIN_SNIP_CROP_DIMENSION as i32, virtual_bounds.max_x);
        let max_y = (min_y.saturating_add(inset_h))
            .clamp(min_y + MIN_SNIP_CROP_DIMENSION as i32, virtual_bounds.max_y);

        VirtualDesktopBounds { min_x, min_y, max_x, max_y }
    }
}

/// Resolved vertical scrollbar track/thumb and its associated scrollable content pane
/// in physical virtual-desktop coordinates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScrollbarPaneTarget {
    /// Physical bounds of the vertical scrollbar track `[scrollbar_left, track_top, scrollbar_right, track_bottom]`.
    pub scrollbar_bounds: VirtualDesktopBounds,
    /// Physical bounds of the vertical scrollbar thumb segment `[scrollbar_left, thumb_top, scrollbar_right, thumb_bottom]`.
    pub thumb_bounds: VirtualDesktopBounds,
    /// Physical bounds of the entire scrollable area governed by this scrollbar `[pane_left, track_top, scrollbar_right, track_bottom]`.
    pub pane_bounds: VirtualDesktopBounds,
    /// Optional Win32 window handle owning this scrollbar/pane.
    pub target_hwnd_id: Option<usize>,
}

impl ScrollbarPaneTarget {
    /// Returns a physical desktop coordinate `[x, y]` strictly inside the scrollable content area
    /// (excluding the rightmost scrollbar mask column and outer borders) so synthetic mouse wheel
    /// input scrolls the associated pane.
    pub fn interior_scroll_point(&self) -> [i32; 2] {
        let scrollbar_w = self.scrollbar_bounds.width().max(SCROLLBAR_RIGHT_MASK_PX) as i32;
        let content_max_x =
            self.pane_bounds.max_x.saturating_sub(scrollbar_w + 8).max(self.pane_bounds.min_x + 8);
        let x = self.pane_bounds.min_x + ((content_max_x - self.pane_bounds.min_x) * 3) / 5;
        let y = self.pane_bounds.min_y + (self.pane_bounds.height() as i32) / 2;
        [
            x.clamp(self.pane_bounds.min_x, self.pane_bounds.max_x.saturating_sub(1)),
            y.clamp(self.pane_bounds.min_y, self.pane_bounds.max_y.saturating_sub(1)),
        ]
    }

    /// Returns `true` when the detected scrollbar thumb is already positioned at the top of the
    /// scrollbar track (`thumb_bounds.min_y <= scrollbar_bounds.min_y + 4`).
    pub fn is_thumb_at_top(&self) -> bool {
        self.thumb_bounds.min_y <= self.scrollbar_bounds.min_y.saturating_add(4)
    }
}

impl ScrollCaptureEngine {
    #[inline]
    fn max_rgb_channel_diff(a: Color32, b: Color32) -> i32 {
        (a.r() as i32 - b.r() as i32)
            .abs()
            .max((a.g() as i32 - b.g() as i32).abs())
            .max((a.b() as i32 - b.b() as i32).abs())
    }

    fn estimate_dominant_bg_color_in_rect(
        image: &ColorImage,
        x0: usize,
        x1: usize,
        y0: usize,
        y1: usize,
    ) -> Color32 {
        let w = image.size[0];
        let h = image.size[1];
        let rx0 = x0.min(w);
        let rx1 = x1.min(w).max(rx0);
        let ry0 = y0.min(h);
        let ry1 = y1.min(h).max(ry0);
        if w == 0 || h == 0 || rx1 <= rx0 || ry1 <= ry0 {
            return Color32::WHITE;
        }
        let step_y = ((ry1 - ry0) / 24).max(1);
        let step_x = ((rx1 - rx0) / 16).max(1);
        let mut rs = Vec::new();
        let mut gs = Vec::new();
        let mut bs = Vec::new();
        let mut y = ry0;
        while y < ry1 {
            let row_off = y * w;
            let mut x = rx0;
            while x < rx1 {
                let p = image.pixels[row_off + x];
                rs.push(p.r());
                gs.push(p.g());
                bs.push(p.b());
                x += step_x;
            }
            y += step_y;
        }
        if rs.is_empty() {
            return Color32::WHITE;
        }
        rs.sort_unstable();
        gs.sort_unstable();
        bs.sort_unstable();
        let mid = rs.len() / 2;
        Color32::from_rgb(rs[mid], gs[mid], bs[mid])
    }

    /// Scans leftward from `sb_x0` across `[track_y0 .. track_y1)` to find the nearest persistent
    /// interior vertical split-pane divider (`>= 64px` left of `sb_x0`), falling back to `c_min_ix`
    /// when no interior vertical divider exists.
    fn resolve_associated_pane_left_ix(
        image: &ColorImage,
        c_min_ix: usize,
        sb_x0: usize,
        track_y0: usize,
        track_y1: usize,
    ) -> usize {
        let w = image.size[0];
        let min_pane_w = 64usize;
        if sb_x0 <= c_min_ix + min_pane_w + 16 {
            return c_min_ix;
        }
        let track_h = track_y1.saturating_sub(track_y0);
        if track_h < 48 {
            return c_min_ix;
        }
        let pad_y = (track_h / 20).clamp(4, 12);
        let y_start = (track_y0 + pad_y).min(track_y1.saturating_sub(1));
        let y_end = track_y1.saturating_sub(pad_y).max(y_start + 1);
        let sample_step_y = ((y_end - y_start) / 64).max(1);
        let max_div_x = sb_x0.saturating_sub(min_pane_w);
        let min_div_x = (c_min_ix + 16).max(2);

        for x in (min_div_x..=max_div_x).rev() {
            let mut total_sampled = 0usize;
            let mut edge_rows = 0usize;
            let mut left_col_rs = Vec::new();
            let mut left_col_gs = Vec::new();
            let mut left_col_bs = Vec::new();
            let mut right_col_rs = Vec::new();
            let mut right_col_gs = Vec::new();
            let mut right_col_bs = Vec::new();

            let mut y = y_start;
            while y < y_end {
                let row_off = y * w;
                let p_left = image.pixels[row_off + x - 1];
                let p_right = image.pixels[row_off + x];
                if ScrollCaptureEngine::max_rgb_channel_diff(p_left, p_right) >= 10 {
                    edge_rows += 1;
                }
                left_col_rs.push(p_left.r());
                left_col_gs.push(p_left.g());
                left_col_bs.push(p_left.b());
                right_col_rs.push(p_right.r());
                right_col_gs.push(p_right.g());
                right_col_bs.push(p_right.b());
                total_sampled += 1;
                y += sample_step_y;
            }

            if total_sampled < 8 || edge_rows * 100 < total_sampled * 75 {
                continue;
            }

            left_col_rs.sort_unstable();
            left_col_gs.sort_unstable();
            left_col_bs.sort_unstable();
            right_col_rs.sort_unstable();
            right_col_gs.sort_unstable();
            right_col_bs.sort_unstable();
            let mid = total_sampled / 2;
            let med_left = Color32::from_rgb(left_col_rs[mid], left_col_gs[mid], left_col_bs[mid]);
            let med_right =
                Color32::from_rgb(right_col_rs[mid], right_col_gs[mid], right_col_bs[mid]);

            let mut uniform_left = 0usize;
            let mut uniform_right = 0usize;
            let mut y2 = y_start;
            while y2 < y_end {
                let row_off = y2 * w;
                if ScrollCaptureEngine::max_rgb_channel_diff(
                    image.pixels[row_off + x - 1],
                    med_left,
                ) <= 10
                {
                    uniform_left += 1;
                }
                if ScrollCaptureEngine::max_rgb_channel_diff(image.pixels[row_off + x], med_right)
                    <= 10
                {
                    uniform_right += 1;
                }
                y2 += sample_step_y;
            }
            let uniform_line_rows = uniform_left.max(uniform_right);

            let bg_left = ScrollCaptureEngine::estimate_dominant_bg_color_in_rect(
                image,
                x.saturating_sub(28).max(c_min_ix),
                x.saturating_sub(2).max(c_min_ix + 1),
                y_start,
                y_end,
            );
            let bg_right = ScrollCaptureEngine::estimate_dominant_bg_color_in_rect(
                image,
                (x + 2).min(sb_x0),
                (x + 28).min(sb_x0),
                y_start,
                y_end,
            );
            let bg_shift = ScrollCaptureEngine::max_rgb_channel_diff(bg_left, bg_right);

            let has_continuous_border = uniform_line_rows * 100 >= total_sampled * 88
                && edge_rows * 100 >= total_sampled * 85;
            let has_two_pane_bg_shift = bg_shift >= 10 && edge_rows * 100 >= total_sampled * 75;

            if has_continuous_border || has_two_pane_bg_shift {
                return x;
            }
        }

        c_min_ix
    }

    /// Detects whether `phys_point` `[px, py]` lies on a vertical scrollbar (window right-edge or
    /// interior split-pane scrollbar) in `snapshot` and resolves both the scrollbar bounds and its
    /// associated scrollable content pane `[pane_left, track_top, scrollbar_right, track_bottom]`.
    pub fn detect_vertical_scrollbar_pane_at_point(
        snapshot: &FrozenDesktopSnapshot,
        phys_point: [i32; 2],
    ) -> Option<ScrollbarPaneTarget> {
        let vb = &snapshot.virtual_bounds;
        let [px, py] = phys_point;
        if px < vb.min_x || px >= vb.max_x || py < vb.min_y || py >= vb.max_y {
            return None;
        }

        let w = snapshot.image.size[0];
        let h = snapshot.image.size[1];
        if w < 64 || h < 64 || w.checked_mul(h) != Some(snapshot.image.pixels.len()) {
            return None;
        }

        let (content, _, target_hwnd_id) =
            Self::scrollbar_probe_container(snapshot, phys_point, false);
        let VirtualDesktopBounds { min_x: c_min_x, min_y: c_min_y, max_x: c_max_x, max_y: c_max_y } =
            content;

        if py < c_min_y || py >= c_max_y || (px as i64) < (c_min_x as i64 + 48) || px >= c_max_x {
            return None;
        }

        let ix = (((px as i64) - (vb.min_x as i64)).clamp(0, w as i64 - 1)) as usize;
        let iy = (((py as i64) - (vb.min_y as i64)).clamp(0, h as i64 - 1)) as usize;
        let c_min_ix = (((c_min_x as i64) - (vb.min_x as i64)).clamp(0, w as i64)) as usize;
        let c_max_ix = (((c_max_x as i64) - (vb.min_x as i64)).clamp(0, w as i64)) as usize;
        let c_min_iy = (((c_min_y as i64) - (vb.min_y as i64)).clamp(0, h as i64)) as usize;
        let c_max_iy = (((c_max_y as i64) - (vb.min_y as i64)).clamp(0, h as i64)) as usize;

        if c_max_ix <= c_min_ix + 48 || c_max_iy <= c_min_iy + 64 {
            return None;
        }

        let pixels = &snapshot.image.pixels;
        let measure_horizontal_band = |probe_x: usize, probe_y: usize| -> (usize, usize) {
            let p0 = pixels[probe_y * w + probe_x];
            let min_scan_x = probe_x.saturating_sub(28).max(c_min_ix);
            let max_scan_x = (probe_x + 29).min(c_max_ix);
            let mut bx0 = probe_x;
            while bx0 > min_scan_x
                && ScrollCaptureEngine::max_rgb_channel_diff(pixels[probe_y * w + bx0 - 1], p0) <= 9
            {
                bx0 -= 1;
            }
            let mut bx1 = probe_x + 1;
            while bx1 < max_scan_x
                && ScrollCaptureEngine::max_rgb_channel_diff(pixels[probe_y * w + bx1], p0) <= 9
            {
                bx1 += 1;
            }
            (bx0, bx1)
        };

        for dx in [0i32, -1, 1, -2, 2] {
            let cand_x_i64 = ix as i64 + dx as i64;
            if cand_x_i64 < (c_min_ix as i64 + 48) || cand_x_i64 >= c_max_ix as i64 {
                continue;
            }
            let cx = cand_x_i64 as usize;

            // Determine candidate horizontal scrollbar band `[sb_x0 .. sb_x1)`.
            // Require `ix` itself to lie strictly inside `[sb_x0 .. sb_x1)` so clicking outside the
            // scrollbar on adjacent blank space never triggers scrollbar selection.
            let mut band_candidates: Vec<(usize, usize, usize)> = Vec::new();
            let (bx0, bx1) = measure_horizontal_band(cx, iy);
            let bw = bx1.saturating_sub(bx0);
            if (6..=28).contains(&bw) && bx0 >= c_min_ix + 48 && ix >= bx0 && ix < bx1 {
                band_candidates.push((bx0, bx1, iy));
            } else if bw > 28 {
                let p_here = pixels[iy * w + cx];
                let mut probe_y = c_min_iy + 8;
                while probe_y + 8 < c_max_iy {
                    if ScrollCaptureEngine::max_rgb_channel_diff(pixels[probe_y * w + cx], p_here)
                        >= 12
                    {
                        let (tbx0, tbx1) = measure_horizontal_band(cx, probe_y);
                        let tbw = tbx1.saturating_sub(tbx0);
                        if (6..=28).contains(&tbw)
                            && tbx0 >= c_min_ix + 48
                            && ix >= tbx0
                            && ix < tbx1
                        {
                            band_candidates.push((tbx0, tbx1, probe_y));
                            break;
                        }
                    }
                    probe_y += 6;
                }
            }

            for (sb_x0, sb_x1, ref_y) in band_candidates {
                if ix < sb_x0 || ix >= sb_x1 {
                    continue;
                }
                let mid_x = (sb_x0 + sb_x1) / 2;
                let p_ref = pixels[ref_y * w + mid_x];
                let mut seg_y0 = ref_y;
                while seg_y0 > c_min_iy
                    && ScrollCaptureEngine::max_rgb_channel_diff(
                        pixels[(seg_y0 - 1) * w + mid_x],
                        p_ref,
                    ) <= 10
                {
                    seg_y0 -= 1;
                }
                let mut seg_y1 = ref_y + 1;
                while seg_y1 < c_max_iy
                    && ScrollCaptureEngine::max_rgb_channel_diff(pixels[seg_y1 * w + mid_x], p_ref)
                        <= 10
                {
                    seg_y1 += 1;
                }

                let mut track_color_candidates: Vec<Color32> = Vec::new();
                let mut push_unique_candidate = |c: Color32| {
                    if !track_color_candidates.iter().any(|&existing| {
                        ScrollCaptureEngine::max_rgb_channel_diff(existing, c) <= 2
                    }) {
                        track_color_candidates.push(c);
                    }
                };
                if seg_y0 >= c_min_iy + 2 {
                    push_unique_candidate(pixels[(seg_y0 - 2) * w + mid_x]);
                }
                if seg_y0 >= c_min_iy + 4 {
                    push_unique_candidate(pixels[(seg_y0 - 4) * w + mid_x]);
                }
                if seg_y1 + 1 < c_max_iy {
                    push_unique_candidate(pixels[(seg_y1 + 1) * w + mid_x]);
                }
                if seg_y1 + 3 < c_max_iy {
                    push_unique_candidate(pixels[(seg_y1 + 3) * w + mid_x]);
                }
                push_unique_candidate(pixels[iy * w + mid_x]);
                push_unique_candidate(p_ref);
                let span_iy = c_max_iy.saturating_sub(c_min_iy);
                if span_iy >= 64 {
                    for frac in [1usize, 2, 3] {
                        let py_sample = (c_min_iy + (span_iy * frac) / 4).min(c_max_iy - 1);
                        push_unique_candidate(pixels[py_sample * w + mid_x]);
                    }
                }

                let core_x0 = (sb_x0 + 1).min(sb_x1.saturating_sub(1));
                let core_x1 = sb_x1.saturating_sub(1).max(core_x0 + 1);
                let left_outside_x = sb_x0.saturating_sub(3).max(c_min_ix);
                let mut best_for_band: Option<(u32, ScrollbarPaneTarget)> = None;

                for c_track in track_color_candidates {
                    #[derive(Clone, Copy, PartialEq, Eq)]
                    enum RowClass {
                        Track,
                        Thumb,
                        Transition,
                        Invalid,
                    }

                    let has_horizontal_divider_between = |y_above: usize, y_below: usize| -> bool {
                        let check_x0 = sb_x0.saturating_sub(64).max(c_min_ix);
                        if sb_x0 <= check_x0 + 24 {
                            return false;
                        }
                        let above_off = y_above * w;
                        let below_off = y_below * w;
                        if ScrollCaptureEngine::max_rgb_channel_diff(
                            pixels[below_off + mid_x],
                            pixels[above_off + mid_x],
                        ) < 3
                        {
                            return false;
                        }
                        let mut h_step_cols = 0usize;
                        let span = sb_x0 - check_x0;
                        for x in check_x0..sb_x0 {
                            if ScrollCaptureEngine::max_rgb_channel_diff(
                                pixels[below_off + x],
                                pixels[above_off + x],
                            ) >= 12
                            {
                                h_step_cols += 1;
                            }
                        }
                        h_step_cols * 100 >= span * 80
                    };

                    let classify_row = |y: usize| -> RowClass {
                        let row_off = y * w;
                        let p_mid = pixels[row_off + mid_x];
                        for x in core_x0..core_x1 {
                            if ScrollCaptureEngine::max_rgb_channel_diff(pixels[row_off + x], p_mid)
                                > 18
                            {
                                return RowClass::Invalid;
                            }
                        }

                        let diff_track = ScrollCaptureEngine::max_rgb_channel_diff(p_mid, c_track);
                        if diff_track <= 10 {
                            RowClass::Track
                        } else if diff_track >= 12 {
                            let p_left_out = pixels[row_off + left_outside_x];
                            if ScrollCaptureEngine::max_rgb_channel_diff(p_left_out, p_mid) >= 10 {
                                RowClass::Thumb
                            } else {
                                RowClass::Invalid
                            }
                        } else {
                            RowClass::Transition
                        }
                    };

                    let mut track_y0 = iy;
                    let mut invalid_run = 0usize;
                    let mut y_up = iy;
                    while y_up > c_min_iy {
                        y_up -= 1;
                        if has_horizontal_divider_between(y_up, y_up + 1) {
                            break;
                        }
                        match classify_row(y_up) {
                            RowClass::Track | RowClass::Thumb => {
                                invalid_run = 0;
                                track_y0 = y_up;
                            }
                            RowClass::Transition => {
                                invalid_run += 1;
                                if invalid_run > 3 {
                                    break;
                                }
                            }
                            RowClass::Invalid => {
                                invalid_run += 1;
                                if invalid_run > 2 {
                                    break;
                                }
                            }
                        }
                    }

                    let mut track_y1 = iy + 1;
                    invalid_run = 0;
                    let mut y_dn = iy + 1;
                    while y_dn < c_max_iy {
                        if has_horizontal_divider_between(y_dn - 1, y_dn) {
                            break;
                        }
                        match classify_row(y_dn) {
                            RowClass::Track | RowClass::Thumb => {
                                invalid_run = 0;
                                track_y1 = y_dn + 1;
                            }
                            RowClass::Transition => {
                                invalid_run += 1;
                                if invalid_run > 3 {
                                    break;
                                }
                            }
                            RowClass::Invalid => {
                                invalid_run += 1;
                                if invalid_run > 2 {
                                    break;
                                }
                            }
                        }
                        y_dn += 1;
                    }

                    let track_h = track_y1.saturating_sub(track_y0);
                    if track_h < 64 {
                        continue;
                    }

                    // Collect `Track` and `Thumb` row statistics and transition count across `[track_y0 .. track_y1)`.
                    let mut track_rows = 0usize;
                    let mut thumb_rows = 0usize;
                    let mut state_transitions = 0usize;
                    let mut last_primary_class: Option<RowClass> = None;
                    let mut raw_thumb_runs: Vec<(usize, usize)> = Vec::new();
                    let mut cur_thumb_start: Option<usize> = None;

                    for y in track_y0..track_y1 {
                        match classify_row(y) {
                            RowClass::Track => {
                                track_rows += 1;
                                if last_primary_class == Some(RowClass::Thumb) {
                                    state_transitions += 1;
                                }
                                last_primary_class = Some(RowClass::Track);
                                if let Some(s) = cur_thumb_start.take() {
                                    raw_thumb_runs.push((s, y));
                                }
                            }
                            RowClass::Thumb => {
                                thumb_rows += 1;
                                if last_primary_class == Some(RowClass::Track) {
                                    state_transitions += 1;
                                }
                                last_primary_class = Some(RowClass::Thumb);
                                if cur_thumb_start.is_none() {
                                    cur_thumb_start = Some(y);
                                }
                            }
                            RowClass::Transition | RowClass::Invalid => {
                                if let Some(s) = cur_thumb_start.take() {
                                    raw_thumb_runs.push((s, y));
                                }
                            }
                        }
                    }
                    if let Some(s) = cur_thumb_start.take() {
                        raw_thumb_runs.push((s, track_y1));
                    }

                    // Allow `state_transitions` in `1..=10`:
                    // - `state_transitions >= 2`: thumb is in the interior of the track (`Track -> Thumb -> Track`).
                    // - `state_transitions == 1`: thumb is at the very top (`Thumb -> Track`) or very bottom
                    // (`Track -> Thumb`) of the scrollbar range.
                    if track_rows < 12
                        || thumb_rows < 14
                        || !(1..=10).contains(&state_transitions)
                        || (track_rows + thumb_rows) * 100 < track_h * 85
                    {
                        continue;
                    }

                    // Merge thumb runs separated by `<= 3`px (e.g. classic Win32 grip lines on thumb).
                    let mut merged_runs: Vec<(usize, usize)> = Vec::new();
                    for (r0, r1) in raw_thumb_runs {
                        if let Some(last) = merged_runs.last_mut()
                            && r0 <= last.1 + 3
                        {
                            last.1 = r1;
                            continue;
                        }
                        merged_runs.push((r0, r1));
                    }

                    // Ignore optional `<= 18px` top/bottom arrow button caps at the extreme ends of the track.
                    let interior_runs: Vec<(usize, usize)> = merged_runs
                        .iter()
                        .copied()
                        .filter(|&(r0, r1)| {
                            let len = r1.saturating_sub(r0);
                            let is_top_cap = r0 <= track_y0 + 2 && len <= 18;
                            let is_bot_cap = r1 + 2 >= track_y1 && len <= 18;
                            !is_top_cap && !is_bot_cap && len >= 6
                        })
                        .collect();

                    if interior_runs.len() != 1 {
                        continue;
                    }
                    let (thumb_y0, thumb_y1) = interior_runs[0];
                    let thumb_h = thumb_y1.saturating_sub(thumb_y0);
                    let is_interior_thumb =
                        state_transitions >= 2 && thumb_y0 > track_y0 && thumb_y1 < track_y1;
                    let max_thumb_pct = if is_interior_thumb { 88 } else { 75 };
                    if thumb_y0 < track_y0
                        || thumb_y1 > track_y1
                        || thumb_h < 14
                        || thumb_h * 100 > track_h * max_thumb_pct
                    {
                        continue;
                    }

                    // Verify right boundary alignment: either near the window's right edge (`sb_x1 + 28 >= c_max_ix`)
                    // or bounded on its right by an interior vertical pane divider.
                    let is_right_window_edge = sb_x1 + 28 >= c_max_ix;
                    if !is_right_window_edge {
                        let mut right_edge_rows = 0usize;
                        let mut sampled = 0usize;
                        let step_y = (track_h / 48).max(1);
                        let mut y = track_y0;
                        while y < track_y1 {
                            let row_off = y * w;
                            let mut has_step = false;
                            let max_rx = (sb_x1 + 6).min(c_max_ix);
                            for rx in sb_x1.max(1)..max_rx {
                                if ScrollCaptureEngine::max_rgb_channel_diff(
                                    pixels[row_off + rx],
                                    pixels[row_off + rx - 1],
                                ) >= 10
                                {
                                    has_step = true;
                                    break;
                                }
                            }
                            if has_step {
                                right_edge_rows += 1;
                            }
                            sampled += 1;
                            y += step_y;
                        }
                        if sampled == 0 || right_edge_rows * 100 < sampled * 60 {
                            continue;
                        }
                    }

                    let pane_left_ix = ScrollCaptureEngine::resolve_associated_pane_left_ix(
                        &snapshot.image,
                        c_min_ix,
                        sb_x0,
                        track_y0,
                        track_y1,
                    );
                    let pane_right_ix = sb_x1;

                    if pane_right_ix <= pane_left_ix + (MIN_SNIP_CROP_DIMENSION as usize) {
                        continue;
                    }

                    let scrollbar_bounds = VirtualDesktopBounds {
                        min_x: vb.min_x.saturating_add(sb_x0 as i32),
                        min_y: vb.min_y.saturating_add(track_y0 as i32),
                        max_x: vb.min_x.saturating_add(sb_x1 as i32),
                        max_y: vb.min_y.saturating_add(track_y1 as i32),
                    };
                    let thumb_bounds = VirtualDesktopBounds {
                        min_x: vb.min_x.saturating_add(sb_x0 as i32),
                        min_y: vb.min_y.saturating_add(thumb_y0 as i32),
                        max_x: vb.min_x.saturating_add(sb_x1 as i32),
                        max_y: vb.min_y.saturating_add(thumb_y1 as i32),
                    };
                    let pane_bounds = VirtualDesktopBounds {
                        min_x: vb.min_x.saturating_add(pane_left_ix as i32),
                        min_y: vb.min_y.saturating_add(track_y0 as i32),
                        max_x: vb.min_x.saturating_add(pane_right_ix as i32),
                        max_y: vb.min_y.saturating_add(track_y1 as i32),
                    };

                    let candidate_target = ScrollbarPaneTarget {
                        scrollbar_bounds,
                        thumb_bounds,
                        pane_bounds,
                        target_hwnd_id,
                    };
                    let priority = if is_interior_thumb {
                        thumb_h as u32
                    } else {
                        10_000u32.saturating_add(thumb_h as u32)
                    };
                    let should_take = match &best_for_band {
                        None => true,
                        Some((best_p, _)) => priority < *best_p,
                    };
                    if should_take {
                        best_for_band = Some((priority, candidate_target));
                    }
                }

                if let Some((_, target)) = best_for_band {
                    return Some(target);
                }
            }
        }

        None
    }

    /// Detects whether a narrow vertical selection strip `strip_bounds` (`width <= 36px, height >= 24px`)
    /// was drawn over a vertical scrollbar and resolves its associated scrollable pane.
    pub fn detect_vertical_scrollbar_pane_in_strip(
        snapshot: &FrozenDesktopSnapshot,
        strip_bounds: &VirtualDesktopBounds,
    ) -> Option<ScrollbarPaneTarget> {
        let strip_w = strip_bounds.width();
        let strip_h = strip_bounds.height();
        if strip_w == 0 || strip_w > 36 || strip_h < 24 {
            return None;
        }
        let center_x = strip_bounds.min_x.saturating_add((strip_w as i32) / 2);
        let mut candidate_xs = vec![center_x];
        let mut scan_x = strip_bounds.min_x.saturating_add(2);
        while scan_x < strip_bounds.max_x {
            if scan_x != center_x {
                candidate_xs.push(scan_x);
            }
            scan_x = scan_x.saturating_add(4);
        }

        for frac_num in [2i32, 1, 3] {
            let probe_y =
                strip_bounds.min_y.saturating_add(((strip_h as i64 * frac_num as i64) / 4) as i32);
            for &probe_x in &candidate_xs {
                if let Some(target) = ScrollCaptureEngine::detect_vertical_scrollbar_pane_at_point(
                    snapshot,
                    [probe_x, probe_y],
                ) {
                    return Some(target);
                }
            }
        }
        None
    }

    /// Resolves a `ScrollbarPaneTarget` at `phys_point` (`[px, py]`), first running exact pixel track/thumb
    /// detection (`detect_vertical_scrollbar_pane_at_point`) and, when `allow_near_edge_fallback == true`
    /// (explicit `SnipSelectionPurpose::ScrollCaptureScrollbar` mode), falling back to a right-edge or
    /// split-pane-divider scrollbar strip (`<= 42px` from window/container right edge or `<= 24px` left of
    /// a persistent vertical pane divider) so custom-styled, low-contrast, or overlay scrollbars are always
    /// selectable.
    pub fn resolve_scrollbar_pane_at_click_or_fallback(
        snapshot: &FrozenDesktopSnapshot,
        phys_point: [i32; 2],
        allow_near_edge_fallback: bool,
    ) -> Option<ScrollbarPaneTarget> {
        if let Some(exact) =
            ScrollCaptureEngine::detect_vertical_scrollbar_pane_at_point(snapshot, phys_point)
        {
            return Some(exact);
        }
        if !allow_near_edge_fallback {
            return None;
        }

        let [px, py] = phys_point;
        for dx in [-3i32, 3, -6, 6, -10, 10] {
            if let Some(near) = ScrollCaptureEngine::detect_vertical_scrollbar_pane_at_point(
                snapshot,
                [px + dx, py],
            ) {
                return Some(near);
            }
        }

        let vb = &snapshot.virtual_bounds;
        if px < vb.min_x || px >= vb.max_x || py < vb.min_y || py >= vb.max_y {
            return None;
        }
        let w = snapshot.image.size[0];
        let h = snapshot.image.size[1];
        if w < 64 || h < 64 || w.checked_mul(h) != Some(snapshot.image.pixels.len()) {
            return None;
        }

        let (content, container, target_hwnd_id) =
            Self::scrollbar_probe_container(snapshot, phys_point, true);
        let VirtualDesktopBounds { min_x: c_min_x, min_y: c_min_y, max_x: c_max_x, max_y: c_max_y } =
            content;

        if py < c_min_y || py >= c_max_y || px < c_min_x + 48 || px >= container.max_x {
            return None;
        }

        let ix = (((px as i64) - (vb.min_x as i64)).clamp(0, w as i64 - 1)) as usize;
        let iy = (((py as i64) - (vb.min_y as i64)).clamp(0, h as i64 - 1)) as usize;
        let c_min_ix = (((c_min_x as i64) - (vb.min_x as i64)).clamp(0, w as i64)) as usize;
        let c_max_ix = (((c_max_x as i64) - (vb.min_x as i64)).clamp(0, w as i64)) as usize;
        let c_min_iy = (((c_min_y as i64) - (vb.min_y as i64)).clamp(0, h as i64)) as usize;
        let c_max_iy = (((c_max_y as i64) - (vb.min_y as i64)).clamp(0, h as i64)) as usize;

        if c_max_ix <= c_min_ix + 64 || c_max_iy <= c_min_iy + 64 {
            return None;
        }

        // Check if click is within `<= 42px` of the container's right edge.
        let sb_x1_opt = if ix + 42 >= c_max_ix {
            Some(c_max_ix)
        } else {
            // Or within `<= 24px` to the left of a persistent interior vertical divider.
            let mut found_div = None;
            let max_probe_x = (ix + 24).min(c_max_ix);
            let step_y = ((c_max_iy - c_min_iy) / 48).max(1);
            for cand_div_x in (ix + 1)..=max_probe_x {
                let mut edge_rows = 0usize;
                let mut sampled = 0usize;
                let mut y = c_min_iy + 8;
                while y + 8 < c_max_iy {
                    let row_off = y * w;
                    if ScrollCaptureEngine::max_rgb_channel_diff(
                        snapshot.image.pixels[row_off + cand_div_x],
                        snapshot.image.pixels[row_off + cand_div_x - 1],
                    ) >= 10
                    {
                        edge_rows += 1;
                    }
                    sampled += 1;
                    y += step_y;
                }
                if sampled > 0 && edge_rows * 100 >= sampled * 75 {
                    found_div = Some(cand_div_x);
                    break;
                }
            }
            found_div
        };

        let sb_x1 = sb_x1_opt?;
        let sb_x0 = sb_x1.saturating_sub(16).max(c_min_ix + 48);
        if sb_x1 <= sb_x0 + 4 {
            return None;
        }
        let track_y0 = c_min_iy;
        let track_y1 = c_max_iy;
        let pane_left_ix = ScrollCaptureEngine::resolve_associated_pane_left_ix(
            &snapshot.image,
            c_min_ix,
            sb_x0,
            track_y0,
            track_y1,
        );
        if sb_x1 <= pane_left_ix + (MIN_SNIP_CROP_DIMENSION as usize) {
            return None;
        }
        let thumb_y0 = iy
            .max(track_y0.saturating_add(30))
            .saturating_sub(24)
            .clamp(track_y0.saturating_add(6), track_y1.saturating_sub(16));
        let thumb_y1 = (thumb_y0 + 48).min(track_y1);

        Some(ScrollbarPaneTarget {
            scrollbar_bounds: VirtualDesktopBounds {
                min_x: vb.min_x.saturating_add(sb_x0 as i32),
                min_y: vb.min_y.saturating_add(track_y0 as i32),
                max_x: vb.min_x.saturating_add(sb_x1 as i32),
                max_y: vb.min_y.saturating_add(track_y1 as i32),
            },
            thumb_bounds: VirtualDesktopBounds {
                min_x: vb.min_x.saturating_add(sb_x0 as i32),
                min_y: vb.min_y.saturating_add(thumb_y0 as i32),
                max_x: vb.min_x.saturating_add(sb_x1 as i32),
                max_y: vb.min_y.saturating_add(thumb_y1 as i32),
            },
            pane_bounds: VirtualDesktopBounds {
                min_x: vb.min_x.saturating_add(pane_left_ix as i32),
                min_y: vb.min_y.saturating_add(track_y0 as i32),
                max_x: vb.min_x.saturating_add(sb_x1 as i32),
                max_y: vb.min_y.saturating_add(track_y1 as i32),
            },
            target_hwnd_id,
        })
    }
}

/// Geometry of the 4 click-through hollow cyan (`#00E5FF`) border bars (`2px` thick, `3px` outside
/// `capture_bounds`) and status banner window (`y - 42` or `y + h + 10`) used during manual scroll
/// capture (`CreateHollowScrollFrame` in `SoulSnip.ahk:2462`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HollowScrollFrameGeometry {
    pub capture_bounds: VirtualDesktopBounds,
    pub top_bar: VirtualDesktopBounds,
    pub bottom_bar: VirtualDesktopBounds,
    pub left_bar: VirtualDesktopBounds,
    pub right_bar: VirtualDesktopBounds,
    pub banner_bounds: VirtualDesktopBounds,
}

impl ScrollCaptureEngine {
    /// Computes the exact exterior coordinates for the 4 hollow cyan border bars and status banner so
    /// no indicator pixel ever overlaps `capture_bounds` during GDI `BitBlt` sampling.
    pub fn compute_hollow_scroll_frame_geometry(
        capture_bounds: &VirtualDesktopBounds,
        virtual_bounds: &VirtualDesktopBounds,
    ) -> HollowScrollFrameGeometry {
        let thick = 2i32;
        let pad = 3i32;
        let x = capture_bounds.min_x;
        let y = capture_bounds.min_y;
        let w = capture_bounds.width() as i32;
        let h = capture_bounds.height() as i32;

        let top_bar = VirtualDesktopBounds {
            min_x: x - pad,
            min_y: y - pad,
            max_x: x + w + pad,
            max_y: y - pad + thick,
        };
        let bottom_bar = VirtualDesktopBounds {
            min_x: x - pad,
            min_y: y + h + pad - thick,
            max_x: x + w + pad,
            max_y: y + h + pad,
        };
        let left_bar = VirtualDesktopBounds {
            min_x: x - pad,
            min_y: y - pad,
            max_x: x - pad + thick,
            max_y: y + h + pad,
        };
        let right_bar = VirtualDesktopBounds {
            min_x: x + w + pad - thick,
            min_y: y - pad,
            max_x: x + w + pad,
            max_y: y + h + pad,
        };

        let banner_y = if y - 42 >= virtual_bounds.min_y + 6 { y - 42 } else { y + h + 10 };
        let banner_x = x.max(virtual_bounds.min_x + 8);
        let banner_bounds = VirtualDesktopBounds {
            min_x: banner_x,
            min_y: banner_y,
            max_x: banner_x + 640,
            max_y: banner_y + 30,
        };

        HollowScrollFrameGeometry {
            capture_bounds: *capture_bounds,
            top_bar,
            bottom_bar,
            left_bar,
            right_bar,
            banner_bounds,
        }
    }

    /// Detects stationary top header and bottom footer row counts `(top_static, bottom_static)` across all
    /// moving slice transitions so sticky chrome is stripped before correlation and re-attached once at
    /// the very top/bottom of the stitched canvas (`_detect_static_top_bottom_rows` in `scrolling_capture.py`).
    pub fn detect_static_top_bottom_rows(frames: &[ColorImage]) -> (usize, usize) {
        if frames.len() < 2 {
            return (0, 0);
        }
        let w = frames[0].size[0];
        let h = frames[0].size[1];
        if w < 28 || h < 64 {
            return (0, 0);
        }
        let x0 = ((w * 8) / 100).max(8).min(w.saturating_sub(2));
        let x1 =
            w.saturating_sub(((w * 8) / 100).max(SCROLLBAR_RIGHT_MASK_PX as usize)).max(x0 + 1);
        let span_x = (x1 - x0) as f32 * 3.0;

        let mid_y0 = h / 4;
        let mid_y1 = ((h * 3) / 4).max(mid_y0 + 1);
        let mut moving_pairs: Vec<(usize, usize)> = Vec::new();
        for i in 0..(frames.len() - 1) {
            let a = &frames[i];
            let b = &frames[i + 1];
            if a.size != [w, h] || b.size != [w, h] {
                continue;
            }
            let mut mid_diff_sum: u64 = 0;
            for y in mid_y0..mid_y1 {
                let row_off = y * w;
                for x in x0..x1 {
                    let pa = a.pixels[row_off + x];
                    let pb = b.pixels[row_off + x];
                    mid_diff_sum += (pa.r() as i32 - pb.r() as i32).unsigned_abs() as u64;
                    mid_diff_sum += (pa.g() as i32 - pb.g() as i32).unsigned_abs() as u64;
                    mid_diff_sum += (pa.b() as i32 - pb.b() as i32).unsigned_abs() as u64;
                }
            }
            let mid_mae = mid_diff_sum as f32 / (((mid_y1 - mid_y0) as f32) * span_x);
            if mid_mae > 1.5 {
                moving_pairs.push((i, i + 1));
            }
        }

        if moving_pairs.is_empty() {
            return (0, 0);
        }

        let mut row_max_diffs = vec![0.0f32; h];
        for &(ia, ib) in &moving_pairs {
            let a = &frames[ia];
            let b = &frames[ib];
            for (y, row_max_diff) in row_max_diffs.iter_mut().enumerate() {
                let row_off = y * w;
                let mut row_sum: u64 = 0;
                for x in x0..x1 {
                    let pa = a.pixels[row_off + x];
                    let pb = b.pixels[row_off + x];
                    row_sum += (pa.r() as i32 - pb.r() as i32).unsigned_abs() as u64;
                    row_sum += (pa.g() as i32 - pb.g() as i32).unsigned_abs() as u64;
                    row_sum += (pa.b() as i32 - pb.b() as i32).unsigned_abs() as u64;
                }
                let row_mae = row_sum as f32 / span_x;
                *row_max_diff = row_max_diff.max(row_mae);
            }
        }

        let max_top = (h * 35) / 100;
        let mut top_static = 0usize;
        for &row_max_diff in row_max_diffs.iter().take(max_top) {
            if row_max_diff < 2.2 {
                top_static += 1;
            } else {
                break;
            }
        }

        let max_bottom = (h * 35) / 100;
        let mut bottom_static = 0usize;
        for i in 0..max_bottom {
            if row_max_diffs[h - 1 - i] < 2.2 {
                bottom_static += 1;
            } else {
                break;
            }
        }

        if h.saturating_sub(top_static + bottom_static) < 50 {
            return (0, 0);
        }
        (top_static, bottom_static)
    }

    /// Estimates the dominant RGB background color `[R, G, B]` of `slice` across columns `x0..x1`
    /// using per-channel median sampling.
    fn estimate_dominant_bg_color(slice: &ColorImage, x0: usize, x1: usize) -> Color32 {
        let w = slice.size[0];
        let h = slice.size[1];
        if w == 0 || h == 0 || x1 <= x0 {
            return Color32::WHITE;
        }
        let step_y = (h / 32).max(1);
        let step_x = ((x1 - x0) / 32).max(1);
        let mut rs = Vec::new();
        let mut gs = Vec::new();
        let mut bs = Vec::new();
        let mut y = 0usize;
        while y < h {
            let row_off = y * w;
            let mut x = x0;
            while x < x1 {
                let p = slice.pixels[row_off + x];
                rs.push(p.r());
                gs.push(p.g());
                bs.push(p.b());
                x += step_x;
            }
            y += step_y;
        }
        if rs.is_empty() {
            return Color32::WHITE;
        }
        rs.sort_unstable();
        gs.sort_unstable();
        bs.sort_unstable();
        let mid = rs.len() / 2;
        Color32::from_rgb(rs[mid], gs[mid], bs[mid])
    }

    /// Computes the signed vertical viewport displacement `(dy, combined_score)` between `prev` and `curr`
    /// (`dy > 0` when scrolling down, `dy < 0` when scrolling up, `dy == 0` when stationary) using
    /// 32-bin horizontal downsampling, informative-row weighting (`std > 3.0`), and top-12 foreground
    /// pixel verification (`_find_bidirectional_viewport_displacement` in `scrolling_capture.py`).
    pub fn find_bidirectional_viewport_displacement(
        prev: &ColorImage,
        curr: &ColorImage,
        right_mask_px: u32,
    ) -> Option<(i32, f32)> {
        let w = prev.size[0];
        let h = prev.size[1];
        if w == 0 || h < MIN_SNIP_CROP_DIMENSION as usize || curr.size != [w, h] {
            return None;
        }

        let right_mask = super::scrollbar::clamped_right_scrollbar_mask_px(w, right_mask_px);
        let inner_x0 = 1usize.min(w.saturating_sub(1));
        let x0 = if w >= 48 { 16usize.min(w / 12) } else { inner_x0 };
        let full_x1 = w.saturating_sub(right_mask).max(x0 + 1);
        let primary_x1 = if w >= 96 { ((w * 65) / 100).max(x0 + 8).min(full_x1) } else { full_x1 };

        // Verify stationarity (`dy == 0`) across the entire inner width `inner_x0..full_x1` at native pixel
        // resolution so moving content in the rightmost third
        // or narrow columns can never be misclassified as stationary by coarse sub-band sampling.
        {
            let inner_w = full_x1.saturating_sub(inner_x0).max(1);
            let mut diff_sum = 0u64;
            let mut max_channel_diff = 0u8;
            for y in 0..h {
                let row_off = y * w;
                for x in inner_x0..full_x1 {
                    let pa = prev.pixels[row_off + x];
                    let ca = curr.pixels[row_off + x];
                    let dr = pa.r().abs_diff(ca.r());
                    let dg = pa.g().abs_diff(ca.g());
                    let db = pa.b().abs_diff(ca.b());
                    max_channel_diff = max_channel_diff.max(dr).max(dg).max(db);
                    diff_sum += (dr as u64) + (dg as u64) + (db as u64);
                }
            }
            let full_stat_mae = (diff_sum as f32) / ((h * inner_w * 3) as f32);
            if max_channel_diff <= 4 && full_stat_mae <= 0.5 {
                return Some((0, full_stat_mae));
            }
        }

        let eval_x_band = |band_x0: usize, band_x1: usize| -> Option<(i32, f32)> {
            let span_w = band_x1.saturating_sub(band_x0).max(1);
            let num_bins = 32usize.min(span_w).max(1);
            let bin_w = (span_w / num_bins).max(1);

            let build_downsampled = |img: &ColorImage| -> (Vec<[f32; 3]>, Vec<bool>) {
                let mut small = vec![[0.0f32; 3]; h * num_bins];
                let mut informative = vec![false; h];
                let inv_bin_w = 1.0 / (bin_w as f32);
                let inv_row_samples = 1.0 / ((num_bins * 3) as f32);

                for y in 0..h {
                    let row_off = y * w;
                    let mut row_sum = 0.0f32;
                    let mut row_sq_sum = 0.0f32;
                    for b in 0..num_bins {
                        let bx0 = band_x0 + b * bin_w;
                        let bx1 = bx0 + bin_w;
                        let mut sr = 0u32;
                        let mut sg = 0u32;
                        let mut sb = 0u32;
                        for x in bx0..bx1 {
                            let p = img.pixels[row_off + x];
                            sr += p.r() as u32;
                            sg += p.g() as u32;
                            sb += p.b() as u32;
                        }
                        let mr = sr as f32 * inv_bin_w;
                        let mg = sg as f32 * inv_bin_w;
                        let mb = sb as f32 * inv_bin_w;
                        small[y * num_bins + b] = [mr, mg, mb];
                        row_sum += mr + mg + mb;
                        row_sq_sum += mr * mr + mg * mg + mb * mb;
                    }
                    let mean = row_sum * inv_row_samples;
                    let var = (row_sq_sum * inv_row_samples - mean * mean).max(0.0);
                    informative[y] = var.sqrt() > 3.0;
                }
                (small, informative)
            };

            let (prev_small, prev_info) = build_downsampled(prev);
            let (curr_small, curr_info) = build_downsampled(curr);
            let prev_info_total = prev_info.iter().filter(|&&b| b).count();
            let curr_info_total = curr_info.iter().filter(|&&b| b).count();
            let has_features = prev_info_total >= 3 && curr_info_total >= 3;
            let min_req_info = (prev_info_total.min(curr_info_total) / 4).clamp(2, 10);

            let row_bin_mae = |py: usize, cy: usize| -> f32 {
                let p_base = py * num_bins;
                let c_base = cy * num_bins;
                let mut s = 0.0f32;
                for b in 0..num_bins {
                    let pa = prev_small[p_base + b];
                    let ca = curr_small[c_base + b];
                    s += (pa[0] - ca[0]).abs() + (pa[1] - ca[1]).abs() + (pa[2] - ca[2]).abs();
                }
                s / ((num_bins * 3) as f32)
            };

            let min_overlap = ((h * 15) / 100).max(16).min(h.saturating_sub(4));
            if h <= min_overlap + 4 {
                return None;
            }
            let max_disp = (h - min_overlap) as i32;
            let min_disp = 4i32.min(max_disp);

            // (base_score, dy, info_mae, total_mae)
            let mut candidates: Vec<(f32, i32, f32, f32)> = Vec::new();

            let mut eval_dy = |dy: i32| {
                let abs_dy = dy.unsigned_abs() as usize;
                let overlap_h = h - abs_dy;
                let (p_y0, c_y0) = if dy > 0 { (abs_dy, 0usize) } else { (0usize, abs_dy) };

                let mut total_sum = 0.0f32;
                let mut info_sum = 0.0f32;
                let mut info_count = 0usize;

                for r in 0..overlap_h {
                    let d = row_bin_mae(p_y0 + r, c_y0 + r);
                    total_sum += d;
                    if prev_info[p_y0 + r] || curr_info[c_y0 + r] {
                        info_sum += d;
                        info_count += 1;
                    }
                }

                let total_mae = total_sum / (overlap_h as f32);
                if has_features {
                    if info_count < min_req_info {
                        return;
                    }
                    let info_mae = info_sum / (info_count as f32);
                    if info_mae <= 6.5 && total_mae <= 5.0 {
                        let score = info_mae + 0.25 * total_mae + 0.002 * (abs_dy as f32);
                        candidates.push((score, dy, info_mae, total_mae));
                    }
                } else if (abs_dy as f32) < (h as f32 * 0.65) && total_mae <= 4.0 {
                    let score = total_mae + 0.002 * (abs_dy as f32);
                    candidates.push((score, dy, total_mae, total_mae));
                }
            };

            for dy in min_disp..=max_disp {
                eval_dy(dy);
            }
            for dy in (-max_disp)..=(-min_disp) {
                eval_dy(dy);
            }

            if candidates.is_empty() {
                return None;
            }

            candidates.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
            let bg = ScrollCaptureEngine::estimate_dominant_bg_color(prev, band_x0, band_x1);
            let bg_r = bg.r() as i32;
            let bg_g = bg.g() as i32;
            let bg_b = bg.b() as i32;

            let mut best_verified: Option<(i32, f32)> = None;
            for &(base_score, dy, _info_mae, _total_mae) in candidates.iter().take(12) {
                let abs_dy = dy.unsigned_abs() as usize;
                let overlap_h = h - abs_dy;
                let (p_y0, c_y0) = if dy > 0 { (abs_dy, 0usize) } else { (0usize, abs_dy) };

                let mut fg_diff_sum: u64 = 0;
                let mut fg_count: usize = 0;
                for r in 0..overlap_h {
                    let p_row = (p_y0 + r) * w;
                    let c_row = (c_y0 + r) * w;
                    for x in band_x0..band_x1 {
                        let pa = prev.pixels[p_row + x];
                        let ca = curr.pixels[c_row + x];
                        let p_fg = (pa.r() as i32 - bg_r).abs() > 15
                            || (pa.g() as i32 - bg_g).abs() > 15
                            || (pa.b() as i32 - bg_b).abs() > 15;
                        let c_fg = (ca.r() as i32 - bg_r).abs() > 15
                            || (ca.g() as i32 - bg_g).abs() > 15
                            || (ca.b() as i32 - bg_b).abs() > 15;
                        if p_fg || c_fg {
                            fg_diff_sum += (pa.r() as i32 - ca.r() as i32).unsigned_abs() as u64;
                            fg_diff_sum += (pa.g() as i32 - ca.g() as i32).unsigned_abs() as u64;
                            fg_diff_sum += (pa.b() as i32 - ca.b() as i32).unsigned_abs() as u64;
                            fg_count += 1;
                        }
                    }
                }

                if fg_count < 15 {
                    continue;
                }

                let fg_mae = (fg_diff_sum as f32) / ((fg_count * 3) as f32);

                if fg_mae > 18.0 {
                    continue;
                }
                let combined = base_score + 0.15 * fg_mae;
                match best_verified {
                    None => best_verified = Some((dy, combined)),
                    Some((_, best_c)) if combined < best_c => best_verified = Some((dy, combined)),
                    _ => {}
                }
            }

            best_verified
        };

        if let Some(primary) = eval_x_band(x0, primary_x1) {
            return Some(primary);
        }
        if full_x1 > primary_x1 + 4 {
            if let Some(full) = eval_x_band(inner_x0, full_x1) {
                return Some(full);
            }
            if full_x1 > primary_x1 + 8
                && let Some(right_band) = eval_x_band(primary_x1, full_x1)
            {
                return Some(right_band);
            }
        }
        None
    }

    /// Validates whether placing `curr_slice` at global vertical position `cand_y` is consistent with
    /// all previously accepted overlapping slices on the global canvas (`_validate_canvas_consistency`
    /// in `scrolling_capture.py`).
    fn validate_canvas_consistency(
        work_slices: &[ColorImage],
        accepted: &[(usize, i32)],
        curr_slice: &ColorImage,
        cand_y: i32,
        right_mask_px: u32,
    ) -> bool {
        let w = curr_slice.size[0];
        let h = curr_slice.size[1] as i32;
        let right_mask = super::scrollbar::clamped_right_scrollbar_mask_px(w, right_mask_px);
        let inner_x0 = 1usize.min(w.saturating_sub(1));
        let full_x1 = w.saturating_sub(right_mask).max(inner_x0 + 1);
        let primary_x0 = if w >= 48 { 16usize.min(w / 12) } else { inner_x0 };
        let primary_x1 =
            if w >= 96 { ((w * 65) / 100).max(primary_x0 + 8).min(full_x1) } else { full_x1 };

        let eval_band = |band_x0: usize, band_x1: usize| -> (bool, bool) {
            if band_x1 <= band_x0 {
                return (false, false);
            }
            let bg = ScrollCaptureEngine::estimate_dominant_bg_color(curr_slice, band_x0, band_x1);
            let bg_r = bg.r() as i32;
            let bg_g = bg.g() as i32;
            let bg_b = bg.b() as i32;

            let mut checked = 0usize;
            let mut saw_fg_features = false;
            for &(prev_idx, prev_y) in accepted.iter().rev() {
                let ov_y0 = prev_y.max(cand_y);
                let ov_y1 = (prev_y + h).min(cand_y + h);
                if ov_y1 - ov_y0 < 16 {
                    continue;
                }
                checked += 1;
                if checked > 3 {
                    break;
                }

                let prev_slice = &work_slices[prev_idx];
                let ov_h = (ov_y1 - ov_y0) as usize;
                let p_start = (ov_y0 - prev_y) as usize;
                let c_start = (ov_y0 - cand_y) as usize;

                let mut px_diffs = Vec::with_capacity(ov_h * (band_x1 - band_x0));
                let mut fg_diffs = Vec::new();

                for r in 0..ov_h {
                    let p_row = (p_start + r) * w;
                    let c_row = (c_start + r) * w;
                    for x in band_x0..band_x1 {
                        let pa = prev_slice.pixels[p_row + x];
                        let ca = curr_slice.pixels[c_row + x];
                        let d = ((pa.r() as i32 - ca.r() as i32).abs()
                            + (pa.g() as i32 - ca.g() as i32).abs()
                            + (pa.b() as i32 - ca.b() as i32).abs())
                            as f32
                            / 3.0;
                        px_diffs.push(d);

                        let is_fg = (pa.r() as i32 - bg_r).abs() > 15
                            || (pa.g() as i32 - bg_g).abs() > 15
                            || (pa.b() as i32 - bg_b).abs() > 15
                            || (ca.r() as i32 - bg_r).abs() > 15
                            || (ca.g() as i32 - bg_g).abs() > 15
                            || (ca.b() as i32 - bg_b).abs() > 15;
                        if is_fg {
                            fg_diffs.push(d);
                        }
                    }
                }

                if fg_diffs.len() >= 15 {
                    saw_fg_features = true;
                }

                if !px_diffs.is_empty() {
                    px_diffs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                    let p85_idx = ((px_diffs.len() * 85) / 100).min(px_diffs.len() - 1);
                    if px_diffs[p85_idx] > 10.0 {
                        return (false, saw_fg_features);
                    }
                }
                if fg_diffs.len() >= 40 {
                    fg_diffs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                    let p85_idx = ((fg_diffs.len() * 85) / 100).min(fg_diffs.len() - 1);
                    if fg_diffs[p85_idx] > 14.0 {
                        return (false, saw_fg_features);
                    }
                }
            }

            (accepted.is_empty() || checked > 0, saw_fg_features)
        };

        let (primary_ok, primary_has_fg) = eval_band(primary_x0, primary_x1);
        if primary_has_fg || full_x1 <= primary_x1 + 4 {
            primary_ok
        } else {
            eval_band(inner_x0, full_x1).0
        }
    }

    /// Detects and masks stationary floating corner widgets (e.g., bottom-right overlays, FAB buttons,
    /// watermarks) and intermediate scrollbar thumbs across accepted slices (`_clean_and_mask_floating_widgets`
    /// in `scrolling_capture.py`).
    ///
    /// Quality codes:
    /// - `2`: verified clean scrolling content
    /// - `1`: widget-occluded or intermediate scrollbar region filled with `bg_color` (overwritten whenever
    ///   any overlapping slice provides `quality == 2` content at the same global canvas row/column).
    fn clean_and_mask_floating_widgets(
        slices: &[ColorImage],
        rel_y: &[usize],
        right_mask_px: u32,
    ) -> (Vec<ColorImage>, Vec<Vec<u8>>, Color32) {
        let n = slices.len();
        let w = slices[0].size[0];
        let h = slices[0].size[1];
        let right_mask = super::scrollbar::clamped_right_scrollbar_mask_px(w, right_mask_px);
        let x0 = if w >= 48 { 16usize.min(w / 10) } else { 0usize };
        let x1 = ((w * 55) / 100).max(x0 + 1).min(w);
        let bg_color = ScrollCaptureEngine::estimate_dominant_bg_color(&slices[0], x0, x1);
        let bg_r = bg_color.r() as i32;
        let bg_g = bg_color.g() as i32;
        let bg_b = bg_color.b() as i32;

        let mut cleaned: Vec<ColorImage> = slices.to_vec();
        let mut quality_masks: Vec<Vec<u8>> = (0..n).map(|_| vec![2u8; w * h]).collect();

        let rx0 = (w * 55) / 100;
        let rx1 = w.saturating_sub(right_mask);
        if n >= 2 && h >= 24 && w >= 80 && rx1 > rx0 + 4 {
            let sub_w = rx1 - rx0;
            for s_idx in 0..n {
                // Pick a neighbor with non-zero displacement (`dy != 0`)
                let neighbor_idx = if s_idx + 1 < n && rel_y[s_idx + 1] != rel_y[s_idx] {
                    Some(s_idx + 1)
                } else if s_idx > 0 && rel_y[s_idx - 1] != rel_y[s_idx] {
                    Some(s_idx - 1)
                } else {
                    (0..n).find(|&k| rel_y[k].abs_diff(rel_y[s_idx]) >= 12)
                };
                let Some(nb_idx) = neighbor_idx else {
                    continue;
                };
                let dy = (rel_y[nb_idx] as i32) - (rel_y[s_idx] as i32);
                let curr_img = &slices[s_idx];
                let next_img = &slices[nb_idx];

                // stationary_mask = (max_channel_diff(curr, next) <= 6) & (max_channel_diff(curr, bg_color) > 12)
                let mut stationary_mask = vec![false; h * sub_w];
                for y in 0..h {
                    let row_off = y * w;
                    for sx in 0..sub_w {
                        let x = rx0 + sx;
                        let pc = curr_img.pixels[row_off + x];
                        let pn = next_img.pixels[row_off + x];
                        let diff_cn = (pc.r() as i32 - pn.r() as i32)
                            .abs()
                            .max((pc.g() as i32 - pn.g() as i32).abs())
                            .max((pc.b() as i32 - pn.b() as i32).abs());
                        let diff_bg = (pc.r() as i32 - bg_r)
                            .abs()
                            .max((pc.g() as i32 - bg_g).abs())
                            .max((pc.b() as i32 - bg_b).abs());
                        if diff_cn <= 6 && diff_bg > 12 {
                            stationary_mask[y * sub_w + sx] = true;
                        }
                    }
                }

                let mut visited = vec![false; h * sub_w];
                for sy in 0..h {
                    for sx in 0..sub_w {
                        let idx = sy * sub_w + sx;
                        if !stationary_mask[idx] || visited[idx] {
                            continue;
                        }
                        let mut comp: Vec<(usize, usize)> = Vec::new();
                        let mut queue: std::collections::VecDeque<(usize, usize)> =
                            std::collections::VecDeque::new();
                        visited[idx] = true;
                        queue.push_back((sy, sx));

                        let mut cy0 = sy;
                        let mut cy1 = sy;
                        let mut cx0 = sx;
                        let mut cx1 = sx;

                        while let Some((uy, ux)) = queue.pop_front() {
                            comp.push((uy, ux));
                            cy0 = cy0.min(uy);
                            cy1 = cy1.max(uy);
                            cx0 = cx0.min(ux);
                            cx1 = cx1.max(ux);

                            let ny_min = uy.saturating_sub(1);
                            let ny_max = (uy + 1).min(h - 1);
                            let nx_min = ux.saturating_sub(1);
                            let nx_max = (ux + 1).min(sub_w - 1);
                            for ny in ny_min..=ny_max {
                                for nx in nx_min..=nx_max {
                                    let n_idx = ny * sub_w + nx;
                                    if stationary_mask[n_idx] && !visited[n_idx] {
                                        visited[n_idx] = true;
                                        queue.push_back((ny, nx));
                                    }
                                }
                            }
                        }

                        if comp.len() < 15 {
                            continue;
                        }

                        // Check non-overlapping translation strips (`scrolling_capture.py` lines 430-482)
                        if dy != 0 {
                            let r_c_min = cy0 as i32;
                            let r_c_max = cy1 as i32;
                            let mut non_overlap_matches = 0usize;
                            let mut non_overlap_checked = 0usize;

                            for &(r, c) in &comp {
                                let r_i32 = r as i32;
                                let x = rx0 + c;
                                if dy > 0 {
                                    if r_i32 - dy < r_c_min {
                                        let r_tgt = r_i32 - dy;
                                        if r_tgt >= 0 && (r_tgt as usize) < h {
                                            non_overlap_checked += 1;
                                            let pc = curr_img.pixels[r * w + x];
                                            let pn = next_img.pixels[(r_tgt as usize) * w + x];
                                            let d = (pc.r() as i32 - pn.r() as i32)
                                                .abs()
                                                .max((pc.g() as i32 - pn.g() as i32).abs())
                                                .max((pc.b() as i32 - pn.b() as i32).abs());
                                            if d <= 8 {
                                                non_overlap_matches += 1;
                                            }
                                        }
                                    }
                                    if r_i32 + dy > r_c_max {
                                        let r_tgt = r_i32 + dy;
                                        if r_tgt >= 0 && (r_tgt as usize) < h {
                                            non_overlap_checked += 1;
                                            let pn = next_img.pixels[r * w + x];
                                            let pc = curr_img.pixels[(r_tgt as usize) * w + x];
                                            let d = (pc.r() as i32 - pn.r() as i32)
                                                .abs()
                                                .max((pc.g() as i32 - pn.g() as i32).abs())
                                                .max((pc.b() as i32 - pn.b() as i32).abs());
                                            if d <= 8 {
                                                non_overlap_matches += 1;
                                            }
                                        }
                                    }
                                } else {
                                    if r_i32 - dy > r_c_max {
                                        let r_tgt = r_i32 - dy;
                                        if r_tgt >= 0 && (r_tgt as usize) < h {
                                            non_overlap_checked += 1;
                                            let pc = curr_img.pixels[r * w + x];
                                            let pn = next_img.pixels[(r_tgt as usize) * w + x];
                                            let d = (pc.r() as i32 - pn.r() as i32)
                                                .abs()
                                                .max((pc.g() as i32 - pn.g() as i32).abs())
                                                .max((pc.b() as i32 - pn.b() as i32).abs());
                                            if d <= 8 {
                                                non_overlap_matches += 1;
                                            }
                                        }
                                    }
                                    if r_i32 + dy < r_c_min {
                                        let r_tgt = r_i32 + dy;
                                        if r_tgt >= 0 && (r_tgt as usize) < h {
                                            non_overlap_checked += 1;
                                            let pn = next_img.pixels[r * w + x];
                                            let pc = curr_img.pixels[(r_tgt as usize) * w + x];
                                            let d = (pc.r() as i32 - pn.r() as i32)
                                                .abs()
                                                .max((pc.g() as i32 - pn.g() as i32).abs())
                                                .max((pc.b() as i32 - pn.b() as i32).abs());
                                            if d <= 8 {
                                                non_overlap_matches += 1;
                                            }
                                        }
                                    }
                                }
                            }

                            if non_overlap_checked < 8 {
                                continue;
                            }
                            if (non_overlap_matches as f32 / non_overlap_checked as f32) > 0.50 {
                                continue;
                            }
                        }

                        // Fill discrete 2D bounding box of the stationary widget (`scrolling_capture.py` lines 484-493)
                        let r_min = cy0.saturating_sub(2);
                        let r_max = (cy1 + 2).min(h - 1);
                        let c_min = (rx0 + cx0).saturating_sub(2).max(rx0);
                        let c_max = (rx0 + cx1 + 2).min(w - 1);
                        for y in r_min..=r_max {
                            let row_off = y * w;
                            for x in c_min..=c_max {
                                cleaned[s_idx].pixels[row_off + x] = bg_color;
                                quality_masks[s_idx][row_off + x] = 1;
                            }
                        }
                    }
                }
            }
        }

        // Mask intermediate scrollbar column `[w - right_mask .. w)` on slices `0..n-1` so moving
        // scrollbar thumbs do not duplicate down the stitched panorama.
        if n > 1 && right_mask > 0 && w > right_mask {
            let sb_x0 = w - right_mask;
            for s in 0..(n - 1) {
                for y in 0..h {
                    let row_off = y * w;
                    for x in sb_x0..w {
                        cleaned[s].pixels[row_off + x] = bg_color;
                        quality_masks[s][row_off + x] = 1;
                    }
                }
            }
        }

        (cleaned, quality_masks, bg_color)
    }

    /// Core global-canvas scrolling capture stitcher implementing `ScrollingCaptureStitcher.stitch_frames_numpy`
    /// from `scrolling_capture.py` while preserving all `ScrollingStitchReceipt` telemetry and memory/height
    /// bounds.
    pub(super) fn stitch_scrolling_slices_global_canvas(
        slices: &[ColorImage],
        config: &ScrollingCaptureConfig,
        target_hwnd_id: Option<usize>,
        strict_correlation: bool,
    ) -> Result<(ColorImage, ScrollingStitchReceipt), CaptureError> {
        let Some(first) = slices.first() else {
            return Err(CaptureError::InvalidDimension(
                "Cannot stitch an empty slice sequence".to_owned(),
            ));
        };

        let width = first.size[0] as u32;
        let first_h = first.size[1] as u32;
        if width == 0
            || first_h < MIN_SNIP_CROP_DIMENSION
            || first.pixels.len() != (width as usize) * (first_h as usize)
        {
            return Err(CaptureError::InvalidDimension(
                "Initial scrolling slice has invalid dimensions".to_owned(),
            ));
        }

        let right_mask = config.validate_slice_width_for_scrollbar_mask(width)?;

        for (idx, s) in slices.iter().enumerate() {
            if s.size != first.size || s.pixels.len() != first.pixels.len() {
                return Err(CaptureError::InvalidDimension(format!(
                    "Scrolling slice {idx} dimensions {:?} do not match initial {:?}",
                    s.size, first.size
                )));
            }
        }

        let max_rows_by_memory = ((config.max_stitch_bytes
            / ((width as usize).saturating_mul(4).max(4)))
        .min(u32::MAX as usize)) as u32;
        let effective_max_height = ScrollCaptureEngine::compute_effective_max_stitch_height(
            width,
            config.max_stitch_height_px,
            config.max_stitch_bytes,
        );
        let max_slices_limit = config.max_slices.max(1);
        let slices_to_consider = slices.len().min(max_slices_limit);
        let considered = &slices[..slices_to_consider];

        if considered.len() == 1 || first_h >= effective_max_height {
            let mut acc = ScrollingStitchAccumulator::new(first, config, target_hwnd_id)?;
            acc.slices_captured = slices_to_consider;
            if slices.len() > max_slices_limit && !acc.memory_bounded_clamped {
                acc.termination_reason = StitchTerminationReason::MaxSlicesReached;
            }
            return Ok(acc.finish());
        }

        // Step 1: Detect and strip stationary top/bottom chrome across moving transitions.
        let (top_static, bottom_static) =
            ScrollCaptureEngine::detect_static_top_bottom_rows(considered);
        let w_usize = width as usize;
        let full_h_usize = first_h as usize;
        let work_h_usize = full_h_usize.saturating_sub(top_static + bottom_static);

        let work_slices: Vec<ColorImage> = if top_static > 0 || bottom_static > 0 {
            considered
                .iter()
                .map(|img| {
                    let start_px = top_static * w_usize;
                    let end_px = (full_h_usize - bottom_static) * w_usize;
                    ColorImage {
                        size: [w_usize, work_h_usize],
                        source_size: Vec2::new(w_usize as f32, work_h_usize as f32),
                        pixels: img.pixels[start_px..end_px].to_vec(),
                    }
                })
                .collect()
        } else {
            considered.to_vec()
        };

        // Step 2: Pairwise bidirectional correlation + global canvas consistency + keyframe backtracking.
        let mut accepted_indices: Vec<(usize, i32)> = vec![(0, 0)];
        let mut step_displacements_px: Vec<u32> = Vec::new();
        let mut anchor_matches: Vec<AnchorStripMatch> = Vec::new();
        let mut saw_trailing_stationary = false;
        let mut had_uncorrelated_pair = false;
        let mut trailing_unregistered = false;
        let inner_x_start = config.left_border_mask_px.min((width - right_mask).saturating_sub(2));
        let inner_x_end = width - right_mask;
        let strip_h = config.anchor_strip_height_px.clamp(4, (work_h_usize as u32 / 2).max(4));

        for i in 1..work_slices.len() {
            let (last_idx, last_y) = *accepted_indices.last().unwrap();
            if ScrollCaptureEngine::are_color_images_identical(
                &considered[i],
                &considered[last_idx],
            ) {
                step_displacements_px.push(0);
                anchor_matches.push(AnchorStripMatch {
                    anchor_y_in_prev: (work_h_usize as u32).saturating_sub(strip_h),
                    matched_y_in_next: (work_h_usize as u32).saturating_sub(strip_h),
                    delta_y_px: 0,
                    inner_x_start,
                    inner_x_end,
                    strip_height_px: strip_h,
                    mean_abs_diff: 0.0,
                });
                saw_trailing_stationary = true;
                trailing_unregistered = false;
                continue;
            }

            let mut matched: Option<(i32, i32, f32)> = None; // (cand_global_y, step_dy, mae)

            if let Some((dy, mae)) = ScrollCaptureEngine::find_bidirectional_viewport_displacement(
                &work_slices[last_idx],
                &work_slices[i],
                right_mask,
            ) {
                if dy == 0 {
                    step_displacements_px.push(0);
                    anchor_matches.push(AnchorStripMatch {
                        anchor_y_in_prev: (work_h_usize as u32).saturating_sub(strip_h),
                        matched_y_in_next: (work_h_usize as u32).saturating_sub(strip_h),
                        delta_y_px: 0,
                        inner_x_start,
                        inner_x_end,
                        strip_height_px: strip_h,
                        mean_abs_diff: mae,
                    });
                    saw_trailing_stationary = true;
                    trailing_unregistered = false;
                    continue;
                }
                let cand_y = last_y + dy;
                if ScrollCaptureEngine::validate_canvas_consistency(
                    &work_slices,
                    &accepted_indices,
                    &work_slices[i],
                    cand_y,
                    right_mask,
                ) {
                    matched = Some((cand_y, dy, mae));
                }
            }

            // Fallback 1: Keyframe backtracking across earlier accepted slices (supporting scroll-up/down reversal)
            if matched.is_none() && accepted_indices.len() >= 2 {
                for &(prev_idx, prev_y) in accepted_indices.iter().rev().skip(1) {
                    if ScrollCaptureEngine::are_color_images_identical(
                        &work_slices[prev_idx],
                        &work_slices[i],
                    ) {
                        let step_dy = prev_y - last_y;
                        matched = Some((prev_y, step_dy, 0.0));
                        break;
                    }
                    if let Some((dy_k, mae_k)) =
                        ScrollCaptureEngine::find_bidirectional_viewport_displacement(
                            &work_slices[prev_idx],
                            &work_slices[i],
                            right_mask,
                        )
                        && mae_k <= 6.5
                    {
                        let cand_y = prev_y + dy_k;
                        if ScrollCaptureEngine::validate_canvas_consistency(
                            &work_slices,
                            &accepted_indices,
                            &work_slices[i],
                            cand_y,
                            right_mask,
                        ) {
                            let step_dy = cand_y - last_y;
                            matched = Some((cand_y, step_dy, mae_k));
                            break;
                        }
                    }
                }
            }

            // Fallback 2: Direct inner-strip anchor correlation (`compute_inner_strip_displacement`) validated
            // against global canvas consistency.
            if matched.is_none()
                && let Ok(Some(strip_match)) = ScrollCaptureEngine::compute_inner_strip_displacement(
                    &work_slices[last_idx],
                    &work_slices[i],
                    config,
                )
                && strip_match.delta_y_px > 0
                && strip_match.mean_abs_diff <= config.max_mad_threshold
            {
                let dy = strip_match.delta_y_px as i32;
                let cand_y = last_y + dy;
                if ScrollCaptureEngine::validate_canvas_consistency(
                    &work_slices,
                    &accepted_indices,
                    &work_slices[i],
                    cand_y,
                    right_mask,
                ) {
                    matched = Some((cand_y, dy, strip_match.mean_abs_diff));
                }
            }

            if let Some((cand_y, step_dy, mae)) = matched {
                saw_trailing_stationary = false;
                trailing_unregistered = false;
                accepted_indices.push((i, cand_y));
                let abs_step = step_dy.unsigned_abs();
                step_displacements_px.push(abs_step);
                let anchor_y = (work_h_usize as u32).saturating_sub(strip_h).max(abs_step);
                let matched_y = if step_dy >= 0 {
                    anchor_y.saturating_sub(abs_step)
                } else {
                    (anchor_y + abs_step).min((work_h_usize as u32).saturating_sub(strip_h))
                };
                anchor_matches.push(AnchorStripMatch {
                    anchor_y_in_prev: anchor_y,
                    matched_y_in_next: matched_y,
                    delta_y_px: abs_step,
                    inner_x_start,
                    inner_x_end,
                    strip_height_px: strip_h,
                    mean_abs_diff: mae,
                });
            } else {
                saw_trailing_stationary = false;
                had_uncorrelated_pair = true;
                trailing_unregistered = true;
            }
        }

        if strict_correlation
            && (trailing_unregistered || (accepted_indices.len() == 1 && had_uncorrelated_pair))
        {
            return Err(CaptureError::Win32GdiCaptureFailed(
                "Failed to correlate scrolling slices to build a stitched image".to_owned(),
            ));
        }

        if accepted_indices.len() == 1 && had_uncorrelated_pair {
            let mut acc = ScrollingStitchAccumulator::new(first, config, target_hwnd_id)?;
            acc.slices_captured = slices_to_consider;
            acc.termination_reason = StitchTerminationReason::NoAnchorCorrelation;
            return Ok(acc.finish());
        }

        // Step 3: Normalize global vertical coordinates and clean floating widgets + intermediate scrollbars.
        let min_y = accepted_indices.iter().map(|&(_, y)| y).min().unwrap_or(0);
        let rel_y: Vec<usize> =
            accepted_indices.iter().map(|&(_, y)| (y - min_y) as usize).collect();
        let max_rel_y = rel_y.iter().copied().max().unwrap_or(0);
        let accepted_work_slices: Vec<ColorImage> =
            accepted_indices.iter().map(|&(idx, _)| work_slices[idx].clone()).collect();

        let (cleaned_slices, quality_masks, bg_color) =
            ScrollCaptureEngine::clean_and_mask_floating_widgets(
                &accepted_work_slices,
                &rel_y,
                right_mask,
            );

        // Step 4: Bound total panorama height and work height BEFORE allocating canvas buffers.
        let raw_work_h = max_rel_y + work_h_usize;
        let unclamped_height = (top_static + raw_work_h + bottom_static) as u32;
        let clamped_height = unclamped_height.min(effective_max_height);
        let memory_bounded_clamped = unclamped_height > effective_max_height;
        let clamped_total_usize = clamped_height as usize;

        let attach_top = top_static.min(clamped_total_usize);
        let max_work_rows = clamped_total_usize.saturating_sub(attach_top);
        let stitched_work_h = raw_work_h.min(max_work_rows);
        let attach_bottom =
            bottom_static.min(clamped_total_usize.saturating_sub(attach_top + stitched_work_h));

        let work_px_len = w_usize * stitched_work_h;
        let mut canvas_pixels: Vec<Color32> = Vec::new();
        canvas_pixels.reserve_exact(work_px_len);
        canvas_pixels.resize(work_px_len, bg_color);
        let mut canvas_quality: Vec<u8> = Vec::new();
        canvas_quality.reserve_exact(work_px_len);
        canvas_quality.resize(work_px_len, 0u8);

        for (s_idx, slice) in cleaned_slices.iter().enumerate() {
            let y0 = rel_y[s_idx];
            if y0 >= stitched_work_h {
                continue;
            }
            let q_mask = &quality_masks[s_idx];
            let max_sy = work_h_usize.min(stitched_work_h - y0);
            for sy in 0..max_sy {
                let cy = y0 + sy;
                let dst_row = cy * w_usize;
                let src_row = sy * w_usize;
                for x in 0..w_usize {
                    let sq = q_mask[src_row + x];
                    let cq = canvas_quality[dst_row + x];
                    if cq == 0 || (cq == 1 && sq == 2) {
                        canvas_pixels[dst_row + x] = slice.pixels[src_row + x];
                        canvas_quality[dst_row + x] = sq;
                    }
                }
            }
        }
        drop(canvas_quality);

        // Step 5: Re-attach stripped static top header and static bottom footer once at the outer ends,
        // strictly bounded by `clamped_total_usize` without allocating oversized buffers.
        let final_pixels = if attach_top == 0 && attach_bottom == 0 {
            canvas_pixels
        } else {
            let total_px = w_usize * (attach_top + stitched_work_h + attach_bottom);
            let mut out: Vec<Color32> = Vec::new();
            out.reserve_exact(total_px);
            if attach_top > 0 {
                out.extend_from_slice(&considered[0].pixels[0..(attach_top * w_usize)]);
            }
            out.extend_from_slice(&canvas_pixels);
            drop(canvas_pixels);
            if attach_bottom > 0 {
                let last_accepted_raw = &considered[accepted_indices.last().unwrap().0];
                let bot_start = (full_h_usize - bottom_static) * w_usize;
                out.extend_from_slice(
                    &last_accepted_raw.pixels[bot_start..(bot_start + attach_bottom * w_usize)],
                );
            }
            out
        };

        let termination_reason = if memory_bounded_clamped {
            if max_rows_by_memory < config.max_stitch_height_px {
                StitchTerminationReason::MaxStitchMemoryBounded
            } else {
                StitchTerminationReason::MaxStitchHeightBounded
            }
        } else if saw_trailing_stationary {
            StitchTerminationReason::EndOfScrollReached
        } else if slices.len() > max_slices_limit {
            StitchTerminationReason::MaxSlicesReached
        } else {
            StitchTerminationReason::CompletedAllSlices
        };

        let stitched_bytes = final_pixels.len() * std::mem::size_of::<Color32>();
        let stitched_image = ColorImage {
            size: [w_usize, clamped_height as usize],
            source_size: Vec2::new(width as f32, clamped_height as f32),
            pixels: final_pixels,
        };
        let wheel_ticks_dispatched =
            (step_displacements_px.len() as u32).saturating_mul(config.wheel_ticks_per_step.max(1));
        let receipt = ScrollingStitchReceipt {
            target_hwnd_id,
            slices_captured: slices_to_consider,
            slices_stitched: accepted_indices.len(),
            wheel_ticks_dispatched,
            rightmost_scrollbar_mask_px: right_mask,
            step_displacements_px,
            anchor_matches,
            initial_slice_size: [width, first_h],
            stitched_size: [width, clamped_height],
            stitched_bytes,
            max_stitch_height_px: config.max_stitch_height_px,
            max_stitch_bytes: config.max_stitch_bytes,
            memory_bounded_clamped,
            termination_reason,
        };

        Ok((stitched_image, receipt))
    }

    /// Synthesizes a deterministic tall document `ColorImage` of `width x total_height` with unique
    /// row-and-column visual signatures so any vertical displacement is uniquely identifiable (`SCROLL-001`).
    pub fn synthesize_scrollable_document_image(width: u32, total_height: u32) -> ColorImage {
        let w = width.max(MIN_SNIP_CROP_DIMENSION.max(SCROLLBAR_RIGHT_MASK_PX + 8)) as usize;
        let h = total_height.max(MIN_SNIP_CROP_DIMENSION) as usize;
        let mut pixels = Vec::with_capacity(w * h);
        for y in 0..h {
            let y_u32 = y as u32;
            for x in 0..w {
                let x_u32 = x as u32;
                let r =
                    ((y_u32.wrapping_mul(37).wrapping_add(x_u32.wrapping_mul(13))) & 0xFF) as u8;
                let g = ((y_u32.wrapping_mul(73).wrapping_add((y_u32 / 11).wrapping_mul(41))
                    ^ x_u32.wrapping_mul(7))
                    & 0xFF) as u8;
                let b =
                    ((y_u32.wrapping_mul(151).wrapping_add(x_u32.wrapping_mul(29))) & 0xFF) as u8;
                pixels.push(Color32::from_rgb(r, g, b));
            }
        }
        ColorImage { size: [w, h], source_size: Vec2::new(w as f32, h as f32), pixels }
    }

    /// Extracts consecutive scrolled viewport slices of `viewport_height` advancing by `scroll_step_px`
    /// from `full_document`, optionally rendering a moving scrollbar track and thumb in the rightmost
    /// `SCROLLBAR_RIGHT_MASK_PX` (`20px`) margin (`SCROLL-001`).
    pub fn synthesize_scrollable_document_slices(
        full_document: &ColorImage,
        viewport_height: u32,
        scroll_step_px: u32,
        max_slices: usize,
        animate_scrollbar_thumb: bool,
    ) -> Vec<ColorImage> {
        let doc_w = full_document.size[0].max(1);
        let doc_h = full_document.size[1].max(1);
        let vp_h = (viewport_height.max(MIN_SNIP_CROP_DIMENSION) as usize).min(doc_h);
        let step = (scroll_step_px.max(1) as usize).min(vp_h.saturating_sub(8).max(1));
        let slice_cap = max_slices.max(1);
        let max_scroll_y = doc_h.saturating_sub(vp_h);

        let mut slices = Vec::new();
        let mut scroll_y = 0usize;

        loop {
            if slices.len() >= slice_cap {
                break;
            }
            let mut slice_pixels = Vec::with_capacity(doc_w * vp_h);
            for local_y in 0..vp_h {
                let src_y = (scroll_y + local_y).min(doc_h - 1);
                let row_start = src_y * doc_w;
                slice_pixels.extend_from_slice(&full_document.pixels[row_start..row_start + doc_w]);
            }

            if animate_scrollbar_thumb && doc_w > SCROLLBAR_RIGHT_MASK_PX as usize {
                let sb_start_x = doc_w - (SCROLLBAR_RIGHT_MASK_PX as usize);
                let thumb_h = (vp_h / 4).clamp(6, vp_h);
                let thumb_travel = vp_h.saturating_sub(thumb_h);
                let thumb_top = (scroll_y * thumb_travel).checked_div(max_scroll_y).unwrap_or(0);
                let thumb_bottom = (thumb_top + thumb_h).min(vp_h);

                for local_y in 0..vp_h {
                    let in_thumb = local_y >= thumb_top && local_y < thumb_bottom;
                    let row_start = local_y * doc_w;
                    for x in sb_start_x..doc_w {
                        let sb_color = if in_thumb {
                            // High-contrast moving scrollbar thumb with slice-varying shimmer
                            Color32::from_rgb(
                                245,
                                ((slices.len() * 67 + local_y * 19) & 0xFF) as u8,
                                20,
                            )
                        } else {
                            Color32::from_rgb(28, 30, 36)
                        };
                        slice_pixels[row_start + x] = sb_color;
                    }
                }
            }

            slices.push(ColorImage {
                size: [doc_w, vp_h],
                source_size: Vec2::new(doc_w as f32, vp_h as f32),
                pixels: slice_pixels,
            });

            if scroll_y >= max_scroll_y {
                break;
            }
            scroll_y = (scroll_y + step).min(max_scroll_y);
        }

        slices
    }
}

impl ScrollCaptureEngine {
    /// Formats the status banner label displayed outside the hollow cyan scroll frame during manual
    /// scroll capture (`SoulSnip.ahk:2513`).
    pub fn format_manual_scroll_capture_banner_text(slice_count: usize) -> String {
        format!(
            "Manual Scroll Capture Active ({} slices) [Cap: {} slices / {}px] - Scroll Up/Down - Press Enter or Hotkey to finish, Esc to cancel",
            slice_count.max(1),
            DEFAULT_MAX_SCROLL_SLICES,
            DEFAULT_MAX_STITCH_HEIGHT_PX
        )
    }

    /// Formats the status banner label displayed outside the hollow cyan scroll frame during
    /// scrollbar-driven full-range automatic capture.
    pub fn format_scrollbar_auto_capture_banner_text(
        slice_count: usize,
        rewinding: bool,
    ) -> String {
        if rewinding {
            format!(
                "Scrollbar Auto Capture: Rewinding toward top (cap {} steps)... (Enter to start here, Esc to cancel)",
                DEFAULT_MAX_SCROLL_REWIND_STEPS
            )
        } else {
            format!(
                "Scrollbar Auto Capture ({} slices) [Cap: {} slices / {}px] - Auto-scrolling - Press Enter or Hotkey to finish early, Esc to cancel",
                slice_count.max(1),
                DEFAULT_MAX_SCROLL_SLICES,
                DEFAULT_MAX_STITCH_HEIGHT_PX
            )
        }
    }

    /// Returns `true` when an interactive manual or scrollbar auto-scroll capture session owns input
    /// and hotkey routing.
    pub fn is_live_scroll_session_active() -> bool {
        STUDIO_CAPTURE_RUNTIME.lock().map(|g| g.live_scroll_session_active).unwrap_or(false)
    }

    /// Consumes and returns `true` if a global hotkey press requested completion of the active scroll
    /// capture session.
    pub fn take_live_scroll_finish_requested() -> bool {
        if let Ok(mut guard) = STUDIO_CAPTURE_RUNTIME.lock() {
            let prev = guard.live_scroll_finish_requested;
            guard.live_scroll_finish_requested = false;
            prev
        } else {
            false
        }
    }

    /// Marks the active live scroll capture session as requested to finish by a global hotkey chord.
    pub fn request_live_scroll_finish() {
        if let Ok(mut guard) = STUDIO_CAPTURE_RUNTIME.lock() {
            guard.live_scroll_finish_requested = true;
        }
    }

    /// Routes incoming hotkey chords from `run_win32_hotkey_pump_worker`: when a live scroll session is
    /// active, converts any hotkey trigger into `live_scroll_finish_requested = true`
    /// and returns an empty `Vec` so `Win32StudioWindowController::prepare_background_capture_from_worker()` is NOT called and no
    /// post-scroll single-frame capture is queued to overwrite the stitched panorama.
    pub fn route_hotkey_triggers_during_scroll_or_idle(
        triggered_now: Vec<HotkeyChord>,
    ) -> Vec<HotkeyChord> {
        if Self::is_live_scroll_session_active() {
            if !triggered_now.is_empty() {
                Self::request_live_scroll_finish();
            }
            Vec::new()
        } else {
            triggered_now
        }
    }
}

/// RAII ownership guard for an active scroll capture session.
/// Ensures global hotkeys pressed during the scroll loop signal session completion instead of
/// triggering a new background snapshot capture, and guarantees cleanup on normal exit, cancellation, or error.
pub struct LiveScrollSessionOwnershipGuard {
    pub session_id: u64,
}

impl LiveScrollSessionOwnershipGuard {
    pub fn acquire() -> Self {
        let session_id = if let Ok(mut guard) = STUDIO_CAPTURE_RUNTIME.lock() {
            guard.live_scroll_session_id = guard.live_scroll_session_id.saturating_add(1);
            guard.live_scroll_finish_requested = false;
            guard.live_scroll_session_active = true;
            guard.live_scroll_session_id
        } else {
            1
        };
        Self { session_id }
    }
}

impl Drop for LiveScrollSessionOwnershipGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = STUDIO_CAPTURE_RUNTIME.lock() {
            guard.live_scroll_session_active = false;
            guard.live_scroll_finish_requested = false;
        }
    }
}

/// RAII Win32 guard owning the 4 click-through hollow cyan (`#00E5FF`) border bar windows and
/// topmost status banner window (`CreateHollowScrollFrame` / `DestroyScrollFrame` in `SoulSnip.ahk:2462`).
#[cfg(target_os = "windows")]
struct Win32HollowScrollFrameGuard {
    bar_hwnds: [HWND; 4],
    banner_hwnd: HWND,
}

#[cfg(target_os = "windows")]
impl Win32HollowScrollFrameGuard {
    fn create(
        capture_bounds: &VirtualDesktopBounds,
        virtual_bounds: &VirtualDesktopBounds,
    ) -> Self {
        use std::sync::Once;
        use windows::Win32::Foundation::{COLORREF, HINSTANCE, LRESULT, WPARAM};
        use windows::Win32::Graphics::Gdi::{
            BeginPaint, CreateSolidBrush, DT_LEFT, DT_SINGLELINE, DT_VCENTER, DrawTextW, EndPaint,
            FillRect, FrameRect, InvalidateRect, PAINTSTRUCT, SetBkMode, SetTextColor, TRANSPARENT,
            UpdateWindow,
        };
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, HMENU, RegisterClassW, SW_SHOWNOACTIVATE,
            SWP_NOACTIVATE, SWP_SHOWWINDOW, ShowWindow, WM_PAINT, WNDCLASSW, WS_EX_NOACTIVATE,
            WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
        };
        use windows::core::{PCWSTR, w};

        // SAFETY: Win32 window procedure ABI for the hollow scroll frame border bars.
        unsafe extern "system" fn bar_wnd_proc(
            hwnd: HWND,
            msg: u32,
            wparam: WPARAM,
            lparam: LPARAM,
        ) -> LRESULT {
            // SAFETY: Forwards unhandled messages to Win32 default window procedure.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }

        // SAFETY: Win32 window procedure ABI for the floating scroll status banner.
        unsafe extern "system" fn banner_wnd_proc(
            hwnd: HWND,
            msg: u32,
            wparam: WPARAM,
            lparam: LPARAM,
        ) -> LRESULT {
            if msg == WM_PAINT {
                // SAFETY: `BeginPaint`/`EndPaint` are paired on the `WM_PAINT` message's `hwnd`.
                unsafe {
                    let mut ps = PAINTSTRUCT::default();
                    let hdc = BeginPaint(hwnd, &mut ps);
                    if !hdc.is_invalid() {
                        let mut rc = RECT::default();
                        let _ = GetWindowRect(hwnd, &mut rc);
                        let client_rc = RECT {
                            left: 0,
                            top: 0,
                            right: (rc.right - rc.left).max(1),
                            bottom: (rc.bottom - rc.top).max(1),
                        };
                        let bg_brush = CreateSolidBrush(COLORREF(0x001A_1312)); // #12131A
                        let border_brush = CreateSolidBrush(COLORREF(0x00FF_E500)); // #00E5FF
                        let _ = FillRect(hdc, &client_rc, bg_brush);
                        let _ = FrameRect(hdc, &client_rc, border_brush);
                        let _ = DeleteObject(HGDIOBJ(bg_brush.0));
                        let _ = DeleteObject(HGDIOBJ(border_brush.0));

                        let _ = SetBkMode(hdc, TRANSPARENT);
                        let _ = SetTextColor(hdc, COLORREF(0x00FF_FFFF));
                        let len = GetWindowTextLengthW(hwnd);
                        if len > 0 {
                            let mut text_buf = vec![0u16; (len as usize) + 1];
                            let copied = GetWindowTextW(hwnd, &mut text_buf);
                            if copied > 0 {
                                let mut text_rc = RECT {
                                    left: 10,
                                    top: 0,
                                    right: (client_rc.right - 8).max(12),
                                    bottom: client_rc.bottom,
                                };
                                let _ = DrawTextW(
                                    hdc,
                                    &mut text_buf[..copied as usize],
                                    &mut text_rc,
                                    DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                                );
                            }
                        }
                        let _ = EndPaint(hwnd, &ps);
                    }
                    return LRESULT(0);
                }
            }
            // SAFETY: Forwards unhandled messages to Win32 default window procedure.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }

        static REGISTER_ONCE: Once = Once::new();
        // SAFETY: Registers the two static scroll-overlay window classes once per process.
        REGISTER_ONCE.call_once(|| unsafe {
            let hinst: HINSTANCE =
                GetModuleHandleW(PCWSTR::null()).map(Into::into).unwrap_or_default();
            // Cyan #00E5FF -> COLORREF(0x00BBGGRR) = 0x00FF_E500
            let cyan_brush = CreateSolidBrush(COLORREF(0x00FF_E500));
            let bar_wc = WNDCLASSW {
                lpfnWndProc: Some(bar_wnd_proc),
                hInstance: hinst,
                hbrBackground: cyan_brush,
                lpszClassName: w!("SoulSnipHollowScrollBar"),
                ..Default::default()
            };
            let _ = RegisterClassW(&bar_wc);

            let banner_wc = WNDCLASSW {
                lpfnWndProc: Some(banner_wnd_proc),
                hInstance: hinst,
                lpszClassName: w!("SoulSnipHollowScrollBanner"),
                ..Default::default()
            };
            let _ = RegisterClassW(&banner_wc);
        });

        let geom = ScrollCaptureEngine::compute_hollow_scroll_frame_geometry(
            capture_bounds,
            virtual_bounds,
        );
        let ex_style = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT;

        let create_rect_win = |class_name: PCWSTR, b: &VirtualDesktopBounds, title: &str| -> HWND {
            let wide_title: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
            // SAFETY: `wide_title` is NUL-terminated UTF-16 and classes were registered above.
            unsafe {
                let hinst: HINSTANCE =
                    GetModuleHandleW(PCWSTR::null()).map(Into::into).unwrap_or_default();
                let hwnd = CreateWindowExW(
                    ex_style,
                    class_name,
                    PCWSTR(wide_title.as_ptr()),
                    WS_POPUP,
                    b.min_x,
                    b.min_y,
                    b.width() as i32,
                    b.height() as i32,
                    None,
                    Some(HMENU::default()),
                    Some(hinst),
                    None,
                )
                .unwrap_or_default();
                if !hwnd.is_invalid() {
                    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                    let _ = SetWindowPos(
                        hwnd,
                        Some(HWND_TOPMOST),
                        b.min_x,
                        b.min_y,
                        b.width() as i32,
                        b.height() as i32,
                        SWP_NOACTIVATE | SWP_SHOWWINDOW,
                    );
                    let _ = InvalidateRect(Some(hwnd), None, true);
                    let _ = UpdateWindow(hwnd);
                }
                hwnd
            }
        };

        let bar_class = w!("SoulSnipHollowScrollBar");
        let banner_class = w!("SoulSnipHollowScrollBanner");
        let initial_banner = ScrollCaptureEngine::format_manual_scroll_capture_banner_text(1);
        let bar_hwnds = [
            create_rect_win(bar_class, &geom.top_bar, ""),
            create_rect_win(bar_class, &geom.bottom_bar, ""),
            create_rect_win(bar_class, &geom.left_bar, ""),
            create_rect_win(bar_class, &geom.right_bar, ""),
        ];
        let banner_hwnd = create_rect_win(banner_class, &geom.banner_bounds, &initial_banner);

        Self { bar_hwnds, banner_hwnd }
    }

    fn update_slice_count(&self, slice_count: usize) {
        let text = ScrollCaptureEngine::format_manual_scroll_capture_banner_text(slice_count);
        self.set_banner_text(&text);
    }

    fn set_banner_text(&self, text: &str) {
        use windows::Win32::Graphics::Gdi::{InvalidateRect, UpdateWindow};
        use windows::Win32::UI::WindowsAndMessaging::SetWindowTextW;
        use windows::core::PCWSTR;

        if self.banner_hwnd.is_invalid() {
            return;
        }
        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: `self.banner_hwnd` is owned by this guard and `wide` is NUL-terminated UTF-16.
        unsafe {
            let _ = SetWindowTextW(self.banner_hwnd, PCWSTR(wide.as_ptr()));
            let _ = InvalidateRect(Some(self.banner_hwnd), None, true);
            let _ = UpdateWindow(self.banner_hwnd);
        }
    }

    fn pump_messages(&self) {
        use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, TranslateMessage};
        // SAFETY: Pumps messages for the overlay windows owned by this guard on the current thread.
        unsafe {
            let mut msg = MSG::default();
            for &hwnd in self.bar_hwnds.iter().chain(std::iter::once(&self.banner_hwnd)) {
                if !hwnd.is_invalid() {
                    while PeekMessageW(&mut msg, Some(hwnd), 0, 0, PM_REMOVE).as_bool() {
                        let _ = TranslateMessage(&msg);
                        let _ = DispatchMessageW(&msg);
                    }
                }
            }
        }
    }
}

#[cfg(target_os = "windows")]
impl Drop for Win32HollowScrollFrameGuard {
    fn drop(&mut self) {
        use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;
        // SAFETY: Destroys each owned overlay window handle at most once on drop.
        unsafe {
            for hwnd in &mut self.bar_hwnds {
                if !hwnd.is_invalid() {
                    let _ = DestroyWindow(*hwnd);
                    *hwnd = HWND::default();
                }
            }
            if !self.banner_hwnd.is_invalid() {
                let _ = DestroyWindow(self.banner_hwnd);
                self.banner_hwnd = HWND::default();
            }
        }
    }
}

impl ScrollCaptureEngine {
    /// Runs the interactive manual scroll capture loop (`CaptureScrollingWindow` in `SoulSnip.ahk:2420`):
    /// 1. Acquires `LiveScrollSessionOwnershipGuard` so pressing `F9` / `Ctrl+Shift+F9` to finish never
    ///    triggers a fresh background snapshot capture that would overwrite the stitched output.
    /// 2. Displays the click-through hollow cyan (`#00E5FF`) border frame and topmost status banner
    ///    around `capture_bounds` (`3px` outside so `capture_bounds` is never occluded).
    /// 3. Seeds Slice 0 from the clean pre-overlay `initial_anchor_slice` (plus an initial live GDI frame),
    ///    restores focus to `target_hwnd_id` so mouse-wheel scrolling routes to the target pane immediately,
    ///    and polls every `30ms`, preserving both intermediate moving bridge frames (`probe`) and settled
    ///    frames (`settled`) so fast scrolling maintains `A -> B -> C` overlap continuity.
    /// 4. On finish (`Enter`, `F9`, `F10`, or `LIVE_SCROLL_FINISH_REQUESTED`), captures one final settled
    ///    viewport slice before stitching. Cancels cleanly (`Ok(None)`) when `Escape` is pressed.
    #[cfg(target_os = "windows")]
    pub fn run_live_win32_manual_scroll_capture_loop(
        capture_bounds: &VirtualDesktopBounds,
        virtual_bounds: &VirtualDesktopBounds,
        target_hwnd_id: Option<usize>,
        was_obscured: bool,
        initial_anchor_slice: Option<ColorImage>,
        config: &ScrollingCaptureConfig,
    ) -> Result<Option<(ColorImage, ScrollingStitchReceipt)>, CaptureError> {
        use windows::Win32::UI::Input::KeyboardAndMouse::{VK_F9, VK_F10, VK_LBUTTON, VK_RETURN};

        let _session_guard = LiveScrollSessionOwnershipGuard::acquire();
        let studio_was_visible = Win32StudioWindowController::has_live_visible_window();
        if Win32StudioWindowController::set_windows_cloaked_for_live_capture(true) {
            std::thread::sleep(std::time::Duration::from_millis(30));
        }

        if let Some(hwnd_id) = target_hwnd_id
            && DesktopTopology::is_live_win32_window(hwnd_id)
        {
            let _ = DesktopTopology::focus_win32_window_if_obscured(hwnd_id, true);
            if was_obscured {
                std::thread::sleep(std::time::Duration::from_millis(35));
            } else {
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
        }

        let result = (|| -> Result<Option<(ColorImage, ScrollingStitchReceipt)>, CaptureError> {
            // Wait for mouse button and hotkey keys (LButton, F9, F10, Enter) to be released after area selection.
            let mut wait_release_ms = 0u64;
            while wait_release_ms < 800 {
                // SAFETY: `GetAsyncKeyState` is a stateless Win32 input query.
                let any_down = unsafe {
                    GetAsyncKeyState(i32::from(VK_LBUTTON.0)) < 0
                        || GetAsyncKeyState(i32::from(VK_RETURN.0)) < 0
                        || GetAsyncKeyState(i32::from(VK_F9.0)) < 0
                        || GetAsyncKeyState(i32::from(VK_F10.0)) < 0
                };
                if !any_down {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
                wait_release_ms += 20;
            }
            let _ = ScrollCaptureEngine::take_live_scroll_finish_requested();

            let frame_guard = Win32HollowScrollFrameGuard::create(capture_bounds, virtual_bounds);
            frame_guard.pump_messages();
            std::thread::sleep(std::time::Duration::from_millis(45));
            frame_guard.pump_messages();

            let max_slices = config.max_slices.max(2);
            let right_mask = config.effective_right_scrollbar_mask_px();
            let mut slices: Vec<ColorImage> = Vec::with_capacity(max_slices.min(64));
            let expected_size = [capture_bounds.width() as usize, capture_bounds.height() as usize];
            if let Some(anchor_img) = initial_anchor_slice
                && anchor_img.size == expected_size
                && anchor_img.pixels.len() == expected_size[0] * expected_size[1]
            {
                slices.push(anchor_img);
            }

            let first_live_slice = DesktopTopology::capture_win32_region_gdi(capture_bounds)?;
            if slices.len() < max_slices
                && (slices.is_empty()
                    || !ScrollCaptureEngine::are_color_images_identical(
                        &first_live_slice,
                        slices.last().unwrap(),
                    ))
            {
                slices.push(first_live_slice);
            }
            frame_guard.update_slice_count(slices.len());

            let effective_max_height = ScrollCaptureEngine::compute_effective_max_stitch_height(
                capture_bounds.width(),
                config.max_stitch_height_px,
                config.max_stitch_bytes,
            );
            let mut estimated_height_px = capture_bounds.height();
            for idx in 1..slices.len() {
                if let Some(dy) = ScrollCaptureEngine::estimate_pair_vertical_displacement_px(
                    &slices[idx - 1],
                    &slices[idx],
                    right_mask,
                    config,
                ) && dy > 0
                {
                    estimated_height_px = estimated_height_px.saturating_add(dy as u32);
                }
            }

            let start_instant = std::time::Instant::now();
            let max_duration = std::time::Duration::from_secs(90);
            let mut finish_triggered = false;
            let mut hit_slice_cap = false;

            while start_instant.elapsed() < max_duration
                && slices.len() < max_slices
                && estimated_height_px < effective_max_height
            {
                frame_guard.pump_messages();
                std::thread::sleep(std::time::Duration::from_millis(30));
                frame_guard.pump_messages();

                let esc_down = ScrollCaptureEngine::is_escape_physically_down();
                if esc_down {
                    let mut rel = 0u64;
                    while rel < 500 && ScrollCaptureEngine::is_escape_physically_down() {
                        std::thread::sleep(std::time::Duration::from_millis(15));
                        rel += 15;
                    }
                    drop(frame_guard);
                    return Ok(None);
                }

                let finish_down = ScrollCaptureEngine::take_live_scroll_finish_requested()
                    // SAFETY: `GetAsyncKeyState` is a stateless Win32 input query.
                    || unsafe {
                        GetAsyncKeyState(i32::from(VK_RETURN.0)) < 0
                            || GetAsyncKeyState(i32::from(VK_F9.0)) < 0
                            || GetAsyncKeyState(i32::from(VK_F10.0)) < 0
                    };
                if finish_down {
                    finish_triggered = true;
                    break;
                }

                let Ok(probe) = DesktopTopology::capture_win32_region_gdi(capture_bounds) else {
                    continue;
                };
                if !ScrollCaptureEngine::are_color_images_identical(&probe, slices.last().unwrap())
                {
                    // Wait briefly for smooth-scroll animation to settle and evaluate whether `probe`
                    // is needed as an intermediate overlap bridge (`A -> B -> C`).
                    std::thread::sleep(std::time::Duration::from_millis(45));
                    frame_guard.pump_messages();

                    if ScrollCaptureEngine::is_escape_physically_down() {
                        drop(frame_guard);
                        return Ok(None);
                    }

                    let settled_opt =
                        DesktopTopology::capture_win32_region_gdi(capture_bounds).ok();
                    let prev_len = slices.len();
                    hit_slice_cap |= ScrollCaptureEngine::append_scroll_step_slices_with_bridge(
                        &mut slices,
                        probe,
                        settled_opt,
                        max_slices,
                        right_mask,
                        config,
                    );
                    for idx in prev_len..slices.len() {
                        if let Some(dy) =
                            ScrollCaptureEngine::estimate_pair_vertical_displacement_px(
                                &slices[idx - 1],
                                &slices[idx],
                                right_mask,
                                config,
                            )
                            && dy > 0
                        {
                            estimated_height_px = estimated_height_px.saturating_add(dy as u32);
                        }
                    }
                    frame_guard.update_slice_count(slices.len());

                    if estimated_height_px >= effective_max_height {
                        hit_slice_cap = true;
                        break;
                    }

                    if ScrollCaptureEngine::take_live_scroll_finish_requested()
                        // SAFETY: `GetAsyncKeyState` is a stateless Win32 input query.
                        || unsafe {
                            GetAsyncKeyState(i32::from(VK_RETURN.0)) < 0
                                || GetAsyncKeyState(i32::from(VK_F9.0)) < 0
                                || GetAsyncKeyState(i32::from(VK_F10.0)) < 0
                        }
                    {
                        finish_triggered = true;
                        break;
                    }
                }
            }

            hit_slice_cap |= (slices.len() >= max_slices
                || estimated_height_px >= effective_max_height)
                && !finish_triggered;

            // Unified bounded settle-and-final-sample path whenever finish is requested:
            // waits until two consecutive 30ms samples are identical (up to 180ms max) so smooth scrolling
            // never continues past the last retained slice, then waits for finish key release.
            if finish_triggered {
                let mut prev_settle =
                    DesktopTopology::capture_win32_region_gdi(capture_bounds).ok();
                let mut settle_elapsed_ms = 0u64;
                while settle_elapsed_ms < 180 {
                    frame_guard.pump_messages();
                    std::thread::sleep(std::time::Duration::from_millis(30));
                    settle_elapsed_ms += 30;
                    if ScrollCaptureEngine::is_escape_physically_down() {
                        drop(frame_guard);
                        return Ok(None);
                    }
                    let Ok(curr_settle) = DesktopTopology::capture_win32_region_gdi(capture_bounds)
                    else {
                        break;
                    };
                    if let Some(ref prev_img) = prev_settle {
                        if ScrollCaptureEngine::are_color_images_identical(&curr_settle, prev_img) {
                            hit_slice_cap |=
                                ScrollCaptureEngine::append_scroll_step_slices_with_bridge(
                                    &mut slices,
                                    prev_img.clone(),
                                    Some(curr_settle),
                                    max_slices,
                                    right_mask,
                                    config,
                                );
                            break;
                        }
                        hit_slice_cap |= ScrollCaptureEngine::append_scroll_step_slices_with_bridge(
                            &mut slices,
                            prev_img.clone(),
                            Some(curr_settle.clone()),
                            max_slices,
                            right_mask,
                            config,
                        );
                    }
                    prev_settle = Some(curr_settle);
                }
                frame_guard.update_slice_count(slices.len());

                let mut rel = 0u64;
                while rel < 800
                    // SAFETY: `GetAsyncKeyState` is a stateless Win32 input query.
                    && unsafe {
                        GetAsyncKeyState(i32::from(VK_RETURN.0)) < 0
                            || GetAsyncKeyState(i32::from(VK_F9.0)) < 0
                            || GetAsyncKeyState(i32::from(VK_F10.0)) < 0
                    }
                {
                    std::thread::sleep(std::time::Duration::from_millis(15));
                    rel += 15;
                }
            }

            drop(frame_guard);

            let (stitched_image, receipt) =
                ScrollCaptureEngine::finalize_manual_scroll_capture_slices(
                    &slices,
                    config,
                    target_hwnd_id,
                    hit_slice_cap,
                )?;
            Ok(Some((stitched_image, receipt)))
        })();

        if studio_was_visible {
            let _ = Win32StudioWindowController::set_windows_cloaked_for_live_capture(false);
        }

        result
    }

    /// Finalizes manual scroll capture slices via [`stitch_scrolling_slices_strict`] while giving
    /// `hit_slice_cap` precedence over successful completion reasons (`CompletedAllSlices` and
    /// `EndOfScrollReached`) whenever `!receipt.memory_bounded_clamped`.
    pub fn finalize_manual_scroll_capture_slices(
        slices: &[ColorImage],
        config: &ScrollingCaptureConfig,
        target_hwnd_id: Option<usize>,
        hit_slice_cap: bool,
    ) -> Result<(ColorImage, ScrollingStitchReceipt), CaptureError> {
        let (stitched_image, mut receipt) =
            ScrollCaptureEngine::stitch_scrolling_slices_strict(slices, config, target_hwnd_id)?;
        if hit_slice_cap && !receipt.memory_bounded_clamped {
            receipt.termination_reason = StitchTerminationReason::MaxSlicesReached;
        }
        Ok((stitched_image, receipt))
    }

    /// Appends a scroll step's `(mid_slice, settled_opt)` onto `slices` while honoring `max_slices` and
    /// retaining `mid_slice` as an intermediate bridge (`A -> B -> C`)
    /// whenever `slices.last() -> settled` does not correlate directly and consistently on its own.
    /// Returns `true` if at least one non-duplicate slice was truncated because `slices.len() >= max_slices`.
    pub(super) fn append_scroll_step_slices_with_bridge(
        slices: &mut Vec<ColorImage>,
        mid_slice: ColorImage,
        settled_opt: Option<ColorImage>,
        max_slices: usize,
        right_mask: u32,
        config: &ScrollingCaptureConfig,
    ) -> bool {
        if slices.is_empty() {
            if max_slices > 0 {
                slices.push(settled_opt.unwrap_or(mid_slice));
                return false;
            }
            return true;
        }

        let mut truncated_by_cap = false;
        match settled_opt {
            Some(settled) => {
                let last_ref = slices.last().unwrap();
                if ScrollCaptureEngine::are_color_images_identical(&settled, last_ref) {
                    if !ScrollCaptureEngine::are_color_images_identical(&mid_slice, last_ref) {
                        if slices.len() < max_slices {
                            slices.push(mid_slice);
                        } else {
                            truncated_by_cap = true;
                        }
                    }
                    return truncated_by_cap;
                }

                let pair_slices = [last_ref.clone(), settled.clone()];
                let accepted_pair = [(0usize, 0i32)];
                let direct_correlates = {
                    let raw_ok = ScrollCaptureEngine::find_bidirectional_viewport_displacement(
                        last_ref, &settled, right_mask,
                    )
                    .is_some_and(|(dy, mae)| {
                        dy != 0
                            && mae <= 6.5
                            && ScrollCaptureEngine::validate_canvas_consistency(
                                &pair_slices,
                                &accepted_pair,
                                &settled,
                                dy,
                                right_mask,
                            )
                    }) || ScrollCaptureEngine::compute_inner_strip_displacement(
                        last_ref, &settled, config,
                    )
                    .ok()
                    .flatten()
                    .is_some_and(|m| {
                        m.delta_y_px > 0
                            && m.mean_abs_diff <= config.max_mad_threshold
                            && ScrollCaptureEngine::validate_canvas_consistency(
                                &pair_slices,
                                &accepted_pair,
                                &settled,
                                m.delta_y_px as i32,
                                right_mask,
                            )
                    });
                    if raw_ok {
                        true
                    } else {
                        let (top_static, bottom_static) =
                            ScrollCaptureEngine::detect_static_top_bottom_rows(&pair_slices);
                        let w_usize = last_ref.size[0];
                        let full_h = last_ref.size[1];
                        let work_h = full_h.saturating_sub(top_static + bottom_static);
                        if (top_static > 0 || bottom_static > 0)
                            && work_h >= MIN_SNIP_CROP_DIMENSION as usize
                        {
                            let start_px = top_static * w_usize;
                            let end_px = (full_h - bottom_static) * w_usize;
                            let last_work = ColorImage {
                                size: [w_usize, work_h],
                                source_size: Vec2::new(w_usize as f32, work_h as f32),
                                pixels: last_ref.pixels[start_px..end_px].to_vec(),
                            };
                            let settled_work = ColorImage {
                                size: [w_usize, work_h],
                                source_size: Vec2::new(w_usize as f32, work_h as f32),
                                pixels: settled.pixels[start_px..end_px].to_vec(),
                            };
                            let work_pair = [last_work.clone(), settled_work.clone()];
                            ScrollCaptureEngine::find_bidirectional_viewport_displacement(
                                &last_work,
                                &settled_work,
                                right_mask,
                            )
                            .is_some_and(|(dy, mae)| {
                                dy != 0
                                    && mae <= 6.5
                                    && ScrollCaptureEngine::validate_canvas_consistency(
                                        &work_pair,
                                        &accepted_pair,
                                        &settled_work,
                                        dy,
                                        right_mask,
                                    )
                            }) || ScrollCaptureEngine::compute_inner_strip_displacement(
                                &last_work,
                                &settled_work,
                                config,
                            )
                            .ok()
                            .flatten()
                            .is_some_and(|m| {
                                m.delta_y_px > 0
                                    && m.mean_abs_diff <= config.max_mad_threshold
                                    && ScrollCaptureEngine::validate_canvas_consistency(
                                        &work_pair,
                                        &accepted_pair,
                                        &settled_work,
                                        m.delta_y_px as i32,
                                        right_mask,
                                    )
                            })
                        } else {
                            false
                        }
                    }
                };

                let need_bridge = !direct_correlates
                    && !ScrollCaptureEngine::are_color_images_identical(&mid_slice, last_ref)
                    && !ScrollCaptureEngine::are_color_images_identical(&mid_slice, &settled);

                if need_bridge {
                    if slices.len() < max_slices {
                        slices.push(mid_slice);
                    } else {
                        truncated_by_cap = true;
                    }
                }
                if !ScrollCaptureEngine::are_color_images_identical(
                    &settled,
                    slices.last().unwrap(),
                ) {
                    if slices.len() < max_slices {
                        slices.push(settled);
                    } else {
                        truncated_by_cap = true;
                    }
                }
            }
            None => {
                if !ScrollCaptureEngine::are_color_images_identical(
                    &mid_slice,
                    slices.last().unwrap(),
                ) {
                    if slices.len() < max_slices {
                        slices.push(mid_slice);
                    } else {
                        truncated_by_cap = true;
                    }
                }
            }
        }
        truncated_by_cap
    }

    /// Appends an ordered multi-sample settle sequence (`[mid_slice, s1, s2, ...]`) onto `slices`
    /// by stepping pairwise through `append_scroll_step_slices_with_bridge`, preserving every intermediate
    /// bridge frame whose omission would break direct overlap continuity.
    fn append_scroll_step_sample_sequence_with_bridge(
        slices: &mut Vec<ColorImage>,
        mid_slice: ColorImage,
        settled_slice: Option<ColorImage>,
        extra_settle_slices: Vec<ColorImage>,
        max_slices: usize,
        right_mask: u32,
        config: &ScrollingCaptureConfig,
    ) -> bool {
        if extra_settle_slices.is_empty() {
            return ScrollCaptureEngine::append_scroll_step_slices_with_bridge(
                slices,
                mid_slice,
                settled_slice,
                max_slices,
                right_mask,
                config,
            );
        }

        let mut seq = Vec::with_capacity(2 + extra_settle_slices.len());
        seq.push(mid_slice);
        if let Some(s1) = settled_slice
            && !ScrollCaptureEngine::are_color_images_identical(&s1, seq.last().unwrap())
        {
            seq.push(s1);
        }
        for s in extra_settle_slices {
            if !ScrollCaptureEngine::are_color_images_identical(&s, seq.last().unwrap()) {
                seq.push(s);
            }
        }

        let mut truncated = false;
        let mut iter = seq.into_iter().peekable();
        while let Some(cur) = iter.next() {
            let next_opt = iter.peek().cloned();
            truncated |= ScrollCaptureEngine::append_scroll_step_slices_with_bridge(
                slices, cur, next_opt, max_slices, right_mask, config,
            );
        }
        truncated
    }
}

/// Step outcome returned by the step driver callback in `execute_scrollbar_auto_capture_with_driver`.
#[derive(Clone, Debug)]
pub enum ScrollbarAutoStepOutcome {
    /// Normal wheel dispatch step with intermediate `mid_slice`, optional `settled_slice`, and wheel receipt.
    Stepped {
        mid_slice: ColorImage,
        settled_slice: Option<ColorImage>,
        receipt: SyntheticWheelDispatchReceipt,
    },
    /// Extended multi-sample wheel dispatch step preserving `mid_slice`, `settled_slice`, and any
    /// additional adaptive settle samples (`extra_settle_slices`) without discarding intermediate bridges.
    SteppedSequence {
        mid_slice: ColorImage,
        settled_slice: Option<ColorImage>,
        extra_settle_slices: Vec<ColorImage>,
        receipt: SyntheticWheelDispatchReceipt,
    },
    /// User explicitly requested early finish (`Enter`, `F9`, `F10`, or global hotkey); includes
    /// the bounded 180ms settle sample sequence (preserving any intermediate bridge frames before the final settled frame).
    UserFinished { settle_slices: Vec<ColorImage> },
    /// User cancelled (`Escape`).
    Cancelled,
}

impl ScrollCaptureEngine {
    ///Estimates the signed vertical viewport displacement in pixels between `prev` and `curr`
    /// (`dy > 0` for downward scroll), stripping any stationary top/bottom chrome rows between the
    /// pair first so sticky headers/footers never block displacement estimation.
    fn estimate_pair_vertical_displacement_px(
        prev: &ColorImage,
        curr: &ColorImage,
        right_mask: u32,
        config: &ScrollingCaptureConfig,
    ) -> Option<i32> {
        if ScrollCaptureEngine::are_color_images_identical(prev, curr) {
            return Some(0);
        }
        if let Some((dy, mae)) =
            ScrollCaptureEngine::find_bidirectional_viewport_displacement(prev, curr, right_mask)
            && mae <= 6.5
        {
            return Some(dy);
        }
        if let Ok(Some(strip_match)) =
            ScrollCaptureEngine::compute_inner_strip_displacement(prev, curr, config)
            && strip_match.mean_abs_diff <= config.max_mad_threshold
        {
            return Some(strip_match.delta_y_px as i32);
        }
        if prev.size == curr.size && prev.size[0] >= 28 && prev.size[1] >= 64 {
            let pair = [prev.clone(), curr.clone()];
            let (top_static, bottom_static) =
                ScrollCaptureEngine::detect_static_top_bottom_rows(&pair);
            if top_static > 0 || bottom_static > 0 {
                let w_usize = prev.size[0];
                let full_h = prev.size[1];
                let work_h = full_h.saturating_sub(top_static + bottom_static);
                if work_h >= MIN_SNIP_CROP_DIMENSION as usize {
                    let start_px = top_static * w_usize;
                    let end_px = (full_h - bottom_static) * w_usize;
                    let prev_work = ColorImage {
                        size: [w_usize, work_h],
                        source_size: Vec2::new(w_usize as f32, work_h as f32),
                        pixels: prev.pixels[start_px..end_px].to_vec(),
                    };
                    let curr_work = ColorImage {
                        size: [w_usize, work_h],
                        source_size: Vec2::new(w_usize as f32, work_h as f32),
                        pixels: curr.pixels[start_px..end_px].to_vec(),
                    };
                    if let Some((dy, mae)) =
                        ScrollCaptureEngine::find_bidirectional_viewport_displacement(
                            &prev_work, &curr_work, right_mask,
                        )
                        && mae <= 6.5
                    {
                        return Some(dy);
                    }
                    if let Ok(Some(strip_match)) =
                        ScrollCaptureEngine::compute_inner_strip_displacement(
                            &prev_work, &curr_work, config,
                        )
                        && strip_match.mean_abs_diff <= config.max_mad_threshold
                    {
                        return Some(strip_match.delta_y_px as i32);
                    }
                }
            }
        }
        None
    }

    /// Closed-loop scrollbar full-range auto-capture engine:
    /// 1. When `needs_rewind == true` (scrollbar thumb was not at the top of the track when clicked),
    ///    executes a bounded upward wheel rewind pre-pass (`signed_ticks > 0`, capped at `config.max_rewind_steps`)
    ///    until `2` consecutive upward steps produce zero viewport movement (`top_confirmed == true`) or the
    ///    rewind cap is reached on an ultra-long / infinite-scroll page (such as a Reddit feed), discarding
    ///    intermediate rewind frames and anchoring cleanly at the reached top position.
    /// 2. Captures the top anchor slice (`slices[0]`) via `sample_current()` and steps downward
    ///    (`signed_ticks < 0`) in a closed loop bounded by both `config.max_slices` and `config.max_stitch_height_px`,
    ///    distinguishing confirmed bottom (`EndOfScrollReached`), user early finish (`CompletedAllSlices`),
    ///    and scroll-cap termination (`MaxSlicesReached` / `MaxStitchHeightBounded`).
    pub fn execute_scrollbar_auto_capture_with_driver<FSample, FStep>(
        needs_rewind: bool,
        config: &ScrollingCaptureConfig,
        target_hwnd_id: Option<usize>,
        mut sample_current: FSample,
        mut step_and_sample: FStep,
    ) -> Result<
        Option<(ColorImage, ScrollingStitchReceipt, Vec<SyntheticWheelDispatchReceipt>)>,
        CaptureError,
    >
    where
        FSample: FnMut() -> Result<ColorImage, CaptureError>,
        FStep: FnMut(i32, usize, bool) -> Result<ScrollbarAutoStepOutcome, CaptureError>,
    {
        let down_ticks = -(config.wheel_ticks_per_step.clamp(1, 16) as i32);
        let up_ticks = (config.wheel_ticks_per_step.clamp(3, 12) as i32).max(6);
        let max_slices = config.max_slices.max(2);
        let max_rewind_steps = config.max_rewind_steps.clamp(1, 64);
        let max_down_steps = max_slices.saturating_sub(1).max(1);
        let right_mask = config.effective_right_scrollbar_mask_px();
        let mut wheel_receipts: Vec<SyntheticWheelDispatchReceipt> =
            Vec::with_capacity(max_down_steps.min(64));
        let mut rewind_capped = false;

        // Phase 1: Bounded Rewind-to-Top Pre-Pass.
        // On super-long or never-ending feeds (like Reddit), caps upward rewind at `max_rewind_steps`
        // (or when the user presses Enter/F9/F10) and begins capturing downward from that point rather
        // than scrolling upward endlessly or aborting the capture.
        if needs_rewind {
            let mut prev_rewind = sample_current()?;
            let mut rewind_stationary = 0usize;
            let mut top_confirmed = false;
            for step_idx in 0..max_rewind_steps {
                match step_and_sample(up_ticks, step_idx + 1, true)? {
                    ScrollbarAutoStepOutcome::Cancelled => return Ok(None),
                    ScrollbarAutoStepOutcome::UserFinished { .. } => {
                        break;
                    }
                    ScrollbarAutoStepOutcome::Stepped { mid_slice, settled_slice, receipt } => {
                        wheel_receipts.push(receipt);
                        let current = settled_slice.unwrap_or(mid_slice);
                        if ScrollCaptureEngine::are_color_images_identical(&current, &prev_rewind) {
                            rewind_stationary += 1;
                            if rewind_stationary >= 2 {
                                top_confirmed = true;
                                break;
                            }
                        } else {
                            rewind_stationary = 0;
                            prev_rewind = current;
                        }
                    }
                    ScrollbarAutoStepOutcome::SteppedSequence {
                        mid_slice,
                        settled_slice,
                        extra_settle_slices,
                        receipt,
                    } => {
                        wheel_receipts.push(receipt);
                        let current = extra_settle_slices
                            .into_iter()
                            .last()
                            .or(settled_slice)
                            .unwrap_or(mid_slice);
                        if ScrollCaptureEngine::are_color_images_identical(&current, &prev_rewind) {
                            rewind_stationary += 1;
                            if rewind_stationary >= 2 {
                                top_confirmed = true;
                                break;
                            }
                        } else {
                            rewind_stationary = 0;
                            prev_rewind = current;
                        }
                    }
                }
            }
            if !top_confirmed {
                rewind_capped = true;
            }
        }

        // Phase 2: Top Anchor Capture + Closed-Loop Downward Sweep.
        let top_anchor = sample_current()?;
        let effective_max_height = ScrollCaptureEngine::compute_effective_max_stitch_height(
            top_anchor.size[0] as u32,
            config.max_stitch_height_px,
            config.max_stitch_bytes,
        );
        let mut estimated_height_px = top_anchor.size[1] as u32;
        let mut slices: Vec<ColorImage> = Vec::with_capacity(max_slices.min(64));
        slices.push(top_anchor);
        let mut stationary_streak = 0usize;
        let mut bottom_confirmed = false;
        let mut user_finished_early = false;
        let mut hit_slice_cap = rewind_capped;

        for _ in 0..max_down_steps {
            if slices.len() >= max_slices || estimated_height_px >= effective_max_height {
                hit_slice_cap = true;
                break;
            }
            match step_and_sample(down_ticks, slices.len(), false)? {
                ScrollbarAutoStepOutcome::Cancelled => return Ok(None),
                ScrollbarAutoStepOutcome::UserFinished { settle_slices } => {
                    let mut iter = settle_slices.into_iter().peekable();
                    while let Some(sample) = iter.next() {
                        let next_opt = iter.peek().cloned();
                        hit_slice_cap |= ScrollCaptureEngine::append_scroll_step_slices_with_bridge(
                            &mut slices,
                            sample,
                            next_opt,
                            max_slices,
                            right_mask,
                            config,
                        );
                    }
                    user_finished_early = true;
                    break;
                }
                ScrollbarAutoStepOutcome::Stepped { mid_slice, settled_slice, receipt } => {
                    wheel_receipts.push(receipt);

                    let prev_len = slices.len();
                    let step_truncated =
                        ScrollCaptureEngine::append_scroll_step_sample_sequence_with_bridge(
                            &mut slices,
                            mid_slice,
                            settled_slice,
                            Vec::new(),
                            max_slices,
                            right_mask,
                            config,
                        );
                    hit_slice_cap |= step_truncated;

                    for idx in prev_len..slices.len() {
                        if let Some(dy) =
                            ScrollCaptureEngine::estimate_pair_vertical_displacement_px(
                                &slices[idx - 1],
                                &slices[idx],
                                right_mask,
                                config,
                            )
                            && dy > 0
                        {
                            estimated_height_px = estimated_height_px.saturating_add(dy as u32);
                        }
                    }

                    if slices.len() > prev_len {
                        stationary_streak = 0;
                        if slices.len() >= max_slices || estimated_height_px >= effective_max_height
                        {
                            hit_slice_cap = true;
                            break;
                        }
                    } else if step_truncated {
                        hit_slice_cap = true;
                        break;
                    } else {
                        stationary_streak += 1;
                        if stationary_streak >= 2 {
                            bottom_confirmed = true;
                            break;
                        }
                    }
                }
                ScrollbarAutoStepOutcome::SteppedSequence {
                    mid_slice,
                    settled_slice,
                    extra_settle_slices,
                    receipt,
                } => {
                    wheel_receipts.push(receipt);

                    let prev_len = slices.len();
                    let step_truncated =
                        ScrollCaptureEngine::append_scroll_step_sample_sequence_with_bridge(
                            &mut slices,
                            mid_slice,
                            settled_slice,
                            extra_settle_slices,
                            max_slices,
                            right_mask,
                            config,
                        );
                    hit_slice_cap |= step_truncated;

                    for idx in prev_len..slices.len() {
                        if let Some(dy) =
                            ScrollCaptureEngine::estimate_pair_vertical_displacement_px(
                                &slices[idx - 1],
                                &slices[idx],
                                right_mask,
                                config,
                            )
                            && dy > 0
                        {
                            estimated_height_px = estimated_height_px.saturating_add(dy as u32);
                        }
                    }

                    if slices.len() > prev_len {
                        stationary_streak = 0;
                        if slices.len() >= max_slices || estimated_height_px >= effective_max_height
                        {
                            hit_slice_cap = true;
                            break;
                        }
                    } else if step_truncated {
                        hit_slice_cap = true;
                        break;
                    } else {
                        stationary_streak += 1;
                        if stationary_streak >= 2 {
                            bottom_confirmed = true;
                            break;
                        }
                    }
                }
            }
        }

        let (stitched_image, mut receipt) =
            ScrollCaptureEngine::stitch_scrolling_slices_strict(&slices, config, target_hwnd_id)?;
        receipt.wheel_ticks_dispatched = wheel_receipts.iter().map(|r| r.wheel_ticks).sum();
        if !receipt.memory_bounded_clamped {
            receipt.termination_reason = if hit_slice_cap {
                StitchTerminationReason::MaxSlicesReached
            } else if bottom_confirmed {
                StitchTerminationReason::EndOfScrollReached
            } else if !user_finished_early {
                StitchTerminationReason::MaxSlicesReached
            } else {
                StitchTerminationReason::CompletedAllSlices
            };
        }
        Ok(Some((stitched_image, receipt, wheel_receipts)))
    }

    /// Deterministic simulator for full-range scrollbar auto-capture starting from any initial vertical
    /// scroll offset `initial_scroll_y` within `full_document`: exercises `execute_scrollbar_auto_capture_with_driver`
    /// (including upward rewind to `scroll_y == 0` when `initial_scroll_y > 0`, followed by downward
    /// full-range stepping to `max_scroll_y` and global-canvas stitching).
    pub fn simulate_scrollbar_auto_capture_from_document(
        full_document: &ColorImage,
        viewport_height: u32,
        scroll_step_px: u32,
        initial_scroll_y: u32,
        config: &ScrollingCaptureConfig,
        target_hwnd_id: Option<usize>,
        scroll_point_phys: [i32; 2],
    ) -> Result<
        (ColorImage, ScrollingStitchReceipt, Vec<SyntheticWheelDispatchReceipt>),
        CaptureError,
    > {
        let doc_w = full_document.size[0].max(1);
        let doc_h = full_document.size[1].max(1);
        let vp_h = (viewport_height.max(MIN_SNIP_CROP_DIMENSION) as usize).min(doc_h);
        let step_px = (scroll_step_px.max(4) as usize).min(vp_h.saturating_sub(16).max(4));
        let max_scroll_y = doc_h.saturating_sub(vp_h);
        let cur_scroll_y = std::cell::Cell::new((initial_scroll_y as usize).min(max_scroll_y));

        let extract_viewport = |scroll_y: usize| -> ColorImage {
            let sy = scroll_y.min(max_scroll_y);
            let mut slice_pixels = Vec::with_capacity(doc_w * vp_h);
            for local_y in 0..vp_h {
                let src_y = (sy + local_y).min(doc_h - 1);
                let row_start = src_y * doc_w;
                slice_pixels.extend_from_slice(&full_document.pixels[row_start..row_start + doc_w]);
            }
            if doc_w > SCROLLBAR_RIGHT_MASK_PX as usize {
                let sb_start_x = doc_w - (SCROLLBAR_RIGHT_MASK_PX as usize);
                let thumb_h = (vp_h / 4).clamp(14, vp_h);
                let thumb_travel = vp_h.saturating_sub(thumb_h);
                let thumb_top = (sy * thumb_travel).checked_div(max_scroll_y).unwrap_or(0);
                let thumb_bottom = (thumb_top + thumb_h).min(vp_h);
                for local_y in 0..vp_h {
                    let in_thumb = local_y >= thumb_top && local_y < thumb_bottom;
                    let row_start = local_y * doc_w;
                    let sb_color = if in_thumb {
                        Color32::from_rgb(130, 140, 160)
                    } else {
                        Color32::from_rgb(28, 30, 36)
                    };
                    for x in sb_start_x..doc_w {
                        slice_pixels[row_start + x] = sb_color;
                    }
                }
            }
            ColorImage {
                size: [doc_w, vp_h],
                source_size: Vec2::new(doc_w as f32, vp_h as f32),
                pixels: slice_pixels,
            }
        };

        let hwnd_id = target_hwnd_id.unwrap_or(0x1001);
        let needs_rewind = initial_scroll_y > 0;
        let res = ScrollCaptureEngine::execute_scrollbar_auto_capture_with_driver(
            needs_rewind,
            config,
            Some(hwnd_id),
            || Ok(extract_viewport(cur_scroll_y.get())),
            |signed_ticks, _count, _rewinding| {
                let prev_y = cur_scroll_y.get();
                let next_y = if signed_ticks > 0 {
                    prev_y.saturating_sub(step_px * 2)
                } else {
                    (prev_y + step_px).min(max_scroll_y)
                };
                let mid_y = (prev_y + next_y) / 2;
                cur_scroll_y.set(next_y);
                let mid_img = extract_viewport(mid_y);
                let settled_img = extract_viewport(next_y);
                let (wparam, lparam, wheel_delta) =
                    ScrollCaptureEngine::encode_win32_mousewheel_params_signed(
                        signed_ticks,
                        scroll_point_phys,
                    );
                let receipt = SyntheticWheelDispatchReceipt {
                    hwnd_id,
                    center_physical_point: scroll_point_phys,
                    wheel_ticks: signed_ticks.unsigned_abs().clamp(1, 64),
                    wheel_delta,
                    wm_mousewheel_wparam: wparam,
                    wm_mousewheel_lparam: lparam,
                };
                Ok(ScrollbarAutoStepOutcome::Stepped {
                    mid_slice: mid_img,
                    settled_slice: Some(settled_img),
                    receipt,
                })
            },
        )?;

        res.ok_or_else(|| {
            CaptureError::Win32GdiCaptureFailed(
                "Scrollbar auto-capture simulation was cancelled".to_owned(),
            )
        })
    }

    /// Runs live Win32 full-range scrollbar auto-capture for `scrollbar_target`:
    /// 1. Acquires `LiveScrollSessionOwnershipGuard`, cloaks SoulSnip windows, focuses `target_hwnd_id`,
    ///    positions the cursor at `scrollbar_target.interior_scroll_point()`, and displays the exterior
    ///    hollow cyan frame around `scrollbar_target.pane_bounds`.
    /// 2. Rewinds the scrollbar to the top of its range if `!scrollbar_target.is_thumb_at_top()`, then
    ///    automatically steps downward across the full scrollbar range while capturing GDI slices of
    ///    `scrollbar_target.pane_bounds` until `2` consecutive stationary bottom checks or user finish.
    /// 3. Restores the cursor and window cloak state and stitches the full-range panorama.
    #[cfg(target_os = "windows")]
    pub fn run_live_win32_scrollbar_auto_capture(
        scrollbar_target: &ScrollbarPaneTarget,
        virtual_bounds: &VirtualDesktopBounds,
        was_obscured: bool,
        config: &ScrollingCaptureConfig,
    ) -> Result<
        Option<(ColorImage, ScrollingStitchReceipt, Vec<SyntheticWheelDispatchReceipt>)>,
        CaptureError,
    > {
        use windows::Win32::UI::Input::KeyboardAndMouse::{VK_F9, VK_F10, VK_LBUTTON, VK_RETURN};
        use windows::Win32::UI::WindowsAndMessaging::SetCursorPos;

        let _session_guard = LiveScrollSessionOwnershipGuard::acquire();
        let studio_was_visible = Win32StudioWindowController::has_live_visible_window();
        if Win32StudioWindowController::set_windows_cloaked_for_live_capture(true) {
            std::thread::sleep(std::time::Duration::from_millis(30));
        }

        let hwnd_id = scrollbar_target.target_hwnd_id.unwrap_or(0);
        if hwnd_id != 0 && DesktopTopology::is_live_win32_window(hwnd_id) {
            let _ = DesktopTopology::focus_win32_window_if_obscured(hwnd_id, true);
            std::thread::sleep(std::time::Duration::from_millis(if was_obscured {
                35
            } else {
                15
            }));
        }

        let saved_cursor = DesktopTopology::query_win32_cursor_physical_pos();
        let scroll_point = scrollbar_target.interior_scroll_point();
        let pane_bounds = scrollbar_target.pane_bounds;

        // SAFETY: Positions the physical cursor over the target scroll point and restores it on exit.
        unsafe {
            let _ = SetCursorPos(scroll_point[0], scroll_point[1]);
        }
        std::thread::sleep(std::time::Duration::from_millis(15));

        let result = (|| -> Result<
        Option<(
            ColorImage,
            ScrollingStitchReceipt,
            Vec<SyntheticWheelDispatchReceipt>,
        )>,
        CaptureError,
    > {
        let mut wait_release_ms = 0u64;
        while wait_release_ms < 800 {
            // SAFETY: `GetAsyncKeyState` is a stateless Win32 input query.
            let any_down = unsafe {
                GetAsyncKeyState(i32::from(VK_LBUTTON.0)) < 0
                    || GetAsyncKeyState(i32::from(VK_RETURN.0)) < 0
                    || GetAsyncKeyState(i32::from(VK_F9.0)) < 0
                    || GetAsyncKeyState(i32::from(VK_F10.0)) < 0
            };
            if !any_down {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
            wait_release_ms += 20;
        }
        ScrollCaptureEngine::wait_for_hotkey_modifiers_release_or_cancel(1_200)?;
        let _ = ScrollCaptureEngine::take_live_scroll_finish_requested();

        let frame_guard = Win32HollowScrollFrameGuard::create(&pane_bounds, virtual_bounds);
        let needs_rewind = !scrollbar_target.is_thumb_at_top();
        frame_guard.set_banner_text(&ScrollCaptureEngine::format_scrollbar_auto_capture_banner_text(1, needs_rewind));
        frame_guard.pump_messages();
        std::thread::sleep(std::time::Duration::from_millis(40));
        frame_guard.pump_messages();

        let driver_res = ScrollCaptureEngine::execute_scrollbar_auto_capture_with_driver(
            needs_rewind,
            config,
            scrollbar_target.target_hwnd_id,
            || {
                frame_guard.pump_messages();
                DesktopTopology::capture_win32_region_gdi(&pane_bounds)
            },
            |signed_ticks, slice_count, rewinding| {
                frame_guard.set_banner_text(&ScrollCaptureEngine::format_scrollbar_auto_capture_banner_text(
                    slice_count,
                    rewinding,
                ));
                frame_guard.pump_messages();

                if ScrollCaptureEngine::is_escape_physically_down() {
                    return Ok(ScrollbarAutoStepOutcome::Cancelled);
                }
                if ScrollCaptureEngine::take_live_scroll_finish_requested()
                    // SAFETY: `GetAsyncKeyState` is a stateless Win32 input query.
                    || unsafe {
                        GetAsyncKeyState(i32::from(VK_RETURN.0)) < 0
                            || GetAsyncKeyState(i32::from(VK_F9.0)) < 0
                            || GetAsyncKeyState(i32::from(VK_F10.0)) < 0
                    }
                {
                    let mut settle_slices = Vec::with_capacity(7);
                    if let Ok(initial_settle) = DesktopTopology::capture_win32_region_gdi(&pane_bounds) {
                        settle_slices.push(initial_settle);
                    }
                    let mut settle_ms = 0u64;
                    while settle_ms < 180 {
                        frame_guard.pump_messages();
                        std::thread::sleep(std::time::Duration::from_millis(30));
                        settle_ms += 30;
                        if ScrollCaptureEngine::is_escape_physically_down() {
                            return Ok(ScrollbarAutoStepOutcome::Cancelled);
                        }
                        let Ok(next_cur) = DesktopTopology::capture_win32_region_gdi(&pane_bounds) else {
                            break;
                        };
                        let reached_steady = settle_slices
                            .last()
                            .is_some_and(|prev| ScrollCaptureEngine::are_color_images_identical(prev, &next_cur));
                        if !reached_steady {
                            settle_slices.push(next_cur);
                        } else {
                            break;
                        }
                    }
                    return Ok(ScrollbarAutoStepOutcome::UserFinished { settle_slices });
                }

                ScrollCaptureEngine::wait_for_hotkey_modifiers_release_or_cancel(600)?;
                let receipt =
                    ScrollCaptureEngine::dispatch_synthetic_mouse_wheel_signed(hwnd_id, scroll_point, signed_ticks);
                std::thread::sleep(std::time::Duration::from_millis(45));
                frame_guard.pump_messages();

                if ScrollCaptureEngine::is_escape_physically_down() {
                    return Ok(ScrollbarAutoStepOutcome::Cancelled);
                }
                let mid_slice = DesktopTopology::capture_win32_region_gdi(&pane_bounds)?;
                std::thread::sleep(std::time::Duration::from_millis(55));
                frame_guard.pump_messages();

                if ScrollCaptureEngine::is_escape_physically_down() {
                    return Ok(ScrollbarAutoStepOutcome::Cancelled);
                }
                let settled_slice = DesktopTopology::capture_win32_region_gdi(&pane_bounds).ok();
                let mut extra_settle_slices = Vec::new();
                if let Some(ref s1) = settled_slice
                    && !ScrollCaptureEngine::are_color_images_identical(s1, &mid_slice) {
                        std::thread::sleep(std::time::Duration::from_millis(40));
                        frame_guard.pump_messages();
                        if ScrollCaptureEngine::is_escape_physically_down() {
                            return Ok(ScrollbarAutoStepOutcome::Cancelled);
                        }
                        if let Ok(s2) = DesktopTopology::capture_win32_region_gdi(&pane_bounds)
                            && !ScrollCaptureEngine::are_color_images_identical(&s2, s1) {
                                extra_settle_slices.push(s2);
                            }
                    }
                if extra_settle_slices.is_empty() {
                    Ok(ScrollbarAutoStepOutcome::Stepped {
                        mid_slice,
                        settled_slice,
                        receipt,
                    })
                } else {
                    Ok(ScrollbarAutoStepOutcome::SteppedSequence {
                        mid_slice,
                        settled_slice,
                        extra_settle_slices,
                        receipt,
                    })
                }
            },
        );

        drop(frame_guard);
        driver_res
    })();

        if let Some([orig_x, orig_y]) = saved_cursor {
            // SAFETY: Restores the physical cursor position captured before scroll capture started.
            unsafe {
                let _ = SetCursorPos(orig_x, orig_y);
            }
        }
        if studio_was_visible {
            let _ = Win32StudioWindowController::set_windows_cloaked_for_live_capture(false);
        }

        result
    }

    /// Captures and streams live Win32 GDI slices from `target_hwnd_id`'s `visible_bounds` into
    /// `ScrollingStitchAccumulator` while dispatching downward mouse wheel scroll steps at `scroll_point_phys`.
    /// Never retains more than `prev_slice`, `next_slice`, and the height/memory-bounded stitched output.
    #[cfg(target_os = "windows")]
    pub fn capture_live_win32_scrolling_slices(
        target_hwnd_id: usize,
        initial_visible_bounds: &VirtualDesktopBounds,
        virtual_bounds: &VirtualDesktopBounds,
        scroll_point_phys: [i32; 2],
        was_obscured: bool,
        step_count: usize,
        config: &ScrollingCaptureConfig,
    ) -> Result<
        (ColorImage, ScrollingStitchReceipt, Vec<SyntheticWheelDispatchReceipt>),
        CaptureError,
    > {
        use windows::Win32::UI::WindowsAndMessaging::SetCursorPos;

        let studio_was_visible = Win32StudioWindowController::has_live_visible_window();
        if Win32StudioWindowController::set_windows_cloaked_for_live_capture(true) {
            std::thread::sleep(std::time::Duration::from_millis(25));
        }

        if was_obscured {
            let _ = DesktopTopology::focus_win32_window_if_obscured(target_hwnd_id, true);
            std::thread::sleep(std::time::Duration::from_millis(35));
        }

        let live_bounds =
            DesktopTopology::query_win32_window_visible_bounds(target_hwnd_id, virtual_bounds)
                .unwrap_or(*initial_visible_bounds);
        let saved_cursor = DesktopTopology::query_win32_cursor_physical_pos();

        // SAFETY: `SetCursorPos` positions the physical cursor over the target scroll point and is restored before returning.
        unsafe {
            let _ = SetCursorPos(scroll_point_phys[0], scroll_point_phys[1]);
        }
        std::thread::sleep(std::time::Duration::from_millis(15));

        let result = (|| -> Result<
        (
            ColorImage,
            ScrollingStitchReceipt,
            Vec<SyntheticWheelDispatchReceipt>,
        ),
        CaptureError,
    > {
        // Wait for hotkey modifiers (e.g. Ctrl+Shift+F9) to be released before wheel injection so
        // held Ctrl never turns mouse wheel events into browser zoom.
        ScrollCaptureEngine::wait_for_hotkey_modifiers_release_or_cancel(1_200)?;

        let max_steps = step_count.clamp(1, config.max_slices.saturating_sub(1).max(1));
        let mut wheel_receipts = Vec::with_capacity(max_steps);

        let first_slice = DesktopTopology::capture_win32_region_gdi(&live_bounds)?;
        let mut acc =
            ScrollingStitchAccumulator::new_owned(first_slice, config, Some(target_hwnd_id))?;

        for _ in 0..max_steps {
            if acc.is_terminated() {
                break;
            }
            ScrollCaptureEngine::wait_for_hotkey_modifiers_release_or_cancel(600)?;

            let rcpt = ScrollCaptureEngine::dispatch_synthetic_mouse_wheel_ticks(
                target_hwnd_id,
                scroll_point_phys,
                config.wheel_ticks_per_step,
            );
            wheel_receipts.push(rcpt);

            std::thread::sleep(std::time::Duration::from_millis(60));
            if ScrollCaptureEngine::is_escape_physically_down() {
                return Err(CaptureError::Win32GdiCaptureFailed(
                    "Scrolling capture cancelled by Escape key".to_owned(),
                ));
            }
            let mut next_slice = DesktopTopology::capture_win32_region_gdi(&live_bounds)?;

            let first_corr =
                ScrollCaptureEngine::compute_inner_strip_displacement(acc.prev_slice(), &next_slice, config);
            if matches!(first_corr, Ok(Some(ref m)) if m.delta_y_px == 0) {
                // Allow an extra settle interval in case smooth scrolling or async frame painting is in progress.
                std::thread::sleep(std::time::Duration::from_millis(55));
                if let Ok(retried_slice) = DesktopTopology::capture_win32_region_gdi(&live_bounds) {
                    next_slice = retried_slice;
                }
            }

            let can_continue = acc.push_slice_owned(next_slice)?;
            if !can_continue {
                break;
            }
        }

        let (stitched_image, receipt) = acc.finish();
        Ok((stitched_image, receipt, wheel_receipts))
    })();

        if let Some([orig_x, orig_y]) = saved_cursor {
            // SAFETY: Restores the physical cursor position captured before scroll capture started.
            unsafe {
                let _ = SetCursorPos(orig_x, orig_y);
            }
        }
        if studio_was_visible {
            let _ = Win32StudioWindowController::set_windows_cloaked_for_live_capture(false);
        }

        result
    }
}
