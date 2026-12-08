//! Focus management and keyboard routing for review margin comment editors.

use super::{AnnotationId, AnnotationScene, CanvasState, Id, ReviewMarginState, TextEdit};

impl super::ReviewMarginAction {
    pub(super) fn is_supported(&self, canvas: &CanvasState) -> bool {
        use super::ReviewMarginAction::*;
        match self {
            ToggleSelectCard(id)
            | ShiftAddToGroup(id)
            | MergeWithPrevious(id)
            | UngroupCard(id)
            | UngroupComponentPill(id)
            | RemoveComponentFromGroup(id) => canvas.can_group_comment_card(*id),
            DragMergeCards { source_id, target_id } => {
                canvas.can_group_comment_card(*source_id)
                    && canvas.can_group_comment_card(*target_id)
            }
            MoveComponentToCard { component_id, target_card_id } => {
                canvas.can_group_comment_card(*component_id)
                    && canvas.can_group_comment_card(*target_card_id)
            }
            GroupAnnotations(ids) => ids.iter().all(|id| canvas.can_group_component(*id)),
            _ => true,
        }
    }
}

impl ReviewMarginState {
    /// Reveals the shared comment for a user-created review component.
    /// Call only at the canvas pointer creation boundary, never during selection or restore.
    pub fn focus_new_component_comment(&mut self, canvas: &CanvasState, id: AnnotationId) -> bool {
        let groups =
            AnnotationScene::build_consolidated_review_groups(&canvas.review_annotations());
        let Some(group) = groups.iter().find(|group| group.contains_id(id)) else {
            return false;
        };
        let anchor_id = group.primary_item().id;
        for member in &group.members {
            self.set_card_expanded(member.id, true);
        }
        self.pending_comment_focus_id = Some(anchor_id);
        self.pending_overview_focus = false;
        self.active_editor_id = Some(anchor_id);
        self.overview_editor_active = false;
        self.last_selected_comment_box = Some(anchor_id);
        true
    }

    /// Expands and focuses the pinned Image Overview comment editor with cursor at the end.
    pub fn focus_overview_comment(&mut self) {
        self.overview_expanded = true;
        self.last_selected_comment_box = None;
        self.pending_comment_focus_id = None;
        self.active_editor_id = None;
        self.pending_overview_focus = true;
        self.overview_editor_active = true;
    }

    /// Resume typing in the pinned Image Overview editor after auto-inserting a reference token.
    pub(super) fn prepare_overview_focus(&mut self, ctx: &egui::Context, text: &str) -> bool {
        if !self.pending_overview_focus {
            return false;
        }
        self.pending_overview_focus = false;
        let editor = Id::new("soulsnip_overview_notes_editor");
        let mut state = TextEdit::load_state(ctx, editor).unwrap_or_default();
        state.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(
            text.chars().count(),
        ))));
        TextEdit::store_state(ctx, editor, state);
        ctx.memory_mut(|memory| memory.request_focus(editor));
        true
    }

    /// Resume typing after a canvas-created component, including an appended inline token.
    pub(super) fn prepare_comment_focus(
        &mut self,
        ctx: &egui::Context,
        id: AnnotationId,
        text: &str,
    ) -> bool {
        if self.pending_comment_focus_id != Some(id) {
            return false;
        }
        self.pending_comment_focus_id = None;
        let editor = Id::new(("soulsnip_card_comment_editor", id));
        let mut state = TextEdit::load_state(ctx, editor).unwrap_or_default();
        state.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(
            text.chars().count(),
        ))));
        TextEdit::store_state(ctx, editor, state);
        ctx.memory_mut(|memory| memory.request_focus(editor));
        true
    }

    /// Cancels an unrendered creation handoff when its panel or document is deactivated.
    pub fn cancel_pending_comment_focus(&mut self) {
        if let Some(id) = self.pending_comment_focus_id.take()
            && self.active_editor_id == Some(id)
        {
            self.active_editor_id = None;
        }
        if self.pending_overview_focus {
            self.pending_overview_focus = false;
            self.overview_editor_active = false;
        }
    }
}
