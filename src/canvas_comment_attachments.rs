//! Comment attachment targets for pasted and flattened canvas image layers.

use super::*;

/// Independent review note. Geometry and selection remain owned by its target.
#[derive(Clone, Debug, PartialEq)]
pub struct AttachedComment {
    pub id: AnnotationId,
    pub target: CanvasContextMenuTarget,
    pub text: String,
}

/// Identity and geometry of an image already baked into a review document's base.
/// This record contains no pixels and must never be painted as image content.
#[derive(Clone, Debug, PartialEq)]
pub struct FlattenedImageTarget {
    pub id: AnnotationId,
    pub rect: Rect,
}

impl AnnotationScene {
    pub(crate) fn valid_comment_identities(
        annotation_ids: impl IntoIterator<Item = AnnotationId>,
        image_ids: impl IntoIterator<Item = AnnotationId>,
        notes: &[AttachedComment],
    ) -> bool {
        let mut occupied = std::collections::BTreeSet::new();
        let mut annotations = std::collections::BTreeSet::new();
        let mut images = std::collections::BTreeSet::new();
        for (ids, target_ids) in [
            (annotation_ids.into_iter().collect::<Vec<_>>(), &mut annotations),
            (image_ids.into_iter().collect::<Vec<_>>(), &mut images),
        ] {
            for id in ids {
                if id == 0 || id == AnnotationId::MAX || !occupied.insert(id) {
                    return false;
                }
                target_ids.insert(id);
            }
        }
        notes.iter().all(|note| {
            note.id != 0
                && note.id != AnnotationId::MAX
                && occupied.insert(note.id)
                && match note.target {
                    CanvasContextMenuTarget::Annotation(id) => annotations.contains(&id),
                    CanvasContextMenuTarget::PastedImageLayer(id) => images.contains(&id),
                }
        })
    }

    pub fn flattened_image_targets(&self) -> &[FlattenedImageTarget] {
        &self.flattened_image_targets
    }

    pub(super) fn retire_pasted_layer_comments(&mut self, id: AnnotationId) {
        self.attached_comments
            .retain(|note| note.target != CanvasContextMenuTarget::PastedImageLayer(id));
    }

    pub fn attached_comments(&self) -> &[AttachedComment] {
        &self.attached_comments
    }

    fn restore_attached_comments(
        &mut self,
        notes: Vec<AttachedComment>,
        layer_ids: &[AnnotationId],
    ) -> bool {
        if !Self::valid_comment_identities(
            self.annotations.iter().map(|item| item.id),
            layer_ids
                .iter()
                .copied()
                .chain(self.flattened_image_targets.iter().map(|target| target.id)),
            &notes,
        ) {
            return false;
        }
        for note in &notes {
            self.advance_id_past(note.id);
        }
        self.attached_comments = notes;
        true
    }

    pub(crate) fn replay_retired_comments(
        &mut self,
        notes: &[(usize, AttachedComment)],
        restore: bool,
    ) {
        let mut ids = std::collections::BTreeSet::new();
        if restore
            && notes.iter().any(|(_, note)| {
                note.id == 0
                    || note.id == AnnotationId::MAX
                    || note.id == note.target.id()
                    || !ids.insert(note.id)
                    || self.annotations.iter().any(|item| item.id == note.id)
            })
        {
            return;
        }
        self.attached_comments
            .retain(|note| !notes.iter().any(|(_, removed)| removed.id == note.id));
        if restore {
            for (index, note) in notes {
                self.advance_id_past(note.id);
                self.attached_comments
                    .insert((*index).min(self.attached_comments.len()), note.clone());
            }
        }
    }

    pub(super) fn comment_component_id(&self, id: AnnotationId) -> AnnotationId {
        self.attached_comments.iter().find(|note| note.id == id).map_or(id, |note| note.target.id())
    }

    pub(crate) fn replay_attached_comment(
        &mut self,
        id: AnnotationId,
        index: usize,
        value: &Option<AttachedComment>,
    ) -> bool {
        if value.as_ref().is_some_and(|note| {
            note.id != id
                || id == 0
                || id == AnnotationId::MAX
                || note.target.id() == id
                || self.annotations.iter().any(|item| item.id == id)
        }) {
            return false;
        }
        self.attached_comments.retain(|note| note.id != id);
        if let Some(note) = value {
            self.advance_id_past(note.id);
            self.attached_comments.insert(index.min(self.attached_comments.len()), note.clone());
        }
        true
    }
}

