//! Top-level SoulSnip eframe application state, lifecycle, settings, and editor frame layout.

mod commands;
mod modals;
mod review_actions;
#[path = "app_tab_actions.rs"]
mod tab_actions;
mod tabs;

use tabs::effective_window_close_behavior;
pub use tabs::{CloseWindowDecision, DocumentSession, DocumentTabId, WorkspaceTabManager};

use egui::{
    CentralPanel, Color32, Frame, Margin, Panel, Pos2, Rect, RichText, Ui, Vec2, ViewportCommand,
};

#[cfg(test)]
use crate::audio::VoiceMemoAction;
use crate::audio::{RecordingStatus, VoiceMemoState};
use crate::canvas::{CanvasState, render_canvas_workspace};
#[cfg(test)]
use crate::capture::CaptureRoutingTarget;
use crate::capture::{
    DesktopTopology, GlobalHotkeyDaemon, SnipOverlayOutcome, SnipOverlayState,
    SnipSelectionPurpose, Win32StudioWindowController, render_snip_overlay_viewport,
};
use crate::chrome::CsdWindowChrome;
use crate::clipboard::ClipboardPipeline;
use crate::config::{
    ConfigError, PortablePathRouter, SoulSnipConfig, WindowCloseBehavior, load_or_init_config,
    resolve_portable_paths, save_config_to_path,
};
use crate::review_margin::{
    ReviewMarginState, clamp_margin_width, paint_review_margin_tethers,
    render_review_margin_panel_with_voice_memos_and_config_status,
};
use crate::security::AirGapSecurityGuard;
pub use crate::smart_png::{ExportCoordinator, QuickCopyExportReceipt};
use crate::theme::apply_soulsnip_theme;
use crate::topbar::{CanvasTool, TopBarCommand, is_point_in_interactive_rects};
use crate::tray::SystemTrayDaemon;
#[cfg(test)]
use crate::tray::{TrayClickKind, TrayDaemonAction};

/// Root application state for SoulSnip-Rust.
pub struct SoulSnipApp {
    /// Last export or clipboard outcome, shown until dismissed by the user.
    pub export_notice: Option<String>,
    #[cfg(test)]
    save_as_selection: Option<std::path::PathBuf>,
    #[cfg(test)]
    open_document_selection: Option<std::path::PathBuf>,
    /// Per-app native confirmation seam for headless lifecycle tests.
    #[cfg(test)]
    native_parked_override: Option<bool>,
    pub settings: Option<crate::settings::SettingsDialog>,
    pub settings_notice: Option<String>,
    pub chrome: CsdWindowChrome,
    pub tabs: WorkspaceTabManager,
    pub snip_overlay: SnipOverlayState,
    pub hotkey_daemon: GlobalHotkeyDaemon,
    pub config: SoulSnipConfig,
    pub path_router: PortablePathRouter,
    pub clipboard: ClipboardPipeline,
    pub security_guard: AirGapSecurityGuard,
    pub tray_daemon: SystemTrayDaemon,
    pub processed_topbar_commands: usize,
    pub theme_initialized: bool,
    pub rendered_frames: u64,
    pub paste_triggered_on_key_down: bool,
    pub pending_clipboard_flush: bool,
    pub quick_guide_open: bool,
    pub about_dialog_open: bool,
    pub last_about_dialog_rect: Option<Rect>,
    pub last_about_donate_button_rect: Option<Rect>,
    pub last_about_close_button_rect: Option<Rect>,
    pub last_support_url_result:
        Option<Result<crate::security::SupportUrlOpenReceipt, crate::security::SecurityError>>,
    pub close_prompt_open: bool,
    pub close_prompt_remember_choice: bool,
    pub close_confirmed_quit: bool,
    pub last_close_window_decision: Option<CloseWindowDecision>,
    pub last_close_prompt_dialog_rect: Option<Rect>,
    pub last_close_keep_running_button_rect: Option<Rect>,
    pub last_close_quit_button_rect: Option<Rect>,
    pub last_close_cancel_button_rect: Option<Rect>,
    pub last_close_remember_checkbox_rect: Option<Rect>,
    /// Ephemeral failure to save the application microphone preference.
    pub microphone_config_save_error: Option<String>,
}

impl Default for SoulSnipApp {
    fn default() -> Self {
        let app_root = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
        let path_router = resolve_portable_paths(&app_root, None);
        let config = SoulSnipConfig::for_router(&path_router);
        let mut tray_daemon = SystemTrayDaemon::from_config(&config);
        let hotkey_daemon = GlobalHotkeyDaemon::from_soulsnip_config(
            &config,
            DesktopTopology::enumerate_win32_monitors(),
        );
        tray_daemon.sync_from_hotkey_daemon(&hotkey_daemon);
        let canvas = CanvasState::default();
        let tabs = WorkspaceTabManager::new(canvas, false);
        let mut app = Self::from_runtime(
            config,
            path_router,
            tabs,
            hotkey_daemon,
            tray_daemon,
            ClipboardPipeline::new_simulated(),
            false,
        );
        app.sync_scroll_capture_bounds_from_config();
        app.tabs.sync_active_tab_metadata(&mut app.chrome);
        app
    }
}

