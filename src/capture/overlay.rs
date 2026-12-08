//! Borderless multi-monitor snip crop overlay state machine and renderer.

use std::fmt;

use egui::{
    Align2, Area, Color32, ColorImage, CornerRadius, CursorIcon, FontId, Frame, Id, Margin, Order,
    Pos2, Rect, RichText, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, Ui, Vec2,
    ViewportBuilder, ViewportClass, ViewportId, WindowLevel, vec2,
};
#[cfg(target_os = "windows")]
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, FindWindowW, HWND_TOPMOST, SWP_SHOWWINDOW, SetForegroundWindow, SetWindowPos,
};

use super::{
    CaptureError, CaptureRoutingTarget, CropRegion, DEFAULT_DIM_SCRIM_ALPHA,
    DEFAULT_LOUPE_MAGNIFICATION, DEFAULT_LOUPE_SAMPLE_RADIUS, DEFAULT_WINDOW_SNAP_THRESHOLD_PX,
    DesktopTopology, FrozenDesktopSnapshot, LOUPE_MAGNIFICATION_8X, LOUPE_MAGNIFICATION_10X,
    LoupeSample, MIN_SNIP_CROP_DIMENSION, MagnifierLoupe, MonitorDescriptor,
    SNIP_OVERLAY_VIEWPORT_ID, SNIP_OVERLAY_WINDOW_TITLE, ScrollCaptureEngine, ScrollbarPaneTarget,
    ScrollingCaptureConfig, ScrollingStitchReceipt, SingleWindowCaptureReceipt,
    SnappedCursorPosition, SyntheticWheelDispatchReceipt, VirtualDesktopBounds,
    Win32StudioWindowController, WindowSnapTarget, crop_color_image, desktop_integration_enabled,
};
use crate::theme::SoulSnipPalette;

/// OS-level borderless topmost multi-monitor overlay window configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OverlayWindowConfig {
    pub virtual_bounds: VirtualDesktopBounds,
    pub borderless: bool,
    pub always_on_top: bool,
    pub absorbs_mouse_input: bool,
    pub taskbar_hidden: bool,
}

impl OverlayWindowConfig {
    pub fn from_virtual_bounds(virtual_bounds: VirtualDesktopBounds) -> Self {
        Self {
            virtual_bounds,
            borderless: true,
            always_on_top: true,
            absorbs_mouse_input: true,
            taskbar_hidden: true,
        }
    }
}

/// Builds an OS-level borderless, topmost (`WindowLevel::AlwaysOnTop`), non-passthrough `ViewportBuilder`
/// spanning the full multi-monitor `VirtualDesktopBounds`.
pub fn build_snip_overlay_viewport(bounds: &VirtualDesktopBounds) -> ViewportBuilder {
    ViewportBuilder::default()
        .with_title(SNIP_OVERLAY_WINDOW_TITLE)
        .with_position(Pos2::new(bounds.min_x as f32, bounds.min_y as f32))
        .with_inner_size(vec2(bounds.width() as f32, bounds.height() as f32))
        .with_decorations(false)
        .with_transparent(false)
        .with_always_on_top()
        .with_window_level(WindowLevel::AlwaysOnTop)
        .with_taskbar(false)
        .with_resizable(false)
        .with_mouse_passthrough(false)
}

/// Enforces Win32 `HWND_TOPMOST` positioning across `[min_x, min_y, width, height]` via `SetWindowPos`
/// and promotes the native snip overlay window to foreground focus.
#[cfg(target_os = "windows")]
pub fn apply_win32_topmost_overlay_bounds(bounds: &VirtualDesktopBounds) -> bool {
    use windows::core::PCWSTR;
    let wide_title: Vec<u16> =
        SNIP_OVERLAY_WINDOW_TITLE.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `wide_title` is null-terminated and valid for the duration of `FindWindowW`.
    unsafe {
        if let Ok(hwnd) = FindWindowW(PCWSTR::null(), PCWSTR(wide_title.as_ptr()))
            && !hwnd.is_invalid()
        {
            let positioned = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                bounds.min_x,
                bounds.min_y,
                bounds.width() as i32,
                bounds.height() as i32,
                SWP_SHOWWINDOW,
            )
            .is_ok();
            let _ = BringWindowToTop(hwnd);
            let _ = SetForegroundWindow(hwnd);
            return positioned;
        }
    }
    false
}

#[cfg(not(target_os = "windows"))]
pub fn apply_win32_topmost_overlay_bounds(_bounds: &VirtualDesktopBounds) -> bool {
    false
}

/// Interactive selection purpose when the fullscreen snip overlay is open.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SnipSelectionPurpose {
    #[default]
    StandardSnip,
    /// Interactive area or scrollbar selection for scrolling capture
    /// (`SelectScrollCaptureArea` in `SoulSnip.ahk:2362`).
    ScrollCaptureArea,
    /// Dedicated scrollbar click/strip selection for full-range automatic scrollbar capture.
    ScrollCaptureScrollbar,
}

impl SnipSelectionPurpose {
    pub fn is_scroll_capture(self) -> bool {
        matches!(self, Self::ScrollCaptureArea | Self::ScrollCaptureScrollbar)
    }
}

/// Execution mode for a resolved scroll-capture selection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScrollCaptureExecutionMode {
    /// User-paced manual scroll capture over a dragged region.
    ManualRegion,
    /// Closed-loop full-range automatic capture driven by a selected vertical scrollbar.
    ScrollbarAutoRange(ScrollbarPaneTarget),
}

/// Deferred live Win32 scroll capture request queued when selection completes inside the immediate
/// snip viewport so the overlay viewport can close cleanly before the live scroll loop runs.
#[derive(Clone, Debug)]
pub struct PendingLiveScrollCaptureRequest {
    pub execution_mode: ScrollCaptureExecutionMode,
    pub capture_bounds: VirtualDesktopBounds,
    pub region: CropRegion,
    pub virtual_bounds: VirtualDesktopBounds,
    pub target_hwnd_id: Option<usize>,
    pub was_obscured: bool,
    pub routing_target: CaptureRoutingTarget,
    pub initial_anchor_slice: Option<ColorImage>,
    pub initial_snapshot_crop: Option<ColorImage>,
}

/// Execution phase of the transparent fullscreen multi-monitor snip crop overlay.
#[derive(Clone, Debug, Default)]
pub enum SnipOverlayPhase {
    #[default]
    Inactive,
    Selecting {
        snapshot: FrozenDesktopSnapshot,
        anchor_pos: Option<Pos2>,
        current_pos: Option<Pos2>,
        hovered_monitor_id: Option<u32>,
    },
}

/// Result of a frame or interaction on the fullscreen snip crop overlay.
#[derive(Clone, Debug)]
pub enum SnipOverlayOutcome {
    None,
    Cancelled,
    Committed {
        cropped_image: ColorImage,
        region: CropRegion,
        routing_target: CaptureRoutingTarget,
    },
}

/// Stateful controller for the fullscreen multi-monitor snip crop overlay.
#[derive(Clone)]
pub struct SnipOverlayState {
    pub phase: SnipOverlayPhase,
    pub selection_purpose: SnipSelectionPurpose,
    pub dim_scrim_alpha: u8,
    pub show_crosshair_guides: bool,
    pub show_magnifier_loupe: bool,
    pub loupe_magnification: u32,
    pub loupe_sample_radius: u32,
    pub last_loupe_sample: Option<LoupeSample>,
    pub last_loupe_panel_rect: Option<Rect>,
    pub window_auto_snap_enabled: bool,
    pub window_snap_threshold_px: i32,
    pub hovered_window_target: Option<WindowSnapTarget>,
    pub hovered_scrollbar_pane: Option<ScrollbarPaneTarget>,
    pub last_snapped_cursor: Option<SnappedCursorPosition>,
    pub active_routing_target: CaptureRoutingTarget,
    pub last_committed_region: Option<CropRegion>,
    pub last_window_capture_receipt: Option<SingleWindowCaptureReceipt>,
    pub scrolling_capture_config: ScrollingCaptureConfig,
    pub last_scrolling_stitch_receipt: Option<ScrollingStitchReceipt>,
    pub last_wheel_dispatch_receipts: Vec<SyntheticWheelDispatchReceipt>,
    pub pending_scroll_slices: Option<Vec<ColorImage>>,
    pub pending_live_scroll_request: Option<PendingLiveScrollCaptureRequest>,
    pub defer_live_scroll_loop_to_app_tick: bool,
    pub capture_sequence: u64,
    /// Per and the freeze backdrop and dimming overlay
    /// absorb pointer movement and clicks so they never pass through to underlying desktop windows.
    pub hit_test_absorbs_pointer: bool,
    pub last_overlay_rect: Option<Rect>,
    pub last_selection_screen_rect: Option<Rect>,
    /// Tracks whether the SoulSnip Studio window was visible prior to cloaking for an interactive
    /// capture session (`TopBarCommand::CaptureScrollingWindow` / `StartRegionSnip`), ensuring it is
    /// restored on completion, cancellation (`Esc` / right-click), or error.
    pub restore_studio_window_after_session: bool,
    pub overlay_window_config: Option<OverlayWindowConfig>,
    pub snapshot_texture: Option<TextureHandle>,
    pub snapshot_texture_seq: Option<u64>,
}

impl fmt::Debug for SnipOverlayState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SnipOverlayState")
            .field("phase", &self.phase)
            .field("selection_purpose", &self.selection_purpose)
            .field("dim_scrim_alpha", &self.dim_scrim_alpha)
            .field("show_crosshair_guides", &self.show_crosshair_guides)
            .field("show_magnifier_loupe", &self.show_magnifier_loupe)
            .field("loupe_magnification", &self.loupe_magnification)
            .field("loupe_sample_radius", &self.loupe_sample_radius)
            .field("last_loupe_sample", &self.last_loupe_sample)
            .field("last_loupe_panel_rect", &self.last_loupe_panel_rect)
            .field("window_auto_snap_enabled", &self.window_auto_snap_enabled)
            .field("window_snap_threshold_px", &self.window_snap_threshold_px)
            .field("hovered_window_target", &self.hovered_window_target)
            .field("hovered_scrollbar_pane", &self.hovered_scrollbar_pane)
            .field("last_snapped_cursor", &self.last_snapped_cursor)
            .field("active_routing_target", &self.active_routing_target)
            .field("last_committed_region", &self.last_committed_region)
            .field("last_window_capture_receipt", &self.last_window_capture_receipt)
            .field("scrolling_capture_config", &self.scrolling_capture_config)
            .field("last_scrolling_stitch_receipt", &self.last_scrolling_stitch_receipt)
            .field("last_wheel_dispatch_receipts", &self.last_wheel_dispatch_receipts)
            .field("has_pending_scroll_slices", &self.pending_scroll_slices.is_some())
            .field("has_pending_live_scroll_request", &self.pending_live_scroll_request.is_some())
            .field("defer_live_scroll_loop_to_app_tick", &self.defer_live_scroll_loop_to_app_tick)
            .field("capture_sequence", &self.capture_sequence)
            .field("hit_test_absorbs_pointer", &self.hit_test_absorbs_pointer)
            .field("last_overlay_rect", &self.last_overlay_rect)
            .field("last_selection_screen_rect", &self.last_selection_screen_rect)
            .field("restore_studio_window_after_session", &self.restore_studio_window_after_session)
            .field("overlay_window_config", &self.overlay_window_config)
            .field("has_snapshot_texture", &self.snapshot_texture.is_some())
            .field("snapshot_texture_seq", &self.snapshot_texture_seq)
            .finish()
    }
}

