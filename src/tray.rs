//! Windows system tray daemon, context menu builder, and click routing.

use crate::capture::{CaptureMode, CaptureRoutingTarget};
use crate::config::{
    QuickSnipClipboardMode, SoulSnipConfig, WindowCloseBehavior, format_window_close_behavior_label,
};

/// Unique application identifier for the Windows notification area tray icon.
pub const TRAY_ICON_UID: u32 = 0x504C_0001;

/// Custom Win32 callback message (`WM_APP + 0x4C`) delivered on tray mouse interactions.
pub const WM_TRAYICON_CALLBACK: u32 = 0x804C;

/// Standard Win32 `WM_LBUTTONUP` message constant (`0x0202`).
pub const WM_LBUTTONUP_MSG: u32 = 0x0202;

/// Standard Win32 `WM_LBUTTONDBLCLK` message constant (`0x0203`).
pub const WM_LBUTTONDBLCLK_MSG: u32 = 0x0203;

/// Standard Win32 `WM_RBUTTONUP` message constant (`0x0205`).
pub const WM_RBUTTONUP_MSG: u32 = 0x0205;

/// Standard Win32 `WM_CONTEXTMENU` message constant (`0x007B`).
pub const WM_CONTEXTMENU_MSG: u32 = 0x007B;

/// Standard Win32 `WM_MBUTTONUP` message constant (`0x0208`).
pub const WM_MBUTTONUP_MSG: u32 = 0x0208;

/// Default dimension in pixels (`16x16`) for the procedural RGBA system tray icon.
pub const DEFAULT_TRAY_ICON_SIZE: u32 = 16;

/// Mouse interaction classification on the system tray icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayClickKind {
    /// Single left-click (`WM_LBUTTONUP`): triggers default capture when `SingleClickTrayCapture=true`.
    SingleLeftClick,
    /// Double left-click (`WM_LBUTTONDBLCLK`): restores and focuses the SoulSnip Studio window.
    DoubleLeftClick,
    /// Right-click (`WM_RBUTTONUP` / `WM_CONTEXTMENU`): opens the system tray context menu.
    RightClickContextMenu,
    /// Middle-click (`WM_MBUTTONUP`): opens a blank sketchpad in Studio.
    MiddleClick,
}

/// Commands exposed in the system tray right-click context menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayMenuCommand {
    TriggerDefaultCapture,
    RegionSnipAnnotate,
    RegionSnipQuickCopy,
    CaptureSingleWindow,
    CaptureScrollingWindow,
    CaptureScrollbarAuto,
    OpenStudioWindow,
    NewBlankSketchpad,
    ToggleAirGappedMode,
    ToggleSingleClickCapture,
    ToggleOpenWindowAfterCapture,
    CycleWindowCloseBehavior,
    CycleClipboardMode,
    ReloadConfig,
    ExitDaemon,
}

/// Specification for a single entry in the system tray context menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrayMenuEntry {
    pub id: u32,
    pub label: String,
    pub shortcut_hint: Option<String>,
    pub checked: bool,
    pub enabled: bool,
    pub command: TrayMenuCommand,
}

/// Deterministic action emitted by `SystemTrayDaemon` in response to tray clicks or menu selections.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrayDaemonAction {
    /// Starts an interactive region snip session with the resolved `CaptureRoutingTarget`.
    BeginRegionSnip { routing_target: CaptureRoutingTarget },
    /// Captures a single window with Aero shadow trimming.
    CaptureSingleWindow { routing_target: CaptureRoutingTarget },
    /// Captures a vertically scrolling window with inner-strip anchor stitching.
    CaptureScrollingWindow { routing_target: CaptureRoutingTarget },
    /// Initiates scrollbar-click full-range automatic scroll capture.
    CaptureScrollbarAuto { routing_target: CaptureRoutingTarget },
    /// Restores and focuses the SoulSnip Studio window.
    RestoreStudioWindow,
    /// Opens a fresh 1920x1080 blank sketchpad inside Studio.
    OpenBlankSketchpad,
    /// Opens the tray context menu at `cursor_physical` with `entries`.
    ShowContextMenu { cursor_physical: [i32; 2], entries: Vec<TrayMenuEntry> },
    /// Toggles `AirGappedMode`.
    AirGappedModeUpdated(bool),
    /// Toggles `SingleClickTrayCapture`.
    SingleClickCaptureUpdated(bool),
    /// Toggles `OpenWindowAfterCapture`.
    OpenWindowAfterCaptureUpdated(bool),
    /// Cycles `WindowCloseBehavior`.
    WindowCloseBehaviorUpdated(WindowCloseBehavior),
    /// Cycles `QuickSnipClipboard=path|image|both`.
    ClipboardModeUpdated(QuickSnipClipboardMode),
    /// Signals that `config.ini` should be reloaded from disk.
    ConfigReloaded,
    /// Exits the resident daemon and closes the application.
    ExitApplication,
    /// No-op for unrecognized callback messages.
    NoOp,
}

/// Receipt recorded when a Win32 system tray notification callback is processed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrayEventReceipt {
    pub raw_msg: u32,
    pub click_kind: Option<TrayClickKind>,
    pub shift_held: bool,
    pub action: TrayDaemonAction,
}

/// Decodes a Win32 notification area `lParam` mouse message ID into a `TrayClickKind`.
pub fn decode_win32_tray_mouse_message(lparam_msg: u32) -> Option<TrayClickKind> {
    match lparam_msg & 0xFFFF {
        WM_LBUTTONUP_MSG => Some(TrayClickKind::SingleLeftClick),
        WM_LBUTTONDBLCLK_MSG => Some(TrayClickKind::DoubleLeftClick),
        WM_RBUTTONUP_MSG | WM_CONTEXTMENU_MSG => Some(TrayClickKind::RightClickContextMenu),
        WM_MBUTTONUP_MSG => Some(TrayClickKind::MiddleClick),
        _ => None,
    }
}

/// Formats the system tray tooltip string reflecting the active hotkey, single-click behavior, and air-gapped state.
pub fn format_tray_tooltip(
    region_hotkey: &str,
    single_click_capture: bool,
    air_gapped_mode: bool,
) -> String {
    let click_hint =
        if single_click_capture { "Left-click: Capture" } else { "Left-click: Open Studio" };
    let security_badge = if air_gapped_mode { " [AIR-GAPPED]" } else { "" };
    format!("SoulSnip{security_badge} - {click_hint} ({})", region_hotkey.trim())
}

