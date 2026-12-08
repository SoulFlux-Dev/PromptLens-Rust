use super::*;
use crate::canvas::{CanvasContextMenuTarget, FlattenedImageTarget};
use crate::smart_png::ExportCoordinator;
use egui::{Color32, ColorImage, Pos2, Rect};

#[test]
fn feat013_save_and_quick_copy_preserve_image_and_shape_comments_in_every_mode() {
    for mode in [QuickClipMode::SmartPng, QuickClipMode::Files, QuickClipMode::Path] {
        let (mut canvas, mut margin, mut config, mut clipboard, root) = super::tests::fixture();
        config.set_quick_clip_mode(mode);
        canvas.load_captured_image(ColorImage::filled([1400, 100], Color32::BLUE), None);
        config.image_optimization = ImageOptimizationPreset::Max1280;
        let shape = canvas.add_rectangle(Pos2::new(200.0, 10.0), Pos2::new(250.0, 50.0));
        let image = canvas.add_pasted_image_layer(
            &ColorImage::filled([80, 40], Color32::RED),
            Some(Pos2::new(10.0, 10.0)),
        );
        canvas.resize_pasted_image_layer(
            image,
            Rect::from_min_max(Pos2::new(10.0, 10.0), Pos2::new(60.0, 40.0)),
        );
        canvas.add_pasted_image_layer(
            &ColorImage::filled([15, 15], Color32::GREEN),
            Some(Pos2::new(40.0, 20.0)),
        );
        canvas.add_redaction_with_mode(
            Pos2::new(10.0, 10.0),
            Pos2::new(20.0, 20.0),
            crate::canvas::RedactionMode::Blackout,
            8,
        );
        for target in [
            CanvasContextMenuTarget::PastedImageLayer(image),
            CanvasContextMenuTarget::Annotation(shape),
        ] {
            for text in ["first <note>", "second independent note"] {
                let id = canvas.add_comment_box(target).unwrap();
                assert!(canvas.update_annotation_comment(id, text));
            }
        }
        let notes = canvas.scene.attached_comments().to_vec();
        let expected_image = canvas.bake_redacted_image();
        let before_clipboard = clipboard.latest_snapshot();
        ExportCoordinator::save_review_document(&mut canvas, &mut margin, &config, &mut clipboard)
            .unwrap();
        assert_eq!(clipboard.latest_snapshot(), before_clipboard, "Save alone does not publish");
        let router = crate::config::resolve_portable_paths(&root, Some(&root));
        let copied = ExportCoordinator::execute_quick_copy_export(
            &mut canvas,
            &mut margin,
            &mut config,
            &router,
            &mut clipboard,
        )
        .unwrap();
        assert!(copied.clipboard_receipt.is_some());
        let catalog = canvas.review_workspace.as_ref().unwrap().catalog_path().unwrap();
        let meta = &canvas.review_workspace.as_ref().unwrap().active().unwrap().metadata;
        assert!(meta.clean_png_b64.is_none() && meta.pasted_layers.is_empty());
        assert_eq!(meta.flattened_image_targets.len(), 2);
        assert_eq!(meta.attached_comments, notes);
        let smart_path = canvas.review_workspace.as_ref().unwrap().active_smart_png().unwrap().0;
        let standalone = smart_png::parse_smart_png(&fs::read(&smart_path).unwrap()).unwrap();
        let mut imported = CanvasState::from_color_image(standalone.image.clone());
        standalone.metadata.apply_to_canvas(&mut imported).unwrap();
        assert_eq!(imported.scene.attached_comments(), notes);
        assert_eq!(imported.bake_redacted_image(), expected_image);
        let workspace = canvas.review_workspace.as_ref().unwrap();
        let markdown_path = workspace.owned(&workspace.active().unwrap().markdown_name()).unwrap();
        let markdown = fs::read_to_string(markdown_path).unwrap();
        assert_eq!(markdown.matches("first &lt;note&gt;").count(), 2);
        assert_eq!(markdown.matches("second independent note").count(), 2);
        let mut reopened = open_managed(&catalog).unwrap().unwrap();
        assert!(reopened.raster.pasted_layers.is_empty(), "managed images stay flattened");
        assert_eq!(reopened.bake_redacted_image(), expected_image);
        assert_eq!(reopened.scene.attached_comments(), notes);
        for note in &notes {
            assert!(
                reopened
                    .review_annotations()
                    .iter()
                    .any(|card| card.id == note.id && card.comment == note.text)
            );
            assert!(margin.focus_new_component_comment(&reopened, note.id));
            assert!(reopened.select_comment_target(note.id));
            assert!(reopened.is_comment_target_selected(note.id));
        }
        let bounds = reopened.image_comment_target_rect(image).unwrap();
        assert_eq!(bounds, Rect::from_min_max(Pos2::new(10.0, 10.0), Pos2::new(60.0, 40.0)));
        let scaled = smart_png::manifest_canvas_for_image(&reopened, [700, 50], [0.5, 0.5]);
        assert_eq!(
            scaled.image_comment_target_rect(image).unwrap(),
            Rect::from_min_max(Pos2::new(5.0, 5.0), Pos2::new(30.0, 20.0))
        );
        let viewport = Rect::from_min_size(Pos2::ZERO, reopened.viewport.image_size);
        // Use the uncovered lower-left area, outside the redaction's resize-handle
        // hit slop and the overlapping image. Annotations correctly win those hits.
        let image_point = Pos2::new(bounds.min.x + 18.0, bounds.max.y - 3.0);
        assert!(bounds.contains(image_point));
        assert_eq!(reopened.hit_test_flattened_image_target(image_point), Some(image));
        let position = reopened.viewport.doc_to_screen(image_point, viewport);
        assert_eq!(
            reopened.hit_test_topmost(
                position,
                viewport,
                crate::canvas::DEFAULT_SAME_TOOL_HIT_SLOP
            ),
            None
        );
        assert_eq!(
            reopened.open_context_menu_at(position, viewport),
            Some(CanvasContextMenuTarget::PastedImageLayer(image))
        );
        assert!(reopened.apply_context_menu_command(crate::topbar::TopBarCommand::AddCommentBox));
        let new_id = reopened.scene.attached_comments().last().unwrap().id;
        assert!(new_id > notes.iter().map(|note| note.id).max().unwrap());
        reopened.update_annotation_comment(new_id, "added after reopening");
        ExportCoordinator::save_review_document(
            &mut reopened,
            &mut margin,
            &config,
            &mut clipboard,
        )
        .unwrap();
        let saved_again = open_managed(&catalog).unwrap().unwrap();
        assert_eq!(saved_again.scene.attached_comments().len(), 5);
        assert_eq!(saved_again.bake_redacted_image(), expected_image);
        // Standalone export of the reopened flattened document also retains identities.
        let bytes = reopened.export_smart_png("reopened.png", false).unwrap();
        let standalone = smart_png::parse_smart_png(&bytes).unwrap();
        standalone.metadata.apply_to_canvas(&mut imported).unwrap();
        assert!(imported.raster.pasted_layers.is_empty());
        assert_eq!(imported.scene.attached_comments(), reopened.scene.attached_comments());
        assert_eq!(imported.bake_redacted_image(), expected_image);
    }
}

