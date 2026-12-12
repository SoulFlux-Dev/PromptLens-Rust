use super::*;

#[test]
fn feat014_fractional_edge_overflow_survives_merge_flatten_crop_and_history() {
    for flatten in [false, true] {
        for cropped in [false, true] {
            for (min, max, edge) in [(4.4, 12.8, 12), (-4.8, 3.6, 0)] {
                let mut canvas =
                    CanvasState::from_color_image(ColorImage::filled([8, 8], Color32::BLUE));
                let id = canvas.add_pasted_image_layer(
                    &ColorImage::filled([2, 2], Color32::RED),
                    Some(Pos2::ZERO),
                );
                assert!(canvas.resize_pasted_image_layer(
                    id,
                    Rect::from_min_max(Pos2::new(min, min), Pos2::new(max, max)),
                ));
                assert_eq!(canvas.viewport.image_size, vec2(13.0, 13.0));
                assert_eq!(canvas.raster.image_data.size, [13, 13]);
                assert_eq!(canvas.effective_pixel_at(edge, edge), Some(Color32::RED));
                if cropped {
                    // A merge must respect this intentional clip instead of expanding again.
                    assert!(canvas.crop_canvas(Rect::from_min_size(Pos2::ZERO, vec2(8.0, 8.0))));
                    assert_eq!(canvas.viewport.image_size, vec2(8.0, 8.0));
                }
                canvas.history.mark_saved();
                canvas.is_dirty = false;
                let before = canvas.geometry_snapshot();
                let count = canvas.history.undo_count();
                let expected = canvas.raster.composite_with_pasted_layers();
                let visible_edge = if cropped { 7 } else { edge };
                assert_eq!(expected[(visible_edge, visible_edge)], Color32::RED);
                assert!(if flatten {
                    canvas.flatten_pasted_images()
                } else {
                    canvas.merge_pasted_image_into_base(id)
                });
                assert_eq!(canvas.raster.image_data, expected);
                assert!(canvas.raster.pasted_layers.is_empty());
                assert_eq!(canvas.history.undo_count(), count + 1);
                let after = canvas.geometry_snapshot();
                assert!(canvas.undo());
                assert_eq!(*canvas.geometry_snapshot(), *before);
                assert!(!canvas.is_dirty);
                assert!(canvas.redo());
                assert_eq!(*canvas.geometry_snapshot(), *after);
                assert_eq!(canvas.raster.image_data, expected);
            }
        }
    }
}

#[test]
fn feat014_merge_context_row_preserves_pixels_comments_and_reversible_layer_state() {
    let mut canvas = CanvasState::from_color_image(ColorImage::filled([80, 60], Color32::BLUE));
    let first = canvas.add_pasted_image_layer(
        &ColorImage::filled([4, 4], Color32::RED),
        Some(Pos2::new(10.0, 10.0)),
    );
    let second = canvas.add_pasted_image_layer(
        &ColorImage::filled([4, 4], Color32::GREEN),
        Some(Pos2::new(40.0, 10.0)),
    );
    let note = canvas.add_comment_box(CanvasContextMenuTarget::PastedImageLayer(first)).unwrap();
    canvas.update_annotation_comment(note, "Keep this image note");
    let vector = canvas.add_rectangle(Pos2::new(50.0, 40.0), Pos2::new(65.0, 50.0));
    let annotations = canvas.scene.annotations.clone();
    let viewport = Rect::from_min_size(Pos2::ZERO, vec2(80.0, 60.0));
    let pos = canvas.viewport.doc_to_screen(Pos2::new(11.0, 11.0), viewport);
    assert_eq!(
        canvas.open_context_menu_at(pos, viewport),
        Some(CanvasContextMenuTarget::PastedImageLayer(first))
    );
    canvas.history.mark_saved();
    canvas.is_dirty = false;
    let before = canvas.geometry_snapshot();
    let visible = canvas.raster.composite_with_pasted_layers();
    let count = canvas.history.undo_count();
    let row = canvas
        .canvas_context_menu_entries()
        .iter()
        .position(|entry| entry.command == TopBarCommand::MergePastedImageIntoBase)
        .unwrap();
    let click = canvas.context_menu.as_ref().unwrap().rows[row].row_rect.center();
    assert_eq!(canvas.click_context_menu_at(click), Some(TopBarCommand::MergePastedImageIntoBase));
    assert!(canvas.context_menu.is_none());
    assert_eq!(
        canvas.raster.pasted_layers.iter().map(|layer| layer.id).collect::<Vec<_>>(),
        vec![second]
    );
    assert_eq!(canvas.raster.raw_pixel_at(11, 11), Some(Color32::RED));
    assert_eq!(canvas.raster.composite_with_pasted_layers(), visible);
    assert_eq!(canvas.scene.annotations, annotations);
    assert!(canvas.scene.annotations.iter().any(|item| item.id == vector));
    assert_eq!(canvas.attached_comment(note).unwrap().text, "Keep this image note");
    assert!(canvas.scene.flattened_image_targets().iter().any(|target| target.id == first));
    assert!(canvas.raster.texture_handle.is_none());
    assert!(canvas.is_dirty);
    assert_eq!(canvas.history.undo_count(), count + 1);
    let after = canvas.geometry_snapshot();
    assert!(canvas.undo());
    assert_eq!(*canvas.geometry_snapshot(), *before);
    assert!(!canvas.is_dirty);
    assert!(canvas.redo());
    assert_eq!(*canvas.geometry_snapshot(), *after);
    let bytes = canvas.export_smart_png("merged", false).unwrap();
    let parsed = crate::smart_png::parse_smart_png(&bytes).unwrap();
    assert_eq!(parsed.metadata.pasted_layers.len(), 1);
    let mut restored = CanvasState::default();
    restored.import_smart_png(&bytes).unwrap();
    assert_eq!(restored.raster.composite_with_pasted_layers(), visible);
    assert_eq!(restored.attached_comment(note).unwrap().text, "Keep this image note");
    let revision = canvas.history.change_revision();
    assert!(!canvas.merge_pasted_image_into_base(first));
    assert!(!canvas.merge_pasted_image_into_base(vector));
    assert_eq!(canvas.history.change_revision(), revision);
}

#[test]
fn feat014_flatten_uses_transform_alpha_z_order_and_restores_expanded_geometry() {
    let mut canvas = CanvasState::from_color_image(ColorImage::filled([16, 12], Color32::BLUE));
    let translucent = Color32::from_rgba_unmultiplied(255, 0, 0, 128);
    let image = ColorImage::new(
        [2, 2],
        vec![translucent, Color32::GREEN, Color32::TRANSPARENT, Color32::WHITE],
    );
    let lower = canvas.add_pasted_image_layer(&image, Some(Pos2::new(-4.0, -3.0)));
    let rect = canvas.raster.pasted_layers[0].rect;
    assert!(
        canvas.resize_pasted_image_layer(lower, Rect::from_min_size(rect.min, vec2(12.0, 8.0)))
    );
    let upper = canvas.add_pasted_image_layer(
        &ColorImage::filled([3, 3], Color32::YELLOW),
        Some(Pos2::new(8.0, 1.0)),
    );
    let vector = canvas.add_rectangle(Pos2::new(12.0, 8.0), Pos2::new(17.0, 11.0));
    let redaction = canvas.add_redaction_with_mode(
        Pos2::new(14.0, 10.0),
        Pos2::new(18.0, 13.0),
        RedactionMode::Blackout,
        8,
    );
    let scene = canvas.scene.annotations.clone();
    let before = canvas.geometry_snapshot();
    let expected = canvas.raster.composite_with_pasted_layers();
    assert_eq!(expected[(8, 1)], Color32::YELLOW);
    // Bilinear weights: 15/32, 5/32, 9/32, 3/32. Premultiplied source
    // rounds to (84, 64, 24, 124), then blends over opaque blue.
    assert_eq!(expected[(4, 3)], Color32::from_rgb(84, 64, 155));
    assert_eq!(canvas.effective_pixel_at(4, 3), Some(expected[(4, 3)]));
    let ctx = egui::Context::default();
    canvas.raster.ensure_textures(&ctx);
    assert!(canvas.raster.texture_handle.is_some());
    let count = canvas.history.undo_count();
    assert!(canvas.flatten_pasted_images());
    assert_eq!(canvas.history.undo_count(), count + 1);
    assert!(canvas.raster.pasted_layers.is_empty());
    assert_eq!(canvas.raster.image_data, expected);
    assert_eq!(canvas.raster.base_image_data, expected);
    assert_eq!(canvas.raster.base_image_offset, Pos2::ZERO);
    assert!(canvas.raster.texture_handle.is_none());
    assert_eq!(canvas.scene.annotations, scene);
    assert!(canvas.scene.annotations.iter().any(|item| item.id == vector));
    assert!(canvas.scene.annotations.iter().any(|item| item.id == redaction));
    let size = canvas.viewport.image_size;
    assert_eq!(canvas.sync_auto_canvas_bounds(), Vec2::ZERO);
    assert_eq!(canvas.viewport.image_size, size);
    let after = canvas.geometry_snapshot();
    let revision = canvas.history.change_revision();
    assert!(!canvas.flatten_pasted_images());
    assert_eq!(canvas.history.change_revision(), revision);
    assert!(canvas.undo());
    assert_eq!(*canvas.geometry_snapshot(), *before);
    assert_eq!(
        canvas.raster.pasted_layers.iter().map(|layer| layer.id).collect::<Vec<_>>(),
        vec![lower, upper]
    );
    assert!(canvas.redo());
    assert_eq!(*canvas.geometry_snapshot(), *after);
    let bytes = canvas.export_smart_png("flattened", false).unwrap();
    let parsed = crate::smart_png::parse_smart_png(&bytes).unwrap();
    assert!(parsed.metadata.pasted_layers.is_empty());
    let mut reopened = CanvasState::default();
    reopened.import_smart_png(&bytes).unwrap();
    assert!(reopened.raster.pasted_layers.is_empty());
    assert_eq!(reopened.raster.image_data.size, expected.size);
    // Flatten did not bake vector redaction into the editable base.
    assert_ne!(canvas.raster.raw_pixel_at(15, 11), Some(Color32::BLACK));
    assert_eq!(parsed.image[(15, 11)], Color32::BLACK);
    assert!(canvas.undo());
    assert!(canvas.undo()); // Prior vector edit remains usable across the bitmap boundary.
    assert!(!canvas.scene.annotations.iter().any(|item| item.id == redaction));
}

#[test]
fn feat014_canvas_popup_merge_executes_through_pointer_frames() {
    let ctx = egui::Context::default();
    let palette = SoulSnipPalette::default();
    let mut canvas = CanvasState::from_color_image(ColorImage::filled([400, 300], Color32::BLUE));
    let id = canvas.add_pasted_image_layer(
        &ColorImage::filled([30, 30], Color32::RED),
        Some(Pos2::new(80.0, 80.0)),
    );
    let mut topbar = TopBarState::default();
    let screen = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
    let frame = |canvas: &mut CanvasState, topbar: &mut TopBarState, events| {
        let _ = ctx.run_ui(
            egui::RawInput { screen_rect: Some(screen), events, ..Default::default() },
            |ui| {
                render_canvas_workspace(ui, &palette, canvas, topbar);
            },
        );
    };
    frame(&mut canvas, &mut topbar, vec![]);
    let viewport = canvas.viewport.last_viewport_rect.unwrap();
    let hit = canvas.viewport.doc_to_screen(Pos2::new(90.0, 90.0), viewport);
    frame(&mut canvas, &mut topbar, vec![egui::Event::PointerMoved(hit)]);
    for pressed in [true, false] {
        frame(
            &mut canvas,
            &mut topbar,
            vec![egui::Event::PointerButton {
                pos: hit,
                button: egui::PointerButton::Secondary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }],
        );
    }
    assert_eq!(
        canvas.context_menu.as_ref().unwrap().target,
        CanvasContextMenuTarget::PastedImageLayer(id)
    );
    let row = canvas
        .canvas_context_menu_entries()
        .iter()
        .position(|entry| entry.command == TopBarCommand::MergePastedImageIntoBase)
        .unwrap();
    let click = canvas.context_menu.as_ref().unwrap().rows[row].row_rect.center();
    frame(&mut canvas, &mut topbar, vec![egui::Event::PointerMoved(click)]);
    for pressed in [true, false] {
        frame(
            &mut canvas,
            &mut topbar,
            vec![egui::Event::PointerButton {
                pos: click,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }],
        );
    }
    assert!(canvas.context_menu.is_none());
    assert!(canvas.raster.pasted_layers.is_empty());
    assert_eq!(canvas.raster.raw_pixel_at(90, 90), Some(Color32::RED));
    canvas.raster.selected_pasted_layer_id = Some(id);
    assert!(
        !canvas
            .canvas_context_menu_entries()
            .iter()
            .any(|entry| entry.command == TopBarCommand::MergePastedImageIntoBase)
    );
    assert!(canvas.undo());
    assert_eq!(canvas.raster.pasted_layers[0].id, id);
    // Vector and already flattened image targets must not offer another pixel merge.
    canvas.add_rectangle(Pos2::new(200.0, 200.0), Pos2::new(230.0, 230.0));
    canvas.raster.selected_pasted_layer_id = None;
    assert!(
        !canvas
            .canvas_context_menu_entries()
            .iter()
            .any(|entry| entry.command == TopBarCommand::MergePastedImageIntoBase)
    );
}

#[test]
fn feat013_image_comment_hover_paints_target_without_selection() {
    for flattened in [false, true] {
        let ctx = egui::Context::default();
        let palette = SoulSnipPalette::default();
        let mut canvas =
            CanvasState::from_color_image(ColorImage::filled([400, 300], Color32::BLUE));
        let layer = canvas.add_pasted_image_layer(
            &ColorImage::filled([70, 40], Color32::RED),
            Some(Pos2::new(50.0, 60.0)),
        );
        let note =
            canvas.add_comment_box(CanvasContextMenuTarget::PastedImageLayer(layer)).unwrap();
        if flattened {
            let layer = canvas.raster.pasted_layers.remove(0);
            canvas
                .scene
                .flattened_image_targets
                .push(FlattenedImageTarget { id: layer.id, rect: layer.rect });
        }
        canvas.scene.deselect_all();
        canvas.raster.selected_pasted_layer_id = None;
        canvas.scene.hovered_id = Some(note);
        let mut topbar = TopBarState::default();
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
                ..Default::default()
            },
            |ui| {
                render_canvas_workspace(ui, &palette, &mut canvas, &mut topbar);
            },
        );
        assert_eq!(canvas.raster.selected_pasted_layer_id, None);
        let viewport = canvas.viewport.last_viewport_rect.unwrap();
        let rect = canvas.image_comment_target_rect(layer).unwrap();
        let expected = Rect::from_two_pos(
            canvas.viewport.doc_to_screen(rect.min, viewport),
            canvas.viewport.doc_to_screen(rect.max, viewport),
        );
        assert!(
            output.shapes.iter().any(|shape| matches!(&shape.shape, Shape::Rect(painted)
                if painted.rect == expected && painted.stroke.width == 1.2
                    && painted.stroke.color == palette.accent_primary.gamma_multiply(0.55))),
            "comment hover must paint its image outline, flattened={flattened}"
        );
    }
}

#[test]
fn feat013_comment_restore_and_mutation_validate_identity_and_targets() {
    let mut canvas = CanvasState::new(vec2(64.0, 64.0));
    let shape = canvas.add_rectangle(Pos2::ZERO, Pos2::new(10.0, 10.0));
    let valid = AttachedComment {
        id: 9,
        target: CanvasContextMenuTarget::Annotation(shape),
        text: "restored".into(),
    };
    for invalid in [
        AttachedComment { id: shape, ..valid.clone() },
        AttachedComment { id: 0, ..valid.clone() },
        AttachedComment { target: CanvasContextMenuTarget::Annotation(999), ..valid.clone() },
        AttachedComment { target: CanvasContextMenuTarget::PastedImageLayer(999), ..valid.clone() },
    ] {
        assert!(!canvas.restore_attached_comments(vec![invalid.clone()]));
        assert!(canvas.scene.attached_comments().is_empty());
        assert!(!canvas.change_attached_comment(invalid.id, Some(invalid)));
    }
    assert!(!canvas.restore_attached_comments(vec![valid.clone(), valid.clone()]));
    assert!(canvas.restore_attached_comments(vec![valid.clone()]));
    assert_eq!(canvas.scene.attached_comments(), &[valid]);
    assert_eq!(canvas.add_comment_box(CanvasContextMenuTarget::Annotation(shape)), Some(10));
}

#[test]
fn feat013_cutout_consumed_layer_retires_comments_in_geometry_history() {
    let mut canvas = CanvasState::new_blank_sketchpad_with_size(64, 64, Color32::BLUE);
    let layer = canvas.add_pasted_image_layer(
        &ColorImage::filled([10, 10], Color32::RED),
        Some(Pos2::new(10.0, 10.0)),
    );
    let note = canvas.add_comment_box(CanvasContextMenuTarget::PastedImageLayer(layer)).unwrap();
    canvas.update_annotation_comment(note, "retired by cutout");
    assert!(canvas.splice_vertical_band(10.0, 20.0));
    assert!(canvas.scene.attached_comments().is_empty());
    assert!(canvas.raster.pasted_layers.is_empty());
    assert!(canvas.undo());
    assert_eq!(canvas.scene.attached_comments()[0].id, note);
    assert_eq!(canvas.raster.pasted_layers[0].id, layer);
    assert!(canvas.redo());
    assert!(canvas.scene.attached_comments().is_empty());
    canvas.history.max_entries = 1;
    canvas.update_overview_notes("evict cut history");
    assert!(canvas.scene.attached_comments().is_empty());
}

fn fix025_canvas() -> (CanvasState, Rect) {
    let size = vec2(800.0, 600.0);
    let mut canvas = CanvasState::new(size);
    canvas.viewport = CanvasViewport::with_zoom_and_pan(size, 1.0, Vec2::ZERO);
    (canvas, Rect::from_min_size(Pos2::ZERO, size))
}

#[test]
fn fix025_selected_outer_interior_drag_creates_independent_inner_rectangle() {
    let (mut canvas, viewport) = fix025_canvas();
    let outer = canvas.add_rectangle(Pos2::new(80.0, 70.0), Pos2::new(600.0, 470.0));
    let original = canvas.scene.annotations[0].clone();
    assert_eq!(canvas.scene.selected_id, Some(outer));
    assert!(canvas.begin_pointer_interaction(
        Pos2::new(220.0, 180.0),
        viewport,
        CanvasTool::Rectangle,
        false,
        false
    ));
    assert!(matches!(canvas.drag_mode, Some(CanvasDragMode::CreatingRectangle { .. })));
    canvas.update_pointer_interaction(Pos2::new(380.0, 330.0), viewport);
    let inner = canvas.end_pointer_interaction(Pos2::new(380.0, 330.0), viewport).unwrap();
    assert_ne!(inner, outer);
    assert_eq!(canvas.scene.annotations.len(), 2);
    assert_eq!(canvas.scene.annotations[0], original);
    assert!(canvas.scene.annotations.iter().all(|item| item.group_id.is_none()));
    assert!(matches!(canvas.scene.annotations[1].kind, AnnotationKind::Rectangle { rect }
            if rect == Rect::from_min_max(Pos2::new(220.0, 180.0), Pos2::new(380.0, 330.0))));
    assert!(canvas.undo());
    assert_eq!(canvas.scene.annotations, vec![original.clone()]);
    assert!(canvas.redo());
    assert_eq!(canvas.scene.annotations.len(), 2);
    assert_eq!(canvas.scene.annotations[0], original);
}

#[test]
fn fix025_border_click_and_drag_select_and_move_with_select_or_creation_tool() {
    for tool in [CanvasTool::Select, CanvasTool::Rectangle] {
        let (mut canvas, viewport) = fix025_canvas();
        let id = canvas.add_rectangle(Pos2::new(80.0, 70.0), Pos2::new(600.0, 470.0));
        canvas.scene.selected_id = None;
        canvas.scene.selected_ids.clear();
        let start = Pos2::new(180.0, 70.0);
        assert!(canvas.begin_pointer_interaction(start, viewport, tool, false, false));
        assert_eq!(canvas.scene.selected_id, Some(id));
        assert!(
            matches!(canvas.drag_mode, Some(CanvasDragMode::MovingAnnotation { id: moved, .. }) if moved == id)
        );
        let end = start + vec2(20.0, 30.0);
        canvas.update_pointer_interaction(end, viewport);
        assert_eq!(canvas.end_pointer_interaction(end, viewport), Some(id));
        assert_eq!(canvas.scene.annotations.len(), 1);
        assert!(matches!(canvas.scene.annotations[0].kind, AnnotationKind::Rectangle { rect }
                if rect == Rect::from_min_max(Pos2::new(100.0, 100.0), Pos2::new(620.0, 500.0))));
        assert!(canvas.undo());
        assert!(
            matches!(canvas.scene.annotations[0].kind, AnnotationKind::Rectangle { rect } if rect.min == Pos2::new(80.0, 70.0))
        );
        assert!(canvas.redo());
    }
}

#[test]
fn fix025_inner_border_is_pickable_through_outer_interior_in_both_z_orders() {
    for outer_on_top in [false, true] {
        let (mut canvas, viewport) = fix025_canvas();
        let outer = canvas.add_rectangle(Pos2::new(80.0, 70.0), Pos2::new(600.0, 470.0));
        let inner = canvas.add_rectangle(Pos2::new(220.0, 180.0), Pos2::new(380.0, 330.0));
        if outer_on_top {
            canvas.scene.annotations.swap(0, 1);
        }
        canvas.select_annotation(outer, false);
        let border = Pos2::new(250.0, 180.0);
        assert_eq!(
            canvas.hit_test_topmost(border, viewport, DEFAULT_SAME_TOOL_HIT_SLOP),
            Some(inner)
        );
        assert_eq!(
            canvas.open_context_menu_at(border, viewport),
            Some(CanvasContextMenuTarget::Annotation(inner))
        );
        assert!(canvas.open_context_menu_at(Pos2::new(160.0, 150.0), viewport).is_none());
        assert!(canvas.begin_pointer_interaction(
            border,
            viewport,
            CanvasTool::Select,
            false,
            false
        ));
        assert!(
            matches!(canvas.drag_mode, Some(CanvasDragMode::MovingAnnotation { id, .. }) if id == inner)
        );
    }
}

#[test]
fn fix025_rectangle_hit_band_uses_screen_points_and_effective_stroke_at_zoom_and_pan() {
    let (mut canvas, _) = fix025_canvas();
    canvas.add_rectangle(Pos2::new(100.0, 100.0), Pos2::new(500.0, 400.0));
    let mut item = canvas.scene.annotations[0].clone();
    item.stroke_width = 3.0;
    item.scale = 1.7;
    let viewport_rect = Rect::from_min_size(Pos2::new(23.0, 41.0), vec2(800.0, 600.0));
    for zoom in [0.5, 1.0, 2.0] {
        let viewport =
            CanvasViewport::with_zoom_and_pan(vec2(800.0, 600.0), zoom, vec2(37.0, -19.0));
        let edge = viewport.doc_to_screen(Pos2::new(100.0, 220.0), viewport_rect);
        let band = effective_stroke_width(item.stroke_width, item.scale, zoom) * 0.5 + 5.0;
        for direction in [-1.0, 1.0] {
            assert!(hit_test_annotation(
                &item,
                edge + vec2(direction * (band - 0.25), 0.0),
                &viewport,
                viewport_rect,
                5.0
            ));
            assert!(!hit_test_annotation(
                &item,
                edge + vec2(direction * (band + 0.25), 0.0),
                &viewport,
                viewport_rect,
                5.0
            ));
        }
        let center = viewport.doc_to_screen(Pos2::new(300.0, 250.0), viewport_rect);
        assert!(!hit_test_annotation(&item, center, &viewport, viewport_rect, 5.0));
    }
}

#[test]
fn fix025_selected_handles_keep_priority_without_unselected_interior_handle_hits() {
    let (mut canvas, viewport) = fix025_canvas();
    let id = canvas.add_rectangle(Pos2::new(80.0, 70.0), Pos2::new(600.0, 470.0));
    let item = canvas.scene.annotations[0].clone();
    let band = effective_stroke_width(item.stroke_width, item.scale, canvas.viewport.zoom) * 0.5
        + DEFAULT_SAME_TOOL_HIT_SLOP;
    let reach = REDACTION_HANDLE_HALF_SIZE + 4.0;
    assert!(reach > band);
    let near_top_handle_inside = Pos2::new(340.0, 70.0 + (reach + band) * 0.5);
    assert!(!hit_test_annotation(
        &item,
        near_top_handle_inside,
        &canvas.viewport,
        viewport,
        DEFAULT_SAME_TOOL_HIT_SLOP
    ));
    canvas.scene.selected_id = None;
    canvas.scene.selected_ids.clear();
    assert_eq!(
        canvas.hit_test_topmost(near_top_handle_inside, viewport, DEFAULT_SAME_TOOL_HIT_SLOP),
        None
    );
    canvas.select_annotation(id, false);
    assert!(canvas.begin_pointer_interaction(
        near_top_handle_inside,
        viewport,
        CanvasTool::Rectangle,
        false,
        false
    ));
    assert!(
        matches!(canvas.drag_mode, Some(CanvasDragMode::ResizingRedaction { id: selected, handle: RedactionResizeHandle::Top, .. }) if selected == id)
    );
    let end = Pos2::new(340.0, 50.0);
    canvas.update_pointer_interaction(end, viewport);
    assert_eq!(canvas.end_pointer_interaction(end, viewport), Some(id));
    assert!(
        matches!(canvas.scene.annotations[0].kind, AnnotationKind::Rectangle { rect } if rect.min.y == 50.0)
    );
    assert!(canvas.undo());
    assert!(canvas.redo());
}