/// Synthesizes a procedural 32-bit RGBA tray icon buffer (`dimension x dimension x 4` bytes) in pure Rust
/// so the standalone executable requires zero external `.ico` files.
pub fn synthesize_tray_icon_rgba(dimension: u32, air_gapped: bool) -> Vec<u8> {
    let dim = dimension.clamp(8, 64) as usize;
    let mut rgba = vec![0u8; dim * dim * 4];
    let center = (dim as f32 - 1.0) * 0.5;
    let outer_r = (dim as f32) * 0.44;
    let inner_r = (dim as f32) * 0.22;

    // Indigo studio accent or emerald air-gapped shield accent
    let (accent_r, accent_g, accent_b) =
        if air_gapped { (16u8, 185u8, 129u8) } else { (99u8, 102u8, 241u8) };

    for y in 0..dim {
        for x in 0..dim {
            let dx = x as f32 - center;
            let dy = y as f32 - center;
            let dist = (dx * dx + dy * dy).sqrt();
            let idx = (y * dim + x) * 4;

            if dist <= inner_r {
                // Bright lens aperture center
                rgba[idx] = 240;
                rgba[idx + 1] = 244;
                rgba[idx + 2] = 255;
                rgba[idx + 3] = 255;
            } else if dist <= outer_r {
                // Primary lens ring
                rgba[idx] = accent_r;
                rgba[idx + 1] = accent_g;
                rgba[idx + 2] = accent_b;
                rgba[idx + 3] = 255;
            } else if x <= 1 || x + 2 >= dim || y <= 1 || y + 2 >= dim {
                // Corner crop brackets
                let in_corner = (x < 4 || x + 4 >= dim) && (y < 4 || y + 4 >= dim);
                if in_corner {
                    rgba[idx] = accent_r;
                    rgba[idx + 1] = accent_g;
                    rgba[idx + 2] = accent_b;
                    rgba[idx + 3] = 220;
                }
            }
        }
    }

    rgba
}

/// Display-only hint derived from the same concrete bindings as capture routing.
fn region_quick_copy_hint(config: &crate::capture::HotkeyDaemonConfig) -> Option<String> {
    crate::capture::build_win32_hotkey_bindings(config)
        .into_iter()
        .find(|binding| {
            binding.mode == CaptureMode::RegionSnip
                && binding.routing_target == CaptureRoutingTarget::QuickCopyClipboard
        })
        .map(|binding| crate::capture::format_canonical_hotkey(&binding.chord))
}
/// Builds the deterministic right-click context menu entries for `daemon`.
pub fn build_tray_context_menu(daemon: &SystemTrayDaemon) -> Vec<TrayMenuEntry> {
    vec![
        TrayMenuEntry {
            id: 1001,
            label: "Capture Region".to_owned(),
            shortcut_hint: Some(daemon.region_hotkey.clone()),
            checked: false,
            enabled: true,
            command: TrayMenuCommand::TriggerDefaultCapture,
        },
        TrayMenuEntry {
            id: 1002,
            label: "Region Snip -> Annotate in Studio".to_owned(),
            shortcut_hint: None,
            checked: daemon.default_routing_target == CaptureRoutingTarget::AnnotateInStudio,
            enabled: true,
            command: TrayMenuCommand::RegionSnipAnnotate,
        },
        TrayMenuEntry {
            id: 1003,
            label: "Region Snip -> Quick Copy to Clipboard".to_owned(),
            shortcut_hint: daemon.region_quick_copy_shortcut_hint.clone(),
            checked: daemon.default_routing_target == CaptureRoutingTarget::QuickCopyClipboard,
            enabled: true,
            command: TrayMenuCommand::RegionSnipQuickCopy,
        },
        TrayMenuEntry {
            id: 1004,
            label: "Capture Single Window".to_owned(),
            shortcut_hint: Some(daemon.window_hotkey.clone()),
            checked: false,
            enabled: true,
            command: TrayMenuCommand::CaptureSingleWindow,
        },
        TrayMenuEntry {
            id: 1005,
            label: "Scrolling Window Capture".to_owned(),
            shortcut_hint: Some(daemon.scroll_hotkey.clone()),
            checked: false,
            enabled: true,
            command: TrayMenuCommand::CaptureScrollingWindow,
        },
        TrayMenuEntry {
            id: 1014,
            label: "Scrollbar Auto Capture".to_owned(),
            shortcut_hint: Some("Ctrl+Alt+F9".to_owned()),
            checked: false,
            enabled: true,
            command: TrayMenuCommand::CaptureScrollbarAuto,
        },
        TrayMenuEntry {
            id: 1006,
            label: "Open SoulSnip Studio".to_owned(),
            shortcut_hint: None,
            checked: false,
            enabled: true,
            command: TrayMenuCommand::OpenStudioWindow,
        },
        TrayMenuEntry {
            id: 1007,
            label: "New Blank Sketchpad".to_owned(),
            shortcut_hint: Some("Ctrl+Shift+N".to_owned()),
            checked: false,
            enabled: true,
            command: TrayMenuCommand::NewBlankSketchpad,
        },
        TrayMenuEntry {
            id: 1008,
            label: format!("Clipboard Mode: {}", daemon.clipboard_mode.label()),
            shortcut_hint: None,
            checked: false,
            enabled: true,
            command: TrayMenuCommand::CycleClipboardMode,
        },
        TrayMenuEntry {
            id: 1009,
            label: "Single Left-Click Triggers Capture".to_owned(),
            shortcut_hint: None,
            checked: daemon.single_click_capture_enabled,
            enabled: true,
            command: TrayMenuCommand::ToggleSingleClickCapture,
        },
        TrayMenuEntry {
            id: 1010,
            label: "Open Window After Capture".to_owned(),
            shortcut_hint: None,
            checked: daemon.open_window_after_capture,
            enabled: true,
            command: TrayMenuCommand::ToggleOpenWindowAfterCapture,
        },
        TrayMenuEntry {
            id: 1015,
            label: format_window_close_behavior_label(daemon.window_close_behavior),
            shortcut_hint: None,
            checked: daemon.window_close_behavior == WindowCloseBehavior::KeepRunningInTray,
            enabled: true,
            command: TrayMenuCommand::CycleWindowCloseBehavior,
        },
        TrayMenuEntry {
            id: 1011,
            label: "Air-Gapped Mode".to_owned(),
            shortcut_hint: None,
            checked: daemon.air_gapped_mode,
            enabled: true,
            command: TrayMenuCommand::ToggleAirGappedMode,
        },
        TrayMenuEntry {
            id: 1012,
            label: "Reload config.ini".to_owned(),
            shortcut_hint: None,
            checked: false,
            enabled: true,
            command: TrayMenuCommand::ReloadConfig,
        },
        TrayMenuEntry {
            id: 1013,
            label: "Exit SoulSnip".to_owned(),
            shortcut_hint: Some("Alt+F4".to_owned()),
            checked: false,
            enabled: true,
            command: TrayMenuCommand::ExitDaemon,
        },
    ]
}