impl Default for SnipOverlayState {
    fn default() -> Self {
        Self {
            phase: SnipOverlayPhase::Inactive,
            selection_purpose: SnipSelectionPurpose::StandardSnip,
            dim_scrim_alpha: DEFAULT_DIM_SCRIM_ALPHA,
            show_crosshair_guides: true,
            show_magnifier_loupe: true,
            loupe_magnification: DEFAULT_LOUPE_MAGNIFICATION,
            loupe_sample_radius: DEFAULT_LOUPE_SAMPLE_RADIUS,
            last_loupe_sample: None,
            last_loupe_panel_rect: None,
            window_auto_snap_enabled: true,
            window_snap_threshold_px: DEFAULT_WINDOW_SNAP_THRESHOLD_PX,
            hovered_window_target: None,
            hovered_scrollbar_pane: None,
            last_snapped_cursor: None,
            active_routing_target: CaptureRoutingTarget::AnnotateInStudio,
            last_committed_region: None,
            last_window_capture_receipt: None,
            scrolling_capture_config: ScrollingCaptureConfig::default(),
            last_scrolling_stitch_receipt: None,
            last_wheel_dispatch_receipts: Vec::new(),
            pending_scroll_slices: None,
            pending_live_scroll_request: None,
            defer_live_scroll_loop_to_app_tick: false,
            capture_sequence: 0,
            hit_test_absorbs_pointer: true,
            last_overlay_rect: None,
            last_selection_screen_rect: None,
            restore_studio_window_after_session: false,
            overlay_window_config: None,
            snapshot_texture: None,
            snapshot_texture_seq: None,
        }
    }
}

impl SnipOverlayState {
    /// Captures a `t=0` frozen desktop snapshot across `monitors` (or consumes a pre-captured `t=0`
    /// snapshot acquired by the background hotkey/tray worker thread) and activates the fullscreen
    /// selection overlay for `purpose`.
    pub fn begin_session(
        &mut self,
        purpose: SnipSelectionPurpose,
        monitors: &[MonitorDescriptor],
        routing_target: CaptureRoutingTarget,
    ) {
        if !desktop_integration_enabled() {
            self.phase = SnipOverlayPhase::Inactive;
            return;
        }
        self.capture_sequence = self.capture_sequence.saturating_add(1);
        let snapshot = if let Some(mut pre_snap) =
            Win32StudioWindowController::take_pre_captured_background_snapshot()
        {
            pre_snap.captured_at_seq = self.capture_sequence;
            if !monitors.is_empty() && pre_snap.monitors.is_empty() {
                pre_snap.monitors = monitors.to_vec();
            }
            pre_snap
        } else {
            DesktopTopology::capture_frozen_desktop_snapshot(monitors, self.capture_sequence)
        };
        self.begin_session_with_snapshot(purpose, snapshot, routing_target);
    }

    /// Activates the fullscreen snip overlay for `purpose` using a pre-captured `FrozenDesktopSnapshot`.
    pub fn begin_session_with_snapshot(
        &mut self,
        purpose: SnipSelectionPurpose,
        snapshot: FrozenDesktopSnapshot,
        routing_target: CaptureRoutingTarget,
    ) {
        if !desktop_integration_enabled() {
            self.phase = SnipOverlayPhase::Inactive;
            return;
        }
        let initial_mon = snapshot.monitors.first().map(|m| m.id);
        let center_px = [
            (snapshot.image.size[0].max(1) / 2) as u32,
            (snapshot.image.size[1].max(1) / 2) as u32,
        ];
        let initial_loupe = MagnifierLoupe::sample(
            &snapshot,
            center_px,
            self.loupe_magnification,
            self.loupe_sample_radius,
        );
        let initial_win = snapshot.window_targets.first().cloned();

        self.selection_purpose = purpose;
        self.active_routing_target = routing_target;
        self.hit_test_absorbs_pointer = true;
        self.last_selection_screen_rect = None;
        self.last_loupe_sample = Some(initial_loupe);
        self.last_loupe_panel_rect = None;
        self.hovered_window_target = initial_win;
        self.hovered_scrollbar_pane = None;
        self.last_snapped_cursor = None;
        self.pending_live_scroll_request = None;
        self.defer_live_scroll_loop_to_app_tick = false;
        self.overlay_window_config =
            Some(OverlayWindowConfig::from_virtual_bounds(snapshot.virtual_bounds));
        self.snapshot_texture = None;
        self.snapshot_texture_seq = None;
        self.phase = SnipOverlayPhase::Selecting {
            snapshot,
            anchor_pos: None,
            current_pos: None,
            hovered_monitor_id: initial_mon,
        };
    }

    /// Sets the active loupe magnification factor (`8` for 8x or `10` for 10x; ).
    pub fn set_loupe_magnification(&mut self, magnification: u32) {
        self.loupe_magnification = MagnifierLoupe::normalize_loupe_magnification(magnification);
        if let (SnipOverlayPhase::Selecting { snapshot, .. }, Some(prev)) =
            (&self.phase, self.last_loupe_sample.as_ref())
        {
            self.last_loupe_sample = Some(MagnifierLoupe::sample_magnifier_loupe(
                snapshot,
                prev.center_pixel,
                self.loupe_magnification,
                self.loupe_sample_radius,
            ));
        }
    }

    /// Toggles the interactive snip loupe magnification between `10x` and `8x`.
    pub fn toggle_loupe_magnification(&mut self) -> u32 {
        let next = if self.loupe_magnification == LOUPE_MAGNIFICATION_10X {
            LOUPE_MAGNIFICATION_8X
        } else {
            LOUPE_MAGNIFICATION_10X
        };
        self.set_loupe_magnification(next);
        self.loupe_magnification
    }

    /// Returns `true` if the fullscreen snip crop overlay is currently active.
    pub fn is_active(&self) -> bool {
        matches!(self.phase, SnipOverlayPhase::Selecting { .. })
    }

    /// Consumes the `Escape` key when the snip overlay is active, canceling the snip session
    /// without bubbling `Escape` to underlying canvas selections (`bvy-ui-004`).
    pub fn consume_escape(&mut self) -> bool {
        if self.is_active() {
            self.phase = SnipOverlayPhase::Inactive;
            self.selection_purpose = SnipSelectionPurpose::StandardSnip;
            self.last_selection_screen_rect = None;
            self.last_loupe_sample = None;
            self.last_loupe_panel_rect = None;
            self.hovered_window_target = None;
            self.hovered_scrollbar_pane = None;
            self.last_snapped_cursor = None;
            self.pending_live_scroll_request = None;
            self.defer_live_scroll_loop_to_app_tick = false;
            self.overlay_window_config = None;
            self.snapshot_texture = None;
            self.snapshot_texture_seq = None;
            if self.restore_studio_window_after_session {
                self.restore_studio_window_after_session = false;
                let _ = Win32StudioWindowController::set_windows_cloaked_for_live_capture(false);
            }
            true
        } else {
            false
        }
    }

    /// Begins a region selection drag at `pos` in overlay screen coordinates, applying magnetic
    /// window edge snapping when `window_auto_snap_enabled` is active.
    pub fn begin_drag(&mut self, pos: Pos2) -> bool {
        let overlay_rect = self.last_overlay_rect;
        let auto_snap =
            self.window_auto_snap_enabled && !self.selection_purpose.is_scroll_capture();
        let snap_thresh = self.window_snap_threshold_px;

        if let SnipOverlayPhase::Selecting { snapshot, anchor_pos, current_pos, .. } =
            &mut self.phase
        {
            let effective_pos = if let Some(ov_rect) = overlay_rect {
                let snapped = DesktopTopology::compute_snapped_cursor_position(
                    pos,
                    ov_rect,
                    &snapshot.virtual_bounds,
                    &snapshot.window_targets,
                    auto_snap,
                    snap_thresh,
                );
                let out_pos = snapped.overlay_pos;
                self.hovered_window_target = snapped.hovered_window.clone();
                self.last_snapped_cursor = Some(snapped);
                out_pos
            } else {
                pos
            };
            *anchor_pos = Some(effective_pos);
            *current_pos = Some(effective_pos);
            self.last_selection_screen_rect =
                Some(Rect::from_two_pos(effective_pos, effective_pos));
            true
        } else {
            false
        }
    }

