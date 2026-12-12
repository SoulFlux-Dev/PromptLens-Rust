//! Helpers linking canvas annotations to review margin comment cards.

use super::*;

impl AnnotationScene {
    /// Shared removal authority for live deletion, replay, and undo-of-add.
    pub(crate) fn remove_review_annotation(
        &mut self,
        id: AnnotationId,
    ) -> Option<(usize, AnnotationItem, Vec<crate::history::AnnotationGroupChange>)> {
        let index = self.annotations.iter().position(|item| item.id == id)?;
        let references = self.point_reference_snapshot();
        let item = self.annotations.remove(index);
        if let Some(gid) = item.group_id {
            let mut remaining = self.annotations.iter_mut().filter(|a| a.group_id == Some(gid));
            if let Some(survivor) = remaining.next()
                && remaining.next().is_none()
            {
                survivor.group_id = None;
            }
        }
        let changes = self.reindex_badges_after_edit(&references);
        self.selected_ids.remove(&id);
        if self.selected_id == Some(id) {
            self.selected_id = self.selected_ids.iter().copied().next_back();
        }
        self.reconcile_selection();
        if self.hovered_id == Some(id) {
            self.hovered_id = None;
        }
        Some((index, item, changes))
    }
}

impl CanvasState {
    /// Commits a newly created review-eligible `AnnotationItem` onto `self.scene.annotations`, attaching it
    /// to `self.scene.pending_shift_group_target_id` when `Shift`-add is active and recording
    /// a reversible `CanvasCommand::AddAnnotation` on `self.history`.
    pub(super) fn commit_added_review_annotation(
        &mut self,
        mut item: AnnotationItem,
        activate_callout_editor: bool,
        placement: ReferencePlacement,
    ) -> AnnotationId {
        let id = item.id;
        let index = self.scene.annotations.len();
        let previous_selected_id = self.scene.selected_id;
        item.has_comment_box = auto_creates_comment_box(&item.kind);
        item.linked_to_overview = placement == ReferencePlacement::Overview;
        let pending_target = self.scene.pending_shift_group_target_id.take();
        let shift_target = match placement {
            ReferencePlacement::Standalone => pending_target,
            ReferencePlacement::Regional(target) => Some(target),
            ReferencePlacement::Attached(_) | ReferencePlacement::Overview => None,
        };

        let canonical_gid = shift_target.and_then(|target_gid| {
            self.scene
                .annotations
                .iter()
                .find(|a| {
                    (a.id == target_gid || a.group_id == Some(target_gid))
                        && a.is_review_margin_annotation()
                })
                .map(|a| a.group_id.unwrap_or(a.id))
        });

        let mut group_changes = Vec::new();
        if let Some(gid) = canonical_gid {
            let existing_comment = self
                .scene
                .annotations
                .iter()
                .find(|a| {
                    (a.id == gid || a.group_id == Some(gid))
                        && !matches!(a.kind, AnnotationKind::Redaction { .. })
                })
                .map(|a| a.comment.clone())
                .unwrap_or_default();

            let mut shared_comment = if item.comment.trim().is_empty() {
                existing_comment
            } else if existing_comment.trim().is_empty()
                || existing_comment.trim() == item.comment.trim()
            {
                item.comment.clone()
            } else {
                format!("{}\n{}", existing_comment.trim(), item.comment.trim())
            };
            if matches!(placement, ReferencePlacement::Regional(_)) {
                if shared_comment.ends_with(|c: char| !c.is_whitespace()) {
                    shared_comment.push(' ');
                }
                shared_comment.push_str(&item.marker_tag());
            }

            for existing in &mut self.scene.annotations {
                if (existing.id == gid || existing.group_id == Some(gid))
                    && !matches!(existing.kind, AnnotationKind::Redaction { .. })
                {
                    group_changes.push(crate::history::AnnotationGroupChange::transition(
                        Some(gid),
                        shared_comment.clone(),
                        true,
                        existing,
                    ));
                }
            }

            crate::history::AnnotationGroupChange::transition(
                Some(gid),
                shared_comment,
                true,
                &mut item,
            );

            self.scene.annotations.push(item.clone());
            self.scene.selected_id = Some(id);
            self.scene.selected_ids = self.scene.group_members(gid).into_iter().collect();
        } else {
            item.group_id = None;
            self.scene.annotations.push(item.clone());
            self.scene.selected_id = Some(id);
            self.scene.selected_ids.clear();
            self.scene.selected_ids.insert(id);
        }

        if matches!(item.kind, AnnotationKind::PointOfInterest { .. }) {
            let tag = item.marker_tag();
            // This token may have existed as plain text before the point existed.
            // Undo's reference maintenance must restore every such outside comment.
            for existing in &mut self.scene.annotations {
                if existing.id != id
                    && existing.comment.contains(tag.as_str())
                    && !group_changes.iter().any(|change| change.id == existing.id)
                {
                    group_changes.push(crate::history::AnnotationGroupChange::transition(
                        existing.group_id,
                        existing.comment.clone(),
                        existing.has_comment_box,
                        existing,
                    ));
                }
            }
        }

        self.active_callout_editor_id = activate_callout_editor.then_some(id);
        let command = CanvasCommand::AddAnnotation { item, index, previous_selected_id };
        self.history.push_executed(if group_changes.is_empty() {
            command
        } else {
            CanvasCommand::WithAnnotationGrouping {
                command: Box::new(command),
                changes: group_changes,
            }
        });
        if let ReferencePlacement::Attached(target) = placement {
            self.append_inline_token_to_comment(id, target);
        }
        self.is_dirty = !self.history.is_at_saved_state();
        id
    }

