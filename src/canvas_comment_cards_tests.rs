use super::*;

fn feat012_check_singleton_deletion(callout: bool, keep_tokens: bool, delete_anchor: bool) {
    use crate::manifest::{ManifestExportConfig, build_structured_markdown_manifest};
    let mut canvas = CanvasState::new(vec2(800.0, 600.0));
    let viewport = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
    let anchor = if callout {
        let id = canvas.add_text_callout(Pos2::new(30.0, 40.0), "Caf\u{e9}", None);
        assert!(canvas.attach_comment_box(id));
        id
    } else {
        let id = canvas.add_rectangle(Pos2::new(30.0, 40.0), Pos2::new(200.0, 180.0));
        assert!(canvas.update_annotation_comment(id, "Caf\u{e9}"));
        id
    };
    let screen = canvas.viewport.doc_to_screen(Pos2::new(500.0, 400.0), viewport);
    assert!(canvas.begin_pointer_interaction_with_modifiers(
        screen,
        viewport,
        CanvasTool::Select,
        false,
        true,
        false
    ));
    let point = canvas.end_pointer_interaction_with_modifiers(screen, viewport, false).unwrap();
    if !keep_tokens {
        // No token remains to trigger reference rewriting or comment capture.
        assert!(canvas.update_annotation_comment(anchor, "Caf\u{e9} without tokens"));
    }
    if callout {
        assert!(canvas.resize_redaction(
            anchor,
            Rect::from_min_size(Pos2::new(30.0, 40.0), vec2(220.0, 280.0))
        ));
    }
    let assert_export = |canvas: &CanvasState, grouped: bool| {
        let groups = AnnotationScene::build_consolidated_review_groups(&canvas.scene.annotations);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].members.len(), if grouped { 2 } else { 1 });
        let manifest = build_structured_markdown_manifest(canvas, &ManifestExportConfig::default());
        let regional = manifest.markdown.split("## Regional Annotations\n").nth(1).unwrap();
        assert_eq!(regional.lines().filter(|line| line.starts_with("- ")).count(), 1);
        assert_eq!(regional.matches("(Grouped):").count(), usize::from(grouped));
        assert!(regional.contains("Caf\u{e9}"));
    };
    assert_export(&canvas, true);
    let before = canvas.scene.annotations.clone();
    let before_selected = (canvas.scene.selected_id, canvas.scene.selected_ids.clone());
    let before_markdown =
        build_structured_markdown_manifest(&canvas, &ManifestExportConfig::default()).markdown;
    let depth = canvas.history.undo_stack.len();
    let removed = if delete_anchor { anchor } else { point };
    let survivor = if delete_anchor { point } else { anchor };
    assert!(canvas.delete_annotation_by_id(removed));
    assert_eq!(canvas.history.undo_stack.len(), depth + 1);
    assert_eq!(canvas.scene.annotations.len(), 1);
    assert_eq!(canvas.scene.annotations[0].id, survivor);
    assert_eq!(canvas.scene.annotations[0].group_id, None);
    assert!(canvas.scene.annotations[0].has_comment_box);
    assert_eq!(canvas.scene.selected_id, Some(survivor));
    assert_export(&canvas, false);
    let after = canvas.scene.annotations.clone();
    let after_selected = (canvas.scene.selected_id, canvas.scene.selected_ids.clone());
    let after_markdown =
        build_structured_markdown_manifest(&canvas, &ManifestExportConfig::default()).markdown;
    let command = canvas.history.undo_stack.last().unwrap().clone();
    // Membership and rewritten text for one identity must share one exact snapshot.
    let CanvasCommand::WithAnnotationGrouping { changes, .. } = &command else {
        panic!("singleton membership requires an atomic history snapshot");
    };
    assert_eq!(changes.iter().filter(|change| change.id == survivor).count(), 1);
    let mut inverse_scene = canvas.scene.clone();
    assert!(command.inverse().apply(&mut inverse_scene));
    assert_eq!(inverse_scene.annotations, before);
    assert!(command.apply(&mut inverse_scene));
    assert_eq!(inverse_scene.annotations, after);
    for _ in 0..3 {
        assert!(canvas.undo());
        assert_eq!(canvas.scene.annotations, before);
        assert_eq!((canvas.scene.selected_id, canvas.scene.selected_ids.clone()), before_selected);
        assert_export(&canvas, true);
        assert_eq!(
            build_structured_markdown_manifest(&canvas, &ManifestExportConfig::default()).markdown,
            before_markdown
        );
        assert!(canvas.redo());
        assert_eq!(canvas.scene.annotations, after);
        assert_eq!((canvas.scene.selected_id, canvas.scene.selected_ids.clone()), after_selected);
        assert_export(&canvas, false);
        assert_eq!(
            build_structured_markdown_manifest(&canvas, &ManifestExportConfig::default()).markdown,
            after_markdown
        );
    }
}

