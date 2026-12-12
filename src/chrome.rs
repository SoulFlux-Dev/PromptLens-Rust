//! Custom client-side window chrome, frameless viewport options, resize border hit-testing, and window icon setup.

use egui::{
    CornerRadius, CursorIcon, Frame, Margin, Panel, Pos2, Rect, ResizeDirection, Stroke, Ui, Vec2,
    ViewportBuilder, ViewportCommand,
};

use crate::theme::SoulSnipPalette;
use crate::topbar::{TopBarState, render_integrated_topbar, render_integrated_topbar_with_config};

/// Configuration metrics for the custom Client-Side Decorations (CSD) window frame.
#[derive(Clone, Debug, PartialEq)]
pub struct CsdChromeConfig {
    pub app_title: String,
    pub app_id: String,
    pub default_inner_size: Vec2,
    pub min_inner_size: Vec2,
    pub titlebar_height: f32,
    pub resize_border_thickness: f32,
    pub corner_grab_size: f32,
    pub restored_corner_radius: u8,
}

impl Default for CsdChromeConfig {
    fn default() -> Self {
        Self {
            app_title: if crate::capture::native_desktop_integration_available() {
                crate::installer::APP_NAME.to_owned()
            } else {
                format!("{} | Alpha - needs testing", crate::installer::APP_NAME)
            },
            app_id: "soulsnip".to_owned(),
            default_inner_size: Vec2::new(1280.0, 800.0),
            min_inner_size: Vec2::new(640.0, 420.0),
            titlebar_height: 38.0,
            resize_border_thickness: 6.0,
            corner_grab_size: 14.0,
            restored_corner_radius: 8,
        }
    }
}

/// Runtime state of the custom CSD window frame.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CsdWindowState {
    pub is_maximized: bool,
    pub is_minimized: bool,
    pub is_focused: bool,
    pub active_document_name: String,
    pub last_action: Option<CsdAction>,
}

impl CsdWindowState {
    pub fn new(active_document_name: impl Into<String>) -> Self {
        Self {
            is_maximized: false,
            is_minimized: false,
            is_focused: true,
            active_document_name: active_document_name.into(),
            last_action: None,
        }
    }

    /// Synchronizes the titlebar document name from the active `CanvasState`.
    pub fn sync_from_canvas(&mut self, canvas: &crate::canvas::CanvasState) {
        self.active_document_name = canvas.document_name.clone();
    }
}

/// High-level window actions emitted by custom CSD chrome interactions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CsdAction {
    StartDrag,
    BeginResize(ResizeDirection),
    Minimize,
    ToggleMaximize(bool),
    Close,
}