    /// Shift-click on empty canvas or the selected group places a point with Select.
    /// Existing unselected components retain the manual Shift-grouping interaction.
    pub(super) fn begin_inline_point_placement(
        &mut self,
        screen_pos: Pos2,
        viewport_rect: Rect,
        active_tool: CanvasTool,
    ) -> bool {
        if active_tool != CanvasTool::Select {
            return false;
        }
        let Some(target) = self.scene.active_group_target_id() else {
            return false;
        };
        if self
            .hit_test_topmost(screen_pos, viewport_rect, DEFAULT_SAME_TOOL_HIT_SLOP)
            .is_some_and(|id| !self.scene.is_annotation_selected(id))
        {
            return false;
        }
        self.scene.pending_shift_group_target_id = Some(target);
        self.active_callout_editor_id = None;
        self.drag_mode = Some(CanvasDragMode::PlacingPointOfInterest {
            doc_pos: self.viewport.screen_to_doc(screen_pos, viewport_rect),
        });
        true
    }

    /// Reuse the creation gesture and grouping transaction, treating a click with
    /// a note tool as an inline point while preserving Shift-draw behavior.
    pub(super) fn commit_inline_point_click(
        &mut self,
        mode: CanvasDragMode,
        target: Option<AnnotationId>,
    ) -> Option<AnnotationId> {
        let target = target?;
        let position = match mode {
            CanvasDragMode::PlacingPointOfInterest { doc_pos } => doc_pos,
            CanvasDragMode::CreatingRectangle { start_doc, current_doc }
            | CanvasDragMode::CreatingEllipse { start_doc, current_doc }
            | CanvasDragMode::CreatingLine { start_doc, current_doc }
            | CanvasDragMode::CreatingArrow { start_doc, current_doc }
            | CanvasDragMode::CreatingTextCallout { start_doc, current_doc }
                if start_doc.distance(current_doc) < MIN_SHAPE_DRAG_DISTANCE =>
            {
                start_doc
            }
            _ => return None,
        };
        Some(self.add_point_of_interest_inner(position, ReferencePlacement::Regional(target)))
    }

    /// Explicitly attaches a review card without changing the annotation kind.
    pub fn attach_comment_box(&mut self, id: AnnotationId) -> bool {
        self.cancel_active_drag();
        let Some(item) = self.scene.annotations.iter_mut().find(|item| item.id == id) else {
            return false;
        };
        if item.has_comment_box || matches!(item.kind, AnnotationKind::Redaction { .. }) {
            return false;
        }
        let change = crate::history::AnnotationGroupChange::transition(
            item.group_id,
            item.comment.clone(),
            true,
            item,
        );
        self.history.push_executed(CanvasCommand::UpdateAnnotationGrouping {
            changes: vec![change],
            previous_selected_id: self.scene.selected_id,
            new_selected_id: self.scene.selected_id,
        });
        self.is_dirty = !self.history.is_at_saved_state();
        true
    }

