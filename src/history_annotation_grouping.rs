//! Undo/redo command helpers for grouping and ungrouping canvas annotations.

use super::*;

/// Exact state before and after one comment-card membership or shared-text transition.
#[derive(Clone, Debug, PartialEq)]
pub struct AnnotationGroupChange {
    pub id: AnnotationId,
    pub old_group_id: Option<AnnotationId>,
    pub new_group_id: Option<AnnotationId>,
    pub old_comment: String,
    pub new_comment: String,
    pub old_has_comment_box: bool,
    pub new_has_comment_box: bool,
    pub old_linked_to_overview: bool,
    pub new_linked_to_overview: bool,
    pub old_callout_rect: Option<Rect>,
    pub new_callout_rect: Option<Rect>,
}

impl AnnotationGroupChange {
    /// Captures membership and geometry even when no comment token changed.
    pub(crate) fn between(before: &AnnotationItem, after: &AnnotationItem) -> Option<Self> {
        let callout_rect = |item: &AnnotationItem| match item.kind {
            AnnotationKind::TextCallout { rect, .. } => Some(rect),
            _ => None,
        };
        let change = Self {
            id: before.id,
            old_group_id: before.group_id,
            new_group_id: after.group_id,
            old_comment: before.comment.clone(),
            new_comment: after.comment.clone(),
            old_has_comment_box: before.has_comment_box,
            new_has_comment_box: after.has_comment_box,
            old_linked_to_overview: before.linked_to_overview,
            new_linked_to_overview: after.linked_to_overview,
            old_callout_rect: callout_rect(before),
            new_callout_rect: callout_rect(after),
        };
        (change.old_group_id != change.new_group_id
            || change.old_comment != change.new_comment
            || change.old_has_comment_box != change.new_has_comment_box
            || change.old_linked_to_overview != change.new_linked_to_overview
            || change.old_callout_rect != change.new_callout_rect)
            .then_some(change)
    }

    /// Compose sequential mutations by identity, preserving the original undo state.
    pub(crate) fn coalesce(changes: &mut Vec<Self>, change: Self) {
        if let Some(existing) = changes.iter_mut().find(|existing| existing.id == change.id) {
            existing.new_group_id = change.new_group_id;
            existing.new_comment = change.new_comment;
            existing.new_has_comment_box = change.new_has_comment_box;
            existing.new_linked_to_overview = change.new_linked_to_overview;
            existing.new_callout_rect = change.new_callout_rect;
        } else {
            changes.push(change);
        }
    }

    /// Captures exact geometry and reflows text only when the shared text actually changes.
    pub fn transition(
        group_id: Option<AnnotationId>,
        comment: String,
        has_comment_box: bool,
        item: &mut AnnotationItem,
    ) -> Self {
        let old_callout_rect = match item.kind {
            AnnotationKind::TextCallout { rect, .. } => Some(rect),
            _ => None,
        };
        let new_callout_rect = old_callout_rect.map(|rect| {
            if item.comment == comment {
                rect
            } else {
                compute_text_callout_wrapped_rect(rect.min, rect.size(), &comment, item.scale)
            }
        });
        let change = Self {
            id: item.id,
            old_group_id: item.group_id,
            new_group_id: group_id,
            old_comment: item.comment.clone(),
            new_comment: comment,
            old_has_comment_box: item.has_comment_box,
            new_has_comment_box: has_comment_box,
            old_linked_to_overview: item.linked_to_overview,
            new_linked_to_overview: item.linked_to_overview
                && !has_comment_box
                && group_id.is_none(),
            old_callout_rect,
            new_callout_rect,
        };
        change.restore(item, true);
        change
    }

    pub(crate) fn set_overview_reference(
        item: &mut AnnotationItem,
        linked: bool,
        comment: String,
    ) -> Self {
        let has_comment_box = !linked && crate::canvas::auto_creates_comment_box(&item.kind);
        let mut change = Self::transition(None, comment, has_comment_box, item);
        change.new_linked_to_overview = linked;
        item.linked_to_overview = linked;
        change
    }

    fn restore(&self, item: &mut AnnotationItem, forward: bool) {
        let (group, comment, has_card, rect) = if forward {
            (self.new_group_id, &self.new_comment, self.new_has_comment_box, self.new_callout_rect)
        } else {
            (self.old_group_id, &self.old_comment, self.old_has_comment_box, self.old_callout_rect)
        };
        item.group_id = group;
        item.comment = comment.clone();
        item.has_comment_box = has_card;
        item.linked_to_overview =
            if forward { self.new_linked_to_overview } else { self.old_linked_to_overview };
        if let (AnnotationKind::TextCallout { rect: target, .. }, Some(rect)) =
            (&mut item.kind, rect)
        {
            *target = rect;
        }
    }

    pub(super) fn replay(changes: &[Self], scene: &mut AnnotationScene, forward: bool) -> bool {
        let mut updated = false;
        for change in changes {
            if let Some(item) = scene.annotations.iter_mut().find(|item| item.id == change.id) {
                change.restore(item, forward);
                updated = true;
            }
        }
        updated
    }

    pub(super) fn inverse(&self) -> Self {
        Self {
            id: self.id,
            old_group_id: self.new_group_id,
            new_group_id: self.old_group_id,
            old_comment: self.new_comment.clone(),
            new_comment: self.old_comment.clone(),
            old_has_comment_box: self.new_has_comment_box,
            new_has_comment_box: self.old_has_comment_box,
            old_linked_to_overview: self.new_linked_to_overview,
            new_linked_to_overview: self.old_linked_to_overview,
            old_callout_rect: self.new_callout_rect,
            new_callout_rect: self.old_callout_rect,
        }
    }

    pub(super) fn translate(&mut self, delta: Vec2) {
        self.old_callout_rect = self.old_callout_rect.map(|rect| rect.translate(delta));
        self.new_callout_rect = self.new_callout_rect.map(|rect| rect.translate(delta));
    }

    pub(super) fn allocated_bytes(&self) -> usize {
        std::mem::size_of::<Self>() + self.old_comment.capacity() + self.new_comment.capacity()
    }
}