#[test]
fn fix025_filled_bodies_remain_pickable_and_degenerate_rectangle_edges_are_bounded() {
    let (mut canvas, viewport) = fix025_canvas();
    let redaction = canvas.add_redaction(Pos2::new(80.0, 70.0), Pos2::new(300.0, 300.0));
    assert_eq!(canvas.hit_test_topmost(Pos2::new(180.0, 180.0), viewport, 5.0), Some(redaction));
    let callout =
        canvas.add_text_callout(Pos2::new(400.0, 100.0), "Text body stays selectable", None);
    let item = canvas.scene.annotations.iter().find(|item| item.id == callout).unwrap();
    let rect = match item.kind {
        AnnotationKind::TextCallout { rect, .. } => rect,
        _ => unreachable!(),
    };
    assert!(hit_test_annotation(item, rect.center(), &canvas.viewport, viewport, 5.0));
    let mut thin = item.clone();
    for size in [vec2(0.0, 0.0), vec2(0.0, 40.0), vec2(2.0, 2.0)] {
        thin.kind =
            AnnotationKind::Rectangle { rect: Rect::from_min_size(Pos2::new(100.0, 100.0), size) };
        assert!(hit_test_annotation(
            &thin,
            Pos2::new(100.0, 100.0),
            &canvas.viewport,
            viewport,
            5.0
        ));
        assert!(!hit_test_annotation(
            &thin,
            Pos2::new(130.0, 130.0),
            &canvas.viewport,
            viewport,
            5.0
        ));
    }
}

#[test]
fn security_redacted_editable_export_cannot_restore_hidden_pixels() {
    let mut canvas = CanvasState::default();
    canvas.load_captured_image(ColorImage::filled([8, 8], Color32::RED), None);
    canvas.add_pasted_image_layer(
        &ColorImage::filled([2, 2], Color32::GREEN),
        Some(Pos2::new(2.0, 2.0)),
    );
    canvas.add_redaction_with_mode(Pos2::ZERO, Pos2::new(5.0, 5.0), RedactionMode::Blackout, 8);
    canvas.overview_notes = "Retain this review note".to_owned();
    let bytes = canvas.export_smart_png("private.png", false).unwrap();
    let mut reopened = CanvasState::default();
    let doc = reopened.import_smart_png(&bytes).unwrap();
    assert!(doc.metadata.pasted_layers.is_empty());
    assert_eq!(reopened.overview_notes, canvas.overview_notes);
    reopened.scene.annotations.clear();
    let recovered = reopened.bake_redacted_image();
    assert_eq!(recovered.pixels[0], Color32::BLACK);
    assert_eq!(recovered.pixels[2 * 8 + 2], Color32::BLACK);
    assert_eq!(recovered.pixels[7 * 8 + 7], Color32::RED);
    assert_eq!(canvas.raster.image_data.pixels[0], Color32::RED);
    assert_eq!(canvas.raster.pasted_layers.len(), 1);
}

#[test]
fn security_failed_nested_image_import_preserves_open_document() {
    let mut canvas = CanvasState::default();
    canvas.load_captured_image(ColorImage::filled([2, 2], Color32::RED), None);
    canvas.overview_notes = "Unsaved notes".to_owned();
    let mut metadata =
        crate::smart_png::SmartPngMetadata::from_canvas(&canvas, "bad.png", false).unwrap();
    metadata.clean_png_b64 = Some("not base64".to_owned());
    let image = ColorImage::filled([2, 2], Color32::GREEN);
    assert!(crate::smart_png::serialize_smart_png(&image, &metadata, "", false).is_err());
    // Malicious input must bypass the writer's validation, while retaining valid PNG CRCs.
    let png = crate::smart_png::encode_color_image_to_png(&image).unwrap();
    let mut chunks = crate::smart_png::iter_png_chunks_crc_verified(&png).unwrap();
    let state = crate::smart_png::build_itxt_chunk(
        crate::smart_png::CHUNK_STATE_ITXT,
        &metadata.to_json_string(),
        true,
    )
    .unwrap();
    let iend = chunks.iter().position(|chunk| &chunk.chunk_type == b"IEND").unwrap();
    chunks.insert(iend, state);
    let bytes = crate::smart_png::encode_png_chunks(&chunks);
    assert!(matches!(
        canvas.import_smart_png(&bytes),
        Err(crate::smart_png::SmartPngError::InvalidBase64(_))
    ));
    assert_eq!(canvas.raster.image_data.pixels, vec![Color32::RED; 4]);
    assert_eq!(canvas.overview_notes, "Unsaved notes");
    assert!(canvas.last_saved_smart_png.is_none());
}

#[test]
fn screen_and_document_transforms_invert_accurately() {
    let viewport = Rect::from_min_size(Pos2::new(40.0, 60.0), vec2(1000.0, 700.0));
    let image_size = vec2(800.0, 600.0);
    let zoom = 1.75;
    let pan = vec2(-45.0, 30.0);

    let original_doc = Pos2::new(235.5, 412.25);
    let screen_pt = CanvasViewport::with_zoom_and_pan(image_size, zoom, pan)
        .doc_to_screen(original_doc, viewport);
    let roundtrip_doc =
        CanvasViewport::with_zoom_and_pan(image_size, zoom, pan).screen_to_doc(screen_pt, viewport);

    assert!((roundtrip_doc.x - original_doc.x).abs() < 1e-3);
    assert!((roundtrip_doc.y - original_doc.y).abs() < 1e-3);
}

#[test]
fn zoom_toward_screen_point_preserves_anchor_document_coordinate() {
    let viewport = Rect::from_min_size(Pos2::new(0.0, 38.0), vec2(1280.0, 720.0));
    let image_size = vec2(960.0, 540.0);
    let start_zoom = 1.0;
    let start_pan = vec2(20.0, -15.0);
    let anchor_screen = Pos2::new(420.0, 310.0);

    let doc_before = CanvasViewport::with_zoom_and_pan(image_size, start_zoom, start_pan)
        .screen_to_doc(anchor_screen, viewport);
    let (new_zoom, new_pan) = CanvasViewport::with_zoom_and_pan(image_size, start_zoom, start_pan)
        .zoom_toward(viewport, 2.25, anchor_screen);
    let doc_after = CanvasViewport::with_zoom_and_pan(image_size, new_zoom, new_pan)
        .screen_to_doc(anchor_screen, viewport);

    assert_eq!(new_zoom, 2.25);
    assert!((doc_after.x - doc_before.x).abs() < 1e-2);
    assert!((doc_after.y - doc_before.y).abs() < 1e-2);
}

#[test]
fn effective_stroke_and_selection_bounds_scale_proportionally_per_bvy_ui_012() {
    let viewport = Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 800.0));
    let image_size = vec2(800.0, 600.0);

    let stroke_1x = effective_stroke_width(4.0, 1.5, 1.0);
    let stroke_2x = effective_stroke_width(4.0, 1.5, 2.0);
    assert!((stroke_1x - 6.0).abs() < 1e-4);
    assert!((stroke_2x - 12.0).abs() < 1e-4);

    let item = AnnotationItem {
        id: 1,
        badge_number: 1,
        kind: AnnotationKind::Rectangle {
            rect: Rect::from_min_size(Pos2::new(100.0, 100.0), vec2(200.0, 100.0)),
        },
        stroke_width: 4.0,
        scale: 2.0,
        color: Color32::RED,
        comment: String::new(),
        group_id: None,
        has_comment_box: false,
        linked_to_overview: false,
    };

    let bounds_1x = annotation_screen_bounds(
        &item,
        &CanvasViewport::with_zoom_and_pan(image_size, 1.0, Vec2::ZERO),
        viewport,
    );
    // Unexpanded screen width at 1x zoom is 200; expanded by eff_stroke (8.0) gives 208.0
    assert!((bounds_1x.width() - 208.0).abs() < 1e-3);

    let bounds_2x = annotation_screen_bounds(
        &item,
        &CanvasViewport::with_zoom_and_pan(image_size, 2.0, Vec2::ZERO),
        viewport,
    );
    // Unexpanded screen width at 2x zoom is 400; expanded by eff_stroke (16.0) gives 416.0
    assert!((bounds_2x.width() - 416.0).abs() < 1e-3);
}

#[test]
fn procedural_rectangle_and_arrow_drag_creation_selection_and_deletion() {
    let viewport = Rect::from_min_size(Pos2::ZERO, vec2(960.0, 540.0));
    let mut canvas = CanvasState::new(vec2(960.0, 540.0));

    // Create rectangle via drag
    assert!(canvas.begin_pointer_interaction(
        Pos2::new(100.0, 100.0),
        viewport,
        CanvasTool::Rectangle,
        false,
        false
    ));
    canvas.update_pointer_interaction(Pos2::new(260.0, 220.0), viewport);
    let rect_id = canvas
        .end_pointer_interaction(Pos2::new(260.0, 220.0), viewport)
        .expect("Rectangle drag must commit annotation");
    assert_eq!(canvas.scene.annotations.len(), 1);
    assert_eq!(canvas.scene.selected_id, Some(rect_id));
    assert!(canvas.is_dirty);

    // Create arrow via drag
    assert!(canvas.begin_pointer_interaction(
        Pos2::new(300.0, 150.0),
        viewport,
        CanvasTool::Arrow,
        false,
        false
    ));
    let arrow_id = canvas
        .end_pointer_interaction(Pos2::new(480.0, 290.0), viewport)
        .expect("Arrow drag must commit annotation");
    assert_eq!(canvas.scene.annotations.len(), 2);
    assert_eq!(canvas.scene.selected_id, Some(arrow_id));

    // Hit-test and move the first rectangle with Select tool
    assert!(canvas.begin_pointer_interaction(
        Pos2::new(180.0, 100.0),
        viewport,
        CanvasTool::Select,
        false,
        false
    ));
    assert_eq!(canvas.scene.selected_id, Some(rect_id));
    canvas.update_pointer_interaction(Pos2::new(200.0, 120.0), viewport);
    canvas.end_pointer_interaction(Pos2::new(200.0, 120.0), viewport);

    if let AnnotationKind::Rectangle { rect } = canvas.scene.annotations[0].kind {
        assert!((rect.min.x - 120.0).abs() < 1e-2);
        assert!((rect.min.y - 120.0).abs() < 1e-2);
    } else {
        panic!("Expected Rectangle annotation");
    }

    // Delete selected rectangle and verify remaining arrow badge re-indexes to 1
    assert!(canvas.delete_selected());
    assert_eq!(canvas.scene.annotations.len(), 1);
    assert_eq!(canvas.scene.annotations[0].id, arrow_id);
    assert_eq!(canvas.scene.annotations[0].badge_number, 1);
}

#[test]
fn overlay_gating_blocks_canvas_pointer_and_wheel_interactions() {
    let viewport = Rect::from_min_size(Pos2::ZERO, vec2(960.0, 540.0));
    let mut canvas = CanvasState::new(vec2(960.0, 540.0));

    assert!(!canvas.begin_pointer_interaction(
        Pos2::new(200.0, 200.0),
        viewport,
        CanvasTool::Rectangle,
        false,
        true
    ));
    assert!(!canvas.viewport.handle_wheel_zoom(120.0, Pos2::new(200.0, 200.0), viewport, true));
    assert_eq!(canvas.viewport.zoom, 1.0);
}

#[test]
fn command_pattern_undo_redo_preserves_bitmap_ptr_and_restores_exact_vector_state() {
    let mut canvas = CanvasState::new(vec2(960.0, 540.0));
    let initial_bitmap_ptr = canvas.raster.bitmap_pixel_ptr();
    assert!(!canvas.can_undo());
    assert!(!canvas.can_redo());
    assert!(!canvas.is_dirty);

    // 1. Add rectangle and arrow
    let rect_id = canvas.add_rectangle(Pos2::new(20.0, 30.0), Pos2::new(140.0, 110.0));
    let arrow_id = canvas.add_arrow(Pos2::new(200.0, 80.0), Pos2::new(360.0, 200.0));
    assert_eq!(canvas.scene.annotations.len(), 2);
    assert_eq!(canvas.raster.bitmap_pixel_ptr(), initial_bitmap_ptr);
    assert!(canvas.can_undo());
    assert!(!canvas.can_redo());
    assert!(canvas.is_dirty);

    // 2. Edit comment, update style, and translate rectangle
    assert!(canvas.update_annotation_comment(rect_id, "Check alignment"));
    assert!(canvas.update_annotation_style(rect_id, Color32::from_rgb(40, 200, 120), 5.0, 1.25));
    assert!(canvas.translate_annotation(rect_id, vec2(15.0, -10.0)));
    assert_eq!(canvas.raster.bitmap_pixel_ptr(), initial_bitmap_ptr);

    // 3. Delete first annotation (rect_id) -> arrow_id becomes badge #1
    canvas.scene.selected_id = Some(rect_id);
    assert!(canvas.delete_selected());
    assert_eq!(canvas.scene.annotations.len(), 1);
    assert_eq!(canvas.scene.annotations[0].id, arrow_id);
    assert_eq!(canvas.scene.annotations[0].badge_number, 1);

    // 4. Undo deletion -> rect_id restored at index 0 with badge #1, arrow_id restored to badge #2
    assert!(canvas.undo());
    assert_eq!(canvas.scene.annotations.len(), 2);
    assert_eq!(canvas.scene.annotations[0].id, rect_id);
    assert_eq!(canvas.scene.annotations[0].badge_number, 1);
    assert_eq!(canvas.scene.annotations[0].comment, "Check alignment");
    assert_eq!(canvas.scene.annotations[1].id, arrow_id);
    assert_eq!(canvas.scene.annotations[1].badge_number, 2);
    assert_eq!(canvas.raster.bitmap_pixel_ptr(), initial_bitmap_ptr);

    // 5. Undo all the way back to empty clean state
    while canvas.can_undo() {
        assert!(canvas.undo());
    }
    assert!(canvas.scene.annotations.is_empty());
    assert!(!canvas.is_dirty);
    assert!(canvas.can_redo());
    assert_eq!(canvas.raster.bitmap_pixel_ptr(), initial_bitmap_ptr);

    // 6. Redo 2 steps (add_rectangle + add_arrow), then branch with clear_annotations
    assert!(canvas.redo());
    assert!(canvas.redo());
    assert_eq!(canvas.scene.annotations.len(), 2);
    assert!(canvas.can_redo());

    assert!(canvas.clear_annotations());
    assert!(canvas.scene.annotations.is_empty());
    assert!(!canvas.can_redo(), "New forward command must clear redo stack");
    assert!(canvas.undo());
    assert_eq!(canvas.scene.annotations.len(), 2);
    assert_eq!(canvas.raster.bitmap_pixel_ptr(), initial_bitmap_ptr);
}

#[test]
fn pointer_drag_move_coalesces_intermediate_frames_into_single_undo_command() {
    let viewport = Rect::from_min_size(Pos2::ZERO, vec2(960.0, 540.0));
    let mut canvas = CanvasState::new(vec2(960.0, 540.0));
    let rect_id = canvas.add_rectangle(Pos2::new(100.0, 100.0), Pos2::new(220.0, 180.0));
    assert_eq!(canvas.history.undo_count(), 1);

    // Select the rectangle border and drag across 5 intermediate pointer updates.
    assert!(canvas.begin_pointer_interaction(
        Pos2::new(130.0, 100.0),
        viewport,
        CanvasTool::Select,
        false,
        false
    ));
    for step in 1..=5 {
        let offset = step as f32 * 10.0;
        canvas.update_pointer_interaction(Pos2::new(130.0 + offset, 100.0 + offset), viewport);
    }
    canvas.end_pointer_interaction(Pos2::new(180.0, 150.0), viewport);

    // Only 1 MoveAnnotation command was added (total undo depth == 2)
    assert_eq!(canvas.history.undo_count(), 2);
    assert_eq!(canvas.scene.annotations[0].id, rect_id);
    if let AnnotationKind::Rectangle { rect } = canvas.scene.annotations[0].kind {
        assert!((rect.min.x - 150.0).abs() < 1e-2);
        assert!((rect.min.y - 150.0).abs() < 1e-2);
    } else {
        panic!("Expected Rectangle");
    }

    // Single undo returns the rectangle to its exact pre-drag coordinates (100, 100)
    assert!(canvas.undo());
    if let AnnotationKind::Rectangle { rect } = canvas.scene.annotations[0].kind {
        assert!((rect.min.x - 100.0).abs() < 1e-2);
        assert!((rect.min.y - 100.0).abs() < 1e-2);
    } else {
        panic!("Expected Rectangle");
    }
}

#[test]
fn memory_serialization_keeps_document_dirty_and_smart_png_roundtrip_preserves_state() {
    let viewport = Rect::from_min_size(Pos2::ZERO, vec2(960.0, 540.0));
    let mut canvas = CanvasState::new(vec2(640.0, 360.0));
    let rect_id = canvas.add_rectangle(Pos2::new(40.0, 50.0), Pos2::new(240.0, 180.0));
    assert!(canvas.update_annotation_comment(rect_id, "Verify Smart PNG persistence"));
    assert!(canvas.is_dirty);
    assert!(canvas.last_saved_smart_png.is_none());

    assert!(canvas.apply_topbar_command(&TopBarCommand::SaveDocument, viewport));
    assert!(canvas.is_dirty, "Serializing bytes without a disk write is not a save");
    assert!(canvas.last_saved_path.is_none());
    let saved_bytes = canvas
        .last_saved_smart_png
        .clone()
        .expect("SaveDocument must populate last_saved_smart_png");

    let mut restored = CanvasState::new(vec2(320.0, 200.0));
    let doc = restored.import_smart_png(&saved_bytes).expect("import_smart_png must succeed");
    assert_eq!(doc.metadata.document_name, "Untitled Capture.png");
    assert_eq!(restored.viewport.image_size, vec2(640.0, 360.0));
    assert_eq!(restored.scene.annotations.len(), 1);
    assert_eq!(restored.scene.annotations[0].comment, "Verify Smart PNG persistence");
    assert!(!restored.is_dirty);
}

#[test]
fn step_sequence_badges_auto_increment_chronologically_and_reindex_on_delete_undo_redo() {
    let mut canvas = CanvasState::new(vec2(800.0, 600.0));
    let p1 = canvas.add_point_of_interest(Pos2::new(100.0, 120.0));
    let s1 = canvas.add_step_sequence(Pos2::new(200.0, 150.0));
    let s2 = canvas.add_step_sequence(Pos2::new(300.0, 220.0));
    let s3 = canvas.add_step_sequence(Pos2::new(420.0, 310.0));

    assert_eq!(canvas.scene.annotations.len(), 4);
    assert_eq!(canvas.scene.annotations[0].marker_tag(), "[P1]");
    assert_eq!(canvas.scene.annotations[1].marker_tag(), "[S1]");
    assert_eq!(canvas.scene.annotations[2].marker_tag(), "[S2]");
    assert_eq!(canvas.scene.annotations[3].marker_tag(), "[S3]");

    // Delete the middle step [S2] -> remaining step sequence badges re-index to [S1], [S2]
    assert!(canvas.delete_annotation_by_id(s2));
    assert_eq!(canvas.scene.annotations.len(), 3);
    assert_eq!(canvas.scene.annotations[0].id, p1);
    assert_eq!(canvas.scene.annotations[0].marker_tag(), "[P1]");
    assert_eq!(canvas.scene.annotations[1].id, s1);
    assert_eq!(canvas.scene.annotations[1].marker_tag(), "[S1]");
    assert_eq!(canvas.scene.annotations[2].id, s3);
    assert_eq!(canvas.scene.annotations[2].marker_tag(), "[S2]");

    // Undo deletion restores [S1], [S2], [S3] chronologically
    assert!(canvas.undo());
    assert_eq!(canvas.scene.annotations.len(), 4);
    assert_eq!(canvas.scene.annotations[1].marker_tag(), "[S1]");
    assert_eq!(canvas.scene.annotations[2].marker_tag(), "[S2]");
    assert_eq!(canvas.scene.annotations[3].marker_tag(), "[S3]");
}

#[test]
fn text_callout_supports_multiline_editing_dynamic_border_wrapping_and_optional_leader() {
    let mut canvas = CanvasState::new(vec2(1000.0, 700.0));
    let callout_id = canvas.add_text_callout(
        Pos2::new(120.0, 90.0),
        "First line\nSecond line with additional text that wraps cleanly across lines",
        Some(Pos2::new(340.0, 260.0)),
    );
    assert_eq!(canvas.active_callout_editor_id, Some(callout_id));
    assert_eq!(canvas.scene.annotations.len(), 1);
    assert_eq!(canvas.scene.annotations[0].marker_tag(), "[T1]");

    let initial_rect = match canvas.scene.annotations[0].kind {
        AnnotationKind::TextCallout { rect, leader_target, callout_number } => {
            assert_eq!(callout_number, 1);
            assert_eq!(leader_target, Some(Pos2::new(340.0, 260.0)));
            rect
        }
        _ => panic!("Expected TextCallout"),
    };

    // Expand with additional lines and verify dynamic border wrapping
    let expanded_text = "Line 1\nLine 2\nLine 3\nLine 4\nLine 5 with extra width for callout";
    assert!(canvas.update_annotation_comment(callout_id, expanded_text));
    let expanded_rect = match canvas.scene.annotations[0].kind {
        AnnotationKind::TextCallout { rect, .. } => rect,
        _ => panic!("Expected TextCallout"),
    };
    assert!(
        expanded_rect.height() > initial_rect.height(),
        "Multi-line text callout border must dynamically expand vertically"
    );
    assert!((expanded_rect.min.x - 120.0).abs() < 1e-3);
    assert!((expanded_rect.min.y - 90.0).abs() < 1e-3);

    // Verify pointer leader geometry calculation and hit-testing along leader line
    let viewport = Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 700.0));
    let vp_1x = CanvasViewport::with_zoom_and_pan(canvas.viewport.image_size, 1.0, Vec2::ZERO);
    let box_screen = Rect::from_min_max(
        vp_1x.doc_to_screen(expanded_rect.min, viewport),
        vp_1x.doc_to_screen(expanded_rect.max, viewport),
    );
    let target_screen = vp_1x.doc_to_screen(Pos2::new(340.0, 260.0), viewport);
    let leader_geom = compute_callout_leader_geometry(box_screen, target_screen, 2.5);
    let mid_leader = Pos2::new(
        (leader_geom.anchor_on_box.x + leader_geom.tip.x) * 0.5,
        (leader_geom.anchor_on_box.y + leader_geom.tip.y) * 0.5,
    );
    assert!(hit_test_annotation(&canvas.scene.annotations[0], mid_leader, &vp_1x, viewport, 6.0,));

    // Undo comment edit restores initial wrapped rect
    assert!(canvas.undo());
    if let AnnotationKind::TextCallout { rect, .. } = canvas.scene.annotations[0].kind {
        assert!((rect.height() - initial_rect.height()).abs() < 1e-2);
    } else {
        panic!("Expected TextCallout");
    }
}