#[test]
fn feat012_anchor_deletion_restores_singleton_membership_and_export() {
    for callout in [false, true] {
        feat012_check_singleton_deletion(callout, true, true);
    }
}

#[test]
fn feat012_membership_only_deletion_and_callout_geometry_replay_exactly() {
    for callout in [false, true] {
        for delete_anchor in [false, true] {
            feat012_check_singleton_deletion(callout, false, delete_anchor);
        }
        // Covers coalescing a membership change with token removal and callout reflow.
        feat012_check_singleton_deletion(callout, true, false);
    }
}

#[test]
fn feat012_inline_points_share_notes_export_and_atomic_history() {
    use crate::manifest::{ManifestExportConfig, build_structured_markdown_manifest};
    let mut canvas = CanvasState::new(vec2(800.0, 600.0));
    let viewport = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
    let note = canvas.add_rectangle(Pos2::new(30.0, 40.0), Pos2::new(200.0, 180.0));
    canvas.update_annotation_comment(note, "Caf\u{e9}\nSwap");
    let before = canvas.scene.annotations.clone();
    let depth = canvas.history.undo_stack.len();
    let mut snapshots = vec![before.clone()];
    for (index, tool) in [CanvasTool::Rectangle, CanvasTool::Select].into_iter().enumerate() {
        let position = Pos2::new(70.0 + 60.0 * index as f32, 100.0);
        let screen = canvas.viewport.doc_to_screen(position, viewport);
        assert!(
            canvas.begin_pointer_interaction_with_modifiers(
                screen, viewport, tool, false, true, false
            )
        );
        // Releasing Shift before the button must still complete the armed gesture.
        let point = canvas.end_pointer_interaction_with_modifiers(screen, viewport, false).unwrap();
        assert!(matches!(canvas.scene.annotations.last().unwrap().kind,
            AnnotationKind::PointOfInterest { position: actual, poi_number }
                if actual.distance(position) < 0.001 && poi_number == index as u32 + 1));
        let expected =
            if index == 0 { "Caf\u{e9}\nSwap [P1]" } else { "Caf\u{e9}\nSwap [P1] [P2]" };
        assert!(
            canvas
                .scene
                .annotations
                .iter()
                .all(|item| item.group_id == Some(note) && item.comment == expected)
        );
        assert_eq!(canvas.scene.selected_id, Some(point));
        assert_eq!(canvas.history.undo_stack.len(), depth + index + 1);
        let groups = AnnotationScene::build_consolidated_review_groups(&canvas.scene.annotations);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].members.len(), index + 2);
        snapshots.push(canvas.scene.annotations.clone());
    }
    let manifest = build_structured_markdown_manifest(&canvas, &ManifestExportConfig::default());
    assert_eq!(manifest.markdown.matches("(Grouped):").count(), 1);
    assert!(manifest.markdown.contains("[P1]"));
    assert!(manifest.markdown.contains("[P2]"));
    assert!(manifest.markdown.contains("Swap [P1] [P2]"));
    for expected in snapshots[..2].iter().rev() {
        assert!(canvas.undo());
        assert_eq!(&canvas.scene.annotations, expected);
        assert_eq!(
            AnnotationScene::build_consolidated_review_groups(&canvas.scene.annotations).len(),
            1
        );
    }
    assert_eq!(canvas.scene.selected_id, Some(note));
    for expected in &snapshots[1..] {
        assert!(canvas.redo());
        assert_eq!(&canvas.scene.annotations, expected);
    }
}

