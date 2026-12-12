//! Resident global hotkey daemon and Win32 studio window placement controller.

use std::fmt;

use egui::Vec2;
#[cfg(target_os = "windows")]
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
#[cfg(target_os = "windows")]
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAK, DwmSetWindowAttribute};
#[cfg(all(target_os = "windows", not(test)))]
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
#[cfg(target_os = "windows")]
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITORINFO};
#[cfg(all(target_os = "windows", not(test)))]
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
#[cfg(target_os = "windows")]
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, RegisterHotKey, UnregisterHotKey,
};
#[cfg(target_os = "windows")]
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, FindWindowW, GetWindowRect, IsIconic, IsWindowVisible, MSG, PM_REMOVE,
    PeekMessageW, SetForegroundWindow, SetWindowPos, WM_HOTKEY,
};

use super::{
    CaptureError, CaptureMode, CaptureRoutingTarget, DAEMON_LAUNCH_BUDGET_MS, DesktopTopology,
    FrozenDesktopSnapshot, HotkeyChord, HotkeyDaemonConfig, MonitorDescriptor,
    SNIP_OVERLAY_WINDOW_TITLE, ScrollCaptureEngine, Win32HotkeyBinding,
    Win32HotkeyRegistrationReceipt, build_win32_hotkey_bindings, decode_win32_wm_hotkey_lparam,
    desktop_integration_enabled, format_canonical_hotkey, parse_and_normalize_hotkey,
    route_capture_hotkey,
};

/// Base Win32 `RegisterHotKey` identifier (`0x504C_0100`) for SoulSnip OS-level global capture hotkeys.
pub const WIN32_HOTKEY_ID_BASE: i32 = 0x504C_0100;

/// Standard Win32 `WM_HOTKEY` message constant (`0x0312`).
pub const WIN32_WM_HOTKEY: u32 = 0x0312;

/// Lifecycle state of the resident global hotkey daemon.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DaemonLifecycleStatus {
    Stopped,
    #[default]
    RunningResident,
    SuspendedForModal,
}

/// Event emitted when the resident global hotkey daemon intercepts a bound capture chord.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DaemonCaptureEvent {
    pub mode: CaptureMode,
    pub routing_target: CaptureRoutingTarget,
    pub chord: HotkeyChord,
    pub wake_latency_ms: u64,
}

/// Thread-safe OS-level Win32 `RegisterHotKey` / `UnregisterHotKey` and background message pump controller.
struct Win32HotkeyPumpShared {
    state: std::sync::Mutex<Win32HotkeyPumpInner>,
    cond: std::sync::Condvar,
}

struct Win32HotkeyPumpInner {
    desired_bindings: Vec<Win32HotkeyBinding>,
    active_registered: bool,
    config_generation: u64,
    applied_generation: u64,
    shutdown: bool,
    incoming_chords: std::collections::VecDeque<HotkeyChord>,
    repaint_ctx: Option<egui::Context>,
    thread_os_ids: Vec<i32>,
}

struct Win32HotkeyPumpHandle {
    shared: std::sync::Arc<Win32HotkeyPumpShared>,
    worker: std::sync::Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl fmt::Debug for Win32HotkeyPumpHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Win32HotkeyPumpHandle").finish()
    }
}

