//! Tab naming, confirmed deletion, and modal input policy.
use super::*;

impl WorkspaceTabManager {
    pub(super) fn render_pending_deletion_retry(&mut self, ui: &mut Ui) -> Option<Rect> {
        let pending = self.pending_deletions.first()?;
        let response = ui.button("Retry folder deletion").on_hover_text(&pending.last_error);
        if response.clicked() {
            self.retry_pending_deletions();
        }
        Some(response.rect)
    }

    pub(super) fn render_tab_context_menu(&mut self, ui: &mut Ui, index: usize, id: DocumentTabId) {
        if ui.button("Rename tab...").clicked() {
            self.rename_tab =
                Some((id, self.sessions[index].review_margin.export_base_name.clone()));
            self.tab_action_error = None;
            ui.close();
        }
        if ui
            .add_enabled(
                self.sessions[index].canvas.review_workspace.is_some(),
                egui::Button::new("Delete image folder..."),
            )
            .clicked()
        {
            self.delete_tab = Some(id);
            self.tab_action_error = None;
            ui.close();
        }
    }
    pub(super) fn discover_pending_deletions(&mut self, directory: &std::path::Path) {
        if self.deletion_scan_directory.as_deref() == Some(directory) {
            return;
        }
        self.deletion_scan_directory = Some(directory.to_path_buf());
        for pending in crate::review_documents::PendingWorkspaceDeletion::discover(directory) {
            if !self.pending_deletions.iter().any(|item| item.ticket == pending.ticket) {
                self.pending_deletions.push(pending);
            }
        }
    }

    pub fn retry_pending_deletions(&mut self) {
        self.pending_deletions.retain_mut(|pending| match pending.retry() {
            Ok(()) => false,
            Err(error) => {
                pending.last_error = error.to_string();
                true
            }
        });
        self.tab_action_error =
            self.pending_deletions.first().map(|pending| pending.last_error.clone());
    }
    pub fn tab_action_open(&self) -> bool {
        self.rename_tab.is_some() || self.delete_tab.is_some() || self.unsaved_close_tab.is_some()
    }

    /// State Authority: extend the tab manager for confirmed managed-folder removal.
    pub fn delete_tab_workspace(
        &mut self,
        id: DocumentTabId,
        chrome: &mut CsdWindowChrome,
        config: &mut SoulSnipConfig,
    ) -> Result<(), crate::smart_png::SmartPngError> {
        use crate::smart_png::SmartPngError;
        let session = self
            .sessions
            .iter()
            .find(|session| session.id == id)
            .ok_or_else(|| SmartPngError::IoError("The tab is no longer open.".into()))?;
        let workspace = session.canvas.review_workspace.as_ref().ok_or_else(|| {
            SmartPngError::IoError("Save this image before deleting its managed folder.".into())
        })?;
        let root = workspace.directory().map(std::path::Path::to_path_buf);
        let owns_root = |session: &DocumentSession| {
            session
                .canvas
                .review_workspace
                .as_ref()
                .is_some_and(|workspace| workspace.directory() == root.as_deref())
        };
        if self.sessions.iter().filter(|session| owns_root(session)).any(|session| {
            matches!(session.voice_memo.status_recording, RecordingStatus::Recording { .. })
                || session.canvas.drag_mode.is_some()
        }) {
            return Err(SmartPngError::IoError(
                "Finish recording and canvas interactions before deleting this folder.".into(),
            ));
        }
        if let Some(pending) = workspace.delete_directory()? {
            self.pending_deletions.push(pending);
        }
        let active_id = self.active_tab_id();
        self.sessions.retain_mut(|session| {
            if owns_root(session) {
                session.voice_memo.stop_all_streams();
                false
            } else {
                true
            }
        });
        let retained_active = self.sessions.iter().position(|session| session.id == active_id);
        self.active_tab_index = retained_active.unwrap_or(0);
        self.ensure_non_empty();
        self.rename_tab = None;
        self.delete_tab = None;
        self.tab_action_error = None;
        if retained_active.is_none() {
            self.activate_current_tab(chrome, config);
        } else {
            self.sync_active_tab_metadata(chrome);
        }
        Ok(())
    }
}