/// Resident System Tray Daemon controller supporting single left-click default capture,
/// Shift-inverted routing, context menu commands, and air-gapped status display.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SystemTrayDaemon {
    pub icon_uid: u32,
    pub callback_message: u32,
    pub tooltip: String,
    pub is_registered: bool,
    pub os_hotkeys_active: bool,
    pub context_menu_open: bool,
    pub last_context_menu_pos: Option<[i32; 2]>,
    pub single_click_capture_enabled: bool,
    pub open_window_after_capture: bool,
    pub window_close_behavior: WindowCloseBehavior,
    pub default_capture_mode: CaptureMode,
    pub default_routing_target: CaptureRoutingTarget,
    pub air_gapped_mode: bool,
    pub clipboard_mode: QuickSnipClipboardMode,
    pub region_hotkey: String,
    region_quick_copy_shortcut_hint: Option<String>,
    pub window_hotkey: String,
    pub scroll_hotkey: String,
    pub icon_dimensions: [u32; 2],
    pub icon_rgba: Vec<u8>,
    pub dispatched_actions: Vec<TrayDaemonAction>,
    pub studio_parked_in_tray: bool,
    os_tray: std::sync::Arc<Win32TrayIconHandle>,
}

/// Incoming OS-level system tray interaction event captured by the background Win32 tray worker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Win32TrayIncomingEvent {
    MouseClick { click_kind: TrayClickKind, shift_held: bool, cursor_physical: [i32; 2] },
    MenuCommand(TrayMenuCommand),
}

struct Win32TrayShared {
    state: std::sync::Mutex<Win32TrayInner>,
    cond: std::sync::Condvar,
}

struct Win32TrayInner {
    active_registered: bool,
    shutdown: bool,
    config_generation: u64,
    tooltip: String,
    air_gapped_mode: bool,
    single_click_capture_enabled: bool,
    icon_rgba: Vec<u8>,
    icon_dim: u32,
    menu_entries: Vec<TrayMenuEntry>,
    incoming_events: std::collections::VecDeque<Win32TrayIncomingEvent>,
    repaint_ctx: Option<egui::Context>,
}

struct Win32TrayIconHandle {
    shared: std::sync::Arc<Win32TrayShared>,
    worker: std::sync::Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl std::fmt::Debug for Win32TrayIconHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Win32TrayIconHandle").finish()
    }
}

impl PartialEq for Win32TrayIconHandle {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl Eq for Win32TrayIconHandle {}

impl Win32TrayIconHandle {
    fn new(
        tooltip: String,
        air_gapped_mode: bool,
        single_click_capture_enabled: bool,
        icon_rgba: Vec<u8>,
        icon_dim: u32,
    ) -> std::sync::Arc<Self> {
        let shared = std::sync::Arc::new(Win32TrayShared {
            state: std::sync::Mutex::new(Win32TrayInner {
                active_registered: true,
                shutdown: false,
                config_generation: 1,
                tooltip,
                air_gapped_mode,
                single_click_capture_enabled,
                icon_rgba,
                icon_dim,
                menu_entries: Vec::new(),
                incoming_events: std::collections::VecDeque::new(),
                repaint_ctx: None,
            }),
            cond: std::sync::Condvar::new(),
        });

        let handle = std::sync::Arc::new(Self { shared, worker: std::sync::Mutex::new(None) });

        #[cfg(all(target_os = "windows", not(test)))]
        handle.ensure_worker_thread_started();

        handle
    }

    #[cfg(all(target_os = "windows", not(test)))]
    fn ensure_worker_thread_started(&self) {
        let mut guard = match self.worker.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        if guard.is_some() {
            return;
        }
        let shared = std::sync::Arc::clone(&self.shared);
        if let Ok(join_handle) = std::thread::Builder::new()
            .name("soulsnip-win32-tray".to_owned())
            .spawn(move || run_win32_tray_worker(shared))
        {
            *guard = Some(join_handle);
        }
    }

    fn sync_state(&self, daemon: &SystemTrayDaemon) {
        let menu_entries = build_tray_context_menu(daemon);
        if let Ok(mut inner) = self.shared.state.lock() {
            inner.active_registered = daemon.is_registered;
            inner.tooltip = daemon.tooltip.clone();
            inner.air_gapped_mode = daemon.air_gapped_mode;
            inner.single_click_capture_enabled = daemon.single_click_capture_enabled;
            inner.icon_rgba = daemon.icon_rgba.clone();
            inner.icon_dim = daemon.icon_dimensions[0];
            inner.menu_entries = menu_entries;
            inner.config_generation = inner.config_generation.saturating_add(1);
        }
        self.shared.cond.notify_all();
    }

    fn set_repaint_ctx(&self, ctx: egui::Context) {
        if let Ok(mut inner) = self.shared.state.lock() {
            inner.repaint_ctx = Some(ctx);
        }
        #[cfg(all(target_os = "windows", not(test)))]
        self.ensure_worker_thread_started();
        self.shared.cond.notify_all();
    }

    fn drain_incoming_events(&self) -> Vec<Win32TrayIncomingEvent> {
        if let Ok(mut inner) = self.shared.state.lock() {
            inner.incoming_events.drain(..).collect()
        } else {
            Vec::new()
        }
    }
}

impl Drop for Win32TrayIconHandle {
    fn drop(&mut self) {
        if let Ok(mut inner) = self.shared.state.lock() {
            inner.active_registered = false;
            inner.shutdown = true;
            inner.config_generation = inner.config_generation.saturating_add(1);
        }
        self.shared.cond.notify_all();
        if let Ok(mut guard) = self.worker.lock()
            && let Some(join_handle) = guard.take()
        {
            let _ = join_handle.join();
        }
    }
}

#[cfg(all(target_os = "windows", not(test)))]
thread_local! {
    static THREAD_TRAY_SHARED: std::cell::RefCell<Option<std::sync::Arc<Win32TrayShared>>> =
        Default::default();
}

#[cfg(all(target_os = "windows", not(test)))]
fn create_win32_hicon_from_rgba(
    rgba: &[u8],
    dim: u32,
) -> Option<windows::Win32::UI::WindowsAndMessaging::HICON> {
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS,
        DeleteObject, GetDC, HGDIOBJ, ReleaseDC,
    };
    use windows::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, ICONINFO};

    let d = dim.clamp(8, 64) as usize;
    if rgba.len() < d * d * 4 {
        return None;
    }

    // SAFETY: Creates a 32-bit DIB section and HICON from `rgba` with matched dimensions,
    // releasing temporary GDI handles before returning the owned HICON.
    unsafe {
        let hdc = GetDC(None);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: d as i32,
                biHeight: -(d as i32), // top-down DIB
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
            // Premultiplied BGRA for alpha-blended Win32 HICON
            dst[i * 4] = ((b as u16 * a as u16) / 255) as u8;
            dst[i * 4 + 1] = ((g as u16 * a as u16) / 255) as u8;
            dst[i * 4 + 2] = ((r as u16 * a as u16) / 255) as u8;
            dst[i * 4 + 3] = a;
        }

        let mask_stride = d.div_ceil(16) * 2;
        let mask_bytes = vec![0u8; mask_stride * d];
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