#[test]
fn feat012_point_references_follow_identity_through_deletion_and_history() {
    use crate::manifest::{ManifestExportConfig, build_structured_markdown_manifest};
    let mut canvas = CanvasState::new(vec2(800.0, 600.0));
    let viewport = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
    let standalone = canvas.add_point_of_interest(Pos2::new(700.0, 500.0));
    let note = canvas.add_rectangle(Pos2::new(30.0, 40.0), Pos2::new(200.0, 180.0));
    canvas.update_annotation_comment(note, "Swap");
    let mut snapshots = vec![canvas.scene.annotations.clone()];
    let mut points = Vec::new();
    for position in [Pos2::new(70.0, 100.0), Pos2::new(130.0, 100.0)] {
        let screen = canvas.viewport.doc_to_screen(position, viewport);
        assert!(canvas.begin_pointer_interaction_with_modifiers(
            screen,
            viewport,
            CanvasTool::Select,
            false,
            true,
            false
        ));
        points.push(canvas.end_pointer_interaction_with_modifiers(screen, viewport, true).unwrap());
        snapshots.push(canvas.scene.annotations.clone());
    }
    assert_eq!(canvas.scene.annotations[1].comment, "Swap [P2] [P3]");
    canvas.update_annotation_comment(note, "Same [P2] with [P3] again [P2]; [P200]");
    snapshots.push(canvas.scene.annotations.clone());
    let depth = canvas.history.undo_stack.len();
    assert!(canvas.delete_annotation_by_id(standalone));
    assert_eq!(canvas.history.undo_stack.len(), depth + 1);
    let expected = "Same [P1] with [P2] again [P1]; [P200]";
    assert!(canvas.scene.annotations.iter().all(|item| item.comment == expected));
    for (index, id) in points.iter().enumerate() {
        let point = canvas.scene.annotations.iter().find(|item| item.id == *id).unwrap();
        assert_eq!(point.marker_tag(), format!("[P{}]", index + 1));
    }
    let manifest = build_structured_markdown_manifest(&canvas, &ManifestExportConfig::default());
    assert!(manifest.markdown.contains(expected));
    assert_eq!(manifest.markdown.matches("(Grouped):").count(), 1);
    snapshots.push(canvas.scene.annotations.clone());
    // Removing a referenced point removes only its exact tokens, preserving the other identity.
    assert!(canvas.delete_annotation_by_id(points[0]));
    assert_eq!(canvas.history.undo_stack.len(), depth + 2);
    assert!(
        canvas
            .scene
            .annotations
            .iter()
            .all(|item| item.comment == "Same  with [P1] again ; [P200]")
    );
    snapshots.push(canvas.scene.annotations.clone());
    // Undo/Redo crosses both deletions, the text edit, and both inline creations.
    for expected in snapshots[..snapshots.len() - 1].iter().rev() {
        assert!(canvas.undo());
        assert_eq!(&canvas.scene.annotations, expected);
    }
    for expected in &snapshots[1..] {
        assert!(canvas.redo());
        assert_eq!(&canvas.scene.annotations, expected);
    }
    // The last point's deletion also restores singleton membership exactly on Undo.
    let before = canvas.scene.annotations.clone();
    assert!(canvas.delete_annotation_by_id(points[1]));
    assert_eq!(canvas.scene.annotations[0].group_id, None);
    assert_eq!(canvas.scene.annotations[0].comment, "Same  with  again ; [P200]");
    assert!(canvas.undo());
    assert_eq!(canvas.scene.annotations, before);
}