    /// Groups the specified canvas annotations (`ids`) into a single shared comment group,
    /// consolidating any existing comments and recording a reversible `CanvasCommand::UpdateAnnotationGrouping`.
    /// Returns `Some(group_id)` when 2 or more eligible review annotations are grouped.
    pub fn group_annotations(&mut self, ids: &[AnnotationId]) -> Option<AnnotationId> {
        self.cancel_active_drag();
        if ids.is_empty() {
            return None;
        }

        let mut target_ids: std::collections::BTreeSet<AnnotationId> =
            ids.iter().copied().collect();
        let mut target_groups: std::collections::BTreeSet<AnnotationId> =
            std::collections::BTreeSet::new();
        for item in &self.scene.annotations {
            if target_ids.contains(&item.id)
                && let Some(gid) = item.group_id
            {
                target_groups.insert(gid);
            }
        }
        for item in &self.scene.annotations {
            if item.group_id.is_some_and(|gid| target_groups.contains(&gid)) {
                target_ids.insert(item.id);
            }
        }

        let member_indices: Vec<usize> = self
            .scene
            .annotations
            .iter()
            .enumerate()
            .filter_map(|(idx, item)| {
                (target_ids.contains(&item.id)
                    && !matches!(item.kind, AnnotationKind::Redaction { .. }))
                .then_some(idx)
            })
            .collect();

        if member_indices.len() < 2 {
            return None;
        }

        let group_id = self.scene.annotations[member_indices[0]].id;
        let mut unique_comments: Vec<String> = Vec::new();
        for &idx in &member_indices {
            let trimmed = self.scene.annotations[idx].comment.trim();
            if !trimmed.is_empty() && !unique_comments.iter().any(|c| c == trimmed) {
                unique_comments.push(trimmed.to_owned());
            }
        }
        let merged_comment = if unique_comments.is_empty() {
            self.scene.annotations[member_indices[0]].comment.clone()
        } else {
            unique_comments.join("\n")
        };

        let previous_selected_id = self.scene.selected_id;
        let mut changes = Vec::with_capacity(member_indices.len());
        let mut any_changed = false;

        for &idx in &member_indices {
            let item = &mut self.scene.annotations[idx];
            if item.group_id != Some(group_id)
                || item.comment != merged_comment
                || !item.has_comment_box
            {
                any_changed = true;
            }
            changes.push(crate::history::AnnotationGroupChange::transition(
                Some(group_id),
                merged_comment.clone(),
                true,
                item,
            ));
        }

        self.scene.selected_ids.clear();
        for &idx in &member_indices {
            self.scene.selected_ids.insert(self.scene.annotations[idx].id);
        }
        self.scene.selected_id = Some(group_id);

        if any_changed {
            self.history.push_executed(CanvasCommand::UpdateAnnotationGrouping {
                changes,
                previous_selected_id,
                new_selected_id: Some(group_id),
            });
            self.is_dirty = !self.history.is_at_saved_state();
        }
        Some(group_id)
    }

    /// Groups all currently selected canvas annotations (`self.scene.selected_ids`) into a single shared comment card.
    pub fn group_selected_annotations(&mut self) -> Option<AnnotationId> {
        let mut ids: Vec<AnnotationId> = self.scene.selected_ids.iter().copied().collect();
        if let Some(primary) = self.scene.selected_id
            && !ids.contains(&primary)
        {
            ids.push(primary);
        }
        self.group_annotations(&ids)
    }

    /// Merges annotation `id` into the preceding review annotation's comment card/group.
    pub fn merge_annotation_with_previous(&mut self, id: AnnotationId) -> Option<AnnotationId> {
        let target_eff = self
            .scene
            .annotations
            .iter()
            .find(|a| a.id == id && !matches!(a.kind, AnnotationKind::Redaction { .. }))?
            .effective_group_id();
        let target_pos = self.scene.annotations.iter().position(|a| a.id == id)?;
        let prev_id = self.scene.annotations[..target_pos]
            .iter()
            .rev()
            .find(|a| {
                !matches!(a.kind, AnnotationKind::Redaction { .. })
                    && a.effective_group_id() != target_eff
            })
            .map(|a| a.id)?;
        self.group_annotations(&[prev_id, id])
    }