#[cfg(all(target_os = "windows", not(test)))]
// SAFETY: Win32 message window procedure ABI invoked by `DispatchMessageW` on the tray worker thread.
unsafe extern "system" fn tray_message_wnd_proc(
    hwnd: windows::Win32::Foundation::HWND,
    msg: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::Foundation::{LRESULT, POINT};
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_SHIFT};
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, DefWindowProcW, DestroyMenu, GetCursorPos, MF_CHECKED,
        MF_GRAYED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, PostMessageW, SetForegroundWindow,
        TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON,
        TrackPopupMenu, WM_NULL,
    };
    use windows::core::PCWSTR;

    if msg == WM_TRAYICON_CALLBACK {
        let mouse_msg = (lparam.0 as usize & 0xFFFF) as u32;
        if let Some(click_kind) = decode_win32_tray_mouse_message(mouse_msg) {
            let mut pt = POINT::default();
            // SAFETY: `pt` is a valid writable `POINT` for `GetCursorPos`.
            let _ = unsafe { GetCursorPos(&mut pt) };
            let cursor_physical = [pt.x, pt.y];
            // SAFETY: `GetAsyncKeyState` is a stateless Win32 input query.
            let shift_held = unsafe { (GetAsyncKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0 };

            let shared_opt = THREAD_TRAY_SHARED.with(|cell| cell.borrow().clone());
            if let Some(shared) = shared_opt {
                if click_kind == TrayClickKind::RightClickContextMenu {
                    let entries = if let Ok(inner) = shared.state.lock() {
                        inner.menu_entries.clone()
                    } else {
                        Vec::new()
                    };

                    // SAFETY: Creates a popup menu owned on this thread and destroyed before returning.
                    if let Ok(hmenu) = unsafe { CreatePopupMenu() } {
                        for (idx, entry) in entries.iter().enumerate() {
                            if idx == 5 || idx == 7 || idx == 11 || idx == 12 {
                                // SAFETY: `hmenu` is a live HMENU created above.
                                let _ =
                                    unsafe { AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null()) };
                            }
                            let full_label = match &entry.shortcut_hint {
                                Some(hint) if !hint.is_empty() => {
                                    format!("{}\t{}", entry.label, hint)
                                }
                                _ => entry.label.clone(),
                            };
                            let wide: Vec<u16> =
                                full_label.encode_utf16().chain(std::iter::once(0)).collect();
                            let mut flags = MF_STRING;
                            if entry.checked {
                                flags |= MF_CHECKED;
                            } else {
                                flags |= MF_UNCHECKED;
                            }
                            if !entry.enabled {
                                flags |= MF_GRAYED;
                            }
                            // SAFETY: `hmenu` is live and `wide` is NUL-terminated UTF-16.
                            let _ = unsafe {
                                AppendMenuW(hmenu, flags, entry.id as usize, PCWSTR(wide.as_ptr()))
                            };
                        }

                        // SAFETY: Brings the hidden tray message window foreground so popup dismissal works.
                        let _ = unsafe { SetForegroundWindow(hwnd) };
                        // SAFETY: `hmenu` and `hwnd` are valid on this thread.
                        let selected_cmd_id = unsafe {
                            TrackPopupMenu(
                                hmenu,
                                TPM_RETURNCMD
                                    | TPM_NONOTIFY
                                    | TPM_RIGHTBUTTON
                                    | TPM_LEFTALIGN
                                    | TPM_BOTTOMALIGN,
                                pt.x,
                                pt.y,
                                Some(0),
                                hwnd,
                                None,
                            )
                            .0 as u32
                        };
                        // SAFETY: Posts a benign WM_NULL wakeup so the popup menu closes cleanly.
                        let _ = unsafe {
                            PostMessageW(
                                Some(hwnd),
                                WM_NULL,
                                windows::Win32::Foundation::WPARAM(0),
                                windows::Win32::Foundation::LPARAM(0),
                            )
                        };
                        // SAFETY: Releases the popup menu created above.
                        let _ = unsafe { DestroyMenu(hmenu) };

                        if selected_cmd_id != 0
                            && let Some(matched) = entries.iter().find(|e| e.id == selected_cmd_id)
                        {
                            let triggers_capture = matches!(
                                matched.command,
                                TrayMenuCommand::TriggerDefaultCapture
                                    | TrayMenuCommand::RegionSnipAnnotate
                                    | TrayMenuCommand::RegionSnipQuickCopy
                                    | TrayMenuCommand::CaptureSingleWindow
                                    | TrayMenuCommand::CaptureScrollingWindow
                            );
                            let opens_studio = matches!(
                                matched.command,
                                TrayMenuCommand::OpenStudioWindow
                                    | TrayMenuCommand::NewBlankSketchpad
                            );
                            if triggers_capture {
                                crate::capture::Win32StudioWindowController::prepare_background_capture_from_worker();
                            } else if opens_studio {
                                crate::capture::Win32StudioWindowController::restore_and_focus_window();
                            }
                            if let Ok(mut inner) = shared.state.lock() {
                                inner.incoming_events.push_back(
                                    Win32TrayIncomingEvent::MenuCommand(matched.command),
                                );
                                if let Some(ctx) = &inner.repaint_ctx {
                                    ctx.request_repaint();
                                }
                            }
                        }
                    }
                } else {
                    let single_click_capture = shared
                        .state
                        .lock()
                        .map(|inner| inner.single_click_capture_enabled)
                        .unwrap_or(false);
                    if click_kind == TrayClickKind::SingleLeftClick {
                        if single_click_capture {
                            crate::capture::Win32StudioWindowController::prepare_background_capture_from_worker();
                        } else {
                            crate::capture::Win32StudioWindowController::restore_and_focus_window();
                        }
                    } else if matches!(
                        click_kind,
                        TrayClickKind::DoubleLeftClick | TrayClickKind::MiddleClick
                    ) {
                        crate::capture::Win32StudioWindowController::restore_and_focus_window();
                    }
                    if let Ok(mut inner) = shared.state.lock() {
                        inner.incoming_events.push_back(Win32TrayIncomingEvent::MouseClick {
                            click_kind,
                            shift_held,
                            cursor_physical,
                        });
                        if let Some(ctx) = &inner.repaint_ctx {
                            ctx.request_repaint();
                        }
                    }
                }
            }
        }
        return LRESULT(0);
    }

    // SAFETY: Forwards unhandled messages to Win32 default window procedure.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