impl Win32HotkeyPumpHandle {
    fn new() -> std::sync::Arc<Self> {
        let shared = std::sync::Arc::new(Win32HotkeyPumpShared {
            state: std::sync::Mutex::new(Win32HotkeyPumpInner {
                desired_bindings: Vec::new(),
                active_registered: false,
                config_generation: 0,
                applied_generation: 0,
                shutdown: false,
                incoming_chords: std::collections::VecDeque::new(),
                repaint_ctx: None,
                thread_os_ids: Vec::new(),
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
        #[cfg(test)]
        if crate::native_test_io_disabled() {
            return;
        }
        let mut guard = match self.worker.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        if guard.is_some() {
            return;
        }
        let shared = std::sync::Arc::clone(&self.shared);
        if let Ok(join_handle) = std::thread::Builder::new()
            .name("soulsnip-win32-hotkey-pump".to_owned())
            .spawn(move || run_win32_hotkey_pump_worker(shared))
        {
            *guard = Some(join_handle);
        }
    }

    fn sync_bindings(&self, bindings: Vec<Win32HotkeyBinding>, active: bool) {
        let mut inner = match self.shared.state.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        inner.desired_bindings = bindings;
        inner.active_registered = active;
        inner.config_generation = inner.config_generation.saturating_add(1);
        if !active {
            inner.incoming_chords.clear();
        }

        // In unit tests (where the background worker thread is not spawned unless requested),
        // exercise Win32 RegisterHotKey / UnregisterHotKey directly on the calling thread.
        #[cfg(all(target_os = "windows", test))]
        {
            if crate::native_test_io_disabled() {
                inner.applied_generation = inner.config_generation;
                self.shared.cond.notify_all();
                return;
            }
            for prev_id in inner.thread_os_ids.drain(..) {
                // SAFETY: `prev_id` was registered on this thread via `RegisterHotKey(None, prev_id, ...)`.
                unsafe {
                    let _ = UnregisterHotKey(None, prev_id);
                }
            }
            if active {
                let mut claimed_ids = Vec::with_capacity(inner.desired_bindings.len());
                for b in &inner.desired_bindings {
                    // SAFETY: `RegisterHotKey(None, ...)` registers a thread-scoped hotkey safely.
                    let ok = unsafe {
                        RegisterHotKey(
                            None,
                            b.hotkey_id,
                            HOT_KEY_MODIFIERS(b.win32_modifiers),
                            b.win32_vk,
                        )
                        .is_ok()
                    };
                    if ok {
                        claimed_ids.push(b.hotkey_id);
                    }
                }
                inner.thread_os_ids.extend(claimed_ids);
            }
            inner.applied_generation = inner.config_generation;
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

    fn request_repaint_if_attached(&self) {
        if let Ok(inner) = self.shared.state.lock()
            && let Some(ctx) = &inner.repaint_ctx
        {
            ctx.request_repaint();
        }
    }

    fn drain_incoming_chords(&self) -> Vec<HotkeyChord> {
        let mut out = Vec::new();

        #[cfg(all(target_os = "windows", test))]
        // SAFETY: Drains pending thread-local WM_HOTKEY messages during unit tests.
        unsafe {
            if !crate::native_test_io_disabled() {
                let mut msg = MSG::default();
                while PeekMessageW(&mut msg, None, WM_HOTKEY, WM_HOTKEY, PM_REMOVE).as_bool() {
                    if let Some(chord) = decode_win32_wm_hotkey_lparam(msg.lParam.0) {
                        out.push(chord);
                    }
                }
            }
        }

        if let Ok(mut inner) = self.shared.state.lock() {
            out.extend(inner.incoming_chords.drain(..));
        }
        out
    }
}

impl Drop for Win32HotkeyPumpHandle {
    fn drop(&mut self) {
        if let Ok(mut inner) = self.shared.state.lock() {
            inner.active_registered = false;
            inner.shutdown = true;
            inner.config_generation = inner.config_generation.saturating_add(1);
            #[cfg(target_os = "windows")]
            for prev_id in inner.thread_os_ids.drain(..) {
                #[cfg(test)]
                if crate::native_test_io_disabled() {
                    continue;
                }
                // SAFETY: Unregisters any thread-local hotkeys registered during test runs.
                unsafe {
                    let _ = UnregisterHotKey(None, prev_id);
                }
            }
        }
        self.shared.cond.notify_all();
        if let Ok(mut guard) = self.worker.lock()
            && let Some(join_handle) = guard.take()
        {
            let _ = join_handle.join();
        }
    }
}

pub(super) struct StudioCaptureRuntimeState {
    pub(super) pre_captured_snapshot: Option<FrozenDesktopSnapshot>,
    pub(super) parked_in_tray: bool,
    pub(super) saved_placement: Option<StudioWindowPlacement>,
    pub(super) compact_backing: bool,
    pub(super) awaiting_full_frame: bool,
    pub(super) placement_transition: bool,
    pub(super) next_pre_capture_seq: u64,
    pub(super) live_scroll_session_active: bool,
    pub(super) live_scroll_finish_requested: bool,
    pub(super) live_scroll_session_id: u64,
}

pub(super) static STUDIO_CAPTURE_RUNTIME: std::sync::Mutex<StudioCaptureRuntimeState> =
    std::sync::Mutex::new(StudioCaptureRuntimeState {
        pre_captured_snapshot: None,
        parked_in_tray: false,
        saved_placement: None,
        compact_backing: false,
        awaiting_full_frame: false,
        placement_transition: false,
        next_pre_capture_seq: 100_000,
        live_scroll_session_active: false,
        live_scroll_finish_requested: false,
        live_scroll_session_id: 0,
    });

/// The desktop bounds and complete OS placement from before the first park.
/// A repeated worker park must never replace these with offscreen/compact bounds.
#[derive(Clone, Copy, Debug)]
pub(super) struct StudioWindowPlacement {
    pub(super) bounds: [i32; 4],
    pub(super) has_desktop_bounds: bool,
    #[cfg(target_os = "windows")]
    pub(super) native: windows::Win32::UI::WindowsAndMessaging::WINDOWPLACEMENT,
}

impl StudioCaptureRuntimeState {
    pub(super) fn begin_park(&mut self, placement: StudioWindowPlacement) -> bool {
        if self.parked_in_tray || self.placement_transition {
            return false;
        }
        // Retain recovery geometry if a previous native restore failed.
        self.saved_placement.get_or_insert(placement);
        self.parked_in_tray = true;
        self.compact_backing = false;
        self.placement_transition = true;
        true
    }

    pub(super) fn begin_restore(&mut self) -> Option<StudioWindowPlacement> {
        if self.placement_transition {
            return None;
        }
        self.placement_transition = true;
        self.saved_placement
    }

    pub(super) fn finish_park(&mut self, succeeded: bool) {
        if !succeeded {
            // Native calls can fail after a partial transition. Keep recovery
            // placement, and allow a later park or restore to retry.
            self.parked_in_tray = false;
        }
        self.placement_transition = false;
    }

    pub(super) fn finish_restore(&mut self, succeeded: bool) {
        if succeeded {
            self.awaiting_full_frame |= self.saved_placement.is_some();
            self.saved_placement = None;
            self.parked_in_tray = false;
            self.compact_backing = false;
        }
        self.placement_transition = false;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StudioPlacementIntent {
    Park,
    // Worker observations can be stale by the time the UI thread runs them.
    ParkIfIconic,
    Restore,
}

impl StudioPlacementIntent {
    pub(super) fn should_execute(self, is_iconic: bool) -> bool {
        self != Self::ParkIfIconic || is_iconic
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct StudioPlacementRequest {
    pub(super) target: usize,
    pub(super) token: usize,
    pub(super) intent: StudioPlacementIntent,
}

/// Owner-local FIFO. Workers have access only to the channel sender.
pub(super) struct StudioPlacementQueue {
    pub(super) pending: std::collections::VecDeque<StudioPlacementRequest>,
    dispatching: bool,
}

impl StudioPlacementQueue {
    const fn new() -> Self {
        Self { pending: std::collections::VecDeque::new(), dispatching: false }
    }

    fn validates(&self, target: usize, token: usize) -> bool {
        self.pending.iter().any(|request| request.target == target && request.token == token)
    }
}

pub(super) struct StudioPlacementSender {
    sender: std::sync::mpsc::Sender<StudioPlacementRequest>,
    next_token: std::sync::atomic::AtomicUsize,
}

impl StudioPlacementSender {
    pub(super) fn submit(&self, target: usize, intent: StudioPlacementIntent) -> Option<usize> {
        use std::sync::atomic::Ordering;
        let previous = self
            .next_token
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |value| value.checked_add(1))
            .ok()?;
        let token = previous + 1;
        self.sender.send(StudioPlacementRequest { target, token, intent }).ok()?;
        Some(token)
    }
}

pub(super) struct StudioPlacementDispatcher {
    receiver: std::sync::mpsc::Receiver<StudioPlacementRequest>,
    pub(super) queue: std::cell::RefCell<StudioPlacementQueue>,
}

impl StudioPlacementDispatcher {
    pub(super) fn channel() -> (StudioPlacementSender, Self) {
        let (sender, receiver) = std::sync::mpsc::channel();
        (
            StudioPlacementSender { sender, next_token: std::sync::atomic::AtomicUsize::new(0) },
            Self { receiver, queue: std::cell::RefCell::new(StudioPlacementQueue::new()) },
        )
    }

    fn receive_pending(&self) {
        // Poll without a blocking receive. Workers cannot acquire this queue
        // or its dispatch barrier.
        self.queue.borrow_mut().pending.extend(self.receiver.try_iter());
    }

    pub(super) fn validates(&self, target: usize, token: usize) -> bool {
        self.receive_pending();
        self.queue.borrow().validates(target, token)
    }

    pub(super) fn drain(&self, mut execute: impl FnMut(StudioPlacementRequest) -> bool) -> bool {
        self.receive_pending();
        drain_studio_placement_queue(&self.queue, |request| {
            let succeeded = execute(request);
            self.receive_pending();
            succeeded
        })
    }
}

#[cfg(target_os = "windows")]
static STUDIO_PLACEMENT_SENDER: std::sync::OnceLock<StudioPlacementSender> =
    std::sync::OnceLock::new();

#[cfg(target_os = "windows")]
thread_local! {
    static STUDIO_PLACEMENT_DISPATCHER: std::cell::OnceCell<StudioPlacementDispatcher> = Default::default();
}

/// The owner releases its queue borrow before native calls. Nested dispatch
/// cannot overtake an in-flight operation, including during OS callbacks.
fn drain_studio_placement_queue(
    queue: &std::cell::RefCell<StudioPlacementQueue>,
    mut execute: impl FnMut(StudioPlacementRequest) -> bool,
) -> bool {
    {
        let mut guard = queue.borrow_mut();
        if guard.dispatching {
            return true;
        }
        guard.dispatching = true;
    }
    let mut succeeded = true;
    loop {
        let request = {
            let mut guard = queue.borrow_mut();
            let Some(request) = guard.pending.pop_front() else {
                guard.dispatching = false;
                return succeeded;
            };
            request
        };
        succeeded &= execute(request);
    }
}

pub(super) fn compact_parked_outer_size(
    full_bounds: [i32; 4],
    nonclient: [i32; 2],
    logical_minimum: Vec2,
    native_pixels_per_point: f32,
) -> [i32; 2] {
    let scale = if native_pixels_per_point.is_finite() && native_pixels_per_point > 0.0 {
        native_pixels_per_point
    } else {
        1.0
    };
    [
        ((logical_minimum.x * scale).ceil() as i32 + nonclient[0]).min(full_bounds[2]),
        ((logical_minimum.y * scale).ceil() as i32 + nonclient[1]).min(full_bounds[3]),
    ]
}

/// Single authority for studio window cloaking, uncloaking, background snapshot pre-capture,
/// tray parking, and viewport restoration.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Win32StudioWindowController;

impl Win32StudioWindowController {
    #[cfg(target_os = "windows")]
    const PLACEMENT_MESSAGE: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 0x350;
    #[cfg(target_os = "windows")]
    const PLACEMENT_MESSAGE_TAG: isize = 0x504C;

    #[cfg(target_os = "windows")]
    pub(crate) fn initialize_placement_dispatcher() {
        STUDIO_PLACEMENT_DISPATCHER.with(|slot| {
            if slot.get().is_none() {
                let (sender, dispatcher) = StudioPlacementDispatcher::channel();
                if slot.set(dispatcher).is_ok() {
                    let _ = STUDIO_PLACEMENT_SENDER.set(sender);
                }
            }
        });
    }

    #[cfg(target_os = "windows")]
    fn is_window_owner_thread(hwnd: HWND) -> bool {
        use windows::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
        use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
        let mut process = 0;
        // SAFETY: Queries process/thread ownership of `hwnd` against the current thread.
        unsafe {
            let thread = GetWindowThreadProcessId(hwnd, Some(&mut process));
            process == GetCurrentProcessId() && thread == GetCurrentThreadId()
        }
    }

    fn request_placement(intent: StudioPlacementIntent) -> bool {
        #[cfg(target_os = "windows")]
        if let Some(hwnd) = Self::find_main_studio_hwnd() {
            use windows::Win32::Foundation::WPARAM;
            use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
            let Some(sender) = STUDIO_PLACEMENT_SENDER.get() else {
                return false;
            };
            let Some(token) = sender.submit(hwnd.0 as usize, intent) else {
                return false;
            };
            // SAFETY: Posts a private application message to the verified studio HWND.
            let posted = unsafe {
                PostMessageW(
                    Some(hwnd),
                    Self::PLACEMENT_MESSAGE,
                    WPARAM(token),
                    LPARAM(Self::PLACEMENT_MESSAGE_TAG),
                )
                .is_ok()
            };
            // UI callers finish all earlier requests first. Workers return after
            // posting and never mutate native geometry or transition state.
            return if Self::is_window_owner_thread(hwnd) {
                Self::drain_placement_requests_on_owner(hwnd)
            } else {
                // A failed wake retains the intent for the next owner poll.
                posted
            };
        }
        let _ = intent;
        false
    }

    #[cfg(target_os = "windows")]
    fn drain_placement_requests_on_owner(hwnd: HWND) -> bool {
        if !Self::is_window_owner_thread(hwnd) {
            return false;
        }
        STUDIO_PLACEMENT_DISPATCHER.with(|slot| {
            let Some(dispatcher) = slot.get() else {
                return false;
            };
            dispatcher.drain(|request| {
                if request.target != hwnd.0 as usize || Self::find_main_studio_hwnd() != Some(hwnd)
                {
                    return false;
                }
                // SAFETY: `hwnd` was verified to belong to this thread above.
                if !request.intent.should_execute(unsafe { IsIconic(hwnd).as_bool() }) {
                    return true;
                }
                match request.intent {
                    StudioPlacementIntent::Park | StudioPlacementIntent::ParkIfIconic => {
                        Self::park_to_tray_on_owner()
                    }
                    StudioPlacementIntent::Restore => Self::restore_and_focus_window_on_owner(),
                }
            })
        })
    }

    /// Called only by winit's queued-MSG hook. The message carries no operation
    /// or pointer payload: only a token for an intent already in our mailbox.
    /// Unrelated, foreign-window, and unrecognized messages flow unchanged.
    #[cfg(target_os = "windows")]
    pub(crate) fn dispatch_placement_message(msg: &MSG) -> bool {
        if msg.message != Self::PLACEMENT_MESSAGE
            || msg.lParam.0 != Self::PLACEMENT_MESSAGE_TAG
            || Self::find_main_studio_hwnd() != Some(msg.hwnd)
            || !Self::is_window_owner_thread(msg.hwnd)
        {
            return false;
        }
        let validated = STUDIO_PLACEMENT_DISPATCHER.with(|slot| {
            slot.get()
                .is_some_and(|dispatcher| dispatcher.validates(msg.hwnd.0 as usize, msg.wParam.0))
        });
        if !validated {
            return false;
        }
        let _ = Self::drain_placement_requests_on_owner(msg.hwnd);
        true
    }

    fn flush_placement_requests_on_owner() {
        #[cfg(target_os = "windows")]
        if let Some(hwnd) = Self::find_main_studio_hwnd() {
            let _ = Self::drain_placement_requests_on_owner(hwnd);
        }
    }

    /// Preserves the main SoulSnip Studio window in the background or minimized state when a global
    /// capture hotkey is pressed.
    ///
    /// Never calls `ShowWindow(hwnd, SW_RESTORE)` or `SetForegroundWindow` prior to or during capture;
    /// the `eframe` event loop is woken via `egui::Context::request_repaint()` so the `t=0`
    /// `FrozenDesktopSnapshot` is acquired before any window state change. Returns `false` to confirm
    /// the main Studio window was not restored or brought to the foreground.
    pub fn wake_minimized_window_if_needed() -> bool {
        false
    }

    /// Takes the pre-captured `t=0` `FrozenDesktopSnapshot` acquired by a background hotkey or system tray
    /// worker thread prior to any window state transition.
    pub fn take_pre_captured_background_snapshot() -> Option<FrozenDesktopSnapshot> {
        // A repaint can reach App before its private MSG. Finish the already
        // posted park after snapshot acquisition and before overlay dispatch.
        Self::flush_placement_requests_on_owner();
        if let Ok(mut guard) = STUDIO_CAPTURE_RUNTIME.lock() {
            guard.pre_captured_snapshot.take()
        } else {
            None
        }
    }

    /// Returns `true` if the main SoulSnip Studio window is currently parked invisibly in the system tray.
    pub fn is_parked_in_tray() -> bool {
        STUDIO_CAPTURE_RUNTIME.lock().map(|g| g.parked_in_tray).unwrap_or(false)
    }

    #[cfg(target_os = "windows")]
    pub(crate) fn find_main_studio_hwnd() -> Option<HWND> {
        #[cfg(test)]
        if crate::native_test_io_disabled() {
            return None;
        }
        use windows::Win32::System::Threading::GetCurrentProcessId;
        use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, GetWindowThreadProcessId};
        use windows::core::PCWSTR;

        let wide_title: Vec<u16> =
            crate::installer::APP_NAME.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: `GetCurrentProcessId` is a stateless Win32 query.
        let current_pid = unsafe { GetCurrentProcessId() };
        let mut child_after: Option<HWND> = None;
        // SAFETY: `wide_title` is NUL-terminated UTF-16 and valid across `FindWindowExW` calls.
        unsafe {
            while let Ok(hwnd) =
                FindWindowExW(None, child_after, PCWSTR::null(), PCWSTR(wide_title.as_ptr()))
            {
                if hwnd.is_invalid() {
                    break;
                }
                let mut pid = 0u32;
                GetWindowThreadProcessId(hwnd, Some(&mut pid));
                if pid == current_pid {
                    return Some(hwnd);
                }
                child_after = Some(hwnd);
            }
        }
        None
    }

    /// Returns `true` if a live SoulSnip Studio OS window exists and is currently visible (uncloaked) on screen.
    pub fn has_live_visible_window() -> bool {
        #[cfg(all(target_os = "windows", not(test)))]
        if let Some(hwnd) = Self::find_main_studio_hwnd() {
            if Self::is_parked_in_tray() {
                return false;
            }
            // SAFETY: Queries visibility and iconic state of a discovered process window handle.
            unsafe {
                if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                    return false;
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
                    return false;
                }
                let mut rc = RECT::default();
                if GetWindowRect(hwnd, &mut rc).is_err()
                    || rc.left <= -16000
                    || rc.top <= -16000
                    || (rc.right - rc.left) <= 0
                    || (rc.bottom - rc.top) <= 0
                {
                    return false;
                }
                return true;
            }
        }
        false
    }

    /// Temporarily cloaks or uncloaks the SoulSnip Studio and Snip Overlay windows via `DWMWA_CLOAK`
    /// so live GDI `BitBlt` and mouse wheel input pass directly to the underlying target window.
    #[cfg(target_os = "windows")]
    pub fn set_windows_cloaked_for_live_capture(cloak: bool) -> bool {
        #[cfg(test)]
        if crate::native_test_io_disabled() {
            return false;
        }
        use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, ShowWindow};
        use windows::core::PCWSTR;

        let mut changed = false;
        let cloak_val: u32 = u32::from(cloak);

        if let Some(studio_hwnd) = Self::find_main_studio_hwnd() {
            // SAFETY: `studio_hwnd` is a live process window handle; `rc` is stack-allocated.
            let is_offscreen = unsafe {
                let mut rc = RECT::default();
                GetWindowRect(studio_hwnd, &mut rc).is_ok()
                    && (rc.left <= -16000 || rc.top <= -16000)
            };
            // Never uncloak the Studio window if it is intentionally parked in the system tray or offscreen.
            if cloak || (!Self::is_parked_in_tray() && !is_offscreen) {
                // SAFETY: `cloak_flag` is a valid `BOOL` passed with its exact byte size to DWM.
                unsafe {
                    let _ = DwmSetWindowAttribute(
                        studio_hwnd,
                        DWMWA_CLOAK,
                        (&cloak_val as *const u32).cast(),
                        std::mem::size_of::<u32>() as u32,
                    );
                }
                changed = true;
            }
        }

        if cloak {
            let wide_overlay: Vec<u16> =
                SNIP_OVERLAY_WINDOW_TITLE.encode_utf16().chain(std::iter::once(0)).collect();
            // SAFETY: `wide_overlay` is NUL-terminated UTF-16 valid for `FindWindowW`.
            unsafe {
                if let Ok(ov_hwnd) = FindWindowW(PCWSTR::null(), PCWSTR(wide_overlay.as_ptr()))
                    && !ov_hwnd.is_invalid()
                    && IsWindowVisible(ov_hwnd).as_bool()
                {
                    let _ = DwmSetWindowAttribute(
                        ov_hwnd,
                        DWMWA_CLOAK,
                        (&cloak_val as *const u32).cast(),
                        std::mem::size_of::<u32>() as u32,
                    );
                    let _ = ShowWindow(ov_hwnd, SW_HIDE);
                    changed = true;
                }
            }
        }

        changed
    }

    #[cfg(not(target_os = "windows"))]
    pub fn set_windows_cloaked_for_live_capture(_cloak: bool) -> bool {
        false
    }
}

impl Win32StudioWindowController {
    /// UI-thread-only backing resize. Never changes document resources or window
    /// visibility. Returns false until resize input reflects the full client size,
    /// so editor layout never sees the compact parked viewport on wakeup.
    pub fn sync_parked_backing_surface(
        ctx: &egui::Context,
        idle_parked: bool,
        logical_minimum: Vec2,
    ) -> bool {
        Self::flush_placement_requests_on_owner();
        #[cfg(target_os = "windows")]
        if let Some(hwnd) = Self::find_main_studio_hwnd() {
            use windows::Win32::UI::WindowsAndMessaging::{
                GetClientRect, HWND_BOTTOM, SWP_NOACTIVATE, SWP_NOZORDER,
            };
            // Placement and backing resize both execute on the window owner.
            // Workers never hold this state lock while calling window APIs.
            let Ok(mut guard) = STUDIO_CAPTURE_RUNTIME.lock() else {
                return false;
            };
            if guard.placement_transition {
                ctx.request_repaint();
                return false;
            }
            let mut client = RECT::default();
            let mut outer = RECT::default();
            // SAFETY: `hwnd` is the current thread's studio window; both RECTs are stack-allocated.
            unsafe {
                if GetClientRect(hwnd, &mut client).is_err()
                    || GetWindowRect(hwnd, &mut outer).is_err()
                {
                    ctx.request_repaint();
                    return false;
                }
            }
            let want_compact =
                guard.parked_in_tray && idle_parked && outer.left <= -16000 && outer.top <= -16000;
            if want_compact != guard.compact_backing
                && let Some(saved) = guard.saved_placement
            {
                let scale = ctx.input(|i| i.viewport().native_pixels_per_point).unwrap_or(1.0);
                let size = if want_compact {
                    compact_parked_outer_size(
                        saved.bounds,
                        [
                            outer.right - outer.left - client.right,
                            outer.bottom - outer.top - client.bottom,
                        ],
                        logical_minimum,
                        scale,
                    )
                } else {
                    [saved.bounds[2], saved.bounds[3]]
                };
                // SAFETY: `hwnd` is the current thread's studio window.
                let resized = unsafe {
                    SetWindowPos(
                        hwnd,
                        Some(HWND_BOTTOM),
                        -32000,
                        -32000,
                        size[0],
                        size[1],
                        SWP_NOACTIVATE | SWP_NOZORDER,
                    )
                    .is_ok()
                };
                if resized {
                    guard.compact_backing = want_compact;
                    guard.awaiting_full_frame = !want_compact;
                }
                ctx.request_repaint();
                return false;
            }
            if guard.compact_backing {
                return false;
            }
            if guard.awaiting_full_frame {
                let observed = ctx.input(|i| i.content_rect().size()) * ctx.pixels_per_point();
                if (observed.x - client.right as f32).abs() > 1.0
                    || (observed.y - client.bottom as f32).abs() > 1.0
                {
                    ctx.request_repaint();
                    return false;
                }
                guard.awaiting_full_frame = false;
            }
        }
        true
    }

    /// Parks the main SoulSnip Studio window invisibly in the Windows system tray:
    /// cloaks the window via DWM (`DWMWA_CLOAK`), hides its taskbar button (`WS_EX_TOOLWINDOW`), moves it to
    /// offscreen coordinates `(-32000, -32000)`, and ensures `IsIconic(hwnd) == false` (`SW_SHOWNOACTIVATE`)
    /// so `winit`/`eframe` continues running `App::update` when global capture hotkeys or tray clicks fire.
    /// Worker success means posted. Owner callers drain the FIFO synchronously.
    pub fn park_to_tray() -> bool {
        Self::request_placement(StudioPlacementIntent::Park)
    }

    /// Native implementation, reached only by the serialized owner dispatcher.
    fn park_to_tray_on_owner() -> bool {
        #[cfg(target_os = "windows")]
        {
            use windows::Win32::UI::WindowsAndMessaging::{
                GWL_EXSTYLE, GetWindowLongW, GetWindowPlacement, HWND_BOTTOM, IsZoomed,
                SW_SHOWMAXIMIZED, SW_SHOWNOACTIVATE, SW_SHOWNORMAL, SWP_FRAMECHANGED,
                SWP_NOACTIVATE, SWP_NOSIZE, SetWindowLongW, ShowWindow, WINDOWPLACEMENT,
                WPF_RESTORETOMAXIMIZED, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
            };

            if let Some(hwnd) = Self::find_main_studio_hwnd() {
                if !Self::is_window_owner_thread(hwnd) {
                    return false;
                }
                if Self::is_parked_in_tray() {
                    return true;
                }
                let succeeded;
                // SAFETY: `hwnd` is the live studio window belonging to the current process.
                unsafe {
                    let is_iconic = IsIconic(hwnd).as_bool();
                    let is_zoomed = IsZoomed(hwnd).as_bool();
                    let mut native = WINDOWPLACEMENT {
                        length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
                        ..Default::default()
                    };
                    if GetWindowPlacement(hwnd, &mut native).is_err() {
                        return false;
                    }
                    // Minimized placement remembers whether Restore should maximize.
                    if is_iconic {
                        native.showCmd = if native.flags.contains(WPF_RESTORETOMAXIMIZED) {
                            SW_SHOWMAXIMIZED.0 as u32
                        } else {
                            SW_SHOWNORMAL.0 as u32
                        };
                    }
                    let mut rc = RECT::default();
                    if is_iconic || GetWindowRect(hwnd, &mut rc).is_err() {
                        rc = native.rcNormalPosition;
                        if native.showCmd == SW_SHOWMAXIMIZED.0 as u32 {
                            use windows::Win32::Graphics::Gdi::{
                                MONITOR_DEFAULTTONEAREST, MonitorFromWindow,
                            };
                            let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
                            let mut info = MONITORINFO {
                                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                                ..Default::default()
                            };
                            if GetMonitorInfoW(monitor, &mut info).as_bool() {
                                rc = info.rcWork;
                            }
                        }
                    }

                    if let Ok(mut guard) = STUDIO_CAPTURE_RUNTIME.lock() {
                        if !guard.begin_park(StudioWindowPlacement {
                            bounds: [rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top],
                            has_desktop_bounds: !is_iconic,
                            native,
                        }) {
                            return true;
                        }
                    } else {
                        return false;
                    }

                    // 1. Cloak the window via DWM so it is 100% invisible on screen.
                    let cloak_val: u32 = 1;
                    let cloaked = DwmSetWindowAttribute(
                        hwnd,
                        DWMWA_CLOAK,
                        (&cloak_val as *const u32).cast(),
                        std::mem::size_of::<u32>() as u32,
                    )
                    .is_ok();

                    // 2. Switch extended style to WS_EX_TOOLWINDOW (removing WS_EX_APPWINDOW) so it leaves the main taskbar strip and lives in the system tray.
                    let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
                    let new_ex_style = (ex_style & !(WS_EX_APPWINDOW.0)) | WS_EX_TOOLWINDOW.0;
                    let _ = SetWindowLongW(hwnd, GWL_EXSTYLE, new_ex_style as i32);

                    // Keep the root non-iconic and resizable. All resizing is deferred
                    // to the UI-thread idle decision, after background actions dispatch.
                    if is_iconic || is_zoomed {
                        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                    }

                    // 3. Move offscreen without activating.
                    let mut moved = SetWindowPos(
                        hwnd,
                        Some(HWND_BOTTOM),
                        -32000,
                        -32000,
                        rc.right - rc.left,
                        rc.bottom - rc.top,
                        SWP_NOACTIVATE | SWP_FRAMECHANGED,
                    )
                    .is_ok();

                    // 4. If minimized (`IsIconic`), clear the iconic state without activating so `winit` does not freeze `App::update`.
                    if is_iconic {
                        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                        moved &= SetWindowPos(
                            hwnd,
                            Some(HWND_BOTTOM),
                            -32000,
                            -32000,
                            0,
                            0,
                            SWP_NOSIZE | SWP_NOACTIVATE,
                        )
                        .is_ok();
                    }
                    let actual_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
                    succeeded = cloaked
                        && moved
                        && !IsIconic(hwnd).as_bool()
                        && actual_style & WS_EX_TOOLWINDOW.0 != 0
                        && actual_style & WS_EX_APPWINDOW.0 == 0;
                }
                if let Ok(mut guard) = STUDIO_CAPTURE_RUNTIME.lock() {
                    guard.finish_park(succeeded);
                }
                return succeeded;
            }
        }

        false
    }

    /// Restores, uncloaks, and focuses the main SoulSnip Studio window from the system tray.
    /// On a worker, true means queued. On the owner, earlier requests finish
    /// before this request completes. No caller consumes recovery placement.
    pub fn restore_and_focus_window() -> bool {
        Self::request_placement(StudioPlacementIntent::Restore)
    }

    fn restore_and_focus_window_on_owner() -> bool {
        #[cfg(target_os = "windows")]
        {
            use windows::Win32::UI::WindowsAndMessaging::{
                GWL_EXSTYLE, GetWindowLongW, HWND_TOP, SW_RESTORE, SW_SHOW, SW_SHOWMAXIMIZED,
                SWP_FRAMECHANGED, SWP_SHOWWINDOW, SetWindowLongW, SetWindowPlacement, ShowWindow,
                WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
            };

            if let Some(hwnd) = Self::find_main_studio_hwnd() {
                if !Self::is_window_owner_thread(hwnd) {
                    return false;
                }
                let saved = {
                    let Ok(mut guard) = STUDIO_CAPTURE_RUNTIME.lock() else {
                        return false;
                    };
                    if guard.placement_transition {
                        return false;
                    }
                    guard.begin_restore()
                };
                let succeeded;
                // SAFETY: `hwnd` is the live studio window belonging to the current process.
                unsafe {
                    // 1. Restore standard taskbar button style (`WS_EX_APPWINDOW`, clear `WS_EX_TOOLWINDOW`).
                    let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
                    let new_ex_style = (ex_style & !(WS_EX_TOOLWINDOW.0)) | WS_EX_APPWINDOW.0;
                    let _ = SetWindowLongW(hwnd, GWL_EXSTYLE, new_ex_style as i32);
                    crate::chrome::apply_win32_window_icons(hwnd);

                    // Restore complete placement while still cloaked, including the
                    // normal restore rectangle behind a maximized window.
                    if let Some(saved) = saved {
                        let placement_ok = SetWindowPlacement(hwnd, &saved.native).is_ok();
                        let mut bounds_ok = true;
                        if saved.has_desktop_bounds
                            && saved.native.showCmd != SW_SHOWMAXIMIZED.0 as u32
                        {
                            bounds_ok = SetWindowPos(
                                hwnd,
                                Some(HWND_TOP),
                                saved.bounds[0],
                                saved.bounds[1],
                                saved.bounds[2],
                                saved.bounds[3],
                                SWP_SHOWWINDOW | SWP_FRAMECHANGED,
                            )
                            .is_ok();
                        }
                        if !placement_ok || !bounds_ok {
                            if let Ok(mut guard) = STUDIO_CAPTURE_RUNTIME.lock() {
                                guard.finish_restore(false);
                            }
                            return false;
                        }
                    } else if IsIconic(hwnd).as_bool() {
                        let _ = ShowWindow(hwnd, SW_RESTORE);
                    } else {
                        let _ = ShowWindow(hwnd, SW_SHOW);
                    }

                    if saved.is_none()
                        && SetWindowPos(
                            hwnd,
                            Some(HWND_TOP),
                            0,
                            0,
                            0,
                            0,
                            windows::Win32::UI::WindowsAndMessaging::SWP_NOMOVE
                                | windows::Win32::UI::WindowsAndMessaging::SWP_NOSIZE
                                | SWP_SHOWWINDOW
                                | SWP_FRAMECHANGED,
                        )
                        .is_err()
                    {
                        if let Ok(mut guard) = STUDIO_CAPTURE_RUNTIME.lock() {
                            guard.finish_restore(false);
                        }
                        return false;
                    }

                    // 4. Uncloak DWM attribute and bring to foreground focus.
                    let cloak_val: u32 = 0;
                    let uncloaked = DwmSetWindowAttribute(
                        hwnd,
                        DWMWA_CLOAK,
                        (&cloak_val as *const u32).cast(),
                        std::mem::size_of::<u32>() as u32,
                    )
                    .is_ok();
                    let _ = BringWindowToTop(hwnd);
                    let _ = SetForegroundWindow(hwnd);
                    let actual_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
                    succeeded = uncloaked
                        && !IsIconic(hwnd).as_bool()
                        && IsWindowVisible(hwnd).as_bool()
                        && actual_style & WS_EX_APPWINDOW.0 != 0
                        && actual_style & WS_EX_TOOLWINDOW.0 == 0
                        && saved.is_none_or(|placement| {
                            windows::Win32::UI::WindowsAndMessaging::IsZoomed(hwnd).as_bool()
                                == (placement.native.showCmd == SW_SHOWMAXIMIZED.0 as u32)
                        });
                }
                if let Ok(mut guard) = STUDIO_CAPTURE_RUNTIME.lock() {
                    guard.finish_restore(succeeded);
                }
                return succeeded;
            }
        }

        false
    }

    /// Called on the background Win32 hotkey or system tray thread immediately when a capture is triggered:
    /// 1. Acquires the `t=0` `FrozenDesktopSnapshot` before any window state change.
    /// 2. If the main SoulSnip Studio window was minimized via the OS (`IsIconic(hwnd) == true`), parks it
    ///    invisibly in the system tray so `winit`/`eframe` wakes up and renders the snip overlay without showing
    ///    the main Studio window.
    pub fn prepare_background_capture_from_worker() {
        let seq = if let Ok(mut guard) = STUDIO_CAPTURE_RUNTIME.lock() {
            guard.next_pre_capture_seq = guard.next_pre_capture_seq.saturating_add(1);
            guard.next_pre_capture_seq
        } else {
            100_001
        };

        let snapshot = DesktopTopology::capture_frozen_desktop_snapshot(&[], seq);
        if let Ok(mut guard) = STUDIO_CAPTURE_RUNTIME.lock() {
            guard.pre_captured_snapshot = Some(snapshot);
        }

        #[cfg(target_os = "windows")]
        if let Some(hwnd) = Self::find_main_studio_hwnd() {
            // SAFETY: `hwnd` is a discovered studio window handle for this process.
            let is_iconic = unsafe { IsIconic(hwnd).as_bool() };
            if is_iconic {
                let _ = Self::request_placement(StudioPlacementIntent::ParkIfIconic);
            }
        }
    }

    /// Restores and focuses both the OS-level Win32 Studio window and the `egui` viewport/chrome/tray state.
    pub fn restore_and_focus_viewport(
        ctx: &egui::Context,
        chrome_state: &mut crate::chrome::CsdWindowState,
        tray_daemon: &mut crate::tray::SystemTrayDaemon,
    ) -> bool {
        let restored = Self::restore_and_focus_window();
        tray_daemon.studio_parked_in_tray = false;
        chrome_state.is_minimized = false;
        chrome_state.is_focused = true;
        if !restored {
            // Preserve the existing fallback when no native window is available.
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        }
        // winit's focus fallback does not change placement and can recover
        // foreground activation when the native foreground request was denied.
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        ctx.request_repaint();
        restored
    }

    /// Synchronizes the `egui` chrome and tray daemon state when the Studio window is parked in the system tray or minimized via the OS.
    pub fn sync_parked_viewport_state(
        ctx: &egui::Context,
        chrome_state: &mut crate::chrome::CsdWindowState,
        tray_daemon: &mut crate::tray::SystemTrayDaemon,
    ) -> bool {
        if !desktop_integration_enabled() {
            tray_daemon.studio_parked_in_tray = false;
            return false;
        }
        Self::flush_placement_requests_on_owner();
        // A tray worker can restore natively before its queued app action is
        // dispatched (or while Settings drains actions). Native placement wins.
        #[cfg(target_os = "windows")]
        if let Some(hwnd) = Self::find_main_studio_hwnd()
            && !Self::is_parked_in_tray()
            // SAFETY: `hwnd` is a discovered studio window handle for this process.
            && !unsafe { IsIconic(hwnd).as_bool() }
            && chrome_state.last_action != Some(crate::chrome::CsdAction::Minimize)
        {
            tray_daemon.studio_parked_in_tray = false;
            chrome_state.is_minimized = false;
        }
        if Self::is_parked_in_tray() || tray_daemon.studio_parked_in_tray {
            tray_daemon.studio_parked_in_tray = true;
            chrome_state.is_minimized = true;
            chrome_state.is_focused = false;
            true
        } else if chrome_state.is_minimized {
            let intent = if chrome_state.last_action == Some(crate::chrome::CsdAction::Minimize) {
                StudioPlacementIntent::Park
            } else {
                StudioPlacementIntent::ParkIfIconic
            };
            let requested = Self::request_placement(intent);
            if requested && Self::is_parked_in_tray() {
                tray_daemon.studio_parked_in_tray = true;
                chrome_state.is_focused = false;
                ctx.request_repaint();
                true
            } else {
                // A restore may have entered the FIFO after the viewport's
                // minimize observation. A skipped conditional park is unparked.
                #[cfg(target_os = "windows")]
                if let Some(hwnd) = Self::find_main_studio_hwnd()
                    && !Self::is_parked_in_tray()
                    // SAFETY: `hwnd` is a discovered studio window handle for this process.
                    && !unsafe { IsIconic(hwnd).as_bool() }
                {
                    tray_daemon.studio_parked_in_tray = false;
                    chrome_state.is_minimized = false;
                }
                false
            }
        } else {
            false
        }
    }

    /// Parks both the OS-level Win32 Studio window (when present) and the `egui` viewport/chrome/tray state
    /// into the system tray without terminating the application or background hotkey daemon.
    pub fn park_viewport_to_tray(
        ctx: &egui::Context,
        chrome_state: &mut crate::chrome::CsdWindowState,
        tray_daemon: &mut crate::tray::SystemTrayDaemon,
    ) -> bool {
        if !desktop_integration_enabled() {
            tray_daemon.studio_parked_in_tray = false;
            chrome_state.is_minimized = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            return false;
        }
        let parked_hwnd = Self::park_to_tray();
        tray_daemon.studio_parked_in_tray = true;
        chrome_state.is_minimized = true;
        chrome_state.is_focused = false;
        chrome_state.last_action = None;
        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        if !parked_hwnd {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        }
        ctx.request_repaint();
        parked_hwnd
    }

    /// Parks the Studio window to the system tray when the CSD titlebar minimize action is triggered.
    pub fn park_on_titlebar_minimize(
        ctx: &egui::Context,
        chrome_state: &mut crate::chrome::CsdWindowState,
        tray_daemon: &mut crate::tray::SystemTrayDaemon,
    ) -> bool {
        if !desktop_integration_enabled() {
            return false;
        }
        if chrome_state.last_action == Some(crate::chrome::CsdAction::Minimize)
            && Self::park_to_tray()
        {
            tray_daemon.studio_parked_in_tray = true;
            chrome_state.is_minimized = true;
            chrome_state.is_focused = false;
            chrome_state.last_action = None;
            ctx.request_repaint();
            true
        } else {
            false
        }
    }

    /// Cloaks the Studio window prior to a live capture initiated from the topbar if the Studio window is currently visible.
    pub fn cloak_for_live_capture_if_visible() -> bool {
        let was_visible = Self::has_live_visible_window();
        if was_visible {
            let _ = Self::set_windows_cloaked_for_live_capture(true);
            std::thread::sleep(std::time::Duration::from_millis(30));
            let _ = Self::take_pre_captured_background_snapshot();
        }
        was_visible
    }

    /// Uncloaks the Studio window after a live capture session if `restore_after_session` is set, clearing the flag.
    pub fn uncloak_after_session_if_needed(restore_after_session: &mut bool) -> bool {
        if *restore_after_session {
            *restore_after_session = false;
            Self::set_windows_cloaked_for_live_capture(false)
        } else {
            false
        }
    }
}

#[cfg(all(target_os = "windows", not(test)))]
fn run_win32_hotkey_pump_worker(shared: std::sync::Arc<Win32HotkeyPumpShared>) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
    };
    use windows::Win32::UI::WindowsAndMessaging::PM_NOREMOVE;
    // Ensure the worker thread has an active Win32 message queue before calling `RegisterHotKey`.
    // SAFETY: `init_msg` is stack-allocated and `PeekMessageW` initializes the thread message queue.
    unsafe {
        let mut init_msg = MSG::default();
        let _ = PeekMessageW(&mut init_msg, None, 0, 0, PM_NOREMOVE);
    }

    let mut registered_ids: Vec<i32> = Vec::new();
    let mut local_bindings: Vec<(Win32HotkeyBinding, bool)> = Vec::new();
    let mut prev_async_down: Vec<bool> = Vec::new();
    let mut local_gen: u64 = 0;

    loop {
        let (should_shutdown, need_resync, desired, active) = {
            let guard = match shared.state.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            let (guard, _) = shared
                .cond
                .wait_timeout(guard, std::time::Duration::from_millis(5))
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            (
                guard.shutdown,
                guard.config_generation != local_gen,
                guard.desired_bindings.clone(),
                guard.active_registered,
            )
        };

        if should_shutdown {
            for id in registered_ids.drain(..) {
                // SAFETY: `id` was registered on this worker thread via `RegisterHotKey(None, id, ...)`.
                unsafe {
                    let _ = UnregisterHotKey(None, id);
                }
            }
            break;
        }

        if need_resync {
            for id in registered_ids.drain(..) {
                // SAFETY: `id` was registered on this worker thread via `RegisterHotKey(None, id, ...)`.
                unsafe {
                    let _ = UnregisterHotKey(None, id);
                }
            }
            local_bindings.clear();
            prev_async_down.clear();

            if active {
                for b in desired {
                    // SAFETY: Registers a thread-scoped hotkey on this worker thread's message queue.
                    let claimed = unsafe {
                        RegisterHotKey(
                            None,
                            b.hotkey_id,
                            HOT_KEY_MODIFIERS(b.win32_modifiers),
                            b.win32_vk,
                        )
                        .is_ok()
                    };
                    if claimed {
                        registered_ids.push(b.hotkey_id);
                    }
                    local_bindings.push((b, claimed));
                    prev_async_down.push(false);
                }
            }

            if let Ok(mut inner) = shared.state.lock() {
                local_gen = inner.config_generation;
                inner.applied_generation = local_gen;
            }
        }

        if !active || local_bindings.is_empty() {
            // SAFETY: Drains stale `WM_HOTKEY` messages from this worker thread's queue.
            unsafe {
                let mut msg = MSG::default();
                while PeekMessageW(&mut msg, None, WM_HOTKEY, WM_HOTKEY, PM_REMOVE).as_bool() {}
            }
            continue;
        }

        let mut triggered_now: Vec<HotkeyChord> = Vec::new();

        // 1. Drain OS-level `WM_HOTKEY` messages posted by `RegisterHotKey`.
        // SAFETY: `msg` is stack-allocated and drained from this worker thread's message queue.
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, WM_HOTKEY, WM_HOTKEY, PM_REMOVE).as_bool() {
                let hotkey_id = msg.wParam.0 as i32;
                if let Some((b, _)) = local_bindings.iter().find(|(b, _)| b.hotkey_id == hotkey_id)
                {
                    triggered_now.push(b.chord.clone());
                } else if let Some(decoded) = decode_win32_wm_hotkey_lparam(msg.lParam.0) {
                    triggered_now.push(decoded);
                }
            }
        }

        // 2. Rising-edge `GetAsyncKeyState` fallback for any binding that another process already claimed
        // (e.g. Windows Snipping Tool holding `VK_SNAPSHOT` / `PrintScreen`).
        // SAFETY: `GetAsyncKeyState` is a stateless Win32 input query.
        unsafe {
            let ctrl_down = (GetAsyncKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
            let alt_down = (GetAsyncKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0;
            let shift_down = (GetAsyncKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0;
            let win_down = ((GetAsyncKeyState(VK_LWIN.0 as i32) as u16 & 0x8000) != 0)
                || ((GetAsyncKeyState(VK_RWIN.0 as i32) as u16 & 0x8000) != 0);

            for (idx, (binding, os_claimed)) in local_bindings.iter().enumerate() {
                if *os_claimed {
                    continue;
                }
                let key_down = (GetAsyncKeyState(binding.win32_vk as i32) as u16 & 0x8000) != 0;
                let exact_mods = ctrl_down == binding.chord.ctrl
                    && alt_down == binding.chord.alt
                    && shift_down == binding.chord.shift
                    && win_down == binding.chord.win;
                let is_chord_down = key_down && exact_mods;
                let was_down = prev_async_down.get(idx).copied().unwrap_or(false);
                if let Some(slot) = prev_async_down.get_mut(idx) {
                    *slot = is_chord_down;
                }
                if is_chord_down && !was_down {
                    triggered_now.push(binding.chord.clone());
                }
            }
        }

        let forwarded_chords =
            ScrollCaptureEngine::route_hotkey_triggers_during_scroll_or_idle(triggered_now);
        if !forwarded_chords.is_empty() {
            let _ = Win32StudioWindowController::wake_minimized_window_if_needed();
            Win32StudioWindowController::prepare_background_capture_from_worker();
            if let Ok(mut inner) = shared.state.lock() {
                for chord in forwarded_chords {
                    inner.incoming_chords.push_back(chord);
                }
                if let Some(ctx) = &inner.repaint_ctx {
                    ctx.request_repaint();
                }
            }
        } else if let Some(hwnd) = Win32StudioWindowController::find_main_studio_hwnd() {
            // Capture snapshot acquisition above must precede this poll's park.
            // Recheck iconic state on the owner so stale duplicate observations
            // cannot re-park a window after a queued final restore.
            // SAFETY: `hwnd` is a discovered studio window handle for this process.
            if unsafe { IsIconic(hwnd).as_bool() } {
                let _ = Win32StudioWindowController::request_placement(
                    StudioPlacementIntent::ParkIfIconic,
                );
                if let Ok(inner) = shared.state.lock()
                    && let Some(ctx) = &inner.repaint_ctx
                {
                    ctx.request_repaint();
                }
            }
        }
    }
}

/// Resident global hotkey and system-tray capture daemon retiring external AutoHotkey scripts.
#[derive(Clone, Debug)]
pub struct GlobalHotkeyDaemon {
    pub config: HotkeyDaemonConfig,
    pub status: DaemonLifecycleStatus,
    pub printscreen_hijack_suppressed: bool,
    pub monitors: Vec<MonitorDescriptor>,
    pub last_wake_latency_ms: u64,
    pub triggered_events: Vec<DaemonCaptureEvent>,
    pub os_hotkeys_registered: bool,
    pub registered_bindings: Vec<Win32HotkeyBinding>,
    pub pending_os_chords: Vec<HotkeyChord>,
    pub last_registration_receipt: Option<Win32HotkeyRegistrationReceipt>,
    pub registration_generation: u64,
    pub unregistration_count: u64,
    os_pump: std::sync::Arc<Win32HotkeyPumpHandle>,
}

impl Default for GlobalHotkeyDaemon {
    fn default() -> Self {
        Self::new(HotkeyDaemonConfig::default(), DesktopTopology::enumerate_win32_monitors())
    }
}

impl GlobalHotkeyDaemon {
    pub fn new(config: HotkeyDaemonConfig, monitors: Vec<MonitorDescriptor>) -> Self {
        let printscreen_hijack_suppressed = config.suppress_windows_printscreen_hijack;
        let os_pump = Win32HotkeyPumpHandle::new();
        let mut daemon = Self {
            config,
            status: DaemonLifecycleStatus::RunningResident,
            printscreen_hijack_suppressed,
            monitors: if monitors.is_empty() {
                DesktopTopology::enumerate_win32_monitors()
            } else {
                monitors
            },
            last_wake_latency_ms: 2,
            triggered_events: Vec::new(),
            os_hotkeys_registered: false,
            registered_bindings: Vec::new(),
            pending_os_chords: Vec::new(),
            last_registration_receipt: None,
            registration_generation: 0,
            unregistration_count: 0,
            os_pump,
        };
        let _ = daemon.register_os_hotkeys();
        daemon
    }

    /// Constructs a `GlobalHotkeyDaemon` synchronized with `SoulSnipConfig`.
    pub fn from_soulsnip_config(
        config: &crate::config::SoulSnipConfig,
        monitors: Vec<MonitorDescriptor>,
    ) -> Self {
        Self::new(config.to_hotkey_daemon_config(), monitors)
    }

    /// Synchronizes hotkey bindings and default routing target from `SoulSnipConfig` and updates OS registrations.
    pub fn sync_from_soulsnip_config(&mut self, config: &crate::config::SoulSnipConfig) {
        self.config = config.to_hotkey_daemon_config();
        self.printscreen_hijack_suppressed = self.config.suppress_windows_printscreen_hijack;
        if self.is_suspended() {
            self.registered_bindings = build_win32_hotkey_bindings(&self.config);
        } else {
            let _ = self.register_os_hotkeys();
        }
    }

    /// Attaches an `egui::Context` wakeup handle so background OS hotkey triggers immediately wake `eframe`
    /// within the 20ms daemon launch budget.
    pub fn attach_repaint_wakeup(&mut self, ctx: egui::Context) {
        self.os_pump.set_repaint_ctx(ctx);
    }

    /// Registers all configured capture chords (including Shift-inverted variants and `PrintScreen`) with the
    /// OS-level Win32 global hotkey subsystem (`RegisterHotKey`).
    pub fn register_os_hotkeys(&mut self) -> Win32HotkeyRegistrationReceipt {
        let mut bindings = build_win32_hotkey_bindings(&self.config);
        let modal_suspended = self.is_suspended();

        if !desktop_integration_enabled() {
            self.os_hotkeys_registered = false;
            self.registered_bindings.clear();
            self.os_pump.sync_bindings(Vec::new(), false);
            let receipt = Win32HotkeyRegistrationReceipt {
                registered_count: 0,
                unregistered_count: 0,
                active_hotkey_ids: Vec::new(),
                modal_suspended,
                printscreen_bound: false,
            };
            self.last_registration_receipt = Some(receipt.clone());
            return receipt;
        }

        if modal_suspended {
            self.os_hotkeys_registered = false;
            self.os_pump.sync_bindings(Vec::new(), false);
            self.registered_bindings = bindings;
            let receipt = Win32HotkeyRegistrationReceipt {
                registered_count: 0,
                unregistered_count: self.registered_bindings.len(),
                active_hotkey_ids: Vec::new(),
                modal_suspended: true,
                printscreen_bound: false,
            };
            self.last_registration_receipt = Some(receipt.clone());
            return receipt;
        }

        for b in &mut bindings {
            b.is_registered_os = true;
        }
        let active_hotkey_ids: Vec<i32> = bindings.iter().map(|b| b.hotkey_id).collect();
        let printscreen_bound = bindings
            .iter()
            .any(|b| b.chord.key.eq_ignore_ascii_case("PrintScreen") && b.is_registered_os);

        self.os_hotkeys_registered = !bindings.is_empty();
        self.registration_generation = self.registration_generation.saturating_add(1);
        self.registered_bindings = bindings.clone();
        self.os_pump.sync_bindings(bindings, self.os_hotkeys_registered);

        let receipt = Win32HotkeyRegistrationReceipt {
            registered_count: active_hotkey_ids.len(),
            unregistered_count: 0,
            active_hotkey_ids,
            modal_suspended: false,
            printscreen_bound,
        };
        self.last_registration_receipt = Some(receipt.clone());
        receipt
    }

    /// Unregisters all active OS-level Win32 global hotkeys (`UnregisterHotKey`) and clears any pending queued chords.
    pub fn unregister_os_hotkeys(&mut self) -> Win32HotkeyRegistrationReceipt {
        let prev_active_count =
            self.registered_bindings.iter().filter(|b| b.is_registered_os).count();
        for b in &mut self.registered_bindings {
            b.is_registered_os = false;
        }
        self.os_hotkeys_registered = false;
        self.pending_os_chords.clear();
        self.unregistration_count = self.unregistration_count.saturating_add(1);
        self.os_pump.sync_bindings(Vec::new(), false);

        let receipt = Win32HotkeyRegistrationReceipt {
            registered_count: 0,
            unregistered_count: prev_active_count,
            active_hotkey_ids: Vec::new(),
            modal_suspended: self.is_suspended(),
            printscreen_bound: false,
        };
        self.last_registration_receipt = Some(receipt.clone());
        receipt
    }

    /// Starts or resumes the resident daemon loop and registers OS-level Win32 global hotkeys.
    pub fn start_resident(&mut self) {
        self.status = DaemonLifecycleStatus::RunningResident;
        self.printscreen_hijack_suppressed = self.config.suppress_windows_printscreen_hijack;
        let _ = self.register_os_hotkeys();
    }

    /// Stops the daemon and cleanly unregisters all OS-level Win32 global hotkeys.
    pub fn stop(&mut self) {
        self.status = DaemonLifecycleStatus::Stopped;
        let _ = self.unregister_os_hotkeys();
    }

    /// Suspends or resumes global hotkey hooks while a modal dialog or hotkey recorder is open.
    pub fn set_modal_suspension(&mut self, suspended: bool) {
        match (self.status, suspended) {
            (DaemonLifecycleStatus::RunningResident, true) => {
                self.status = DaemonLifecycleStatus::SuspendedForModal;
                let _ = self.unregister_os_hotkeys();
            }
            (DaemonLifecycleStatus::SuspendedForModal, false) => {
                self.status = DaemonLifecycleStatus::RunningResident;
                let _ = self.register_os_hotkeys();
            }
            _ => {}
        }
    }

    /// Returns `true` if global hotkey hooks are currently suspended.
    pub fn is_suspended(&self) -> bool {
        self.status != DaemonLifecycleStatus::RunningResident
    }

    /// Rebinds the hotkey for `mode` using `parse_and_normalize_hotkey` and refreshes OS registrations.
    pub fn rebind_hotkey(
        &mut self,
        mode: CaptureMode,
        spec: &str,
    ) -> Result<HotkeyChord, CaptureError> {
        let chord = parse_and_normalize_hotkey(spec)?;
        let canonical = format_canonical_hotkey(&chord);
        match mode {
            CaptureMode::RegionSnip => self.config.region_snip_base_key = canonical,
            CaptureMode::FullscreenSnip => self.config.fullscreen_snip_base_key = canonical,
            CaptureMode::ActiveMonitorSnip => self.config.active_monitor_base_key = canonical,
            CaptureMode::SingleWindow => self.config.single_window_hotkey = canonical,
            CaptureMode::ScrollingWindow | CaptureMode::ScrollbarAutoCapture => {
                self.config.scrolling_window_hotkey = canonical;
            }
        }
        if !self.is_suspended() {
            let _ = self.register_os_hotkeys();
        } else {
            self.registered_bindings = build_win32_hotkey_bindings(&self.config);
        }
        Ok(chord)
    }

    /// Queues an OS-level global hotkey chord (e.g. received while SoulSnip is unfocused or minimized)
    /// and requests an immediate UI repaint wakeup.
    pub fn queue_os_hotkey_chord(&mut self, chord: HotkeyChord) {
        if self.is_suspended() || !self.os_hotkeys_registered {
            return;
        }
        self.pending_os_chords.push(chord);
        self.os_pump.request_repaint_if_attached();
    }

    /// Parses `spec` and queues it as an OS-level global hotkey trigger.
    pub fn queue_os_hotkey_str(&mut self, spec: &str) -> Result<(), CaptureError> {
        let chord = parse_and_normalize_hotkey(spec)?;
        self.queue_os_hotkey_chord(chord);
        Ok(())
    }

    /// Processes a raw Win32 `WM_HOTKEY` message (`wParam = hotkey_id`, `lParam = MAKELPARAM(fsModifiers, vk)`)
    /// and emits a `DaemonCaptureEvent` when active and matched.
    pub fn handle_win32_wm_hotkey(
        &mut self,
        hotkey_id: i32,
        lparam: isize,
    ) -> Option<DaemonCaptureEvent> {
        if self.is_suspended() || !self.os_hotkeys_registered {
            return None;
        }
        let resolved_chord = self
            .registered_bindings
            .iter()
            .find(|b| b.hotkey_id == hotkey_id && b.is_registered_os)
            .map(|b| b.chord.clone())
            .or_else(|| decode_win32_wm_hotkey_lparam(lparam))?;
        self.handle_global_key_chord(&resolved_chord)
    }

    /// Drains all pending OS-level global hotkey triggers from the Win32 message pump and local queue,
    /// returning the resulting `DaemonCaptureEvent`s.
    pub fn poll_pending_events(&mut self) -> Vec<DaemonCaptureEvent> {
        let pumped = self.os_pump.drain_incoming_chords();
        self.pending_os_chords.extend(pumped);

        if ScrollCaptureEngine::is_live_scroll_session_active() {
            if !self.pending_os_chords.is_empty() {
                self.pending_os_chords.clear();
                ScrollCaptureEngine::request_live_scroll_finish();
            }
            return Vec::new();
        }

        if self.is_suspended() || !self.os_hotkeys_registered {
            self.pending_os_chords.clear();
            return Vec::new();
        }

        let drained: Vec<HotkeyChord> = self.pending_os_chords.drain(..).collect();
        let mut events = Vec::with_capacity(drained.len());
        for chord in drained {
            if let Some(ev) = self.handle_global_key_chord(&chord) {
                events.push(ev);
            }
        }
        events
    }

    /// Processes a normalized `HotkeyChord` and emits a `DaemonCaptureEvent` when active and matched.
    pub fn handle_global_key_chord(&mut self, chord: &HotkeyChord) -> Option<DaemonCaptureEvent> {
        if ScrollCaptureEngine::is_live_scroll_session_active() {
            ScrollCaptureEngine::request_live_scroll_finish();
            return None;
        }
        let (mode, routing_target) =
            route_capture_hotkey(chord, &self.config, self.is_suspended())?;
        let wake_latency_ms = self.last_wake_latency_ms.min(DAEMON_LAUNCH_BUDGET_MS);
        let event =
            DaemonCaptureEvent { mode, routing_target, chord: chord.clone(), wake_latency_ms };
        self.triggered_events.push(event.clone());
        Some(event)
    }

    /// Parses `spec` and routes it through `handle_global_key_chord`.
    pub fn handle_hotkey_str(
        &mut self,
        spec: &str,
    ) -> Result<Option<DaemonCaptureEvent>, CaptureError> {
        let chord = parse_and_normalize_hotkey(spec)?;
        Ok(self.handle_global_key_chord(&chord))
    }
}
