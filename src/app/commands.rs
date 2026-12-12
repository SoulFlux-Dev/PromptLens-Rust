//! Topbar command execution, keyboard shortcut routing, tray actions, and global hotkey dispatch.

use egui::{Pos2, Rect, Vec2, ViewportCommand};

use super::{CloseWindowDecision, ExportCoordinator, SoulSnipApp};
use crate::audio::{RecordingStatus, VoiceMemoAction};
use crate::canvas::CanvasState;
use crate::capture::{
    CaptureRoutingTarget, SnipOverlayOutcome, SnipSelectionPurpose, Win32StudioWindowController,
};
#[cfg(test)]
use crate::review_margin::ReviewMarginState;
use crate::review_margin::format_prompt_bundle_markdown_with_overview;
use crate::topbar::{CanvasTool, TopBarCommand};
use crate::tray::{TrayClickKind, TrayDaemonAction};

impl SoulSnipApp {
    /// Handles a system tray icon mouse interaction and applies the resulting action.
    pub fn handle_tray_click(
        &mut self,
        ctx: &egui::Context,
        click: TrayClickKind,
        shift_held: bool,
        cursor_physical: [i32; 2],
    ) -> TrayDaemonAction {
        let action = self.tray_daemon.handle_tray_click(click, shift_held, cursor_physical);
        self.apply_tray_daemon_action(ctx, action.clone());
        action
    }