#[cfg(all(target_os = "windows", not(test)))]
fn run_win32_tray_worker(shared: std::sync::Arc<Win32TrayShared>) {
    use windows::Win32::Foundation::{HINSTANCE, HWND};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Shell::{
        NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
        Shell_NotifyIconW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyIcon, DestroyWindow, DispatchMessageW, MSG, PM_REMOVE,
        PeekMessageW, RegisterClassW, TranslateMessage, WINDOW_STYLE, WNDCLASSW, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW, WS_POPUP,
    };
    use windows::core::PCWSTR;

    THREAD_TRAY_SHARED.with(|cell| {
        *cell.borrow_mut() = Some(std::sync::Arc::clone(&shared));
    });

    let class_name: Vec<u16> =
        "SoulSnipTrayHiddenWindowClass".encode_utf16().chain(std::iter::once(0)).collect();
    let window_name: Vec<u16> =
        "SoulSnipTrayMessageWindow".encode_utf16().chain(std::iter::once(0)).collect();

    // SAFETY: Queries the current executable's module handle (null returns the process HMODULE).
    let hinstance: HINSTANCE =
        unsafe { GetModuleHandleW(PCWSTR::null()).map(|h| HINSTANCE(h.0)).unwrap_or_default() };

    let wc = WNDCLASSW {
        lpfnWndProc: Some(tray_message_wnd_proc),
        hInstance: hinstance,
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };
    // SAFETY: `wc` holds valid NUL-terminated class name and function pointer.
    unsafe {
        let _ = RegisterClassW(&wc);
    }

    // SAFETY: Creates a thread-local message-only window for tray notifications.
    let hwnd: HWND = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            PCWSTR(class_name.as_ptr()),
            PCWSTR(window_name.as_ptr()),
            WINDOW_STYLE(WS_POPUP.0),
            -32000,
            -32000,
            1,
            1,
            None,
            None,
            Some(hinstance),
            None,
        )
        .unwrap_or_default()
    };

    let mut is_added = false;
    let mut local_gen = 0u64;
    let mut current_hicon: Option<windows::Win32::UI::WindowsAndMessaging::HICON> = None;

    loop {
        let (should_shutdown, need_resync, active, tooltip, rgba, dim) = {
            let guard = match shared.state.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            let (guard, _) = shared
                .cond
                .wait_timeout(guard, std::time::Duration::from_millis(15))
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            (
                guard.shutdown,
                guard.config_generation != local_gen,
                guard.active_registered,
                guard.tooltip.clone(),
                guard.icon_rgba.clone(),
                guard.icon_dim,
            )
        };

        if should_shutdown {
            if is_added && !hwnd.is_invalid() {
                let nid = NOTIFYICONDATAW {
                    cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                    hWnd: hwnd,
                    uID: TRAY_ICON_UID,
                    ..Default::default()
                };
                // SAFETY: Removes the registered tray icon associated with `hwnd`.
                unsafe {
                    let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
                }
            }
            if let Some(hicon) = current_hicon.take() {
                // SAFETY: Destroys the owned HICON created by `create_win32_hicon_from_rgba`.
                unsafe {
                    let _ = DestroyIcon(hicon);
                }
            }
            if !hwnd.is_invalid() {
                // SAFETY: Destroys the message-only tray window created on this thread.
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
            }
            break;
        }

        if need_resync && !hwnd.is_invalid() {
            if active {
                if let Some(old_icon) = current_hicon.take() {
                    // SAFETY: Destroys the previously owned tray HICON before replacing it.
                    unsafe {
                        let _ = DestroyIcon(old_icon);
                    }
                }
                current_hicon = create_win32_hicon_from_rgba(&rgba, dim);

                let mut nid = NOTIFYICONDATAW {
                    cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                    hWnd: hwnd,
                    uID: TRAY_ICON_UID,
                    uFlags: NIF_MESSAGE | NIF_TIP,
                    uCallbackMessage: WM_TRAYICON_CALLBACK,
                    ..Default::default()
                };
                if let Some(hicon) = current_hicon {
                    nid.uFlags |= NIF_ICON;
                    nid.hIcon = hicon;
                }
                for (dst, src) in nid.szTip.iter_mut().take(127).zip(tooltip.encode_utf16()) {
                    *dst = src;
                }
                let action = if is_added { NIM_MODIFY } else { NIM_ADD };
                // SAFETY: `nid` is initialized with `cbSize` and live `hwnd`/`hIcon`.
                let ok = unsafe { Shell_NotifyIconW(action, &nid).as_bool() };
                if ok {
                    is_added = true;
                }
            } else if is_added {
                let nid = NOTIFYICONDATAW {
                    cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                    hWnd: hwnd,
                    uID: TRAY_ICON_UID,
                    ..Default::default()
                };
                // SAFETY: Removes the registered tray icon before hiding.
                unsafe {
                    let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
                }
                is_added = false;
            }
            if let Ok(inner) = shared.state.lock() {
                local_gen = inner.config_generation;
            }
        }

        // SAFETY: Drains pending Win32 messages for the thread-local tray window.
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    THREAD_TRAY_SHARED.with(|cell| {
        *cell.borrow_mut() = None;
    });
}

impl Default for SystemTrayDaemon {
    fn default() -> Self {
        Self::from_config(&SoulSnipConfig::default())
    }
}

impl SystemTrayDaemon {
    /// Creates a `SystemTrayDaemon` synchronized with `config`.
    pub fn from_config(config: &SoulSnipConfig) -> Self {
        let tooltip = format_tray_tooltip(
            &config.region_hotkey,
            config.single_click_tray_capture,
            config.air_gapped_mode,
        );
        let icon_rgba = synthesize_tray_icon_rgba(DEFAULT_TRAY_ICON_SIZE, config.air_gapped_mode);
        let os_tray = Win32TrayIconHandle::new(
            tooltip.clone(),
            config.air_gapped_mode,
            config.single_click_tray_capture,
            icon_rgba.clone(),
            DEFAULT_TRAY_ICON_SIZE,
        );
        let daemon = Self {
            icon_uid: TRAY_ICON_UID,
            callback_message: WM_TRAYICON_CALLBACK,
            tooltip,
            is_registered: crate::capture::desktop_integration_enabled(),
            os_hotkeys_active: crate::capture::desktop_integration_enabled(),
            context_menu_open: false,
            last_context_menu_pos: None,
            single_click_capture_enabled: config.single_click_tray_capture,
            open_window_after_capture: config.open_window_after_capture,
            window_close_behavior: config.window_close_behavior,
            default_capture_mode: CaptureMode::RegionSnip,
            default_routing_target: config.default_capture_target,
            air_gapped_mode: config.air_gapped_mode,
            clipboard_mode: config.quick_snip_clipboard,
            region_hotkey: config.region_hotkey.clone(),
            region_quick_copy_shortcut_hint: region_quick_copy_hint(
                &config.to_hotkey_daemon_config(),
            ),
            window_hotkey: config.window_hotkey.clone(),
            scroll_hotkey: config.scroll_hotkey.clone(),
            icon_dimensions: [DEFAULT_TRAY_ICON_SIZE, DEFAULT_TRAY_ICON_SIZE],
            icon_rgba,
            dispatched_actions: Vec::new(),
            studio_parked_in_tray: false,
            os_tray,
        };
        daemon.push_os_tray_sync();
        daemon
    }