impl SoulSnipApp {
    pub(super) fn request_tab_close(&mut self, index: usize) {
        let Some(session) = self.tabs.sessions.get(index) else {
            return;
        };
        if session.is_populated() && !session.has_saved_path() {
            self.tabs.unsaved_close_tab = Some(session.id);
            self.tabs.tab_action_error = None;
            let canvas = &mut self.tabs.active_session_mut().canvas;
            canvas.cancel_active_drag();
            canvas.close_context_menu();
        } else {
            self.tabs.close_tab_at(index, &mut self.chrome, &mut self.config);
        }
    }

    fn render_unsaved_close_modal(&mut self, ctx: &egui::Context, id: DocumentTabId) {
        enum Decision {
            Save,
            Delete,
        }

        let Some(index) = self.tabs.sessions.iter().position(|session| session.id == id) else {
            self.tabs.unsaved_close_tab = None;
            self.tabs.tab_action_error = None;
            return;
        };
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::new("soulsnip_close_unsaved_tab")).show(ctx, |ui| {
            ui.heading("Save this image?");
            ui.label(self.tabs.sessions[index].title());
            ui.label("Delete closes the tab and discards this unsaved image.");
            if let Some(error) = &self.tabs.tab_action_error {
                ui.label(error);
            }
            ui.horizontal(|ui| {
                let save = ui.button("Save").clicked();
                let delete = ui.button("Delete").clicked();
                cancel = ui.button("Cancel").clicked();
                if save {
                    Some(Decision::Save)
                } else if delete {
                    Some(Decision::Delete)
                } else {
                    None
                }
            })
            .inner
        });
        if cancel || modal.should_close() {
            self.tabs.unsaved_close_tab = None;
            self.tabs.tab_action_error = None;
            return;
        }
        match modal.inner {
            None => return,
            Some(Decision::Delete) => {}
            Some(Decision::Save) => {
                let mut config = self.config.clone();
                config.apply_router_bounds(&self.path_router);
                let session = &mut self.tabs.sessions[index];
                if let Some(workspace) = &session.canvas.review_workspace {
                    workspace.restore_export_settings(&mut config);
                }
                match session.save_review_to_disk(&config, &mut self.clipboard) {
                    Ok(path) => {
                        self.export_notice = Some(format!("Document saved: {}", path.display()));
                    }
                    Err(error) => {
                        self.tabs.tab_action_error = Some(format!("Save failed: {error}"));
                        return;
                    }
                }
            }
        }
        self.tabs.close_confirmed_tab(index, &mut self.chrome, &mut self.config);
        self.tabs.unsaved_close_tab = None;
        self.tabs.tab_action_error = None;
    }

    pub(super) fn render_tab_action_modal(&mut self, ctx: &egui::Context) {
        if let Some(id) = self.tabs.unsaved_close_tab {
            self.render_unsaved_close_modal(ctx, id);
        } else if let Some((id, mut name)) = self.tabs.rename_tab.clone() {
            let mut apply = false;
            let mut cancel = false;
            let modal = egui::Modal::new(egui::Id::new("soulsnip_rename_tab")).show(ctx, |ui| {
                ui.heading("Rename tab");
                ui.label("Image name (saved with this workspace)");
                ui.text_edit_singleline(&mut name);
                if let Some(error) = &self.tabs.tab_action_error {
                    ui.label(error);
                }
                ui.horizontal(|ui| {
                    apply = ui.button("Rename").clicked();
                    cancel = ui.button("Cancel").clicked();
                });
            });
            self.tabs.rename_tab = Some((id, name.clone()));
            if cancel || modal.should_close() {
                self.tabs.rename_tab = None;
                self.tabs.tab_action_error = None;
            } else if apply {
                let result = self
                    .tabs
                    .sessions
                    .iter_mut()
                    .find(|session| session.id == id)
                    .ok_or_else(|| {
                        crate::smart_png::SmartPngError::IoError(
                            "The tab is no longer open.".into(),
                        )
                    })
                    .and_then(|session| session.rename(&name));
                match result {
                    Ok(()) => {
                        self.tabs.rename_tab = None;
                        self.tabs.tab_action_error = None;
                    }
                    Err(error) => self.tabs.tab_action_error = Some(error.to_string()),
                }
            }
        } else if let Some(id) = self.tabs.delete_tab {
            let mut confirm = false;
            let mut cancel = false;
            let modal = egui::Modal::new(egui::Id::new("soulsnip_delete_tab")).show(ctx, |ui| {
                ui.heading("Delete image folder?");
                if let Some(session) = self.tabs.sessions.iter().find(|session| session.id == id) {
                    ui.label(session.title());
                    if let Some(root) = session.canvas.review_workspace.as_ref().and_then(|workspace| workspace.directory()) {
                        ui.label(root.display().to_string());
                    }
                }
                ui.label("Permanently delete this .soulsnip folder, all review context and unsaved edits, and close its tabs. This cannot be undone.");
                if let Some(error) = &self.tabs.tab_action_error { ui.label(error); }
                ui.horizontal(|ui| {
                    confirm = ui.button("Delete folder").clicked();
                    cancel = ui.button("Cancel").clicked();
                });
            });
            if cancel || modal.should_close() {
                self.tabs.delete_tab = None;
                self.tabs.tab_action_error = None;
            } else if confirm
                && let Err(error) =
                    self.tabs.delete_tab_workspace(id, &mut self.chrome, &mut self.config)
            {
                self.tabs.tab_action_error = Some(error.to_string());
            }
        }
    }
}