/// Synthesizes an anti-aliased 32-bit RGBA SoulSnip studio application icon (`dimension x dimension x 4` bytes).
pub fn synthesize_app_icon_rgba(dimension: u32) -> Vec<u8> {
    let d = dimension.clamp(16, 256) as usize;
    let px_scale = d as f32;
    let mut rgba = vec![0u8; d * d * 4];

    for y in 0..d {
        let v = (y as f32 + 0.5) / px_scale;
        let py = v - 0.5;
        for x in 0..d {
            let u = (x as f32 + 0.5) / px_scale;
            let px = u - 0.5;

            let half = 0.455_f32;
            let corner_r = 0.115_f32;
            let qx = px.abs() - (half - corner_r);
            let qy = py.abs() - (half - corner_r);
            let sdf_box = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - corner_r;
            let sdf_box_px = sdf_box * px_scale;
            let tile_alpha = (0.5 - sdf_box_px).clamp(0.0, 1.0);
            if tile_alpha <= 0.0 {
                continue;
            }

            let diag_t = ((u + v) * 0.5).clamp(0.0, 1.0);
            let mut r = 24.0 * (1.0 - diag_t) + 13.0 * diag_t;
            let mut g = 30.0 * (1.0 - diag_t) + 17.0 * diag_t;
            let mut b = 45.0 * (1.0 - diag_t) + 27.0 * diag_t;

            let rim_width_px = (px_scale * 0.06).max(1.15);
            let rim_cov = (sdf_box_px + rim_width_px).clamp(0.0, 1.0);
            let rim_r = 88.0 * (1.0 - diag_t) + 99.0 * diag_t;
            let rim_g = 172.0 * (1.0 - diag_t) + 102.0 * diag_t;
            let rim_b = 252.0 * (1.0 - diag_t) + 241.0 * diag_t;
            r = r * (1.0 - rim_cov) + rim_r * rim_cov;
            g = g * (1.0 - rim_cov) + rim_g * rim_cov;
            b = b * (1.0 - rim_cov) + rim_b * rim_cov;

            let ax = px.abs();
            let ay = py.abs();
            let b_outer = 0.335_f32;
            let b_len = 0.105_f32;
            let b_thick = (0.044_f32).max(1.05 / px_scale);
            let in_h_arm = (b_outer - b_len..=b_outer).contains(&ax)
                && (b_outer - b_thick..=b_outer).contains(&ay);
            let in_v_arm = (b_outer - b_thick..=b_outer).contains(&ax)
                && (b_outer - b_len..=b_outer).contains(&ay);
            if in_h_arm || in_v_arm {
                r = 175.0;
                g = 216.0;
                b = 255.0;
            }

            let dist = px.hypot(py);
            let ring_outer = 0.232_f32;
            let ring_inner = 0.118_f32;
            let outer_cov = (0.5 - (dist - ring_outer) * px_scale).clamp(0.0, 1.0);
            let inner_cut = (0.5 - (ring_inner - dist) * px_scale).clamp(0.0, 1.0);
            let ring_cov = outer_cov * inner_cut;
            if ring_cov > 0.0 {
                let lr = 56.0 * (1.0 - diag_t) + 99.0 * diag_t;
                let lg = 189.0 * (1.0 - diag_t) + 102.0 * diag_t;
                let lb = 248.0 * (1.0 - diag_t) + 241.0 * diag_t;
                r = r * (1.0 - ring_cov) + lr * ring_cov;
                g = g * (1.0 - ring_cov) + lg * ring_cov;
                b = b * (1.0 - ring_cov) + lb * ring_cov;
            }

            let core_r = 0.082_f32;
            let core_cov = (0.5 - (dist - core_r) * px_scale).clamp(0.0, 1.0);
            if core_cov > 0.0 {
                r = r * (1.0 - core_cov) + 244.0 * core_cov;
                g = g * (1.0 - core_cov) + 248.0 * core_cov;
                b = b * (1.0 - core_cov) + 255.0 * core_cov;
            }

            let glint_dist = (px + 0.095).hypot(py + 0.095);
            let glint_cov = ((0.5 - (glint_dist - 0.028) * px_scale).clamp(0.0, 1.0)) * 0.65;
            if glint_cov > 0.0 {
                r = r * (1.0 - glint_cov) + 255.0 * glint_cov;
                g = g * (1.0 - glint_cov) + 255.0 * glint_cov;
                b = b * (1.0 - glint_cov) + 255.0 * glint_cov;
            }

            let idx = (y * d + x) * 4;
            rgba[idx] = r.round().clamp(0.0, 255.0) as u8;
            rgba[idx + 1] = g.round().clamp(0.0, 255.0) as u8;
            rgba[idx + 2] = b.round().clamp(0.0, 255.0) as u8;
            rgba[idx + 3] = (tile_alpha * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }

    rgba
}

/// Builds the default `egui::IconData` (`64x64` RGBA) for SoulSnip studio windows.
pub fn build_app_icon_data() -> egui::IconData {
    let dim = 64u32;
    egui::IconData { rgba: synthesize_app_icon_rgba(dim), width: dim, height: dim }
}

#[cfg(target_os = "windows")]
fn create_win32_studio_hicon(dim: u32) -> Option<windows::Win32::UI::WindowsAndMessaging::HICON> {
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS,
        DeleteObject, GetDC, HGDIOBJ, ReleaseDC,
    };
    use windows::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, ICONINFO};

    let d = dim.clamp(16, 256) as usize;
    let rgba = synthesize_app_icon_rgba(d as u32);

    // SAFETY: Creates a 32-bit DIB section and HICON from `rgba` with matched dimensions,
    // releasing temporary GDI handles before returning the owned HICON.
    unsafe {
        let hdc = GetDC(None);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: d as i32,
                biHeight: -(d as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bits_ptr: *mut std::ffi::c_void = std::ptr::null_mut();
        let hbm_color =
            CreateDIBSection(Some(hdc), &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0).ok()?;
        let _ = ReleaseDC(None, hdc);

        if bits_ptr.is_null() {
            let _ = DeleteObject(HGDIOBJ(hbm_color.0));
            return None;
        }

        let dst = std::slice::from_raw_parts_mut(bits_ptr as *mut u8, d * d * 4);
        for i in 0..(d * d) {
            let r = rgba[i * 4];
            let g = rgba[i * 4 + 1];
            let b = rgba[i * 4 + 2];
            let a = rgba[i * 4 + 3];
            dst[i * 4] = ((b as u16 * a as u16) / 255) as u8;
            dst[i * 4 + 1] = ((g as u16 * a as u16) / 255) as u8;
            dst[i * 4 + 2] = ((r as u16 * a as u16) / 255) as u8;
            dst[i * 4 + 3] = a;
        }

        let mask_stride = d.div_ceil(16) * 2;
        let mut mask_bytes = vec![0u8; mask_stride * d];
        for y in 0..d {
            for x in 0..d {
                if rgba[(y * d + x) * 4 + 3] == 0 {
                    mask_bytes[y * mask_stride + (x / 8)] |= 1u8 << (7 - (x % 8));
                }
            }
        }
        let hbm_mask = CreateBitmap(d as i32, d as i32, 1, 1, Some(mask_bytes.as_ptr().cast()));

        let icon_info = ICONINFO {
            fIcon: windows::core::BOOL(1),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: hbm_mask,
            hbmColor: hbm_color,
        };
        let hicon = CreateIconIndirect(&icon_info).ok();
        let _ = DeleteObject(HGDIOBJ(hbm_color.0));
        if !hbm_mask.is_invalid() {
            let _ = DeleteObject(HGDIOBJ(hbm_mask.0));
        }
        hicon
    }
}

/// Applies both `ICON_BIG` (taskbar / Alt-Tab) and `ICON_SMALL` (window / caption) Win32 `HICON`s
/// plus window-class fallbacks (`GCLP_HICON` / `GCLP_HICONSM`) to `hwnd`.
///
/// Note: `egui-winit` only calls `with_window_icon` (`ICON_SMALL`) and leaves `winit`'s Windows-specific
/// `taskbar_icon` (`ICON_BIG`) unset, which causes Windows Taskbar to show the generic executable icon
/// unless `ICON_BIG` is explicitly set.
#[cfg(target_os = "windows")]
pub(crate) fn apply_win32_window_icons(hwnd: windows::Win32::Foundation::HWND) {
    use std::sync::OnceLock;
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        GCLP_HICON, GCLP_HICONSM, ICON_BIG, ICON_SMALL, SendMessageW, SetClassLongPtrW, WM_SETICON,
    };

    if hwnd.is_invalid() {
        return;
    }

    static STUDIO_ICONS: OnceLock<(isize, isize)> = OnceLock::new();
    let &(big_raw, small_raw) = STUDIO_ICONS.get_or_init(|| {
        let big = create_win32_studio_hicon(64).map(|h| h.0 as isize).unwrap_or(0);
        let small = create_win32_studio_hicon(32).map(|h| h.0 as isize).unwrap_or(0);
        (big, small)
    });

    // SAFETY: Sends `WM_SETICON` to a valid window handle using live icon handles.
    unsafe {
        if big_raw != 0 {
            let _ = SendMessageW(
                hwnd,
                WM_SETICON,
                Some(WPARAM(ICON_BIG as usize)),
                Some(LPARAM(big_raw)),
            );
            let _ = SetClassLongPtrW(hwnd, GCLP_HICON, big_raw);
        }
        if small_raw != 0 {
            let _ = SendMessageW(
                hwnd,
                WM_SETICON,
                Some(WPARAM(ICON_SMALL as usize)),
                Some(LPARAM(small_raw)),
            );
            let _ = SetClassLongPtrW(hwnd, GCLP_HICONSM, small_raw);
        }
    }
}