impl CanvasState {
    pub(crate) fn map_flattened_image_targets(
        &mut self,
        mut map: impl FnMut(Rect) -> Option<Rect>,
    ) {
        for mut target in std::mem::take(&mut self.scene.flattened_image_targets) {
            if let Some(rect) = map(target.rect).filter(|rect| rect.is_positive()) {
                target.rect = rect;
                self.scene.flattened_image_targets.push(target);
            } else {
                self.scene.retire_pasted_layer_comments(target.id);
                if self.raster.selected_pasted_layer_id == Some(target.id) {
                    self.raster.selected_pasted_layer_id = None;
                }
            }
        }
    }

    pub(super) fn paint_flattened_comment_targets(
        &self,
        painter: &egui::Painter,
        viewport: Rect,
        palette: &SoulSnipPalette,
    ) {
        for target in &self.scene.flattened_image_targets {
            let selected = self.raster.selected_pasted_layer_id == Some(target.id);
            if selected || self.is_image_comment_target_hovered(target.id) {
                painter.rect_stroke(
                    Rect::from_two_pos(
                        self.viewport.doc_to_screen(target.rect.min, viewport),
                        self.viewport.doc_to_screen(target.rect.max, viewport),
                    ),
                    CornerRadius::same(2),
                    Stroke::new(
                        if selected { 2.0 } else { 1.2 },
                        if selected {
                            palette.accent_primary
                        } else {
                            palette.accent_primary.gamma_multiply(0.55)
                        },
                    ),
                    egui::StrokeKind::Outside,
                );
            }
        }
    }

    pub(crate) fn image_comment_target_rect(&self, id: AnnotationId) -> Option<Rect> {
        self.raster
            .pasted_layers
            .iter()
            .find(|layer| layer.id == id)
            .map(|layer| layer.rect)
            .or_else(|| {
                self.scene
                    .flattened_image_targets
                    .iter()
                    .find(|target| target.id == id)
                    .map(|target| target.rect)
            })
    }

    pub(crate) fn is_image_comment_target_hovered(&self, id: AnnotationId) -> bool {
        self.scene.hovered_id.is_some_and(|hovered| match self.attached_comment(hovered) {
            Some(note) => note.target == CanvasContextMenuTarget::PastedImageLayer(id),
            None => hovered == id,
        })
    }

    pub(crate) fn hit_test_flattened_image_target(&self, position: Pos2) -> Option<AnnotationId> {
        self.scene
            .flattened_image_targets
            .iter()
            .rev()
            .find(|target| target.rect.contains(position))
            .map(|target| target.id)
    }

    pub(crate) fn restore_attached_comments(&mut self, notes: Vec<AttachedComment>) -> bool {
        let layer_ids: Vec<_> = self.raster.pasted_layers.iter().map(|layer| layer.id).collect();
        self.scene.restore_attached_comments(notes, &layer_ids)
    }

    pub(crate) fn retire_comment_targets(
        &mut self,
        command: CanvasCommand,
        targets: &[CanvasContextMenuTarget],
    ) -> CanvasCommand {
        let notes: Vec<_> = self
            .scene
            .attached_comments
            .iter()
            .enumerate()
            .filter(|(_, note)| targets.contains(&note.target))
            .map(|(index, note)| (index, note.clone()))
            .collect();
        if notes.is_empty() {
            return command;
        }
        self.scene.replay_retired_comments(&notes, false);
        CanvasCommand::WithRetiredComments { command: Box::new(command), notes, restore: false }
    }

    pub(crate) fn can_group_comment_card(&self, id: AnnotationId) -> bool {
        self.attached_comment(id).is_none()
            && self
                .scene
                .annotations
                .iter()
                .any(|item| item.id == id && item.is_review_margin_annotation())
    }

    pub(crate) fn can_group_component(&self, id: AnnotationId) -> bool {
        self.attached_comment(id).is_none()
            && self
                .scene
                .annotations
                .iter()
                .any(|item| item.id == id && !matches!(item.kind, AnnotationKind::Redaction { .. }))
    }

    pub(crate) fn is_comment_card(&self, id: AnnotationId) -> bool {
        self.attached_comment(id).is_some_and(|note| self.comment_target_exists(note.target))
            || self
                .scene
                .annotations
                .iter()
                .any(|item| item.id == id && item.is_review_margin_annotation())
    }