#[test]
fn feat012_creation_history_preserves_unrelated_preexisting_point_tokens() {
    use crate::manifest::{ManifestExportConfig, build_structured_markdown_manifest};
    for inline in [false, true] {
        let mut canvas = CanvasState::new(vec2(800.0, 600.0));
        let viewport = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
        let unrelated = canvas.add_rectangle(Pos2::new(10.0, 20.0), Pos2::new(120.0, 120.0));
        canvas.update_annotation_comment(unrelated, "Compare [P1]");
        let note = canvas.add_rectangle(Pos2::new(240.0, 40.0), Pos2::new(400.0, 200.0));
        canvas.update_annotation_comment(note, "Swap");
        let before = canvas.scene.annotations.clone();
        let depth = canvas.history.undo_stack.len();
        if inline {
            let screen = canvas.viewport.doc_to_screen(Pos2::new(280.0, 100.0), viewport);
            assert!(canvas.begin_pointer_interaction_with_modifiers(
                screen,
                viewport,
                CanvasTool::Select,
                false,
                true,
                false
            ));
            canvas.end_pointer_interaction_with_modifiers(screen, viewport, true).unwrap();
        } else {
            canvas.add_point_of_interest(Pos2::new(500.0, 450.0));
        }
        let after = canvas.scene.annotations.clone();
        assert_eq!(canvas.history.undo_stack.len(), depth + 1);
        assert_eq!(canvas.scene.annotations[0].comment, "Compare [P1]");
        // Algebraic inversion must preserve the same outside text as ordinary Undo.
        let mut inverse_scene = canvas.scene.clone();
        assert!(canvas.history.undo_stack.last().unwrap().inverse().apply(&mut inverse_scene));
        assert_eq!(inverse_scene.annotations, before);
        for _ in 0..3 {
            assert!(canvas.undo());
            assert_eq!(canvas.scene.annotations, before);
            let manifest =
                build_structured_markdown_manifest(&canvas, &ManifestExportConfig::default());
            assert!(manifest.markdown.contains("Compare [P1]"));
            assert!(canvas.redo());
            assert_eq!(canvas.scene.annotations, after);
        }
    }
}

#[test]
fn feat012_reordered_point_identity_survives_deletion_undo_and_redo() {
    use crate::manifest::{ManifestExportConfig, build_structured_markdown_manifest};
    let mut canvas = CanvasState::new(vec2(800.0, 600.0));
    let viewport = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
    let standalone = canvas.add_point_of_interest(Pos2::new(700.0, 500.0));
    let note = canvas.add_rectangle(Pos2::new(30.0, 40.0), Pos2::new(200.0, 180.0));
    canvas.update_annotation_comment(note, "Swap");
    let screen = canvas.viewport.doc_to_screen(Pos2::new(70.0, 100.0), viewport);
    assert!(canvas.begin_pointer_interaction_with_modifiers(
        screen,
        viewport,
        CanvasTool::Select,
        false,
        true,
        false
    ));
    let linked = canvas.end_pointer_interaction_with_modifiers(screen, viewport, true).unwrap();
    assert_eq!(canvas.scene.annotations[1].comment, "Swap [P2]");
    let initial = canvas.scene.annotations.clone();
    let depth = canvas.history.undo_stack.len();
    assert!(canvas.send_to_back());
    assert_eq!(canvas.scene.annotations[0].id, linked);
    assert_eq!(canvas.scene.annotations[0].marker_tag(), "[P1]");
    assert_eq!(canvas.scene.annotations[0].comment, "Swap [P1]");
    let reordered = canvas.scene.annotations.clone();
    assert!(canvas.delete_annotation_by_id(standalone));
    assert_eq!(canvas.history.undo_stack.len(), depth + 2);
    let deleted = canvas.scene.annotations.clone();
    for _ in 0..3 {
        assert!(canvas.undo());
        assert_eq!(canvas.scene.annotations, reordered);
        let point = canvas.scene.annotations.iter().find(|item| item.id == linked).unwrap();
        assert_eq!(point.marker_tag(), "[P1]");
        assert_eq!(point.comment, "Swap [P1]");
        let manifest =
            build_structured_markdown_manifest(&canvas, &ManifestExportConfig::default());
        assert!(manifest.markdown.contains("(Grouped): Swap [P1]"));
        assert!(canvas.undo());
        assert_eq!(canvas.scene.annotations, initial);
        assert!(canvas.redo());
        assert_eq!(canvas.scene.annotations, reordered);
        assert!(canvas.redo());
        assert_eq!(canvas.scene.annotations, deleted);
    }
}

