use super::*;
use crate::canvas::AnnotationKind;
use egui::{Pos2, Rect, vec2};

fn sample_rect_item(id: AnnotationId, badge: u32, min: Pos2, max: Pos2) -> AnnotationItem {
    AnnotationItem {
        id,
        badge_number: badge,
        kind: AnnotationKind::Rectangle { rect: Rect::from_two_pos(min, max) },
        stroke_width: 3.0,
        scale: 1.0,
        color: Color32::from_rgb(255, 92, 87),
        comment: format!("Note #{id}"),
        group_id: None,
        has_comment_box: true,
        linked_to_overview: false,
    }
}

#[test]
fn fix023_geometry_snapshot_clones_share_pixels_and_restore_without_aliasing() {
    let mut raster =
        CanvasRasterSurface::from_color_image(egui::ColorImage::filled([4, 3], Color32::BLUE));
    let scene = AnnotationScene::new();
    let mut captured = CanvasGeometrySnapshot::capture(&raster, &scene, vec2(4.0, 3.0), None);
    let initial_bytes = captured.allocated_bytes();
    captured.removed_pasted_layers.push(RemovedPastedLayerSnapshot {
        id: 17,
        image: Arc::new(egui::ColorImage::filled([3, 2], Color32::GREEN)),
    });
    assert!(captured.allocated_bytes() >= initial_bytes + 6 * std::mem::size_of::<Color32>());
    let snapshot = Arc::new(captured);
    assert!(Arc::ptr_eq(&snapshot.image, &snapshot.base_image));
    let command =
        CanvasCommand::ResizeCanvas { before: Arc::clone(&snapshot), after: Arc::clone(&snapshot) };
    let cloned = command.clone();
    if let CanvasCommand::ResizeCanvas { before, after } = cloned {
        assert!(Arc::ptr_eq(&before, &snapshot));
        assert!(Arc::ptr_eq(&after, &snapshot));
        assert!(Arc::ptr_eq(
            &before.removed_pasted_layers[0].image,
            &snapshot.removed_pasted_layers[0].image,
        ));
    } else {
        panic!("Expected geometry command");
    }
    assert_eq!(command.inverse().inverse(), command);
    raster.image_data.pixels[0] = Color32::RED;
    assert_eq!(snapshot.image.pixels[0], Color32::BLUE);
    let mut size = Vec2::ZERO;
    let mut selection = None;
    snapshot.restore_raster(&mut raster, &mut size, &mut selection);
    raster.image_data.pixels[0] = Color32::GREEN;
    raster.base_image_data.pixels[0] = Color32::RED;
    assert_eq!(snapshot.image.pixels[0], Color32::BLUE);
    assert_eq!(snapshot.base_image.pixels[0], Color32::BLUE);
    assert_eq!(size, vec2(4.0, 3.0));
}

#[test]
fn command_inverse_roundtrip_preserves_exact_fields() {
    let item = sample_rect_item(1, 1, Pos2::new(10.0, 20.0), Pos2::new(110.0, 120.0));
    let add_cmd =
        CanvasCommand::AddAnnotation { item: item.clone(), index: 0, previous_selected_id: None };
    assert_eq!(add_cmd.inverse().inverse(), add_cmd);

    let move_cmd = CanvasCommand::MoveAnnotation { id: 1, delta_doc: vec2(25.0, -15.0) };
    assert_eq!(move_cmd.inverse().inverse(), move_cmd);

    let comment_cmd = CanvasCommand::EditComment {
        id: 1,
        old_comment: "before".to_owned(),
        new_comment: "after".to_owned(),
    };
    assert_eq!(comment_cmd.inverse().inverse(), comment_cmd);

    let overview_cmd = CanvasCommand::EditOverviewNotes {
        old_notes: String::new(),
        new_notes: "Whole-image overview feedback".to_owned(),
    };
    assert_eq!(overview_cmd.inverse().inverse(), overview_cmd);

    let reorder_cmd = CanvasCommand::ReorderAnnotation { id: 7, from_index: 0, to_index: 2 };
    assert_eq!(reorder_cmd.inverse().inverse(), reorder_cmd);
}

#[test]
fn undo_redo_stack_maintains_saved_depth_and_evicts_fifo_when_bounded() {
    let mut stack = UndoHistoryStack::new(2);
    let mut scene = AnnotationScene::new();

    assert!(stack.is_at_saved_state());

    let item1 = sample_rect_item(1, 1, Pos2::new(0.0, 0.0), Pos2::new(50.0, 50.0));
    let cmd1 = CanvasCommand::AddAnnotation { item: item1, index: 0, previous_selected_id: None };
    cmd1.apply(&mut scene);
    stack.push_executed(cmd1);
    assert!(!stack.is_at_saved_state());

    // Undo back to initial state restores saved state
    stack.undo(&mut scene);
    assert!(stack.is_at_saved_state());
    assert!(scene.annotations.is_empty());

    // Redo restores the item and dirty state
    stack.redo(&mut scene);
    assert!(!stack.is_at_saved_state());
    assert_eq!(scene.annotations.len(), 1);

    // Push two more commands onto a stack of capacity 2 -> oldest entry evicted
    let cmd2 = CanvasCommand::MoveAnnotation { id: 1, delta_doc: vec2(10.0, 10.0) };
    cmd2.apply(&mut scene);
    stack.push_executed(cmd2);

    let cmd3 = CanvasCommand::EditComment {
        id: 1,
        old_comment: "Note #1".to_owned(),
        new_comment: "Updated".to_owned(),
    };
    cmd3.apply(&mut scene);
    stack.push_executed(cmd3);

    assert_eq!(stack.undo_count(), 2);
    assert_eq!(stack.redo_count(), 0);
    assert!(!stack.is_at_saved_state());
}
