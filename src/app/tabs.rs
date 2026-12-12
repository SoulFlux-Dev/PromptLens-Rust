//! Multi-tab document session model, workspace tab manager, and window-close policy.

use egui::{Pos2, Rect, Vec2};

use crate::audio::{RecordingStatus, VoiceMemoAction, VoiceMemoState};
use crate::canvas::CanvasState;
use crate::chrome::CsdWindowChrome;
use crate::config::{SoulSnipConfig, WindowCloseBehavior};
use crate::review_margin::ReviewMarginState;
use crate::security::AirGapSecurityGuard;
use crate::topbar::CanvasTool;

/// Unique identifier for an open document tab inside the studio workspace.
pub type DocumentTabId = u64;

/// Unified live and inactive document session in the SoulSnip multi-tab workspace.
#[derive(Clone, Debug)]
pub struct DocumentSession {
    pub id: DocumentTabId,
    pub canvas: CanvasState,
    pub review_margin: ReviewMarginState,
    pub voice_memo: VoiceMemoState,
    pub active_tool: CanvasTool,
    pub active_note_tool: CanvasTool,
    pub active_point_tool: CanvasTool,
    pub active_cut_tool: CanvasTool,
    pub review_margin_open: bool,
    pub has_user_content: bool,
    pub tab_rect: Option<Rect>,
    pub close_button_rect: Option<Rect>,
}

impl DocumentSession {
    pub(super) fn prepare_managed_leave(&mut self, config: &SoulSnipConfig) -> bool {
        if self.canvas.review_workspace.is_none() {
            return true;
        }
        if matches!(self.voice_memo.status_recording, RecordingStatus::Recording { .. }) {
            self.review_margin.review_document_error =
                Some("Finish recording before leaving this image.".into());
            return false;
        }
        match crate::review_documents::persist_edits(&mut self.canvas, config) {
            Ok(()) => {
                self.review_margin.review_document_error = None;
                true
            }
            Err(error) => {
                if error.to_string().contains("Update image") {
                    self.review_margin.review_image_update_required = true;
                }
                self.review_margin.review_document_error = Some(error.to_string());
                false
            }
        }
    }
    pub fn new(
        id: DocumentTabId,
        canvas: CanvasState,
        review_margin: ReviewMarginState,
        voice_memo: VoiceMemoState,
        has_user_content: bool,
    ) -> Self {
        let mut session = Self {
            id,
            canvas,
            review_margin,
            voice_memo,
            active_tool: CanvasTool::Select,
            active_note_tool: CanvasTool::Rectangle,
            active_point_tool: CanvasTool::PointOfInterest,
            active_cut_tool: CanvasTool::Crop,
            review_margin_open: true,
            has_user_content,
            tab_rect: None,
            close_button_rect: None,
        };
        session.restore_image_name();
        session
    }

    pub fn title(&self) -> &str {
        self.canvas
            .review_workspace
            .as_ref()
            .and_then(|workspace| workspace.display_name.as_deref())
            .unwrap_or(&self.canvas.document_name)
    }

    pub fn is_dirty(&self) -> bool {
        self.canvas.is_dirty
    }

    pub fn is_blank_sketchpad(&self) -> bool {
        self.canvas.is_blank_sketchpad
    }

    pub fn has_saved_path(&self) -> bool {
        self.canvas.last_saved_path.is_some()
            || self
                .canvas
                .review_workspace
                .as_ref()
                .is_some_and(crate::review_documents::ReviewWorkspace::has_saved_image)
    }

    pub fn is_populated(&self) -> bool {
        self.has_user_content
            || self.canvas.review_workspace.is_some()
            || self.canvas.is_dirty
            || !self.canvas.scene.annotations.is_empty()
            || !self.canvas.raster.pasted_layers.is_empty()
            || !self.canvas.voice_memos.is_empty()
            || !self.canvas.overview_notes.trim().is_empty()
            || self.canvas.is_blank_sketchpad
            || self.canvas.last_saved_path.is_some()
            || self.canvas.last_saved_smart_png.is_some()
            || self.canvas.can_undo()
            || self.canvas.can_redo()
    }

    pub fn refresh_populated_flag(&mut self) {
        if self.is_populated() {
            self.has_user_content = true;
        }
    }

    pub fn sync_from_topbar(&mut self, topbar: &crate::topbar::TopBarState) {
        self.active_tool = topbar.active_tool;
        self.active_note_tool = topbar.active_note_tool;
        self.active_point_tool = topbar.active_point_tool;
        self.active_cut_tool = topbar.active_cut_tool;
        self.review_margin_open = topbar.review_margin_open;
        if !self.review_margin_open {
            self.review_margin.cancel_pending_comment_focus();
        }
    }

