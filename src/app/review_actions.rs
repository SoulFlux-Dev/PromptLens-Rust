//! Review action dispatch and draft restoration for saved review workspaces.
use super::*;

impl SoulSnipApp {
    pub(super) fn process_review_document_actions(&mut self, ctx: &egui::Context) {
        let actions = std::mem::take(
            &mut self.tabs.active_session_mut().review_margin.review_document_actions,
        );
        for action in actions {
            let session = self.tabs.active_session_mut();
            if matches!(session.voice_memo.status_recording, RecordingStatus::Recording { .. }) {
                self.export_notice =
                    Some("Finish recording before changing review documents.".into());
                continue;
            }
            let before = session.canvas.review_workspace.as_ref().map(|ws| ws.generation);
            let result = if action == crate::review_documents::ReviewDocumentAction::RecoverPrevious
                && session.canvas.review_workspace.is_none()
            {
                session
                    .review_margin
                    .review_recovery_path
                    .as_deref()
                    .ok_or_else(|| {
                        crate::smart_png::SmartPngError::IoError(
                            "No recovery candidate selected".into(),
                        )
                    })
                    .and_then(crate::review_documents::recover_previous)
                    .map(|canvas| {
                        if let Some(workspace) = &canvas.review_workspace {
                            workspace.restore_export_settings(&mut self.config);
                        }
                        session.canvas = canvas;
                    })
            } else {
                crate::review_documents::transition(
                    &mut session.canvas,
                    &mut self.config,
                    &session.review_margin.export_base_name,
                    action.clone(),
                )
            };
            let committed = result.is_ok()
                || before != session.canvas.review_workspace.as_ref().map(|ws| ws.generation);
            if committed {
                let base = session.review_margin.export_base_name.clone();
                let width = session.review_margin.width;
                session.voice_memo.stop_all_streams();
                session.voice_memo = VoiceMemoState::new();
                session.review_margin = ReviewMarginState::new(width);
                session.review_margin.export_base_name = base;
                // Only a successful explicit reload/recovery discards the editable draft.
                if result.is_ok()
                    && matches!(
                        action,
                        crate::review_documents::ReviewDocumentAction::ReloadSaved
                            | crate::review_documents::ReviewDocumentAction::RecoverPrevious
                    )
                {
                    session.restore_image_name();
                }
                self.chrome.topbar.active_tool = CanvasTool::Select;
                if let Some(id) = ctx.memory(|memory| memory.focused()) {
                    ctx.memory_mut(|memory| memory.surrender_focus(id));
                }
            }
            self.export_notice = Some(match result {
                Ok(()) => "Review document saved.".into(),
                Err(error) => {
                    let message = error.to_string();
                    if message.contains("Update image") {
                        session.review_margin.review_image_update_required = true;
                    }
                    session.review_margin.review_document_error = Some(message.clone());
                    message
                }
            });
            ctx.request_repaint();
        }
    }
}