/// Ensures the active process's main Studio `HWND` has both `ICON_BIG` and `ICON_SMALL` taskbar icons bound.
#[cfg(target_os = "windows")]
pub(crate) fn ensure_main_studio_taskbar_icon() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static APPLIED_HWND: AtomicUsize = AtomicUsize::new(0);

    if APPLIED_HWND.load(Ordering::Relaxed) != 0 {
        return;
    }
    if let Some(hwnd) = crate::capture::Win32StudioWindowController::find_main_studio_hwnd() {
        let raw = hwnd.0 as usize;
        if raw != 0 && APPLIED_HWND.swap(raw, Ordering::Relaxed) != raw {
            apply_win32_window_icons(hwnd);
        }
    }
}

/// Configures an `egui::ViewportBuilder` for custom Client-Side Decorations (CSD):
/// disables native OS window decorations (`with_decorations(false)`), enables framebuffer
/// transparency (`with_transparent(true)`), attaches the SoulSnip application icon, and sets default and minimum window bounds.
pub fn configure_csd_viewport(builder: ViewportBuilder) -> ViewportBuilder {
    let cfg = CsdChromeConfig::default();
    builder
        .with_title(cfg.app_title)
        .with_app_id(cfg.app_id)
        .with_icon(std::sync::Arc::new(build_app_icon_data()))
        .with_decorations(false)
        .with_transparent(true)
        .with_resizable(true)
        .with_inner_size(cfg.default_inner_size)
        .with_min_inner_size(cfg.min_inner_size)
}