    pub(crate) fn review_comment_count(&self) -> usize {
        let regional_cards = self
            .scene
            .annotations
            .iter()
            .filter(|item| item.is_review_margin_annotation())
            .map(AnnotationItem::effective_group_id)
            .collect::<std::collections::BTreeSet<_>>();
        regional_cards.len() + self.scene.attached_comments.len()
    }

    pub(super) fn comment_target_exists(&self, target: CanvasContextMenuTarget) -> bool {
        match target {
            CanvasContextMenuTarget::Annotation(id) => {
                self.scene.annotations.iter().any(|item| item.id == id)
            }
            CanvasContextMenuTarget::PastedImageLayer(id) => {
                self.image_comment_target_rect(id).is_some()
            }
        }
    }

    pub(crate) fn live_attached_comments(&self) -> Vec<AttachedComment> {
        self.scene
            .attached_comments
            .iter()
            .filter(|note| self.comment_target_exists(note.target))
            .cloned()
            .collect()
    }

    pub(crate) fn comment_card_members(&self, id: AnnotationId) -> Vec<AnnotationId> {
        if self.attached_comment(id).is_some() { vec![id] } else { self.scene.group_members(id) }
    }

    /// The only projection from stored attachments to existing card/export surfaces.
    /// Clones carry live target geometry but are never inserted into the canvas scene.
    pub fn review_annotations(&self) -> Vec<AnnotationItem> {
        let mut items = self.scene.annotations.clone();
        if self.scene.attached_comments.is_empty() {
            return items;
        }
        let annotations: std::collections::BTreeMap<_, _> =
            self.scene.annotations.iter().map(|item| (item.id, item)).collect();
        for note in &self.scene.attached_comments {
            let mut item = match note.target {
                CanvasContextMenuTarget::Annotation(id) => {
                    let Some(&item) = annotations.get(&id) else {
                        continue;
                    };
                    item.clone()
                }
                CanvasContextMenuTarget::PastedImageLayer(id) => {
                    let Some(rect) = self.image_comment_target_rect(id) else {
                        continue;
                    };
                    AnnotationItem {
                        id,
                        badge_number: id.min(u32::MAX as u64) as u32,
                        kind: AnnotationKind::Rectangle { rect },
                        stroke_width: 1.0,
                        scale: 1.0,
                        color: Color32::from_rgb(76, 154, 255),
                        comment: String::new(),
                        group_id: None,
                        has_comment_box: true,
                        linked_to_overview: false,
                    }
                }
            };
            // Redaction attachments describe the mask without exposing source pixels.
            if let AnnotationKind::Redaction { rect, .. } = item.kind {
                item.kind = AnnotationKind::Rectangle { rect };
            }
            item.id = note.id;
            item.comment = note.text.clone();
            item.group_id = None;
            item.has_comment_box = true;
            item.linked_to_overview = false;
            items.push(item);
        }
        items
    }

    pub(crate) fn attached_comment(&self, id: AnnotationId) -> Option<&AttachedComment> {
        self.scene.attached_comments.iter().find(|note| note.id == id)
    }

    pub(crate) fn comment_target(&self, id: AnnotationId) -> CanvasContextMenuTarget {
        self.attached_comment(id)
            .map_or(CanvasContextMenuTarget::Annotation(id), |note| note.target)
    }

    pub(crate) fn select_comment_target(&mut self, id: AnnotationId) -> bool {
        match self.comment_target(id) {
            CanvasContextMenuTarget::Annotation(target) => self.select_annotation(target, false),
            CanvasContextMenuTarget::PastedImageLayer(target) => {
                if self.image_comment_target_rect(target).is_none() {
                    return false;
                }
                self.scene.deselect_all();
                self.raster.selected_pasted_layer_id = Some(target);
                true
            }
        }
    }

    pub(crate) fn is_comment_target_selected(&self, id: AnnotationId) -> bool {
        match self.comment_target(id) {
            CanvasContextMenuTarget::Annotation(target) => {
                self.scene.is_annotation_selected(target)
            }
            CanvasContextMenuTarget::PastedImageLayer(target) => {
                self.raster.selected_pasted_layer_id == Some(target)
            }
        }
    }

    pub fn add_comment_box(&mut self, target: CanvasContextMenuTarget) -> Option<AnnotationId> {
        if !self.comment_target_exists(target) {
            return None;
        }
        self.cancel_active_drag();
        let id = self.scene.allocate_id();
        let note = AttachedComment { id, target, text: String::new() };
        self.change_attached_comment(id, Some(note)).then_some(id)
    }

