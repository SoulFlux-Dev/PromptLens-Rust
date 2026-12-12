//! Screen capture subsystem: multi-monitor GDI snapshots, window snapping, magnifier loupe, scrolling stitcher, global hotkeys, and snip overlay.

mod correlation;
mod daemon;
mod desktop;
mod hotkeys;
mod loupe;
mod overlay;
mod scroll;
mod scrollbar;

pub use correlation::*;
use daemon::STUDIO_CAPTURE_RUNTIME;
pub use daemon::{
    DaemonCaptureEvent, DaemonLifecycleStatus, GlobalHotkeyDaemon, WIN32_HOTKEY_ID_BASE,
    WIN32_WM_HOTKEY, Win32StudioWindowController,
};
#[cfg(test)]
use daemon::{
    StudioCaptureRuntimeState, StudioPlacementDispatcher, StudioPlacementIntent,
    StudioWindowPlacement, compact_parked_outer_size,
};
pub use desktop::{
    AeroShadowTrimMargins, CaptureError, CropRegion, DesktopTopology, FrozenDesktopSnapshot,
    MonitorDescriptor, SingleWindowCaptureReceipt, SnappedCursorPosition, VirtualDesktopBounds,
    WindowFrameKind, WindowSnapTarget, bgra8_to_color_image, crop_color_image,
};
#[cfg(not(test))]
use egui::ColorImage;
#[cfg(test)]
use egui::{Color32, ColorImage, Pos2, Rect, Vec2, WindowLevel, vec2};
pub use hotkeys::*;
pub use loupe::{LoupeSample, MagnifierLoupe};
pub use overlay::{
    OverlayWindowConfig, PendingLiveScrollCaptureRequest, ScrollCaptureExecutionMode,
    SnipOverlayOutcome, SnipOverlayPhase, SnipOverlayState, SnipSelectionPurpose,
    apply_win32_topmost_overlay_bounds, build_snip_overlay_viewport, compute_dim_scrim_quadrants,
    fit_image_for_gpu_texture, render_snip_crop_overlay, render_snip_overlay_viewport,
};
pub use scroll::{
    HollowScrollFrameGeometry, LiveScrollSessionOwnershipGuard, ScrollCaptureDirection,
    ScrollCaptureEngine, ScrollbarAutoStepOutcome, ScrollbarPaneTarget, ScrollingCaptureConfig,
    ScrollingStitchAccumulator, SyntheticWheelDispatchReceipt,
};
#[cfg(all(target_os = "windows", test))]
use windows::Win32::Foundation::RECT;

/// Native capture, tray residency and global capture hotkeys currently use Win32.
pub const fn native_desktop_integration_available() -> bool {
    cfg!(target_os = "windows")
}

pub const ALPHA_CAPABILITY_NOTE: &str = "Alpha - needs testing. Use your OS screenshot tool, then Open or paste the image. Native capture, scrolling capture, global capture hotkeys and tray residency are unavailable.";

/// Keep explicitly isolated unit-test simulation separate from runtime capabilities.
pub(crate) fn desktop_integration_enabled() -> bool {
    #[cfg(test)]
    if crate::native_test_io_disabled() {
        return true;
    }
    native_desktop_integration_available()
}

/// Minimum width and height in pixels required to commit a snip crop selection.
pub const MIN_SNIP_CROP_DIMENSION: u32 = 4;

/// Default alpha opacity (0..=255) for the 4-quadrant dimming scrim surrounding the crop cutout.
pub const DEFAULT_DIM_SCRIM_ALPHA: u8 = 140;

/// Maximum target wake latency in milliseconds for the resident global hotkey daemon.
pub const DAEMON_LAUNCH_BUDGET_MS: u64 = 20;

/// Combined Win32 GDI raster-operation constant (`CAPTUREBLT | SRCCOPY = 0x40CC0020`) for layered desktop freeze.
pub const GDI_CAPTUREBLT_SRCCOPY: u32 = 0x40CC_0020;