impl DocumentSession {
    pub(super) fn save_review_to_disk(
        &mut self,
        config: &SoulSnipConfig,
        clipboard: &mut ClipboardPipeline,
    ) -> Result<std::path::PathBuf, crate::smart_png::SmartPngError> {
        if matches!(self.voice_memo.status_recording, RecordingStatus::Recording { .. }) {
            return Err(crate::smart_png::SmartPngError::IoError(
                "Finish recording before saving a review document.".into(),
            ));
        }
        ExportCoordinator::save_review_document(
            &mut self.canvas,
            &mut self.review_margin,
            config,
            clipboard,
        )?;
        let workspace = self.canvas.review_workspace.as_ref().unwrap();
        let (path, bytes) = workspace.active_smart_png()?;
        self.canvas.document_name = workspace
            .image_name()
            .unwrap_or_else(|| path.file_name().unwrap_or_default().to_string_lossy().into_owned());
        self.canvas.last_saved_path = Some(path.clone());
        self.canvas.last_saved_smart_png = Some(bytes);
        self.canvas.history.mark_saved();
        self.canvas.is_dirty = false;
        Ok(path)
    }

    pub(super) fn restore_image_name(&mut self) {
        if let Some(workspace) = &self.canvas.review_workspace
            && let Some(name) = &workspace.display_name
        {
            self.review_margin.export_base_name = name.clone();
            self.canvas.document_name = workspace.image_name().unwrap();
        }
    }

    pub fn rename(&mut self, raw: &str) -> Result<(), crate::smart_png::SmartPngError> {
        let name = crate::review_documents::ReviewWorkspace::normalize_image_name(raw)?;
        if let Some(workspace) = &mut self.canvas.review_workspace {
            workspace.rename(&name)?;
        }
        self.canvas.document_name = format!("{name}.png");
        self.review_margin.export_base_name = name;
        if self.canvas.review_workspace.is_none() {
            self.canvas.is_dirty = true;
        }
        self.has_user_content = true;
        Ok(())
    }
}
