//! Annotation badge formatting and marker label helpers.

use super::*;
use crate::history::AnnotationGroupChange;

/// The pre-edit numbering binds each visible token to an annotation identity.
/// This is an edit-local snapshot, not a second persistent numbering authority.
pub(crate) struct PointReferenceSnapshot {
    points: Vec<(AnnotationId, u32)>,
    annotations: Vec<AnnotationItem>,
}

impl PointReferenceSnapshot {
    fn capture(items: &[AnnotationItem]) -> Self {
        Self {
            points: items
                .iter()
                .filter_map(|item| match item.kind {
                    AnnotationKind::PointOfInterest { poi_number, .. } => {
                        Some((item.id, poi_number))
                    }
                    _ => None,
                })
                .collect(),
            // Membership changes are independent of reference text or numbering.
            annotations: items.to_vec(),
        }
    }

    fn restore_references(&self, items: &mut [AnnotationItem]) -> Vec<AnnotationGroupChange> {
        let replacements: Vec<_> = self
            .points
            .iter()
            .map(|(id, old_number)| {
                let new_tag =
                    items.iter().find(|item| item.id == *id).map(AnnotationItem::marker_tag);
                (format!("[P{old_number}]"), new_tag)
            })
            .filter(|(old, new)| new.as_ref() != Some(old))
            .collect();
        let mut changes = Vec::new();
        for item in items {
            let Some(old) = self.annotations.iter().find(|old| old.id == item.id) else {
                // Restored annotations carry text in the restored numbering space.
                continue;
            };
            if let Some(change) = AnnotationGroupChange::between(old, item) {
                AnnotationGroupChange::coalesce(&mut changes, change);
            }
            if item.comment != old.comment {
                // Explicitly restored shared-text snapshots own their numbering space.
                continue;
            }
            let comment = Self::rewrite_tokens(&item.comment, &replacements);
            if comment == item.comment {
                continue;
            }
            let change = AnnotationGroupChange::transition(
                item.group_id,
                comment,
                item.has_comment_box,
                item,
            );
            AnnotationGroupChange::coalesce(&mut changes, change);
        }
        changes
    }

    fn rewrite_tokens(text: &str, replacements: &[(String, Option<String>)]) -> String {
        let mut output = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(start) = rest.find("[P") {
            output.push_str(&rest[..start]);
            rest = &rest[start..];
            if let Some((old, new)) =
                replacements.iter().find(|(old, _)| rest.starts_with(old.as_str()))
            {
                // One pass prevents P2 -> P1 and P3 -> P2 from cascading into P1.
                if let Some(new) = new {
                    output.push_str(new);
                }
                rest = &rest[old.len()..];
            } else {
                output.push_str("[P");
                rest = &rest[2..];
            }
        }
        output.push_str(rest);
        output
    }
}

impl AnnotationScene {
    /// Re-indexes contiguous 1-based callout badge numbers across `annotations` in slice order
    /// and chronologically auto-increments `[P1]`, `[S1]`, `[S2]`..., `[B1]`, `[T1]`, and `[R1]` sequence badges.
    pub fn reindex_slice(annotations: &mut [AnnotationItem]) {
        let references = PointReferenceSnapshot::capture(annotations);
        Self::reindex_numbers(annotations);
        let _ = references.restore_references(annotations);
    }

    fn reindex_numbers(annotations: &mut [AnnotationItem]) {
        let mut next_poi = 1_u32;
        let mut next_step = 1_u32;
        let mut next_stamp = 1_u32;
        let mut next_callout = 1_u32;
        let mut next_redact = 1_u32;

        for (idx, item) in annotations.iter_mut().enumerate() {
            item.badge_number = (idx as u32).saturating_add(1);
            match &mut item.kind {
                AnnotationKind::PointOfInterest { poi_number, .. } => {
                    *poi_number = next_poi;
                    next_poi = next_poi.saturating_add(1);
                }
                AnnotationKind::StepSequence { step_number, .. } => {
                    *step_number = next_step;
                    next_step = next_step.saturating_add(1);
                }
                AnnotationKind::StatusStamp { stamp_number, .. } => {
                    *stamp_number = next_stamp;
                    next_stamp = next_stamp.saturating_add(1);
                }
                AnnotationKind::TextCallout { callout_number, .. } => {
                    *callout_number = next_callout;
                    next_callout = next_callout.saturating_add(1);
                }
                AnnotationKind::Redaction { redact_number, .. } => {
                    *redact_number = next_redact;
                    next_redact = next_redact.saturating_add(1);
                }
                AnnotationKind::Rectangle { .. }
                | AnnotationKind::Ellipse { .. }
                | AnnotationKind::Line { .. }
                | AnnotationKind::Arrow { .. } => {}
            }
        }
    }

    /// Re-indexes contiguous 1-based badge numbers and per-kind sequence counters on `self.annotations`.
    pub fn reindex_badges(&mut self) {
        Self::reindex_slice(&mut self.annotations);
    }

    pub(crate) fn point_reference_snapshot(&self) -> PointReferenceSnapshot {
        PointReferenceSnapshot::capture(&self.annotations)
    }

    pub(crate) fn reindex_badges_after_edit(
        &mut self,
        references: &PointReferenceSnapshot,
    ) -> Vec<AnnotationGroupChange> {
        Self::reindex_numbers(&mut self.annotations);
        references.restore_references(&mut self.annotations)
    }
}

impl CanvasState {
    /// Reorders annotation `id` to `to_index` and records `CanvasCommand::ReorderAnnotation`.
    pub fn reorder_annotation(&mut self, id: AnnotationId, to_index: usize) -> bool {
        self.cancel_active_drag();
        let Some(from_index) = self.scene.annotations.iter().position(|a| a.id == id) else {
            return false;
        };
        let clamped_to = to_index.min(self.scene.annotations.len().saturating_sub(1));
        if from_index == clamped_to {
            return false;
        }
        let references = self.scene.point_reference_snapshot();
        let item = self.scene.annotations.remove(from_index);
        self.scene.annotations.insert(clamped_to, item);
        let changes = self.scene.reindex_badges_after_edit(&references);
        let command = CanvasCommand::ReorderAnnotation { id, from_index, to_index: clamped_to };
        self.history.push_executed(if changes.is_empty() {
            command
        } else {
            CanvasCommand::WithAnnotationGrouping { command: Box::new(command), changes }
        });
        self.is_dirty = !self.history.is_at_saved_state();
        true
    }

    /// Deletes the annotation with `target_id`, re-indexes badges, and records `DeleteAnnotation` on the undo stack.
    pub fn delete_annotation_by_id(&mut self, target_id: AnnotationId) -> bool {
        self.cancel_active_drag();
        let previous_selected_id = self.scene.selected_id;
        let Some((index, removed_item, changes)) = self.scene.remove_review_annotation(target_id)
        else {
            return false;
        };
        if self.active_callout_editor_id == Some(target_id) {
            self.active_callout_editor_id = None;
        }
        if self
            .context_menu
            .as_ref()
            .is_some_and(|m| m.target == CanvasContextMenuTarget::Annotation(target_id))
        {
            self.context_menu = None;
        }
        let command =
            CanvasCommand::DeleteAnnotation { item: removed_item, index, previous_selected_id };
        let command =
            self.retire_comment_targets(command, &[CanvasContextMenuTarget::Annotation(target_id)]);
        self.history.push_executed(if changes.is_empty() {
            command
        } else {
            CanvasCommand::WithAnnotationGrouping { command: Box::new(command), changes }
        });
        self.is_dirty = !self.history.is_at_saved_state();
        true
    }
}