#[test]
fn non_destructive_redaction_preserves_raw_pixels_and_moving_or_deleting_restores_immediately() {
    let viewport = Rect::from_min_size(Pos2::ZERO, vec2(128.0, 128.0));
    let mut canvas = CanvasState::new(vec2(128.0, 128.0));

    // Populate a deterministic gradient + bright target patch so pixelate and blackout are unmistakable
    for y in 0..128usize {
        for x in 0..128usize {
            let color = if (20..60).contains(&x) && (20..60).contains(&y) {
                Color32::from_rgb(
                    ((x * 5) % 255) as u8,
                    ((y * 7) % 255) as u8,
                    (((x + y) * 3) % 255) as u8,
                )
            } else {
                Color32::from_rgb(40, 80, 160)
            };
            canvas.raster.image_data.pixels[y * 128 + x] = color;
        }
    }

    let initial_bitmap_ptr = canvas.raster.bitmap_pixel_ptr();
    let initial_pixels_snapshot = canvas.raster.image_data.pixels.clone();
    let sample_px = (32usize, 32usize);
    let original_sample_color = canvas.raster.raw_pixel_at(sample_px.0, sample_px.1).unwrap();
    assert_eq!(canvas.effective_pixel_at(sample_px.0, sample_px.1), Some(original_sample_color));

    // 1. Drag-create a Pixelate redaction box over [20..60, 20..60]
    assert!(canvas.begin_pointer_interaction(
        Pos2::new(20.0, 20.0),
        viewport,
        CanvasTool::Redaction,
        false,
        false,
    ));
    canvas.update_pointer_interaction(Pos2::new(60.0, 60.0), viewport);
    let r1_id = canvas
        .end_pointer_interaction(Pos2::new(60.0, 60.0), viewport)
        .expect("Redaction drag must commit annotation");

    assert_eq!(canvas.scene.annotations.len(), 1);
    assert_eq!(canvas.scene.annotations[0].marker_tag(), "[R1]");
    // Underlying memory pixels and allocation pointer are untouched
    assert_eq!(canvas.raster.bitmap_pixel_ptr(), initial_bitmap_ptr);
    assert_eq!(canvas.raster.image_data.pixels, initial_pixels_snapshot);
    assert_eq!(canvas.raster.raw_pixel_at(sample_px.0, sample_px.1), Some(original_sample_color));

    // Effective pixel is pixelated (averaged over 10x10 block [30..40, 30..40]), differing from raw pixel
    let pixelated_color =
        canvas.effective_pixel_at(sample_px.0, sample_px.1).expect("Effective pixel must resolve");
    assert_ne!(pixelated_color, original_sample_color);
    let baked_pixelate = canvas.bake_redacted_image();
    assert_eq!(baked_pixelate.pixels[sample_px.1 * 128 + sample_px.0], pixelated_color);

    // 2. Switch redaction mode to Blackout and verify effective/baked pixel becomes pure BLACK
    // while raw memory pixels remain untouched
    assert!(canvas.set_redaction_mode(r1_id, RedactionMode::Blackout, 12));
    assert_eq!(canvas.raster.bitmap_pixel_ptr(), initial_bitmap_ptr);
    assert_eq!(canvas.raster.image_data.pixels, initial_pixels_snapshot);
    assert_eq!(canvas.effective_pixel_at(sample_px.0, sample_px.1), Some(Color32::BLACK));
    let baked_blackout = canvas.bake_redacted_image();
    assert_eq!(baked_blackout.pixels[sample_px.1 * 128 + sample_px.0], Color32::BLACK);

    // 3. Resize via the BottomRight resize handle from (60, 60) to (80, 80)
    assert!(canvas.begin_pointer_interaction(
        Pos2::new(60.0, 60.0),
        viewport,
        CanvasTool::Select,
        false,
        false,
    ));
    canvas.update_pointer_interaction(Pos2::new(80.0, 80.0), viewport);
    canvas.end_pointer_interaction(Pos2::new(80.0, 80.0), viewport);
    assert_eq!(
        canvas.effective_pixel_at(70, 70),
        Some(Color32::BLACK),
        "Resized redaction box must cover newly expanded region (70, 70)"
    );
    assert_eq!(canvas.raster.image_data.pixels, initial_pixels_snapshot);

    // 4. Move the redaction box away (+50, +50) -> original pixels at (32, 32) are immediately restored
    assert!(canvas.translate_annotation(r1_id, vec2(45.0, 45.0)));
    assert_eq!(
        canvas.effective_pixel_at(sample_px.0, sample_px.1),
        Some(original_sample_color),
        "Moving redaction box must immediately restore underlying raw pixels"
    );
    let baked_after_move = canvas.bake_redacted_image();
    assert_eq!(baked_after_move.pixels[sample_px.1 * 128 + sample_px.0], original_sample_color);

    // 5. Delete the redaction box -> all pixels across the entire canvas match raw pixels
    assert!(canvas.delete_annotation_by_id(r1_id));
    assert!(canvas.scene.annotations.is_empty());
    let baked_after_delete = canvas.bake_redacted_image();
    assert_eq!(baked_after_delete.pixels, initial_pixels_snapshot);

    // 6. Undo deletion restores the redaction box; undo move returns it to cover (32, 32)
    assert!(canvas.undo());
    assert_eq!(canvas.scene.annotations.len(), 1);
    assert!(canvas.undo());
    assert_eq!(canvas.effective_pixel_at(sample_px.0, sample_px.1), Some(Color32::BLACK));
    assert_eq!(canvas.raster.bitmap_pixel_ptr(), initial_bitmap_ptr);
    assert_eq!(canvas.raster.image_data.pixels, initial_pixels_snapshot);
}

#[test]
fn rectangular_crop_reduces_canvas_dimensions_and_shifts_annotations_by_negative_crop_origin() {
    let mut pixels = Vec::with_capacity(100 * 80);
    for y in 0..80usize {
        for x in 0..100usize {
            pixels.push(Color32::from_rgb(x as u8, y as u8, 128));
        }
    }
    let img = ColorImage { size: [100, 80], source_size: vec2(100.0, 80.0), pixels };
    let mut canvas = CanvasState::from_color_image(img);
    let rect_id = canvas.add_rectangle(Pos2::new(30.0, 25.0), Pos2::new(70.0, 55.0));
    let poi_id = canvas.add_point_of_interest(Pos2::new(50.0, 40.0));

    // Crop to [20..80, 10..60] -> new dimensions 60x50, annotations shifted by (-20, -10)
    assert!(canvas.crop_canvas(Rect::from_min_max(Pos2::new(20.0, 10.0), Pos2::new(80.0, 60.0),)));
    assert_eq!(canvas.raster.image_data.size, [60, 50]);
    assert_eq!(canvas.viewport.image_size, vec2(60.0, 50.0));
    assert_eq!(canvas.raster.raw_pixel_at(0, 0), Some(Color32::from_rgb(20, 10, 128)));
    assert_eq!(canvas.raster.raw_pixel_at(59, 49), Some(Color32::from_rgb(79, 59, 128)));

    let shifted_rect = canvas.scene.annotations.iter().find(|a| a.id == rect_id).unwrap();
    if let AnnotationKind::Rectangle { rect } = shifted_rect.kind {
        assert!((rect.min.x - 10.0).abs() < 1e-4);
        assert!((rect.min.y - 15.0).abs() < 1e-4);
        assert!((rect.max.x - 50.0).abs() < 1e-4);
        assert!((rect.max.y - 45.0).abs() < 1e-4);
    } else {
        panic!("Expected Rectangle");
    }

    let shifted_poi = canvas.scene.annotations.iter().find(|a| a.id == poi_id).unwrap();
    if let AnnotationKind::PointOfInterest { position, .. } = shifted_poi.kind {
        assert!((position.x - 30.0).abs() < 1e-4);
        assert!((position.y - 30.0).abs() < 1e-4);
    } else {
        panic!("Expected PointOfInterest");
    }
}

#[test]
fn snagit_style_vertical_and_horizontal_cutout_splicing_stitches_seam_pixels_and_shifts_downstream_annotations()
 {
    // Build a 100x80 image where each pixel encodes its original (x, y) coordinate in (R, G)
    let mut pixels = Vec::with_capacity(100 * 80);
    for y in 0..80usize {
        for x in 0..100usize {
            pixels.push(Color32::from_rgb(x as u8, y as u8, 200));
        }
    }
    let img = ColorImage { size: [100, 80], source_size: vec2(100.0, 80.0), pixels };
    let mut canvas = CanvasState::from_color_image(img);

    // Place annotations both before and beyond the vertical cut [30..55] (cut_span = 25)
    // and horizontal cut [20..35] (cut_span = 15)
    let upstream_poi = canvas.add_point_of_interest(Pos2::new(15.0, 10.0));
    let downstream_rect = canvas.add_rectangle(Pos2::new(60.0, 45.0), Pos2::new(85.0, 70.0));
    let downstream_step = canvas.add_step_sequence(Pos2::new(75.0, 50.0));
    let downstream_callout = canvas.add_text_callout(
        Pos2::new(65.0, 40.0),
        "Downstream callout",
        Some(Pos2::new(80.0, 60.0)),
    );

    // 1. Vertical Cut-Out splice removing columns [30..55] (cut_span = 25)
    assert!(canvas.splice_vertical_band(30.0, 55.0));
    assert_eq!(canvas.raster.image_data.size, [75, 80]);
    assert_eq!(canvas.viewport.image_size, vec2(75.0, 80.0));

    // Verify seamless stitching along the vertical seam at x = 30 across all rows
    for y in [0usize, 17, 42, 79] {
        let left_of_seam = canvas.raster.raw_pixel_at(29, y).unwrap();
        let right_of_seam = canvas.raster.raw_pixel_at(30, y).unwrap();
        assert_eq!(
            left_of_seam,
            Color32::from_rgb(29, y as u8, 200),
            "Pixel immediately left of vertical seam must be original column 29"
        );
        assert_eq!(
            right_of_seam,
            Color32::from_rgb(55, y as u8, 200),
            "Pixel at vertical seam (x=30) must seamlessly stitch original column 55"
        );
    }

    // Upstream annotation is unchanged; downstream annotations shifted by -25 on X
    if let AnnotationKind::PointOfInterest { position, .. } =
        canvas.scene.annotations.iter().find(|a| a.id == upstream_poi).unwrap().kind
    {
        assert!((position.x - 15.0).abs() < 1e-4);
        assert!((position.y - 10.0).abs() < 1e-4);
    }
    if let AnnotationKind::Rectangle { rect } =
        canvas.scene.annotations.iter().find(|a| a.id == downstream_rect).unwrap().kind
    {
        assert!((rect.min.x - 35.0).abs() < 1e-4);
        assert!((rect.max.x - 60.0).abs() < 1e-4);
        assert!((rect.min.y - 45.0).abs() < 1e-4);
        assert!((rect.max.y - 70.0).abs() < 1e-4);
    }
    if let AnnotationKind::StepSequence { position, .. } =
        canvas.scene.annotations.iter().find(|a| a.id == downstream_step).unwrap().kind
    {
        assert!((position.x - 50.0).abs() < 1e-4);
        assert!((position.y - 50.0).abs() < 1e-4);
    }
    if let AnnotationKind::TextCallout { rect, leader_target, .. } =
        canvas.scene.annotations.iter().find(|a| a.id == downstream_callout).unwrap().kind
    {
        assert!((rect.min.x - 40.0).abs() < 1e-4);
        assert_eq!(leader_target, Some(Pos2::new(55.0, 60.0)));
    }

    // 2. Horizontal Cut-Out splice removing rows [20..35] (cut_span = 15)
    assert!(canvas.splice_horizontal_band(20.0, 35.0));
    assert_eq!(canvas.raster.image_data.size, [75, 65]);
    assert_eq!(canvas.viewport.image_size, vec2(75.0, 65.0));

    // Verify seamless stitching along the horizontal seam at y = 20 across columns
    for x in [0usize, 15, 29, 30, 74] {
        let expected_orig_x = if x < 30 { x as u8 } else { (x + 25) as u8 };
        let above_seam = canvas.raster.raw_pixel_at(x, 19).unwrap();
        let below_seam = canvas.raster.raw_pixel_at(x, 20).unwrap();
        assert_eq!(
            above_seam,
            Color32::from_rgb(expected_orig_x, 19, 200),
            "Pixel immediately above horizontal seam must be original row 19"
        );
        assert_eq!(
            below_seam,
            Color32::from_rgb(expected_orig_x, 35, 200),
            "Pixel at horizontal seam (y=20) must seamlessly stitch original row 35"
        );
    }

    // Downstream annotations shifted by -15 on Y
    if let AnnotationKind::Rectangle { rect } =
        canvas.scene.annotations.iter().find(|a| a.id == downstream_rect).unwrap().kind
    {
        assert!((rect.min.x - 35.0).abs() < 1e-4);
        assert!((rect.max.x - 60.0).abs() < 1e-4);
        assert!((rect.min.y - 30.0).abs() < 1e-4);
        assert!((rect.max.y - 55.0).abs() < 1e-4);
    }
    if let AnnotationKind::StepSequence { position, .. } =
        canvas.scene.annotations.iter().find(|a| a.id == downstream_step).unwrap().kind
    {
        assert!((position.x - 50.0).abs() < 1e-4);
        assert!((position.y - 35.0).abs() < 1e-4);
    }
}

#[test]
fn cutout_hover_guide_dashed_segments_and_interactive_pointer_drag_splice() {
    let viewport = Rect::from_min_size(Pos2::ZERO, vec2(200.0, 160.0));
    let mut canvas = CanvasState::new(vec2(200.0, 160.0));
    let step_id = canvas.add_step_sequence(Pos2::new(150.0, 110.0));

    // 1. Verify live hover guide and dashed line segment generation
    let (v_start, v_end) = compute_cutout_hover_guide(
        Pos2::new(60.0, 45.0),
        CutoutOrientation::Vertical,
        canvas.viewport.image_size,
    );
    assert_eq!(v_start, Pos2::new(60.0, 0.0));
    assert_eq!(v_end, Pos2::new(60.0, 160.0));
    let dashes =
        compute_dashed_line_segments(v_start, v_end, CUTOUT_DASH_LENGTH_PX, CUTOUT_GAP_LENGTH_PX);
    assert!(!dashes.is_empty());

    let band_rect = compute_cutout_drag_band_rect(
        40.0,
        90.0,
        CutoutOrientation::Vertical,
        canvas.viewport.image_size,
    );
    assert_eq!(band_rect, Rect::from_min_max(Pos2::new(40.0, 0.0), Pos2::new(90.0, 160.0)));

    // 2. Interactive pointer drag with CanvasTool::CutVertical from x=40 to x=90 (cut_span = 50)
    assert!(canvas.begin_pointer_interaction(
        Pos2::new(40.0, 50.0),
        viewport,
        CanvasTool::CutVertical,
        false,
        false,
    ));
    canvas.update_pointer_interaction(Pos2::new(90.0, 50.0), viewport);
    canvas.end_pointer_interaction(Pos2::new(90.0, 50.0), viewport);

    assert_eq!(canvas.viewport.image_size, vec2(150.0, 160.0));
    assert_eq!(canvas.raster.image_data.size, [150, 160]);
    if let AnnotationKind::StepSequence { position, .. } =
        canvas.scene.annotations.iter().find(|a| a.id == step_id).unwrap().kind
    {
        assert!((position.x - 100.0).abs() < 1e-3);
        assert!((position.y - 110.0).abs() < 1e-3);
    } else {
        panic!("Expected StepSequence");
    }
}

#[test]
fn fix023_geometry_edits_restore_pixels_scene_and_saved_state() {
    for operation in 0..3 {
        let image = ColorImage {
            size: [12, 10],
            source_size: vec2(12.0, 10.0),
            pixels: (0..120).map(|i| Color32::from_rgb(i, 255 - i, i / 2)).collect(),
        };
        let mut canvas = CanvasState::from_color_image(image.clone());
        let annotation = canvas.add_rectangle(Pos2::new(6.0, 4.0), Pos2::new(10.0, 8.0));
        canvas.scene.annotations[0].group_id = Some(annotation);
        canvas.scene.annotations[0].comment = "Grouped review".to_owned();
        let layer_image = ColorImage::filled([2, 2], Color32::GREEN);
        canvas.add_pasted_image_layer(&layer_image, Some(Pos2::new(8.0, 6.0)));
        canvas.selection_rect_doc =
            Some(Rect::from_min_max(Pos2::new(2.0, 1.0), Pos2::new(11.0, 9.0)));
        let scene = canvas.scene.clone();
        let layers = canvas.raster.pasted_layers.clone();
        let selection = canvas.selection_rect_doc;
        canvas.history.mark_saved();
        canvas.is_dirty = false;
        assert!(match operation {
            0 => canvas.crop_canvas(Rect::from_min_max(Pos2::new(2.0, 1.0), Pos2::new(11.0, 9.0))),
            1 => canvas.splice_vertical_band(3.0, 5.0),
            _ => canvas.splice_horizontal_band(2.0, 4.0),
        });
        let edited_image = canvas.raster.image_data.clone();
        let edited_scene = canvas.scene.clone();
        let edited_layers = canvas.raster.pasted_layers.clone();
        assert!(canvas.is_dirty);
        assert!(canvas.undo(), "geometry operation {operation} must be undoable");
        assert_eq!(canvas.raster.image_data, image);
        assert_eq!(canvas.raster.base_image_data, image);
        assert_eq!(canvas.viewport.image_size, vec2(12.0, 10.0));
        assert_eq!(canvas.scene, scene);
        assert_eq!(canvas.raster.pasted_layers, layers);
        assert_eq!(canvas.selection_rect_doc, selection);
        assert!(!canvas.is_dirty);
        assert!(canvas.redo());
        assert_eq!(canvas.raster.image_data, edited_image);
        assert_eq!(canvas.scene, edited_scene);
        assert_eq!(canvas.raster.pasted_layers, edited_layers);
        assert!(canvas.is_dirty);
        assert!(canvas.undo());
        canvas.add_point_of_interest(Pos2::new(1.0, 1.0));
        assert!(!canvas.can_redo());
        assert!(canvas.undo());
        assert!(!canvas.is_dirty);
    }
}

#[test]
fn fix023_cut_consumed_layers_restore_order_pixels_and_reopen_in_both_orientations() {
    for orientation in [CutoutOrientation::Vertical, CutoutOrientation::Horizontal] {
        let mut canvas =
            CanvasState::from_color_image(ColorImage::filled([100, 100], Color32::BLUE));
        canvas.add_pasted_image_layer(
            &ColorImage::filled([5, 5], Color32::RED),
            Some(Pos2::new(2.0, 2.0)),
        );
        let consumed_image = ColorImage {
            size: [10, 10],
            source_size: vec2(10.0, 10.0),
            pixels: (0..100).map(|i| Color32::from_rgb(i, 255 - i, i / 2)).collect(),
        };
        let consumed = canvas.add_pasted_image_layer(&consumed_image, Some(Pos2::new(20.0, 20.0)));
        canvas.add_pasted_image_layer(
            &ColorImage::filled([5, 5], Color32::GREEN),
            Some(Pos2::new(60.0, 60.0)),
        );
        canvas.raster.selected_pasted_layer_id = Some(consumed);
        let original_layers = canvas.raster.pasted_layers.clone();
        assert!(canvas.splice_cutout(orientation, 15.0, 35.0));
        assert_eq!(canvas.raster.pasted_layers.len(), 2);
        assert_eq!(canvas.raster.selected_pasted_layer_id, None);
        let cut_layers = canvas.raster.pasted_layers.clone();
        assert!(canvas.undo());
        assert_eq!(canvas.raster.pasted_layers, original_layers);
        assert_eq!(canvas.raster.selected_pasted_layer_id, Some(consumed));
        assert!(canvas.raster.pasted_layers[1].texture_handle.is_none());
        assert!(canvas.redo());
        assert_eq!(canvas.raster.pasted_layers, cut_layers);
        assert_eq!(canvas.raster.selected_pasted_layer_id, None);

        let directory = std::env::temp_dir().join(format!(
            "soulsnip-consumed-layer-{}-{}",
            std::process::id(),
            crate::config::unique_suffix(),
        ));
        let path = directory.join("cut.png");
        canvas.export_smart_png_to_file(&path, false).unwrap();
        let mut reopened = CanvasState::default();
        reopened.import_smart_png_from_file(&path).unwrap();
        assert_eq!(reopened.raster.pasted_layers, cut_layers);
        assert_eq!(reopened.viewport.image_size, canvas.viewport.image_size);
        // Saving must not discard the consumed source required by subsequent undo.
        assert!(canvas.undo());
        assert_eq!(canvas.raster.pasted_layers, original_layers);
        assert_eq!(canvas.raster.selected_pasted_layer_id, Some(consumed));
        assert!(canvas.redo());
        assert_eq!(canvas.raster.pasted_layers, cut_layers);
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(directory).unwrap();
    }
}

#[test]
fn fix023_chained_geometry_and_auto_bounds_keep_each_history_origin() {
    let image = ColorImage::filled([40, 30], Color32::BLUE);
    let mut canvas = CanvasState::from_color_image(image.clone());
    let id = canvas.add_point_of_interest(Pos2::new(20.0, 15.0));
    assert!(canvas.translate_annotation(id, vec2(3.0, 2.0)));
    let before_crop = canvas.scene.annotations.clone();
    assert!(canvas.crop_canvas(Rect::from_min_max(Pos2::new(5.0, 4.0), Pos2::new(35.0, 26.0))));
    let cropped = canvas.raster.image_data.clone();
    let cropped_annotations = canvas.scene.annotations.clone();
    let layer_id = canvas.add_pasted_image_layer(
        &ColorImage::filled([3, 3], Color32::GREEN),
        Some(Pos2::new(-5.0, -4.0)),
    );
    assert_eq!(canvas.raster.base_image_offset, Pos2::new(5.0, 4.0));
    assert!(canvas.translate_pasted_image_layer(layer_id, vec2(-3.0, -2.0)));
    assert!(canvas.splice_vertical_band(12.0, 14.0));
    let after_vertical = canvas.raster.image_data.clone();
    assert!(canvas.splice_horizontal_band(10.0, 12.0));
    let after_both = canvas.raster.image_data.clone();
    canvas.history.mark_saved();
    assert!(canvas.undo());
    assert!(canvas.is_dirty);
    assert_eq!(canvas.raster.image_data, after_vertical);
    assert!(canvas.undo());
    assert!(canvas.undo()); // move pasted layer back
    assert!(canvas.undo()); // remove pasted layer and restore cropped origin
    assert_eq!(canvas.raster.image_data, cropped);
    assert_eq!(canvas.scene.annotations, cropped_annotations);
    assert_eq!(canvas.raster.base_image_offset, Pos2::ZERO);
    assert!(canvas.undo()); // crop
    assert_eq!(canvas.raster.image_data, image);
    assert_eq!(canvas.scene.annotations, before_crop);
    assert!(canvas.undo()); // pre-crop move in original coordinates
    assert!(canvas.undo()); // original annotation
    assert!(canvas.scene.annotations.is_empty());
    for _ in 0..7 {
        assert!(canvas.redo());
    }
    assert_eq!(canvas.raster.image_data, after_both);
    assert!(!canvas.is_dirty);
    assert!(canvas.undo());
    canvas.add_point_of_interest(Pos2::new(1.0, 1.0));
    assert!(!canvas.can_redo());
    assert_eq!(canvas.history.saved_undo_depth, None);
    assert!(canvas.is_dirty);
}

#[test]
fn fix023_layer_move_undo_restores_cropped_bounds_exactly() {
    for operation in 0..5 {
        let mut canvas = CanvasState::from_color_image(ColorImage::filled([40, 30], Color32::BLUE));
        let layer_id = canvas.add_pasted_image_layer(
            &ColorImage::filled([3, 3], Color32::GREEN),
            Some(Pos2::new(4.0, 5.0)),
        );
        assert!(canvas.crop_canvas(Rect::from_min_max(Pos2::new(5.0, 4.0), Pos2::new(35.0, 26.0))));
        let image = canvas.raster.image_data.clone();
        let base_image = canvas.raster.base_image_data.clone();
        let layers = canvas.raster.pasted_layers.clone();
        canvas.history.mark_saved();
        canvas.is_dirty = false;
        match operation {
            0 => assert!(canvas.translate_pasted_image_layer(layer_id, vec2(1.0, 0.0))),
            1 => assert!(canvas.resize_pasted_image_layer(
                layer_id,
                Rect::from_min_max(Pos2::new(-2.0, 1.0), Pos2::new(8.0, 10.0))
            )),
            2 => assert!(canvas.delete_pasted_layer_by_id(layer_id)),
            3 => {
                canvas.add_pasted_image_layer(
                    &ColorImage::filled([4, 4], Color32::RED),
                    Some(Pos2::new(5.0, 5.0)),
                );
            }
            _ => {
                assert!(canvas.cut_selected_region().is_some());
            }
        }
        let moved_layers = canvas.raster.pasted_layers.clone();
        let edited_image = canvas.raster.image_data.clone();
        let edited_offset = canvas.raster.base_image_offset;
        let edited_size = canvas.viewport.image_size;
        assert!(canvas.undo());
        assert_eq!(canvas.viewport.image_size, vec2(30.0, 22.0));
        assert_eq!(canvas.raster.base_image_offset, Pos2::ZERO);
        assert_eq!(canvas.raster.image_data, image);
        assert_eq!(canvas.raster.base_image_data, base_image);
        assert_eq!(canvas.raster.pasted_layers, layers);
        assert!(!canvas.is_dirty);
        assert!(canvas.redo());
        assert_eq!(canvas.raster.pasted_layers, moved_layers);
        assert_eq!(canvas.raster.image_data, edited_image);
        assert_eq!(canvas.raster.base_image_offset, edited_offset);
        assert_eq!(canvas.viewport.image_size, edited_size);
        assert!(canvas.is_dirty);
        assert!(canvas.undo());
        assert_eq!(canvas.raster.image_data, image);
    }
}