    /// Updates the live selection drag endpoint, hovered monitor, magnetic window edge snap, and
    /// 8x/10x magnifier loupe sample in overlay screen coordinates.
    pub fn update_drag(&mut self, pos: Pos2, overlay_rect: Rect) -> bool {
        self.last_overlay_rect = Some(overlay_rect);
        let is_scroll_area = self.selection_purpose.is_scroll_capture();
        let allow_near_edge_fallback = is_scroll_area;
        let auto_snap = self.window_auto_snap_enabled && !is_scroll_area;
        let snap_thresh = self.window_snap_threshold_px;
        let mag = self.loupe_magnification;
        let radius = self.loupe_sample_radius;
        let show_loupe = self.show_magnifier_loupe;

        if let SnipOverlayPhase::Selecting {
            snapshot,
            anchor_pos,
            current_pos,
            hovered_monitor_id,
        } = &mut self.phase
        {
            let snapped = DesktopTopology::compute_snapped_cursor_position(
                pos,
                overlay_rect,
                &snapshot.virtual_bounds,
                &snapshot.window_targets,
                auto_snap,
                snap_thresh,
            );
            let effective_pos = snapped.overlay_pos;
            *current_pos = Some(effective_pos);
            if let Some(anchor) = *anchor_pos {
                self.last_selection_screen_rect = Some(Rect::from_two_pos(anchor, effective_pos));
            }

            let phys_x = snapped.physical_pos[0];
            let phys_y = snapped.physical_pos[1];
            *hovered_monitor_id =
                DesktopTopology::find_monitor_at_physical_point(&snapshot.monitors, phys_x, phys_y)
                    .map(|m| m.id);

            let snap_w = snapshot.image.size[0].max(1) as u32;
            let snap_h = snapshot.image.size[1].max(1) as u32;
            let raw_px = DesktopTopology::overlay_screen_to_snapshot_pixel(
                effective_pos,
                overlay_rect,
                [snap_w, snap_h],
            );
            let clamped_px =
                [raw_px[0].min(snap_w.saturating_sub(1)), raw_px[1].min(snap_h.saturating_sub(1))];
            let sample = MagnifierLoupe::sample_magnifier_loupe(snapshot, clamped_px, mag, radius);
            if show_loupe {
                let (panel_rect, _) = MagnifierLoupe::compute_loupe_panel_rect(
                    effective_pos,
                    overlay_rect,
                    sample.grid_dimension,
                    sample.magnification,
                );
                self.last_loupe_panel_rect = Some(panel_rect);
            } else {
                self.last_loupe_panel_rect = None;
            }
            self.last_loupe_sample = Some(sample);
            self.hovered_window_target = snapped.hovered_window.clone();
            self.hovered_scrollbar_pane = if is_scroll_area {
                if let Some(anchor) = *anchor_pos {
                    let drag_rect = Rect::from_two_pos(anchor, effective_pos);
                    let p0 = DesktopTopology::overlay_screen_to_snapshot_pixel(
                        drag_rect.min,
                        overlay_rect,
                        [snap_w, snap_h],
                    );
                    let p1 = DesktopTopology::overlay_screen_to_snapshot_pixel(
                        drag_rect.max,
                        overlay_rect,
                        [snap_w, snap_h],
                    );
                    let dw = p1[0].abs_diff(p0[0]);
                    let dh = p1[1].abs_diff(p0[1]);
                    if dw < 12 && dh < 12 {
                        ScrollCaptureEngine::resolve_scrollbar_pane_at_click_or_fallback(
                            snapshot,
                            [phys_x, phys_y],
                            allow_near_edge_fallback,
                        )
                    } else if dw <= 48 && dh >= 24 {
                        let min_px = p0[0].min(p1[0]) as i32;
                        let max_px = p0[0].max(p1[0]) as i32;
                        let min_py = p0[1].min(p1[1]) as i32;
                        let max_py = p0[1].max(p1[1]) as i32;
                        let strip_bounds = VirtualDesktopBounds {
                            min_x: snapshot.virtual_bounds.min_x.saturating_add(min_px),
                            min_y: snapshot.virtual_bounds.min_y.saturating_add(min_py),
                            max_x: snapshot.virtual_bounds.min_x.saturating_add(max_px),
                            max_y: snapshot.virtual_bounds.min_y.saturating_add(max_py),
                        };
                        ScrollCaptureEngine::detect_vertical_scrollbar_pane_in_strip(
                            snapshot,
                            &strip_bounds,
                        )
                        .or_else(|| {
                            ScrollCaptureEngine::resolve_scrollbar_pane_at_click_or_fallback(
                                snapshot,
                                [
                                    strip_bounds.min_x + (strip_bounds.width() as i32 / 2),
                                    strip_bounds.min_y + (strip_bounds.height() as i32 / 2),
                                ],
                                allow_near_edge_fallback,
                            )
                        })
                    } else {
                        None
                    }
                } else {
                    ScrollCaptureEngine::resolve_scrollbar_pane_at_click_or_fallback(
                        snapshot,
                        [phys_x, phys_y],
                        allow_near_edge_fallback,
                    )
                }
            } else {
                None
            };
            self.last_snapped_cursor = Some(snapped);
            true
        } else {
            false
        }
    }

    /// Commits a snip crop directly from the currently hovered `WindowSnapTarget`'s DWM visible frame
    /// bounds.
    pub fn snap_to_hovered_window(&mut self) -> Result<SnipOverlayOutcome, CaptureError> {
        let target_hwnd = {
            let SnipOverlayPhase::Selecting { snapshot, .. } = &self.phase else {
                return Err(CaptureError::OverlayNotActive);
            };
            self.hovered_window_target
                .as_ref()
                .map(|t| t.hwnd_id)
                .or_else(|| snapshot.window_targets.first().map(|t| t.hwnd_id))
        };

        let Some(hwnd_id) = target_hwnd else {
            return Err(CaptureError::RegionTooSmall {
                width: 0,
                height: 0,
                min_required: MIN_SNIP_CROP_DIMENSION,
            });
        };

        self.capture_single_window_by_hwnd(hwnd_id)
    }

    /// Captures a specific window target identified by `hwnd_id`, bringing it to foreground focus first
    /// if obscured by a higher z-order window and cropping strictly to its DWM visible
    /// frame bounds excluding Aero drop-shadow margins.
    pub fn capture_single_window_by_hwnd(
        &mut self,
        hwnd_id: usize,
    ) -> Result<SnipOverlayOutcome, CaptureError> {
        let SnipOverlayPhase::Selecting { snapshot, .. } = &mut self.phase else {
            return Err(CaptureError::OverlayNotActive);
        };

        let Some(target) = snapshot.window_targets.iter().find(|t| t.hwnd_id == hwnd_id).cloned()
        else {
            return Err(CaptureError::RegionTooSmall {
                width: 0,
                height: 0,
                min_required: MIN_SNIP_CROP_DIMENSION,
            });
        };

        let was_obscured =
            DesktopTopology::is_window_obscured_by_higher_z(&target, &snapshot.window_targets);
        let brought_to_focus = if was_obscured {
            let promoted = DesktopTopology::promote_window_to_front_z_order(
                &mut snapshot.window_targets,
                hwnd_id,
            );
            let _ = DesktopTopology::focus_win32_window_if_obscured(hwnd_id, true);
            promoted
        } else {
            false
        };

        let snap_w = snapshot.image.size[0].max(1) as u32;
        let snap_h = snapshot.image.size[1].max(1) as u32;
        let region = DesktopTopology::window_bounds_to_crop_region(
            &target.visible_bounds,
            &snapshot.virtual_bounds,
            [snap_w, snap_h],
            &snapshot.monitors,
        )?;
        let cropped_image = crop_color_image(&snapshot.image, &region)?;
        let shadow_trim_margins = target.shadow_trim_margins();
        let frame_kind = target.inferred_frame_kind();
        let receipt = SingleWindowCaptureReceipt {
            hwnd_id: target.hwnd_id,
            title: target.title.clone(),
            frame_kind,
            raw_window_bounds: target.raw_window_bounds,
            visible_bounds: target.visible_bounds,
            shadow_trim_margins,
            was_obscured,
            brought_to_focus,
            crop_region: region,
        };

        let routing_target = self.active_routing_target;
        self.hovered_window_target = Some(WindowSnapTarget {
            z_order: if brought_to_focus { 0 } else { target.z_order },
            ..target
        });
        self.last_committed_region = Some(region);
        self.last_window_capture_receipt = Some(receipt);
        self.phase = SnipOverlayPhase::Inactive;
        self.overlay_window_config = None;
        self.snapshot_texture = None;
        self.snapshot_texture_seq = None;
        Ok(SnipOverlayOutcome::Committed { cropped_image, region, routing_target })
    }

    /// Executes point-and-click single-window capture at `click_pos` in overlay screen coordinates,
    /// resolving the hovered window (including clicks inside its raw Aero drop-shadow margin), bringing
    /// it to focus if obscured, and trimming Aero drop shadows.
    pub fn capture_window_at_overlay_pos(
        &mut self,
        click_pos: Pos2,
        overlay_rect: Rect,
    ) -> Result<SnipOverlayOutcome, CaptureError> {
        let _ = self.update_drag(click_pos, overlay_rect);
        let target_hwnd = {
            let SnipOverlayPhase::Selecting { snapshot, .. } = &self.phase else {
                return Err(CaptureError::OverlayNotActive);
            };
            let phys = DesktopTopology::overlay_pos_to_physical_point(
                click_pos,
                overlay_rect,
                &snapshot.virtual_bounds,
            );
            DesktopTopology::find_window_capture_target_at_physical_point(
                &snapshot.window_targets,
                phys[0],
                phys[1],
            )
            .map(|t| t.hwnd_id)
            .or_else(|| self.hovered_window_target.as_ref().map(|t| t.hwnd_id))
        };

        let Some(hwnd_id) = target_hwnd else {
            return Err(CaptureError::RegionTooSmall {
                width: 0,
                height: 0,
                min_required: MIN_SNIP_CROP_DIMENSION,
            });
        };

        self.capture_single_window_by_hwnd(hwnd_id)
    }

    /// Performs instant single-window capture without requiring an interactive drag session, acquiring
    /// exact visible window dimensions via `DWMWA_EXTENDED_FRAME_BOUNDS` and promoting
    /// the target window to focus if obscured.
    pub fn capture_instant_single_window(
        &mut self,
        monitors: &[MonitorDescriptor],
        target_hwnd_id: Option<usize>,
        routing_target: CaptureRoutingTarget,
    ) -> Result<SnipOverlayOutcome, CaptureError> {
        if !self.is_active() {
            self.begin_session(SnipSelectionPurpose::StandardSnip, monitors, routing_target);
        } else {
            self.active_routing_target = routing_target;
        }

        let resolved_hwnd = {
            let SnipOverlayPhase::Selecting { snapshot, .. } = &self.phase else {
                return Err(CaptureError::OverlayNotActive);
            };
            let live_cursor =
                if cfg!(test) { None } else { DesktopTopology::query_win32_cursor_physical_pos() };
            let target = target_hwnd_id
                .and_then(|id| snapshot.window_targets.iter().find(|t| t.hwnd_id == id))
                .or_else(|| {
                    if self.last_snapped_cursor.is_some() {
                        self.hovered_window_target.as_ref()
                    } else {
                        None
                    }
                })
                .or_else(|| {
                    live_cursor.and_then(|[cx, cy]| {
                        DesktopTopology::find_window_capture_target_at_physical_point(
                            &snapshot.window_targets,
                            cx,
                            cy,
                        )
                    })
                })
                .or(self.hovered_window_target.as_ref())
                .or_else(|| snapshot.window_targets.first())
                .cloned();
            if let Some(ref t) = target {
                self.hovered_window_target = Some(t.clone());
            }
            target.map(|t| t.hwnd_id)
        };

        let Some(hwnd_id) = resolved_hwnd else {
            return Err(CaptureError::RegionTooSmall {
                width: 0,
                height: 0,
                min_required: MIN_SNIP_CROP_DIMENSION,
            });
        };

        self.capture_single_window_by_hwnd(hwnd_id)
    }

