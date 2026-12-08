use super::*;

fn roundtrip_recovery(
    canvas: &CanvasState,
    include_clean: bool,
) -> (CanvasState, SmartPngMetadata) {
    let metadata = SmartPngMetadata::from_canvas(canvas, "fractional.png", include_clean).unwrap();
    let bytes = serialize_smart_png(&canvas.bake_redacted_image(), &metadata, "", false).unwrap();
    let mut restored = CanvasState::default();
    let document = restored.import_smart_png(&bytes).unwrap();
    assert_eq!(document.image, canvas.bake_redacted_image());
    (restored, document.metadata)
}

#[test]
fn feat014_fractional_transform_recovery_keeps_gray16_and_matching_bounds_across_saves() {
    for include_clean in [false, true] {
        for mode in [RedactionMode::Blackout, RedactionMode::Pixelate] {
            let mut canvas = CanvasState::new_blank_sketchpad_with_size(64, 64, Color32::BLUE);
            let id = canvas.add_pasted_image_layer(
                &ColorImage::new([2, 1], vec![Color32::BLACK, Color32::WHITE]),
                Some(Pos2::new(10.0, 10.0)),
            );
            assert!(canvas.resize_pasted_image_layer(
                id,
                Rect::from_min_max(Pos2::new(10.25, 10.25), Pos2::new(18.25, 18.25)),
            ));
            let note =
                canvas.add_comment_box(CanvasContextMenuTarget::PastedImageLayer(id)).unwrap();
            canvas.update_annotation_comment(note, "fractional image");
            canvas.add_redaction_with_mode(Pos2::new(30.0, 30.0), Pos2::new(34.0, 34.0), mode, 10);
            let expected = canvas.bake_redacted_image();
            assert_eq!(expected[(12, 11)], Color32::from_gray(16));
            for _ in 0..3 {
                let (restored, metadata) = roundtrip_recovery(&canvas, include_clean);
                assert_eq!(metadata.pasted_layers[0].rect_px, [10.0, 10.0, 19.0, 19.0]);
                assert_eq!(restored.raster.pasted_layers[0].image.size, [9, 9]);
                assert_eq!(restored.bake_redacted_image(), expected);
                assert_eq!(restored.bake_redacted_image()[(12, 11)], Color32::from_gray(16));
                assert_eq!(restored.attached_comment(note).unwrap().text, "fractional image");
                canvas = restored;
            }
        }
    }
}

#[test]
fn feat014_fractional_alpha_recovery_preserves_masks_and_destroys_protected_samples() {
    for include_clean in [false, true] {
        for mode in [RedactionMode::Blackout, RedactionMode::Pixelate] {
            let mut canvas = CanvasState::new_blank_sketchpad_with_size(64, 64, Color32::BLUE);
            let source = ColorImage::new(
                [2, 2],
                vec![
                    Color32::TRANSPARENT,
                    Color32::from_black_alpha(128),
                    Color32::from_black_alpha(128),
                    Color32::TRANSPARENT,
                ],
            );
            let id = canvas.add_pasted_image_layer(&source, Some(Pos2::new(10.0, 10.0)));
            assert!(canvas.resize_pasted_image_layer(
                id,
                Rect::from_min_max(Pos2::new(10.75, 10.5), Pos2::new(19.25, 18.25)),
            ));
            canvas.add_comment_box(CanvasContextMenuTarget::PastedImageLayer(id)).unwrap();
            // Cover every source sample. Moving or enlarging recovery must reveal only the mask.
            let mask = canvas.add_redaction_with_mode(
                Pos2::new(10.0, 10.0),
                Pos2::new(20.0, 19.0),
                mode,
                10,
            );
            // A second, unmasked layer exercises premultiplied alpha outside protected pixels.
            let unmasked = canvas.add_pasted_image_layer(&source, Some(Pos2::new(40.0, 10.0)));
            assert!(canvas.resize_pasted_image_layer(
                unmasked,
                Rect::from_min_max(Pos2::new(40.25, 10.75), Pos2::new(48.75, 18.5)),
            ));
            let expected = canvas.bake_redacted_image();
            let (mut restored, metadata) = roundtrip_recovery(&canvas, include_clean);
            assert_eq!(metadata.pasted_layers[0].rect_px, [10.0, 10.0, 20.0, 19.0]);
            assert_eq!(restored.bake_redacted_image(), expected);
            let safe = restored.raster.pasted_layers[0].image.clone();
            for pixel in &safe.pixels {
                assert_eq!(*pixel, expected[(10, 10)]);
                assert_eq!(pixel.a(), 255);
            }
            let (again, _) = roundtrip_recovery(&restored, include_clean);
            assert_eq!(again.bake_redacted_image(), expected);
            assert!(restored.delete_annotation_by_id(mask));
            assert_eq!(restored.raster.composite_with_pasted_layers(), expected);
            assert!(restored.resize_pasted_image_layer(
                id,
                Rect::from_min_max(Pos2::new(30.0, 30.0), Pos2::new(50.0, 48.0)),
            ));
            assert_eq!(restored.raster.pasted_layers[0].image, safe);
            assert_eq!(
                restored.raster.composite_with_pasted_layers()[(40, 40)],
                expected[(10, 10)]
            );
        }
    }
}