    /// Applies a `TrayDaemonAction` emitted by `self.tray_daemon`.
    pub fn apply_tray_daemon_action(&mut self, ctx: &egui::Context, action: TrayDaemonAction) {
        if !crate::capture::desktop_integration_enabled()
            && matches!(
                action,
                TrayDaemonAction::BeginRegionSnip { .. }
                    | TrayDaemonAction::CaptureSingleWindow { .. }
                    | TrayDaemonAction::CaptureScrollingWindow { .. }
                    | TrayDaemonAction::CaptureScrollbarAuto { .. }
            )
        {
            self.export_notice = Some(crate::capture::ALPHA_CAPABILITY_NOTE.to_owned());
            return;
        }
        let fallback_vp = self
            .tabs
            .active_session()
            .canvas
            .viewport
            .last_viewport_rect
            .unwrap_or_else(|| Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 720.0)));
        match action {
            TrayDaemonAction::BeginRegionSnip { routing_target } => {
                self.snip_overlay.begin_session(
                    SnipSelectionPurpose::StandardSnip,
                    &self.hotkey_daemon.monitors,
                    routing_target,
                );
            }
            TrayDaemonAction::CaptureSingleWindow { routing_target } => {
                let monitors = self.hotkey_daemon.monitors.clone();
                if let Ok(outcome) =
                    self.snip_overlay.capture_instant_single_window(&monitors, None, routing_target)
                {
                    self.apply_snip_outcome(ctx, outcome);
                }
            }
            TrayDaemonAction::CaptureScrollingWindow { routing_target } => {
                let monitors = self.hotkey_daemon.monitors.clone();
                if self.snip_overlay.pending_scroll_slices.is_some() {
                    if let Ok(outcome) = self.snip_overlay.capture_scrolling_window(
                        &monitors,
                        None,
                        12,
                        routing_target,
                    ) {
                        self.apply_snip_outcome(ctx, outcome);
                    }
                } else {
                    self.snip_overlay.begin_session(
                        SnipSelectionPurpose::ScrollCaptureArea,
                        &monitors,
                        routing_target,
                    );
                    ctx.request_repaint();
                }
            }
            TrayDaemonAction::CaptureScrollbarAuto { routing_target } => {
                let monitors = self.hotkey_daemon.monitors.clone();
                if self.snip_overlay.pending_scroll_slices.is_some() {
                    if let Ok(outcome) = self.snip_overlay.capture_scrolling_window(
                        &monitors,
                        None,
                        12,
                        routing_target,
                    ) {
                        self.apply_snip_outcome(ctx, outcome);
                    }
                } else {
                    self.snip_overlay.begin_session(
                        SnipSelectionPurpose::ScrollCaptureScrollbar,
                        &monitors,
                        routing_target,
                    );
                    ctx.request_repaint();
                }
            }
            TrayDaemonAction::RestoreStudioWindow => {
                self.snip_overlay.consume_escape();
                let _ = Win32StudioWindowController::restore_and_focus_viewport(
                    ctx,
                    &mut self.chrome.state,
                    &mut self.tray_daemon,
                );
            }
            TrayDaemonAction::OpenBlankSketchpad => {
                if self.tabs.len() == 1 && !self.tabs.active_tab_is_populated() {
                    let session = self.tabs.active_session_mut();
                    session.voice_memo.stop_all_streams();
                    session
                        .canvas
                        .apply_topbar_command(&TopBarCommand::NewBlankSketchpad, fallback_vp);
                    session.has_user_content = true;
                    self.tabs.sync_active_tab_metadata(&mut self.chrome);
                } else {
                    self.tabs.open_new_blank_tab(
                        Some(fallback_vp),
                        &mut self.chrome,
                        &mut self.config,
                    );
                }
                let _ = Win32StudioWindowController::restore_and_focus_viewport(
                    ctx,
                    &mut self.chrome.state,
                    &mut self.tray_daemon,
                );
            }
            TrayDaemonAction::AirGappedModeUpdated(enabled) => {
                self.config.air_gapped_mode = enabled;
                self.security_guard.set_air_gapped(enabled);
                self.sync_tray_runtime_config();
            }
            TrayDaemonAction::OpenWindowAfterCaptureUpdated(enabled) => {
                self.config.open_window_after_capture = enabled;
                self.persist_quick_export_config();
            }
            TrayDaemonAction::WindowCloseBehaviorUpdated(behavior) => {
                self.config.window_close_behavior = behavior;
                self.persist_quick_export_config();
            }
            TrayDaemonAction::ClipboardModeUpdated(mode) => {
                self.config.quick_snip_clipboard = mode;
                self.sync_tray_runtime_config();
            }
            TrayDaemonAction::ConfigReloaded => {
                if let Ok(reloaded) =
                    crate::config::load_config_from_path(&self.path_router.config_file_path)
                {
                    self.config = reloaded;
                    self.config.apply_router_bounds(&self.path_router);
                }
                self.sync_scroll_capture_bounds_from_config();
                self.security_guard.sync_from_config(&self.config);
                // Reloading preferences preserves the current shortcut bindings until restart.
                self.hotkey_daemon.config.default_target = self.config.default_capture_target;
                if self.shortcuts_restart_pending() {
                    self.settings_notice =
                        Some("Restart Soul Snip to activate the saved shortcuts.".into());
                }
                self.sync_tray_runtime_config();
                self.tray_daemon.sync_from_hotkey_daemon(&self.hotkey_daemon);
            }
            TrayDaemonAction::ExitApplication => {
                self.close_prompt_open = false;
                self.close_confirmed_quit = true;
                self.clear_close_prompt_rects();
                self.last_close_window_decision = Some(CloseWindowDecision::QuitApplication);
                self.hotkey_daemon.stop();
                self.tray_daemon.sync_from_hotkey_daemon(&self.hotkey_daemon);
                self.tray_daemon.is_registered = false;
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            TrayDaemonAction::ShowContextMenu { .. } | TrayDaemonAction::NoOp => {}
        }
    }

    /// Dispatches a `DaemonCaptureEvent` produced by an OS-level Win32 global hotkey,
    /// supporting unfocused and minimized background execution
    /// across Region Snip, Single Window, Scrolling Window, Fullscreen Snip, and Active Monitor Snip
    /// without waking or focusing the main SoulSnip Studio window before or during the snip.
    pub fn dispatch_daemon_capture_event(
        &mut self,
        ctx: &egui::Context,
        event: crate::capture::DaemonCaptureEvent,
    ) -> Option<SnipOverlayOutcome> {
        if !crate::capture::desktop_integration_enabled() {
            self.export_notice = Some(crate::capture::ALPHA_CAPABILITY_NOTE.to_owned());
            return None;
        }
        let monitors = self.hotkey_daemon.monitors.clone();
        match event.mode {
            crate::capture::CaptureMode::RegionSnip => {
                self.snip_overlay.begin_session(
                    SnipSelectionPurpose::StandardSnip,
                    &monitors,
                    event.routing_target,
                );
                ctx.request_repaint();
                None
            }
            crate::capture::CaptureMode::SingleWindow => {
                if let Ok(outcome) = self.snip_overlay.capture_instant_single_window(
                    &monitors,
                    None,
                    event.routing_target,
                ) {
                    self.apply_snip_outcome(ctx, outcome.clone());
                    Some(outcome)
                } else {
                    None
                }
            }
            crate::capture::CaptureMode::ScrollingWindow => {
                if self.snip_overlay.pending_scroll_slices.is_some() {
                    if let Ok(outcome) = self.snip_overlay.capture_scrolling_window(
                        &monitors,
                        None,
                        12,
                        event.routing_target,
                    ) {
                        self.apply_snip_outcome(ctx, outcome.clone());
                        Some(outcome)
                    } else {
                        None
                    }
                } else {
                    #[cfg(all(target_os = "windows", not(test)))]
                    {
                        self.snip_overlay.begin_session(
                            SnipSelectionPurpose::ScrollCaptureArea,
                            &monitors,
                            event.routing_target,
                        );
                        ctx.request_repaint();
                        None
                    }
                    #[cfg(any(not(target_os = "windows"), test))]
                    {
                        if let Ok(outcome) = self.snip_overlay.capture_scrolling_window(
                            &monitors,
                            None,
                            12,
                            event.routing_target,
                        ) {
                            self.apply_snip_outcome(ctx, outcome.clone());
                            Some(outcome)
                        } else {
                            None
                        }
                    }
                }
            }
            crate::capture::CaptureMode::ScrollbarAutoCapture => {
                self.snip_overlay.begin_session(
                    SnipSelectionPurpose::ScrollCaptureScrollbar,
                    &monitors,
                    event.routing_target,
                );
                ctx.request_repaint();
                None
            }
            crate::capture::CaptureMode::FullscreenSnip => {
                self.snip_overlay.begin_session(
                    SnipSelectionPurpose::StandardSnip,
                    &monitors,
                    event.routing_target,
                );
                if let Ok(outcome) = self.snip_overlay.select_full_monitor(0) {
                    self.apply_snip_outcome(ctx, outcome.clone());
                    Some(outcome)
                } else {
                    None
                }
            }
            crate::capture::CaptureMode::ActiveMonitorSnip => {
                self.snip_overlay.begin_session(
                    SnipSelectionPurpose::StandardSnip,
                    &monitors,
                    event.routing_target,
                );
                let mon_id = monitors
                    .iter()
                    .find(|m| m.is_primary)
                    .or_else(|| monitors.first())
                    .map(|m| m.id)
                    .unwrap_or(0);
                if let Ok(outcome) = self.snip_overlay.select_full_monitor(mon_id) {
                    self.apply_snip_outcome(ctx, outcome.clone());
                    Some(outcome)
                } else {
                    None
                }
            }
        }
    }

    /// Polls pending OS-level Win32 global hotkey events from `self.hotkey_daemon` and system tray
    /// events from `self.tray_daemon`, dispatching them into capture and studio actions,
    /// firing even when the Soul Snip window is unfocused, minimized, or parked in the system tray
    /// while respecting when a modal dialog or focused in-app text editor is active.
    pub fn poll_and_dispatch_global_hotkeys(
        &mut self,
        ctx: &egui::Context,
    ) -> Vec<crate::capture::DaemonCaptureEvent> {
        self.hotkey_daemon.attach_repaint_wakeup(ctx.clone());
        self.tray_daemon.attach_repaint_wakeup(ctx.clone());
        if self.settings.is_some() {
            let _ = self.hotkey_daemon.poll_pending_events();
            let _ = self.tray_daemon.drain_os_tray_events();
            return Vec::new();
        }

        for tray_ev in self.tray_daemon.drain_os_tray_events() {
            match tray_ev {
                crate::tray::Win32TrayIncomingEvent::MouseClick {
                    click_kind,
                    shift_held,
                    cursor_physical,
                } => {
                    let _ = self.handle_tray_click(ctx, click_kind, shift_held, cursor_physical);
                }
                crate::tray::Win32TrayIncomingEvent::MenuCommand(cmd) => {
                    let action = self.tray_daemon.execute_menu_command(cmd, &mut self.config);
                    self.apply_tray_daemon_action(ctx, action);
                }
            }
        }

        let session = self.tabs.active_session();
        let focused_in_app_editor = self.chrome.state.is_focused
            && !self.chrome.state.is_minimized
            && (self.chrome.topbar.active_menu.is_some()
                || self.chrome.topbar.active_submenu.is_some()
                || self.quick_guide_open
                || self.about_dialog_open
                || self.close_prompt_open
                || self.tabs.tab_action_open()
                || ctx.egui_wants_keyboard_input()
                || session.review_margin.active_editor_id.is_some()
                || session.review_margin.overview_editor_active
                || session.review_margin.name_editor_active
                || session.canvas.active_callout_editor_id.is_some());

        if focused_in_app_editor && !self.hotkey_daemon.is_suspended() {
            self.hotkey_daemon.set_modal_suspension(true);
            let _ = self.hotkey_daemon.poll_pending_events();
            self.hotkey_daemon.set_modal_suspension(false);
            return Vec::new();
        }

        let events = self.hotkey_daemon.poll_pending_events();
        for ev in &events {
            let _ = self.dispatch_daemon_capture_event(ctx, ev.clone());
        }
        events
    }

    /// Saves the current document into `self.config.save_directory` (and exports any non-empty Markdown
    /// manifest into `self.config.export_directory`), automatically executing the configured
    /// `QuickSnipClipboard=path|image|both` pipeline via [`ExportCoordinator::save_document_to_configured_dir`].
    pub fn save_current_document_to_configured_dir(
        &mut self,
        file_name: &str,
    ) -> Result<
        (
            std::path::PathBuf,
            crate::smart_png::SmartPngContainerReceipt,
            Option<crate::clipboard::ClipboardReceipt>,
        ),
        crate::smart_png::SmartPngError,
    > {
        self.config.apply_router_bounds(&self.path_router);
        let session = self.tabs.active_session_mut();
        ExportCoordinator::save_document_to_configured_dir(
            &mut session.canvas,
            &mut session.review_margin,
            &self.config,
            &mut self.clipboard,
            file_name,
        )
    }

    /// Ingests a committed snip outcome into the studio canvas (preserving any already-populated tab by
    /// opening a new tab automatically), resets the active tool to `CanvasTool::Select`, and either keeps
    /// the Soul Snip window in the background with auto-clipboard copy (`open_window_after_capture == false`)
    /// or restores and focuses the studio window after the snip completes
    /// (`open_window_after_capture == true`).
    pub fn apply_snip_outcome(&mut self, ctx: &egui::Context, outcome: SnipOverlayOutcome) {
        if matches!(outcome, SnipOverlayOutcome::Committed { .. } | SnipOverlayOutcome::Cancelled) {
            let _ = Win32StudioWindowController::uncloak_after_session_if_needed(
                &mut self.snip_overlay.restore_studio_window_after_session,
            );
        }
        if let SnipOverlayOutcome::Committed { cropped_image, routing_target, .. } = outcome {
            let detected_window_title =
                self.snip_overlay.hovered_window_target.as_ref().map(|w| w.title.clone());
            let vp_rect = self.tabs.active_session().canvas.viewport.last_viewport_rect;

            if self.tabs.len() == 1 && !self.tabs.active_tab_is_populated() {
                let session = self.tabs.active_session_mut();
                session.voice_memo.stop_all_streams();
                session.review_margin.refresh_autoname(detected_window_title.as_deref());
                session.canvas.load_captured_image(cropped_image, vp_rect);
                session.has_user_content = true;
                self.tabs.sync_active_tab_metadata(&mut self.chrome);
            } else {
                let mut new_canvas = CanvasState::default();
                new_canvas.bypass_empty_manifest_notes = self.config.bypass_empty_manifest_notes;
                new_canvas.load_captured_image(cropped_image, vp_rect);
                let next_id = self.tabs.next_tab_id;
                new_canvas.document_name = format!("Capture #{next_id}.png");
                let incoming_id = self.tabs.open_new_tab_with_canvas(
                    new_canvas,
                    detected_window_title.as_deref(),
                    &mut self.chrome,
                    &mut self.config,
                );
                if self.tabs.active_tab_id() != incoming_id {
                    self.export_notice = Some("Capture retained in a Pending capture tab. Resolve the save conflict, then select that tab to open it. Nothing was copied.".into());
                    ctx.request_repaint();
                    return;
                }
            }

            let should_open_window = self.config.open_window_after_capture
                && routing_target == CaptureRoutingTarget::AnnotateInStudio;

            if !should_open_window {
                let session = self.tabs.active_session_mut();
                if let Ok(bytes) = session.canvas.export_smart_png("Quick Snip.png", false) {
                    session.canvas.last_saved_smart_png = Some(bytes);
                }
                let quick_png_path = self.config.save_directory.join("Quick Snip.png");
                let baked = session.canvas.bake_redacted_image();
                let _ = self.clipboard.execute_on_save(
                    &self.config,
                    &quick_png_path,
                    None,
                    None,
                    &baked,
                );
            }

            self.chrome.topbar.active_tool = CanvasTool::Select;
            if should_open_window {
                // Restore/un-minimize the SoulSnip studio window only after the snip finishes
                // when open_window_after_capture is enabled.
                let _ = Win32StudioWindowController::restore_and_focus_viewport(
                    ctx,
                    &mut self.chrome.state,
                    &mut self.tray_daemon,
                );
            }
            self.tabs.sync_active_tab_metadata(&mut self.chrome);
        }
    }

    pub(super) fn execute_single_topbar_command(
        &mut self,
        ctx: &egui::Context,
        cmd: TopBarCommand,
        viewport_rect: Rect,
    ) {
        if !crate::capture::desktop_integration_enabled()
            && matches!(
                cmd,
                TopBarCommand::NewCapture
                    | TopBarCommand::StartRegionSnip
                    | TopBarCommand::CaptureSingleWindow
                    | TopBarCommand::CaptureScrollingWindow
                    | TopBarCommand::CaptureScrollbarAuto
                    | TopBarCommand::ToggleOpenWindowAfterCapture
                    | TopBarCommand::CycleWindowCloseBehavior
            )
        {
            self.export_notice = Some(crate::capture::ALPHA_CAPABILITY_NOTE.to_owned());
            return;
        }
        let capture_target = ctx
            .input(|input| {
                input.events.iter().find_map(|event| {
                    let egui::Event::Key { key, pressed: true, repeat: false, modifiers, .. } =
                        event
                    else {
                        return None;
                    };
                    let chord = crate::capture::HotkeyChord::new(
                        modifiers.ctrl,
                        modifiers.alt,
                        modifiers.shift,
                        modifiers.mac_cmd,
                        format!("{key:?}"),
                    );
                    let (mode, target) = crate::capture::route_capture_hotkey(
                        &chord,
                        &self.hotkey_daemon.config,
                        false,
                    )?;
                    let matching = matches!(
                        (&cmd, mode),
                        (TopBarCommand::StartRegionSnip, crate::capture::CaptureMode::RegionSnip)
                            | (
                                TopBarCommand::CaptureSingleWindow,
                                crate::capture::CaptureMode::SingleWindow
                            )
                            | (
                                TopBarCommand::CaptureScrollingWindow,
                                crate::capture::CaptureMode::ScrollingWindow
                            )
                            | (
                                TopBarCommand::CaptureScrollbarAuto,
                                crate::capture::CaptureMode::ScrollbarAutoCapture
                            )
                    );
                    matching.then_some(target)
                })
            })
            .unwrap_or(self.hotkey_daemon.config.default_target);
        match cmd {
            TopBarCommand::OpenSettings => {
                self.open_settings(ctx);
            }
            TopBarCommand::CopyPromptBundle => {
                #[cfg(not(target_os = "windows"))]
                {
                    match self.copy_prompt_bundle_as_files() {
                        Ok(receipt) => {
                            self.pending_clipboard_flush |= receipt.clipboard_receipt.is_some();
                            self.export_notice = Some("Copied PNG and Markdown files. Paste or attach both to your review.".into());
                        }
                        Err(error) => self.export_notice = Some(format!("Copy failed: {error}")),
                    }
                    return;
                }
                #[cfg(target_os = "windows")]
                {
                    let session = self.tabs.active_session_mut();
                    let bundle = format_prompt_bundle_markdown_with_overview(
                        &session.canvas.overview_notes,
                        &session.canvas.review_annotations(),
                        &session.canvas.voice_memos,
                    );
                    let img = session.canvas.copy_selection_or_full_image();
                    let result = self.clipboard.copy_image_and_text_both(&img, &bundle);
                    if result.is_ok() {
                        self.tabs.active_session_mut().review_margin.last_copied_prompt_bundle =
                            Some(bundle);
                    }
                    self.report_clipboard_result(result);
                }
            }
            TopBarCommand::CopyPromptOnly => {
                let session = self.tabs.active_session_mut();
                match ExportCoordinator::copy_prompt_only(
                    &mut session.canvas,
                    &mut session.review_margin,
                    &mut self.clipboard,
                    &self.config,
                ) {
                    Ok(receipt) => self.report_clipboard_result(Ok(receipt)),
                    Err(error) => {
                        self.export_notice = Some(format!("Copy Prompt Only failed: {error}"))
                    }
                }
            }
            TopBarCommand::ExportMarkdownManifest => {
                let session = self.tabs.active_session_mut();
                let outcome = ExportCoordinator::export_markdown_manifest(
                    &mut session.canvas,
                    self.config.bypass_empty_manifest_notes,
                );
                let bypassed = outcome.is_bypassed();
                session.review_margin.last_exported_manifest = Some(outcome);
                if bypassed {
                    self.export_notice = Some("Manifest skipped: no review notes.".into());
                } else {
                    self.config.apply_router_bounds(&self.path_router);
                    self.save_active_document(None);
                }
            }
            TopBarCommand::CopyFlattenedImage => {
                let img = self.tabs.active_session().canvas.copy_selection_or_full_image();
                let result = self.clipboard.copy_image_dib_and_png(&img);
                self.report_clipboard_result(result);
            }
            TopBarCommand::CutSelection => {
                let cut_opt = self.tabs.active_session().canvas.extract_selected_subimage();
                if let Some(cut_img) = cut_opt {
                    let result = self.clipboard.copy_image_dib_and_png(&cut_img);
                    if result.is_ok() {
                        self.tabs.active_session_mut().canvas.cut_selected_region();
                        self.tabs.active_session_mut().has_user_content = true;
                    }
                    self.report_clipboard_result(result);
                }
            }
            TopBarCommand::PasteImage => {
                if let Ok(Some(img)) = self.clipboard.read_image() {
                    if self.tabs.len() == 1
                        && !self.tabs.active_tab_is_populated()
                        && self.tabs.active_session().canvas.selection_rect_doc.is_none()
                    {
                        let session = self.tabs.active_session_mut();
                        session.canvas.paste_replace_canvas_image(img, Some(viewport_rect));
                        session.has_user_content = true;
                    } else {
                        let session = self.tabs.active_session_mut();
                        session.canvas.paste_subimage(&img, None);
                        self.chrome.topbar.active_tool = CanvasTool::Select;
                        session.has_user_content = true;
                    }
                }
            }
            TopBarCommand::SaveDocument | TopBarCommand::SaveDocumentAs => {
                self.config.apply_router_bounds(&self.path_router);
                let suggested = self.suggested_save_path();
                let selection = if cmd == TopBarCommand::SaveDocumentAs {
                    #[cfg(test)]
                    let selected = Ok::<_, String>(self.save_as_selection.take());
                    #[cfg(not(test))]
                    let selected = crate::file_dialog::choose_png_save_path(&suggested);
                    selected
                } else {
                    Ok(Some(suggested))
                };
                match selection {
                    Ok(Some(path)) => {
                        self.save_active_document(if cmd == TopBarCommand::SaveDocumentAs {
                            Some(&path)
                        } else {
                            None
                        })
                    }
                    Ok(None) => self.export_notice = Some("Save cancelled.".into()),
                    Err(error) => self.export_notice = Some(format!("Save failed: {error}")),
                }
            }
            TopBarCommand::OpenDocument => {
                #[cfg(not(test))]
                {
                    self.config.apply_router_bounds(&self.path_router);
                    let initial_dir = self.config.save_directory.clone();
                    match crate::file_dialog::choose_image_open_path(Some(&initial_dir)) {
                        Ok(Some(path)) => {
                            match self.open_selected_document_path(&path, viewport_rect) {
                                Ok(()) => {
                                    self.export_notice = Some(format!("Opened {}", path.display()))
                                }
                                Err(error) => {
                                    self.export_notice = Some(format!("Open failed: {error}"))
                                }
                            }
                        }
                        Ok(None) => self.export_notice = Some("Open cancelled.".into()),
                        Err(error) => self.export_notice = Some(format!("Open failed: {error}")),
                    }
                    return;
                }
                #[cfg(test)]
                {
                    if let Some(path) = self.open_document_selection.take() {
                        match self.open_selected_document_path(&path, viewport_rect) {
                            Ok(()) => {
                                self.export_notice = Some(format!("Opened {}", path.display()))
                            }
                            Err(error) => {
                                self.export_notice = Some(format!("Open failed: {error}"))
                            }
                        }
                        return;
                    }
                    let session = self.tabs.active_session_mut();
                    if session.canvas.review_workspace.is_some() {
                        if !session.prepare_managed_leave(&self.config) {
                            return;
                        }
                        let result = session
                            .canvas
                            .review_workspace
                            .as_ref()
                            .unwrap()
                            .catalog_path()
                            .and_then(|path| crate::review_documents::open_managed(&path))
                            .and_then(|canvas| {
                                canvas.ok_or_else(|| {
                                    crate::smart_png::SmartPngError::IoError(
                                        "Managed catalog is unavailable".into(),
                                    )
                                })
                            });
                        match result {
                            Ok(canvas) => {
                                if let Some(workspace) = &canvas.review_workspace {
                                    workspace.restore_export_settings(&mut self.config);
                                }
                                session.canvas = canvas;
                                session.voice_memo.stop_all_streams();
                                session.review_margin =
                                    ReviewMarginState::new(session.review_margin.width);
                                session.restore_image_name();
                            }
                            Err(error) => self.export_notice = Some(error.to_string()),
                        }
                    } else {
                        session.canvas.apply_topbar_command(&cmd, viewport_rect);
                    }
                }
            }
            TopBarCommand::ToggleVoiceRecording => {
                self.sync_audio_input_preference();
                let session = self.tabs.active_session_mut();
                let action = match session.voice_memo.status_recording {
                    RecordingStatus::Idle => VoiceMemoAction::StartRecording {
                        annotation_id: session.canvas.scene.selected_id,
                    },
                    RecordingStatus::Recording { .. } => VoiceMemoAction::StopRecording,
                };
                session.voice_memo.apply_action(action, &mut session.canvas);
            }
            TopBarCommand::StartRegionSnip => {
                let key = self.hotkey_daemon.config.region_snip_base_key.clone();
                let _ = self.hotkey_daemon.handle_hotkey_str(&key);
                self.snip_overlay.begin_session(
                    SnipSelectionPurpose::StandardSnip,
                    &self.hotkey_daemon.monitors,
                    capture_target,
                );
            }
            TopBarCommand::CaptureSingleWindow => {
                let monitors = self.hotkey_daemon.monitors.clone();
                let target = capture_target;
                let mut was_visible =
                    Win32StudioWindowController::cloak_for_live_capture_if_visible();
                if let Ok(outcome) =
                    self.snip_overlay.capture_instant_single_window(&monitors, None, target)
                {
                    self.apply_snip_outcome(ctx, outcome);
                }
                let _ =
                    Win32StudioWindowController::uncloak_after_session_if_needed(&mut was_visible);
            }
            TopBarCommand::CaptureScrollingWindow => {
                let monitors = self.hotkey_daemon.monitors.clone();
                let target = capture_target;
                let mut was_visible =
                    Win32StudioWindowController::cloak_for_live_capture_if_visible();
                if self.snip_overlay.pending_scroll_slices.is_some() {
                    if let Ok(outcome) =
                        self.snip_overlay.capture_scrolling_window(&monitors, None, 12, target)
                    {
                        self.apply_snip_outcome(ctx, outcome);
                    }
                    let _ = Win32StudioWindowController::uncloak_after_session_if_needed(
                        &mut was_visible,
                    );
                } else {
                    #[cfg(all(target_os = "windows", not(test)))]
                    {
                        self.snip_overlay.restore_studio_window_after_session = was_visible;
                        self.snip_overlay.begin_session(
                            SnipSelectionPurpose::ScrollCaptureArea,
                            &monitors,
                            target,
                        );
                        ctx.request_repaint();
                    }
                    #[cfg(any(not(target_os = "windows"), test))]
                    {
                        if let Ok(outcome) =
                            self.snip_overlay.capture_scrolling_window(&monitors, None, 12, target)
                        {
                            self.apply_snip_outcome(ctx, outcome);
                        }
                        let _ = Win32StudioWindowController::uncloak_after_session_if_needed(
                            &mut was_visible,
                        );
                    }
                }
            }
            TopBarCommand::CaptureScrollbarAuto => {
                let monitors = self.hotkey_daemon.monitors.clone();
                let target = capture_target;
                let was_visible = Win32StudioWindowController::cloak_for_live_capture_if_visible();
                self.snip_overlay.restore_studio_window_after_session = was_visible;
                self.snip_overlay.begin_session(
                    SnipSelectionPurpose::ScrollCaptureScrollbar,
                    &monitors,
                    target,
                );
                ctx.request_repaint();
            }
            TopBarCommand::NewCapture => {
                if self.tabs.len() == 1 && !self.tabs.active_tab_is_populated() {
                    let session = self.tabs.active_session_mut();
                    session.voice_memo.stop_all_streams();
                    session.canvas.apply_topbar_command(&cmd, viewport_rect);
                    session.has_user_content = true;
                } else {
                    let mut new_canvas = CanvasState::default();
                    new_canvas.viewport.fit_to_viewport(viewport_rect, 24.0);
                    let next_id = self.tabs.next_tab_id;
                    new_canvas.document_name = format!("Capture #{next_id}.png");
                    self.tabs.open_new_tab_with_canvas(
                        new_canvas,
                        None,
                        &mut self.chrome,
                        &mut self.config,
                    );
                }
            }
            TopBarCommand::NewBlankSketchpad => {
                if self.tabs.len() == 1 && !self.tabs.active_tab_is_populated() {
                    let session = self.tabs.active_session_mut();
                    session.voice_memo.stop_all_streams();
                    session.canvas.apply_topbar_command(&cmd, viewport_rect);
                    session.has_user_content = true;
                } else {
                    self.tabs.open_new_blank_tab(
                        Some(viewport_rect),
                        &mut self.chrome,
                        &mut self.config,
                    );
                }
            }
            TopBarCommand::NewTab => {
                self.tabs.open_new_blank_tab(
                    Some(viewport_rect),
                    &mut self.chrome,
                    &mut self.config,
                );
            }
            TopBarCommand::CloseActiveTab => {
                self.request_tab_close(self.tabs.active_tab_index);
            }
            TopBarCommand::NextTab => {
                self.tabs.next_tab(&mut self.chrome, &mut self.config);
            }
            TopBarCommand::PreviousTab => {
                self.tabs.previous_tab(&mut self.chrome, &mut self.config);
            }
            TopBarCommand::OpenInNewWindow => {
                self.tabs
                    .open_current_document_in_new_window(&mut self.chrome, &self.security_guard);
            }
            TopBarCommand::ToggleAirGappedMode => {
                self.config.air_gapped_mode = !self.config.air_gapped_mode;
                self.security_guard.set_air_gapped(self.config.air_gapped_mode);
                self.sync_tray_runtime_config();
            }
            TopBarCommand::ToggleOpenWindowAfterCapture => {
                self.config.toggle_open_window_after_capture();
                self.persist_quick_export_config();
            }
            TopBarCommand::CycleWindowCloseBehavior => {
                self.config.cycle_window_close_behavior();
                self.persist_quick_export_config();
            }
            TopBarCommand::OpenQuickGuide => {
                self.open_quick_guide();
            }
            TopBarCommand::OpenAboutDialog => {
                self.open_about_dialog();
            }
            TopBarCommand::OpenSupportDonate => {
                let _ = self.open_support_and_donate_link();
            }
            TopBarCommand::ExitApp => {
                self.request_window_close(ctx);
            }
            _ => {
                let is_history_step = matches!(cmd, TopBarCommand::Undo | TopBarCommand::Redo);
                let session = self.tabs.active_session_mut();
                session.canvas.apply_topbar_command(&cmd, viewport_rect);
                if is_history_step {
                    if let Some(id) = session.review_margin.pending_comment_focus_id
                        && !session.canvas.review_annotations().iter().any(|a| a.id == id)
                    {
                        session.review_margin.pending_comment_focus_id = None;
                    }
                    if let Some(id) = session.review_margin.active_editor_id
                        && !session.canvas.review_annotations().iter().any(|a| a.id == id)
                    {
                        let widget_id = egui::Id::new(("soulsnip_card_comment_editor", id));
                        ctx.memory_mut(|mem| mem.surrender_focus(widget_id));
                        session.review_margin.active_editor_id = None;
                    }
                    if let Some(id) = session.canvas.active_callout_editor_id
                        && !session.canvas.scene.annotations.iter().any(|a| a.id == id)
                    {
                        let widget_id = egui::Id::new(("soulsnip_canvas_text_callout_editor", id));
                        ctx.memory_mut(|mem| mem.surrender_focus(widget_id));
                        session.canvas.active_callout_editor_id = None;
                    }
                }
            }
        }
        self.tabs.sync_active_tab_metadata(&mut self.chrome);
    }

    /// Synchronizes keyboard shortcuts and any pending `TopBarState` commands into `CanvasState` and `ReviewMarginState`.
    pub fn process_shortcuts_and_commands(&mut self, ctx: &egui::Context, fallback_viewport: Rect) {
        if self.settings.is_some() {
            if ctx.input(|i| i.viewport().close_requested()) {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                if let Some(dialog) = &mut self.settings {
                    dialog.error = Some("Save or cancel Settings before closing Soul Snip.".into());
                }
            }
            let _ = self.poll_and_dispatch_global_hotkeys(ctx);
            if !egui::Popup::is_any_open(ctx)
                && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
            {
                self.cancel_settings(ctx);
            }
            return;
        }
        if ctx.input(|i| i.viewport().close_requested()) && !self.close_confirmed_quit {
            if self.tabs.unsaved_close_tab.is_some() {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                return;
            }
            self.tabs.rename_tab = None;
            self.tabs.delete_tab = None;
            self.request_window_close(ctx);
            return;
        }
        if self.tabs.tab_action_open() {
            let _ = self.poll_and_dispatch_global_hotkeys(ctx);
            return;
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::Comma)) {
            self.open_settings(ctx);
            return;
        }
        self.poll_clipboard_results();
        let _ = self.poll_and_dispatch_global_hotkeys(ctx);
        // A hidden sidebar cannot retain keyboard ownership from an unrendered handoff.
        if !self.chrome.topbar.review_margin_open {
            self.tabs.active_session_mut().review_margin.cancel_pending_comment_focus();
        }
        let menu_config = self.active_runtime_config();
        if self.chrome.topbar.process_menu_keyboard(ctx, &menu_config) {
            while self.processed_topbar_commands < self.chrome.topbar.command_history.len() {
                let command =
                    self.chrome.topbar.command_history[self.processed_topbar_commands].clone();
                self.processed_topbar_commands += 1;
                self.execute_single_topbar_command(ctx, command, fallback_viewport);
            }
            return;
        }
        let allow_history_undo_while_editing =
            !self.tabs.active_session().review_margin.name_editor_active;
        let wants_kb = ctx.egui_wants_keyboard_input()
            || self.tabs.active_session().review_margin.pending_comment_focus_id.is_some()
            || self.tabs.active_session().review_margin.pending_overview_focus;
        let mut paste_down = self.paste_triggered_on_key_down;
        let (escape_pressed, ctrl_enter_pressed, triggered_shortcuts) = ctx.input(|input| {
            let mut cmds = Vec::new();
            let esc = input.key_pressed(egui::Key::Escape);
            let ctrl_enter = input.events.iter().any(|ev| {
                matches!(
                    ev,
                    egui::Event::Key {
                        key: egui::Key::Enter,
                        pressed: true,
                        modifiers,
                        ..
                    } if (modifiers.ctrl || modifiers.command) && !modifiers.alt
                )
            });
            for event in &input.events {
                match event {
                    egui::Event::Paste(_) => {
                        paste_down = true;
                    }
                    egui::Event::Key {
                        key: egui::Key::V,
                        pressed: true,
                        modifiers,
                        ..
                    } if (modifiers.ctrl || modifiers.command) && !modifiers.alt => {
                        paste_down = true;
                    }
                    _ => {}
                }

                let history_override_cmd = if wants_kb && allow_history_undo_while_editing {
                    match event {
                        egui::Event::Key {
                            key: egui::Key::Z,
                            pressed: true,
                            modifiers,
                            ..
                        } if (modifiers.ctrl || modifiers.command) && !modifiers.alt => {
                            Some(if modifiers.shift {
                                TopBarCommand::Redo
                            } else {
                                TopBarCommand::Undo
                            })
                        }
                        egui::Event::Key {
                            key: egui::Key::Y,
                            pressed: true,
                            modifiers,
                            ..
                        } if (modifiers.ctrl || modifiers.command)
                            && !modifiers.alt
                            && !modifiers.shift =>
                        {
                            Some(TopBarCommand::Redo)
                        }
                        _ => None,
                    }
                } else {
                    None
                };

                let name_save = self.tabs.active_session().review_margin.name_editor_active
                    && matches!(event, egui::Event::Key { key: egui::Key::S, pressed: true, modifiers, .. }
                        if (modifiers.ctrl || modifiers.command) && !modifiers.alt && !modifiers.shift);
                if let Some(cmd) = name_save.then_some(TopBarCommand::SaveDocument).or(history_override_cmd).or_else(|| {
                    crate::topbar::evaluate_topbar_event_with_capture_config(
                        event,
                        input.modifiers,
                        wants_kb,
                        &self.hotkey_daemon.config,
                    )
                }) {
                    let is_dup_clipboard = matches!(
                        cmd,
                        TopBarCommand::CopyPromptBundle
                            | TopBarCommand::CopyFlattenedImage
                            | TopBarCommand::CutSelection
                            | TopBarCommand::PasteImage
                    ) && cmds.contains(&cmd);
                    if !is_dup_clipboard {
                        cmds.push(cmd);
                    }
                } else if let egui::Event::Key {
                    key: egui::Key::V,
                    pressed: false,
                    modifiers,
                    ..
                } = event
                {
                    if (modifiers.ctrl || modifiers.command) && !modifiers.alt && !modifiers.shift {
                        if paste_down {
                            paste_down = false;
                        } else if !wants_kb && !cmds.contains(&TopBarCommand::PasteImage) {
                            cmds.push(TopBarCommand::PasteImage);
                        }
                    } else {
                        paste_down = false;
                    }
                }
            }
            (esc, ctrl_enter, cmds)
        });
        self.paste_triggered_on_key_down = paste_down;

        if ctrl_enter_pressed && wants_kb {
            ctx.input_mut(|input| {
                input.events.retain(|ev| {
                    !matches!(
                        ev,
                        egui::Event::Key {
                            key: egui::Key::Enter,
                            modifiers,
                            ..
                        } if (modifiers.ctrl || modifiers.command) && !modifiers.alt
                    )
                });
            });
            let session = self.tabs.active_session_mut();
            if let Some(editor_id) = session.review_margin.active_editor_id.take() {
                let widget_id = egui::Id::new(("soulsnip_card_comment_editor", editor_id));
                ctx.memory_mut(|mem| mem.surrender_focus(widget_id));
            }
            if session.review_margin.overview_editor_active {
                let widget_id = egui::Id::new("soulsnip_overview_notes_editor");
                ctx.memory_mut(|mem| mem.surrender_focus(widget_id));
                session.review_margin.overview_editor_active = false;
            }
            if let Some(callout_id) = session.canvas.active_callout_editor_id.take() {
                let widget_id = egui::Id::new(("soulsnip_canvas_text_callout_editor", callout_id));
                ctx.memory_mut(|mem| mem.surrender_focus(widget_id));
            }
            if let Some(focused_id) = ctx.memory(|mem| mem.focused()) {
                ctx.memory_mut(|mem| mem.surrender_focus(focused_id));
            }
            session.review_margin.pending_comment_focus_id = None;
            session.review_margin.pending_overview_focus = false;
            ctx.request_repaint();
            return;
        }

        // Strip raw Undo/Redo key events from egui's input queue when handled by CanvasState.history
        // so focused TextEdit widgets do not also run their local internal Undoer on the same chord.
        if triggered_shortcuts
            .iter()
            .any(|cmd| matches!(cmd, TopBarCommand::Undo | TopBarCommand::Redo))
        {
            ctx.input_mut(|input| {
                input.events.retain(|ev| {
                    !matches!(
                        ev,
                        egui::Event::Key {
                            key: egui::Key::Z | egui::Key::Y,
                            modifiers,
                            ..
                        } if (modifiers.ctrl || modifiers.command) && !modifiers.alt
                    )
                });
            });
        }

        // Strip raw Cut/Copy/Paste events from egui's input queue when consumed by canvas shortcuts
        // so downstream widgets cannot emit competing OutputCommand::CopyText commands.
        if !wants_kb
            && triggered_shortcuts.iter().any(|cmd| {
                matches!(
                    cmd,
                    TopBarCommand::CopyPromptBundle
                        | TopBarCommand::CopyFlattenedImage
                        | TopBarCommand::CutSelection
                        | TopBarCommand::PasteImage
                )
            })
        {
            ctx.input_mut(|input| {
                input.events.retain(|ev| {
                    !matches!(ev, egui::Event::Copy | egui::Event::Cut | egui::Event::Paste(_))
                });
            });
        }

        // Modal Escape arbitration stack (per bvy-ui-004):
        // 1. Snip crop overlay consumes Escape first if active
        // 2. Window close confirmation modal consumes Escape next if open
        // 3. Topbar dropdown menu or About modal consumes Escape next
        // 4. Review margin card editor consumes Escape next
        // 5. Canvas selection clears last
        if escape_pressed && self.snip_overlay.consume_escape() {
            return;
        }

        if escape_pressed && self.close_prompt_open {
            self.close_window_close_prompt();
            return;
        }

        if escape_pressed && (self.quick_guide_open || self.chrome.topbar.quick_guide_open) {
            let _ = self.chrome.topbar.consume_escape();
            self.close_quick_guide();
            return;
        }

        if escape_pressed && (self.about_dialog_open || self.chrome.topbar.about_dialog_open) {
            let _ = self.chrome.topbar.consume_escape();
            self.close_about_dialog();
            return;
        }

        // egui owns Escape while a microphone popup is open; leave underlying selection intact.
        if escape_pressed && egui::Popup::is_any_open(ctx) {
            return;
        }

        if escape_pressed && !wants_kb {
            let session = self.tabs.active_session_mut();
            if !self.chrome.topbar.consume_escape()
                && !session.review_margin.consume_escape()
                && !session.canvas.consume_escape()
            {
                session.canvas.scene.selected_id = None;
                session.canvas.scene.selected_ids.clear();
                session.canvas.cancel_active_drag();
            }
            self.quick_guide_open = self.chrome.topbar.quick_guide_open;
            self.about_dialog_open = self.chrome.topbar.about_dialog_open;
        } else if escape_pressed && wants_kb {
            let session = self.tabs.active_session_mut();
            if let Some(editor_id) = session.review_margin.active_editor_id {
                let widget_id = egui::Id::new(("soulsnip_card_comment_editor", editor_id));
                ctx.memory_mut(|mem| mem.surrender_focus(widget_id));
            }
            if session.review_margin.overview_editor_active {
                let widget_id = egui::Id::new("soulsnip_overview_notes_editor");
                ctx.memory_mut(|mem| mem.surrender_focus(widget_id));
            }
            if session.review_margin.name_editor_active {
                let widget_id = egui::Id::new("soulsnip_export_base_name_editor");
                ctx.memory_mut(|mem| mem.surrender_focus(widget_id));
            }
            if let Some(callout_id) = session.canvas.active_callout_editor_id {
                let widget_id = egui::Id::new(("soulsnip_canvas_text_callout_editor", callout_id));
                ctx.memory_mut(|mem| mem.surrender_focus(widget_id));
            }
            session.review_margin.consume_escape();
            session.canvas.consume_escape();
        }

        for cmd in triggered_shortcuts {
            if let Some(csd_action) = self.chrome.topbar.apply_command(cmd) {
                if csd_action == crate::chrome::CsdAction::Close {
                    self.chrome.state.last_action = Some(crate::chrome::CsdAction::Close);
                } else {
                    self.chrome.dispatch_action(ctx, csd_action);
                }
            }
        }

        let viewport_rect = self
            .tabs
            .active_session()
            .canvas
            .viewport
            .last_viewport_rect
            .unwrap_or(fallback_viewport);
        while self.processed_topbar_commands < self.chrome.topbar.command_history.len() {
            let cmd = self.chrome.topbar.command_history[self.processed_topbar_commands].clone();
            self.processed_topbar_commands += 1;
            self.execute_single_topbar_command(ctx, cmd, viewport_rect);
        }

        self.tabs.sync_active_tab_metadata(&mut self.chrome);
    }
}