    pub fn sync_to_chrome(&self, chrome: &mut CsdWindowChrome) {
        chrome.sync_from_canvas(&self.canvas);
        chrome.topbar.sync_tool_and_panel_state(
            self.active_tool,
            self.active_note_tool,
            self.active_point_tool,
            self.active_cut_tool,
            self.review_margin_open,
        );
    }

    pub fn finalize_before_switch(&mut self, config: &mut SoulSnipConfig) -> bool {
        self.canvas.cancel_active_drag();
        self.review_margin.cancel_pending_comment_focus();
        self.review_margin.layout.clear_all();
        if matches!(self.voice_memo.status_recording, RecordingStatus::Recording { .. }) {
            let _ = self.voice_memo.apply_action(VoiceMemoAction::StopRecording, &mut self.canvas);
        }
        self.voice_memo.stop_all_streams();
        let config_changed = self.review_margin.drain_pending_config_actions(config);
        self.refresh_populated_flag();
        config_changed
    }
}

/// Cohesive multi-tab document lifecycle and session manager.
#[derive(Clone, Debug)]
pub struct WorkspaceTabManager {
    pub sessions: Vec<DocumentSession>,
    pub active_tab_index: usize,
    pub next_tab_id: DocumentTabId,
    pub last_tab_bar_rect: Option<Rect>,
    pub last_new_tab_button_rect: Option<Rect>,
    pub last_new_window_button_rect: Option<Rect>,
    pub spawned_window_count: usize,
    pub last_spawned_window_path: Option<std::path::PathBuf>,
    pub rename_tab: Option<(DocumentTabId, String)>,
    pub delete_tab: Option<DocumentTabId>,
    pub(super) unsaved_close_tab: Option<DocumentTabId>,
    pub tab_action_error: Option<String>,
    pub pending_deletions: Vec<crate::review_documents::PendingWorkspaceDeletion>,
    pub(super) deletion_scan_directory: Option<std::path::PathBuf>,
}

impl Default for WorkspaceTabManager {
    fn default() -> Self {
        Self::new(CanvasState::default(), false)
    }
}

impl WorkspaceTabManager {
    pub fn new(initial_canvas: CanvasState, initial_has_content: bool) -> Self {
        let initial_session = DocumentSession::new(
            1,
            initial_canvas,
            ReviewMarginState::default(),
            VoiceMemoState::default(),
            initial_has_content,
        );
        Self {
            sessions: vec![initial_session],
            active_tab_index: 0,
            next_tab_id: 2,
            last_tab_bar_rect: None,
            last_new_tab_button_rect: None,
            last_new_window_button_rect: None,
            spawned_window_count: 0,
            last_spawned_window_path: None,
            rename_tab: None,
            delete_tab: None,
            unsaved_close_tab: None,
            tab_action_error: None,
            pending_deletions: Vec::new(),
            deletion_scan_directory: None,
        }
    }

    pub fn len(&self) -> usize {
        self.sessions.len()
    }

    pub fn is_empty(&self) -> bool {
        self.sessions.is_empty()
    }

    pub fn ensure_non_empty(&mut self) {
        if self.sessions.is_empty() {
            let id = self.next_tab_id.max(1);
            self.next_tab_id = id.saturating_add(1);
            self.sessions.push(DocumentSession::new(
                id,
                CanvasState::default(),
                ReviewMarginState::default(),
                VoiceMemoState::default(),
                false,
            ));
            self.active_tab_index = 0;
        } else if self.active_tab_index >= self.sessions.len() {
            self.active_tab_index = self.sessions.len() - 1;
        }
    }

    pub fn active_session(&self) -> &DocumentSession {
        let idx = self.active_tab_index.min(self.sessions.len().saturating_sub(1));
        &self.sessions[idx]
    }

    pub fn active_session_mut(&mut self) -> &mut DocumentSession {
        self.ensure_non_empty();
        let idx = self.active_tab_index;
        &mut self.sessions[idx]
    }

    pub fn active_tab_id(&self) -> DocumentTabId {
        self.sessions.get(self.active_tab_index).map(|s| s.id).unwrap_or(1)
    }

    pub fn active_tab_is_populated(&self) -> bool {
        self.sessions.get(self.active_tab_index).is_some_and(DocumentSession::is_populated)
    }