#[test]
fn feat013_flattened_targets_validate_atomically_and_follow_document_geometry() {
    let mut canvas = CanvasState::from_color_image(ColorImage::filled([80, 60], Color32::BLUE));
    canvas.scene.flattened_image_targets.push(FlattenedImageTarget {
        id: 20,
        rect: Rect::from_min_max(Pos2::new(30.0, 10.0), Pos2::new(50.0, 30.0)),
    });
    canvas.scene.next_annotation_id = 21;
    let note = canvas.add_comment_box(CanvasContextMenuTarget::PastedImageLayer(20)).unwrap();
    let metadata = metadata(&canvas, "flat.png").unwrap();
    let mut restored = CanvasState::from_color_image(canvas.raster.image_data.clone());
    for invalid in 0..4 {
        let mut broken = metadata.clone();
        match invalid {
            0 => broken.flattened_image_targets.clear(),
            1 => broken.flattened_image_targets.push(broken.flattened_image_targets[0].clone()),
            2 => broken.flattened_image_targets[0].rect.max.x = f32::INFINITY,
            _ => broken.flattened_image_targets[0].id = note,
        }
        let before = restored.clone();
        assert!(broken.apply_to_canvas(&mut restored).is_err());
        assert_eq!(restored.scene, before.scene);
        assert_eq!(restored.raster.image_data, before.raster.image_data);
    }
    let parsed = SmartPngMetadata::from_json_str(&metadata.to_json_string()).unwrap();
    parsed.apply_to_canvas(&mut restored).unwrap();
    assert_eq!(restored.scene.attached_comments(), canvas.scene.attached_comments());
    assert!(restored.crop_canvas(Rect::from_min_max(Pos2::new(10.0, 0.0), Pos2::new(70.0, 60.0))));
    assert_eq!(restored.image_comment_target_rect(20).unwrap().min.x, 20.0);
    assert!(restored.splice_vertical_band(20.0, 40.0));
    assert!(restored.scene.flattened_image_targets().is_empty());
    assert!(restored.scene.attached_comments().is_empty());
    assert!(restored.undo());
    assert_eq!(restored.scene.attached_comments()[0].id, note);
    assert!(restored.undo());
    assert_eq!(restored.image_comment_target_rect(20), canvas.image_comment_target_rect(20));
    let mut empty = SmartPngMetadata::from_canvas(
        &CanvasState::new(egui::vec2(16.0, 16.0)),
        "legacy.png",
        false,
    )
    .unwrap();
    let legacy = empty.to_json_string().replace(",\"flattened_image_targets\":[]", "");
    assert!(SmartPngMetadata::from_json_str(&legacy).unwrap().flattened_image_targets.is_empty());
    empty.flattened_image_targets = metadata.flattened_image_targets;
    assert!(empty.apply_to_canvas(&mut restored).is_err(), "bounds outside logical canvas reject");
}