#[test]
fn feat012_standalone_grouping_and_input_guards_remain_intact() {
    let mut canvas = CanvasState::new(vec2(800.0, 600.0));
    let viewport = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
    let screen = canvas.viewport.doc_to_screen(Pos2::new(400.0, 300.0), viewport);
    // Shift without an active comment is ordinary standalone Point placement.
    assert!(canvas.begin_pointer_interaction_with_modifiers(
        screen,
        viewport,
        CanvasTool::PointOfInterest,
        false,
        true,
        false
    ));
    let standalone = canvas.end_pointer_interaction_with_modifiers(screen, viewport, true).unwrap();
    assert_eq!(canvas.scene.annotations[0].group_id, None);
    assert!(!canvas.scene.annotations[0].has_comment_box);
    assert!(canvas.scene.annotations[0].comment.is_empty());
    let note = canvas.add_rectangle(Pos2::new(30.0, 40.0), Pos2::new(160.0, 140.0));
    let depth = canvas.history.undo_stack.len();
    assert!(!canvas.begin_pointer_interaction_with_modifiers(
        screen,
        viewport,
        CanvasTool::Select,
        false,
        true,
        true
    ));
    assert!(!canvas.begin_pointer_interaction_with_modifiers(
        viewport.max + vec2(20.0, 20.0),
        viewport,
        CanvasTool::Select,
        false,
        true,
        false
    ));
    assert_eq!(canvas.history.undo_stack.len(), depth);
    // Shift-click on an existing unselected point keeps manual annotation grouping.
    assert!(canvas.begin_pointer_interaction_with_modifiers(
        screen,
        viewport,
        CanvasTool::Select,
        false,
        true,
        false
    ));
    canvas.end_pointer_interaction_with_modifiers(screen, viewport, true);
    assert_eq!(canvas.scene.annotations.len(), 2);
    assert_eq!(canvas.scene.group_members(note), vec![standalone, note]);
    assert!(canvas.scene.annotations.iter().all(|item| item.comment.is_empty()));
    // Shift-draw with a note tool still adds that shape, without inserting a token.
    let start = canvas.viewport.doc_to_screen(Pos2::new(500.0, 400.0), viewport);
    let end = canvas.viewport.doc_to_screen(Pos2::new(650.0, 500.0), viewport);
    assert!(canvas.begin_pointer_interaction_with_modifiers(
        start,
        viewport,
        CanvasTool::Rectangle,
        false,
        true,
        false
    ));
    let shape = canvas.end_pointer_interaction_with_modifiers(end, viewport, true).unwrap();
    assert!(matches!(
        canvas.scene.annotations.last().unwrap().kind,
        AnnotationKind::Rectangle { .. }
    ));
    assert!(canvas.scene.group_members(note).contains(&shape));
    assert!(canvas.scene.annotations.iter().all(|item| item.comment.is_empty()));
    // A normal Point click stays standalone even while a comment group is selected.
    let screen = canvas.viewport.doc_to_screen(Pos2::new(700.0, 550.0), viewport);
    assert!(canvas.begin_pointer_interaction_with_modifiers(
        screen,
        viewport,
        CanvasTool::PointOfInterest,
        false,
        false,
        false
    ));
    canvas.end_pointer_interaction_with_modifiers(screen, viewport, false).unwrap();
    assert_eq!(canvas.scene.annotations.last().unwrap().group_id, None);
    assert!(!canvas.scene.annotations.last().unwrap().has_comment_box);
}

#[test]
fn ux029_card_membership_preserves_resized_callout_and_grouping_restores_exact_geometry() {
    let mut canvas = CanvasState::new(vec2(800.0, 600.0));
    let id = canvas.add_text_callout(Pos2::new(30.0, 40.0), "short", None);
    let tall = Rect::from_min_size(Pos2::new(30.0, 40.0), vec2(220.0, 280.0));
    assert!(canvas.resize_redaction(id, tall));
    let original = canvas.scene.annotations[0].clone();
    assert!(canvas.attach_comment_box(id));
    assert_eq!(canvas.scene.annotations[0].kind, original.kind);
    assert!(canvas.undo());
    assert_eq!(canvas.scene.annotations[0], original);
    assert!(canvas.redo());
    assert_eq!(canvas.scene.annotations[0].kind, original.kind);
    assert!(canvas.scene.annotations[0].has_comment_box);

    let note = canvas.add_rectangle(Pos2::new(300.0, 30.0), Pos2::new(400.0, 100.0));
    assert!(canvas.update_annotation_comment(note, "another note"));
    let before = canvas.scene.annotations.clone();
    assert!(canvas.group_annotations(&[id, note]).is_some());
    let after = canvas.scene.annotations.clone();
    assert_ne!(after[0].kind, original.kind, "changed shared text reflows the callout");
    assert!(canvas.undo());
    assert_eq!(canvas.scene.annotations, before);
    assert!(canvas.redo());
    assert_eq!(canvas.scene.annotations, after);

    assert!(canvas.resize_redaction(id, tall));
    let before_ungroup = canvas.scene.annotations.clone();
    assert!(canvas.ungroup_component(id));
    let after_ungroup = canvas.scene.annotations.clone();
    assert_eq!(after_ungroup[0].kind, before_ungroup[0].kind);
    assert!(canvas.undo());
    assert_eq!(canvas.scene.annotations, before_ungroup);
    assert!(canvas.redo());
    assert_eq!(canvas.scene.annotations, after_ungroup);
}