#[test]
fn fix023_pointer_layer_edits_and_cancel_restore_clipped_crop_bounds() {
    for resize in [false, true] {
        let mut canvas = CanvasState::from_color_image(ColorImage::filled([80, 60], Color32::BLUE));
        let layer_id = canvas.add_pasted_image_layer(
            &ColorImage::filled([30, 25], Color32::GREEN),
            Some(Pos2::new(4.0, 5.0)),
        );
        assert!(canvas.crop_canvas(Rect::from_min_max(Pos2::new(5.0, 4.0), Pos2::new(75.0, 56.0))));
        let image = canvas.raster.image_data.clone();
        let base_image = canvas.raster.base_image_data.clone();
        let layers = canvas.raster.pasted_layers.clone();
        let viewport = Rect::from_min_size(Pos2::ZERO, vec2(160.0, 120.0));
        canvas.history.mark_saved();
        canvas.is_dirty = false;
        let rect = canvas.raster.pasted_layers[0].rect;
        let start = if resize { rect.max } else { rect.center() };
        if !resize {
            canvas.raster.selected_pasted_layer_id = None;
        }
        let start_screen = canvas.viewport.doc_to_screen(start, viewport);
        assert!(canvas.begin_pointer_interaction(
            start_screen,
            viewport,
            CanvasTool::Select,
            false,
            false
        ));
        let end_screen = start_screen + if resize { vec2(8.0, 6.0) } else { vec2(5.0, 3.0) };
        canvas.update_pointer_interaction(end_screen, viewport);
        canvas.end_pointer_interaction(end_screen, viewport);
        let edited_image = canvas.raster.image_data.clone();
        let edited_size = canvas.viewport.image_size;
        let edited_offset = canvas.raster.base_image_offset;
        let edited_layers = canvas.raster.pasted_layers.clone();
        assert!(canvas.undo());
        assert_eq!(canvas.viewport.image_size, vec2(70.0, 52.0));
        assert_eq!(canvas.raster.base_image_offset, Pos2::ZERO);
        assert_eq!(canvas.raster.image_data, image);
        assert_eq!(canvas.raster.base_image_data, base_image);
        assert_eq!(canvas.raster.pasted_layers, layers);
        assert!(!canvas.is_dirty);
        assert!(canvas.redo());
        assert_eq!(canvas.raster.image_data, edited_image);
        assert_eq!(canvas.viewport.image_size, edited_size);
        assert_eq!(canvas.raster.base_image_offset, edited_offset);
        assert_eq!(canvas.raster.pasted_layers, edited_layers);
        assert!(canvas.is_dirty);
        assert!(canvas.undo());

        canvas.raster.selected_pasted_layer_id = if resize { Some(layer_id) } else { None };
        let start_screen = canvas.viewport.doc_to_screen(start, viewport);
        assert!(canvas.begin_pointer_interaction(
            start_screen,
            viewport,
            CanvasTool::Select,
            false,
            false
        ));
        canvas.update_pointer_interaction(start_screen + vec2(-8.0, -6.0), viewport);
        canvas.cancel_active_drag();
        assert_eq!(canvas.raster.image_data, image);
        assert_eq!(canvas.raster.base_image_offset, Pos2::ZERO);
        assert_eq!(canvas.raster.pasted_layers, layers);
        assert!(!canvas.is_dirty);
    }
}

#[test]
fn fix023_noop_layer_interactions_preserve_saved_crop_and_redo_history() {
    for resize in [false, true] {
        for scenario in 0..4 {
            let image = ColorImage::filled([80, 60], Color32::BLUE);
            let mut canvas = CanvasState::from_color_image(image.clone());
            let layer_id = canvas.add_pasted_image_layer(
                &ColorImage::filled([30, 25], Color32::GREEN),
                Some(Pos2::new(4.0, 5.0)),
            );
            let original_layers = canvas.raster.pasted_layers.clone();
            assert!(
                canvas.crop_canvas(Rect::from_min_max(Pos2::new(5.0, 4.0), Pos2::new(75.0, 56.0)))
            );
            canvas.history.mark_saved();
            canvas.is_dirty = false;
            canvas.add_point_of_interest(Pos2::new(60.0, 40.0));
            assert!(canvas.undo()); // retain a redo entry across the no-op interaction
            let saved_image = canvas.raster.image_data.clone();
            let saved_base_image = canvas.raster.base_image_data.clone();
            let saved_layers = canvas.raster.pasted_layers.clone();
            let saved_history = canvas.history.clone();
            let viewport = Rect::from_min_size(Pos2::ZERO, vec2(160.0, 120.0));
            let rect = canvas.raster.pasted_layers[0].rect;
            let start = if resize { rect.max } else { rect.center() };
            canvas.raster.selected_pasted_layer_id = if resize { Some(layer_id) } else { None };
            let start_screen = canvas.viewport.doc_to_screen(start, viewport);
            assert!(canvas.begin_pointer_interaction(
                start_screen,
                viewport,
                CanvasTool::Select,
                false,
                false
            ));
            if scenario >= 2 {
                assert!(
                    canvas.update_pointer_interaction(start_screen + vec2(-8.0, -6.0), viewport)
                );
            }
            if scenario % 2 == 0 {
                canvas.end_pointer_interaction(start_screen, viewport);
            } else {
                assert!(canvas.update_pointer_interaction(start_screen, viewport));
                canvas.cancel_active_drag();
            }
            assert_eq!(
                canvas.viewport.image_size,
                vec2(70.0, 52.0),
                "resize={resize}, scenario={scenario}"
            );
            assert_eq!(canvas.raster.base_image_offset, Pos2::ZERO);
            assert_eq!(canvas.raster.image_data, saved_image);
            assert_eq!(canvas.raster.base_image_data, saved_base_image);
            assert_eq!(canvas.raster.pasted_layers, saved_layers);
            assert_eq!(canvas.history, saved_history);
            assert!(!canvas.is_dirty);
            assert!(canvas.redo()); // the preserved redo entry stays in the saved coordinates
            assert!(matches!(canvas.scene.annotations[0].kind,
                    AnnotationKind::PointOfInterest { position, .. }
                        if position == Pos2::new(60.0, 40.0)));
            assert!(canvas.undo());
            assert!(canvas.undo()); // crop remains the previous undo entry
            assert_eq!(canvas.raster.image_data, image);
            assert_eq!(canvas.raster.base_image_offset, Pos2::ZERO);
            assert_eq!(canvas.raster.pasted_layers, original_layers);
            assert!(canvas.redo());
            assert_eq!(canvas.raster.image_data, saved_image);
            assert_eq!(canvas.raster.pasted_layers, saved_layers);
            assert!(!canvas.is_dirty);
        }
    }
}

#[test]
fn fix023_tiny_layer_pointer_motion_restores_exact_initial_rect() {
    for cancel in [false, true] {
        for scenario in 0..3 {
            let mut canvas =
                CanvasState::from_color_image(ColorImage::filled([80, 60], Color32::BLUE));
            canvas.add_pasted_image_layer(
                &ColorImage::filled([30, 25], Color32::GREEN),
                Some(Pos2::new(4.0, 5.0)),
            );
            assert!(
                canvas.crop_canvas(Rect::from_min_max(Pos2::new(5.0, 4.0), Pos2::new(75.0, 56.0)))
            );
            canvas.history.mark_saved();
            canvas.is_dirty = false;
            let saved_image = canvas.raster.image_data.clone();
            let saved_base = canvas.raster.base_image_data.clone();
            let saved_layers = canvas.raster.pasted_layers.clone();
            let saved_history = canvas.history.clone();
            let viewport = Rect::from_min_size(Pos2::ZERO, vec2(160.0, 120.0));
            let start = canvas.raster.pasted_layers[0].rect.center();
            canvas.raster.selected_pasted_layer_id = None;
            let start_screen = canvas.viewport.doc_to_screen(start, viewport);
            assert!(canvas.begin_pointer_interaction(
                start_screen,
                viewport,
                CanvasTool::Select,
                false,
                false
            ));
            let tiny = 1.0 / 2048.0;
            let steps = if scenario == 0 { 1 } else { 8 };
            for step in 1..=steps {
                assert!(canvas.update_pointer_interaction(
                    start_screen + vec2(tiny * step as f32, 0.0),
                    viewport
                ));
            }
            let end_screen = if scenario == 2 {
                for step in (0..steps).rev() {
                    assert!(canvas.update_pointer_interaction(
                        start_screen + vec2(tiny * step as f32, 0.0),
                        viewport
                    ));
                }
                start_screen
            } else {
                start_screen + vec2(tiny * steps as f32, 0.0)
            };
            if cancel {
                canvas.cancel_active_drag();
            } else {
                canvas.end_pointer_interaction(end_screen, viewport);
            }
            assert_eq!(
                canvas.raster.pasted_layers, saved_layers,
                "cancel={cancel}, scenario={scenario}"
            );
            assert_eq!(canvas.viewport.image_size, vec2(70.0, 52.0));
            assert_eq!(canvas.raster.base_image_offset, Pos2::ZERO);
            assert_eq!(canvas.raster.image_data, saved_image);
            assert_eq!(canvas.raster.base_image_data, saved_base);
            assert_eq!(canvas.history, saved_history);
            assert!(!canvas.is_dirty);
        }
    }
}

#[test]
fn fix023_pointer_crop_and_cut_tools_record_reversible_edits() {
    for tool in [CanvasTool::Crop, CanvasTool::CutVertical, CanvasTool::CutHorizontal] {
        let mut canvas = CanvasState::from_color_image(ColorImage::filled([80, 60], Color32::BLUE));
        let original = canvas.raster.image_data.clone();
        let viewport = Rect::from_min_size(Pos2::ZERO, vec2(80.0, 60.0));
        assert!(canvas.begin_pointer_interaction(
            Pos2::new(10.0, 10.0),
            viewport,
            tool,
            false,
            false
        ));
        canvas.update_pointer_interaction(Pos2::new(40.0, 30.0), viewport);
        canvas.end_pointer_interaction(Pos2::new(40.0, 30.0), viewport);
        assert_ne!(canvas.raster.image_data.size, original.size);
        let edited = canvas.raster.image_data.clone();
        assert!(canvas.undo());
        assert_eq!(canvas.raster.image_data, original);
        assert!(!canvas.is_dirty);
        assert!(canvas.redo());
        assert_eq!(canvas.raster.image_data, edited);
    }
}

#[test]
fn large_capture_cutout_and_crop_history_coherence_and_mid_drag_cancellation() {
    // 1. >4096px wide capture splice does not downsample and rejected cut does not mutate bitmap
    let mut wide_canvas = CanvasState::new(vec2(5000.0, 12.0));
    let initial_preview_size = wide_canvas.raster.image_data.size;
    assert!(!wide_canvas.splice_vertical_band(100.0, 100.2)); // zero pixel span after rounding
    assert!(!wide_canvas.splice_vertical_band(0.0, 5000.0)); // cannot cut entire canvas width
    assert_eq!(wide_canvas.raster.image_data.size, initial_preview_size);
    assert!(!wide_canvas.is_dirty);

    let p_id = wide_canvas.add_point_of_interest(Pos2::new(4500.0, 6.0));
    assert!(wide_canvas.splice_vertical_band(1000.0, 1100.0));
    assert_eq!(wide_canvas.viewport.image_size, vec2(4900.0, 12.0));
    assert_eq!(wide_canvas.raster.image_data.size, [4900, 12]);
    if let AnnotationKind::PointOfInterest { position, .. } =
        wide_canvas.scene.annotations.iter().find(|a| a.id == p_id).unwrap().kind
    {
        assert_eq!(position, Pos2::new(4400.0, 6.0));
    } else {
        panic!("Expected PointOfInterest");
    }

    // 2. Geometry changes preserve earlier history and restore its coordinate baseline.
    assert!(wide_canvas.can_undo());
    assert!(!wide_canvas.can_redo());
    assert!(wide_canvas.undo());
    assert_eq!(wide_canvas.raster.image_data.size, initial_preview_size);
    assert_eq!(wide_canvas.viewport.image_size, vec2(5000.0, 12.0));
    assert!(wide_canvas.is_dirty);
    assert!(wide_canvas.undo());
    assert!(wide_canvas.scene.annotations.is_empty());
    assert!(!wide_canvas.is_dirty);
    assert!(wide_canvas.redo());
    assert!(wide_canvas.redo());
    assert_eq!(wide_canvas.raster.image_data.size, [4900, 12]);

    // Adding and undoing a post-cut annotation returns to the dirty cut state.
    let post_id = wide_canvas.add_rectangle(Pos2::new(20.0, 2.0), Pos2::new(80.0, 10.0));
    let _ = post_id;
    assert!(wide_canvas.undo());
    assert!(wide_canvas.is_dirty);

    // 3. Switching tools mid-drag reverts uncommitted MovingAnnotation mutation
    let viewport = Rect::from_min_size(Pos2::ZERO, vec2(200.0, 160.0));
    let mut drag_canvas = CanvasState::new(vec2(200.0, 160.0));
    let ann_id = drag_canvas.add_point_of_interest(Pos2::new(100.0, 80.0));
    assert!(drag_canvas.begin_pointer_interaction(
        Pos2::new(100.0, 80.0),
        viewport,
        CanvasTool::Select,
        false,
        false,
    ));
    drag_canvas.update_pointer_interaction(Pos2::new(140.0, 110.0), viewport);
    drag_canvas.apply_topbar_command(&TopBarCommand::SelectTool(CanvasTool::Crop), viewport);
    assert!(drag_canvas.drag_mode.is_none());
    if let AnnotationKind::PointOfInterest { position, .. } =
        drag_canvas.scene.annotations.iter().find(|a| a.id == ann_id).unwrap().kind
    {
        assert_eq!(position, Pos2::new(100.0, 80.0));
    } else {
        panic!("Expected PointOfInterest");
    }
}

#[test]
fn blank_sketchpad_1920x1080_and_overview_notes_undo_redo_invariants_hold() {
    // 1. Blank sketchpad initializes a clean, editable 1920x1080 canvas with zero automatic shapes
    let mut sketch = CanvasState::new_blank_sketchpad();
    assert_eq!(sketch.viewport.image_size, Vec2::new(1920.0, 1080.0));
    assert_eq!(sketch.raster.image_data.size, [1920, 1080]);
    assert!(sketch.scene.annotations.is_empty());
    assert_eq!(sketch.overview_notes, "");
    assert_eq!(sketch.document_name, DEFAULT_SKETCHPAD_DOCUMENT_NAME);
    assert!(sketch.is_blank_sketchpad);
    assert!(!sketch.is_dirty);
    assert_eq!(sketch.raster.raw_pixel_at(960, 540), Some(DEFAULT_SKETCHPAD_BG_COLOR));

    let initial_ptr = sketch.raster.bitmap_pixel_ptr();

    // 2. Overview notes update is undo-backed without touching annotations or bitmap buffer
    assert!(sketch.update_overview_notes("Whole-image layout feedback for 1080p sketchpad"));
    assert_eq!(sketch.overview_notes, "Whole-image layout feedback for 1080p sketchpad");
    assert!(sketch.scene.annotations.is_empty());
    assert!(sketch.is_dirty);
    assert_eq!(sketch.raster.bitmap_pixel_ptr(), initial_ptr);

    assert!(sketch.undo());
    assert_eq!(sketch.overview_notes, "");
    assert!(!sketch.is_dirty);
    assert_eq!(sketch.raster.bitmap_pixel_ptr(), initial_ptr);

    assert!(sketch.redo());
    assert_eq!(sketch.overview_notes, "Whole-image layout feedback for 1080p sketchpad");
    assert!(sketch.is_dirty);
    assert_eq!(sketch.raster.bitmap_pixel_ptr(), initial_ptr);

    // 3. Immediate sketching/annotation on the 1920x1080 blank sketchpad works cleanly
    let rect_id = sketch.add_rectangle(Pos2::new(120.0, 140.0), Pos2::new(640.0, 480.0));
    assert_eq!(sketch.scene.annotations.len(), 1);
    assert_eq!(sketch.scene.annotations[0].id, rect_id);
    assert_eq!(sketch.raster.bitmap_pixel_ptr(), initial_ptr);

    // 4. TopBarCommand::NewBlankSketchpad resets an annotated canvas to a clean 1920x1080 sketchpad with zero automatic shapes
    let viewport = Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 720.0));
    assert!(sketch.apply_topbar_command(&TopBarCommand::NewBlankSketchpad, viewport));
    assert_eq!(sketch.viewport.image_size, Vec2::new(1920.0, 1080.0));
    assert_eq!(sketch.raster.image_data.size, [1920, 1080]);
    assert!(sketch.scene.annotations.is_empty());
    assert_eq!(sketch.overview_notes, "");
    assert!(sketch.is_blank_sketchpad);
    assert!(!sketch.is_dirty);
}

#[test]
fn geometric_shapes_status_stamps_and_same_tool_selection_invariants_hold() {
    let viewport = Rect::from_min_size(Pos2::ZERO, vec2(960.0, 540.0));
    let mut canvas = CanvasState::new(vec2(960.0, 540.0));
    let palette = SoulSnipPalette::default();

    // 1. Drag-create an Ellipse shape from (60, 60) to (220, 160)
    assert!(canvas.begin_pointer_interaction(
        Pos2::new(60.0, 60.0),
        viewport,
        CanvasTool::Ellipse,
        false,
        false,
    ));
    canvas.update_pointer_interaction(Pos2::new(220.0, 160.0), viewport);
    let ellipse_id = canvas
        .end_pointer_interaction(Pos2::new(220.0, 160.0), viewport)
        .expect("Ellipse drag must commit annotation");
    assert_eq!(canvas.scene.annotations.len(), 1);
    assert_eq!(canvas.scene.annotations[0].marker_tag(), "[#1]");

    // 2. Clicking inside/on the existing Ellipse while CanvasTool::Ellipse is STILL active
    // selects and moves the existing Ellipse rather than dropping a duplicate shape on top!
    assert!(canvas.begin_pointer_interaction(
        Pos2::new(140.0, 110.0),
        viewport,
        CanvasTool::Ellipse,
        false,
        false,
    ));
    assert_eq!(
        canvas.scene.annotations.len(),
        1,
        "Same-tool click must not create a duplicate Ellipse"
    );
    assert_eq!(canvas.scene.selected_id, Some(ellipse_id));
    canvas.update_pointer_interaction(Pos2::new(160.0, 125.0), viewport);
    let moved_id = canvas.end_pointer_interaction(Pos2::new(160.0, 125.0), viewport);
    assert_eq!(moved_id, Some(ellipse_id));
    assert_eq!(canvas.scene.annotations.len(), 1);
    if let AnnotationKind::Ellipse { rect } = canvas.scene.annotations[0].kind {
        assert!((rect.min.x - 80.0).abs() < 1e-2);
        assert!((rect.min.y - 75.0).abs() < 1e-2);
    } else {
        panic!("Expected Ellipse annotation");
    }

    // 3. Drag-create a straight Line shape from (320, 80) to (500, 200)
    assert!(canvas.begin_pointer_interaction(
        Pos2::new(320.0, 80.0),
        viewport,
        CanvasTool::Line,
        false,
        false,
    ));
    canvas.update_pointer_interaction(Pos2::new(500.0, 200.0), viewport);
    let line_id = canvas
        .end_pointer_interaction(Pos2::new(500.0, 200.0), viewport)
        .expect("Line drag must commit annotation");
    assert_eq!(canvas.scene.annotations.len(), 2);
    assert_eq!(canvas.scene.annotations[1].marker_tag(), "[#2]");

    // Same-tool click on the midpoint of the Line (410, 140) while CanvasTool::Line is active selects it
    assert!(canvas.begin_pointer_interaction(
        Pos2::new(410.0, 140.0),
        viewport,
        CanvasTool::Line,
        false,
        false,
    ));
    assert_eq!(canvas.scene.selected_id, Some(line_id));
    canvas.end_pointer_interaction(Pos2::new(410.0, 140.0), viewport);
    assert_eq!(
        canvas.scene.annotations.len(),
        2,
        "Same-tool click on Line must select existing Line without creating duplicate"
    );

    // 4. Legacy stamps retain selection, transforms, and glyph rendering.
    let stamp1_id = canvas.add_status_stamp(Pos2::new(620.0, 120.0), StatusStampKind::Checkmark);
    assert_eq!(canvas.scene.annotations.len(), 3);
    assert_eq!(canvas.scene.annotations[2].marker_tag(), "[B1]");

    // Selecting a legacy stamp must preserve its data
    assert!(canvas.begin_pointer_interaction(
        Pos2::new(622.0, 121.0),
        viewport,
        CanvasTool::Select,
        false,
        false,
    ));
    canvas.end_pointer_interaction(Pos2::new(622.0, 121.0), viewport);
    assert_eq!(
        canvas.scene.annotations.len(),
        3,
        "Selecting a legacy stamp must preserve the annotation count"
    );
    assert_eq!(canvas.scene.selected_id, Some(stamp1_id));

    // Add Warning [B2] and Cross [B3] stamps at distinct positions
    let stamp2_id = canvas.add_status_stamp(Pos2::new(700.0, 180.0), StatusStampKind::Warning);
    let stamp3_id = canvas.add_status_stamp(Pos2::new(780.0, 240.0), StatusStampKind::Cross);
    assert_eq!(canvas.scene.annotations.len(), 5);
    assert_eq!(canvas.scene.annotations[3].marker_tag(), "[B2]");
    assert_eq!(canvas.scene.annotations[4].marker_tag(), "[B3]");

    // Verify high-contrast vector glyph geometry for Checkmark, Warning, and Cross
    for kind in [StatusStampKind::Checkmark, StatusStampKind::Warning, StatusStampKind::Cross] {
        let fill = kind.default_color();
        let glyph = compute_status_stamp_glyph_geometry(
            kind,
            Pos2::new(200.0, 200.0),
            DEFAULT_STATUS_STAMP_RADIUS,
            fill,
            3.0,
            &palette,
        );
        assert!(glyph.segments.len() >= 2, "StatusStamp {kind:?} must emit vector stroke segments");
        assert_ne!(
            glyph.glyph_color, glyph.badge_fill,
            "StatusStamp {kind:?} glyph stroke must contrast with badge fill"
        );
        assert!(glyph.glyph_stroke_width >= 1.8);
        if kind == StatusStampKind::Warning {
            assert!(glyph.dot_center.is_some());
        }
    }

    // Delete middle stamp [B2] and verify [B3] re-indexes to [B2], then undo restores [B1..B3]
    assert!(canvas.delete_annotation_by_id(stamp2_id));
    assert_eq!(canvas.scene.annotations.len(), 4);
    assert_eq!(canvas.scene.annotations[3].id, stamp3_id);
    assert_eq!(canvas.scene.annotations[3].marker_tag(), "[B2]");
    assert!(canvas.undo());
    assert_eq!(canvas.scene.annotations.len(), 5);
    assert_eq!(canvas.scene.annotations[4].marker_tag(), "[B3]");

    // Cycle status stamp kind on stamp1_id and verify undo/redo
    assert!(canvas.set_status_stamp_kind(stamp1_id, StatusStampKind::Cross));
    assert!(canvas.undo());
    if let AnnotationKind::StatusStamp { stamp_kind, .. } = canvas.scene.annotations[2].kind {
        assert_eq!(stamp_kind, StatusStampKind::Checkmark);
    } else {
        panic!("Expected StatusStamp");
    }
}

#[test]
fn wheel_zoom_single_notch_and_multi_frame_smooth_decay_match_15_percent_ratio() {
    let viewport = Rect::from_min_size(Pos2::new(0.0, 38.0), vec2(1280.0, 720.0));
    let pointer = Pos2::new(640.0, 398.0);

    // 1. Single standard upward wheel notch (+40.0 points) scales 1.0 -> 1.15x (+15%)
    let mut canvas_up = CanvasState::new(vec2(960.0, 540.0));
    assert!(canvas_up.viewport.handle_wheel_zoom(
        DEFAULT_WHEEL_NOTCH_DELTA,
        pointer,
        viewport,
        false
    ));
    assert!(
        (canvas_up.viewport.zoom - WHEEL_ZOOM_NOTCH_RATIO).abs() < 1e-5,
        "Expected 1.15x zoom after +1 notch, got {}",
        canvas_up.viewport.zoom
    );
    assert_eq!(canvas_up.viewport.zoom_percent(), 115);

    // 2. Single standard downward wheel notch (-40.0 points) scales 1.0 -> 1.0 / 1.15
    let mut canvas_down = CanvasState::new(vec2(960.0, 540.0));
    assert!(canvas_down.viewport.handle_wheel_zoom(
        -DEFAULT_WHEEL_NOTCH_DELTA,
        pointer,
        viewport,
        false
    ));
    assert!(
        (canvas_down.viewport.zoom - (1.0 / WHEEL_ZOOM_NOTCH_RATIO)).abs() < 1e-5,
        "Expected 1.0 / 1.15 zoom after -1 notch, got {}",
        canvas_down.viewport.zoom
    );

    // 3. Multi-frame egui smooth-scroll decay across 10 animation frames summing to +40.0 points
    // must compound to 1.15x (NOT 1.15^10 = 4.05x slamming into 400% max zoom).
    let smooth_decay_frames: [f32; 10] = [12.7, 8.7, 5.9, 4.0, 2.8, 1.9, 1.3, 1.0, 0.9, 0.8];
    let total_delta: f32 = smooth_decay_frames.iter().sum();
    assert!((total_delta - DEFAULT_WHEEL_NOTCH_DELTA).abs() < 1e-4);

    let mut canvas_smooth = CanvasState::new(vec2(960.0, 540.0));
    for frame_delta in smooth_decay_frames {
        assert!(canvas_smooth.viewport.handle_wheel_zoom(frame_delta, pointer, viewport, false));
    }
    assert!(
        (canvas_smooth.viewport.zoom - WHEEL_ZOOM_NOTCH_RATIO).abs() < 1e-4,
        "10-frame smooth scroll decay summing to 1 notch must equal 1.15x, got {}",
        canvas_smooth.viewport.zoom
    );
    assert!(canvas_smooth.viewport.zoom < MAX_CANVAS_ZOOM);

    // 4. Proportional fractional scaling: two half-notches (+20.0 each) equal one full notch (1.15x)
    let mut canvas_half = CanvasState::new(vec2(960.0, 540.0));
    assert!(canvas_half.viewport.handle_wheel_zoom(
        DEFAULT_WHEEL_NOTCH_DELTA * 0.5,
        pointer,
        viewport,
        false
    ));
    assert!((canvas_half.viewport.zoom - WHEEL_ZOOM_NOTCH_RATIO.sqrt()).abs() < 1e-5);
    assert!(canvas_half.viewport.handle_wheel_zoom(
        DEFAULT_WHEEL_NOTCH_DELTA * 0.5,
        pointer,
        viewport,
        false
    ));
    assert!((canvas_half.viewport.zoom - WHEEL_ZOOM_NOTCH_RATIO).abs() < 1e-5);
}