/// Builds `eframe::NativeOptions` pre-configured with the borderless CSD viewport.
pub fn build_native_options() -> eframe::NativeOptions {
    eframe::NativeOptions {
        viewport: configure_csd_viewport(ViewportBuilder::default()),
        #[cfg(target_os = "windows")]
        event_loop_builder: Some(Box::new(|builder| {
            use winit::platform::windows::EventLoopBuilderExtWindows;
            crate::capture::Win32StudioWindowController::initialize_placement_dispatcher();
            builder.with_msg_hook(|raw| {
                if raw.is_null() {
                    return false;
                }
                // SAFETY: winit supplies a live Win32 MSG for this callback.
                let msg = unsafe { &*raw.cast::<windows::Win32::UI::WindowsAndMessaging::MSG>() };
                crate::capture::Win32StudioWindowController::dispatch_placement_message(msg)
            });
        })),
        ..Default::default()
    }
}

/// Pure deterministic 8-way resize hit-tester for a borderless CSD window rectangle.
///
/// Returns `None` when `is_maximized` is `true`, when `pointer_pos` is outside `window_rect`,
/// or when `pointer_pos` lies strictly inside the non-border client interior.
pub fn hit_test_resize_border(
    window_rect: Rect,
    pointer_pos: Pos2,
    border_thickness: f32,
    corner_grab_size: f32,
    is_maximized: bool,
) -> Option<ResizeDirection> {
    if is_maximized || !window_rect.contains(pointer_pos) {
        return None;
    }

    let b = border_thickness.max(1.0);
    let c = corner_grab_size.max(b);

    let dist_left = pointer_pos.x - window_rect.left();
    let dist_right = window_rect.right() - pointer_pos.x;
    let dist_top = pointer_pos.y - window_rect.top();
    let dist_bottom = window_rect.bottom() - pointer_pos.y;

    let on_left_edge = dist_left <= b;
    let on_right_edge = dist_right <= b;
    let on_top_edge = dist_top <= b;
    let on_bottom_edge = dist_bottom <= b;

    if !on_left_edge && !on_right_edge && !on_top_edge && !on_bottom_edge {
        return None;
    }

    let in_left_corner = dist_left <= c;
    let in_right_corner = dist_right <= c;
    let in_top_corner = dist_top <= c;
    let in_bottom_corner = dist_bottom <= c;

    if (on_top_edge && in_left_corner) || (on_left_edge && in_top_corner) {
        Some(ResizeDirection::NorthWest)
    } else if (on_top_edge && in_right_corner) || (on_right_edge && in_top_corner) {
        Some(ResizeDirection::NorthEast)
    } else if (on_bottom_edge && in_left_corner) || (on_left_edge && in_bottom_corner) {
        Some(ResizeDirection::SouthWest)
    } else if (on_bottom_edge && in_right_corner) || (on_right_edge && in_bottom_corner) {
        Some(ResizeDirection::SouthEast)
    } else if on_top_edge {
        Some(ResizeDirection::North)
    } else if on_bottom_edge {
        Some(ResizeDirection::South)
    } else if on_left_edge {
        Some(ResizeDirection::West)
    } else {
        Some(ResizeDirection::East)
    }
}