    pub fn build_fresh_voice_memo_state(&self) -> VoiceMemoState {
        if let Some(active) = self.sessions.get(self.active_tab_index) {
            let mut vm = active.voice_memo.clone();
            vm.stop_all_streams();
            vm
        } else {
            VoiceMemoState::default()
        }
    }

    pub fn sync_active_tab_metadata(&mut self, chrome: &mut CsdWindowChrome) {
        self.ensure_non_empty();
        let session = &mut self.sessions[self.active_tab_index];
        session.refresh_populated_flag();
        session.sync_from_topbar(&chrome.topbar);
        session.sync_to_chrome(chrome);
    }

    pub fn switch_to_tab(
        &mut self,
        target_index: usize,
        chrome: &mut CsdWindowChrome,
        config: &mut SoulSnipConfig,
    ) -> bool {
        self.switch_to_tab_with_persistence(target_index, chrome, config, true)
    }

    fn switch_to_tab_with_persistence(
        &mut self,
        target_index: usize,
        chrome: &mut CsdWindowChrome,
        config: &mut SoulSnipConfig,
        persist_outgoing: bool,
    ) -> bool {
        if target_index >= self.sessions.len() {
            return false;
        }
        if target_index == self.active_tab_index {
            self.sync_active_tab_metadata(chrome);
            return true;
        }

        self.ensure_non_empty();
        if let Some(outgoing) = self.sessions.get_mut(self.active_tab_index) {
            if persist_outgoing && !outgoing.prepare_managed_leave(config) {
                return false;
            }
            outgoing.sync_from_topbar(&chrome.topbar);
            let _ = outgoing.finalize_before_switch(config);
        }
        chrome.topbar.active_menu = None;
        chrome.topbar.active_submenu = None;
        chrome.topbar.open_dropdown_rect = None;

        self.active_tab_index = target_index;
        self.activate_current_tab(chrome, config);
        true
    }

    /// Shared incoming-session authority for switching and confirmed workspace deletion.
    pub(super) fn activate_current_tab(
        &mut self,
        chrome: &mut CsdWindowChrome,
        config: &mut SoulSnipConfig,
    ) {
        if let Some(incoming) = self.sessions.get(self.active_tab_index) {
            if let Some(workspace) = &incoming.canvas.review_workspace {
                workspace.restore_export_settings(config);
            }
            incoming.sync_to_chrome(chrome);
        }
        self.sync_active_tab_metadata(chrome);
    }

    pub fn switch_to_tab_id(
        &mut self,
        tab_id: DocumentTabId,
        chrome: &mut CsdWindowChrome,
        config: &mut SoulSnipConfig,
    ) -> bool {
        if let Some(idx) = self.sessions.iter().position(|s| s.id == tab_id) {
            self.switch_to_tab(idx, chrome, config)
        } else {
            false
        }
    }

    pub fn open_new_tab_with_canvas(
        &mut self,
        mut new_canvas: CanvasState,
        window_title_hint: Option<&str>,
        chrome: &mut CsdWindowChrome,
        config: &mut SoulSnipConfig,
    ) -> DocumentTabId {
        self.ensure_non_empty();
        if let Some(outgoing) = self.sessions.get_mut(self.active_tab_index) {
            if !outgoing.prepare_managed_leave(config) {
                let id = self.next_tab_id;
                self.next_tab_id = id.saturating_add(1);
                let mut margin = ReviewMarginState::new(outgoing.review_margin.width);
                margin.refresh_autoname(window_title_hint);
                let mut session =
                    DocumentSession::new(id, new_canvas, margin, VoiceMemoState::new(), true);
                session.canvas.document_name = format!("Pending capture #{id}.png");
                self.sessions.push(session);
                self.sync_active_tab_metadata(chrome);
                return id;
            }
            outgoing.sync_from_topbar(&chrome.topbar);
            let _ = outgoing.finalize_before_switch(config);
        }
        chrome.topbar.active_menu = None;
        chrome.topbar.active_submenu = None;
        chrome.topbar.open_dropdown_rect = None;

        new_canvas.bypass_empty_manifest_notes = config.bypass_empty_manifest_notes;
        let preferred_margin_width = self.active_session().review_margin.width;
        let mut new_review_margin = ReviewMarginState::new(preferred_margin_width);
        new_review_margin.refresh_autoname(window_title_hint);
        let mut new_voice_memo = self.build_fresh_voice_memo_state();
        new_voice_memo.sync_input_preference(config.preferred_audio_input_id.as_deref(), false);

        let new_id = self.next_tab_id;
        self.next_tab_id = self.next_tab_id.saturating_add(1);
        if new_canvas.document_name == crate::canvas::DEFAULT_CAPTURE_DOCUMENT_NAME
            && !self.sessions.is_empty()
        {
            new_canvas.document_name = format!("Capture #{new_id}.png");
        }

        let mut new_session =
            DocumentSession::new(new_id, new_canvas, new_review_margin, new_voice_memo, true);
        new_session.active_tool = CanvasTool::Select;
        new_session.active_note_tool = chrome.topbar.active_note_tool;
        new_session.active_point_tool = chrome.topbar.active_point_tool;
        new_session.active_cut_tool = chrome.topbar.active_cut_tool;
        new_session.review_margin_open = chrome.topbar.review_margin_open;
        new_session.sync_to_chrome(chrome);

        self.sessions.push(new_session);
        self.active_tab_index = self.sessions.len() - 1;
        self.sync_active_tab_metadata(chrome);
        new_id
    }