    fn push_os_tray_sync(&self) {
        self.os_tray.sync_state(self);
    }

    /// Attaches an `egui::Context` wakeup handle so OS system tray clicks and popup menu selections
    /// immediately wake the `eframe` loop.
    pub fn attach_repaint_wakeup(&self, ctx: egui::Context) {
        self.os_tray.set_repaint_ctx(ctx);
    }

    /// Drains any pending OS-level Win32 notification area events from the background tray worker.
    pub fn drain_os_tray_events(&self) -> Vec<Win32TrayIncomingEvent> {
        self.os_tray.drain_incoming_events()
    }

    /// Synchronizes tray daemon settings, tooltip, and icon from `config`.
    pub fn sync_from_config(&mut self, config: &SoulSnipConfig) {
        self.single_click_capture_enabled = config.single_click_tray_capture;
        self.open_window_after_capture = config.open_window_after_capture;
        self.window_close_behavior = config.window_close_behavior;
        self.default_routing_target = config.default_capture_target;
        self.air_gapped_mode = config.air_gapped_mode;
        self.clipboard_mode = config.quick_snip_clipboard;
        self.region_hotkey = config.region_hotkey.clone();
        self.region_quick_copy_shortcut_hint =
            region_quick_copy_hint(&config.to_hotkey_daemon_config());
        self.window_hotkey = config.window_hotkey.clone();
        self.scroll_hotkey = config.scroll_hotkey.clone();
        self.tooltip = format_tray_tooltip(
            &self.region_hotkey,
            self.single_click_capture_enabled,
            self.air_gapped_mode,
        );
        self.icon_rgba = synthesize_tray_icon_rgba(self.icon_dimensions[0], self.air_gapped_mode);
        self.push_os_tray_sync();
    }

    /// Synchronizes tray daemon hotkey labels and OS registration state with `hotkey_daemon`.
    pub fn sync_from_hotkey_daemon(&mut self, hotkey_daemon: &crate::capture::GlobalHotkeyDaemon) {
        self.os_hotkeys_active = hotkey_daemon.os_hotkeys_registered
            && hotkey_daemon.status != crate::capture::DaemonLifecycleStatus::Stopped;
        self.default_routing_target = hotkey_daemon.config.default_target;
        self.region_hotkey = hotkey_daemon.config.region_snip_base_key.clone();
        self.region_quick_copy_shortcut_hint = region_quick_copy_hint(&hotkey_daemon.config);
        self.window_hotkey = hotkey_daemon.config.single_window_hotkey.clone();
        self.scroll_hotkey = hotkey_daemon.config.scrolling_window_hotkey.clone();
        self.tooltip = format_tray_tooltip(
            &self.region_hotkey,
            self.single_click_capture_enabled,
            self.air_gapped_mode,
        );
        self.push_os_tray_sync();
    }

    /// Handles a mouse click on the system tray icon.
    ///
    /// - `SingleLeftClick`: when `self.single_click_capture_enabled == true`, immediately triggers
    ///   `TrayDaemonAction::BeginRegionSnip` using `self.default_routing_target` (or `.inverted()` when `shift_held == true`).
    ///   When `self.single_click_capture_enabled == false`, restores the Studio window.
    /// - `DoubleLeftClick`: restores and focuses the Studio window.
    /// - `RightClickContextMenu`: opens the context menu at `cursor_physical`.
    /// - `MiddleClick`: opens a blank sketchpad in Studio.
    pub fn handle_tray_click(
        &mut self,
        click: TrayClickKind,
        shift_held: bool,
        cursor_physical: [i32; 2],
    ) -> TrayDaemonAction {
        let action = match click {
            TrayClickKind::SingleLeftClick => {
                self.context_menu_open = false;
                if self.single_click_capture_enabled {
                    let routing_target = if shift_held {
                        self.default_routing_target.inverted()
                    } else {
                        self.default_routing_target
                    };
                    TrayDaemonAction::BeginRegionSnip { routing_target }
                } else {
                    TrayDaemonAction::RestoreStudioWindow
                }
            }
            TrayClickKind::DoubleLeftClick => {
                self.context_menu_open = false;
                TrayDaemonAction::RestoreStudioWindow
            }
            TrayClickKind::RightClickContextMenu => {
                self.context_menu_open = true;
                self.last_context_menu_pos = Some(cursor_physical);
                let entries = build_tray_context_menu(self);
                TrayDaemonAction::ShowContextMenu { cursor_physical, entries }
            }
            TrayClickKind::MiddleClick => {
                self.context_menu_open = false;
                TrayDaemonAction::OpenBlankSketchpad
            }
        };

        self.dispatched_actions.push(action.clone());
        action
    }

    /// Processes a raw Win32 notification callback message (`callback_msg`, `lparam_mouse_msg`),
    /// returning a `TrayEventReceipt` when `callback_msg == self.callback_message`.
    pub fn handle_win32_callback(
        &mut self,
        callback_msg: u32,
        lparam_mouse_msg: u32,
        shift_held: bool,
        cursor_physical: [i32; 2],
    ) -> Option<TrayEventReceipt> {
        if !self.is_registered || callback_msg != self.callback_message {
            return None;
        }
        let click_kind = decode_win32_tray_mouse_message(lparam_mouse_msg);
        let action = match click_kind {
            Some(kind) => self.handle_tray_click(kind, shift_held, cursor_physical),
            None => TrayDaemonAction::NoOp,
        };
        Some(TrayEventReceipt { raw_msg: lparam_mouse_msg, click_kind, shift_held, action })
    }