    /// Executes scrolling window capture and anchor strip stitching across a sequence of `slices`
    /// (`SCROLL-001`), recording both `last_scrolling_stitch_receipt`
    /// and `last_wheel_dispatch_receipts`.
    pub fn capture_scrolling_window_from_slices(
        &mut self,
        target_hwnd_id: Option<usize>,
        slices: &[ColorImage],
        routing_target: CaptureRoutingTarget,
    ) -> Result<SnipOverlayOutcome, CaptureError> {
        let center_phys = self
            .hovered_window_target
            .as_ref()
            .map(|t| {
                [
                    t.visible_bounds.min_x + (t.visible_bounds.width() as i32 / 2),
                    t.visible_bounds.min_y + (t.visible_bounds.height() as i32 / 2),
                ]
            })
            .unwrap_or([400, 300]);
        let hwnd_for_wheel = target_hwnd_id
            .or_else(|| self.hovered_window_target.as_ref().map(|t| t.hwnd_id))
            .unwrap_or(0x1001);

        let config = self.scrolling_capture_config.clone();
        let (stitched_image, receipt) =
            ScrollCaptureEngine::stitch_scrolling_slices(slices, &config, Some(hwnd_for_wheel))?;

        let dispatch_steps = receipt.step_displacements_px.len();
        self.last_wheel_dispatch_receipts.clear();
        let clamped_ticks = config.wheel_ticks_per_step.clamp(1, 64);
        let (wparam, lparam, wheel_delta) =
            ScrollCaptureEngine::encode_win32_mousewheel_params(clamped_ticks, center_phys);
        for _ in 0..dispatch_steps {
            self.last_wheel_dispatch_receipts.push(SyntheticWheelDispatchReceipt {
                hwnd_id: hwnd_for_wheel,
                center_physical_point: center_phys,
                wheel_ticks: clamped_ticks,
                wheel_delta,
                wm_mousewheel_wparam: wparam,
                wm_mousewheel_lparam: lparam,
            });
        }

        let region = CropRegion {
            x: 0,
            y: 0,
            width: stitched_image.size[0] as u32,
            height: stitched_image.size[1] as u32,
            monitor_id: Some(1),
        };
        self.active_routing_target = routing_target;
        self.last_committed_region = Some(region);
        self.last_scrolling_stitch_receipt = Some(receipt);
        self.phase = SnipOverlayPhase::Inactive;
        self.overlay_window_config = None;
        self.snapshot_texture = None;
        self.snapshot_texture_seq = None;

        Ok(SnipOverlayOutcome::Committed { cropped_image: stitched_image, region, routing_target })
    }

    /// Executes automated scrolling window capture (`SCROLL-001`)
    /// for `target_hwnd_id`:
    /// - Consumes `pending_scroll_slices` when queued for deterministic unit tests;
    /// - On live Win32 desktop windows (`DesktopTopology::is_live_win32_window(resolved_hwnd)`), acquires real GDI `BitBlt` slices
    ///   of the target window's DWM `visible_bounds` while dispatching downward mouse wheel scroll events
    ///   at the cursor/window interior across up to `step_count` steps (stopping early on `EndOfScrollReached`);
    /// - Falls back to deterministic synthetic slice generation when invoked with synthetic unit-test HWNDs.
    pub fn capture_scrolling_window(
        &mut self,
        monitors: &[MonitorDescriptor],
        target_hwnd_id: Option<usize>,
        step_count: usize,
        routing_target: CaptureRoutingTarget,
    ) -> Result<SnipOverlayOutcome, CaptureError> {
        if let Some(queued_slices) = self.pending_scroll_slices.take() {
            return self.capture_scrolling_window_from_slices(
                target_hwnd_id,
                &queued_slices,
                routing_target,
            );
        }

        if !self.is_active() {
            self.begin_session(SnipSelectionPurpose::StandardSnip, monitors, routing_target);
        } else {
            self.active_routing_target = routing_target;
        }

        let live_cursor =
            if cfg!(test) { None } else { DesktopTopology::query_win32_cursor_physical_pos() };

        let (
            resolved_hwnd,
            viewport_w,
            viewport_h,
            target_bounds_opt,
            virtual_bounds,
            was_obscured,
        ) = {
            let SnipOverlayPhase::Selecting { snapshot, .. } = &self.phase else {
                return Err(CaptureError::OverlayNotActive);
            };
            let target = target_hwnd_id
                .and_then(|id| snapshot.window_targets.iter().find(|t| t.hwnd_id == id))
                .or_else(|| {
                    if self.last_snapped_cursor.is_some() {
                        self.hovered_window_target.as_ref()
                    } else {
                        None
                    }
                })
                .or_else(|| {
                    live_cursor.and_then(|[cx, cy]| {
                        DesktopTopology::find_window_capture_target_at_physical_point(
                            &snapshot.window_targets,
                            cx,
                            cy,
                        )
                    })
                })
                .or(self.hovered_window_target.as_ref())
                .or_else(|| snapshot.window_targets.first())
                .cloned();

            match target {
                Some(t) => {
                    let obscured = DesktopTopology::is_window_obscured_by_higher_z(
                        &t,
                        &snapshot.window_targets,
                    );
                    self.hovered_window_target = Some(t.clone());
                    (
                        t.hwnd_id,
                        t.visible_bounds.width().clamp(64, 960),
                        t.visible_bounds.height().clamp(64, 480),
                        Some(t.visible_bounds),
                        snapshot.virtual_bounds,
                        obscured,
                    )
                }
                None => (0x1001, 400, 240, None, snapshot.virtual_bounds, false),
            }
        };

        let steps =
            step_count.clamp(1, self.scrolling_capture_config.max_slices.saturating_sub(1).max(1));

        #[cfg(all(target_os = "windows", not(test)))]
        {
            let _ = (viewport_w, viewport_h);
            let Some(vis_bounds) =
                target_bounds_opt.filter(|_| DesktopTopology::is_live_win32_window(resolved_hwnd))
            else {
                self.phase = SnipOverlayPhase::Inactive;
                self.overlay_window_config = None;
                self.snapshot_texture = None;
                self.snapshot_texture_seq = None;
                return Err(CaptureError::Win32GdiCaptureFailed(
                    "No eligible live desktop window found for scrolling capture".to_owned(),
                ));
            };

            let cursor_hint =
                self.last_snapped_cursor.as_ref().map(|s| s.physical_pos).or(live_cursor);
            let scroll_point =
                ScrollCaptureEngine::resolve_scroll_target_point(&vis_bounds, cursor_hint);
            let config = self.scrolling_capture_config.clone();
            let (stitched_image, receipt, live_wheel_receipts) =
                match ScrollCaptureEngine::capture_live_win32_scrolling_slices(
                    resolved_hwnd,
                    &vis_bounds,
                    &virtual_bounds,
                    scroll_point,
                    was_obscured,
                    steps,
                    &config,
                ) {
                    Ok(res) => res,
                    Err(err) => {
                        self.phase = SnipOverlayPhase::Inactive;
                        self.overlay_window_config = None;
                        self.snapshot_texture = None;
                        self.snapshot_texture_seq = None;
                        return Err(err);
                    }
                };

            let region = CropRegion {
                x: 0,
                y: 0,
                width: stitched_image.size[0] as u32,
                height: stitched_image.size[1] as u32,
                monitor_id: Some(1),
            };
            self.active_routing_target = routing_target;
            self.last_committed_region = Some(region);
            self.last_scrolling_stitch_receipt = Some(receipt);
            self.last_wheel_dispatch_receipts = live_wheel_receipts;
            self.phase = SnipOverlayPhase::Inactive;
            self.overlay_window_config = None;
            self.snapshot_texture = None;
            self.snapshot_texture_seq = None;

            Ok(SnipOverlayOutcome::Committed {
                cropped_image: stitched_image,
                region,
                routing_target,
            })
        }

        #[cfg(any(not(target_os = "windows"), test))]
        {
            let _ = (target_bounds_opt, virtual_bounds, was_obscured);
            let scroll_step_px = (viewport_h / 3).clamp(16, 160);
            let total_doc_h =
                viewport_h.saturating_add(scroll_step_px.saturating_mul(steps as u32));
            let full_doc =
                ScrollCaptureEngine::synthesize_scrollable_document_image(viewport_w, total_doc_h);
            let slices = ScrollCaptureEngine::synthesize_scrollable_document_slices(
                &full_doc,
                viewport_h,
                scroll_step_px,
                steps + 1,
                true,
            );

            self.capture_scrolling_window_from_slices(Some(resolved_hwnd), &slices, routing_target)
        }
    }