#[test]
fn wheel_zoom_preserves_cursor_anchor_and_round_trip_stability() {
    let viewport = Rect::from_min_size(Pos2::new(0.0, 38.0), vec2(1280.0, 720.0));
    let image_size = vec2(960.0, 540.0);
    let mut canvas = CanvasState::new(image_size);
    canvas.viewport.pan_offset = vec2(35.0, -22.0);
    let initial_pan = canvas.viewport.pan_offset;
    let anchor_screen = Pos2::new(420.0, 310.0);

    let anchor_doc_initial = canvas.viewport.screen_to_doc(anchor_screen, viewport);

    // Smooth zoom in across 8 frames (total +80.0 points = +2 notches)
    let zoom_in_frames: [f32; 8] = [24.0, 18.0, 13.0, 9.5, 6.5, 4.5, 2.8, 1.7];
    for delta in zoom_in_frames {
        assert!(canvas.viewport.handle_wheel_zoom(delta, anchor_screen, viewport, false));
        let doc_now = canvas.viewport.screen_to_doc(anchor_screen, viewport);
        assert!(
            (doc_now.x - anchor_doc_initial.x).abs() < 1e-2
                && (doc_now.y - anchor_doc_initial.y).abs() < 1e-2,
            "policy violation during zoom-in: expected {:?}, got {:?}",
            anchor_doc_initial,
            doc_now
        );
    }
    assert!(
        (canvas.viewport.zoom - (WHEEL_ZOOM_NOTCH_RATIO * WHEEL_ZOOM_NOTCH_RATIO)).abs() < 1e-4
    );

    // Smooth zoom out across 8 frames (total -80.0 points = -2 notches)
    for delta in zoom_in_frames {
        assert!(canvas.viewport.handle_wheel_zoom(-delta, anchor_screen, viewport, false));
        let doc_now = canvas.viewport.screen_to_doc(anchor_screen, viewport);
        assert!(
            (doc_now.x - anchor_doc_initial.x).abs() < 1e-2
                && (doc_now.y - anchor_doc_initial.y).abs() < 1e-2,
            "policy violation during zoom-out: expected {:?}, got {:?}",
            anchor_doc_initial,
            doc_now
        );
    }

    assert!((canvas.viewport.zoom - 1.0).abs() < 1e-4);
    assert!((canvas.viewport.pan_offset.x - initial_pan.x).abs() < 1e-2);
    assert!((canvas.viewport.pan_offset.y - initial_pan.y).abs() < 1e-2);
}

#[test]
fn wheel_zoom_clamps_to_min_max_bounds_and_rejects_noise_or_non_finite_deltas() {
    let viewport = Rect::from_min_size(Pos2::new(0.0, 38.0), vec2(1280.0, 720.0));
    let pointer = Pos2::new(500.0, 360.0);
    let mut canvas = CanvasState::new(vec2(960.0, 540.0));
    canvas.viewport.pan_offset = vec2(12.0, -8.0);
    let initial_pan = canvas.viewport.pan_offset;

    // Sub-threshold noise (|delta| <= 1e-4) and non-finite values must not mutate state
    for invalid_delta in [0.0, 1e-4, -1e-4, 5e-5, -5e-5, f32::NAN, f32::INFINITY, f32::NEG_INFINITY]
    {
        assert_eq!(CanvasViewport::wheel_zoom_multiplier(invalid_delta), 1.0);
        assert!(!canvas.viewport.handle_wheel_zoom(invalid_delta, pointer, viewport, false));
        assert_eq!(canvas.viewport.zoom, 1.0);
        assert_eq!(canvas.viewport.pan_offset, initial_pan);
    }

    // Pointer outside viewport must be rejected with zero mutation
    assert!(!canvas.viewport.handle_wheel_zoom(
        DEFAULT_WHEEL_NOTCH_DELTA,
        Pos2::new(10.0, 10.0),
        viewport,
        false
    ));
    assert_eq!(canvas.viewport.zoom, 1.0);
    assert_eq!(canvas.viewport.pan_offset, initial_pan);

    // Repeated upward notches must clamp strictly at MAX_CANVAS_ZOOM (4.00)
    for _ in 0..30 {
        assert!(canvas.viewport.handle_wheel_zoom(
            DEFAULT_WHEEL_NOTCH_DELTA,
            pointer,
            viewport,
            false
        ));
        assert!(
            canvas.viewport.zoom >= MIN_CANVAS_ZOOM && canvas.viewport.zoom <= MAX_CANVAS_ZOOM,
            "zoom {} out of bounds",
            canvas.viewport.zoom
        );
    }
    assert_eq!(canvas.viewport.zoom, MAX_CANVAS_ZOOM);

    // Repeated downward notches must clamp strictly at MIN_CANVAS_ZOOM (0.25)
    for _ in 0..40 {
        assert!(canvas.viewport.handle_wheel_zoom(
            -DEFAULT_WHEEL_NOTCH_DELTA,
            pointer,
            viewport,
            false
        ));
        assert!(
            canvas.viewport.zoom >= MIN_CANVAS_ZOOM && canvas.viewport.zoom <= MAX_CANVAS_ZOOM,
            "zoom {} out of bounds",
            canvas.viewport.zoom
        );
    }
    assert_eq!(canvas.viewport.zoom, MIN_CANVAS_ZOOM);
}

#[test]
fn cut_selected_region_and_paste_subimage_are_reversible_via_undo_and_redo() {
    let mut canvas = CanvasState::new(vec2(120.0, 90.0));
    canvas.ensure_document_resolution_image();
    let original_pixels = canvas.raster.image_data.pixels.clone();
    let sel_rect = Rect::from_min_max(Pos2::new(20.0, 15.0), Pos2::new(60.0, 45.0));
    canvas.selection_rect_doc = Some(sel_rect);

    // 1. Cut selected region
    let cut_img = canvas.cut_selected_region().expect("cut_selected_region must return subimage");
    assert_eq!(cut_img.size, [40, 30]);
    assert!(canvas.selection_rect_doc.is_none());
    assert!(canvas.is_dirty);
    assert!(canvas.can_undo());
    assert_eq!(canvas.raster.raw_pixel_at(25, 20), Some(DEFAULT_SKETCHPAD_BG_COLOR));

    // 2. Undo Cut -> restores exact original pixels and selection_rect_doc
    assert!(canvas.undo());
    assert_eq!(canvas.raster.image_data.pixels, original_pixels);
    assert_eq!(canvas.selection_rect_doc, Some(sel_rect));
    assert!(!canvas.is_dirty);
    assert!(canvas.can_redo());

    // 3. Redo Cut -> re-applies cut region
    assert!(canvas.redo());
    assert!(canvas.selection_rect_doc.is_none());
    assert!(canvas.is_dirty);
    assert_eq!(canvas.raster.raw_pixel_at(25, 20), Some(DEFAULT_SKETCHPAD_BG_COLOR));

    // 4. Paste cut_img at offset (100, 70) -> creates a movable PastedImageLayer without mutating base image_data
    let post_cut_pixels = canvas.raster.image_data.pixels.clone();
    let pasted_rect = canvas.paste_subimage(&cut_img, Some(Pos2::new(70.0, 50.0)));
    assert_eq!(pasted_rect, Rect::from_min_size(Pos2::new(70.0, 50.0), vec2(40.0, 30.0)));
    assert_eq!(canvas.raster.pasted_layers.len(), 1);
    let layer_id = canvas.raster.pasted_layers[0].id;
    assert_eq!(canvas.raster.selected_pasted_layer_id, Some(layer_id));
    assert_eq!(canvas.raster.pasted_layers[0].rect, pasted_rect);
    assert_eq!(canvas.raster.image_data.pixels, post_cut_pixels);

    // 5. Undo Paste -> removes pasted layer and leaves exact post-cut base pixels
    assert!(canvas.undo());
    assert!(canvas.raster.pasted_layers.is_empty());
    assert!(canvas.raster.selected_pasted_layer_id.is_none());
    assert_eq!(canvas.raster.image_data.pixels, post_cut_pixels);

    // 6. Redo Paste -> restores pasted layer at exact rect
    assert!(canvas.redo());
    assert_eq!(canvas.raster.pasted_layers.len(), 1);
    assert_eq!(canvas.raster.selected_pasted_layer_id, Some(layer_id));
    assert_eq!(canvas.raster.pasted_layers[0].rect, pasted_rect);
}

#[test]
fn feat001_pasted_image_layer_drag_and_z_order_reordering_with_undo_redo() {
    let viewport = Rect::from_min_size(Pos2::ZERO, vec2(400.0, 300.0));
    let mut canvas = CanvasState::new(vec2(200.0, 150.0));
    canvas.ensure_document_resolution_image();

    let red_layer = ColorImage::filled([40, 40], Color32::from_rgb(220, 40, 40));
    let green_layer = ColorImage::filled([40, 40], Color32::from_rgb(40, 200, 60));
    let blue_layer = ColorImage::filled([40, 40], Color32::from_rgb(40, 90, 230));

    // Paste 3 overlapping layers at (20, 20)
    canvas.paste_subimage(&red_layer, Some(Pos2::new(20.0, 20.0)));
    let id_red = canvas.raster.pasted_layers[0].id;
    canvas.paste_subimage(&green_layer, Some(Pos2::new(25.0, 25.0)));
    let id_green = canvas.raster.pasted_layers[1].id;
    canvas.paste_subimage(&blue_layer, Some(Pos2::new(30.0, 30.0)));
    let id_blue = canvas.raster.pasted_layers[2].id;

    assert_eq!(
        canvas.raster.pasted_layers.iter().map(|l| l.id).collect::<Vec<_>>(),
        vec![id_red, id_green, id_blue]
    );
    // At overlap point (35, 35), topmost layer is blue
    assert_eq!(canvas.effective_pixel_at(35, 35), Some(Color32::from_rgb(40, 90, 230)));

    // Move to Back (Ctrl+Shift+[) on selected blue layer -> [blue, red, green]
    assert!(canvas.apply_topbar_command(&TopBarCommand::SendToBack, viewport));
    assert_eq!(
        canvas.raster.pasted_layers.iter().map(|l| l.id).collect::<Vec<_>>(),
        vec![id_blue, id_red, id_green]
    );
    assert_eq!(canvas.effective_pixel_at(35, 35), Some(Color32::from_rgb(40, 200, 60)));

    // Move Forward (Ctrl+]) on selected blue layer -> [red, blue, green]
    assert!(canvas.apply_topbar_command(&TopBarCommand::BringForward, viewport));
    assert_eq!(
        canvas.raster.pasted_layers.iter().map(|l| l.id).collect::<Vec<_>>(),
        vec![id_red, id_blue, id_green]
    );

    // Move to Front (Ctrl+Shift+]) on selected blue layer -> [red, green, blue]
    assert!(canvas.apply_topbar_command(&TopBarCommand::BringToFront, viewport));
    assert_eq!(
        canvas.raster.pasted_layers.iter().map(|l| l.id).collect::<Vec<_>>(),
        vec![id_red, id_green, id_blue]
    );
    assert_eq!(canvas.effective_pixel_at(35, 35), Some(Color32::from_rgb(40, 90, 230)));

    // Move Backward (Ctrl+[) on selected blue layer -> [red, blue, green]
    assert!(canvas.apply_topbar_command(&TopBarCommand::SendBackward, viewport));
    assert_eq!(
        canvas.raster.pasted_layers.iter().map(|l| l.id).collect::<Vec<_>>(),
        vec![id_red, id_blue, id_green]
    );
    assert_eq!(canvas.effective_pixel_at(35, 35), Some(Color32::from_rgb(40, 200, 60)));

    // Undo SendBackward -> [red, green, blue]
    assert!(canvas.undo());
    assert_eq!(
        canvas.raster.pasted_layers.iter().map(|l| l.id).collect::<Vec<_>>(),
        vec![id_red, id_green, id_blue]
    );
    // Redo SendBackward -> [red, blue, green]
    assert!(canvas.redo());
    assert_eq!(
        canvas.raster.pasted_layers.iter().map(|l| l.id).collect::<Vec<_>>(),
        vec![id_red, id_blue, id_green]
    );

    // Click and drag topmost green layer at (35, 35) in document coords via Select tool
    let start_screen = canvas.viewport.doc_to_screen(Pos2::new(35.0, 35.0), viewport);
    let end_screen = canvas.viewport.doc_to_screen(Pos2::new(85.0, 75.0), viewport);
    assert!(canvas.begin_pointer_interaction(
        start_screen,
        viewport,
        CanvasTool::Select,
        false,
        false
    ));
    assert_eq!(canvas.raster.selected_pasted_layer_id, Some(id_green));
    assert!(canvas.update_pointer_interaction(end_screen, viewport));
    assert_eq!(canvas.end_pointer_interaction(end_screen, viewport), Some(id_green));
    let green_rect = canvas.raster.pasted_layers.iter().find(|l| l.id == id_green).unwrap().rect;
    assert_eq!(green_rect.min, Pos2::new(75.0, 65.0));

    // Undo drag -> restores green layer to (25, 25); Redo drag -> moves back to (75, 65)
    assert!(canvas.undo());
    assert_eq!(
        canvas.raster.pasted_layers.iter().find(|l| l.id == id_green).unwrap().rect.min,
        Pos2::new(25.0, 25.0)
    );
    assert!(canvas.redo());
    assert_eq!(
        canvas.raster.pasted_layers.iter().find(|l| l.id == id_green).unwrap().rect.min,
        Pos2::new(75.0, 65.0)
    );
}

#[test]
fn fix004_cut_selected_pasted_image_layer_is_reversible_via_undo_and_redo() {
    let mut canvas = CanvasState::new(vec2(120.0, 90.0));
    canvas.ensure_document_resolution_image();

    let mut layer_pixels = Vec::with_capacity(24 * 16);
    for i in 0..(24 * 16) {
        layer_pixels.push(Color32::from_rgb(((i * 17) & 0xFF) as u8, ((i * 43) & 0xFF) as u8, 210));
    }
    let layer_img =
        ColorImage { size: [24, 16], source_size: vec2(24.0, 16.0), pixels: layer_pixels };

    let layer_id = canvas.add_pasted_image_layer(&layer_img, Some(Pos2::new(18.0, 22.0)));
    assert_eq!(canvas.raster.selected_pasted_layer_id, Some(layer_id));
    assert!(canvas.has_cuttable_selection());
    assert_eq!(canvas.raster.pasted_layers.len(), 1);

    // Move the pasted layer and verify translation
    assert!(canvas.translate_pasted_image_layer(layer_id, vec2(10.0, 5.0)));
    assert_eq!(canvas.raster.pasted_layers[0].rect.min, Pos2::new(28.0, 27.0));

    // Cut the selected movable pasted image layer
    let cut_img = canvas
        .cut_selected_region()
        .expect("cut_selected_region must cut selected movable pasted image layer");
    assert_eq!(cut_img.size, [24, 16]);
    assert_eq!(cut_img.pixels, layer_img.pixels);
    assert!(canvas.raster.pasted_layers.is_empty());
    assert!(canvas.raster.selected_pasted_layer_id.is_none());
    assert!(!canvas.has_cuttable_selection());

    // Undo Cut -> restores movable pasted image layer and selection
    assert!(canvas.undo());
    assert_eq!(canvas.raster.pasted_layers.len(), 1);
    assert_eq!(canvas.raster.selected_pasted_layer_id, Some(layer_id));
    assert_eq!(canvas.raster.pasted_layers[0].image.pixels, layer_img.pixels);
    assert_eq!(canvas.raster.pasted_layers[0].rect.min, Pos2::new(28.0, 27.0));

    // Redo Cut -> removes movable pasted image layer again
    assert!(canvas.redo());
    assert!(canvas.raster.pasted_layers.is_empty());
    assert!(canvas.raster.selected_pasted_layer_id.is_none());
}

#[test]
fn tweak005_redaction_renders_clean_mask_without_outer_border_or_badge_and_shows_handles_when_selected_or_hovered()
 {
    let ctx = egui::Context::default();
    let palette = SoulSnipPalette::default();
    let mut canvas = CanvasState::new(vec2(160.0, 120.0));
    canvas.ensure_document_resolution_image();

    let viewport_rect = Rect::from_min_size(Pos2::ZERO, vec2(160.0, 120.0));
    let blackout_id = canvas.add_redaction_with_mode(
        Pos2::new(20.0, 20.0),
        Pos2::new(80.0, 60.0),
        RedactionMode::Blackout,
        12,
    );
    let pixelate_id = canvas.add_redaction_with_mode(
        Pos2::new(90.0, 30.0),
        Pos2::new(140.0, 90.0),
        RedactionMode::Pixelate,
        10,
    );

    let blackout_item =
        canvas.scene.annotations.iter().find(|a| a.id == blackout_id).unwrap().clone();
    let pixelate_item =
        canvas.scene.annotations.iter().find(|a| a.id == pixelate_id).unwrap().clone();

    let inspect_shapes =
        |item: &AnnotationItem, is_selected: bool, is_hovered: bool| -> Vec<Shape> {
            let layer = egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::new(("tweak005_inspect", item.id, is_selected, is_hovered)),
            );
            let mut out = ctx.run_ui(
                egui::RawInput { screen_rect: Some(viewport_rect), ..Default::default() },
                |_ui| {
                    let painter = ctx.layer_painter(layer);
                    render_annotation_item(
                        &painter,
                        item,
                        &canvas.raster.image_data,
                        &canvas.viewport,
                        viewport_rect,
                        is_selected,
                        is_hovered,
                        &palette,
                    );
                },
            );
            out.shapes.drain(..).map(|cs| cs.shape).collect()
        };

    let shapes_unselected_b = inspect_shapes(&blackout_item, false, false);
    assert_eq!(
        shapes_unselected_b.len(),
        1,
        "Unselected Blackout redaction must emit strictly 1 shape (the filled mask rect)"
    );
    for s in &shapes_unselected_b {
        match s {
            Shape::Rect(r) => {
                assert_eq!(
                    r.stroke.width, 0.0,
                    "Unselected Blackout redaction must have zero outer stroke width"
                );
                assert_eq!(r.fill, Color32::BLACK);
            }
            other => panic!("Unexpected shape in unselected Blackout redaction: {other:?}"),
        }
    }

    let shapes_unselected_p = inspect_shapes(&pixelate_item, false, false);
    assert!(
        !shapes_unselected_p.is_empty(),
        "Unselected Pixelate redaction must emit filled mosaic cell shapes"
    );
    for s in &shapes_unselected_p {
        match s {
            Shape::Rect(r) => {
                assert_eq!(
                    r.stroke.width, 0.0,
                    "Unselected Pixelate redaction cells must have zero outer stroke width"
                );
            }
            other => panic!("Unexpected shape in unselected Pixelate redaction: {other:?}"),
        }
    }

    let shapes_selected_b = inspect_shapes(&blackout_item, true, false);
    let stroked_handles_sel: Vec<_> = shapes_selected_b
        .iter()
        .filter_map(|s| match s {
            Shape::Rect(r) if r.stroke.width > 0.0 => Some(r),
            _ => None,
        })
        .collect();
    assert_eq!(
        stroked_handles_sel.len(),
        8,
        "Selected Redaction must render its 8 resize handles without an outer bounding border"
    );
    for h in &stroked_handles_sel {
        assert!(
            (h.rect.width() - REDACTION_HANDLE_HALF_SIZE * 2.0).abs() < 1e-3,
            "Stroked rect on selected Redaction must be a resize handle, not an outer border"
        );
    }

    let shapes_hovered_p = inspect_shapes(&pixelate_item, false, true);
    let stroked_handles_hov: Vec<_> = shapes_hovered_p
        .iter()
        .filter_map(|s| match s {
            Shape::Rect(r) if r.stroke.width > 0.0 => Some(r),
            _ => None,
        })
        .collect();
    assert_eq!(
        stroked_handles_hov.len(),
        8,
        "Hovered Redaction must render its 8 resize handles without an outer bounding border"
    );
}

#[test]
fn feat003_shift_add_pointer_creation_and_shift_click_grouping_with_atomic_undo_redo() {
    let mut canvas = CanvasState::new(vec2(600.0, 400.0));
    canvas.ensure_document_resolution_image();
    let viewport_rect = Rect::from_min_size(Pos2::ZERO, vec2(600.0, 400.0));

    // 1. Draw an initial Rectangle (normal drag without Shift)
    assert!(canvas.begin_pointer_interaction_with_modifiers(
        Pos2::new(50.0, 50.0),
        viewport_rect,
        CanvasTool::Rectangle,
        false,
        false,
        false,
    ));
    assert!(canvas.update_pointer_interaction(Pos2::new(200.0, 160.0), viewport_rect));
    let rect_id = canvas
        .end_pointer_interaction_with_modifiers(Pos2::new(200.0, 160.0), viewport_rect, false)
        .expect("Rectangle drag should commit");
    assert_eq!(canvas.scene.annotations.len(), 1);
    assert_eq!(canvas.scene.selected_id, Some(rect_id));
    assert_eq!(canvas.scene.annotations[0].group_id, None);
    canvas.update_annotation_comment(rect_id, "Anchor rectangle comment");

    // 2. While rect_id is selected, use Arrow tool and Shift-drag starting INSIDE rect_id.
    // Because Shift is held with a creation tool, it must NOT hijack into MovingAnnotation;
    // it must draw a new Arrow and automatically group it with rect_id!
    assert!(canvas.begin_pointer_interaction_with_modifiers(
        Pos2::new(100.0, 100.0),
        viewport_rect,
        CanvasTool::Arrow,
        false,
        true,
        false,
    ));
    assert!(
        matches!(canvas.drag_mode, Some(CanvasDragMode::CreatingArrow { .. })),
        "Shift-dragging with Arrow tool over a selected annotation must start CreatingArrow, not MovingAnnotation"
    );
    assert_eq!(canvas.scene.pending_shift_group_target_id, Some(rect_id));
    assert!(canvas.update_pointer_interaction(Pos2::new(280.0, 180.0), viewport_rect));
    let arrow_id = canvas
        .end_pointer_interaction_with_modifiers(Pos2::new(280.0, 180.0), viewport_rect, false)
        .expect("Arrow drag should commit");

    assert_eq!(canvas.scene.annotations.len(), 2);
    assert_eq!(canvas.scene.annotations[0].group_id, Some(rect_id));
    assert_eq!(canvas.scene.annotations[1].group_id, Some(rect_id));
    assert_eq!(canvas.scene.annotations[1].comment, "Anchor rectangle comment [#2]");
    assert!(canvas.scene.is_annotation_selected(rect_id));
    assert!(canvas.scene.is_annotation_selected(arrow_id));

    // 3. Test Shift-releasing even when Shift was pressed mid-drag (end_pointer_interaction_with_modifiers(..., true))
    assert!(canvas.begin_pointer_interaction_with_modifiers(
        Pos2::new(310.0, 60.0),
        viewport_rect,
        CanvasTool::Ellipse,
        false,
        false,
        false,
    ));
    assert!(canvas.update_pointer_interaction(Pos2::new(420.0, 150.0), viewport_rect));
    let ellipse_id = canvas
        .end_pointer_interaction_with_modifiers(Pos2::new(420.0, 150.0), viewport_rect, true)
        .expect("Ellipse drag should commit");
    assert_eq!(canvas.scene.annotations.len(), 3);
    assert_eq!(canvas.scene.annotations[2].group_id, Some(rect_id));
    assert_eq!(canvas.scene.annotations[2].comment, "Anchor rectangle comment [#2]");
    assert_eq!(canvas.scene.group_members(rect_id), vec![rect_id, arrow_id, ellipse_id]);

    // 4. Single-click PointOfInterest with Shift held joins the active group
    assert!(canvas.begin_pointer_interaction_with_modifiers(
        Pos2::new(460.0, 120.0),
        viewport_rect,
        CanvasTool::PointOfInterest,
        false,
        true,
        false,
    ));
    let poi_id = canvas
        .end_pointer_interaction_with_modifiers(Pos2::new(460.0, 120.0), viewport_rect, true)
        .expect("PointOfInterest click should commit");
    assert_eq!(canvas.scene.annotations.len(), 4);
    assert_eq!(canvas.scene.annotations[3].group_id, Some(rect_id));
    assert_eq!(canvas.scene.group_members(rect_id), vec![rect_id, arrow_id, ellipse_id, poi_id]);

    // 5. Undo the Shift-added PointOfInterest and Ellipse, then Undo the Shift-added Arrow:
    // when only rect_id remains, its group_id must normalize back to None!
    assert!(canvas.undo()); // removes poi_id
    assert_eq!(canvas.scene.annotations.len(), 3);
    assert!(canvas.undo()); // removes ellipse_id
    assert_eq!(canvas.scene.annotations.len(), 2);
    assert_eq!(canvas.scene.annotations[0].group_id, Some(rect_id));
    assert!(canvas.undo()); // removes arrow_id -> rect_id is now alone
    assert_eq!(canvas.scene.annotations.len(), 1);
    assert_eq!(
        canvas.scene.annotations[0].group_id, None,
        "Undoing the second member of a 2-item group must normalize the anchor back to group_id = None"
    );

    // 6. Redo restores arrow_id AND re-establishes group_id = Some(rect_id) on both items in one step
    assert!(canvas.redo());
    assert_eq!(canvas.scene.annotations.len(), 2);
    assert_eq!(canvas.scene.annotations[0].group_id, Some(rect_id));
    assert_eq!(canvas.scene.annotations[1].group_id, Some(rect_id));

    // 7. Create an ungrouped Line without Shift, then Shift+click it with Select tool to add to group
    let line_id = canvas.add_line(Pos2::new(80.0, 260.0), Pos2::new(240.0, 300.0));
    assert_eq!(canvas.scene.annotations.iter().find(|a| a.id == line_id).unwrap().group_id, None);
    canvas.select_annotation(rect_id, false);
    assert!(canvas.scene.is_annotation_selected(rect_id));
    assert!(canvas.scene.is_annotation_selected(arrow_id));

    assert!(canvas.begin_pointer_interaction_with_modifiers(
        Pos2::new(160.0, 280.0),
        viewport_rect,
        CanvasTool::Select,
        false,
        true,
        false,
    ));
    let _ =
        canvas.end_pointer_interaction_with_modifiers(Pos2::new(160.0, 280.0), viewport_rect, true);
    assert_eq!(
        canvas.scene.annotations.iter().find(|a| a.id == line_id).unwrap().group_id,
        Some(rect_id),
        "Shift+clicking an existing canvas component must add it into the active group"
    );
    assert_eq!(canvas.scene.group_members(rect_id), vec![rect_id, arrow_id, line_id]);
}