/// Maps an 8-way `egui::ResizeDirection` to its platform `egui::CursorIcon`.
pub fn resize_direction_cursor(direction: ResizeDirection) -> CursorIcon {
    match direction {
        ResizeDirection::North => CursorIcon::ResizeNorth,
        ResizeDirection::South => CursorIcon::ResizeSouth,
        ResizeDirection::East => CursorIcon::ResizeEast,
        ResizeDirection::West => CursorIcon::ResizeWest,
        ResizeDirection::NorthEast => CursorIcon::ResizeNorthEast,
        ResizeDirection::SouthEast => CursorIcon::ResizeSouthEast,
        ResizeDirection::NorthWest => CursorIcon::ResizeNorthWest,
        ResizeDirection::SouthWest => CursorIcon::ResizeSouthWest,
    }
}

/// Stateful custom Client-Side Decorations (CSD) window chrome manager.
#[derive(Clone, Debug)]
pub struct CsdWindowChrome {
    pub config: CsdChromeConfig,
    pub state: CsdWindowState,
    pub palette: SoulSnipPalette,
    pub topbar: TopBarState,
}

impl Default for CsdWindowChrome {
    fn default() -> Self {
        Self {
            config: CsdChromeConfig::default(),
            state: CsdWindowState::new("Untitled Capture.png"),
            palette: SoulSnipPalette::default(),
            topbar: TopBarState::default(),
        }
    }
}

impl CsdWindowChrome {
    pub fn new(config: CsdChromeConfig, state: CsdWindowState) -> Self {
        Self { config, state, palette: SoulSnipPalette::default(), topbar: TopBarState::default() }
    }

    /// Synchronizes both `CsdWindowState` and `TopBarState` derived metadata from the active `CanvasState`.
    pub fn sync_from_canvas(&mut self, canvas: &crate::canvas::CanvasState) {
        self.state.sync_from_canvas(canvas);
        self.topbar.sync_from_canvas(canvas);
    }

    /// Synchronizes local CSD state with viewport state reported by `egui::Context`.
    pub fn sync_viewport_state(&mut self, ctx: &egui::Context) {
        ctx.input(|input| {
            let vp = input.viewport();
            if let Some(maximized) = vp.maximized {
                self.state.is_maximized = maximized;
            }
            if let Some(minimized) = vp.minimized {
                self.state.is_minimized = minimized;
            }
            if let Some(focused) = vp.focused {
                self.state.is_focused = focused;
            }
        });
    }