    /// Finalizes a region selection drag at `end_pos`, cropping the frozen snapshot and closing the overlay.
    /// If `self.selection_purpose.is_scroll_capture()`, resolves either the dragged region (`>= 12x12` px)
    /// for manual scroll capture (`ScrollCaptureExecutionMode::ManualRegion`) or a clicked/dragged vertical
    /// scrollbar for full-range automatic scrollbar capture (`ScrollCaptureExecutionMode::ScrollbarAutoRange`).
    /// In `StandardSnip` mode, if the user single-clicks (`< 2px` drag) while `window_auto_snap_enabled` is active and
    /// a window target is hovered, commits that window's DWM visible frame bounds.
    pub fn commit_drag(
        &mut self,
        end_pos: Pos2,
        overlay_rect: Rect,
    ) -> Result<SnipOverlayOutcome, CaptureError> {
        let _ = self.update_drag(end_pos, overlay_rect);
        if self.selection_purpose.is_scroll_capture() {
            return self.commit_scroll_capture_area(end_pos, overlay_rect);
        }

        let SnipOverlayPhase::Selecting { snapshot, anchor_pos, current_pos, .. } = &self.phase
        else {
            return Err(CaptureError::OverlayNotActive);
        };

        let Some(anchor) = *anchor_pos else {
            return Ok(SnipOverlayOutcome::None);
        };
        let current = current_pos.unwrap_or(end_pos);
        if (current - anchor).length() < 2.0
            && self.window_auto_snap_enabled
            && self.hovered_window_target.is_some()
        {
            return self.snap_to_hovered_window();
        }

        let selection_rect = Rect::from_two_pos(anchor, current);
        let snap_size = [snapshot.image.size[0] as u32, snapshot.image.size[1] as u32];

        let Some(region) = DesktopTopology::overlay_rect_to_crop_region(
            selection_rect,
            overlay_rect,
            snap_size,
            &snapshot.monitors,
            &snapshot.virtual_bounds,
        ) else {
            let p_min = DesktopTopology::overlay_screen_to_snapshot_pixel(
                selection_rect.min,
                overlay_rect,
                snap_size,
            );
            let p_max = DesktopTopology::overlay_screen_to_snapshot_pixel(
                selection_rect.max,
                overlay_rect,
                snap_size,
            );
            return Err(CaptureError::RegionTooSmall {
                width: p_max[0].abs_diff(p_min[0]),
                height: p_max[1].abs_diff(p_min[1]),
                min_required: MIN_SNIP_CROP_DIMENSION,
            });
        };

        let cropped_image = crop_color_image(&snapshot.image, &region)?;
        let routing_target = self.active_routing_target;
        self.last_committed_region = Some(region);
        self.phase = SnipOverlayPhase::Inactive;
        self.selection_purpose = SnipSelectionPurpose::StandardSnip;
        self.overlay_window_config = None;
        self.snapshot_texture = None;
        self.snapshot_texture_seq = None;
        Ok(SnipOverlayOutcome::Committed { cropped_image, region, routing_target })
    }

    /// Resolves the scroll capture area selected in `ScrollCaptureArea` or `ScrollCaptureScrollbar` mode:
    /// - Clicking (`< 12px` drag) or dragging a narrow vertical strip (`width <= 48px, height >= 24px`)
    ///   over a vertical scrollbar resolves that scrollbar's associated pane (`[pane_left, track_top, scrollbar_left, track_bottom]`)
    ///   and triggers closed-loop full-range automatic scrollbar capture (`ScrollCaptureExecutionMode::ScrollbarAutoRange`).
    /// - In `ScrollCaptureArea` mode, dragging a rectangle (`>= 12x12` px) selects that exact physical region
    ///   for user-paced manual scroll capture (`ScrollCaptureExecutionMode::ManualRegion`).
    /// - Clicking in open non-scrollbar space does NOT fall back to whole-window capture; it resets the
    ///   drag anchor and keeps the selection overlay active.
    pub fn commit_scroll_capture_area(
        &mut self,
        end_pos: Pos2,
        overlay_rect: Rect,
    ) -> Result<SnipOverlayOutcome, CaptureError> {
        let is_scrollbar_only_mode =
            self.selection_purpose == SnipSelectionPurpose::ScrollCaptureScrollbar;
        let resolved_selection = {
            let SnipOverlayPhase::Selecting { snapshot, anchor_pos, current_pos, .. } =
                &mut self.phase
            else {
                return Err(CaptureError::OverlayNotActive);
            };

            let Some(anchor) = *anchor_pos else {
                return Ok(SnipOverlayOutcome::None);
            };
            let current = current_pos.unwrap_or(end_pos);
            let snap_size = [snapshot.image.size[0] as u32, snapshot.image.size[1] as u32];
            let drag_rect = Rect::from_two_pos(anchor, current);
            let p_min = DesktopTopology::overlay_screen_to_snapshot_pixel(
                drag_rect.min,
                overlay_rect,
                snap_size,
            );
            let p_max = DesktopTopology::overlay_screen_to_snapshot_pixel(
                drag_rect.max,
                overlay_rect,
                snap_size,
            );
            let drag_w_px = p_max[0].abs_diff(p_min[0]);
            let drag_h_px = p_max[1].abs_diff(p_min[1]);

            let min_px = p_min[0].min(p_max[0]) as i32;
            let max_px = p_min[0].max(p_max[0]) as i32;
            let min_py = p_min[1].min(p_max[1]) as i32;
            let max_py = p_min[1].max(p_max[1]) as i32;
            let strip_bounds = VirtualDesktopBounds {
                min_x: snapshot.virtual_bounds.min_x.saturating_add(min_px),
                min_y: snapshot.virtual_bounds.min_y.saturating_add(min_py),
                max_x: snapshot.virtual_bounds.min_x.saturating_add(max_px),
                max_y: snapshot.virtual_bounds.min_y.saturating_add(max_py),
            };

            let scrollbar_target = if drag_w_px < 12 && drag_h_px < 12 {
                let click_phys = DesktopTopology::overlay_pos_to_physical_point(
                    current,
                    overlay_rect,
                    &snapshot.virtual_bounds,
                );
                ScrollCaptureEngine::resolve_scrollbar_pane_at_click_or_fallback(
                    snapshot, click_phys, true,
                )
            } else if drag_w_px <= 48 && drag_h_px >= 24 {
                ScrollCaptureEngine::detect_vertical_scrollbar_pane_in_strip(
                    snapshot,
                    &strip_bounds,
                )
                .or_else(|| {
                    ScrollCaptureEngine::resolve_scrollbar_pane_at_click_or_fallback(
                        snapshot,
                        [
                            strip_bounds.min_x + (strip_bounds.width() as i32 / 2),
                            strip_bounds.min_y + (strip_bounds.height() as i32 / 2),
                        ],
                        true,
                    )
                })
            } else if is_scrollbar_only_mode {
                let click_phys = DesktopTopology::overlay_pos_to_physical_point(
                    current,
                    overlay_rect,
                    &snapshot.virtual_bounds,
                );
                ScrollCaptureEngine::resolve_scrollbar_pane_at_click_or_fallback(
                    snapshot, click_phys, true,
                )
            } else {
                None
            };

            if let Some(sb) = scrollbar_target {
                let crop_reg = DesktopTopology::window_bounds_to_crop_region(
                    &sb.pane_bounds,
                    &snapshot.virtual_bounds,
                    snap_size,
                    &snapshot.monitors,
                )?;
                let initial_snap_crop = crop_color_image(&snapshot.image, &crop_reg).ok();
                let obscured = sb
                    .target_hwnd_id
                    .and_then(|id| snapshot.window_targets.iter().find(|t| t.hwnd_id == id))
                    .is_some_and(|t| {
                        DesktopTopology::is_window_obscured_by_higher_z(t, &snapshot.window_targets)
                    });
                Some((
                    ScrollCaptureExecutionMode::ScrollbarAutoRange(sb.clone()),
                    sb.pane_bounds,
                    crop_reg,
                    snapshot.virtual_bounds,
                    sb.target_hwnd_id,
                    obscured,
                    None,
                    initial_snap_crop,
                ))
            } else if is_scrollbar_only_mode || drag_w_px < 12 || drag_h_px < 12 {
                // Open-space click or undersized drag in scroll capture mode: do NOT fall back to
                // whole-window capture. Reset the drag anchor and keep selection active.
                *anchor_pos = None;
                None
            } else {
                let Some(crop_reg) = DesktopTopology::overlay_rect_to_crop_region(
                    drag_rect,
                    overlay_rect,
                    snap_size,
                    &snapshot.monitors,
                    &snapshot.virtual_bounds,
                ) else {
                    *anchor_pos = None;
                    return Ok(SnipOverlayOutcome::None);
                };

                let initial_anchor_slice = crop_color_image(&snapshot.image, &crop_reg).ok();
                let phys_bounds = VirtualDesktopBounds {
                    min_x: snapshot.virtual_bounds.min_x.saturating_add(crop_reg.x as i32),
                    min_y: snapshot.virtual_bounds.min_y.saturating_add(crop_reg.y as i32),
                    max_x: snapshot
                        .virtual_bounds
                        .min_x
                        .saturating_add((crop_reg.x + crop_reg.width) as i32),
                    max_y: snapshot
                        .virtual_bounds
                        .min_y
                        .saturating_add((crop_reg.y + crop_reg.height) as i32),
                };
                let center_phys = [
                    phys_bounds.min_x + (phys_bounds.width() as i32 / 2),
                    phys_bounds.min_y + (phys_bounds.height() as i32 / 2),
                ];
                let target = DesktopTopology::find_window_capture_target_at_physical_point(
                    &snapshot.window_targets,
                    center_phys[0],
                    center_phys[1],
                );
                let obscured = target.is_some_and(|t| {
                    DesktopTopology::is_window_obscured_by_higher_z(t, &snapshot.window_targets)
                });
                Some((
                    ScrollCaptureExecutionMode::ManualRegion,
                    phys_bounds,
                    crop_reg,
                    snapshot.virtual_bounds,
                    target.map(|t| t.hwnd_id),
                    obscured,
                    initial_anchor_slice.clone(),
                    initial_anchor_slice,
                ))
            }
        };

        let Some((
            execution_mode,
            capture_bounds,
            region,
            virtual_bounds,
            target_hwnd_id,
            was_obscured,
            initial_anchor_slice,
            initial_snapshot_crop,
        )) = resolved_selection
        else {
            self.last_selection_screen_rect = None;
            self.hovered_scrollbar_pane = None;
            return Ok(SnipOverlayOutcome::None);
        };

        let routing_target = self.active_routing_target;
        self.phase = SnipOverlayPhase::Inactive;
        self.selection_purpose = SnipSelectionPurpose::StandardSnip;
        self.hovered_scrollbar_pane = None;
        self.overlay_window_config = None;
        self.snapshot_texture = None;
        self.snapshot_texture_seq = None;

        let pending_req = PendingLiveScrollCaptureRequest {
            execution_mode,
            capture_bounds,
            region,
            virtual_bounds,
            target_hwnd_id,
            was_obscured,
            routing_target,
            initial_anchor_slice,
            initial_snapshot_crop,
        };

        if self.defer_live_scroll_loop_to_app_tick {
            self.defer_live_scroll_loop_to_app_tick = false;
            self.pending_live_scroll_request = Some(pending_req);
            return Ok(SnipOverlayOutcome::None);
        }

        self.pending_live_scroll_request = Some(pending_req);
        self.execute_pending_live_scroll_capture()
    }