#[test]
fn feat004_drag_group_merge_cards_and_pill_drag_out_ungroup_with_undo_redo() {
    let mut canvas = CanvasState::new(egui::Vec2::new(800.0, 600.0));
    canvas.ensure_document_resolution_image();
    let initial_ptr = canvas.raster.bitmap_pixel_ptr();

    let id1 = canvas.add_rectangle(Pos2::new(30.0, 40.0), Pos2::new(140.0, 120.0));
    let id2 = canvas.add_arrow(Pos2::new(170.0, 60.0), Pos2::new(290.0, 150.0));
    let id3 = canvas.add_point_of_interest(Pos2::new(350.0, 180.0));
    let red_id = canvas.add_redaction_with_mode(
        Pos2::new(420.0, 80.0),
        Pos2::new(520.0, 160.0),
        RedactionMode::Pixelate,
        12,
    );

    canvas.update_annotation_comment(id1, "Target card note (#1)");
    canvas.update_annotation_comment(id2, "Dragged card note (#2)");
    canvas.update_annotation_comment(id3, "Third card note ([P1])");

    // Negative oracle: Redaction masks and self-merges must be rejected
    assert_eq!(canvas.merge_comment_cards(id1, id1), None);
    assert_eq!(canvas.merge_comment_cards(red_id, id1), None);
    assert_eq!(canvas.merge_comment_cards(id1, red_id), None);
    assert!(!canvas.ungroup_component(id1));
    assert!(!canvas.ungroup_component(red_id));

    // 1. Drag-merge card #2 onto card #1: target (#1) comment comes first, followed by source (#2) comment
    let merged_gid = canvas
        .merge_comment_cards(id2, id1)
        .expect("merge_comment_cards should succeed for two distinct review cards");
    assert_eq!(merged_gid, id1);
    assert!(canvas.scene.are_in_same_group(id1, id2));
    assert!(!canvas.scene.are_in_same_group(id1, id3));
    assert_eq!(canvas.scene.group_members(id1), vec![id1, id2]);
    assert_eq!(
        canvas.scene.annotations[0].comment,
        "Target card note (#1)\nDragged card note (#2)"
    );
    assert_eq!(canvas.scene.annotations[1].comment, canvas.scene.annotations[0].comment);

    // 2. Drag-merge card [P1] (id3) onto the grouped card (#1 + #2)
    let merged_gid_3 = canvas
        .merge_comment_cards(id3, id1)
        .expect("merge_comment_cards should merge id3 into the existing (#1 + #2) group");
    assert_eq!(merged_gid_3, id1);
    assert_eq!(canvas.scene.group_members(id1), vec![id1, id2, id3]);
    assert_eq!(
        canvas.scene.annotations[2].comment,
        "Target card note (#1)\nDragged card note (#2)\nThird card note ([P1])"
    );

    // 3. Component pill drag-out: extract middle component #2 (id2) from 3-member group [id1, id2, id3]
    assert!(canvas.extract_component_to_standalone(id2));
    assert_eq!(
        canvas.scene.annotations.iter().find(|a| a.id == id2).unwrap().group_id,
        None,
        "Dragged-out component pill #2 must become a standalone card (group_id = None)"
    );
    assert_eq!(
        canvas.scene.group_members(id1),
        vec![id1, id3],
        "Remaining 2 members [id1, id3] must stay grouped"
    );
    assert_eq!(canvas.scene.selected_id, Some(id2));

    // 4. Component pill drag-out on 2-member group [id1, id3]: extracting id3 must normalize id1 to group_id = None
    assert!(canvas.ungroup_component(id3));
    assert_eq!(canvas.scene.annotations.iter().find(|a| a.id == id3).unwrap().group_id, None);
    assert_eq!(
        canvas.scene.annotations.iter().find(|a| a.id == id1).unwrap().group_id,
        None,
        "When a 2-member group loses 1 member via pill drag-out, the single survivor must normalize to group_id = None"
    );

    // 5. Undo both component pill drag-outs and both card drag-merges atomically
    assert!(canvas.undo()); // undo ungroup_component(id3) -> [id1, id3] grouped again
    assert_eq!(canvas.scene.group_members(id1), vec![id1, id3]);

    assert!(canvas.undo()); // undo extract_component_to_standalone(id2) -> [id1, id2, id3] grouped again
    assert_eq!(canvas.scene.group_members(id1), vec![id1, id2, id3]);

    assert!(canvas.undo()); // undo merge_comment_cards(id3, id1) -> [id1, id2] grouped, id3 standalone
    assert_eq!(canvas.scene.group_members(id1), vec![id1, id2]);
    assert_eq!(canvas.scene.annotations.iter().find(|a| a.id == id3).unwrap().group_id, None);
    assert_eq!(
        canvas.scene.annotations.iter().find(|a| a.id == id3).unwrap().comment,
        "Third card note ([P1])"
    );

    assert!(canvas.undo()); // undo merge_comment_cards(id2, id1) -> all 3 standalone with original comments
    assert_eq!(canvas.scene.annotations[0].group_id, None);
    assert_eq!(canvas.scene.annotations[1].group_id, None);
    assert_eq!(canvas.scene.annotations[0].comment, "Target card note (#1)");
    assert_eq!(canvas.scene.annotations[1].comment, "Dragged card note (#2)");

    // 6. Redo all 4 steps and verify bitmap pointer never changed
    assert!(canvas.redo());
    assert!(canvas.redo());
    assert!(canvas.redo());
    assert!(canvas.redo());
    assert_eq!(canvas.scene.annotations[0].group_id, None);
    assert_eq!(canvas.scene.annotations[1].group_id, None);
    assert_eq!(canvas.scene.annotations[2].group_id, None);
    assert_eq!(canvas.raster.bitmap_pixel_ptr(), initial_ptr);
}

#[test]
fn feat004_drag_group_move_component_pill_between_cards_and_reanchor_group_id() {
    let mut canvas = CanvasState::new(egui::Vec2::new(800.0, 600.0));
    let id1 = canvas.add_rectangle(Pos2::new(20.0, 20.0), Pos2::new(100.0, 90.0));
    let id2 = canvas.add_arrow(Pos2::new(120.0, 40.0), Pos2::new(220.0, 110.0));
    let id3 = canvas.add_point_of_interest(Pos2::new(260.0, 80.0));
    let id4 = canvas.add_step_sequence(Pos2::new(340.0, 120.0));

    canvas.update_annotation_comment(id1, "Group A shared note");
    canvas.update_annotation_comment(id4, "Card 4 target note");

    // Group [id1, id2, id3] into Group A (canonical anchor = id1)
    assert_eq!(canvas.group_annotations(&[id1, id2, id3]), Some(id1));
    assert_eq!(canvas.scene.group_members(id1), vec![id1, id2, id3]);

    // Extract the anchor component pill `id1` itself into standalone:
    // remaining members [id2, id3] must re-anchor their group_id to Some(id2)!
    assert!(canvas.ungroup_component(id1));
    assert_eq!(canvas.scene.annotations.iter().find(|a| a.id == id1).unwrap().group_id, None);
    assert_eq!(canvas.scene.group_members(id1), vec![id1]);
    assert_eq!(
        canvas.scene.annotations.iter().find(|a| a.id == id2).unwrap().group_id,
        Some(id2),
        "Remaining members [id2, id3] must re-anchor group_id to Some(id2) when anchor id1 is dragged out"
    );
    assert_eq!(canvas.scene.group_members(id2), vec![id2, id3]);

    // Now move component pill `id2` from group [id2, id3] onto standalone card `id4`:
    // - `id3` is now alone in the source group, so `id3.group_id` must normalize to None!
    // - `[id2, id4]` form a group with `Card 4 target note`!
    let new_target_gid = canvas
        .move_component_to_group(id2, id4)
        .expect("move_component_to_group should move id2 into id4's group");
    assert_eq!(new_target_gid, id2);
    assert_eq!(canvas.scene.group_members(id4), vec![id2, id4]);
    assert_eq!(
        canvas.scene.annotations.iter().find(|a| a.id == id3).unwrap().group_id,
        None,
        "Single remaining member id3 in source group must normalize to group_id = None"
    );
    assert_eq!(
        canvas.scene.annotations.iter().find(|a| a.id == id2).unwrap().comment,
        "Card 4 target note"
    );

    // Undo restores [id2, id3] group and standalone id4 in a single step
    assert!(canvas.undo());
    assert_eq!(canvas.scene.group_members(id2), vec![id2, id3]);
    assert_eq!(canvas.scene.annotations.iter().find(|a| a.id == id4).unwrap().group_id, None);
}

#[test]
fn fix005_resize_handle_interactive_drag_and_undo_redo_for_box_and_segment_components() {
    let viewport = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
    let mut canvas = CanvasState::new(vec2(800.0, 600.0));
    canvas.ensure_document_resolution_image();
    let initial_ptr = canvas.raster.bitmap_pixel_ptr();

    // 1. Rectangle: create [40..140, 50..130], drag BottomRight handle (140, 130) -> (210, 185)
    let rect_id = canvas.add_rectangle(Pos2::new(40.0, 50.0), Pos2::new(140.0, 130.0));
    assert_eq!(canvas.scene.selected_id, Some(rect_id));
    assert!(canvas.begin_pointer_interaction(
        Pos2::new(140.0, 130.0),
        viewport,
        CanvasTool::Select,
        false,
        false,
    ));
    assert!(matches!(
        canvas.drag_mode,
        Some(CanvasDragMode::ResizingRedaction {
            id,
            handle: RedactionResizeHandle::BottomRight,
            ..
        }) if id == rect_id
    ));
    assert!(canvas.update_pointer_interaction(Pos2::new(210.0, 185.0), viewport));
    assert_eq!(canvas.end_pointer_interaction(Pos2::new(210.0, 185.0), viewport), Some(rect_id));
    if let AnnotationKind::Rectangle { rect } =
        canvas.scene.annotations.iter().find(|a| a.id == rect_id).unwrap().kind
    {
        assert_eq!(rect, Rect::from_min_max(Pos2::new(40.0, 50.0), Pos2::new(210.0, 185.0)));
    } else {
        panic!("Expected Rectangle");
    }
    assert!(canvas.undo());
    if let AnnotationKind::Rectangle { rect } =
        canvas.scene.annotations.iter().find(|a| a.id == rect_id).unwrap().kind
    {
        assert_eq!(rect, Rect::from_min_max(Pos2::new(40.0, 50.0), Pos2::new(140.0, 130.0)));
    }
    assert!(canvas.redo());

    // 2. Ellipse: create [240..340, 60..140], drag Right edge handle (340, 100) -> (400, 100)
    let ellipse_id = canvas.add_ellipse(Pos2::new(240.0, 60.0), Pos2::new(340.0, 140.0));
    assert!(canvas.begin_pointer_interaction(
        Pos2::new(340.0, 100.0),
        viewport,
        CanvasTool::Select,
        false,
        false,
    ));
    assert!(canvas.update_pointer_interaction(Pos2::new(400.0, 100.0), viewport));
    assert_eq!(canvas.end_pointer_interaction(Pos2::new(400.0, 100.0), viewport), Some(ellipse_id));
    if let AnnotationKind::Ellipse { rect } =
        canvas.scene.annotations.iter().find(|a| a.id == ellipse_id).unwrap().kind
    {
        assert_eq!(rect, Rect::from_min_max(Pos2::new(240.0, 60.0), Pos2::new(400.0, 140.0)));
    } else {
        panic!("Expected Ellipse");
    }
    assert!(canvas.undo());
    assert!(canvas.redo());

    // 3. TextCallout: create at (440, 60), drag BottomRight handle to expand callout box
    let callout_id = canvas.add_text_callout(Pos2::new(440.0, 60.0), "Resizable callout", None);
    let initial_callout_rect =
        match canvas.scene.annotations.iter().find(|a| a.id == callout_id).unwrap().kind {
            AnnotationKind::TextCallout { rect, .. } => rect,
            _ => panic!("Expected TextCallout"),
        };
    let br_pos = initial_callout_rect.right_bottom();
    let target_br = br_pos + vec2(60.0, 45.0);
    assert!(canvas.begin_pointer_interaction(br_pos, viewport, CanvasTool::Select, false, false,));
    assert!(canvas.update_pointer_interaction(target_br, viewport));
    assert_eq!(canvas.end_pointer_interaction(target_br, viewport), Some(callout_id));
    if let AnnotationKind::TextCallout { rect, .. } =
        canvas.scene.annotations.iter().find(|a| a.id == callout_id).unwrap().kind
    {
        assert_eq!(rect, Rect::from_min_max(initial_callout_rect.min, target_br));
    }

    // 4. Line & Arrow: reshape via endpoint and bounding-box handles + mid-drag cancel + Undo/Redo
    let line_id = canvas.add_line(Pos2::new(60.0, 260.0), Pos2::new(180.0, 320.0));
    assert!(canvas.begin_pointer_interaction(
        Pos2::new(180.0, 320.0),
        viewport,
        CanvasTool::Select,
        false,
        false,
    ));
    assert!(matches!(
        canvas.drag_mode,
        Some(CanvasDragMode::ResizingSegment { id, .. }) if id == line_id
    ));
    assert!(canvas.update_pointer_interaction(Pos2::new(250.0, 370.0), viewport));
    assert_eq!(canvas.end_pointer_interaction(Pos2::new(250.0, 370.0), viewport), Some(line_id));
    if let AnnotationKind::Line { start, end } =
        canvas.scene.annotations.iter().find(|a| a.id == line_id).unwrap().kind
    {
        assert_eq!(start, Pos2::new(60.0, 260.0));
        assert_eq!(end, Pos2::new(250.0, 370.0));
    } else {
        panic!("Expected Line");
    }

    // Arrow reshape + mid-drag cancel rollback + Undo/Redo
    let arrow_id = canvas.add_arrow(Pos2::new(300.0, 260.0), Pos2::new(420.0, 340.0));
    // Mid-drag cancel on start endpoint (300, 260) -> (260, 220) restores (300, 260)
    assert!(canvas.begin_pointer_interaction(
        Pos2::new(300.0, 260.0),
        viewport,
        CanvasTool::Select,
        false,
        false,
    ));
    assert!(canvas.update_pointer_interaction(Pos2::new(260.0, 220.0), viewport));
    canvas.cancel_active_drag();
    if let AnnotationKind::Arrow { start, end } =
        canvas.scene.annotations.iter().find(|a| a.id == arrow_id).unwrap().kind
    {
        assert_eq!(start, Pos2::new(300.0, 260.0));
        assert_eq!(end, Pos2::new(420.0, 340.0));
    }

    // Commit Arrow end handle drag (420, 340) -> (510, 410), then Undo and Redo
    assert!(canvas.begin_pointer_interaction(
        Pos2::new(420.0, 340.0),
        viewport,
        CanvasTool::Select,
        false,
        false,
    ));
    assert!(canvas.update_pointer_interaction(Pos2::new(510.0, 410.0), viewport));
    assert_eq!(canvas.end_pointer_interaction(Pos2::new(510.0, 410.0), viewport), Some(arrow_id));
    assert!(canvas.undo());
    if let AnnotationKind::Arrow { start, end } =
        canvas.scene.annotations.iter().find(|a| a.id == arrow_id).unwrap().kind
    {
        assert_eq!(start, Pos2::new(300.0, 260.0));
        assert_eq!(end, Pos2::new(420.0, 340.0));
    }
    assert!(canvas.redo());
    if let AnnotationKind::Arrow { start, end } =
        canvas.scene.annotations.iter().find(|a| a.id == arrow_id).unwrap().kind
    {
        assert_eq!(start, Pos2::new(300.0, 260.0));
        assert_eq!(end, Pos2::new(510.0, 410.0));
    }
    assert_eq!(canvas.raster.bitmap_pixel_ptr(), initial_ptr);
}

#[test]
fn fix005_resize_handle_interactive_scale_drag_and_undo_redo_for_point_and_badge_components() {
    let viewport = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
    let mut canvas = CanvasState::new(vec2(800.0, 600.0));
    canvas.ensure_document_resolution_image();

    // 1. PointOfInterest at (150, 150)
    let poi_id = canvas.add_point_of_interest(Pos2::new(150.0, 150.0));
    let poi_initial_bounds = annotation_screen_bounds(
        canvas.scene.annotations.iter().find(|a| a.id == poi_id).unwrap(),
        &canvas.viewport,
        viewport,
    );
    let poi_handle_pos = poi_initial_bounds.right_bottom();
    let poi_drag_target = poi_handle_pos + vec2(30.0, 30.0);

    assert!(canvas.begin_pointer_interaction(
        poi_handle_pos,
        viewport,
        CanvasTool::Select,
        false,
        false,
    ));
    assert!(matches!(
        canvas.drag_mode,
        Some(CanvasDragMode::ScalingAnnotation { id, .. }) if id == poi_id
    ));
    assert!(canvas.update_pointer_interaction(poi_drag_target, viewport));
    assert_eq!(canvas.end_pointer_interaction(poi_drag_target, viewport), Some(poi_id));
    let poi_scaled_item = canvas.scene.annotations.iter().find(|a| a.id == poi_id).unwrap();
    assert!(
        poi_scaled_item.scale > 1.25,
        "Dragging PointOfInterest scale handle outward must increase item.scale, got {}",
        poi_scaled_item.scale
    );
    let poi_scaled_bounds = annotation_screen_bounds(poi_scaled_item, &canvas.viewport, viewport);
    assert!(
        poi_scaled_bounds.width() > poi_initial_bounds.width(),
        "Scaled PointOfInterest screen bounds must expand proportionally"
    );
    assert!(canvas.undo());
    assert!(
        (canvas.scene.annotations.iter().find(|a| a.id == poi_id).unwrap().scale - 1.0).abs()
            < 1e-4
    );
    assert!(canvas.redo());
    assert!(canvas.scene.annotations.iter().find(|a| a.id == poi_id).unwrap().scale > 1.25);

    // 2. StepSequence at (350, 150)
    let step_id = canvas.add_step_sequence(Pos2::new(350.0, 150.0));
    let step_bounds = annotation_screen_bounds(
        canvas.scene.annotations.iter().find(|a| a.id == step_id).unwrap(),
        &canvas.viewport,
        viewport,
    );
    let step_handle = step_bounds.right_top();
    assert!(canvas.begin_pointer_interaction(
        step_handle,
        viewport,
        CanvasTool::Select,
        false,
        false,
    ));
    assert!(canvas.update_pointer_interaction(step_handle + vec2(25.0, -25.0), viewport));
    assert_eq!(
        canvas.end_pointer_interaction(step_handle + vec2(25.0, -25.0), viewport),
        Some(step_id)
    );
    assert!(canvas.scene.annotations.iter().find(|a| a.id == step_id).unwrap().scale > 1.3);
    assert!(canvas.undo());
    assert!(
        (canvas.scene.annotations.iter().find(|a| a.id == step_id).unwrap().scale - 1.0).abs()
            < 1e-4
    );

    // 3. StatusStamp at (550, 150) with mid-drag cancel + scale commit
    let stamp_id = canvas.add_status_stamp(Pos2::new(550.0, 150.0), StatusStampKind::Checkmark);
    let stamp_bounds = annotation_screen_bounds(
        canvas.scene.annotations.iter().find(|a| a.id == stamp_id).unwrap(),
        &canvas.viewport,
        viewport,
    );
    let stamp_handle = stamp_bounds.left_bottom();
    assert!(canvas.begin_pointer_interaction(
        stamp_handle,
        viewport,
        CanvasTool::Select,
        false,
        false,
    ));
    assert!(canvas.update_pointer_interaction(stamp_handle + vec2(-30.0, 30.0), viewport));
    canvas.cancel_active_drag();
    assert!(
        (canvas.scene.annotations.iter().find(|a| a.id == stamp_id).unwrap().scale - 1.0).abs()
            < 1e-4,
        "Mid-drag cancel on StatusStamp scale handle must restore initial scale"
    );

    assert!(canvas.begin_pointer_interaction(
        stamp_handle,
        viewport,
        CanvasTool::Select,
        false,
        false,
    ));
    assert!(canvas.update_pointer_interaction(stamp_handle + vec2(-30.0, 30.0), viewport));
    assert_eq!(
        canvas.end_pointer_interaction(stamp_handle + vec2(-30.0, 30.0), viewport),
        Some(stamp_id)
    );
    assert!(canvas.scene.annotations.iter().find(|a| a.id == stamp_id).unwrap().scale > 1.25);
}

#[test]
fn fix005_resize_handle_interactive_drag_scaled_compositing_and_undo_redo_for_pasted_image_layer() {
    let viewport = Rect::from_min_size(Pos2::ZERO, vec2(400.0, 300.0));
    let mut canvas = CanvasState::new(vec2(400.0, 300.0));
    canvas.ensure_document_resolution_image();

    let patch_color = Color32::from_rgb(240, 70, 50);
    let subimage = ColorImage::filled([30, 20], patch_color);
    let initial_rect = canvas.paste_subimage(&subimage, Some(Pos2::new(40.0, 50.0)));
    assert_eq!(initial_rect, Rect::from_min_size(Pos2::new(40.0, 50.0), vec2(30.0, 20.0)));
    let layer_id = canvas.raster.selected_pasted_layer_id.expect("Pasted layer must be selected");

    let raw_bg_at_90_95 = canvas.raster.raw_pixel_at(90, 95).unwrap();
    // Initially (40..70, 50..70) is covered, and (90, 95) is background
    assert_eq!(canvas.effective_pixel_at(55, 60), Some(patch_color));
    assert_eq!(canvas.effective_pixel_at(90, 95), Some(raw_bg_at_90_95));

    // 1. Mid-drag cancel on BottomRight handle (70, 70) -> (120, 110) restores initial_rect
    assert!(canvas.begin_pointer_interaction(
        Pos2::new(70.0, 70.0),
        viewport,
        CanvasTool::Select,
        false,
        false,
    ));
    assert!(matches!(
        canvas.drag_mode,
        Some(CanvasDragMode::ResizingPastedImageLayer {
            id,
            handle: RedactionResizeHandle::BottomRight,
            ..
        }) if id == layer_id
    ));
    assert!(canvas.update_pointer_interaction(Pos2::new(120.0, 110.0), viewport));
    canvas.cancel_active_drag();
    assert_eq!(canvas.raster.pasted_layers[0].rect, initial_rect);

    // 2. Commit resize drag on BottomRight handle (70, 70) -> (120, 110) (expanded to 80x60)
    assert!(canvas.begin_pointer_interaction(
        Pos2::new(70.0, 70.0),
        viewport,
        CanvasTool::Select,
        false,
        false,
    ));
    assert!(canvas.update_pointer_interaction(Pos2::new(120.0, 110.0), viewport));
    assert_eq!(canvas.end_pointer_interaction(Pos2::new(120.0, 110.0), viewport), Some(layer_id));
    let resized_rect = Rect::from_min_max(Pos2::new(40.0, 50.0), Pos2::new(120.0, 110.0));
    assert_eq!(canvas.raster.pasted_layers[0].rect, resized_rect);

    // Scaled compositing must cover (90, 95) in both effective_pixel_at and bake_redacted_image
    assert_eq!(
        canvas.effective_pixel_at(90, 95),
        Some(patch_color),
        "Resized pasted image layer must composite scaled pixels at (90, 95)"
    );
    let baked = canvas.bake_redacted_image();
    assert_eq!(baked.pixels[95 * 400 + 90], patch_color);

    // 3. Undo restores original 30x20 bounds; Redo re-applies 80x60 bounds
    assert!(canvas.undo());
    assert_eq!(canvas.raster.pasted_layers[0].rect, initial_rect);
    assert_eq!(canvas.effective_pixel_at(90, 95), Some(raw_bg_at_90_95));
    assert!(canvas.redo());
    assert_eq!(canvas.raster.pasted_layers[0].rect, resized_rect);
    assert_eq!(canvas.effective_pixel_at(90, 95), Some(patch_color));
}

