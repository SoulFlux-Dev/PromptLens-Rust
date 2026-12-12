use super::*;
use crate::history::AnnotationGroupChange;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ReferencePlacement {
    Standalone,
    Regional(AnnotationId),
    Attached(AnnotationId),
    Overview,
}

impl AnnotationItem {
    pub(crate) fn can_link_to_overview(&self) -> bool {
        !matches!(self.kind, AnnotationKind::Redaction { .. })
    }

    pub(crate) fn is_overview_reference(&self) -> bool {
        self.linked_to_overview && self.can_link_to_overview()
    }
}

impl CanvasState {
    pub(super) fn reference_placement(
        &self,
        shift_target: Option<AnnotationId>,
    ) -> ReferencePlacement {
        let Some(id) = shift_target.or(self.active_comment_target_id) else {
            return ReferencePlacement::Overview;
        };
        if self.attached_comment(id).is_some() {
            ReferencePlacement::Attached(id)
        } else if self.scene.annotations.iter().any(|item| {
            (item.id == id || item.group_id == Some(id)) && item.is_review_margin_annotation()
        }) {
            ReferencePlacement::Regional(id)
        } else {
            ReferencePlacement::Overview
        }
    }

    pub(crate) fn can_link_selection_to_overview(&self) -> bool {
        self.scene.annotations.iter().any(|item| {
            self.scene.is_annotation_selected(item.id)
                && item.can_link_to_overview()
                && !item.is_overview_reference()
        })
    }

    pub(crate) fn link_selection_to_overview(&mut self) -> bool {
        self.cancel_active_drag();
        let groups: std::collections::BTreeSet<_> = self
            .scene
            .annotations
            .iter()
            .filter(|item| {
                self.scene.selected_id == Some(item.id)
                    || self.scene.selected_ids.contains(&item.id)
            })
            .filter_map(|item| item.group_id)
            .collect();
        let mut notes = Vec::new();
        let mut changes = Vec::new();
        for item in &mut self.scene.annotations {
            if !item.can_link_to_overview()
                || item.is_overview_reference()
                || !(self.scene.selected_ids.contains(&item.id)
                    || self.scene.selected_id == Some(item.id)
                    || item.group_id.is_some_and(|group| groups.contains(&group)))
            {
                continue;
            }

            let mut comment = item.comment.clone();
            if item.is_review_margin_annotation() {
                let note = comment.trim();
                if !note.is_empty() && !notes.iter().any(|existing| existing == note) {
                    notes.push(note.to_owned());
                }
                // A callout also uses its text for the label painted on the image.
                if !matches!(item.kind, AnnotationKind::TextCallout { .. }) {
                    comment.clear();
                }
            }
            changes.push(AnnotationGroupChange::set_overview_reference(item, true, comment));
        }
        if changes.is_empty() {
            return false;
        }
        let overview_notes = if notes.is_empty() {
            None
        } else {
            let mut combined = self.overview_notes.clone();
            for note in notes {
                if !combined.is_empty() {
                    if !combined.ends_with('\n') {
                        combined.push('\n');
                    }
                    combined.push('\n');
                }
                combined.push_str(&note);
            }
            Some((
                std::mem::replace(&mut self.overview_notes, combined),
                self.overview_notes.clone(),
            ))
        };
        self.record_overview_links(changes, overview_notes);
        true
    }

    pub(crate) fn unlink_overview_reference(&mut self, id: AnnotationId) -> bool {
        self.cancel_active_drag();
        let Some(item) = self.scene.annotations.iter_mut().find(|item| item.id == id) else {
            return false;
        };
        if !item.is_overview_reference() {
            return false;
        }
        let change =
            AnnotationGroupChange::set_overview_reference(item, false, item.comment.clone());
        self.record_overview_links(vec![change], None);
        true
    }

    fn record_overview_links(
        &mut self,
        changes: Vec<AnnotationGroupChange>,
        notes: Option<(String, String)>,
    ) {
        self.scene.reconcile_selection();
        self.history.push_executed(CanvasCommand::UpdateOverviewLinks { changes, notes });
        self.is_dirty = !self.history.is_at_saved_state();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::{ManifestExportConfig, build_structured_markdown_manifest};
    use crate::review_margin::format_prompt_bundle_markdown_with_overview;
    use crate::smart_png::{SmartPngMetadata, parse_smart_png, serialize_smart_png};

    #[test]
    fn overview_links_follow_objects_through_history_storage_and_exports() {
        let mut canvas = CanvasState::new(vec2(256.0, 256.0));
        let earlier_point = canvas.add_point_of_interest(Pos2::new(8.0, 8.0));
        let point = canvas.add_point_of_interest(Pos2::new(50.0, 60.0));
        let region = canvas.add_rectangle(Pos2::new(32.0, 40.0), Pos2::new(70.0, 80.0));
        canvas.group_annotations(&[point, region]).unwrap();
        canvas.update_annotation_comment(region, "Move this group");
        canvas.update_overview_notes("Review layout");
        let before = canvas.scene.annotations.clone();

        assert!(canvas.link_selection_to_overview());
        assert_eq!(canvas.overview_notes, "Review layout\n\nMove this group");
        assert!(
            AnnotationScene::build_consolidated_review_groups(&canvas.scene.annotations).is_empty()
        );
        assert!(canvas.undo());
        assert_eq!(canvas.overview_notes, "Review layout");
        assert_eq!(canvas.scene.annotations, before);
        assert!(canvas.redo());
        assert!(canvas.delete_annotation_by_id(earlier_point));
        assert_eq!(canvas.scene.annotations[0].id, point);
        assert_eq!(canvas.scene.annotations[0].marker_tag(), "[P1]");
        assert!(canvas.scene.annotations[0].is_overview_reference());

        let first = &canvas.scene.annotations[0];
        let prompt =
            format_prompt_bundle_markdown_with_overview("", &canvas.scene.annotations, &[]);
        assert!(prompt.contains("## Image Overview"));
        assert!(prompt.contains("**[P1] Point of Interest** `(50, 60) px`"));
        assert!(!prompt.contains("[P2]"));
        assert!(first.comment.is_empty());
        let manifest =
            build_structured_markdown_manifest(&canvas, &ManifestExportConfig::default());
        let (overview, regional) = manifest.markdown.split_once("## Regional Annotations").unwrap();
        assert!(overview.contains("Referenced annotations:\n\n- **[P1]"));
        assert!(!regional.contains("[P1]"));

        let image = ColorImage::filled([256, 256], Color32::BLACK);
        let metadata = SmartPngMetadata::from_canvas(&canvas, "review.png", true).unwrap();
        let bytes = serialize_smart_png(&image, &metadata, "", false).unwrap();
        let document = parse_smart_png(&bytes).unwrap();
        let mut reopened = CanvasState::new(vec2(256.0, 256.0));
        document.metadata.apply_to_canvas(&mut reopened).unwrap();
        assert_eq!(reopened.scene.annotations, canvas.scene.annotations);
        assert_eq!(reopened.overview_notes, canvas.overview_notes);
        assert!(reopened.unlink_overview_reference(region));
        assert!(reopened.scene.annotations[1].is_review_margin_annotation());
        assert!(reopened.scene.annotations[0].is_overview_reference());
        assert!(reopened.undo());
        assert_eq!(reopened.scene.annotations, canvas.scene.annotations);
    }
}