/// Immediate viewport identifier for the OS-level borderless topmost multi-monitor snip overlay.
pub const SNIP_OVERLAY_VIEWPORT_ID: &str = "soulsnip_snip_overlay_viewport";

/// OS window title used by the borderless topmost snip overlay viewport.
pub const SNIP_OVERLAY_WINDOW_TITLE: &str = "Soul Snip Capture Overlay";

/// Supported 8x pixel grid magnification factor for the interactive snip loupe.
pub const LOUPE_MAGNIFICATION_8X: u32 = 8;

/// Supported 10x pixel grid magnification factor for the interactive snip loupe.
pub const LOUPE_MAGNIFICATION_10X: u32 = 10;

/// Default magnification factor (10x) for the interactive snip loupe.
pub const DEFAULT_LOUPE_MAGNIFICATION: u32 = LOUPE_MAGNIFICATION_10X;

/// Default half-width sample radius (7 -> 15x15 pixel grid) for the interactive snip loupe.
pub const DEFAULT_LOUPE_SAMPLE_RADIUS: u32 = 7;

/// Default magnetic edge-snap threshold in physical desktop pixels for window boundary snapping.
pub const DEFAULT_WINDOW_SNAP_THRESHOLD_PX: i32 = 12;

/// Rightmost margin in pixels masked out during inner-strip anchor correlation so moving scrollbar
/// thumbs never distort vertical displacement detection (`SCROLL-001`).
pub const SCROLLBAR_RIGHT_MASK_PX: u32 = 20;

/// Default left border margin in pixels excluded during inner-strip correlation (`SCROLL-001`).
pub const DEFAULT_LEFT_BORDER_MASK_PX: u32 = 4;

/// Default vertical height in pixels of the horizontal anchor reference strip (`SCROLL-001`).
pub const DEFAULT_ANCHOR_STRIP_HEIGHT_PX: u32 = 24;

/// Default bottom offset in pixels above the window bottom edge from which the anchor strip is sampled (`SCROLL-001`).
pub const DEFAULT_ANCHOR_BOTTOM_OFFSET_PX: u32 = 28;

/// Default number of downward mouse wheel notches dispatched per scrolling capture step (`SCROLL-001`).
pub const DEFAULT_SCROLL_WHEEL_TICKS_PER_STEP: u32 = 3;

/// Standard Win32 `WHEEL_DELTA` units per mouse wheel notch (`WM_MOUSEWHEEL`).
pub const WIN32_WHEEL_DELTA: i32 = 120;

/// Standard Win32 `WM_MOUSEWHEEL` window message constant (`0x020A`).
pub const WIN32_WM_MOUSEWHEEL: u32 = 0x020A;

/// Default maximum vertical height in pixels for a stitched scrolling capture bitmap.
/// Capped at `8,192` px so infinite-scroll pages (e.g. Reddit feeds) stop at a readable, GPU-safe height.
pub const DEFAULT_MAX_STITCH_HEIGHT_PX: u32 = 8_192;

/// Default maximum memory budget in bytes (`128 MiB`) for a stitched scrolling capture bitmap.
pub const DEFAULT_MAX_STITCH_BYTES: usize = 128 * 1024 * 1024;

/// Default maximum number of consecutive slices captured in a scrolling capture session.
/// Capped at `20` slices so infinite-scroll feeds stop gracefully after a bounded sweep.
pub const DEFAULT_MAX_SCROLL_SLICES: usize = 20;

/// Default maximum upward wheel rewind steps when starting scrollbar auto-capture mid-page.
/// Prevents endless upward scrolling when initiated deep inside an infinite-scroll feed.
pub const DEFAULT_MAX_SCROLL_REWIND_STEPS: usize = 12;

/// Default maximum mean absolute per-channel difference (`0.0..=255.0`) allowed for a valid anchor strip match.
pub const DEFAULT_MAX_STRIP_MAD_THRESHOLD: f32 = 18.0;

#[cfg(test)]
#[path = "capture_tests.rs"]
mod tests;