impl SoulSnipApp {
    fn from_runtime(
        config: SoulSnipConfig,
        path_router: PortablePathRouter,
        tabs: WorkspaceTabManager,
        hotkey_daemon: GlobalHotkeyDaemon,
        tray_daemon: SystemTrayDaemon,
        clipboard: ClipboardPipeline,
        theme_initialized: bool,
    ) -> Self {
        Self {
            export_notice: None,
            #[cfg(test)]
            save_as_selection: None,
            #[cfg(test)]
            open_document_selection: None,
            #[cfg(test)]
            native_parked_override: None,
            chrome: CsdWindowChrome::default(),
            tabs,
            snip_overlay: SnipOverlayState::default(),
            hotkey_daemon,
            security_guard: AirGapSecurityGuard::from_config(&config),
            config,
            path_router,
            clipboard,
            tray_daemon,
            processed_topbar_commands: 0,
            theme_initialized,
            rendered_frames: 0,
            paste_triggered_on_key_down: false,
            pending_clipboard_flush: false,
            quick_guide_open: false,
            about_dialog_open: false,
            last_about_dialog_rect: None,
            last_about_donate_button_rect: None,
            last_about_close_button_rect: None,
            last_support_url_result: None,
            close_prompt_open: false,
            close_prompt_remember_choice: false,
            close_confirmed_quit: false,
            last_close_window_decision: None,
            last_close_prompt_dialog_rect: None,
            last_close_keep_running_button_rect: None,
            last_close_quit_button_rect: None,
            last_close_cancel_button_rect: None,
            last_close_remember_checkbox_rect: None,
            microphone_config_save_error: None,
            settings: None,
            settings_notice: None,
        }
    }

    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        apply_soulsnip_theme(&cc.egui_ctx);
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(std::path::Path::to_path_buf))
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| std::path::PathBuf::from("."));
        let (mut config, path_router) = load_or_init_config(&exe_dir, None).unwrap_or_else(|_| {
            let router = resolve_portable_paths(&exe_dir, None);
            (SoulSnipConfig::for_router(&router), router)
        });
        let mut canvas = CanvasState::default();
        canvas.bypass_empty_manifest_notes = config.bypass_empty_manifest_notes;
        let mut initial_has_content = false;
        let mut recovery_candidate = None;
        if let Some(cli_arg) = std::env::args_os().nth(1) {
            let candidate = std::path::PathBuf::from(cli_arg);
            if candidate.is_file() {
                match canvas.import_smart_png_from_file(&candidate) {
                    Ok(_) => initial_has_content = true,
                    Err(error) => {
                        if crate::review_documents::previous_recovery_available(&candidate) {
                            recovery_candidate = Some((candidate, error.to_string()));
                        }
                    }
                }
            }
        }
        if let Some(workspace) = &canvas.review_workspace {
            workspace.restore_export_settings(&mut config);
        }
        let mut tray_daemon = SystemTrayDaemon::from_config(&config);
        let mut hotkey_daemon = GlobalHotkeyDaemon::from_soulsnip_config(
            &config,
            DesktopTopology::enumerate_win32_monitors(),
        );
        hotkey_daemon.attach_repaint_wakeup(cc.egui_ctx.clone());
        tray_daemon.attach_repaint_wakeup(cc.egui_ctx.clone());
        tray_daemon.sync_from_hotkey_daemon(&hotkey_daemon);
        let tabs = WorkspaceTabManager::new(canvas, initial_has_content);

        let mut app = Self::from_runtime(
            config,
            path_router,
            tabs,
            hotkey_daemon,
            tray_daemon,
            ClipboardPipeline::new_win32_native(),
            true,
        );
        if let Some((path, error)) = recovery_candidate {
            app.tabs.review_margin.review_recovery_path = Some(path);
            app.tabs.review_margin.review_document_error = Some(error);
        }
        app.sync_scroll_capture_bounds_from_config();
        app.tabs.sync_active_tab_metadata(&mut app.chrome);
        app
    }

    /// Initializes a `SoulSnipApp` rooted at `app_root`, resolving `.portable` mode and loading or creating `config.ini`.
    pub fn with_portable_root(
        app_root: &std::path::Path,
        user_appdata_fallback: Option<&std::path::Path>,
    ) -> Result<Self, ConfigError> {
        let (config, path_router) = load_or_init_config(app_root, user_appdata_fallback)?;
        let mut app = Self::default();
        app.tabs.active_session_mut().canvas.bypass_empty_manifest_notes =
            config.bypass_empty_manifest_notes;
        app.security_guard = AirGapSecurityGuard::from_config(&config);
        app.tray_daemon = SystemTrayDaemon::from_config(&config);
        app.hotkey_daemon.sync_from_soulsnip_config(&config);
        app.tray_daemon.sync_from_hotkey_daemon(&app.hotkey_daemon);
        app.config = config;
        app.path_router = path_router;
        app.sync_scroll_capture_bounds_from_config();
        app.tabs.sync_active_tab_metadata(&mut app.chrome);
        Ok(app)
    }

    pub fn open_settings(&mut self, ctx: &egui::Context) {
        if self.close_prompt_open
            || self.snip_overlay.is_active()
            || self
                .tabs
                .sessions
                .iter()
                .any(|s| matches!(s.voice_memo.status_recording, RecordingStatus::Recording { .. }))
        {
            self.settings_notice =
                Some("Stop recording or finish capture before opening Settings.".into());
            return;
        }
        let session = self.tabs.active_session_mut();
        session.canvas.cancel_active_drag();
        session.canvas.close_context_menu();
        session.canvas.active_callout_editor_id = None;
        session.review_margin.cancel_pending_comment_focus();
        session.review_margin.active_editor_id = None;
        session.review_margin.overview_editor_active = false;
        session.review_margin.name_editor_active = false;
        ctx.memory_mut(|m| {
            if let Some(id) = m.focused() {
                m.surrender_focus(id);
            }
        });
        self.chrome.topbar.active_menu = None;
        self.chrome.topbar.active_menu_group = None;
        self.chrome.topbar.active_submenu = None;
        self.quick_guide_open = false;
        self.chrome.topbar.quick_guide_open = false;
        self.about_dialog_open = false;
        self.chrome.topbar.about_dialog_open = false;
        self.settings = Some(crate::settings::SettingsDialog::new(&self.config));
        self.hotkey_daemon.set_modal_suspension(true);
    }

    pub fn cancel_settings(&mut self, ctx: &egui::Context) {
        self.settings = None;
        ctx.memory_mut(|m| {
            if let Some(id) = m.focused() {
                m.surrender_focus(id);
            }
        });
        self.hotkey_daemon.set_modal_suspension(false);
        self.sync_tray_runtime_config();
    }

    pub fn save_settings(&mut self, ctx: &egui::Context) -> Result<(), String> {
        if self.snip_overlay.is_active()
            || self
                .tabs
                .sessions
                .iter()
                .any(|s| matches!(s.voice_memo.status_recording, RecordingStatus::Recording { .. }))
        {
            return Err("Stop recording or finish capture before saving Settings.".into());
        }
        let dialog = self.settings.as_ref().ok_or("Settings is not open")?;
        if dialog.original != self.config {
            return Err("Settings changed elsewhere. Cancel and reopen Settings to review the latest values.".into());
        }
        let next = dialog.validated(&self.path_router)?;
        save_config_to_path(&next, &self.path_router.config_file_path)
            .map_err(|e| e.to_string())?;
        self.config = next;
        // Shortcut rebinding is deferred until restart. Current daemon strings remain authoritative.
        self.hotkey_daemon.config.default_target = self.config.default_capture_target;
        self.security_guard.sync_from_config(&self.config);
        self.sync_tray_runtime_config();
        self.sync_audio_input_preference();
        self.sync_scroll_capture_bounds_from_config();
        self.snip_overlay.loupe_magnification = self.config.loupe_magnification;
        for session in &mut self.tabs.sessions {
            session.canvas.bypass_empty_manifest_notes = self.config.bypass_empty_manifest_notes;
        }
        self.settings_notice = Some(if self.shortcuts_restart_pending() {
            "Settings saved. Restart SoulSnip to activate the saved shortcuts. Current shortcuts remain active.".into()
        } else {
            "Settings saved.".into()
        });
        self.cancel_settings(ctx);
        Ok(())
    }

    /// Derived runtime projection: saved preferences plus the daemon bindings still in use.
    fn active_runtime_config(&self) -> SoulSnipConfig {
        let mut runtime = self.config.clone();
        runtime.sync_hotkeys_from_daemon(&self.hotkey_daemon.config);
        runtime
    }

    fn sync_tray_runtime_config(&mut self) {
        let runtime = self.active_runtime_config();
        self.tray_daemon.sync_from_config(&runtime);
        self.tray_daemon.sync_from_hotkey_daemon(&self.hotkey_daemon);
    }

    fn shortcuts_restart_pending(&self) -> bool {
        self.config.region_hotkey != self.hotkey_daemon.config.region_snip_base_key
            || self.config.window_hotkey != self.hotkey_daemon.config.single_window_hotkey
            || self.config.scroll_hotkey != self.hotkey_daemon.config.scrolling_window_hotkey
    }

    fn render_settings(&mut self, ctx: &egui::Context) {
        let inventory = self.tabs.active_session().voice_memo.input_devices().clone();
        let pending = self.shortcuts_restart_pending();
        let Some(dialog) = &mut self.settings else {
            return;
        };
        match dialog.render(ctx, &inventory, pending) {
            crate::settings::SettingsAction::Save => {
                if let Err(err) = self.save_settings(ctx)
                    && let Some(dialog) = &mut self.settings
                {
                    dialog.error = Some(err);
                }
            }
            crate::settings::SettingsAction::Cancel => self.cancel_settings(ctx),
            crate::settings::SettingsAction::RefreshAudio => {
                self.tabs.active_session_mut().voice_memo.refresh_input_devices();
                self.sync_audio_input_preference();
            }
            crate::settings::SettingsAction::None => {}
        }
    }

    /// Opens the in-app `Quick Guide` modal surface.
    pub fn open_quick_guide(&mut self) {
        self.close_about_dialog();
        self.quick_guide_open = true;
        self.chrome.topbar.quick_guide_open = true;
    }

    /// Closes the in-app `Quick Guide` modal surface.
    pub fn close_quick_guide(&mut self) {
        self.quick_guide_open = false;
        self.chrome.topbar.quick_guide_open = false;
    }

    /// Opens the in-app `About SoulSnip` / `Support & Donate` modal surface.
    pub fn open_about_dialog(&mut self) {
        self.close_quick_guide();
        self.about_dialog_open = true;
        self.chrome.topbar.about_dialog_open = true;
    }

    /// Closes the in-app `About SoulSnip` / `Support & Donate` modal surface.
    pub fn close_about_dialog(&mut self) {
        self.about_dialog_open = false;
        self.chrome.topbar.about_dialog_open = false;
        self.last_about_dialog_rect = None;
        self.last_about_donate_button_rect = None;
        self.last_about_close_button_rect = None;
    }

    /// Intercepts a Studio window close request (from the CSD `x` button, `File -> Exit`, `Alt+F4`,
    /// or an OS `viewport().close_requested()` event) and evaluates `self.config.window_close_behavior`.
    pub fn request_window_close(&mut self, ctx: &egui::Context) -> CloseWindowDecision {
        ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        self.chrome.topbar.active_menu = None;
        self.chrome.topbar.active_menu_group = None;
        self.chrome.topbar.menu_keyboard_index = None;
        self.chrome.topbar.active_submenu = None;
        self.chrome.topbar.open_dropdown_rect = None;

        match effective_window_close_behavior(
            self.config.window_close_behavior,
            crate::capture::desktop_integration_enabled(),
        ) {
            WindowCloseBehavior::Ask => {
                self.close_prompt_open = true;
                self.close_confirmed_quit = false;
                let decision = CloseWindowDecision::PromptOpened;
                self.last_close_window_decision = Some(decision);
                decision
            }
            WindowCloseBehavior::KeepRunningInTray => self.confirm_keep_running_in_tray(ctx, false),
            WindowCloseBehavior::QuitApplication => self.confirm_quit_application(ctx, false),
        }
    }

    /// Confirms keeping SoulSnip running in the system tray on window close, optionally persisting
    /// `WindowCloseBehavior::KeepRunningInTray` when `remember_choice` is `true`.
    pub fn confirm_keep_running_in_tray(
        &mut self,
        ctx: &egui::Context,
        remember_choice: bool,
    ) -> CloseWindowDecision {
        if !crate::capture::desktop_integration_enabled() {
            return self.confirm_quit_application(ctx, false);
        }
        self.close_prompt_open = false;
        self.close_confirmed_quit = false;
        self.clear_close_prompt_rects();
        if remember_choice {
            self.config.window_close_behavior = WindowCloseBehavior::KeepRunningInTray;
            self.persist_quick_export_config();
        }
        let _ = Win32StudioWindowController::park_viewport_to_tray(
            ctx,
            &mut self.chrome.state,
            &mut self.tray_daemon,
        );
        let decision = CloseWindowDecision::ParkedInTray;
        self.last_close_window_decision = Some(decision);
        decision
    }

    /// Confirms quitting SoulSnip completely, stopping background daemons, emitting `ViewportCommand::Close`,
    /// and optionally persisting `WindowCloseBehavior::QuitApplication` when `remember_choice` is `true`.
    pub fn confirm_quit_application(
        &mut self,
        ctx: &egui::Context,
        remember_choice: bool,
    ) -> CloseWindowDecision {
        self.close_prompt_open = false;
        self.close_confirmed_quit = true;
        self.clear_close_prompt_rects();
        if remember_choice {
            self.config.window_close_behavior = WindowCloseBehavior::QuitApplication;
            self.persist_quick_export_config();
        }
        self.hotkey_daemon.stop();
        self.tray_daemon.sync_from_hotkey_daemon(&self.hotkey_daemon);
        self.tray_daemon.is_registered = false;
        ctx.send_viewport_cmd(ViewportCommand::Close);
        let decision = CloseWindowDecision::QuitApplication;
        self.last_close_window_decision = Some(decision);
        decision
    }

    /// Dismisses the close confirmation modal without parking or quitting.
    pub fn close_window_close_prompt(&mut self) {
        self.close_prompt_open = false;
        self.clear_close_prompt_rects();
        self.last_close_window_decision = Some(CloseWindowDecision::Cancelled);
    }

    fn clear_close_prompt_rects(&mut self) {
        self.last_close_prompt_dialog_rect = None;
        self.last_close_keep_running_button_rect = None;
        self.last_close_quit_button_rect = None;
        self.last_close_cancel_button_rect = None;
        self.last_close_remember_checkbox_rect = None;
    }

    /// Attempts to open the configured Support & Donate URL (`SoulSnipConfig::support_donate_url`),
    /// strictly enforcing `AirGapSecurityGuard`.
    pub fn open_support_and_donate_link(
        &mut self,
    ) -> Result<crate::security::SupportUrlOpenReceipt, crate::security::SecurityError> {
        self.security_guard.sync_from_config(&self.config);
        let url = self.config.support_donate_url().to_owned();
        let result = crate::security::open_support_donate_url(&mut self.security_guard, &url);
        self.last_support_url_result = Some(result.clone());
        result
    }

    /// Propagates the application microphone preference and protects active recordings.
    fn sync_audio_input_preference(&mut self) {
        let inventory = self.tabs.active_session().voice_memo.input_devices().clone();
        let any_recording = self.tabs.sessions.iter().any(|session| {
            matches!(session.voice_memo.status_recording, RecordingStatus::Recording { .. })
        });
        for session in &mut self.tabs.sessions {
            session.voice_memo.sync_input_devices(&inventory);
            session.voice_memo.sync_input_preference(
                self.config.preferred_audio_input_id.as_deref(),
                any_recording,
            );
        }
    }

    /// Applies scrolling capture slice/height bounds from `self.config` onto `self.snip_overlay`.
    fn sync_scroll_capture_bounds_from_config(&mut self) {
        self.snip_overlay.scrolling_capture_config.max_slices =
            self.config.max_scroll_slices.clamp(2, 128);
        self.snip_overlay.scrolling_capture_config.max_stitch_height_px =
            self.config.max_scroll_height_px.clamp(256, 32_768);
    }

    /// Synchronizes `self.tray_daemon` from the canonical `self.config` and persists `config.ini` when present.
    fn persist_quick_export_config(&mut self) {
        self.sync_tray_runtime_config();
        if self.path_router.config_file_path.is_file() {
            let _ = save_config_to_path(&self.config, &self.path_router.config_file_path);
        }
    }

    fn persist_audio_input_preference(&mut self) -> Result<(), ConfigError> {
        let result = save_config_to_path(&self.config, &self.path_router.config_file_path);
        self.microphone_config_save_error = result.as_ref().err().map(|error| {
            format!(
                "Microphone changed for this session, but could not save the preference: {error}"
            )
        });
        result
    }

    /// Updates the destination folder for saved captures and exported manifests on the canonical
    /// `self.config`, enforcing portable path containment when in `.portable` mode and persisting to `config.ini`.
    pub fn set_destination_directory(&mut self, dir: std::path::PathBuf) {
        if let Err(error) = crate::config::config_directory_text(&dir) {
            self.settings_notice = Some(format!("Destination unchanged: {error}"));
            return;
        }
        let mut next = self.config.clone();
        next.set_destination_directory(dir, Some(&self.path_router));
        if self.path_router.config_file_path.is_file()
            && let Err(error) = save_config_to_path(&next, &self.path_router.config_file_path)
        {
            self.settings_notice = Some(format!("Destination unchanged: {error}"));
            return;
        }
        self.config = next;
        self.sync_tray_runtime_config();
    }

    /// Executes the 1-Click Quick Copy / Export action via [`ExportCoordinator::execute_quick_copy_export`],
    /// reading Quick Export settings directly from the canonical `self.config`.
    pub fn execute_quick_copy_export(
        &mut self,
    ) -> Result<QuickCopyExportReceipt, crate::smart_png::SmartPngError> {
        if matches!(
            self.tabs.active_session().voice_memo.status_recording,
            RecordingStatus::Recording { .. }
        ) {
            return Err(crate::smart_png::SmartPngError::IoError(
                "Finish recording before saving or changing review documents.".into(),
            ));
        }
        let session = self.tabs.active_session_mut();
        let receipt = ExportCoordinator::execute_quick_copy_export(
            &mut session.canvas,
            &mut session.review_margin,
            &mut self.config,
            &self.path_router,
            &mut self.clipboard,
        )?;
        self.sync_tray_runtime_config();
        Ok(receipt)
    }

    #[cfg(any(not(target_os = "windows"), test))]
    fn copy_prompt_bundle_as_files(
        &mut self,
    ) -> Result<QuickCopyExportReceipt, crate::smart_png::SmartPngError> {
        if matches!(
            self.tabs.active_session().voice_memo.status_recording,
            RecordingStatus::Recording { .. }
        ) {
            return Err(crate::smart_png::SmartPngError::IoError(
                "Finish recording before saving or changing review documents.".into(),
            ));
        }
        if self
            .tabs
            .active_session_mut()
            .review_margin
            .drain_pending_config_actions(&mut self.config)
        {
            self.persist_quick_export_config();
        }
        let mut export_config = self.config.clone();
        export_config.set_quick_clip_mode(crate::config::QuickClipMode::Files);
        let session = self.tabs.active_session_mut();
        ExportCoordinator::execute_quick_copy_export(
            &mut session.canvas,
            &mut session.review_margin,
            &mut export_config,
            &self.path_router,
            &mut self.clipboard,
        )
    }

    fn open_selected_document_path(
        &mut self,
        path: &std::path::Path,
        viewport_rect: Rect,
    ) -> Result<(), String> {
        if matches!(
            self.tabs.active_session().voice_memo.status_recording,
            RecordingStatus::Recording { .. }
        ) {
            return Err("Finish recording before opening another document.".into());
        }
        // Decode and validate the selected document before changing the open session.
        let mut canvas = CanvasState::default();
        canvas.bypass_empty_manifest_notes = self.config.bypass_empty_manifest_notes;
        if let Some(managed) =
            crate::review_documents::open_managed(path).map_err(|error| error.to_string())?
        {
            canvas = managed;
        } else {
            use crate::smart_png::{MAX_PNG_INPUT_BYTES, SmartPngError};
            use std::io::Read;

            #[cfg(windows)]
            let is_wic_raster = path.extension().and_then(|e| e.to_str()).is_some_and(|ext| {
                matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "jpg" | "jpeg" | "webp" | "bmp" | "gif" | "tif" | "tiff"
                )
            });
            #[cfg(not(windows))]
            let is_wic_raster = false;

            if !is_wic_raster {
                crate::smart_png::validate_standard_png_filename(path)
                    .map_err(|error| error.to_string())?;
            }
            // Apply the same encoded-input cap as the Smart PNG file importer,
            // including a bounded read in case the file grows after metadata().
            let file = std::fs::File::open(path).map_err(|error| error.to_string())?;
            let metadata = file.metadata().map_err(|error| error.to_string())?;
            if !metadata.is_file() || metadata.len() > MAX_PNG_INPUT_BYTES as u64 {
                return Err(
                    SmartPngError::ImportLimitExceeded("PNG input bytes".into()).to_string()
                );
            }
            let mut bytes = Vec::new();
            file.take(MAX_PNG_INPUT_BYTES as u64 + 1)
                .read_to_end(&mut bytes)
                .map_err(|error| error.to_string())?;
            if bytes.len() > MAX_PNG_INPUT_BYTES {
                return Err(
                    SmartPngError::ImportLimitExceeded("PNG input bytes".into()).to_string()
                );
            }
            if is_wic_raster {
                #[cfg(windows)]
                {
                    let image = crate::file_dialog::decode_wic_raster_image(&bytes)?;
                    canvas.load_captured_image(image, None);
                    let stem = path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or("imported");
                    canvas.document_name = format!("{stem}.png");
                    canvas.last_saved_path = None;
                }
            } else {
                match canvas.import_smart_png(&bytes) {
                    Ok(_) => {}
                    Err(SmartPngError::MissingStateChunk) => {
                        let receipt = crate::smart_png::inspect_smart_png_container(&bytes)
                            .map_err(|error| error.to_string())?;
                        if receipt.has_version_chunk
                            || receipt.has_state_itxt
                            || receipt.has_state_ztxt
                            || receipt.has_manifest_itxt
                            || receipt.has_manifest_ztxt
                            || receipt.has_audio_itxt
                            || receipt.has_audio_ztxt
                        {
                            return Err(SmartPngError::MissingStateChunk.to_string());
                        }
                        let image = crate::smart_png::decode_color_image_from_png(&bytes)
                            .map_err(|error| error.to_string())?;
                        canvas.load_captured_image(image, None);
                        canvas.document_name =
                            path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    }
                    Err(error) => return Err(error.to_string()),
                }
                canvas.last_saved_path = Some(crate::config::strip_verbatim_prefix(path));
            }
        }
        canvas.viewport.fit_to_viewport(viewport_rect, 24.0);
        let title = path.file_name().and_then(|name| name.to_str());
        if !self.tabs.active_tab_is_populated() {
            let session = self.tabs.active_session_mut();
            session.voice_memo.stop_all_streams();
            session.canvas = canvas;
            session.review_margin = ReviewMarginState::new(session.review_margin.width);
            session.review_margin.refresh_autoname(title);
            session.restore_image_name();
            session.has_user_content = true;
            session.active_tool = CanvasTool::Select;
        } else {
            if !self.tabs.active_session_mut().prepare_managed_leave(&self.config) {
                return Err(self
                    .tabs
                    .active_session()
                    .review_margin
                    .review_document_error
                    .clone()
                    .unwrap_or_else(|| {
                        "Resolve the current review document before opening another image.".into()
                    }));
            }
            let incoming = self.tabs.open_new_tab_with_canvas(
                canvas,
                title,
                &mut self.chrome,
                &mut self.config,
            );
            if self.tabs.active_tab_id() != incoming {
                return Err("The imported image was retained in a pending tab. Resolve the current save conflict, then select that tab.".into());
            }
        }
        if let Some(workspace) = &self.tabs.active_session().canvas.review_workspace {
            workspace.restore_export_settings(&mut self.config);
        }
        self.tabs.sync_active_tab_metadata(&mut self.chrome);
        Ok(())
    }

    fn process_pending_review_exports(&mut self, ctx: &egui::Context) {
        self.process_review_document_actions(ctx);
        if self.tabs.active_session().review_margin.prompt_copy_requested {
            self.tabs.active_session_mut().review_margin.prompt_copy_requested = false;
            self.execute_single_topbar_command(ctx, TopBarCommand::CopyPromptOnly, Rect::NOTHING);
            ctx.request_repaint();
        }
        if !self.tabs.active_session().review_margin.quick_copy_requested {
            return;
        }
        self.tabs.active_session_mut().review_margin.quick_copy_requested = false;
        match self.execute_quick_copy_export() {
            Ok(receipt) => {
                self.pending_clipboard_flush |= receipt.clipboard_receipt.is_some();
                self.export_notice = Some(match receipt.clip_mode {
                    crate::config::QuickClipMode::SmartPng => {
                        format!("Copied SmartPNG: {}", receipt.saved_png_path.display())
                    }
                    crate::config::QuickClipMode::Files => format!(
                        "Copied PNG and Markdown: {} and {}",
                        receipt.saved_png_path.display(),
                        receipt
                            .saved_md_path
                            .as_ref()
                            .map(|path| path.display().to_string())
                            .unwrap_or_default()
                    ),
                    crate::config::QuickClipMode::Path => {
                        if let Some(path) = &receipt.saved_md_path {
                            format!("Copied Markdown path: {}", path.display())
                        } else {
                            format!("Copied image path: {}", receipt.saved_png_path.display())
                        }
                    }
                });
            }
            Err(error) => {
                if error.to_string().contains("Image changed")
                    || error.to_string().contains("image for this document")
                {
                    self.tabs.active_session_mut().review_margin.review_image_update_required =
                        true;
                }
                self.tabs.active_session_mut().review_margin.review_document_error =
                    Some(error.to_string());
                self.export_notice = Some(format!("Export failed: {error}"));
            }
        }
        ctx.request_repaint();
    }

    fn refresh_review_image_status(&mut self) {
        let session = self.tabs.active_session_mut();
        let Some(workspace) = &session.canvas.review_workspace else {
            return;
        };
        if workspace.active().is_none() || session.canvas.drag_mode.is_some() {
            return;
        }
        let checkpoint = (
            session.canvas.history.change_revision(),
            session.canvas.history.redo_count(),
            self.config.composite_export,
            self.config.image_optimization,
            [
                session.canvas.viewport.image_size.x as usize,
                session.canvas.viewport.image_size.y as usize,
            ],
            workspace.generation,
        );
        if session.review_margin.review_image_checkpoint != Some(checkpoint) {
            session.review_margin.review_image_update_required =
                workspace.image_update_needed(&session.canvas, &self.config);
            session.review_margin.review_image_checkpoint = Some(checkpoint);
        }
    }

    fn report_clipboard_result(
        &mut self,
        result: Result<crate::clipboard::ClipboardReceipt, crate::clipboard::ClipboardError>,
    ) {
        match result {
            Ok(_) => {
                self.pending_clipboard_flush = true;
                self.export_notice = Some("Copied to clipboard.".into());
            }
            Err(error) => self.export_notice = Some(format!("Copy failed: {error}")),
        }
    }

    fn poll_clipboard_results(&mut self) {
        for result in self.clipboard.poll_completed_receipts() {
            self.report_clipboard_result(result);
        }
    }

    fn suggested_save_path(&self) -> std::path::PathBuf {
        let session = self.tabs.active_session();
        session.canvas.last_saved_path.clone().unwrap_or_else(|| {
            let base =
                crate::config::sanitize_filename_component(&session.review_margin.export_base_name);
            let name = if base.is_empty() { session.canvas.document_name.clone() } else { base };
            self.config
                .destination_directory()
                .join(crate::smart_png::ensure_standard_png_filename(&name))
        })
    }

    fn save_active_document(&mut self, standalone: Option<&std::path::Path>) {
        if let (Some(path), Some(workspace)) =
            (standalone, self.tabs.canvas.review_workspace.as_ref())
            && path
                .parent()
                .and_then(|parent| parent.canonicalize().ok())
                .zip(workspace.directory())
                .is_some_and(|(parent, root)| parent.starts_with(root))
        {
            self.export_notice = Some("Save As must use a location outside the managed workspace. Use Save to update owned files.".into());
            return;
        }
        if standalone.is_some_and(|path| path.exists()) {
            self.export_notice = Some(
                "Save As requires a new standalone filename; existing files are protected.".into(),
            );
            return;
        }
        let session = self.tabs.active_session_mut();
        if matches!(session.voice_memo.status_recording, RecordingStatus::Recording { .. }) {
            self.export_notice = Some("Finish recording before saving a review document.".into());
            return;
        }
        let result = (|| {
            ExportCoordinator::save_review_document(
                &mut session.canvas,
                &mut session.review_margin,
                &self.config,
                &mut self.clipboard,
            )?;
            let (managed_path, bytes) =
                session.canvas.review_workspace.as_ref().unwrap().active_smart_png()?;
            session.canvas.last_saved_path = Some(managed_path.clone());
            session.canvas.last_saved_smart_png = Some(bytes);
            session.canvas.document_name =
                session.canvas.review_workspace.as_ref().unwrap().image_name().unwrap_or_else(
                    || managed_path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
                );
            session.canvas.history.mark_saved();
            session.canvas.is_dirty = false;
            if let Some(path) = standalone {
                let mut copy = session.canvas.clone();
                ExportCoordinator::export_smart_png_with_auto_copy(
                    &mut copy,
                    path,
                    None,
                    &self.config,
                    &mut self.clipboard,
                    false,
                )
                .map_err(|error| {
                    crate::smart_png::SmartPngError::IoError(format!(
                        "Document saved; standalone export failed: {error}"
                    ))
                })?;
                Ok::<_, crate::smart_png::SmartPngError>(path.to_path_buf())
            } else {
                let baked = session.canvas.bake_redacted_image();
                let md =
                    session.review_margin.last_exported_manifest.as_ref().and_then(|outcome| {
                        match outcome {
                            crate::manifest::ManifestExportOutcome::Generated {
                                written_path,
                                ..
                            } => written_path.as_deref(),
                            _ => None,
                        }
                    });
                let notes = session
                    .review_margin
                    .last_exported_manifest
                    .as_ref()
                    .and_then(|outcome| outcome.markdown());
                self.clipboard
                    .execute_on_save(&self.config, &managed_path, md, notes, &baked)
                    .map_err(|error| {
                        crate::smart_png::SmartPngError::IoError(format!(
                            "Document saved; clipboard copy failed: {error}"
                        ))
                    })?;
                Ok(managed_path)
            }
        })();
        match result {
            Ok(path) => {
                self.pending_clipboard_flush |= self.config.auto_copy_on_save;
                self.export_notice = Some(format!("Document saved: {}", path.display()));
            }
            Err(error) => {
                if error.to_string().contains("Image changed") {
                    session.review_margin.review_image_update_required = true;
                }
                session.review_margin.review_document_error = Some(error.to_string());
                let message = error.to_string();
                self.export_notice = Some(if message.starts_with("Document saved;") {
                    message
                } else {
                    format!("Save failed: {message}")
                });
            }
        }
    }

    /// Renders the horizontal multi-tab document strip below the CSD titlebar, allowing users to
    /// switch between open screenshots/sketchpads, close individual tabs, open a new tab (`+`),
    /// trigger a new capture (`F9`), or pop the current tab out into a new window.
    pub fn render_document_tab_bar(&mut self, ui: &mut Ui) {
        self.tabs.discover_pending_deletions(self.config.destination_directory());
        self.tabs.sync_active_tab_metadata(&mut self.chrome);
        let active_region_hotkey = self.active_runtime_config().region_hotkey;
        let palette = self.chrome.palette;
        let bar_frame =
            Frame::NONE.fill(Color32::from_rgb(20, 22, 27)).inner_margin(Margin::symmetric(10, 3));

        let mut switch_target: Option<usize> = None;
        let mut close_target: Option<usize> = None;
        let mut new_tab_clicked = false;
        let mut new_capture_clicked = false;
        let mut new_window_clicked = false;
        let mut copy_clicked = false;
        let mut cut_clicked = false;
        let mut paste_clicked = false;

        let panel_resp = Panel::top("soulsnip_document_tab_bar")
            .exact_size(30.0)
            .frame(bar_frame)
            .show_separator_line(true)
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if let Some(rect) = self.tabs.render_pending_deletion_retry(ui) { self.chrome.topbar.interactive_rects.push(rect); }
                    for idx in 0..self.tabs.len() {
                        let is_active = idx == self.tabs.active_tab_index;
                        let tab_id = self.tabs.sessions[idx].id;
                        let raw_title = self.tabs.sessions[idx].title().to_owned();
                        let is_dirty = self.tabs.sessions[idx].is_dirty();

                        let max_chars = 24usize;
                        let truncated_title: String = if raw_title.chars().count() > max_chars {
                            let prefix: String = raw_title.chars().take(max_chars - 1).collect();
                            format!("{prefix}…")
                        } else {
                            raw_title
                        };
                        let dirty_suffix = if is_dirty { " *" } else { "" };
                        let label_text = format!("#{}: {}{}", idx + 1, truncated_title, dirty_suffix);

                        let pill_bg = if is_active {
                            Color32::from_rgb(38, 44, 56)
                        } else {
                            Color32::from_rgb(27, 30, 38)
                        };
                        let pill_border = if is_active {
                            palette.accent_primary
                        } else {
                            palette.border_stroke.gamma_multiply(0.75)
                        };
                        let text_color = if is_active {
                            palette.text_primary
                        } else {
                            palette.text_secondary
                        };

                        let pill_frame = Frame::NONE
                            .fill(pill_bg)
                            .corner_radius(egui::CornerRadius::same(5))
                            .stroke(egui::Stroke::new(if is_active { 1.5 } else { 1.0 }, pill_border))
                            .inner_margin(Margin::symmetric(8, 3));

                        let pill_inner = pill_frame.show(ui, |ui| {
                            ui.horizontal_centered(|ui| {
                                ui.spacing_mut().item_spacing.x = 5.0;
                                let select_resp = ui.add(
                                    egui::Button::new(
                                        RichText::new(label_text).size(11.5).color(text_color),
                                    )
                                    .frame(false),
                                );
                                let close_resp = ui.add(
                                    egui::Button::new(
                                        RichText::new("×")
                                            .size(12.5)
                                            .color(palette.text_secondary),
                                    )
                                    .frame(false)
                                    .min_size(Vec2::new(16.0, 16.0)),
                                );
                                (select_resp, close_resp)
                            })
                            .inner
                        });

                        let (select_resp, close_resp) = pill_inner.inner;
                        let pill_rect = pill_inner.response.rect;
                        let close_rect = close_resp.rect;

                        if let Some(tab_slot) = self.tabs.sessions.get_mut(idx) {
                            tab_slot.tab_rect = Some(pill_rect);
                            tab_slot.close_button_rect = Some(close_rect);
                        }
                        self.chrome.topbar.interactive_rects.push(pill_rect);

                        let select_resp = select_resp.on_hover_text(format!(
                            "Tab #{} (ID {}) - Right-click to rename or delete, Middle-click or Ctrl+W to close",
                            idx + 1,
                            tab_id
                        ));
                        let close_resp = close_resp.on_hover_text("Close Tab (Ctrl+W)");
                        select_resp.context_menu(|ui| {
                            self.tabs.render_tab_context_menu(ui, idx, tab_id);
                        });

                        if close_resp.clicked() || select_resp.middle_clicked() {
                            close_target = Some(idx);
                        } else if select_resp.clicked() {
                            switch_target = Some(idx);
                        }
                    }

                    let new_tab_resp = ui
                        .add(
                            egui::Button::new(
                                RichText::new("+ Tab")
                                    .size(11.5)
                                    .color(palette.text_primary),
                            )
                            .min_size(Vec2::new(48.0, 22.0)),
                        )
                        .on_hover_text("Open a new tab (Ctrl+T)");
                    self.tabs.last_new_tab_button_rect = Some(new_tab_resp.rect);
                    self.chrome.topbar.interactive_rects.push(new_tab_resp.rect);
                    if new_tab_resp.clicked() {
                        new_tab_clicked = true;
                    }

                    let new_snip_resp = ui
                        .add(
                            egui::Button::new(
                                RichText::new(format!("+ Snip ({active_region_hotkey})"))
                                    .size(11.5)
                                    .color(palette.text_primary),
                            )
                            .min_size(Vec2::new(72.0, 22.0)),
                        )
                        .on_hover_text(
                            format!("Take another screenshot into a new tab without closing this window ({active_region_hotkey})"),
                        );
                    self.chrome.topbar.interactive_rects.push(new_snip_resp.rect);
                    if new_snip_resp.clicked() {
                        new_capture_clicked = true;
                    }

                    let new_win_resp = ui
                        .add(
                            egui::Button::new(
                                RichText::new("New Window")
                                    .size(11.5)
                                    .color(palette.text_secondary),
                            )
                            .min_size(Vec2::new(82.0, 22.0)),
                        )
                        .on_hover_text(
                            "Open the current screenshot in a separate SoulSnip window (Ctrl+Shift+N)",
                        );
                    self.tabs.last_new_window_button_rect = Some(new_win_resp.rect);
                    self.chrome.topbar.interactive_rects.push(new_win_resp.rect);
                    if new_win_resp.clicked() {
                        new_window_clicked = true;
                    }

                    let has_selection = self
                        .tabs
                        .active_session()
                        .canvas
                        .has_cuttable_selection();
                    let copy_label = if has_selection {
                        "Copy Selection"
                    } else {
                        "Copy Image"
                    };
                    let copy_resp = ui
                        .add(
                            egui::Button::new(
                                RichText::new(copy_label)
                                    .size(11.5)
                                    .color(palette.text_secondary),
                            )
                            .min_size(Vec2::new(72.0, 22.0)),
                        )
                        .on_hover_text(
                            "Copy the selected region or full tab image to clipboard (Ctrl+C / Ctrl+Shift+C)",
                        );
                    self.chrome.topbar.interactive_rects.push(copy_resp.rect);
                    if copy_resp.clicked() {
                        copy_clicked = true;
                    }

                    if has_selection {
                        let cut_resp = ui
                            .add(
                                egui::Button::new(
                                    RichText::new("Cut Area")
                                        .size(11.5)
                                        .color(palette.text_primary),
                                )
                                .min_size(Vec2::new(62.0, 22.0)),
                            )
                            .on_hover_text("Cut the selected region to clipboard (Ctrl+X)");
                        self.chrome.topbar.interactive_rects.push(cut_resp.rect);
                        if cut_resp.clicked() {
                            cut_clicked = true;
                        }
                    }

                    let paste_resp = ui
                        .add(
                            egui::Button::new(
                                RichText::new("Paste")
                                    .size(11.5)
                                    .color(palette.text_secondary),
                            )
                            .min_size(Vec2::new(48.0, 22.0)),
                        )
                        .on_hover_text(
                            "Paste clipboard image onto this tab's existing image or blank sketchpad (Ctrl+V)",
                        );
                    self.chrome.topbar.interactive_rects.push(paste_resp.rect);
                    if paste_resp.clicked() {
                        paste_clicked = true;
                    }
                });
            });

        self.tabs.last_tab_bar_rect = Some(panel_resp.response.rect);
        self.chrome.topbar.interactive_rects.push(panel_resp.response.rect);

        if let Some(close_idx) = close_target {
            self.tabs.close_tab_at(close_idx, &mut self.chrome, &mut self.config);
        } else if let Some(target_idx) = switch_target {
            self.tabs.switch_to_tab(target_idx, &mut self.chrome, &mut self.config);
        } else if new_tab_clicked {
            let vp = self.tabs.active_session().canvas.viewport.last_viewport_rect;
            self.tabs.open_new_blank_tab(vp, &mut self.chrome, &mut self.config);
        } else if new_capture_clicked {
            let key = self.hotkey_daemon.config.region_snip_base_key.clone();
            let _ = self.hotkey_daemon.handle_hotkey_str(&key);
            self.snip_overlay.begin_session(
                SnipSelectionPurpose::StandardSnip,
                &self.hotkey_daemon.monitors,
                self.hotkey_daemon.config.default_target,
            );
        } else if new_window_clicked {
            self.tabs.open_current_document_in_new_window(&mut self.chrome, &self.security_guard);
        } else if copy_clicked {
            self.chrome.topbar.apply_command(TopBarCommand::CopyFlattenedImage);
        } else if cut_clicked {
            self.chrome.topbar.apply_command(TopBarCommand::CutSelection);
        } else if paste_clicked {
            self.chrome.topbar.apply_command(TopBarCommand::PasteImage);
        }
        self.render_tab_action_modal(ui.ctx());
    }

    /// Conservative idle gate. Busy parked sessions keep their full backing surface
    /// and the original UI/services, including focus and pointer-release handling.
    fn can_use_parked_idle_path(&self, ctx: &egui::Context) -> bool {
        let native_parked = Win32StudioWindowController::is_parked_in_tray();
        #[cfg(test)]
        let native_parked = self.native_parked_override.unwrap_or(native_parked);
        // A logical close-to-tray request can survive failed native parking.
        // Continue drawing unless the controller confirms successful parking.
        native_parked
            && self.tray_daemon.studio_parked_in_tray
            && self.settings.is_none()
            && !self.quick_guide_open
            && !self.about_dialog_open
            && !self.close_prompt_open
            && !self.tabs.tab_action_open()
            && !self.close_confirmed_quit
            && !self.snip_overlay.is_active()
            && self.snip_overlay.pending_scroll_slices.is_none()
            && !self.snip_overlay.has_pending_live_scroll_request()
            && !crate::capture::ScrollCaptureEngine::is_live_scroll_session_active()
            && self.chrome.topbar.active_menu.is_none()
            && self.chrome.topbar.active_submenu.is_none()
            && !egui::Popup::is_any_open(ctx)
            && !ctx.egui_wants_keyboard_input()
            && !ctx.input(|i| i.pointer.any_down() || !i.events.is_empty())
            && self.tabs.sessions.iter().all(|session| {
                matches!(session.voice_memo.status_recording, RecordingStatus::Idle)
                    && matches!(
                        session.voice_memo.status_playback,
                        crate::audio::PlaybackStatus::Stopped
                    )
                    && session.canvas.drag_mode.is_none()
                    && session.canvas.active_drag_button.is_none()
                    && session.canvas.active_callout_editor_id.is_none()
                    && session.canvas.context_menu.is_none()
                    && session.review_margin.active_editor_id.is_none()
                    && session.review_margin.active_drag.is_none()
                    && session.review_margin.pending_comment_focus_id.is_none()
                    && !session.review_margin.overview_editor_active
                    && !session.review_margin.name_editor_active
                    && !session.review_margin.browse_folder_requested
                    && !session.review_margin.quick_copy_requested
                    && !session.review_margin.prompt_copy_requested
                    && session.review_margin.review_document_actions.is_empty()
            })
    }

    fn render_editor_ui(
        &mut self,
        ui: &mut Ui,
        ctx: &egui::Context,
        fallback_rect: Rect,
    ) -> Option<egui::ResizeDirection> {
        let palette = self.chrome.palette;
        let window_rect = ui.max_rect();
        let active_resize = if self.settings.is_some() {
            None
        } else {
            self.chrome.handle_resize_grips(ui, window_rect)
        };

        let corner_radius = if self.chrome.state.is_maximized {
            egui::CornerRadius::ZERO
        } else {
            egui::CornerRadius::same(self.chrome.config.restored_corner_radius)
        };
        let border_color = if self.chrome.state.is_focused {
            palette.border_stroke
        } else {
            palette.border_stroke.gamma_multiply(0.6)
        };

        let outer_frame = Frame::NONE
            .fill(palette.window_bg)
            .corner_radius(corner_radius)
            .stroke(egui::Stroke::new(1.0, border_color))
            .inner_margin(Margin::same(1));

        let runtime_menu_config = self.active_runtime_config();
        CentralPanel::default().frame(outer_frame).show(ui, |ui| {
            if self.settings.is_some() || self.tabs.tab_action_open() {
                ui.disable();
            }
            if let Some(crate::chrome::CsdAction::Close) =
                self.chrome.render_titlebar_with_config(ui, &runtime_menu_config)
            {
                self.request_window_close(ctx);
            }
            if self.close_prompt_open
                && let Some(dialog_rect) = self.last_close_prompt_dialog_rect
            {
                self.chrome.topbar.interactive_rects.push(dialog_rect);
            }
            let _ = Win32StudioWindowController::park_on_titlebar_minimize(
                ctx,
                &mut self.chrome.state,
                &mut self.tray_daemon,
            );

            // Apply any commands emitted by clicking topbar buttons/dropdowns during this frame
            let vp_rect = self
                .tabs
                .active_session()
                .canvas
                .viewport
                .last_viewport_rect
                .unwrap_or(fallback_rect);
            while self.processed_topbar_commands < self.chrome.topbar.command_history.len() {
                let cmd =
                    self.chrome.topbar.command_history[self.processed_topbar_commands].clone();
                self.processed_topbar_commands += 1;
                self.execute_single_topbar_command(ctx, cmd, vp_rect);
            }

            if self.settings.is_some() {
                ui.disable();
                self.chrome.topbar.interactive_rects.push(ctx.content_rect());
            }
            // Document tab bar directly below the titlebar
            self.render_document_tab_bar(ui);

            if !crate::capture::native_desktop_integration_available() {
                ui.add(egui::Label::new(crate::capture::ALPHA_CAPABILITY_NOTE).wrap());
            }

            // Apply any commands emitted by clicking tab-bar buttons (Copy Selection, Cut Area, Paste) during this frame
            let vp_rect_after_tabs = self
                .tabs
                .active_session()
                .canvas
                .viewport
                .last_viewport_rect
                .unwrap_or(fallback_rect);
            while self.processed_topbar_commands < self.chrome.topbar.command_history.len() {
                let cmd =
                    self.chrome.topbar.command_history[self.processed_topbar_commands].clone();
                self.processed_topbar_commands += 1;
                self.execute_single_topbar_command(ctx, cmd, vp_rect_after_tabs);
            }

            if let Some(notice) = self.settings_notice.as_deref() {
                let mut dismiss = false;
                ui.horizontal_wrapped(|ui| {
                    ui.label(notice);
                    if ui.small_button("Dismiss").clicked() {
                        dismiss = true;
                    }
                });
                if dismiss {
                    self.settings_notice = None;
                }
            }
            // Status footer bar
            let status_frame =
                Frame::NONE.fill(palette.titlebar_bg).inner_margin(Margin::symmetric(12, 5));
            if self.config.show_status_bar || self.export_notice.is_some() {
                let active_tool = self.chrome.topbar.active_tool;
                let zoom_pct = self.tabs.active_session().canvas.viewport.zoom_percent();
                let ann_count = self.tabs.active_session().canvas.scene.annotations.len();
                let memo_count = self.tabs.active_session().canvas.voice_memos.len();
                let tab_summary =
                    format!("Tabs: {}/{}", self.tabs.active_tab_index + 1, self.tabs.len());
                let is_maximized = self.chrome.state.is_maximized;
                let is_air_gapped = self.security_guard.is_air_gapped();
                Panel::bottom("soulsnip_status_bar")
                    .exact_size(26.0)
                    .frame(status_frame)
                    .show_separator_line(true)
                    .show(ui, |ui| {
                        ui.horizontal_centered(|ui| {
                            if let Some(notice) = self.export_notice.as_deref() {
                                let mut dismiss = false;
                                if ui.small_button("Dismiss").clicked() {
                                    dismiss = true;
                                }
                                ui.add(egui::Label::new(notice).truncate()).on_hover_text(notice);
                                if dismiss {
                                    self.export_notice = None;
                                }
                                return;
                            }
                            ui.label(
                                RichText::new(format!("Tool: {active_tool:?}"))
                                    .size(11.5)
                                    .color(palette.text_primary),
                            );
                            ui.separator();
                            ui.label(
                                RichText::new(tab_summary).size(11.5).color(palette.text_secondary),
                            );
                            ui.separator();
                            ui.label(
                                RichText::new(format!("Zoom: {zoom_pct}%"))
                                    .size(11.5)
                                    .color(palette.text_secondary),
                            );
                            ui.separator();
                            ui.label(
                                RichText::new(format!("Annotations: {ann_count}"))
                                    .size(11.5)
                                    .color(palette.text_secondary),
                            );
                            ui.separator();
                            ui.label(
                                RichText::new(format!("Voice Memos: {memo_count}"))
                                    .size(11.5)
                                    .color(palette.text_secondary),
                            );
                            ui.separator();
                            let mode_label = if is_maximized {
                                "Viewport: Maximized"
                            } else {
                                "Viewport: Restored (Borderless CSD)"
                            };
                            ui.label(
                                RichText::new(mode_label).size(11.5).color(palette.text_secondary),
                            );
                            ui.separator();
                            let sec_label = if is_air_gapped {
                                "Security: Air-Gapped (Zero Egress)"
                            } else {
                                "Security: Standard"
                            };
                            ui.label(
                                RichText::new(sec_label).size(11.5).color(palette.text_secondary),
                            );
                        });
                    });
            }

            // Pre-evaluate canvas hover before docking the review margin panel so canvas -> margin
            // hover highlights are synchronized in the same frame with zero lag
            let avail_workspace = ui.available_rect_before_wrap();
            let predicted_canvas_vp =
                self.tabs.active_session().canvas.viewport.last_viewport_rect.unwrap_or_else(
                    || {
                        let margin_w = if self.chrome.topbar.review_margin_open {
                            clamp_margin_width(self.tabs.active_session().review_margin.width)
                        } else {
                            0.0
                        };
                        let canvas_outer_w = (avail_workspace.width() - margin_w).max(1.0);
                        Rect::from_min_size(
                            avail_workspace.min,
                            Vec2::new(canvas_outer_w, avail_workspace.height()),
                        )
                        .shrink(8.0)
                    },
                );

            if let Some(pos) =
                ctx.input(|i| i.pointer.hover_pos().or_else(|| i.pointer.interact_pos()))
            {
                let blocked_by_topbar = self.chrome.topbar.active_menu.is_some()
                    || self.chrome.topbar.active_submenu.is_some()
                    || self.quick_guide_open
                    || self.about_dialog_open
                    || self.close_prompt_open
                    || self.tabs.tab_action_open()
                    || self.snip_overlay.is_active()
                    || is_point_in_interactive_rects(pos, &self.chrome.topbar.interactive_rects)
                    || self.chrome.topbar.open_dropdown_rect.is_some_and(|r| r.contains(pos))
                    || self
                        .tabs
                        .active_session()
                        .canvas
                        .context_menu
                        .as_ref()
                        .is_some_and(|m| m.popup_rect.contains(pos));
                if predicted_canvas_vp.contains(pos)
                    && !blocked_by_topbar
                    && self.tabs.active_session().canvas.drag_mode.is_none()
                {
                    let session = self.tabs.active_session_mut();
                    session.canvas.scene.hovered_id =
                        session.canvas.hit_test_topmost(pos, predicted_canvas_vp, 5.0);
                }
            }

            // Right-hand docked Word-style review margin panel with voice memo capture & playback
            // and single-authority Quick Export config state
            let before_export_cfg = (
                self.config.quick_clip_mode(),
                self.config.composite_export,
                self.config.image_optimization,
                self.config.open_window_after_capture,
            );
            let before_microphone = self.config.preferred_audio_input_id.clone();
            {
                let session = self.tabs.active_session_mut();
                render_review_margin_panel_with_voice_memos_and_config_status(
                    ui,
                    &palette,
                    &mut session.canvas,
                    &mut self.chrome.topbar,
                    &mut session.review_margin,
                    &mut session.voice_memo,
                    &mut self.config,
                    self.microphone_config_save_error.as_deref(),
                );
            }
            // Publish explicit refresh results to existing tabs before a later tab switch.
            self.sync_audio_input_preference();
            if (
                self.config.quick_clip_mode(),
                self.config.composite_export,
                self.config.image_optimization,
                self.config.open_window_after_capture,
            ) != before_export_cfg
            {
                self.persist_quick_export_config();
                self.sync_audio_input_preference();
            }
            if self.config.preferred_audio_input_id != before_microphone {
                let _ = self.persist_audio_input_preference();
            }

            // Central 2D zoomable/pannable canvas workspace well
            let canvas_frame =
                Frame::NONE.fill(palette.canvas_well_bg).inner_margin(Margin::same(8));
            CentralPanel::default().frame(canvas_frame).show(ui, |ui| {
                let session = self.tabs.active_session_mut();
                // Sync the persistent last-selected comment box (`None` = Image Overview) before
                // canvas pointer interactions so Point, Arrow, Line, and Step auto-insert into it.
                session.canvas.active_comment_target_id =
                    session.review_margin.resolved_comment_target(&session.canvas);
                // Only additions made during this pointer-driven canvas render hand off to comments.
                // Undo, redo, import, and ordinary selection occur outside this boundary.
                let next_id_before = session.canvas.scene.next_annotation_id;
                render_canvas_workspace(ui, &palette, &mut session.canvas, &mut self.chrome.topbar);
                let created_comment = session
                    .canvas
                    .scene
                    .attached_comments()
                    .iter()
                    .find(|note| note.id >= next_id_before)
                    .map(|note| note.id);
                let created_id = created_comment.or(session
                    .canvas
                    .scene
                    .selected_id
                    .filter(|id| *id >= next_id_before));
                if let Some(id) = created_id {
                    let focused_card =
                        session.review_margin.focus_new_component_comment(&session.canvas, id);
                    let focused_auto_ref = if !focused_card
                        && session.canvas.scene.annotations.iter().find(|a| a.id == id).is_some_and(
                            |a| crate::canvas::CanvasState::is_auto_reference_kind(&a.kind),
                        ) {
                        if let Some(attached_id) = session
                            .canvas
                            .active_comment_target_id
                            .filter(|tid| session.canvas.attached_comment(*tid).is_some())
                        {
                            session
                                .review_margin
                                .focus_new_component_comment(&session.canvas, attached_id)
                        } else {
                            session.review_margin.focus_overview_comment();
                            true
                        }
                    } else {
                        false
                    };
                    if focused_card || focused_auto_ref {
                        self.chrome.topbar.review_margin_open = true;
                        // Callouts share this same comment; keep one editor as keyboard owner.
                        session.canvas.active_callout_editor_id = None;
                        ui.ctx().request_repaint();
                    }
                }
            });

            // Word-style connector tethers linking canvas annotations to review margin cards
            {
                let session = self.tabs.active_session();
                paint_review_margin_tethers(ui, &palette, &session.canvas, &session.review_margin);
            }

            // In-app Quick Guide modal overlay
            self.render_quick_guide_modal(ctx, &palette);

            // Air-gap-safe About SoulSnip & Support/Donate modal overlay
            self.render_about_support_modal(ctx, &palette);

            // Window close Keep Running / Quit confirmation modal overlay
            self.render_close_confirmation_modal(ctx, &palette);
        });

        self.render_settings(ctx);
        active_resize
    }

    /// Renders the application UI inside any `egui::Ui` (used by both `eframe::App::ui` and headless tests).
    pub fn render_ui(&mut self, ui: &mut Ui) {
        self.sync_audio_input_preference();
        if !self.theme_initialized {
            apply_soulsnip_theme(ui.ctx());
            self.theme_initialized = true;
        }

        let ctx = ui.ctx().clone();
        let fallback_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 720.0));
        self.process_shortcuts_and_commands(&ctx, fallback_rect);
        // Also drain completions when settings/close handling returned early.
        self.poll_clipboard_results();

        let dt = ctx.input(|i| i.stable_dt).clamp(0.0, 0.25);
        {
            let session = self.tabs.active_session_mut();
            session.voice_memo.advance_recording(dt);
            session.voice_memo.advance_playback(dt, &session.canvas.voice_memos);
        }

        let palette = self.chrome.palette;

        self.chrome.sync_viewport_state(&ctx);
        let _ = Win32StudioWindowController::sync_parked_viewport_state(
            &ctx,
            &mut self.chrome.state,
            &mut self.tray_daemon,
        );
        let idle_parked = self.can_use_parked_idle_path(&ctx);
        let backing_ready = Win32StudioWindowController::sync_parked_backing_surface(
            &ctx,
            idle_parked,
            self.chrome.config.min_inner_size,
        );
        let mut active_resize = None;
        if !idle_parked && backing_ready {
            active_resize = self.render_editor_ui(ui, &ctx, fallback_rect);
        }

        // Services on both sides of editor drawing remain live while parked or
        // waiting for full-size resize input. The overlay owns its own viewport.
        let mut snip_outcome = render_snip_overlay_viewport(&ctx, &palette, &mut self.snip_overlay);

        if matches!(snip_outcome, SnipOverlayOutcome::None)
            && self.snip_overlay.has_pending_live_scroll_request()
        {
            match self.snip_overlay.execute_pending_live_scroll_capture() {
                Ok(outcome) => {
                    snip_outcome = outcome;
                }
                Err(_) => {
                    snip_outcome = SnipOverlayOutcome::Cancelled;
                }
            }
            // Drain any residual finish key chords captured during the live scroll session
            let _ = self.hotkey_daemon.poll_pending_events();
            let _ = Win32StudioWindowController::take_pre_captured_background_snapshot();
        }

        self.tabs.sync_active_tab_metadata(&mut self.chrome);

        if self.tabs.active_session().review_margin.browse_folder_requested {
            self.tabs.active_session_mut().review_margin.browse_folder_requested = false;
            if let Some(override_dir) = self
                .tabs
                .active_session_mut()
                .review_margin
                .pending_folder_selection_override
                .take()
            {
                self.set_destination_directory(override_dir);
            } else {
                self.open_settings(&ctx);
            }
        }

        self.refresh_review_image_status();
        self.process_pending_review_exports(&ctx);

        self.apply_snip_outcome(&ctx, snip_outcome);

        if let Some(dir) = active_resize {
            ctx.set_cursor_icon(crate::chrome::resize_direction_cursor(dir));
        }

        let wants_kb_end = ctx.egui_wants_keyboard_input();
        self.sanitize_and_flush_clipboard_output(&ctx, wants_kb_end);

        self.rendered_frames = self.rendered_frames.saturating_add(1);
    }

    /// Strips any competing `egui::OutputCommand::CopyText` or `CopyImage` emitted during a non-`TextEdit`
    /// canvas frame and flushes the latest `ClipboardPipeline` snapshot to the Win32 clipboard.
    pub fn sanitize_and_flush_clipboard_output(&mut self, ctx: &egui::Context, wants_kb: bool) {
        if !wants_kb || self.pending_clipboard_flush {
            ctx.output_mut(|out| {
                out.commands.retain(|cmd| {
                    !matches!(
                        cmd,
                        egui::OutputCommand::CopyText(_) | egui::OutputCommand::CopyImage(_)
                    )
                });
            });
        }
        if self.pending_clipboard_flush {
            if let Err(error) = self.clipboard.flush_latest_to_win32() {
                self.export_notice = Some(format!("Clipboard publish failed: {error}"));
                ctx.request_repaint();
            }
            self.pending_clipboard_flush = false;
        }
    }
}

impl eframe::App for SoulSnipApp {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        #[cfg(target_os = "windows")]
        crate::chrome::ensure_main_studio_taskbar_icon();
        self.render_ui(ui);
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        Color32::TRANSPARENT.to_normalized_gamma_f32()
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        crate::clipboard::shutdown_native_clipboard();
    }
}

#[cfg(test)]
#[path = "perf001_tests.rs"]
mod perf001_tests;

#[cfg(test)]
#[path = "app_tests.rs"]
mod tests;