    /// Ungroups all annotations belonging to the shared comment group of `id_or_group_id`,
    /// recording a reversible `CanvasCommand::UpdateAnnotationGrouping` on `self.history`.
    pub fn ungroup_annotations(&mut self, id_or_group_id: AnnotationId) -> bool {
        self.cancel_active_drag();
        let target_gid = self
            .scene
            .annotations
            .iter()
            .find(|a| a.id == id_or_group_id)
            .and_then(|a| a.group_id)
            .unwrap_or(id_or_group_id);

        let member_indices: Vec<usize> = self
            .scene
            .annotations
            .iter()
            .enumerate()
            .filter_map(|(idx, item)| (item.group_id == Some(target_gid)).then_some(idx))
            .collect();

        if member_indices.is_empty() {
            return false;
        }

        let previous_selected_id = self.scene.selected_id;
        let mut changes = Vec::with_capacity(member_indices.len());
        for &idx in &member_indices {
            let item = &mut self.scene.annotations[idx];
            changes.push(crate::history::AnnotationGroupChange::transition(
                None,
                item.comment.clone(),
                item.has_comment_box,
                item,
            ));
        }

        self.history.push_executed(CanvasCommand::UpdateAnnotationGrouping {
            changes,
            previous_selected_id,
            new_selected_id: self.scene.selected_id,
        });
        self.is_dirty = !self.history.is_at_saved_state();
        true
    }

    /// Ungroups any shared comment group currently selected on the canvas.
    pub fn ungroup_selected_annotations(&mut self) -> bool {
        let mut candidate_ids: Vec<AnnotationId> =
            self.scene.selected_ids.iter().copied().collect();
        if let Some(primary) = self.scene.selected_id
            && !candidate_ids.contains(&primary)
        {
            candidate_ids.push(primary);
        }
        let mut any_ungrouped = false;
        for id in candidate_ids {
            if self.ungroup_annotations(id) {
                any_ungrouped = true;
            }
        }
        any_ungrouped
    }

    /// Merges the comment card/group containing `source_id` into the comment card/group containing `target_id`
    /// via drag-and-drop, preserving `target_id`'s comment first followed by
    /// `source_id`'s comment and recording a single reversible `CanvasCommand::UpdateAnnotationGrouping`.
    pub fn merge_comment_cards(
        &mut self,
        source_id: AnnotationId,
        target_id: AnnotationId,
    ) -> Option<AnnotationId> {
        self.cancel_active_drag();
        if source_id == target_id || self.scene.are_in_same_group(source_id, target_id) {
            return None;
        }

        let source_item =
            self.scene.annotations.iter().find(|a| {
                a.id == source_id && !matches!(a.kind, AnnotationKind::Redaction { .. })
            })?;
        let target_item =
            self.scene.annotations.iter().find(|a| {
                a.id == target_id && !matches!(a.kind, AnnotationKind::Redaction { .. })
            })?;

        let source_gid = source_item.group_id;
        let target_gid = target_item.group_id;

        let target_member_indices: Vec<usize> = self
            .scene
            .annotations
            .iter()
            .enumerate()
            .filter_map(|(idx, item)| {
                if matches!(item.kind, AnnotationKind::Redaction { .. }) {
                    return None;
                }
                let in_target =
                    item.id == target_id || (target_gid.is_some() && item.group_id == target_gid);
                in_target.then_some(idx)
            })
            .collect();

        let source_member_indices: Vec<usize> = self
            .scene
            .annotations
            .iter()
            .enumerate()
            .filter_map(|(idx, item)| {
                if matches!(item.kind, AnnotationKind::Redaction { .. }) {
                    return None;
                }
                let in_source =
                    item.id == source_id || (source_gid.is_some() && item.group_id == source_gid);
                in_source.then_some(idx)
            })
            .collect();

        if target_member_indices.is_empty() || source_member_indices.is_empty() {
            return None;
        }

        // Preserve target card's comment first, followed by source card's comment (`NotationEditor.py` merge_annotations).
        let mut unique_comments: Vec<String> = Vec::new();
        for &idx in target_member_indices.iter().chain(source_member_indices.iter()) {
            let trimmed = self.scene.annotations[idx].comment.trim();
            if !trimmed.is_empty() && !unique_comments.iter().any(|c| c == trimmed) {
                unique_comments.push(trimmed.to_owned());
            }
        }

        let mut all_indices: Vec<usize> =
            target_member_indices.into_iter().chain(source_member_indices).collect();
        all_indices.sort_unstable();
        all_indices.dedup();

        if all_indices.len() < 2 {
            return None;
        }

        let group_id = self.scene.annotations[all_indices[0]].id;
        let merged_comment = if unique_comments.is_empty() {
            self.scene.annotations[all_indices[0]].comment.clone()
        } else {
            unique_comments.join("\n")
        };

        let previous_selected_id = self.scene.selected_id;
        let mut changes = Vec::with_capacity(all_indices.len());
        let mut any_changed = false;

        for &idx in &all_indices {
            let item = &mut self.scene.annotations[idx];
            if item.group_id != Some(group_id)
                || item.comment != merged_comment
                || !item.has_comment_box
            {
                any_changed = true;
            }
            changes.push(crate::history::AnnotationGroupChange::transition(
                Some(group_id),
                merged_comment.clone(),
                true,
                item,
            ));
        }

        self.scene.selected_ids.clear();
        for &idx in &all_indices {
            self.scene.selected_ids.insert(self.scene.annotations[idx].id);
        }
        self.scene.selected_id = Some(group_id);

        if any_changed {
            self.history.push_executed(CanvasCommand::UpdateAnnotationGrouping {
                changes,
                previous_selected_id,
                new_selected_id: Some(group_id),
            });
            self.is_dirty = !self.history.is_at_saved_state();
        }

        Some(group_id)
    }