#[test]
fn fix006_middle_mouse_pan_drag_lifecycle_releases_cleanly_and_never_jumps_on_subsequent_clicks() {
    let screen_rect = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
    let ctx = egui::Context::default();
    let palette = SoulSnipPalette::default();
    let mut canvas = CanvasState::new(vec2(800.0, 600.0));
    let mut topbar = TopBarState { active_tool: CanvasTool::Select, ..Default::default() };

    let rect_id = canvas.add_rectangle(Pos2::new(100.0, 100.0), Pos2::new(220.0, 180.0));
    assert_eq!(canvas.scene.selected_id, Some(rect_id));
    assert_eq!(canvas.viewport.pan_offset, Vec2::ZERO);

    fn run_frame(
        ctx: &egui::Context,
        palette: &SoulSnipPalette,
        canvas: &mut CanvasState,
        topbar: &mut TopBarState,
        screen_rect: Rect,
        events: Vec<egui::Event>,
    ) -> egui::CursorIcon {
        let raw = egui::RawInput { screen_rect: Some(screen_rect), events, ..Default::default() };
        let full_out = ctx.run_ui(raw, |ui| {
            egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| {
                render_canvas_workspace(ui, palette, canvas, topbar);
            });
        });
        full_out.platform_output.cursor_icon
    }

    // Frame 1: Press middle mouse button at (200, 200) -> enters Panning owned by Middle
    let cursor_press = run_frame(
        &ctx,
        &palette,
        &mut canvas,
        &mut topbar,
        screen_rect,
        vec![
            egui::Event::PointerMoved(Pos2::new(200.0, 200.0)),
            egui::Event::PointerButton {
                pos: Pos2::new(200.0, 200.0),
                button: egui::PointerButton::Middle,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    assert_eq!(
        canvas.drag_mode,
        Some(CanvasDragMode::Panning { last_screen_pos: Pos2::new(200.0, 200.0) })
    );
    assert_eq!(canvas.active_drag_button, Some(CanvasDragButton::Middle));
    assert_eq!(canvas.active_drag_owner(), Some(CanvasDragButton::Middle));
    assert_eq!(cursor_press, CursorIcon::Grabbing);
    assert_eq!(
        canvas.scene.selected_id,
        Some(rect_id),
        "Middle-mouse pan must preserve existing annotation selection"
    );

    // Frame 2: Drag with middle mouse held to (260, 235) -> pan_offset moves by (+60, +35)
    let cursor_drag = run_frame(
        &ctx,
        &palette,
        &mut canvas,
        &mut topbar,
        screen_rect,
        vec![egui::Event::PointerMoved(Pos2::new(260.0, 235.0))],
    );
    assert_eq!(canvas.viewport.pan_offset, vec2(60.0, 35.0));
    assert_eq!(
        canvas.drag_mode,
        Some(CanvasDragMode::Panning { last_screen_pos: Pos2::new(260.0, 235.0) })
    );
    assert_eq!(canvas.active_drag_button, Some(CanvasDragButton::Middle));
    assert_eq!(cursor_drag, CursorIcon::Grabbing);

    // Frame 3: Release middle mouse button at (280, 250) -> pan_offset moves to (80, 50)
    // and drag_mode + active_drag_button MUST be cleared immediately (not stuck!)
    let cursor_release = run_frame(
        &ctx,
        &palette,
        &mut canvas,
        &mut topbar,
        screen_rect,
        vec![
            egui::Event::PointerMoved(Pos2::new(280.0, 250.0)),
            egui::Event::PointerButton {
                pos: Pos2::new(280.0, 250.0),
                button: egui::PointerButton::Middle,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    assert_eq!(canvas.viewport.pan_offset, vec2(80.0, 50.0));
    assert_eq!(
        canvas.drag_mode, None,
        "Releasing middle mouse button must clear CanvasDragMode::Panning immediately"
    );
    assert_eq!(
        canvas.active_drag_button, None,
        "Releasing middle mouse button must clear active_drag_button immediately"
    );
    assert_ne!(
        cursor_release,
        CursorIcon::Grabbing,
        "Releasing middle mouse button must restore non-grabbing tool cursor"
    );

    // Frame 4: Move pointer across canvas without buttons pressed to (540, 420)
    // -> pan_offset must remain (80, 50) and hover detection must be active
    let _ = run_frame(
        &ctx,
        &palette,
        &mut canvas,
        &mut topbar,
        screen_rect,
        vec![egui::Event::PointerMoved(Pos2::new(540.0, 420.0))],
    );
    assert_eq!(canvas.viewport.pan_offset, vec2(80.0, 50.0));
    assert_eq!(canvas.drag_mode, None);

    // Frame 5: Subsequent middle-click at (540, 420) MUST NOT jump pan_offset by (540-280, 420-250)!
    let _ = run_frame(
        &ctx,
        &palette,
        &mut canvas,
        &mut topbar,
        screen_rect,
        vec![egui::Event::PointerButton {
            pos: Pos2::new(540.0, 420.0),
            button: egui::PointerButton::Middle,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    assert_eq!(
        canvas.viewport.pan_offset,
        vec2(80.0, 50.0),
        "Subsequent middle-click at distant position must not jump pan_offset"
    );
    assert_eq!(
        canvas.drag_mode,
        Some(CanvasDragMode::Panning { last_screen_pos: Pos2::new(540.0, 420.0) })
    );

    // Frame 6: Drag second middle-mouse pan by (-30, -20) to (510, 400) and release
    let _ = run_frame(
        &ctx,
        &palette,
        &mut canvas,
        &mut topbar,
        screen_rect,
        vec![
            egui::Event::PointerMoved(Pos2::new(510.0, 400.0)),
            egui::Event::PointerButton {
                pos: Pos2::new(510.0, 400.0),
                button: egui::PointerButton::Middle,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    assert_eq!(canvas.viewport.pan_offset, vec2(50.0, 30.0));
    assert_eq!(canvas.drag_mode, None);
    assert_eq!(canvas.active_drag_button, None);

    // Frame 7: Move pointer to (620, 480) and perform a primary (left) click -> zero pan jump
    let _ = run_frame(
        &ctx,
        &palette,
        &mut canvas,
        &mut topbar,
        screen_rect,
        vec![
            egui::Event::PointerMoved(Pos2::new(620.0, 480.0)),
            egui::Event::PointerButton {
                pos: Pos2::new(620.0, 480.0),
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    assert_eq!(
        canvas.viewport.pan_offset,
        vec2(50.0, 30.0),
        "Subsequent primary-click after middle-mouse pan must not jump pan_offset"
    );
    assert_eq!(canvas.active_drag_button, Some(CanvasDragButton::Primary));
    let _ = run_frame(
        &ctx,
        &palette,
        &mut canvas,
        &mut topbar,
        screen_rect,
        vec![egui::Event::PointerButton {
            pos: Pos2::new(620.0, 480.0),
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    assert_eq!(canvas.drag_mode, None);
    assert_eq!(canvas.active_drag_button, None);
}

#[test]
fn fix006_middle_mouse_pan_button_ownership_isolates_primary_and_middle_drags() {
    let viewport = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
    let mut canvas = CanvasState::new(vec2(800.0, 600.0));

    // 1. Start middle-mouse pan at (200, 200) while Rectangle tool is active
    canvas.handle_pointer_frame_input(
        CanvasPointerFrameInput {
            pointer_pos: Some(Pos2::new(200.0, 200.0)),
            primary_pressed: false,
            primary_down: false,
            primary_released: false,
            middle_pressed: true,
            middle_down: true,
            middle_released: false,
            shift_down: false,
            blocked_by_overlay: false,
        },
        viewport,
        CanvasTool::Rectangle,
    );
    assert_eq!(canvas.active_drag_button, Some(CanvasDragButton::Middle));

    // 2. While holding middle button, incidental primary_pressed and primary_released must NOT
    // hijack the middle-mouse pan into CreatingRectangle or prematurely end the pan.
    canvas.handle_pointer_frame_input(
        CanvasPointerFrameInput {
            pointer_pos: Some(Pos2::new(240.0, 225.0)),
            primary_pressed: true,
            primary_down: true,
            primary_released: false,
            middle_pressed: false,
            middle_down: true,
            middle_released: false,
            shift_down: false,
            blocked_by_overlay: false,
        },
        viewport,
        CanvasTool::Rectangle,
    );
    assert_eq!(canvas.viewport.pan_offset, vec2(40.0, 25.0));
    assert_eq!(
        canvas.drag_mode,
        Some(CanvasDragMode::Panning { last_screen_pos: Pos2::new(240.0, 225.0) })
    );
    assert_eq!(canvas.active_drag_button, Some(CanvasDragButton::Middle));

    canvas.handle_pointer_frame_input(
        CanvasPointerFrameInput {
            pointer_pos: Some(Pos2::new(270.0, 240.0)),
            primary_pressed: false,
            primary_down: false,
            primary_released: true,
            middle_pressed: false,
            middle_down: true,
            middle_released: false,
            shift_down: false,
            blocked_by_overlay: false,
        },
        viewport,
        CanvasTool::Rectangle,
    );
    assert_eq!(canvas.viewport.pan_offset, vec2(70.0, 40.0));
    assert_eq!(
        canvas.drag_mode,
        Some(CanvasDragMode::Panning { last_screen_pos: Pos2::new(270.0, 240.0) })
    );
    assert_eq!(canvas.active_drag_button, Some(CanvasDragButton::Middle));

    // 3. Even if primary_down is true when middle_released fires, releasing the owning Middle button
    // MUST terminate the middle-mouse pan immediately so primary_down cannot keep Panning stuck.
    canvas.handle_pointer_frame_input(
        CanvasPointerFrameInput {
            pointer_pos: Some(Pos2::new(290.0, 255.0)),
            primary_pressed: false,
            primary_down: true,
            primary_released: false,
            middle_pressed: false,
            middle_down: false,
            middle_released: true,
            shift_down: false,
            blocked_by_overlay: false,
        },
        viewport,
        CanvasTool::Rectangle,
    );
    assert_eq!(canvas.viewport.pan_offset, vec2(90.0, 55.0));
    assert_eq!(canvas.drag_mode, None);
    assert_eq!(canvas.active_drag_button, None);
    assert!(canvas.scene.annotations.is_empty());

    // 4. Symmetrically, start a Primary-owned Rectangle drag at (120, 120)
    canvas.handle_pointer_frame_input(
        CanvasPointerFrameInput {
            pointer_pos: Some(Pos2::new(120.0, 120.0)),
            primary_pressed: true,
            primary_down: true,
            primary_released: false,
            middle_pressed: false,
            middle_down: false,
            middle_released: false,
            shift_down: false,
            blocked_by_overlay: false,
        },
        viewport,
        CanvasTool::Rectangle,
    );
    assert_eq!(canvas.active_drag_button, Some(CanvasDragButton::Primary));
    assert!(matches!(canvas.drag_mode, Some(CanvasDragMode::CreatingRectangle { .. })));

    // Incidental middle_pressed / middle_released while primary_down is held must NOT cancel or hijack CreatingRectangle
    canvas.handle_pointer_frame_input(
        CanvasPointerFrameInput {
            pointer_pos: Some(Pos2::new(220.0, 200.0)),
            primary_pressed: false,
            primary_down: true,
            primary_released: false,
            middle_pressed: true,
            middle_down: false,
            middle_released: true,
            shift_down: false,
            blocked_by_overlay: false,
        },
        viewport,
        CanvasTool::Rectangle,
    );
    assert_eq!(canvas.active_drag_button, Some(CanvasDragButton::Primary));
    assert!(matches!(canvas.drag_mode, Some(CanvasDragMode::CreatingRectangle { .. })));
    assert_eq!(canvas.viewport.pan_offset, vec2(90.0, 55.0));

    // Releasing primary button commits the rectangle cleanly
    canvas.handle_pointer_frame_input(
        CanvasPointerFrameInput {
            pointer_pos: Some(Pos2::new(260.0, 240.0)),
            primary_pressed: false,
            primary_down: false,
            primary_released: true,
            middle_pressed: false,
            middle_down: false,
            middle_released: false,
            shift_down: false,
            blocked_by_overlay: false,
        },
        viewport,
        CanvasTool::Rectangle,
    );
    assert_eq!(canvas.drag_mode, None);
    assert_eq!(canvas.active_drag_button, None);
    assert_eq!(canvas.scene.annotations.len(), 1);
}

#[test]
fn fix006_middle_mouse_pan_release_outside_viewport_focus_loss_and_same_frame_click_never_stick() {
    let viewport = Rect::from_min_size(Pos2::new(0.0, 40.0), vec2(800.0, 560.0));
    let mut canvas = CanvasState::new(vec2(800.0, 560.0));

    // 1. Start middle-mouse pan at (300, 200), drag to (350, 230), then move cursor outside viewport to (350, 10)
    // and release middle mouse button outside viewport -> must end Panning without applying out-of-viewport jump!
    canvas.handle_pointer_frame_input(
        CanvasPointerFrameInput {
            pointer_pos: Some(Pos2::new(300.0, 200.0)),
            primary_pressed: false,
            primary_down: false,
            primary_released: false,
            middle_pressed: true,
            middle_down: true,
            middle_released: false,
            shift_down: false,
            blocked_by_overlay: false,
        },
        viewport,
        CanvasTool::Select,
    );
    canvas.handle_pointer_frame_input(
        CanvasPointerFrameInput {
            pointer_pos: Some(Pos2::new(350.0, 230.0)),
            primary_pressed: false,
            primary_down: false,
            primary_released: false,
            middle_pressed: false,
            middle_down: true,
            middle_released: false,
            shift_down: false,
            blocked_by_overlay: false,
        },
        viewport,
        CanvasTool::Select,
    );
    assert_eq!(canvas.viewport.pan_offset, vec2(50.0, 30.0));

    // Release outside viewport at (920, 10)
    canvas.handle_pointer_frame_input(
        CanvasPointerFrameInput {
            pointer_pos: Some(Pos2::new(920.0, 10.0)),
            primary_pressed: false,
            primary_down: false,
            primary_released: false,
            middle_pressed: false,
            middle_down: false,
            middle_released: true,
            shift_down: false,
            blocked_by_overlay: false,
        },
        viewport,
        CanvasTool::Select,
    );
    assert_eq!(
        canvas.drag_mode, None,
        "Releasing middle button outside viewport must terminate Panning"
    );
    assert_eq!(canvas.active_drag_button, None);
    assert_eq!(
        canvas.viewport.pan_offset,
        vec2(50.0, 30.0),
        "Releasing middle button outside viewport must not jump pan_offset to out-of-viewport coordinates"
    );

    // 2. Focus loss mid-pan (middle_down becomes false without middle_released) preserves panned offset and clears Panning
    canvas.handle_pointer_frame_input(
        CanvasPointerFrameInput {
            pointer_pos: Some(Pos2::new(200.0, 200.0)),
            primary_pressed: false,
            primary_down: false,
            primary_released: false,
            middle_pressed: true,
            middle_down: true,
            middle_released: false,
            shift_down: false,
            blocked_by_overlay: false,
        },
        viewport,
        CanvasTool::Select,
    );
    canvas.handle_pointer_frame_input(
        CanvasPointerFrameInput {
            pointer_pos: Some(Pos2::new(225.0, 215.0)),
            primary_pressed: false,
            primary_down: false,
            primary_released: false,
            middle_pressed: false,
            middle_down: true,
            middle_released: false,
            shift_down: false,
            blocked_by_overlay: false,
        },
        viewport,
        CanvasTool::Select,
    );
    assert_eq!(canvas.viewport.pan_offset, vec2(75.0, 45.0));

    // Next frame after focus loss: pointer re-enters at (600, 500) with middle_down == false and middle_released == false
    canvas.handle_pointer_frame_input(
        CanvasPointerFrameInput {
            pointer_pos: Some(Pos2::new(600.0, 500.0)),
            primary_pressed: false,
            primary_down: false,
            primary_released: false,
            middle_pressed: false,
            middle_down: false,
            middle_released: false,
            shift_down: false,
            blocked_by_overlay: false,
        },
        viewport,
        CanvasTool::Select,
    );
    assert_eq!(canvas.drag_mode, None);
    assert_eq!(canvas.active_drag_button, None);
    assert_eq!(
        canvas.viewport.pan_offset,
        vec2(75.0, 45.0),
        "Clearing Panning after focus loss must not jump pan_offset"
    );

    // 3. Same-frame middle-click (middle_pressed && middle_released) and same-frame primary-click
    // must both begin and end on the same frame without leaving drag_mode stuck
    canvas.handle_pointer_frame_input(
        CanvasPointerFrameInput {
            pointer_pos: Some(Pos2::new(400.0, 300.0)),
            primary_pressed: false,
            primary_down: false,
            primary_released: false,
            middle_pressed: true,
            middle_down: false,
            middle_released: true,
            shift_down: false,
            blocked_by_overlay: false,
        },
        viewport,
        CanvasTool::Select,
    );
    assert_eq!(canvas.drag_mode, None);
    assert_eq!(canvas.active_drag_button, None);
    assert_eq!(canvas.viewport.pan_offset, vec2(75.0, 45.0));

    canvas.handle_pointer_frame_input(
        CanvasPointerFrameInput {
            pointer_pos: Some(Pos2::new(400.0, 300.0)),
            primary_pressed: true,
            primary_down: false,
            primary_released: true,
            middle_pressed: false,
            middle_down: false,
            middle_released: false,
            shift_down: false,
            blocked_by_overlay: false,
        },
        viewport,
        CanvasTool::PointOfInterest,
    );
    assert_eq!(canvas.drag_mode, None);
    assert_eq!(canvas.active_drag_button, None);
    assert_eq!(canvas.scene.annotations.len(), 1);
}

#[test]
fn feat005_right_click_selects_topmost_annotation_or_pasted_layer_and_opens_clamped_context_menu_without_starting_drag()
 {
    let viewport = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
    let mut canvas = CanvasState::new(vec2(800.0, 600.0));
    canvas.ensure_document_resolution_image();

    // Create two overlapping movable pasted image layers at (60..140, 60..140)
    let patch_a = ColorImage::filled([80, 80], Color32::from_rgb(220, 60, 60));
    let patch_b = ColorImage::filled([80, 80], Color32::from_rgb(60, 180, 90));
    let layer_a = canvas.add_pasted_image_layer(&patch_a, Some(Pos2::new(60.0, 60.0)));
    let layer_b = canvas.add_pasted_image_layer(&patch_b, Some(Pos2::new(80.0, 80.0)));

    // Create two overlapping vector annotations at (220..340, 120..220)
    let ann_bottom = canvas.add_rectangle(Pos2::new(220.0, 120.0), Pos2::new(320.0, 200.0));
    let ann_top = canvas.add_rectangle(Pos2::new(240.0, 140.0), Pos2::new(350.0, 230.0));
    let corner_ann = canvas.add_rectangle(Pos2::new(710.0, 520.0), Pos2::new(795.0, 595.0));

    // 1. Right-click on intersecting vector borders at (320, 140) selects topmost `ann_top`
    // without initiating a draw or move drag (`drag_mode == None`).
    canvas.scene.selected_id = Some(ann_bottom);
    assert!(canvas.handle_secondary_click(Pos2::new(320.0, 140.0), viewport, false));
    assert_eq!(canvas.scene.selected_id, Some(ann_top));
    assert_eq!(canvas.raster.selected_pasted_layer_id, None);
    assert_eq!(canvas.drag_mode, None);
    assert_eq!(canvas.active_drag_button, None);

    let menu =
        canvas.context_menu.as_ref().expect("Right-click on annotation must open context_menu");
    assert_eq!(menu.target, CanvasContextMenuTarget::Annotation(ann_top));
    assert_eq!(menu.target.id(), ann_top);
    assert_eq!(menu.rows.len(), 5);
    assert_eq!(menu.rows[0].label, "Move Forward");
    assert_eq!(menu.rows[0].shortcut.as_deref(), Some("Ctrl+]"));
    assert_eq!(menu.rows[1].label, "Move Backward");
    assert_eq!(menu.rows[1].shortcut.as_deref(), Some("Ctrl+["));
    assert_eq!(menu.rows[2].label, "Move to Front");
    assert_eq!(menu.rows[2].shortcut.as_deref(), Some("Ctrl+Shift+]"));
    assert_eq!(menu.rows[3].label, "Move to Back");
    assert_eq!(menu.rows[3].shortcut.as_deref(), Some("Ctrl+Shift+["));
    for row in &menu.rows {
        assert!(
            !row.has_collision(),
            "Context menu row '{}' must not collide with its shortcut",
            row.label
        );
    }

    // 2. Right-click on overlapping movable pasted image layers at (100, 100) selects topmost `layer_b`
    assert_ne!(layer_a, layer_b);
    assert!(canvas.handle_secondary_click(Pos2::new(100.0, 100.0), viewport, false));
    assert_eq!(canvas.raster.selected_pasted_layer_id, Some(layer_b));
    assert_eq!(canvas.scene.selected_id, None);
    assert_eq!(canvas.drag_mode, None);
    assert_eq!(
        canvas.context_menu.as_ref().map(|m| m.target),
        Some(CanvasContextMenuTarget::PastedImageLayer(layer_b))
    );

    // 3. Right-click near bottom-right viewport edge (790, 590) clamps popup_rect inside viewport
    assert!(canvas.handle_secondary_click(Pos2::new(790.0, 590.0), viewport, false));
    assert_eq!(canvas.scene.selected_id, Some(corner_ann));
    let clamped_rect = canvas.context_menu.as_ref().unwrap().popup_rect;
    assert!(clamped_rect.min.x >= viewport.min.x);
    assert!(clamped_rect.min.y >= viewport.min.y);
    assert!(clamped_rect.max.x <= viewport.max.x);
    assert!(clamped_rect.max.y <= viewport.max.y);

    // 4. Right-click on empty canvas background (520, 420) closes context_menu without starting a drag
    assert!(!canvas.handle_secondary_click(Pos2::new(520.0, 420.0), viewport, false));
    assert!(canvas.context_menu.is_none());
    assert_eq!(canvas.drag_mode, None);
}

#[test]
fn feat005_context_menu_z_order_actions_reorder_annotations_and_pasted_layers_with_undo_redo_and_dismiss_menu()
 {
    let viewport = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
    let mut canvas = CanvasState::new(vec2(800.0, 600.0));
    canvas.ensure_document_resolution_image();
    let initial_ptr = canvas.raster.bitmap_pixel_ptr();

    // Create 3 annotations in z-order [id1, id2, id3]
    let id1 = canvas.add_rectangle(Pos2::new(40.0, 40.0), Pos2::new(140.0, 120.0));
    let id2 = canvas.add_arrow(Pos2::new(180.0, 50.0), Pos2::new(280.0, 130.0));
    let id3 = canvas.add_ellipse(Pos2::new(320.0, 40.0), Pos2::new(430.0, 130.0));
    assert_eq!(
        canvas.scene.annotations.iter().map(|a| a.id).collect::<Vec<_>>(),
        vec![id1, id2, id3]
    );

    // 1. Right-click id1 at (40, 40) -> click "Move Forward" (row 0) -> [id2, id1, id3] and menu closes
    assert_eq!(
        canvas.open_context_menu_at(Pos2::new(40.0, 40.0), viewport),
        Some(CanvasContextMenuTarget::Annotation(id1))
    );
    let row0_center = canvas.context_menu.as_ref().unwrap().rows[0].row_rect.center();
    assert_eq!(canvas.click_context_menu_at(row0_center), Some(TopBarCommand::BringForward));
    assert!(canvas.context_menu.is_none(), "Selecting Move Forward must close the context menu");
    assert_eq!(
        canvas.scene.annotations.iter().map(|a| a.id).collect::<Vec<_>>(),
        vec![id2, id1, id3]
    );

    // 2. Right-click id1 -> click "Move to Front" (row 2) -> [id2, id3, id1]
    assert_eq!(
        canvas.open_context_menu_at(Pos2::new(40.0, 40.0), viewport),
        Some(CanvasContextMenuTarget::Annotation(id1))
    );
    let row2_center = canvas.context_menu.as_ref().unwrap().rows[2].row_rect.center();
    assert_eq!(canvas.click_context_menu_at(row2_center), Some(TopBarCommand::BringToFront));
    assert!(canvas.context_menu.is_none());
    assert_eq!(
        canvas.scene.annotations.iter().map(|a| a.id).collect::<Vec<_>>(),
        vec![id2, id3, id1]
    );

    // 3. Right-click id1 -> click "Move Backward" (row 1) -> [id2, id1, id3]
    assert_eq!(
        canvas.open_context_menu_at(Pos2::new(40.0, 40.0), viewport),
        Some(CanvasContextMenuTarget::Annotation(id1))
    );
    let row1_center = canvas.context_menu.as_ref().unwrap().rows[1].row_rect.center();
    assert_eq!(canvas.click_context_menu_at(row1_center), Some(TopBarCommand::SendBackward));
    assert!(canvas.context_menu.is_none());
    assert_eq!(
        canvas.scene.annotations.iter().map(|a| a.id).collect::<Vec<_>>(),
        vec![id2, id1, id3]
    );

    // 4. Right-click id3 at (320, 85) -> click "Move to Back" (row 3) -> [id3, id2, id1]
    assert_eq!(
        canvas.open_context_menu_at(Pos2::new(320.0, 85.0), viewport),
        Some(CanvasContextMenuTarget::Annotation(id3))
    );
    let row3_center = canvas.context_menu.as_ref().unwrap().rows[3].row_rect.center();
    assert_eq!(canvas.click_context_menu_at(row3_center), Some(TopBarCommand::SendToBack));
    assert!(canvas.context_menu.is_none());
    assert_eq!(
        canvas.scene.annotations.iter().map(|a| a.id).collect::<Vec<_>>(),
        vec![id3, id2, id1]
    );

    // 5. Undo and Redo across all 4 context menu z-order operations
    assert!(canvas.undo()); // undo SendToBack -> [id2, id1, id3]
    assert_eq!(
        canvas.scene.annotations.iter().map(|a| a.id).collect::<Vec<_>>(),
        vec![id2, id1, id3]
    );
    assert!(canvas.undo()); // undo SendBackward -> [id2, id3, id1]
    assert_eq!(
        canvas.scene.annotations.iter().map(|a| a.id).collect::<Vec<_>>(),
        vec![id2, id3, id1]
    );
    assert!(canvas.undo()); // undo BringToFront -> [id2, id1, id3]
    assert_eq!(
        canvas.scene.annotations.iter().map(|a| a.id).collect::<Vec<_>>(),
        vec![id2, id1, id3]
    );
    assert!(canvas.undo()); // undo BringForward -> [id1, id2, id3]
    assert_eq!(
        canvas.scene.annotations.iter().map(|a| a.id).collect::<Vec<_>>(),
        vec![id1, id2, id3]
    );
    assert!(canvas.redo());
    assert_eq!(
        canvas.scene.annotations.iter().map(|a| a.id).collect::<Vec<_>>(),
        vec![id2, id1, id3]
    );

    // 6. Verify movable pasted image layers also reorder and Undo/Redo via right-click context menu
    let img1 = ColorImage::filled([30, 30], Color32::from_rgb(200, 40, 40));
    let img2 = ColorImage::filled([30, 30], Color32::from_rgb(40, 200, 40));
    let img3 = ColorImage::filled([30, 30], Color32::from_rgb(40, 40, 200));
    let l1 = canvas.add_pasted_image_layer(&img1, Some(Pos2::new(50.0, 300.0)));
    let l2 = canvas.add_pasted_image_layer(&img2, Some(Pos2::new(100.0, 300.0)));
    let l3 = canvas.add_pasted_image_layer(&img3, Some(Pos2::new(150.0, 300.0)));
    assert_eq!(
        canvas.raster.pasted_layers.iter().map(|l| l.id).collect::<Vec<_>>(),
        vec![l1, l2, l3]
    );

    assert_eq!(
        canvas.open_context_menu_at(Pos2::new(60.0, 310.0), viewport),
        Some(CanvasContextMenuTarget::PastedImageLayer(l1))
    );
    assert!(canvas.apply_context_menu_command(TopBarCommand::BringToFront));
    assert!(canvas.context_menu.is_none());
    assert_eq!(
        canvas.raster.pasted_layers.iter().map(|l| l.id).collect::<Vec<_>>(),
        vec![l2, l3, l1]
    );
    assert!(canvas.undo());
    assert_eq!(
        canvas.raster.pasted_layers.iter().map(|l| l.id).collect::<Vec<_>>(),
        vec![l1, l2, l3]
    );
    assert!(canvas.redo());
    assert_eq!(
        canvas.raster.pasted_layers.iter().map(|l| l.id).collect::<Vec<_>>(),
        vec![l2, l3, l1]
    );

    // 7. Escape (`consume_escape`) closes open context menu first while preserving selection
    assert_eq!(
        canvas.open_context_menu_at(Pos2::new(110.0, 310.0), viewport),
        Some(CanvasContextMenuTarget::PastedImageLayer(l2))
    );
    assert!(canvas.context_menu.is_some());
    assert!(canvas.consume_escape());
    assert!(canvas.context_menu.is_none());
    assert_eq!(canvas.raster.selected_pasted_layer_id, Some(l2));
    assert_eq!(canvas.raster.bitmap_pixel_ptr(), initial_ptr);
}

#[test]
fn feat005_workspace_right_click_context_menu_popup_renders_executes_row_clicks_and_dismisses_on_click_outside_or_escape()
 {
    let screen_rect = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
    let ctx = egui::Context::default();
    let palette = SoulSnipPalette::default();
    let mut canvas = CanvasState::new(vec2(800.0, 600.0));
    let mut topbar = TopBarState { active_tool: CanvasTool::Rectangle, ..Default::default() };

    let id1 = canvas.add_rectangle(Pos2::new(80.0, 80.0), Pos2::new(200.0, 160.0));
    let id2 = canvas.add_rectangle(Pos2::new(140.0, 110.0), Pos2::new(260.0, 190.0));
    assert_eq!(canvas.scene.annotations.iter().map(|a| a.id).collect::<Vec<_>>(), vec![id1, id2]);

    fn run_frame(
        ctx: &egui::Context,
        palette: &SoulSnipPalette,
        canvas: &mut CanvasState,
        topbar: &mut TopBarState,
        screen_rect: Rect,
        events: Vec<egui::Event>,
    ) {
        let raw = egui::RawInput { screen_rect: Some(screen_rect), events, ..Default::default() };
        let _ = ctx.run_ui(raw, |ui| {
            egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| {
                render_canvas_workspace(ui, palette, canvas, topbar);
            });
        });
    }

    // Frame 1: Right-click on intersecting borders (200, 110) while Rectangle tool is active
    // -> selects topmost `id2` and opens context menu WITHOUT starting CreatingRectangle!
    run_frame(
        &ctx,
        &palette,
        &mut canvas,
        &mut topbar,
        screen_rect,
        vec![
            egui::Event::PointerMoved(Pos2::new(200.0, 110.0)),
            egui::Event::PointerButton {
                pos: Pos2::new(200.0, 110.0),
                button: egui::PointerButton::Secondary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos: Pos2::new(200.0, 110.0),
                button: egui::PointerButton::Secondary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    assert_eq!(canvas.scene.selected_id, Some(id2));
    assert_eq!(canvas.drag_mode, None);
    assert_eq!(canvas.scene.annotations.len(), 2);
    let menu =
        canvas.context_menu.clone().expect("Context menu must be open after right-clicking id2");
    assert_eq!(menu.target, CanvasContextMenuTarget::Annotation(id2));
    assert_eq!(menu.rows.len(), 5);

    // Frame 2: Primary-click on "Move to Back" row (row 3) inside the open context menu
    // -> moves id2 to index 0 ([id2, id1]), closes context_menu, and does NOT create a new rectangle!
    let move_to_back_pos = menu.rows[3].row_rect.center();
    run_frame(
        &ctx,
        &palette,
        &mut canvas,
        &mut topbar,
        screen_rect,
        vec![
            egui::Event::PointerMoved(move_to_back_pos),
            egui::Event::PointerButton {
                pos: move_to_back_pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos: move_to_back_pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    assert!(
        canvas.context_menu.is_none(),
        "Clicking a context menu action must close the context menu"
    );
    assert_eq!(canvas.scene.annotations.iter().map(|a| a.id).collect::<Vec<_>>(), vec![id2, id1]);
    assert_eq!(canvas.drag_mode, None);
    assert_eq!(
        canvas.scene.annotations.len(),
        2,
        "Clicking inside the context menu popup must not draw a new rectangle"
    );

    // Frame 3: Re-open context menu on id1 at (200, 110) (now topmost!), then dismiss via Escape
    run_frame(
        &ctx,
        &palette,
        &mut canvas,
        &mut topbar,
        screen_rect,
        vec![
            egui::Event::PointerMoved(Pos2::new(200.0, 110.0)),
            egui::Event::PointerButton {
                pos: Pos2::new(200.0, 110.0),
                button: egui::PointerButton::Secondary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    assert_eq!(
        canvas.context_menu.as_ref().map(|m| m.target),
        Some(CanvasContextMenuTarget::Annotation(id1))
    );
    run_frame(
        &ctx,
        &palette,
        &mut canvas,
        &mut topbar,
        screen_rect,
        vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    assert!(
        canvas.context_menu.is_none(),
        "Pressing Escape must close the open canvas context menu"
    );

    // Frame 4: Re-open context menu on id1, then primary-click outside popup_rect at (600, 500) -> dismisses menu
    run_frame(
        &ctx,
        &palette,
        &mut canvas,
        &mut topbar,
        screen_rect,
        vec![
            egui::Event::PointerMoved(Pos2::new(200.0, 110.0)),
            egui::Event::PointerButton {
                pos: Pos2::new(200.0, 110.0),
                button: egui::PointerButton::Secondary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    assert!(canvas.context_menu.is_some());
    run_frame(
        &ctx,
        &palette,
        &mut canvas,
        &mut topbar,
        screen_rect,
        vec![
            egui::Event::PointerMoved(Pos2::new(600.0, 500.0)),
            egui::Event::PointerButton {
                pos: Pos2::new(600.0, 500.0),
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos: Pos2::new(600.0, 500.0),
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    assert!(
        canvas.context_menu.is_none(),
        "Clicking outside popup_rect must close the open canvas context menu"
    );
}

#[test]
fn feat006_auto_resize_canvas_bounds_expands_for_positive_and_negative_pasted_layer_overflow_without_screen_jump_and_shrinks_on_undo()
 {
    let viewport = Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 800.0));
    let base_color = Color32::from_rgb(35, 95, 195);
    let layer_color = Color32::from_rgb(235, 85, 45);
    let base_img = ColorImage::filled([200, 150], base_color);
    let mut canvas = CanvasState::from_color_image(base_img);
    canvas.viewport.zoom = 1.25;
    canvas.viewport.pan_offset = vec2(15.0, -10.0);

    let rect_id = canvas.add_rectangle(Pos2::new(20.0, 20.0), Pos2::new(80.0, 60.0));
    let orig_base_top_left_screen =
        canvas.viewport.doc_to_screen(canvas.raster.base_image_offset, viewport);
    let orig_rect_min_screen = canvas.viewport.doc_to_screen(Pos2::new(20.0, 20.0), viewport);

    // 1. Paste Image 2 (60x40) inside Image 1 at (10, 10) -> canvas size remains 200x150
    let sub_img = ColorImage::filled([60, 40], layer_color);
    let layer_id = canvas.add_pasted_image_layer(&sub_img, Some(Pos2::new(10.0, 10.0)));
    assert_eq!(canvas.viewport.image_size, vec2(200.0, 150.0));
    assert_eq!(canvas.raster.base_image_offset, Pos2::ZERO);

    // 2. Move Image 2 outside to the right and bottom: delta (+230, +120) -> rect is (240, 130)..(300, 170)
    assert!(canvas.translate_pasted_image_layer(layer_id, vec2(230.0, 120.0)));
    assert_eq!(
        canvas.viewport.image_size,
        vec2(300.0, 170.0),
        "Canvas must expand to 300x170 to encompass base (0..200, 0..150) and layer (240..300, 130..170)"
    );
    assert_eq!(canvas.raster.base_image_offset, Pos2::ZERO);

    let screen_after_pos_expand =
        canvas.viewport.doc_to_screen(canvas.raster.base_image_offset, viewport);
    assert!(
        (screen_after_pos_expand - orig_base_top_left_screen).length() < 1e-3,
        "Positive canvas expansion must compensate pan_offset so base image does not jump on screen"
    );

    let baked_pos = canvas.bake_redacted_image();
    assert_eq!(baked_pos.size, [300, 170]);
    assert_eq!(baked_pos.pixels[10 * 300 + 10], base_color);
    assert_eq!(baked_pos.pixels[10 * 300 + 220], DEFAULT_SKETCHPAD_BG_COLOR);
    assert_eq!(baked_pos.pixels[150 * 300 + 260], layer_color);

    // 3. Move Image 2 into negative coordinates above and left of Image 1:
    // From (240, 130) move by (-320, -180) -> (-80, -50)..(-20, -10)
    assert!(canvas.translate_pasted_image_layer(layer_id, vec2(-320.0, -180.0)));
    assert_eq!(
        canvas.viewport.image_size,
        vec2(280.0, 200.0),
        "Canvas must resize to 280x200 to encompass layer (-80..-20, -50..-10) and base (0..200, 0..150)"
    );
    assert_eq!(
        canvas.raster.base_image_offset,
        Pos2::new(80.0, 50.0),
        "Base capture offset must shift by (+80, +50) when layer extends to (-80, -50)"
    );
    assert_eq!(
        canvas.raster.pasted_layers[0].rect,
        Rect::from_min_size(Pos2::ZERO, vec2(60.0, 40.0)),
        "Pasted layer at union top-left must be shifted to (0, 0)"
    );

    let shifted_ann_rect =
        match canvas.scene.annotations.iter().find(|a| a.id == rect_id).unwrap().kind {
            AnnotationKind::Rectangle { rect } => rect,
            _ => panic!("Expected rectangle annotation"),
        };
    assert_eq!(
        shifted_ann_rect,
        Rect::from_min_max(Pos2::new(100.0, 70.0), Pos2::new(160.0, 110.0)),
        "Annotations must shift by (+80, +50) with the base image"
    );

    let screen_after_neg_expand =
        canvas.viewport.doc_to_screen(canvas.raster.base_image_offset, viewport);
    let rect_screen_after_neg_expand =
        canvas.viewport.doc_to_screen(shifted_ann_rect.min, viewport);
    assert!(
        (screen_after_neg_expand - orig_base_top_left_screen).length() < 1e-3,
        "Negative-coordinate origin shift must preserve exact screen position of base capture"
    );
    assert!(
        (rect_screen_after_neg_expand - orig_rect_min_screen).length() < 1e-3,
        "Negative-coordinate origin shift must preserve exact screen position of annotations"
    );

    let baked_neg = canvas.bake_redacted_image();
    assert_eq!(baked_neg.size, [280, 200]);
    assert_eq!(
        baked_neg.pixels[10 * 280 + 10],
        layer_color,
        "Top-left pasted layer must be baked at (10, 10)"
    );
    assert_eq!(
        baked_neg.pixels[10 * 280 + 70],
        DEFAULT_SKETCHPAD_BG_COLOR,
        "Gap between pasted layer and base image must be filled with DEFAULT_SKETCHPAD_BG_COLOR"
    );
    assert_eq!(
        baked_neg.pixels[70 * 280 + 100],
        base_color,
        "Shifted base image must be baked at (80..280, 50..200)"
    );

    // 4. Undo second move -> back to (300, 170) with base_image_offset = (0, 0)
    assert!(canvas.undo());
    assert_eq!(canvas.viewport.image_size, vec2(300.0, 170.0));
    assert_eq!(canvas.raster.base_image_offset, Pos2::ZERO);
    assert_eq!(
        canvas.raster.pasted_layers[0].rect,
        Rect::from_min_size(Pos2::new(240.0, 130.0), vec2(60.0, 40.0))
    );

    // 5. Undo first move -> shrinks back to original (200, 150)
    assert!(canvas.undo());
    assert_eq!(canvas.viewport.image_size, vec2(200.0, 150.0));
    assert_eq!(canvas.raster.base_image_offset, Pos2::ZERO);
    assert_eq!(
        canvas.raster.pasted_layers[0].rect,
        Rect::from_min_size(Pos2::new(10.0, 10.0), vec2(60.0, 40.0))
    );
    assert!((canvas.viewport.pan_offset - vec2(15.0, -10.0)).length() < 1e-3);

    // 6. Redo both moves -> expands back to (280, 200)
    assert!(canvas.redo());
    assert_eq!(canvas.viewport.image_size, vec2(300.0, 170.0));
    assert!(canvas.redo());
    assert_eq!(canvas.viewport.image_size, vec2(280.0, 200.0));
    assert_eq!(canvas.raster.base_image_offset, Pos2::new(80.0, 50.0));
}

#[test]
fn feat006_interactive_pointer_drag_and_resize_pasted_layer_outside_base_capture_auto_resizes_and_exports_smart_png()
 {
    let viewport = Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 700.0));
    let base_color = Color32::from_rgb(20, 140, 90);
    let layer_color = Color32::from_rgb(220, 60, 160);
    let mut canvas = CanvasState::from_color_image(ColorImage::filled([160, 120], base_color));

    let sub_img = ColorImage::filled([50, 40], layer_color);
    let layer_id = canvas.add_pasted_image_layer(&sub_img, Some(Pos2::new(20.0, 20.0)));
    assert_eq!(canvas.raster.selected_pasted_layer_id, Some(layer_id));

    // Drag the pasted layer from doc (40, 40) by (-70, -50) in screen space (zoom = 1.0)
    // so its top-left moves from (20, 20) to (-50, -30)
    let start_screen = canvas.viewport.doc_to_screen(Pos2::new(40.0, 40.0), viewport);
    let end_screen = start_screen + vec2(-70.0, -50.0);
    assert!(canvas.begin_pointer_interaction(
        start_screen,
        viewport,
        CanvasTool::Select,
        false,
        false
    ));
    assert!(canvas.update_pointer_interaction(start_screen + vec2(-35.0, -25.0), viewport));
    assert!(canvas.update_pointer_interaction(end_screen, viewport));
    assert_eq!(canvas.end_pointer_interaction(end_screen, viewport), Some(layer_id));

    // Union of (-50..0, -30..10) and (0..160, 0..120) is (-50..160, -30..120) -> 210x150
    assert_eq!(canvas.viewport.image_size, vec2(210.0, 150.0));
    assert_eq!(canvas.raster.base_image_offset, Pos2::new(50.0, 30.0));
    assert_eq!(
        canvas.raster.pasted_layers[0].rect,
        Rect::from_min_size(Pos2::ZERO, vec2(50.0, 40.0))
    );

    // Export Smart PNG and verify the encoded PNG image has the full 210x150 dimensions and both images' pixels
    let smart_bytes = canvas
        .export_smart_png("feat006_export.png", false)
        .expect("export_smart_png must succeed");
    let receipt = crate::smart_png::inspect_smart_png_container(&smart_bytes)
        .expect("inspect_smart_png_container must succeed");
    assert_eq!((receipt.width, receipt.height), (210, 150));

    let decoded = crate::smart_png::decode_color_image_from_png(&smart_bytes)
        .expect("decode_color_image_from_png must succeed");
    assert_eq!(decoded.size, [210, 150]);
    assert_eq!(decoded.pixels[10 * 210 + 10], layer_color);
    assert_eq!(decoded.pixels[60 * 210 + 80], base_color);

    // Undo the pointer drag -> shrinks back to 160x120
    assert!(canvas.undo());
    assert_eq!(canvas.viewport.image_size, vec2(160.0, 120.0));
    assert_eq!(canvas.raster.base_image_offset, Pos2::ZERO);
    assert_eq!(
        canvas.raster.pasted_layers[0].rect,
        Rect::from_min_size(Pos2::new(20.0, 20.0), vec2(50.0, 40.0))
    );
}

#[test]
fn ux029_only_note_shapes_auto_create_comment_boxes_and_callout_typing_stays_on_canvas() {
    let mut canvas = CanvasState::new(vec2(800.0, 600.0));
    let p = Pos2::new(40.0, 40.0);
    let q = Pos2::new(140.0, 100.0);
    let ids = [
        canvas.add_rectangle(p, q),
        canvas.add_ellipse(p, q),
        canvas.add_line(p, q),
        canvas.add_arrow(p, q),
        canvas.add_point_of_interest(p),
        canvas.add_step_sequence(p),
        canvas.add_status_stamp(p, StatusStampKind::Warning),
        canvas.add_text_callout(p, "label", None),
        canvas.add_redaction(p, q),
    ];
    for (index, item) in canvas.scene.annotations.iter().enumerate() {
        assert_eq!(auto_creates_comment_box(&item.kind), index < 2);
        assert_eq!(item.has_comment_box, index < 2);
        assert_eq!(crate::review_margin::is_review_margin_annotation(item), index < 2);
    }
    assert_eq!(
        AnnotationScene::build_consolidated_review_groups(&canvas.scene.annotations).len(),
        2
    );
    let callout = ids[7];
    assert!(canvas.update_annotation_comment(callout, "typing on canvas"));
    assert!(!canvas.scene.annotations[7].has_comment_box);
    assert!(canvas.undo());
    assert!(canvas.redo());
    assert_eq!(canvas.scene.annotations[7].comment, "typing on canvas");
    assert!(!canvas.scene.annotations[7].has_comment_box);
    assert!(!canvas.attach_comment_box(ids[8]), "redactions never have cards");
    assert!(!canvas.attach_comment_box(u64::MAX));
    assert!(canvas.attach_comment_box(callout));
    assert!(!canvas.attach_comment_box(callout), "attachment is idempotent");
    assert!(canvas.scene.annotations[7].has_comment_box);
    assert!(canvas.undo());
    assert!(!canvas.scene.annotations[7].has_comment_box);
    assert!(canvas.redo());
    assert!(canvas.scene.annotations[7].has_comment_box);
    assert!(canvas.group_annotations(&[ids[3], ids[4]]).is_some());
    assert!(canvas.scene.annotations[3].has_comment_box);
    assert!(canvas.scene.annotations[4].has_comment_box);
    assert!(canvas.undo());
    assert!(!canvas.scene.annotations[3].has_comment_box);
    assert!(!canvas.scene.annotations[4].has_comment_box);
    assert!(canvas.redo());
    assert!(canvas.scene.annotations[3].has_comment_box);
    canvas.select_annotation(ids[0], false);
    let grouped = canvas.shift_add_arrow(p, q);
    assert!(canvas.scene.annotations.iter().find(|a| a.id == grouped).unwrap().has_comment_box);
    assert_eq!(canvas.scene.group_members(ids[0]), vec![ids[0], grouped]);
    assert!(canvas.undo());
    assert!(!canvas.scene.annotations.iter().any(|a| a.id == grouped));
    assert!(canvas.redo());
    assert!(canvas.scene.annotations.iter().find(|a| a.id == grouped).unwrap().has_comment_box);
}

#[test]
fn cons007_resize_authority_preserves_all_handles_and_unbounded_layer_edges() {
    use RedactionResizeHandle::*;
    let initial = Rect::from_min_max(Pos2::new(20.0, 30.0), Pos2::new(80.0, 90.0));
    for (handle, pointer, bounded, unbounded) in [
        (TopLeft, [-20.0, -10.0], [0.0, 0.0, 80.0, 90.0], [-20.0, -10.0, 80.0, 90.0]),
        (Top, [50.0, -10.0], [20.0, 0.0, 80.0, 90.0], [20.0, -10.0, 80.0, 90.0]),
        (TopRight, [120.0, -10.0], [20.0, 0.0, 100.0, 90.0], [20.0, -10.0, 120.0, 90.0]),
        (Right, [120.0, 50.0], [20.0, 30.0, 100.0, 90.0], [20.0, 30.0, 120.0, 90.0]),
        (BottomRight, [120.0, 130.0], [20.0, 30.0, 100.0, 100.0], [20.0, 30.0, 120.0, 130.0]),
        (Bottom, [50.0, 130.0], [20.0, 30.0, 80.0, 100.0], [20.0, 30.0, 80.0, 130.0]),
        (BottomLeft, [-20.0, 130.0], [0.0, 30.0, 80.0, 100.0], [-20.0, 30.0, 80.0, 130.0]),
        (Left, [-20.0, 50.0], [0.0, 30.0, 80.0, 90.0], [-20.0, 30.0, 80.0, 90.0]),
    ] {
        let rect =
            |[x0, y0, x1, y1]: [f32; 4]| Rect::from_min_max(Pos2::new(x0, y0), Pos2::new(x1, y1));
        let pointer = Pos2::new(pointer[0], pointer[1]);
        assert_eq!(
            compute_resized_redaction_rect(initial, handle, pointer, vec2(100.0, 100.0)),
            rect(bounded)
        );
        assert_eq!(compute_resized_pasted_layer_rect(initial, handle, pointer), rect(unbounded));
    }
}

#[test]
fn cons007_annotation_paint_entry_points_preserve_legacy_signatures() {
    type LegacyPainter = fn(
        &egui::Painter,
        &AnnotationItem,
        &ColorImage,
        &CanvasViewport,
        Rect,
        bool,
        bool,
        &SoulSnipPalette,
    );
    let entry_points: [LegacyPainter; 2] = [paint_annotation_item, render_annotation_item];
    let mut canvas = CanvasState::from_color_image(ColorImage::filled([80, 60], Color32::BLUE));
    canvas.add_rectangle(Pos2::new(10.0, 10.0), Pos2::new(50.0, 40.0));
    let palette = SoulSnipPalette::default();
    let bounds = Rect::from_min_size(Pos2::ZERO, vec2(80.0, 60.0));
    let shapes: Vec<_> = entry_points
        .into_iter()
        .map(|paint| {
            let ctx = egui::Context::default();
            ctx.run_ui(egui::RawInput { screen_rect: Some(bounds), ..Default::default() }, |ui| {
                paint(
                    ui.painter(),
                    &canvas.scene.annotations[0],
                    &canvas.raster.image_data,
                    &canvas.viewport,
                    bounds,
                    true,
                    true,
                    &palette,
                )
            })
            .shapes
        })
        .collect();
    assert!(!shapes[0].is_empty());
    assert_eq!(shapes[0], shapes[1]);
}