    pub(crate) fn change_attached_comment(
        &mut self,
        id: AnnotationId,
        after: Option<AttachedComment>,
    ) -> bool {
        if let Some(note) = &after {
            if note.id != id {
                return false;
            }
            let mut notes: Vec<_> =
                self.scene.attached_comments.iter().filter(|note| note.id != id).cloned().collect();
            notes.push(note.clone());
            if !AnnotationScene::valid_comment_identities(
                self.scene.annotations.iter().map(|item| item.id),
                self.raster
                    .pasted_layers
                    .iter()
                    .map(|layer| layer.id)
                    .chain(self.scene.flattened_image_targets.iter().map(|target| target.id)),
                &notes,
            ) {
                return false;
            }
        }
        let index = self
            .scene
            .attached_comments
            .iter()
            .position(|note| note.id == id)
            .unwrap_or(self.scene.attached_comments.len());
        let before = self.attached_comment(id).cloned();
        if before == after {
            return false;
        }
        if !self.scene.replay_attached_comment(id, index, &after) {
            return false;
        }
        self.history.push_executed(CanvasCommand::AttachedComment { id, index, before, after });
        self.is_dirty = !self.history.is_at_saved_state();
        true
    }

    pub(crate) fn comment_context_menu_entries(&self, enabled: bool) -> Vec<MenuEntrySpec> {
        let flattened = self
            .context_menu
            .as_ref()
            .map(|menu| menu.target.id())
            .or(self.raster.selected_pasted_layer_id)
            .is_some_and(|id| {
                self.scene.flattened_image_targets.iter().any(|target| target.id == id)
            });
        let mut entries = layer_z_order_menu_entries(enabled && !flattened);
        entries.push(MenuEntrySpec {
            label: "Add comment box".to_owned(),
            shortcut: None,
            tooltip: None,
            command: TopBarCommand::AddCommentBox,
            enabled,
        });
        entries
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::review_margin::{ReviewMarginAction, ReviewMarginState};
    use crate::smart_png::{SmartPngMetadata, parse_smart_png, serialize_smart_png};

    #[test]
    fn feat013_resets_retire_attachments_and_restart_identity_safely() {
        for reset in 0..3 {
            let mut canvas = CanvasState::new(vec2(64.0, 64.0));
            let id = canvas.add_rectangle(Pos2::ZERO, Pos2::new(20.0, 20.0));
            let note = canvas.add_comment_box(CanvasContextMenuTarget::Annotation(id)).unwrap();
            canvas.update_annotation_comment(note, "old document");
            match reset {
                0 => canvas.init_blank_sketchpad(None),
                1 => canvas.load_captured_image(ColorImage::filled([32, 32], Color32::BLACK), None),
                _ => {
                    canvas.apply_topbar_command(&TopBarCommand::NewCapture, Rect::EVERYTHING);
                }
            }
            assert!(canvas.scene.attached_comments.is_empty());
            let id = canvas.add_rectangle(Pos2::ZERO, Pos2::new(20.0, 20.0));
            assert_eq!(id, 1);
            let note = canvas.add_comment_box(CanvasContextMenuTarget::Annotation(id)).unwrap();
            assert_eq!(note, 2);
            assert!(canvas.attached_comment(note).unwrap().text.is_empty());
        }
    }

    #[test]
    fn feat013_deleted_comments_live_in_history_and_attached_cards_reject_grouping() {
        let mut canvas = CanvasState::new(vec2(64.0, 64.0));
        let shape = canvas.add_rectangle(Pos2::ZERO, Pos2::new(20.0, 20.0));
        let note = canvas.add_comment_box(CanvasContextMenuTarget::Annotation(shape)).unwrap();
        canvas.update_annotation_comment(note, "retired text");
        let mut margin = ReviewMarginState::default();
        assert!(!margin.begin_card_drag(note, Pos2::ZERO, &canvas));
        for action in [
            ReviewMarginAction::ToggleSelectCard(note),
            ReviewMarginAction::MergeWithPrevious(note),
            ReviewMarginAction::DragMergeCards { source_id: shape, target_id: note },
        ] {
            assert!(!margin.apply_action(action, &mut canvas));
        }
        assert!(canvas.delete_annotation_by_id(shape));
        assert!(canvas.scene.attached_comments.is_empty());
        assert!(canvas.undo());
        assert_eq!(canvas.scene.attached_comments[0].id, note);
        assert!(canvas.redo());
        canvas.history.clear();
        assert!(
            canvas.scene.attached_comments.is_empty(),
            "no retired text remains after history eviction"
        );
    }

    #[test]
    fn feat013_context_menu_adds_independent_notes_to_shape_and_image_with_history() {
        let mut canvas = CanvasState::new(vec2(800.0, 600.0));
        let shape = canvas.add_rectangle(Pos2::new(30.0, 30.0), Pos2::new(100.0, 100.0));
        canvas.paste_subimage(
            &ColorImage::filled([40, 40], Color32::RED),
            Some(Pos2::new(250.0, 150.0)),
        );
        let image = canvas.raster.selected_pasted_layer_id.unwrap();
        assert_eq!(canvas.review_annotations().len(), 1, "paste creates no comment");
        let viewport = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
        for (target, position) in [
            (CanvasContextMenuTarget::Annotation(shape), Pos2::new(30.0, 50.0)),
            (CanvasContextMenuTarget::PastedImageLayer(image), Pos2::new(260.0, 160.0)),
        ] {
            let mut ids = Vec::new();
            for text in ["first note", "second note"] {
                let screen = canvas.viewport.doc_to_screen(position, viewport);
                assert_eq!(canvas.open_context_menu_at(screen, viewport), Some(target));
                let menu = canvas.context_menu.as_ref().unwrap();
                let row = menu
                    .rows
                    .iter()
                    .find(|row| row.label == "Add comment box")
                    .unwrap()
                    .row_rect
                    .center();
                assert_eq!(canvas.click_context_menu_at(row), Some(TopBarCommand::AddCommentBox));
                assert!(canvas.context_menu.is_none());
                let id = canvas.scene.attached_comments.last().unwrap().id;
                ids.push(id);
                assert!(canvas.update_annotation_comment(id, text));
            }
            assert_ne!(ids[0], ids[1]);
            assert!(canvas.undo());
            assert_eq!(canvas.attached_comment(ids[1]).unwrap().text, "");
            assert!(canvas.undo());
            assert!(canvas.attached_comment(ids[1]).is_none());
            assert_eq!(canvas.attached_comment(ids[0]).unwrap().text, "first note");
            assert!(canvas.redo());
            assert!(canvas.redo());
            assert_eq!(canvas.attached_comment(ids[1]).unwrap().text, "second note");
            let mut margin = ReviewMarginState::default();
            for id in ids {
                canvas.scene.deselect_all();
                canvas.raster.selected_pasted_layer_id = None;
                assert!(margin.apply_action(ReviewMarginAction::SelectCard(id), &mut canvas));
                assert!(canvas.is_comment_target_selected(id));
                assert!(margin.focus_new_component_comment(&canvas, id));
                assert_eq!(margin.pending_comment_focus_id, Some(id));
            }
            let last = canvas.scene.attached_comments.last().unwrap().id;
            let before = canvas.scene.attached_comments.clone();
            assert!(margin.apply_action(ReviewMarginAction::DeleteAnnotation(last), &mut canvas));
            assert!(canvas.attached_comment(last).is_none());
            assert!(canvas.comment_target_exists(target));
            assert!(canvas.undo());
            assert_eq!(canvas.scene.attached_comments, before);
        }
        assert_eq!(canvas.scene.annotations.len(), 1, "attachments are not canvas geometry");
        let cards = AnnotationScene::build_consolidated_review_groups(&canvas.review_annotations());
        assert_eq!(cards.len(), 5, "original shape card plus four independent notes");
        assert!(canvas.add_comment_box(CanvasContextMenuTarget::Annotation(999)).is_none());
    }

    #[test]
    fn feat013_smart_png_and_markdown_preserve_all_notes_and_target_identity() {
        let mut canvas = CanvasState::new(vec2(320.0, 240.0));
        let shape = canvas.add_arrow(Pos2::new(10.0, 10.0), Pos2::new(50.0, 50.0));
        canvas.paste_subimage(
            &ColorImage::filled([20, 20], Color32::GREEN),
            Some(Pos2::new(80.0, 70.0)),
        );
        let image = canvas.raster.selected_pasted_layer_id.unwrap();
        for target in [
            CanvasContextMenuTarget::Annotation(shape),
            CanvasContextMenuTarget::PastedImageLayer(image),
        ] {
            for text in ["first <note>\nline two", "second independent note"] {
                let id = canvas.add_comment_box(target).unwrap();
                canvas.update_annotation_comment(id, text);
            }
        }
        let manifest = canvas.build_markdown_manifest();
        assert!(manifest.has_user_notes);
        assert_eq!(manifest.markdown.matches("first &lt;note&gt;").count(), 2);
        assert_eq!(manifest.markdown.matches("second independent note").count(), 2);
        let metadata = SmartPngMetadata::from_canvas(&canvas, "review.png", true).unwrap();
        let bytes =
            serialize_smart_png(&canvas.raster.image_data, &metadata, &manifest.markdown, false)
                .unwrap();
        let doc = parse_smart_png(&bytes).unwrap();
        let mut restored = CanvasState::new(vec2(320.0, 240.0));
        doc.metadata.apply_to_canvas(&mut restored).unwrap();
        assert_eq!(restored.scene.attached_comments, canvas.scene.attached_comments);
        assert_eq!(restored.build_markdown_manifest().rows, manifest.rows);
        let last_id = restored.scene.attached_comments.last().unwrap().id;
        assert!(
            restored.add_comment_box(CanvasContextMenuTarget::Annotation(shape)).unwrap() > last_id
        );
        // Old documents omit the additive metadata field.
        let empty =
            SmartPngMetadata::from_canvas(&CanvasState::new(vec2(32.0, 32.0)), "old.png", false)
                .unwrap();
        let legacy_json = empty.to_json_string().replace(",\"attached_comments\":[]", "");
        assert!(
            SmartPngMetadata::from_json_str(&legacy_json).unwrap().attached_comments.is_empty()
        );
        let mut invalid = metadata.clone();
        invalid.attached_comments[0].id = shape;
        let before = restored.scene.clone();
        assert!(invalid.apply_to_canvas(&mut restored).is_err());
        assert_eq!(restored.scene, before, "invalid attachments reject atomically");
    }

    #[test]
    fn feat013_all_annotation_kinds_keep_comments_through_target_deletion_and_redaction_save() {
        let mut canvas = CanvasState::new(vec2(320.0, 240.0));
        let ids = [
            canvas.add_rectangle(Pos2::new(1.0, 1.0), Pos2::new(20.0, 20.0)),
            canvas.add_ellipse(Pos2::new(25.0, 1.0), Pos2::new(45.0, 20.0)),
            canvas.add_line(Pos2::new(1.0, 25.0), Pos2::new(20.0, 45.0)),
            canvas.add_arrow(Pos2::new(25.0, 25.0), Pos2::new(45.0, 45.0)),
            canvas.add_point_of_interest(Pos2::new(60.0, 30.0)),
            canvas.add_step_sequence(Pos2::new(60.0, 50.0)),
            canvas.add_status_stamp(Pos2::new(60.0, 70.0), StatusStampKind::Checkmark),
            canvas.add_text_callout(Pos2::new(10.0, 80.0), "callout", None),
            canvas.add_redaction(Pos2::new(80.0, 10.0), Pos2::new(95.0, 25.0)),
        ];
        for id in ids {
            let note = canvas.add_comment_box(CanvasContextMenuTarget::Annotation(id)).unwrap();
            canvas.update_annotation_comment(note, "retained note");
            assert!(canvas.delete_annotation_by_id(id));
            assert!(!canvas.review_annotations().iter().any(|item| item.id == note));
            assert!(canvas.undo());
            assert!(canvas.review_annotations().iter().any(|item| item.id == note));
        }
        canvas.paste_subimage(
            &ColorImage::filled([20, 20], Color32::GREEN),
            Some(Pos2::new(80.0, 10.0)),
        );
        let image = canvas.raster.selected_pasted_layer_id.unwrap();
        let note =
            canvas.add_comment_box(CanvasContextMenuTarget::PastedImageLayer(image)).unwrap();
        canvas.update_annotation_comment(note, "masked image note");
        let metadata = SmartPngMetadata::from_canvas(&canvas, "masked.png", true).unwrap();
        let mut restored = CanvasState::new(vec2(320.0, 240.0));
        metadata.apply_to_canvas(&mut restored).unwrap();
        assert!(
            restored
                .review_annotations()
                .iter()
                .any(|item| item.id == note && item.comment == "masked image note")
        );
        assert!(canvas.delete_pasted_layer_by_id(image));
        assert!(!canvas.review_annotations().iter().any(|item| item.id == note));
        assert!(canvas.undo());
        assert!(canvas.review_annotations().iter().any(|item| item.id == note));
    }
}