    pub fn open_new_blank_tab(
        &mut self,
        fit_viewport: Option<Rect>,
        chrome: &mut CsdWindowChrome,
        config: &mut SoulSnipConfig,
    ) -> DocumentTabId {
        let vp = fit_viewport
            .or_else(|| self.active_session().canvas.viewport.last_viewport_rect)
            .unwrap_or_else(|| Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 720.0)));
        let mut new_canvas = CanvasState::new_blank_sketchpad();
        new_canvas.viewport.fit_to_viewport(vp, 24.0);
        let new_id = self.next_tab_id;
        if new_id > 1 {
            new_canvas.document_name = format!("Blank Sketchpad #{new_id}.png");
        }
        self.open_new_tab_with_canvas(new_canvas, Some("Blank_Sketchpad"), chrome, config)
    }

    pub fn close_tab_at(
        &mut self,
        index: usize,
        chrome: &mut CsdWindowChrome,
        config: &mut SoulSnipConfig,
    ) -> bool {
        self.close_tab_with_persistence(index, chrome, config, true)
    }

    pub(super) fn close_confirmed_tab(
        &mut self,
        index: usize,
        chrome: &mut CsdWindowChrome,
        config: &mut SoulSnipConfig,
    ) -> bool {
        self.close_tab_with_persistence(index, chrome, config, false)
    }

    fn close_tab_with_persistence(
        &mut self,
        index: usize,
        chrome: &mut CsdWindowChrome,
        config: &mut SoulSnipConfig,
        persist_outgoing: bool,
    ) -> bool {
        if index >= self.sessions.len() {
            return false;
        }
        if self.sessions.len() <= 1 {
            let fresh_vm = self.build_fresh_voice_memo_state();
            let vp = self.sessions[0].canvas.viewport.last_viewport_rect;
            let id = self.sessions[0].id;
            if persist_outgoing && !self.sessions[0].prepare_managed_leave(config) {
                return false;
            }
            let _ = self.sessions[0].finalize_before_switch(config);
            chrome.topbar.active_menu = None;
            chrome.topbar.active_submenu = None;
            chrome.topbar.open_dropdown_rect = None;
            let mut reset_canvas = CanvasState::default();
            reset_canvas.bypass_empty_manifest_notes = config.bypass_empty_manifest_notes;
            reset_canvas.viewport.last_viewport_rect = vp;
            let preferred_margin_width = self
                .sessions
                .first()
                .map(|s| s.review_margin.width)
                .unwrap_or(crate::review_margin::DEFAULT_REVIEW_MARGIN_WIDTH);
            let mut reset_session = DocumentSession::new(
                id,
                reset_canvas,
                ReviewMarginState::new(preferred_margin_width),
                fresh_vm,
                false,
            );
            reset_session.active_tool = CanvasTool::Select;
            reset_session.active_note_tool = chrome.topbar.active_note_tool;
            reset_session.active_point_tool = chrome.topbar.active_point_tool;
            reset_session.active_cut_tool = chrome.topbar.active_cut_tool;
            reset_session.review_margin_open = chrome.topbar.review_margin_open;
            reset_session.sync_to_chrome(chrome);
            self.sessions[0] = reset_session;
            self.active_tab_index = 0;
            self.sync_active_tab_metadata(chrome);
            return true;
        }

        if index == self.active_tab_index {
            let neighbor = if index + 1 < self.sessions.len() { index + 1 } else { index - 1 };
            if !self.switch_to_tab_with_persistence(neighbor, chrome, config, persist_outgoing) {
                return false;
            }
        } else if persist_outgoing {
            let mut inactive_config = config.clone();
            if let Some(workspace) = &self.sessions[index].canvas.review_workspace {
                workspace.restore_export_settings(&mut inactive_config);
            }
            if !self.sessions[index].prepare_managed_leave(&inactive_config) {
                return false;
            }
        }

        self.sessions.remove(index);
        if self.active_tab_index > index {
            self.active_tab_index -= 1;
        } else if self.active_tab_index >= self.sessions.len() {
            self.active_tab_index = self.sessions.len() - 1;
        }
        self.sync_active_tab_metadata(chrome);
        true
    }

    pub fn close_active_tab(
        &mut self,
        chrome: &mut CsdWindowChrome,
        config: &mut SoulSnipConfig,
    ) -> bool {
        self.close_tab_at(self.active_tab_index, chrome, config)
    }

    pub fn next_tab(&mut self, chrome: &mut CsdWindowChrome, config: &mut SoulSnipConfig) -> bool {
        if self.sessions.len() <= 1 {
            return false;
        }
        let next_idx = (self.active_tab_index + 1) % self.sessions.len();
        self.switch_to_tab(next_idx, chrome, config)
    }

    pub fn previous_tab(
        &mut self,
        chrome: &mut CsdWindowChrome,
        config: &mut SoulSnipConfig,
    ) -> bool {
        if self.sessions.len() <= 1 {
            return false;
        }
        let prev_idx = if self.active_tab_index == 0 {
            self.sessions.len() - 1
        } else {
            self.active_tab_index - 1
        };
        self.switch_to_tab(prev_idx, chrome, config)
    }

    pub fn open_current_document_in_new_window(
        &mut self,
        chrome: &mut CsdWindowChrome,
        security_guard: &AirGapSecurityGuard,
    ) -> bool {
        self.sync_active_tab_metadata(chrome);
        let temp_dir = std::env::temp_dir().join("SoulSnip_Windows");
        let _ = std::fs::create_dir_all(&temp_dir);
        let tab_id = self.active_tab_id();
        let handoff_path =
            temp_dir.join(format!("soulsnip_window_{}_{}.png", std::process::id(), tab_id));

        let session = self.active_session_mut();
        let was_dirty = session.canvas.is_dirty;
        let prev_saved_path = session.canvas.last_saved_path.clone();
        if session.canvas.export_smart_png_to_file(&handoff_path, false).is_err() {
            return false;
        }
        // Preserve original dirty / saved path status on the source tab
        session.canvas.is_dirty = was_dirty;
        session.canvas.last_saved_path = prev_saved_path;

        if let Ok(exe_path) = std::env::current_exe() {
            let is_standalone_exe = exe_path
                .file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(|stem| stem.eq_ignore_ascii_case("soulsnip"));
            if is_standalone_exe && !security_guard.is_air_gapped() {
                let _ = std::process::Command::new(&exe_path).arg(&handoff_path).spawn();
            }
        }

        self.spawned_window_count = self.spawned_window_count.saturating_add(1);
        self.last_spawned_window_path = Some(handoff_path);
        true
    }
}