#[test]
fn feat014_unmasked_fractional_recovery_retains_original_source_and_transform() {
    for include_clean in [false, true] {
        let mut canvas = CanvasState::new_blank_sketchpad_with_size(64, 64, Color32::BLUE);
        let source = ColorImage::new([2, 1], vec![Color32::BLACK, Color32::WHITE]);
        let id = canvas.add_pasted_image_layer(&source, Some(Pos2::new(10.0, 10.0)));
        let rect = Rect::from_min_max(Pos2::new(10.25, 11.75), Pos2::new(18.5, 19.5));
        assert!(canvas.resize_pasted_image_layer(id, rect));
        canvas.add_comment_box(CanvasContextMenuTarget::PastedImageLayer(id)).unwrap();
        let (restored, metadata) = roundtrip_recovery(&canvas, include_clean);
        assert_eq!(metadata.pasted_layers[0].rect_px, [10.25, 11.75, 18.5, 19.5]);
        assert_eq!(restored.raster.pasted_layers[0].rect, rect);
        assert_eq!(restored.raster.pasted_layers[0].image, source);
        assert_eq!(restored.bake_redacted_image(), canvas.bake_redacted_image());
    }
}

#[test]
fn feat014_raster_recovery_covers_fractional_edges_negative_origins_and_crop_clipping() {
    use crate::canvas::CanvasRasterSurface;
    use crate::history::PastedImageLayer;
    for (rect, origin, size) in [
        (Rect::from_min_max(Pos2::new(0.5, 0.5), Pos2::new(3.51, 4.51)), [0, 0], [4, 5]),
        (Rect::from_min_max(Pos2::new(-0.75, -1.5), Pos2::new(8.25, 9.5)), [-1, -2], [10, 12]),
    ] {
        let layer = PastedImageLayer::new(
            1,
            rect,
            ColorImage::new(
                [2, 2],
                vec![Color32::BLACK, Color32::WHITE, Color32::TRANSPARENT, Color32::BLACK],
            ),
        );
        assert_eq!(CanvasRasterSurface::pasted_layer_raster_bounds(&layer), (origin, size));
        let mut raster =
            CanvasRasterSurface::from_color_image(ColorImage::filled([8, 8], Color32::BLUE));
        raster.pasted_layers.push(layer.clone());
        let expected = raster.composite_with_pasted_layers();
        let (image, bounds) = CanvasRasterSurface::rasterize_pasted_layer(&layer);
        assert_eq!(image.size, size);
        assert_eq!(bounds.min, Pos2::new(origin[0] as f32, origin[1] as f32));
        raster.pasted_layers[0] = PastedImageLayer::new(1, bounds, image);
        assert_eq!(raster.composite_with_pasted_layers(), expected);
    }
}

#[test]
fn feat013_redacted_layers_restore_without_base_duplicates_or_overlap_capture() {
    let mut canvas = CanvasState::new_blank_sketchpad_with_size(100, 100, Color32::BLUE);
    canvas.paste_subimage(&ColorImage::filled([30, 30], Color32::RED), Some(Pos2::new(10.0, 10.0)));
    let lower = canvas.raster.selected_pasted_layer_id.unwrap();
    let note = canvas.add_comment_box(CanvasContextMenuTarget::PastedImageLayer(lower)).unwrap();
    canvas.update_annotation_comment(note, "lower layer");
    canvas
        .paste_subimage(&ColorImage::filled([30, 30], Color32::GREEN), Some(Pos2::new(20.0, 20.0)));
    canvas.add_redaction_with_mode(
        Pos2::new(10.0, 10.0),
        Pos2::new(15.0, 15.0),
        RedactionMode::Blackout,
        10,
    );
    // Even without an optional clean image request, movable recovery needs a separate base.
    let metadata = SmartPngMetadata::from_canvas(&canvas, "layers.png", false).unwrap();
    assert_eq!(metadata.pasted_layers.len(), 2);
    let bytes = serialize_smart_png(&canvas.bake_redacted_image(), &metadata, "", false).unwrap();
    let doc = parse_smart_png(&bytes).unwrap();
    let mut restored = CanvasState::new(egui::vec2(100.0, 100.0));
    doc.metadata.apply_to_canvas(&mut restored).unwrap();
    assert_eq!(restored.scene.attached_comments()[0].id, note);
    assert_eq!(restored.raster.image_data.pixels[18 * 100 + 18], Color32::BLUE);
    let layer = restored.raster.pasted_layers.iter_mut().find(|layer| layer.id == lower).unwrap();
    assert_eq!(
        layer.image.pixels[15 * 30 + 15],
        Color32::RED,
        "no overlapping green layer in red source"
    );
    assert_eq!(layer.image.pixels[0], Color32::BLACK, "covered source pixels are destroyed");
    layer.rect = layer.rect.translate(egui::vec2(50.0, 50.0));
    let image = restored.raster.composite_with_pasted_layers();
    assert_eq!(
        image.pixels[18 * 100 + 18],
        Color32::BLUE,
        "moving the image leaves its base behind"
    );
    assert_eq!(image.pixels[25 * 100 + 25], Color32::GREEN, "other layer stays independent");
}