    /// Returns `true` if a live scroll capture request was queued by the snip overlay and is ready
    /// to run outside the immediate overlay viewport closure.
    pub fn has_pending_live_scroll_request(&self) -> bool {
        self.pending_live_scroll_request.is_some()
    }

    /// Executes the queued `PendingLiveScrollCaptureRequest` (either manual region scroll capture or
    /// closed-loop full-range scrollbar auto-capture) once the fullscreen snip overlay has closed.
    pub fn execute_pending_live_scroll_capture(
        &mut self,
    ) -> Result<SnipOverlayOutcome, CaptureError> {
        let Some(req) = self.pending_live_scroll_request.take() else {
            return Ok(SnipOverlayOutcome::None);
        };

        let PendingLiveScrollCaptureRequest {
            execution_mode,
            capture_bounds,
            region,
            virtual_bounds,
            target_hwnd_id,
            was_obscured,
            routing_target,
            initial_anchor_slice,
            initial_snapshot_crop,
        } = req;

        if let Some(queued_slices) = self.pending_scroll_slices.take() {
            let mut outcome = self.capture_scrolling_window_from_slices(
                target_hwnd_id,
                &queued_slices,
                routing_target,
            )?;
            if let SnipOverlayOutcome::Committed { region: ref mut out_reg, .. } = outcome {
                *out_reg = region;
                self.last_committed_region = Some(region);
            }
            return Ok(outcome);
        }

        #[cfg(all(target_os = "windows", not(test)))]
        {
            let _ = initial_snapshot_crop;
            let restore_after = self.restore_studio_window_after_session;
            self.restore_studio_window_after_session = false;
            let config = self.scrolling_capture_config.clone();

            match execution_mode {
                ScrollCaptureExecutionMode::ScrollbarAutoRange(sb_target) => {
                    let auto_res = ScrollCaptureEngine::run_live_win32_scrollbar_auto_capture(
                        &sb_target,
                        &virtual_bounds,
                        was_obscured,
                        &config,
                    );
                    if restore_after {
                        let _ = Win32StudioWindowController::set_windows_cloaked_for_live_capture(
                            false,
                        );
                    }
                    match auto_res? {
                        Some((stitched_image, receipt, wheel_receipts)) => {
                            let final_region = CropRegion {
                                x: region.x,
                                y: region.y,
                                width: stitched_image.size[0] as u32,
                                height: stitched_image.size[1] as u32,
                                monitor_id: region.monitor_id,
                            };
                            self.active_routing_target = routing_target;
                            self.last_committed_region = Some(final_region);
                            self.last_scrolling_stitch_receipt = Some(receipt);
                            self.last_wheel_dispatch_receipts = wheel_receipts;
                            Ok(SnipOverlayOutcome::Committed {
                                cropped_image: stitched_image,
                                region: final_region,
                                routing_target,
                            })
                        }
                        None => Ok(SnipOverlayOutcome::Cancelled),
                    }
                }
                ScrollCaptureExecutionMode::ManualRegion => {
                    let loop_res = ScrollCaptureEngine::run_live_win32_manual_scroll_capture_loop(
                        &capture_bounds,
                        &virtual_bounds,
                        target_hwnd_id,
                        was_obscured,
                        initial_anchor_slice,
                        &config,
                    );
                    if restore_after {
                        let _ = Win32StudioWindowController::set_windows_cloaked_for_live_capture(
                            false,
                        );
                    }
                    match loop_res? {
                        Some((stitched_image, receipt)) => {
                            let final_region = CropRegion {
                                x: region.x,
                                y: region.y,
                                width: stitched_image.size[0] as u32,
                                height: stitched_image.size[1] as u32,
                                monitor_id: region.monitor_id,
                            };
                            self.active_routing_target = routing_target;
                            self.last_committed_region = Some(final_region);
                            self.last_scrolling_stitch_receipt = Some(receipt);
                            self.last_wheel_dispatch_receipts.clear();
                            Ok(SnipOverlayOutcome::Committed {
                                cropped_image: stitched_image,
                                region: final_region,
                                routing_target,
                            })
                        }
                        None => Ok(SnipOverlayOutcome::Cancelled),
                    }
                }
            }
        }

        #[cfg(any(not(target_os = "windows"), test))]
        {
            let _ = (virtual_bounds, was_obscured, initial_anchor_slice, initial_snapshot_crop);
            match execution_mode {
                ScrollCaptureExecutionMode::ScrollbarAutoRange(sb_target) => {
                    let vp_w = sb_target.pane_bounds.width().clamp(64, 960);
                    let vp_h = sb_target.pane_bounds.height().clamp(64, 480);
                    let scroll_step_px = (vp_h / 3).clamp(16, 120);
                    let steps = 5usize;
                    let total_doc_h =
                        vp_h.saturating_add(scroll_step_px.saturating_mul(steps as u32));
                    let full_doc = ScrollCaptureEngine::synthesize_scrollable_document_image(
                        vp_w,
                        total_doc_h,
                    );
                    let initial_offset_px = if sb_target.is_thumb_at_top() {
                        0
                    } else {
                        scroll_step_px.saturating_mul(2)
                    };
                    let (stitched_image, receipt, wheel_receipts) =
                        ScrollCaptureEngine::simulate_scrollbar_auto_capture_from_document(
                            &full_doc,
                            vp_h,
                            scroll_step_px,
                            initial_offset_px,
                            &self.scrolling_capture_config,
                            target_hwnd_id,
                            sb_target.interior_scroll_point(),
                        )?;
                    let final_region = CropRegion {
                        x: region.x,
                        y: region.y,
                        width: region.width,
                        height: stitched_image.size[1] as u32,
                        monitor_id: region.monitor_id,
                    };
                    self.active_routing_target = routing_target;
                    self.last_committed_region = Some(final_region);
                    self.last_scrolling_stitch_receipt = Some(receipt);
                    self.last_wheel_dispatch_receipts = wheel_receipts;
                    Ok(SnipOverlayOutcome::Committed {
                        cropped_image: stitched_image,
                        region: final_region,
                        routing_target,
                    })
                }
                ScrollCaptureExecutionMode::ManualRegion => {
                    let vp_w = capture_bounds.width().clamp(64, 960);
                    let vp_h = capture_bounds.height().clamp(64, 480);
                    let scroll_step_px = (vp_h / 3).clamp(16, 120);
                    let steps = 4usize;
                    let total_doc_h =
                        vp_h.saturating_add(scroll_step_px.saturating_mul(steps as u32));
                    let full_doc = ScrollCaptureEngine::synthesize_scrollable_document_image(
                        vp_w,
                        total_doc_h,
                    );
                    let slices = ScrollCaptureEngine::synthesize_scrollable_document_slices(
                        &full_doc,
                        vp_h,
                        scroll_step_px,
                        steps + 1,
                        true,
                    );
                    let mut outcome = self.capture_scrolling_window_from_slices(
                        target_hwnd_id,
                        &slices,
                        routing_target,
                    )?;
                    if let SnipOverlayOutcome::Committed { region: ref mut out_reg, .. } = outcome {
                        let final_region = CropRegion {
                            x: region.x,
                            y: region.y,
                            width: out_reg.width,
                            height: out_reg.height,
                            monitor_id: region.monitor_id,
                        };
                        *out_reg = final_region;
                        self.last_committed_region = Some(final_region);
                    }
                    Ok(outcome)
                }
            }
        }
    }

    /// Crops the entire bounds of `monitor_id` (or the full virtual desktop if `monitor_id == 0`) from the active snapshot.
    pub fn select_full_monitor(
        &mut self,
        monitor_id: u32,
    ) -> Result<SnipOverlayOutcome, CaptureError> {
        let SnipOverlayPhase::Selecting { snapshot, .. } = &self.phase else {
            return Err(CaptureError::OverlayNotActive);
        };

        let snap_w = snapshot.image.size[0] as u32;
        let snap_h = snapshot.image.size[1] as u32;
        let vb = snapshot.virtual_bounds;

        let region = if monitor_id == 0 {
            CropRegion { x: 0, y: 0, width: snap_w, height: snap_h, monitor_id: None }
        } else {
            let mon = snapshot
                .monitors
                .iter()
                .find(|m| m.id == monitor_id)
                .ok_or(CaptureError::MonitorNotFound(monitor_id))?;
            let rel_x0 = ((mon.physical_origin[0] - vb.min_x).max(0) as f32 / vb.width() as f32
                * snap_w as f32)
                .round() as u32;
            let rel_y0 = ((mon.physical_origin[1] - vb.min_y).max(0) as f32 / vb.height() as f32
                * snap_h as f32)
                .round() as u32;
            let rel_w = ((mon.physical_size[0] as f32 / vb.width() as f32) * snap_w as f32)
                .round()
                .max(MIN_SNIP_CROP_DIMENSION as f32) as u32;
            let rel_h = ((mon.physical_size[1] as f32 / vb.height() as f32) * snap_h as f32)
                .round()
                .max(MIN_SNIP_CROP_DIMENSION as f32) as u32;

            let x = rel_x0.min(snap_w.saturating_sub(MIN_SNIP_CROP_DIMENSION));
            let y = rel_y0.min(snap_h.saturating_sub(MIN_SNIP_CROP_DIMENSION));
            let width = rel_w.min(snap_w.saturating_sub(x));
            let height = rel_h.min(snap_h.saturating_sub(y));
            CropRegion { x, y, width, height, monitor_id: Some(mon.id) }
        };

        let cropped_image = crop_color_image(&snapshot.image, &region)?;
        let routing_target = self.active_routing_target;
        self.last_committed_region = Some(region);
        self.phase = SnipOverlayPhase::Inactive;
        self.overlay_window_config = None;
        self.snapshot_texture = None;
        self.snapshot_texture_seq = None;
        Ok(SnipOverlayOutcome::Committed { cropped_image, region, routing_target })
    }
}