    /// Executes a command selected from the tray context menu, updating `config` and `self` in lockstep.
    pub fn execute_menu_command(
        &mut self,
        command: TrayMenuCommand,
        config: &mut SoulSnipConfig,
    ) -> TrayDaemonAction {
        self.context_menu_open = false;
        let action = match command {
            TrayMenuCommand::TriggerDefaultCapture => {
                TrayDaemonAction::BeginRegionSnip { routing_target: self.default_routing_target }
            }
            TrayMenuCommand::RegionSnipAnnotate => {
                config.default_capture_target = CaptureRoutingTarget::AnnotateInStudio;
                self.sync_from_config(config);
                TrayDaemonAction::BeginRegionSnip {
                    routing_target: CaptureRoutingTarget::AnnotateInStudio,
                }
            }
            TrayMenuCommand::RegionSnipQuickCopy => {
                config.default_capture_target = CaptureRoutingTarget::QuickCopyClipboard;
                self.sync_from_config(config);
                TrayDaemonAction::BeginRegionSnip {
                    routing_target: CaptureRoutingTarget::QuickCopyClipboard,
                }
            }
            TrayMenuCommand::CaptureSingleWindow => TrayDaemonAction::CaptureSingleWindow {
                routing_target: self.default_routing_target,
            },
            TrayMenuCommand::CaptureScrollingWindow => TrayDaemonAction::CaptureScrollingWindow {
                routing_target: self.default_routing_target,
            },
            TrayMenuCommand::CaptureScrollbarAuto => TrayDaemonAction::CaptureScrollbarAuto {
                routing_target: self.default_routing_target,
            },
            TrayMenuCommand::OpenStudioWindow => TrayDaemonAction::RestoreStudioWindow,
            TrayMenuCommand::NewBlankSketchpad => TrayDaemonAction::OpenBlankSketchpad,
            TrayMenuCommand::ToggleAirGappedMode => {
                config.air_gapped_mode = !config.air_gapped_mode;
                self.sync_from_config(config);
                TrayDaemonAction::AirGappedModeUpdated(config.air_gapped_mode)
            }
            TrayMenuCommand::ToggleSingleClickCapture => {
                config.single_click_tray_capture = !config.single_click_tray_capture;
                self.sync_from_config(config);
                TrayDaemonAction::SingleClickCaptureUpdated(config.single_click_tray_capture)
            }
            TrayMenuCommand::ToggleOpenWindowAfterCapture => {
                config.open_window_after_capture = !config.open_window_after_capture;
                self.sync_from_config(config);
                TrayDaemonAction::OpenWindowAfterCaptureUpdated(config.open_window_after_capture)
            }
            TrayMenuCommand::CycleWindowCloseBehavior => {
                let updated = config.cycle_window_close_behavior();
                self.sync_from_config(config);
                TrayDaemonAction::WindowCloseBehaviorUpdated(updated)
            }
            TrayMenuCommand::CycleClipboardMode => {
                config.quick_snip_clipboard = config.quick_snip_clipboard.cycle_next();
                self.sync_from_config(config);
                TrayDaemonAction::ClipboardModeUpdated(config.quick_snip_clipboard)
            }
            TrayMenuCommand::ReloadConfig => {
                self.sync_from_config(config);
                TrayDaemonAction::ConfigReloaded
            }
            TrayMenuCommand::ExitDaemon => {
                self.is_registered = false;
                self.os_hotkeys_active = false;
                self.push_os_tray_sync();
                TrayDaemonAction::ExitApplication
            }
        };

        self.dispatched_actions.push(action.clone());
        action
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn ux025_tray_quick_copy_hint_matches_real_region_binding_and_routing() {
        for (target, region, invert, expected) in [
            (CaptureRoutingTarget::AnnotateInStudio, "F9", true, Some("Shift+F9")),
            (CaptureRoutingTarget::QuickCopyClipboard, "F9", true, Some("F9")),
            (CaptureRoutingTarget::AnnotateInStudio, "Shift+F8", true, None),
            (CaptureRoutingTarget::QuickCopyClipboard, "Shift+F8", true, Some("Shift+F8")),
            (CaptureRoutingTarget::AnnotateInStudio, "F8", false, None),
            (CaptureRoutingTarget::QuickCopyClipboard, "F8", false, Some("F8")),
        ] {
            let config = SoulSnipConfig {
                region_hotkey: region.into(),
                default_capture_target: target,
                ..Default::default()
            };
            let mut active = config.to_hotkey_daemon_config();
            active.single_modifier_shift_inverts = invert;
            let daemon = crate::capture::GlobalHotkeyDaemon::new(active, vec![]);
            let mut tray = SystemTrayDaemon::from_config(&config);
            tray.sync_from_hotkey_daemon(&daemon);
            let entries = build_tray_context_menu(&tray);
            let entry = entries
                .iter()
                .find(|entry| entry.command == TrayMenuCommand::RegionSnipQuickCopy)
                .unwrap();
            assert_eq!(
                entry.shortcut_hint.as_deref(),
                expected,
                "{target:?} {region} invert={invert}"
            );
        }
        let saved = SoulSnipConfig { region_hotkey: "Ctrl+Alt+F7".into(), ..Default::default() };
        let mut tray = SystemTrayDaemon::from_config(&saved);
        let mut active = saved.to_hotkey_daemon_config();
        active.region_snip_base_key = "Ctrl+Alt+F8".into();
        let daemon = crate::capture::GlobalHotkeyDaemon::new(active, vec![]);
        tray.sync_from_hotkey_daemon(&daemon);
        let entries = build_tray_context_menu(&tray);
        assert_eq!(
            entries
                .iter()
                .find(|entry| entry.command == TrayMenuCommand::RegionSnipQuickCopy)
                .unwrap()
                .shortcut_hint
                .as_deref(),
            Some("Ctrl+Alt+Shift+F8")
        );
        assert_eq!(saved.region_hotkey, "Ctrl+Alt+F7");
    }

    use super::*;

    #[test]
    fn single_left_click_triggers_default_capture_and_shift_inverts_routing_target() {
        let mut cfg = SoulSnipConfig::default();
        assert!(!cfg.single_click_tray_capture);
        assert_eq!(cfg.default_capture_target, CaptureRoutingTarget::AnnotateInStudio);

        let mut tray = SystemTrayDaemon::from_config(&cfg);
        assert!(tray.is_registered);
        assert_eq!(tray.icon_rgba.len(), 16 * 16 * 4);

        // 1. Default single left-click (WM_LBUTTONUP) opens SoulSnip Studio
        let rcpt_restore = tray
            .handle_win32_callback(WM_TRAYICON_CALLBACK, WM_LBUTTONUP_MSG, false, [1820, 1050])
            .expect("Valid tray callback message must produce receipt");
        assert_eq!(rcpt_restore.click_kind, Some(TrayClickKind::SingleLeftClick));
        assert_eq!(rcpt_restore.action, TrayDaemonAction::RestoreStudioWindow);

        // 2. When SingleClickTrayCapture is toggled on via context menu, single left-click triggers default capture
        let toggle_action =
            tray.execute_menu_command(TrayMenuCommand::ToggleSingleClickCapture, &mut cfg);
        assert_eq!(toggle_action, TrayDaemonAction::SingleClickCaptureUpdated(true));
        assert!(cfg.single_click_tray_capture);

        let rcpt_left = tray
            .handle_win32_callback(WM_TRAYICON_CALLBACK, WM_LBUTTONUP_MSG, false, [1820, 1050])
            .expect("Valid tray callback message must produce receipt");
        assert_eq!(rcpt_left.click_kind, Some(TrayClickKind::SingleLeftClick));
        assert_eq!(
            rcpt_left.action,
            TrayDaemonAction::BeginRegionSnip {
                routing_target: CaptureRoutingTarget::AnnotateInStudio,
            }
        );

        // 3. Shift + single left-click inverts routing target to QuickCopyClipboard
        let rcpt_shift_left = tray
            .handle_win32_callback(WM_TRAYICON_CALLBACK, WM_LBUTTONUP_MSG, true, [1820, 1050])
            .expect("Shift + left-click callback must produce receipt");
        assert_eq!(
            rcpt_shift_left.action,
            TrayDaemonAction::BeginRegionSnip {
                routing_target: CaptureRoutingTarget::QuickCopyClipboard,
            }
        );
    }

    #[test]
    fn right_click_context_menu_and_air_gap_toggle_update_tray_state_and_icon() {
        let mut cfg = SoulSnipConfig::default();
        let mut tray = SystemTrayDaemon::from_config(&cfg);
        let initial_icon = tray.icon_rgba.clone();

        // 1. Right-click opens context menu with 15 entries (including Scrollbar Auto Capture & Close Button policy)
        let rcpt_right = tray
            .handle_win32_callback(WM_TRAYICON_CALLBACK, WM_RBUTTONUP_MSG, false, [1750, 1040])
            .expect("Right-click callback must succeed");
        assert!(tray.context_menu_open);
        assert_eq!(tray.last_context_menu_pos, Some([1750, 1040]));
        match rcpt_right.action {
            TrayDaemonAction::ShowContextMenu { cursor_physical, entries } => {
                assert_eq!(cursor_physical, [1750, 1040]);
                assert_eq!(entries.len(), 15);
                assert!(entries.iter().any(|e| e.command == TrayMenuCommand::CaptureScrollbarAuto));
                assert!(
                    entries.iter().any(|e| e.command == TrayMenuCommand::CycleWindowCloseBehavior)
                );
            }
            other => panic!("Expected ShowContextMenu, got {other:?}"),
        }

        // 2. Toggle Air-Gapped Mode via menu command -> closes menu, updates tooltip and icon
        let action = tray.execute_menu_command(TrayMenuCommand::ToggleAirGappedMode, &mut cfg);
        assert_eq!(action, TrayDaemonAction::AirGappedModeUpdated(true));
        assert!(!tray.context_menu_open);
        assert!(cfg.air_gapped_mode);
        assert!(tray.air_gapped_mode);
        assert!(tray.tooltip.contains("[AIR-GAPPED]"));
        assert_ne!(tray.icon_rgba, initial_icon);
    }

    #[test]
    fn tray_daemon_synchronizes_with_global_hotkey_daemon_and_unregisters_on_exit() {
        let mut cfg =
            SoulSnipConfig { region_hotkey: "Ctrl+Alt+F9".to_owned(), ..Default::default() };
        let mut hotkey_daemon = crate::capture::GlobalHotkeyDaemon::from_soulsnip_config(
            &cfg,
            crate::capture::DesktopTopology::default_workstation_monitors(),
        );
        let mut tray = SystemTrayDaemon::from_config(&cfg);
        tray.sync_from_hotkey_daemon(&hotkey_daemon);
        assert!(tray.os_hotkeys_active);
        assert_eq!(tray.region_hotkey, "Ctrl+Alt+F9");
        assert!(tray.tooltip.contains("Ctrl+Alt+F9"));

        let exit_action = tray.execute_menu_command(TrayMenuCommand::ExitDaemon, &mut cfg);
        assert_eq!(exit_action, TrayDaemonAction::ExitApplication);
        hotkey_daemon.stop();
        tray.sync_from_hotkey_daemon(&hotkey_daemon);
        assert!(!tray.is_registered);
        assert!(!tray.os_hotkeys_active);
    }

    #[test]
    fn ux022_tray_context_menu_cycles_window_close_behavior_and_exit_daemon_quits_unconditionally()
    {
        let mut cfg = SoulSnipConfig::default();
        let mut tray = SystemTrayDaemon::from_config(&cfg);
        assert_eq!(tray.window_close_behavior, WindowCloseBehavior::Ask);

        // 1. Cycle Ask -> KeepRunningInTray via tray context menu command
        let act_keep =
            tray.execute_menu_command(TrayMenuCommand::CycleWindowCloseBehavior, &mut cfg);
        assert_eq!(
            act_keep,
            TrayDaemonAction::WindowCloseBehaviorUpdated(WindowCloseBehavior::KeepRunningInTray)
        );
        assert_eq!(cfg.window_close_behavior, WindowCloseBehavior::KeepRunningInTray);
        assert_eq!(tray.window_close_behavior, WindowCloseBehavior::KeepRunningInTray);
        let entries_keep = build_tray_context_menu(&tray);
        let keep_entry = entries_keep
            .iter()
            .find(|e| e.command == TrayMenuCommand::CycleWindowCloseBehavior)
            .expect("CycleWindowCloseBehavior entry must exist");
        assert_eq!(keep_entry.label, "Close Button: Keep Running");
        assert!(keep_entry.checked);

        // 2. Cycle KeepRunningInTray -> QuitApplication -> Ask
        let act_quit =
            tray.execute_menu_command(TrayMenuCommand::CycleWindowCloseBehavior, &mut cfg);
        assert_eq!(
            act_quit,
            TrayDaemonAction::WindowCloseBehaviorUpdated(WindowCloseBehavior::QuitApplication)
        );
        assert_eq!(cfg.window_close_behavior, WindowCloseBehavior::QuitApplication);

        let act_ask =
            tray.execute_menu_command(TrayMenuCommand::CycleWindowCloseBehavior, &mut cfg);
        assert_eq!(act_ask, TrayDaemonAction::WindowCloseBehaviorUpdated(WindowCloseBehavior::Ask));
        assert_eq!(cfg.window_close_behavior, WindowCloseBehavior::Ask);

        // 3. Explicit ExitDaemon command unconditionally emits ExitApplication and unregisters tray
        let exit_action = tray.execute_menu_command(TrayMenuCommand::ExitDaemon, &mut cfg);
        assert_eq!(exit_action, TrayDaemonAction::ExitApplication);
        assert!(!tray.is_registered);
        assert!(!tray.os_hotkeys_active);
    }
}