    /// Extracts a single grouped component (`component_id`) out of its shared comment card into its own
    /// standalone comment card (`group_id = None`).
    ///
    /// - If the source group had 2 members, the single remaining member is also normalized to `group_id = None`.
    /// - If the source group had 3+ members, the remaining members stay grouped and are canonically anchored
    ///   to `Some(first_remaining_member_id)`.
    /// - Records a single reversible `CanvasCommand::UpdateAnnotationGrouping` on `self.history`.
    pub fn ungroup_component(&mut self, component_id: AnnotationId) -> bool {
        self.cancel_active_drag();
        let Some(comp_idx) = self.scene.annotations.iter().position(|a| {
            a.id == component_id && !matches!(a.kind, AnnotationKind::Redaction { .. })
        }) else {
            return false;
        };
        let Some(old_gid) = self.scene.annotations[comp_idx].group_id else {
            return false;
        };

        let group_indices: Vec<usize> = self
            .scene
            .annotations
            .iter()
            .enumerate()
            .filter_map(|(idx, item)| {
                (!matches!(item.kind, AnnotationKind::Redaction { .. })
                    && item.group_id == Some(old_gid))
                .then_some(idx)
            })
            .collect();

        let remaining_indices: Vec<usize> =
            group_indices.iter().copied().filter(|&idx| idx != comp_idx).collect();

        let remaining_new_gid = if remaining_indices.len() >= 2 {
            Some(self.scene.annotations[remaining_indices[0]].id)
        } else {
            None
        };

        let previous_selected_id = self.scene.selected_id;
        let mut changes = Vec::new();

        // 1. Extract `component_id` into its own standalone card (`group_id = None`)
        {
            let comp_item = &mut self.scene.annotations[comp_idx];
            changes.push(crate::history::AnnotationGroupChange::transition(
                None,
                comp_item.comment.clone(),
                comp_item.has_comment_box,
                comp_item,
            ));
        }

        // 2. Normalize or re-anchor the remaining members of the source group
        for &idx in &remaining_indices {
            let item = &mut self.scene.annotations[idx];
            if item.group_id != remaining_new_gid {
                changes.push(crate::history::AnnotationGroupChange::transition(
                    remaining_new_gid,
                    item.comment.clone(),
                    item.has_comment_box,
                    item,
                ));
            }
        }

        self.scene.selected_ids.clear();
        self.scene.selected_ids.insert(component_id);
        self.scene.selected_id = Some(component_id);

        self.history.push_executed(CanvasCommand::UpdateAnnotationGrouping {
            changes,
            previous_selected_id,
            new_selected_id: Some(component_id),
        });
        self.is_dirty = !self.history.is_at_saved_state();
        true
    }