/// Computes the 4 non-overlapping dimming scrim rectangles (`[top, bottom, left, right]`) surrounding
/// `selection_rect` inside `overlay_rect` so the interior selection cutout remains crystal-clear.
pub fn compute_dim_scrim_quadrants(overlay_rect: Rect, selection_rect: Rect) -> [Rect; 4] {
    let clamped_sel = selection_rect.intersect(overlay_rect);
    let top = Rect::from_min_max(
        overlay_rect.min,
        Pos2::new(overlay_rect.max.x, clamped_sel.min.y.max(overlay_rect.min.y)),
    );
    let bottom = Rect::from_min_max(
        Pos2::new(overlay_rect.min.x, clamped_sel.max.y.min(overlay_rect.max.y)),
        overlay_rect.max,
    );
    let left = Rect::from_min_max(
        Pos2::new(overlay_rect.min.x, clamped_sel.min.y.max(overlay_rect.min.y)),
        Pos2::new(
            clamped_sel.min.x.max(overlay_rect.min.x),
            clamped_sel.max.y.min(overlay_rect.max.y),
        ),
    );
    let right = Rect::from_min_max(
        Pos2::new(
            clamped_sel.max.x.min(overlay_rect.max.x),
            clamped_sel.min.y.max(overlay_rect.min.y),
        ),
        Pos2::new(overlay_rect.max.x, clamped_sel.max.y.min(overlay_rect.max.y)),
    );
    [top, bottom, left, right]
}

/// Spawns or updates the OS-level borderless topmost multi-monitor viewport when `overlay.is_active()`,
/// rendering the frozen desktop texture and 4-quadrant crop UI inside it.
pub fn render_snip_overlay_viewport(
    ctx: &egui::Context,
    palette: &SoulSnipPalette,
    overlay: &mut SnipOverlayState,
) -> SnipOverlayOutcome {
    let virtual_bounds = match &overlay.phase {
        SnipOverlayPhase::Selecting { snapshot, .. } => snapshot.virtual_bounds,
        SnipOverlayPhase::Inactive => return SnipOverlayOutcome::None,
    };

    let viewport_builder = build_snip_overlay_viewport(&virtual_bounds);
    let viewport_id = ViewportId::from_hash_of(SNIP_OVERLAY_VIEWPORT_ID);
    let mut outcome = SnipOverlayOutcome::None;

    ctx.show_viewport_immediate(viewport_id, viewport_builder, |ui, class| {
        if matches!(class, ViewportClass::Immediate) {
            let _ = apply_win32_topmost_overlay_bounds(&virtual_bounds);
            if ui.ctx().input(|i| i.key_pressed(egui::Key::Escape)) {
                overlay.consume_escape();
                outcome = SnipOverlayOutcome::Cancelled;
                return;
            }
        }
        outcome = render_snip_crop_overlay(ui, palette, overlay);
    });

    outcome
}

/// Ensures a `ColorImage` fits within the active renderer's `max_texture_side` limit when uploading
/// a GPU preview `TextureHandle`, while leaving the underlying `FrozenDesktopSnapshot::image` at
/// full native physical resolution for pixel-exact cropping.
pub fn fit_image_for_gpu_texture(image: &ColorImage, max_texture_side: usize) -> ColorImage {
    let limit = max_texture_side.max(64);
    let src_w = image.size[0].max(1);
    let src_h = image.size[1].max(1);
    if src_w <= limit && src_h <= limit {
        return image.clone();
    }

    let scale = (limit as f32 / src_w as f32).min(limit as f32 / src_h as f32);
    let dst_w = ((src_w as f32 * scale).floor() as usize).clamp(1, limit);
    let dst_h = ((src_h as f32 * scale).floor() as usize).clamp(1, limit);
    let mut pixels = Vec::with_capacity(dst_w * dst_h);
    for y in 0..dst_h {
        let sy = (y * src_h / dst_h).min(src_h - 1);
        let row_offset = sy * src_w;
        for x in 0..dst_w {
            let sx = (x * src_w / dst_w).min(src_w - 1);
            pixels.push(image.pixels[row_offset + sx]);
        }
    }

    ColorImage { size: [dst_w, dst_h], source_size: Vec2::new(src_w as f32, src_h as f32), pixels }
}