    /// Applies a `CsdAction` to both local window state and the active `egui::Context` via `ViewportCommand`.
    pub fn dispatch_action(&mut self, ctx: &egui::Context, action: CsdAction) {
        self.state.last_action = Some(action);
        match action {
            CsdAction::StartDrag => {
                ctx.send_viewport_cmd(ViewportCommand::StartDrag);
            }
            CsdAction::BeginResize(direction) => {
                ctx.send_viewport_cmd(ViewportCommand::BeginResize(direction));
            }
            CsdAction::Minimize => {
                self.state.is_minimized = true;
                // Windows parks through the controller in the same UI frame.
                // A queued minimize would run again after native parking.
                #[cfg(not(target_os = "windows"))]
                ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
            }
            CsdAction::ToggleMaximize(target_maximized) => {
                self.state.is_maximized = target_maximized;
                ctx.send_viewport_cmd(ViewportCommand::Maximized(target_maximized));
            }
            CsdAction::Close => {
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        }
    }

    /// Evaluates 8-way resize hit-testing along the outer viewport edges and initiates a native
    /// `ViewportCommand::BeginResize` when the primary pointer button is pressed on a border zone.
    pub fn handle_resize_grips(
        &mut self,
        ui: &mut Ui,
        window_rect: Rect,
    ) -> Option<ResizeDirection> {
        let ctx = ui.ctx().clone();
        let (pointer_pos, primary_pressed) = ctx.input(|input| {
            (
                input.pointer.hover_pos().or_else(|| input.pointer.interact_pos()),
                input.pointer.primary_pressed(),
            )
        });

        let pointer_pos = pointer_pos?;
        let direction = hit_test_resize_border(
            window_rect,
            pointer_pos,
            self.config.resize_border_thickness,
            self.config.corner_grab_size,
            self.state.is_maximized,
        )?;

        ctx.set_cursor_icon(resize_direction_cursor(direction));
        if primary_pressed {
            self.dispatch_action(&ctx, CsdAction::BeginResize(direction));
        }
        Some(direction)
    }

    /// Renders the custom CSD titlebar with app identity, active document title, drag-to-move region,
    /// double-click maximize/restore, and Minimize / Maximize / Close window control buttons.
    pub fn render_titlebar(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let default_config = crate::config::SoulSnipConfig::default();
        if let Some(action) = self.render_titlebar_with_config(ui, &default_config)
            && action == CsdAction::Close
        {
            self.dispatch_action(&ctx, CsdAction::Close);
        }
    }

    /// Renders the custom CSD titlebar synchronized with the canonical `SoulSnipConfig`.
    /// For `CsdAction::Close`, records `self.state.last_action = Some(CsdAction::Close)` and returns `Some(CsdAction::Close)`
    /// without prematurely emitting `ViewportCommand::Close` so `SoulSnipApp::request_window_close` can arbitrate the close policy.
    pub fn render_titlebar_with_config(
        &mut self,
        ui: &mut Ui,
        app_config: &crate::config::SoulSnipConfig,
    ) -> Option<CsdAction> {
        let ctx = ui.ctx().clone();
        let corner_radius = if self.state.is_maximized {
            CornerRadius::ZERO
        } else {
            CornerRadius {
                nw: self.config.restored_corner_radius,
                ne: self.config.restored_corner_radius,
                sw: 0,
                se: 0,
            }
        };

        let titlebar_frame = Frame::NONE
            .fill(self.palette.titlebar_bg)
            .corner_radius(corner_radius)
            .inner_margin(Margin::symmetric(10, 4));

        let mut triggered_action = None;
        Panel::top("soulsnip_csd_titlebar")
            .exact_size(self.config.titlebar_height)
            .frame(titlebar_frame)
            .show_separator_line(true)
            .show(ui, |ui| {
                let titlebar_rect = ui.max_rect();
                let _ = render_integrated_topbar
                    as fn(
                        &mut Ui,
                        Rect,
                        &SoulSnipPalette,
                        &mut TopBarState,
                        &str,
                        bool,
                    ) -> Option<CsdAction>;
                if let Some(action) = render_integrated_topbar_with_config(
                    ui,
                    titlebar_rect,
                    &self.palette,
                    &mut self.topbar,
                    app_config,
                    &self.state.active_document_name,
                    self.state.is_maximized,
                ) {
                    if action == CsdAction::Close {
                        self.state.last_action = Some(CsdAction::Close);
                    } else {
                        self.dispatch_action(&ctx, action);
                    }
                    triggered_action = Some(action);
                }
            });
        triggered_action
    }

    /// Renders the full custom CSD window shell (outer border frame, titlebar, client content, and resize grips).
    pub fn show(&mut self, ui: &mut Ui, add_body: impl FnOnce(&mut Ui, &mut CsdWindowState)) {
        let ctx = ui.ctx().clone();
        self.sync_viewport_state(&ctx);

        let window_rect = ui.max_rect();
        let active_resize = self.handle_resize_grips(ui, window_rect);

        let corner_radius = if self.state.is_maximized {
            CornerRadius::ZERO
        } else {
            CornerRadius::same(self.config.restored_corner_radius)
        };
        let border_color = if self.state.is_focused {
            self.palette.border_stroke
        } else {
            self.palette.border_stroke.gamma_multiply(0.6)
        };

        let outer_frame = Frame::NONE
            .fill(self.palette.window_bg)
            .corner_radius(corner_radius)
            .stroke(Stroke::new(1.0, border_color))
            .inner_margin(Margin::same(1));

        egui::CentralPanel::default().frame(outer_frame).show(ui, |ui| {
            self.render_titlebar(ui);
            add_body(ui, &mut self.state);
        });

        // Re-assert resize cursor if pointer is actively hovering an outer resize zone
        if let Some(dir) = active_resize {
            ctx.set_cursor_icon(resize_direction_cursor(dir));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csd_viewport_builder_disables_os_decorations_and_enables_transparency() {
        let vp = configure_csd_viewport(ViewportBuilder::default());
        assert_eq!(vp.decorations, Some(false));
        assert_eq!(vp.transparent, Some(true));
        assert_eq!(vp.resizable, Some(true));
        assert_eq!(vp.inner_size, Some(Vec2::new(1280.0, 800.0)));
        assert_eq!(vp.min_inner_size, Some(Vec2::new(640.0, 420.0)));
    }

    #[test]
    fn hit_test_resize_border_discriminates_all_eight_directions_and_interior() {
        let rect = Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(800.0, 600.0));
        let b = 6.0;
        let c = 14.0;

        // 4 corners
        assert_eq!(
            hit_test_resize_border(rect, Pos2::new(2.0, 2.0), b, c, false),
            Some(ResizeDirection::NorthWest)
        );
        assert_eq!(
            hit_test_resize_border(rect, Pos2::new(798.0, 2.0), b, c, false),
            Some(ResizeDirection::NorthEast)
        );
        assert_eq!(
            hit_test_resize_border(rect, Pos2::new(2.0, 598.0), b, c, false),
            Some(ResizeDirection::SouthWest)
        );
        assert_eq!(
            hit_test_resize_border(rect, Pos2::new(798.0, 598.0), b, c, false),
            Some(ResizeDirection::SouthEast)
        );

        // 4 cardinal edges
        assert_eq!(
            hit_test_resize_border(rect, Pos2::new(400.0, 3.0), b, c, false),
            Some(ResizeDirection::North)
        );
        assert_eq!(
            hit_test_resize_border(rect, Pos2::new(400.0, 597.0), b, c, false),
            Some(ResizeDirection::South)
        );
        assert_eq!(
            hit_test_resize_border(rect, Pos2::new(3.0, 300.0), b, c, false),
            Some(ResizeDirection::West)
        );
        assert_eq!(
            hit_test_resize_border(rect, Pos2::new(797.0, 300.0), b, c, false),
            Some(ResizeDirection::East)
        );

        // Interior client area returns None
        assert_eq!(hit_test_resize_border(rect, Pos2::new(400.0, 300.0), b, c, false), None);

        // Maximized window inhibits border resize hit-testing
        assert_eq!(hit_test_resize_border(rect, Pos2::new(2.0, 2.0), b, c, true), None);
    }

    #[test]
    fn csd_actions_update_window_state_deterministically() {
        let ctx = egui::Context::default();
        let mut chrome = CsdWindowChrome::default();
        assert!(!chrome.state.is_maximized);

        chrome.dispatch_action(&ctx, CsdAction::ToggleMaximize(true));
        assert!(chrome.state.is_maximized);
        assert_eq!(chrome.state.last_action, Some(CsdAction::ToggleMaximize(true)));

        chrome.dispatch_action(&ctx, CsdAction::Minimize);
        assert!(chrome.state.is_minimized);
        assert_eq!(chrome.state.last_action, Some(CsdAction::Minimize));
    }
}