#[test]
fn feat013_save_checks_the_same_aggregate_recovery_budget_as_import() {
    // Dimension-only fixtures exercise preflight without allocating large rasters.
    let encoded_header = |width: u32, height: u32| {
        let mut ihdr = width.to_be_bytes().to_vec();
        ihdr.extend_from_slice(&height.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        encode_base64(&encode_png_chunks(&[
            PngChunk::new(*b"IHDR", ihdr),
            PngChunk::new(*b"IEND", vec![]),
        ]))
    };
    let canvas = CanvasState::new(egui::vec2(32.0, 32.0));
    let mut metadata = SmartPngMetadata::from_canvas(&canvas, "budget.png", false).unwrap();
    metadata.clean_png_b64 = Some(encoded_header(6000, 4000));
    metadata.pasted_layers.push(SmartPngPastedLayerRecord {
        id: 10,
        rect_px: [0.0, 0.0, 32.0, 32.0],
        image_png_b64: encoded_header(6000, 4000),
    });
    assert!(matches!(
        metadata.validate_recovery_budget([6000, 4000]),
        Err(SmartPngError::ImportLimitExceeded(_))
    ));
    metadata.clean_png_b64 = Some(encoded_header(8192, 4096));
    metadata.pasted_layers[0].image_png_b64 = encoded_header(8192, 4096);
    assert!(matches!(
        serialize_smart_png(&canvas.raster.image_data, &metadata, "", false),
        Err(SmartPngError::ImportLimitExceeded(_))
    ));
    metadata.pasted_layers[0].image_png_b64 = encoded_header(20, 20);
    assert!(metadata.validate_recovery_budget([32, 32]).is_ok());
}

#[test]
fn feat013_fractional_resized_recovery_uses_raster_samples_and_preserves_mask_appearance() {
    for mode in [RedactionMode::Blackout, RedactionMode::Pixelate] {
        let mut canvas = CanvasState::new_blank_sketchpad_with_size(64, 64, Color32::BLUE);
        let mut source = ColorImage::filled([100, 10], Color32::RED);
        if mode == RedactionMode::Blackout {
            for y in 0..10 {
                source.pixels[y * 100 + 25] = Color32::GREEN;
            }
        }
        let layer = canvas.add_pasted_image_layer(&source, Some(Pos2::new(10.0, 10.0)));
        assert!(canvas.resize_pasted_image_layer(
            layer,
            Rect::from_min_max(Pos2::new(10.0, 10.0), Pos2::new(30.0, 20.0))
        ));
        canvas.add_comment_box(CanvasContextMenuTarget::PastedImageLayer(layer)).unwrap();
        let mask =
            canvas.add_redaction_with_mode(Pos2::new(15.5, 10.0), Pos2::new(25.5, 20.0), mode, 10);
        let before = canvas.bake_redacted_image();
        let metadata = SmartPngMetadata::from_canvas(&canvas, "resized.png", true).unwrap();
        let bytes = serialize_smart_png(&before, &metadata, "", false).unwrap();
        let doc = parse_smart_png(&bytes).unwrap();
        let mut restored = CanvasState::new(egui::vec2(64.0, 64.0));
        doc.metadata.apply_to_canvas(&mut restored).unwrap();
        assert_eq!(
            restored.bake_redacted_image(),
            before,
            "{mode:?} appearance must survive recovery"
        );
        let recovered = &restored.raster.pasted_layers[0].image;
        assert_eq!(recovered.size, [20, 10], "store rendered samples, not hidden source columns");
        let expected = if mode == RedactionMode::Blackout { Color32::BLACK } else { Color32::RED };
        assert_eq!(
            recovered.pixels[5], expected,
            "source column 25 is covered by the rounded mask"
        );
        assert!(!recovered.pixels.contains(&Color32::GREEN));
        assert!(restored.delete_annotation_by_id(mask));
        assert!(restored.resize_pasted_image_layer(
            layer,
            Rect::from_min_max(Pos2::new(10.0, 10.0), Pos2::new(60.0, 20.0))
        ));
        assert!(!restored.raster.composite_with_pasted_layers().pixels.contains(&Color32::GREEN));
    }
}