/// Renders the frozen desktop snapshot texture, 4-quadrant dimming scrim, hollow cyan selection frame,
/// DWM window auto-snap highlight, crosshair guides, live pixel dimension badge, and 8x/10x magnifier
/// loupe inside the active snip overlay.
pub fn render_snip_crop_overlay(
    ui: &mut Ui,
    palette: &SoulSnipPalette,
    overlay: &mut SnipOverlayState,
) -> SnipOverlayOutcome {
    if !overlay.is_active() {
        return SnipOverlayOutcome::None;
    }

    let ctx = ui.ctx().clone();
    let overlay_rect = ctx.input(|i| i.viewport().inner_rect).unwrap_or_else(|| {
        let content = ctx.content_rect();
        if content.width() > 1.0
            && content.height() > 1.0
            && content.width().is_finite()
            && content.height().is_finite()
        {
            content
        } else {
            ui.max_rect()
        }
    });
    overlay.last_overlay_rect = Some(overlay_rect);

    // Upload the frozen desktop ColorImage into a GPU texture handle once per capture sequence.
    if let SnipOverlayPhase::Selecting { snapshot, .. } = &overlay.phase
        && (overlay.snapshot_texture_seq != Some(snapshot.captured_at_seq)
            || overlay.snapshot_texture.is_none())
    {
        let max_tex_side = ctx.input(|i| i.max_texture_side);
        let gpu_image = fit_image_for_gpu_texture(&snapshot.image, max_tex_side);
        let tex = ctx.load_texture(
            format!("soulsnip_frozen_desktop_seq_{}", snapshot.captured_at_seq),
            gpu_image,
            TextureOptions::LINEAR,
        );
        overlay.snapshot_texture = Some(tex);
        overlay.snapshot_texture_seq = Some(snapshot.captured_at_seq);
    }

    let mut outcome = SnipOverlayOutcome::None;

    Area::new(Id::new("soulsnip_fullscreen_snip_crop_overlay"))
        .fixed_pos(overlay_rect.min)
        .order(Order::Tooltip)
        .show(&ctx, |ui| {
            ui.set_min_size(overlay_rect.size());
            ui.set_max_size(overlay_rect.size());

            // Hit-testable full-surface sense absorbs pointer movement and clicks so they never pass
            // through to underlying desktop windows.
            let response = ui.allocate_rect(overlay_rect, Sense::click_and_drag());
            ctx.set_cursor_icon(CursorIcon::Crosshair);

            let (
                pointer_pos,
                primary_pressed,
                primary_released,
                secondary_clicked,
                toggle_zoom_pressed,
                toggle_snap_pressed,
                scroll_capture_pressed,
                scrollbar_capture_pressed,
            ) = ctx.input(|input| {
                let pos = input
                    .pointer
                    .hover_pos()
                    .or_else(|| input.pointer.interact_pos());
                (
                    pos,
                    input.pointer.primary_pressed(),
                    input.pointer.primary_released(),
                    input.pointer.secondary_clicked(),
                    input.key_pressed(egui::Key::Z) || input.key_pressed(egui::Key::M),
                    input.key_pressed(egui::Key::W) || input.key_pressed(egui::Key::Tab),
                    input.key_pressed(egui::Key::S),
                    input.key_pressed(egui::Key::B),
                )
            });

            if secondary_clicked {
                overlay.consume_escape();
                outcome = SnipOverlayOutcome::Cancelled;
                return;
            }

            if toggle_zoom_pressed {
                overlay.toggle_loupe_magnification();
            }
            if toggle_snap_pressed {
                overlay.window_auto_snap_enabled = !overlay.window_auto_snap_enabled;
            }
            if scroll_capture_pressed {
                if overlay.pending_scroll_slices.is_some() {
                    let target_hwnd = overlay.hovered_window_target.as_ref().map(|t| t.hwnd_id);
                    let routing = overlay.active_routing_target;
                    if let Ok(committed @ SnipOverlayOutcome::Committed { .. }) =
                        overlay.capture_scrolling_window(&[], target_hwnd, 12, routing)
                    {
                        outcome = committed;
                        return;
                    }
                } else {
                    overlay.selection_purpose = SnipSelectionPurpose::ScrollCaptureArea;
                }
            }
            if scrollbar_capture_pressed {
                overlay.selection_purpose = SnipSelectionPurpose::ScrollCaptureScrollbar;
            }

            if let Some(pos) = pointer_pos {
                if primary_pressed && overlay_rect.contains(pos) {
                    overlay.begin_drag(pos);
                    overlay.update_drag(pos, overlay_rect);
                } else {
                    overlay.update_drag(pos, overlay_rect);
                }

                if primary_released {
                    #[cfg(all(target_os = "windows", not(test)))]
                    if overlay.selection_purpose.is_scroll_capture()
                        && overlay.pending_scroll_slices.is_none()
                    {
                        overlay.defer_live_scroll_loop_to_app_tick = true;
                    }
                    let commit_res = overlay.commit_drag(pos, overlay_rect);
                    overlay.defer_live_scroll_loop_to_app_tick = false;
                    match commit_res {
                        Ok(committed @ SnipOverlayOutcome::Committed { .. }) => {
                            if overlay.restore_studio_window_after_session {
                                overlay.restore_studio_window_after_session = false;
                                let _ = Win32StudioWindowController::set_windows_cloaked_for_live_capture(false);
                            }
                            outcome = committed;
                            return;
                        }
                        Ok(SnipOverlayOutcome::Cancelled) => {
                            if overlay.restore_studio_window_after_session {
                                overlay.restore_studio_window_after_session = false;
                                let _ = Win32StudioWindowController::set_windows_cloaked_for_live_capture(false);
                            }
                            outcome = SnipOverlayOutcome::Cancelled;
                            return;
                        }
                        Ok(SnipOverlayOutcome::None)
                            if overlay.has_pending_live_scroll_request() =>
                        {
                            ctx.request_repaint();
                            return;
                        }
                        Err(_) if !overlay.is_active() => {
                            if overlay.restore_studio_window_after_session {
                                overlay.restore_studio_window_after_session = false;
                                let _ = Win32StudioWindowController::set_windows_cloaked_for_live_capture(false);
                            }
                            outcome = SnipOverlayOutcome::Cancelled;
                            return;
                        }
                        _ => {}
                    }
                }
            }

            let painter = ui.painter();
            let scrim_color = Color32::from_rgba_unmultiplied(8, 10, 14, overlay.dim_scrim_alpha);

            // Paint the frozen t=0 desktop snapshot texture across the entire overlay background.
            if let Some(tex) = &overlay.snapshot_texture {
                painter.image(
                    tex.id(),
                    overlay_rect,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
            }

            let mut loupe_cursor_and_sample: Option<(Pos2, LoupeSample)> = None;

            if let SnipOverlayPhase::Selecting {
                snapshot,
                anchor_pos,
                current_pos,
                hovered_monitor_id,
            } = &overlay.phase
            {
                let active_sel = match (*anchor_pos, *current_pos) {
                    (Some(a), Some(c)) if (c - a).length() >= 2.0 => Some(Rect::from_two_pos(a, c)),
                    _ => None,
                };

                if let Some(sb_target) = &overlay
                    .hovered_scrollbar_pane
                    .as_ref()
                    .filter(|_| overlay.selection_purpose.is_scroll_capture())
                {
                    let pane_rect = DesktopTopology::physical_bounds_to_overlay_rect(
                        &sb_target.pane_bounds,
                        &snapshot.virtual_bounds,
                        overlay_rect,
                    );
                    let sb_rect = DesktopTopology::physical_bounds_to_overlay_rect(
                        &sb_target.scrollbar_bounds,
                        &snapshot.virtual_bounds,
                        overlay_rect,
                    );
                    let quadrants = compute_dim_scrim_quadrants(overlay_rect, pane_rect);
                    for q in quadrants {
                        if q.width() > 0.0 && q.height() > 0.0 {
                            painter.rect_filled(q, CornerRadius::ZERO, scrim_color);
                        }
                    }
                    painter.rect_stroke(
                        pane_rect,
                        CornerRadius::ZERO,
                        Stroke::new(2.0, palette.accent_primary),
                        StrokeKind::Outside,
                    );
                    painter.rect_stroke(
                        sb_rect,
                        CornerRadius::ZERO,
                        Stroke::new(2.0, Color32::from_rgb(0, 229, 255)),
                        StrokeKind::Inside,
                    );
                    let sb_label = format!(
                        "Scrollbar Auto-Capture: {} x {} px (Click scrollbar to auto-scroll & stitch full range)",
                        sb_target.pane_bounds.width(),
                        sb_target.pane_bounds.height()
                    );
                    let badge_pos = Pos2::new(
                        pane_rect.min.x.max(overlay_rect.min.x + 8.0),
                        (pane_rect.min.y - 24.0).max(overlay_rect.min.y + 8.0),
                    );
                    let badge_rect = Rect::from_min_size(badge_pos, vec2(430.0, 20.0));
                    painter.rect(
                        badge_rect,
                        CornerRadius::same(4),
                        palette.panel_bg,
                        Stroke::new(1.0, Color32::from_rgb(0, 229, 255)),
                        StrokeKind::Inside,
                    );
                    painter.text(
                        badge_rect.center(),
                        Align2::CENTER_CENTER,
                        sb_label,
                        FontId::proportional(11.0),
                        palette.text_primary,
                    );
                } else if let Some(sel_rect) = active_sel {
                    let quadrants = compute_dim_scrim_quadrants(overlay_rect, sel_rect);
                    for q in quadrants {
                        if q.width() > 0.0 && q.height() > 0.0 {
                            painter.rect_filled(q, CornerRadius::ZERO, scrim_color);
                        }
                    }

                    // 4-bar high-contrast selection frame elevated above scrim
                    painter.rect_stroke(
                        sel_rect,
                        CornerRadius::ZERO,
                        Stroke::new(2.0, palette.accent_primary),
                        StrokeKind::Outside,
                    );

                    // Dimension and coordinate pill badge
                    let snap_size = [snapshot.image.size[0] as u32, snapshot.image.size[1] as u32];
                    let p0 = DesktopTopology::overlay_screen_to_snapshot_pixel(sel_rect.min, overlay_rect, snap_size);
                    let p1 = DesktopTopology::overlay_screen_to_snapshot_pixel(sel_rect.max, overlay_rect, snap_size);
                    let x0 = p0[0].min(p1[0]);
                    let y0 = p0[1].min(p1[1]);
                    let w_px = p1[0].abs_diff(p0[0]);
                    let h_px = p1[1].abs_diff(p0[1]);
                    let dim_label = format!(
                        "{w_px} x {h_px} px @ ({x0}, {y0}) | Mon #{}",
                        hovered_monitor_id.unwrap_or(1)
                    );
                    let badge_pos = Pos2::new(
                        sel_rect.min.x.max(overlay_rect.min.x + 8.0),
                        (sel_rect.min.y - 24.0).max(overlay_rect.min.y + 8.0),
                    );
                    let badge_rect = Rect::from_min_size(badge_pos, vec2(220.0, 20.0));
                    painter.rect(
                        badge_rect,
                        CornerRadius::same(4),
                        palette.panel_bg,
                        Stroke::new(1.0, palette.accent_primary),
                        StrokeKind::Inside,
                    );
                    painter.text(
                        badge_rect.center(),
                        Align2::CENTER_CENTER,
                        dim_label,
                        FontId::proportional(11.0),
                        palette.text_primary,
                    );
                } else if overlay.window_auto_snap_enabled
                    && !overlay.selection_purpose.is_scroll_capture()
                {
                    if let Some(target) = &overlay.hovered_window_target {
                        let preview_bounds = target.visible_bounds;
                        let win_rect = DesktopTopology::physical_bounds_to_overlay_rect(
                            &preview_bounds,
                            &snapshot.virtual_bounds,
                            overlay_rect,
                        );
                        let quadrants = compute_dim_scrim_quadrants(overlay_rect, win_rect);
                        for q in quadrants {
                            if q.width() > 0.0 && q.height() > 0.0 {
                                painter.rect_filled(q, CornerRadius::ZERO, scrim_color);
                            }
                        }
                        painter.rect_stroke(
                            win_rect,
                            CornerRadius::ZERO,
                            Stroke::new(2.0, palette.accent_primary),
                            StrokeKind::Outside,
                        );
                        let win_label = format!(
                            "Snap: {} ({} x {} px)",
                            target.title,
                            target.width(),
                            target.height()
                        );
                        let badge_pos = Pos2::new(
                            win_rect.min.x.max(overlay_rect.min.x + 8.0),
                            (win_rect.min.y - 24.0).max(overlay_rect.min.y + 8.0),
                        );
                        let badge_rect = Rect::from_min_size(badge_pos, vec2(280.0, 20.0));
                        painter.rect(
                            badge_rect,
                            CornerRadius::same(4),
                            palette.panel_bg,
                            Stroke::new(1.0, palette.accent_primary),
                            StrokeKind::Inside,
                        );
                        painter.text(
                            badge_rect.center(),
                            Align2::CENTER_CENTER,
                            win_label,
                            FontId::proportional(11.0),
                            palette.text_primary,
                        );
                    } else {
                        painter.rect_filled(overlay_rect, CornerRadius::ZERO, scrim_color);
                    }
                } else {
                    painter.rect_filled(overlay_rect, CornerRadius::ZERO, scrim_color);
                }

                // Full-span crosshair guide lines at live cursor position (highlighting magnetic edge snaps)
                let live_cursor = current_pos.unwrap_or_else(|| overlay_rect.center());
                if overlay.show_crosshair_guides && current_pos.is_some() {
                    let x_snapped = overlay
                        .last_snapped_cursor
                        .as_ref()
                        .is_some_and(|s| s.snapped_x_edge.is_some());
                    let y_snapped = overlay
                        .last_snapped_cursor
                        .as_ref()
                        .is_some_and(|s| s.snapped_y_edge.is_some());
                    let h_stroke = if y_snapped {
                        Stroke::new(1.5, Color32::WHITE)
                    } else {
                        Stroke::new(1.0, palette.accent_primary.gamma_multiply(0.75))
                    };
                    let v_stroke = if x_snapped {
                        Stroke::new(1.5, Color32::WHITE)
                    } else {
                        Stroke::new(1.0, palette.accent_primary.gamma_multiply(0.75))
                    };
                    painter.line_segment(
                        [
                            Pos2::new(overlay_rect.min.x, live_cursor.y),
                            Pos2::new(overlay_rect.max.x, live_cursor.y),
                        ],
                        h_stroke,
                    );
                    painter.line_segment(
                        [
                            Pos2::new(live_cursor.x, overlay_rect.min.y),
                            Pos2::new(live_cursor.x, overlay_rect.max.y),
                        ],
                        v_stroke,
                    );
                }

                if overlay.show_magnifier_loupe
                    && let Some(sample) = &overlay.last_loupe_sample {
                        loupe_cursor_and_sample = Some((live_cursor, sample.clone()));
                    }

                // Top instruction HUD pill
                let hud_rect = Rect::from_center_size(
                    Pos2::new(overlay_rect.center().x, overlay_rect.min.y + 26.0),
                    vec2(720.0, 30.0),
                );
                let hud_frame = Frame::NONE
                    .fill(palette.panel_bg)
                    .corner_radius(CornerRadius::same(6))
                    .stroke(Stroke::new(1.0, palette.border_focused_stroke))
                    .inner_margin(Margin::symmetric(10, 4));
                let mut hud_ui = ui.new_child(egui::UiBuilder::new().max_rect(hud_rect));
                hud_frame.show(&mut hud_ui, |ui| {
                    ui.horizontal_centered(|ui| {
                        let hud_text = match overlay.selection_purpose {
                            SnipSelectionPurpose::ScrollCaptureArea => {
                                "Scroll Capture: Drag a rectangle to manual-scroll, or click a scrollbar (B) to auto-scroll full range (Esc to cancel)".to_owned()
                            }
                            SnipSelectionPurpose::ScrollCaptureScrollbar => {
                                "Scrollbar Auto-Capture: Click or drag a vertical scrollbar to auto-scroll & stitch its full range | Region Mode: (S) | Esc to cancel".to_owned()
                            }
                            SnipSelectionPurpose::StandardSnip => {
                                format!(
                                    "Snip Overlay ({} displays, {}x{} virtual) | Loupe: {}x (Z) | Window Snap: {} (W) | Scroll: (S) | Scrollbar: (B) | Esc to cancel",
                                    snapshot.monitors.len(),
                                    snapshot.virtual_bounds.width(),
                                    snapshot.virtual_bounds.height(),
                                    overlay.loupe_magnification,
                                    if overlay.window_auto_snap_enabled { "ON" } else { "OFF" }
                                )
                            }
                        };
                        ui.label(
                            RichText::new(hud_text)
                                .size(11.0)
                                .color(palette.text_primary),
                        );
                    });
                });
            }

            if let Some((cursor_pos, sample)) = loupe_cursor_and_sample {
                let panel_rect = MagnifierLoupe::render_magnifier_loupe(
                    ui.painter(),
                    palette,
                    overlay_rect,
                    cursor_pos,
                    &sample,
                );
                overlay.last_loupe_panel_rect = Some(panel_rect);
            }

            let _ = response;
        });

    outcome
}