impl std::ops::Index<usize> for WorkspaceTabManager {
    type Output = DocumentSession;

    fn index(&self, index: usize) -> &Self::Output {
        &self.sessions[index]
    }
}

impl std::ops::IndexMut<usize> for WorkspaceTabManager {
    fn index_mut(&mut self, index: usize) -> &mut Self::Output {
        &mut self.sessions[index]
    }
}

impl std::ops::Deref for WorkspaceTabManager {
    type Target = DocumentSession;

    fn deref(&self) -> &Self::Target {
        self.active_session()
    }
}

impl std::ops::DerefMut for WorkspaceTabManager {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.active_session_mut()
    }
}

/// Deterministic outcome when the SoulSnip Studio window is requested to close.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseWindowDecision {
    /// Close was intercepted and the in-app Keep Running / Quit confirmation modal was opened (`WindowCloseBehavior::Ask`).
    PromptOpened,
    /// Studio window was parked in the system tray while background hotkeys and tray daemon continue running (`WindowCloseBehavior::KeepRunningInTray`).
    ParkedInTray,
    /// Background daemons were stopped and `ViewportCommand::Close` was emitted (`WindowCloseBehavior::QuitApplication`).
    QuitApplication,
    /// User cancelled the close confirmation modal (`Cancel` button or `Escape` key), keeping the Studio window open.
    Cancelled,
}

pub(super) fn effective_window_close_behavior(
    requested: WindowCloseBehavior,
    tray_available: bool,
) -> WindowCloseBehavior {
    if tray_available { requested } else { WindowCloseBehavior::QuitApplication }
}