    /// Alias for `ungroup_component` matching pre-Rust `NotationEditor.extract_component_to_standalone`.
    pub fn extract_component_to_standalone(&mut self, component_id: AnnotationId) -> bool {
        self.ungroup_component(component_id)
    }

    /// Moves a single component pill (`component_id`) from its current card/group into `target_id`'s
    /// comment card/group, normalizing or re-anchoring any remaining
    /// members of the source group and recording a single reversible `CanvasCommand::UpdateAnnotationGrouping`.
    pub fn move_component_to_group(
        &mut self,
        component_id: AnnotationId,
        target_id: AnnotationId,
    ) -> Option<AnnotationId> {
        self.cancel_active_drag();
        if component_id == target_id || self.scene.are_in_same_group(component_id, target_id) {
            return None;
        }

        let comp_idx = self.scene.annotations.iter().position(|a| {
            a.id == component_id && !matches!(a.kind, AnnotationKind::Redaction { .. })
        })?;
        let target_idx = self.scene.annotations.iter().position(|a| {
            a.id == target_id && !matches!(a.kind, AnnotationKind::Redaction { .. })
        })?;

        let old_source_gid = self.scene.annotations[comp_idx].group_id;
        let old_target_gid = self.scene.annotations[target_idx].group_id;

        let remaining_source_indices: Vec<usize> = if let Some(src_gid) = old_source_gid {
            self.scene
                .annotations
                .iter()
                .enumerate()
                .filter_map(|(idx, item)| {
                    (idx != comp_idx
                        && !matches!(item.kind, AnnotationKind::Redaction { .. })
                        && item.group_id == Some(src_gid))
                    .then_some(idx)
                })
                .collect()
        } else {
            Vec::new()
        };

        let remaining_source_new_gid = if remaining_source_indices.len() >= 2 {
            Some(self.scene.annotations[remaining_source_indices[0]].id)
        } else {
            None
        };

        let mut target_group_indices: Vec<usize> = self
            .scene
            .annotations
            .iter()
            .enumerate()
            .filter_map(|(idx, item)| {
                if matches!(item.kind, AnnotationKind::Redaction { .. }) {
                    return None;
                }
                let in_target = idx == comp_idx
                    || idx == target_idx
                    || (old_target_gid.is_some() && item.group_id == old_target_gid);
                in_target.then_some(idx)
            })
            .collect();
        target_group_indices.sort_unstable();
        target_group_indices.dedup();

        if target_group_indices.len() < 2 {
            return None;
        }

        let new_target_gid = self.scene.annotations[target_group_indices[0]].id;
        let target_comment = {
            let existing_target_comment = self.scene.annotations[target_idx].comment.trim();
            if !existing_target_comment.is_empty() {
                self.scene.annotations[target_idx].comment.clone()
            } else {
                self.scene.annotations[comp_idx].comment.clone()
            }
        };

        let previous_selected_id = self.scene.selected_id;
        let mut changes = Vec::new();

        for &idx in &remaining_source_indices {
            let item = &mut self.scene.annotations[idx];
            if item.group_id != remaining_source_new_gid {
                changes.push(crate::history::AnnotationGroupChange::transition(
                    remaining_source_new_gid,
                    item.comment.clone(),
                    item.has_comment_box,
                    item,
                ));
            }
        }

        for &idx in &target_group_indices {
            let item = &mut self.scene.annotations[idx];
            if item.group_id != Some(new_target_gid)
                || item.comment != target_comment
                || !item.has_comment_box
            {
                changes.push(crate::history::AnnotationGroupChange::transition(
                    Some(new_target_gid),
                    target_comment.clone(),
                    true,
                    item,
                ));
            }
        }

        self.scene.selected_ids.clear();
        for &idx in &target_group_indices {
            self.scene.selected_ids.insert(self.scene.annotations[idx].id);
        }
        self.scene.selected_id = Some(new_target_gid);

        if !changes.is_empty() {
            self.history.push_executed(CanvasCommand::UpdateAnnotationGrouping {
                changes,
                previous_selected_id,
                new_selected_id: Some(new_target_gid),
            });
            self.is_dirty = !self.history.is_at_saved_state();
        }

        Some(new_target_gid)
    }
}