#[test]
fn ux029_shift_add_restores_every_existing_member_comment_membership_and_geometry_atomically() {
    let mut canvas = CanvasState::new(vec2(800.0, 600.0));
    let note = canvas.add_rectangle(Pos2::new(20.0, 20.0), Pos2::new(100.0, 100.0));
    assert!(canvas.update_annotation_comment(note, "A"));
    let original_note = canvas.scene.annotations.clone();
    let history_depth = canvas.history.undo_stack.len();
    canvas.shift_add_text_callout(Pos2::new(150.0, 50.0), "B", None);
    assert_eq!(canvas.history.undo_stack.len(), history_depth + 1);
    assert_eq!(canvas.scene.annotations[0].comment, "A\nB");
    let after = canvas.scene.annotations.clone();
    assert!(canvas.undo());
    assert_eq!(canvas.scene.annotations, original_note);
    assert!(canvas.redo());
    assert_eq!(canvas.scene.annotations, after);
    assert!(canvas.undo());

    let callout = canvas.add_text_callout(Pos2::new(200.0, 150.0), "A", None);
    assert!(canvas.group_annotations(&[note, callout]).is_some());
    assert!(canvas.resize_redaction(
        callout,
        Rect::from_min_size(Pos2::new(200.0, 150.0), vec2(230.0, 280.0))
    ));
    canvas.select_annotation(note, false);
    let before = canvas.scene.annotations.clone();
    let selected = canvas.scene.selected_ids.clone();
    let history_depth = canvas.history.undo_stack.len();
    let bitmap = canvas.raster.bitmap_pixel_ptr();
    let added = canvas.shift_add_text_callout(Pos2::new(500.0, 80.0), "B", None);
    assert_eq!(canvas.history.undo_stack.len(), history_depth + 1);
    assert!(canvas.scene.annotations.iter().all(|item| item.comment == "A\nB"));
    let after = canvas.scene.annotations.clone();
    let command = canvas.history.undo_stack.last().unwrap().clone();
    assert!(canvas.undo());
    assert_eq!(canvas.scene.annotations, before);
    assert_eq!(canvas.scene.selected_ids, selected);
    assert!(canvas.redo());
    assert_eq!(canvas.scene.annotations, after);
    assert_eq!(canvas.scene.selected_id, Some(added));
    assert_eq!(canvas.raster.bitmap_pixel_ptr(), bitmap);

    // Algebraic inversion and origin rebasing must retain the same exact snapshots.
    let mut inverse_scene = canvas.scene.clone();
    assert!(command.inverse().apply(&mut inverse_scene));
    assert_eq!(inverse_scene.annotations, before);
    let delta = vec2(15.0, 25.0);
    let mut rebased = command.clone();
    rebased.translate_document_coords(delta);
    let mut shifted_scene = canvas.scene.clone();
    for item in &mut shifted_scene.annotations {
        item.translate_in_document(delta);
    }
    assert!(rebased.unapply(&mut shifted_scene));
    let mut expected_before = before.clone();
    for item in &mut expected_before {
        item.translate_in_document(delta);
    }
    assert_eq!(shifted_scene.annotations, expected_before);
    assert!(rebased.apply(&mut shifted_scene));
    let mut expected_after = after.clone();
    for item in &mut expected_after {
        item.translate_in_document(delta);
    }
    assert_eq!(shifted_scene.annotations, expected_after);
}
