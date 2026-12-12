#[test]
fn alpha_invalid_destination_preserves_configuration_and_reports_failure() {
    let (mut app, _, _) = fix024_fixture();
    let before = app.config.clone();
    app.set_destination_directory(std::path::PathBuf::from("invalid\nDestination"));
    assert_eq!(app.config, before);
    assert!(app.settings_notice.as_deref().unwrap().starts_with("Destination unchanged:"));
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        let non_utf8 = std::path::PathBuf::from(std::ffi::OsString::from_vec(vec![
            b'/', b't', b'm', b'p', b'/', 0xff,
        ]));
        app.set_destination_directory(non_utf8);
        assert_eq!(app.config, before);
        assert!(app.settings_notice.as_deref().unwrap().starts_with("Destination unchanged:"));
    }
}

#[test]
fn alpha_selected_png_import_preserves_dirty_tab_and_rejects_invalid_file_without_mutation() {
    let (mut app, root, _) = fix024_fixture();
    let original = app.tabs.canvas.clone();
    let selected = root.join("os-screenshot.png");
    let image = egui::ColorImage::filled([17, 11], Color32::GREEN);
    std::fs::write(&selected, crate::smart_png::encode_color_image_to_png(&image).unwrap())
        .unwrap();
    app.open_selected_document_path(
        &selected,
        Rect::from_min_size(Pos2::ZERO, Vec2::new(640.0, 480.0)),
    )
    .unwrap();
    assert_eq!(app.tabs.len(), 2);
    assert_eq!(app.tabs.canvas.raster.image_data, image);
    fix024_assert_document_state(&app.tabs.sessions[0].canvas, &original);
    let imported = app.tabs.canvas.clone();
    let active = app.tabs.active_tab_id();
    let malformed = root.join("invalid.png");
    std::fs::write(&malformed, b"not a PNG").unwrap();
    assert!(app.open_selected_document_path(&malformed, Rect::NOTHING).is_err());
    assert_eq!(app.tabs.len(), 2);
    assert_eq!(app.tabs.active_tab_id(), active);
    fix024_assert_document_state(&app.tabs.canvas, &imported);
    for (keyword, payload) in [
        (crate::smart_png::CHUNK_STATE_ITXT, "{invalid JSON"),
        (crate::smart_png::CHUNK_VERSION, "1"),
    ] {
        let raw = crate::smart_png::encode_color_image_to_png(&image).unwrap();
        let mut chunks = crate::smart_png::iter_png_chunks_crc_verified(&raw).unwrap();
        chunks.insert(
            chunks.len() - 1,
            crate::smart_png::build_itxt_chunk(keyword, payload, false).unwrap(),
        );
        std::fs::write(&malformed, crate::smart_png::encode_png_chunks(&chunks)).unwrap();
        assert!(app.open_selected_document_path(&malformed, Rect::NOTHING).is_err());
        assert_eq!(app.tabs.len(), 2);
        assert_eq!(app.tabs.active_tab_id(), active);
        fix024_assert_document_state(&app.tabs.canvas, &imported);
    }
}

#[test]
fn alpha_bundle_copy_uses_files_without_changing_saved_clipboard_preference() {
    let (mut app, _, _) = fix024_fixture();
    app.config.set_quick_clip_mode(crate::config::QuickClipMode::Path);
    let receipt = app.copy_prompt_bundle_as_files().unwrap();
    assert_eq!(receipt.clip_mode, crate::config::QuickClipMode::Files);
    assert!(receipt.saved_png_path.is_file());
    assert!(receipt.saved_md_path.unwrap().is_file());
    assert_eq!(app.clipboard.latest_snapshot().verify_file_drop(2).unwrap().file_paths.len(), 2);
    assert_eq!(app.config.quick_clip_mode(), crate::config::QuickClipMode::Path);
}

#[test]
fn alpha_close_without_tray_quits_for_every_saved_close_policy() {
    for requested in [
        WindowCloseBehavior::Ask,
        WindowCloseBehavior::KeepRunningInTray,
        WindowCloseBehavior::QuitApplication,
    ] {
        assert_eq!(
            effective_window_close_behavior(requested, false),
            WindowCloseBehavior::QuitApplication
        );
        assert_eq!(effective_window_close_behavior(requested, true), requested);
    }
}

#[test]
fn feat011_image_update_ui_survives_history_eviction_and_blocks_recording_or_drag_transitions() {
    let (mut app, _, ctx) = fix024_fixture();
    app.execute_quick_copy_export().unwrap();
    for index in 0..70 {
        app.tabs.canvas.update_overview_notes(format!("Note {index}"));
    }
    assert_eq!(app.tabs.canvas.history.undo_count(), 64);
    app.refresh_review_image_status();
    assert!(!app.tabs.review_margin.review_image_update_required);
    let revision = app.tabs.canvas.history.change_revision();
    app.tabs
        .canvas
        .paste_replace_canvas_image(egui::ColorImage::filled([32, 24], Color32::GREEN), None);
    assert_eq!(app.tabs.canvas.history.undo_count(), 64);
    assert!(app.tabs.canvas.history.change_revision() > revision);
    app.refresh_review_image_status();
    assert!(app.tabs.review_margin.review_image_update_required);
    let session = app.tabs.active_session_mut();
    session.voice_memo = VoiceMemoState::with_simulated_backend();
    session
        .voice_memo
        .apply_action(VoiceMemoAction::StartRecording { annotation_id: None }, &mut session.canvas);
    session
        .review_margin
        .review_document_actions
        .push(crate::review_documents::ReviewDocumentAction::Create);
    app.process_review_document_actions(&ctx);
    assert_eq!(app.tabs.canvas.review_workspace.as_ref().unwrap().documents.len(), 1);
    assert!(app.export_notice.as_deref().unwrap().contains("Finish recording"));
    app.tabs.voice_memo.stop_all_streams();
    app.tabs.canvas.drag_mode = Some(crate::canvas::CanvasDragMode::CreatingRectangle {
        start_doc: Pos2::ZERO,
        current_doc: Pos2::new(2.0, 2.0),
    });
    app.tabs
        .review_margin
        .review_document_actions
        .push(crate::review_documents::ReviewDocumentAction::UpdateImage);
    app.process_review_document_actions(&ctx);
    assert!(app.tabs.canvas.drag_mode.is_some());
    assert_eq!(app.tabs.canvas.review_workspace.as_ref().unwrap().selected, Some(1));
}

#[test]
fn feat011_new_capture_keeps_old_catalog_and_refuses_to_replace_edits_on_conflict() {
    let (mut app, _, ctx) = fix024_fixture();
    app.execute_quick_copy_export().unwrap();
    let catalog = app.tabs.canvas.review_workspace.as_ref().unwrap().catalog_path().unwrap();
    let original_catalog = std::fs::read(&catalog).unwrap();
    app.tabs.canvas.update_overview_notes("Retain before new capture");
    std::fs::write(&catalog, b"Externally changed catalog").unwrap();
    app.execute_single_topbar_command(
        &ctx,
        TopBarCommand::NewCapture,
        Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0)),
    );
    assert_eq!(app.tabs.len(), 2);
    assert_eq!(app.tabs.active_tab_index, 0);
    assert!(app.tabs.sessions[1].canvas.document_name.starts_with("Pending capture"));
    assert_eq!(app.tabs.canvas.overview_notes, "Retain before new capture");
    assert!(app.tabs.review_margin.review_document_error.as_deref().unwrap().contains("Conflict"));
    std::fs::write(&catalog, original_catalog).unwrap();
    assert!(app.tabs.switch_to_tab(1, &mut app.chrome, &mut app.config));
    assert_eq!(app.tabs.len(), 2);
    assert!(app.tabs.canvas.review_workspace.is_none());
    assert_eq!(app.tabs.sessions[0].canvas.overview_notes, "Retain before new capture");
    assert!(
        crate::review_documents::open_managed(&catalog)
            .unwrap()
            .unwrap()
            .overview_notes
            .contains("Retain before new capture")
    );
}
#[test]
fn feat011_tab_activation_restores_each_managed_output_configuration() {
    let (mut app, _, _) = fix024_fixture();
    app.config.composite_export = false;
    app.config.image_optimization = crate::config::ImageOptimizationPreset::Original;
    app.execute_quick_copy_export().unwrap();
    let second = CanvasState::from_color_image(egui::ColorImage::filled([20, 12], Color32::BLUE));
    app.tabs.open_new_tab_with_canvas(second, None, &mut app.chrome, &mut app.config);
    app.config.composite_export = true;
    app.config.image_optimization = crate::config::ImageOptimizationPreset::Max1280;
    app.execute_quick_copy_export().unwrap();
    assert!(app.tabs.switch_to_tab(0, &mut app.chrome, &mut app.config));
    assert!(!app.config.composite_export);
    assert_eq!(app.config.image_optimization, crate::config::ImageOptimizationPreset::Original);
    app.execute_quick_copy_export().unwrap();
    assert!(app.tabs.switch_to_tab(1, &mut app.chrome, &mut app.config));
    assert!(app.config.composite_export);
    assert_eq!(app.config.image_optimization, crate::config::ImageOptimizationPreset::Max1280);
    app.execute_quick_copy_export().unwrap();
}

#[test]
fn feat011_failed_capture_activation_retains_pixels_in_visible_tab_without_copying_old_image() {
    let (mut app, _, ctx) = fix024_fixture();
    app.execute_quick_copy_export().unwrap();
    let snapshot = app.clipboard.latest_snapshot();
    let catalog = app.tabs.canvas.review_workspace.as_ref().unwrap().catalog_path().unwrap();
    let bytes = std::fs::read(&catalog).unwrap();
    std::fs::write(&catalog, b"{conflicted").unwrap();
    app.config.open_window_after_capture = false;
    app.apply_snip_outcome(
        &ctx,
        SnipOverlayOutcome::Committed {
            cropped_image: egui::ColorImage::filled([17, 11], Color32::GREEN),
            region: crate::capture::CropRegion {
                x: 0,
                y: 0,
                width: 17,
                height: 11,
                monitor_id: Some(1),
            },
            routing_target: CaptureRoutingTarget::AnnotateInStudio,
        },
    );
    assert_eq!(app.tabs.active_tab_index, 0);
    assert_eq!(app.tabs.len(), 2);
    assert_eq!(app.tabs.sessions[1].canvas.bake_redacted_image().size, [17, 11]);
    assert_eq!(app.tabs.sessions[1].canvas.bake_redacted_image().pixels[0], Color32::GREEN);
    assert_eq!(app.clipboard.latest_snapshot(), snapshot);
    assert!(app.export_notice.as_deref().unwrap().contains("Pending capture tab"));
    std::fs::write(&catalog, bytes).unwrap();
    assert!(app.tabs.switch_to_tab(1, &mut app.chrome, &mut app.config));
    assert_eq!(app.tabs.canvas.bake_redacted_image().pixels[0], Color32::GREEN);
}

fn ux026_trigger_main_copy(app: &mut SoulSnipApp, ctx: &egui::Context) {
    let session = app.tabs.active_session_mut();
    session.review_margin.apply_action(
        crate::review_margin::ReviewMarginAction::TriggerQuickCopy,
        &mut session.canvas,
    );
    app.process_pending_review_exports(ctx);
}

fn ux026_trigger_prompt_only(app: &mut SoulSnipApp, ctx: &egui::Context) {
    let session = app.tabs.active_session_mut();
    session.review_margin.apply_action(
        crate::review_margin::ReviewMarginAction::TriggerPromptCopy,
        &mut session.canvas,
    );
    app.process_pending_review_exports(ctx);
}

#[test]
fn ux026_smartpng_is_one_original_resolution_editable_redacted_attachment() {
    let (mut app, _, ctx) = fix024_fixture();
    app.tabs.canvas.load_captured_image(egui::ColorImage::filled([1800, 48], Color32::RED), None);
    app.tabs.canvas.update_overview_notes("Original review");
    let annotation = app.tabs.canvas.add_rectangle(Pos2::new(100.0, 10.0), Pos2::new(300.0, 30.0));
    app.tabs.canvas.add_redaction_with_mode(
        Pos2::ZERO,
        Pos2::new(10.0, 10.0),
        crate::canvas::RedactionMode::Blackout,
        8,
    );
    app.config.set_quick_clip_mode(crate::config::QuickClipMode::SmartPng);
    app.config.composite_export = true;
    app.config.image_optimization = crate::config::ImageOptimizationPreset::Max1600;
    app.execute_single_topbar_command(&ctx, TopBarCommand::SaveDocument, Rect::NOTHING);
    let editable_path = app.tabs.canvas.last_saved_path.clone().unwrap();
    app.tabs.canvas.update_annotation_comment(annotation, "Updated comment");
    let before = app.tabs.canvas.clone();
    ux026_trigger_main_copy(&mut app, &ctx);
    let receipt = app.tabs.review_margin.last_quick_copy_receipt.as_ref().unwrap();
    assert_eq!(receipt.exported_dimensions, [1800, 48]);
    assert!(!receipt.composite_export);
    assert_eq!(receipt.image_optimization, crate::config::ImageOptimizationPreset::Original);
    assert!(receipt.saved_md_path.is_none());
    assert_eq!(receipt.saved_png_path, editable_path);
    assert_eq!(
        app.clipboard.latest_snapshot().verify_file_drop(1).unwrap().file_paths,
        vec![crate::config::strip_verbatim_prefix(&receipt.saved_png_path)]
    );
    let bytes = std::fs::read(&receipt.saved_png_path).unwrap();
    let doc = crate::smart_png::parse_smart_png(&bytes).unwrap();
    assert_eq!(doc.image.size, [1800, 48]);
    assert_eq!(doc.image.pixels[0], Color32::BLACK);
    assert_eq!(
        doc.metadata.annotations.iter().find(|row| row.id == annotation).unwrap().comment,
        "Updated comment"
    );
    assert!(doc.manifest_md.unwrap().contains("Updated comment"));
    let clean = crate::smart_png::decode_color_image_from_png(
        &crate::smart_png::decode_base64(doc.metadata.clean_png_b64.as_ref().unwrap()).unwrap(),
    )
    .unwrap();
    assert_eq!(clean.pixels[0], Color32::BLACK);
    fix024_assert_document_state(&app.tabs.canvas, &before);
    assert!(app.export_notice.as_deref().unwrap().starts_with("Copied SmartPNG:"));
}

#[test]
fn ux026_files_attach_clean_png_and_markdown_with_scaled_rebased_coordinates() {
    let (mut app, _, ctx) = fix024_fixture();
    app.tabs.canvas.load_captured_image(egui::ColorImage::filled([1800, 900], Color32::BLUE), None);
    app.tabs.canvas.add_pasted_image_layer(
        &egui::ColorImage::filled([30, 12], Color32::RED),
        Some(Pos2::new(4.0, 4.0)),
    );
    assert!(
        app.tabs
            .canvas
            .crop_canvas(Rect::from_min_max(Pos2::new(20.0, 0.0), Pos2::new(1800.0, 900.0)))
    );
    let id = app.tabs.canvas.add_rectangle(Pos2::new(100.0, 100.0), Pos2::new(500.0, 300.0));
    app.tabs.canvas.update_annotation_comment(id, "Scaled target");
    // Match the managed document name before checking that export preserves edits.
    app.tabs.active_session_mut().rename("Layout review").unwrap();
    let before = app.tabs.canvas.clone();
    app.config.set_quick_clip_mode(crate::config::QuickClipMode::Files);
    app.config.composite_export = true;
    app.config.image_optimization = crate::config::ImageOptimizationPreset::Max1280;
    ux026_trigger_main_copy(&mut app, &ctx);
    let files = app.clipboard.latest_snapshot().verify_file_drop(2).unwrap().file_paths;
    let bytes = std::fs::read(&files[0]).unwrap();
    let image = crate::smart_png::decode_color_image_from_png(&bytes).unwrap();
    assert_eq!(image.size[0], 1280);
    assert!(!crate::smart_png::inspect_smart_png_container(&bytes).unwrap().has_state_itxt);
    let manifest =
        app.tabs.review_margin.last_exported_manifest.as_ref().unwrap().manifest().unwrap();
    assert_eq!([manifest.image_width as usize, manifest.image_height as usize], image.size);
    let scale = app.tabs.review_margin.last_export_identity.as_ref().unwrap().coordinate_scale;
    let row = manifest.rows.iter().find(|row| row.annotation_id == id).unwrap();
    assert_eq!(
        row.coords_px,
        [
            (116.0 * scale[0]).round() as i32,
            (100.0 * scale[1]).round() as i32,
            (516.0 * scale[0]).round() as i32,
            (300.0 * scale[1]).round() as i32
        ]
    );
    let text = std::fs::read_to_string(&files[1]).unwrap();
    assert!(text.contains("Scaled target"));
    assert!(text.contains(files[0].file_name().unwrap().to_str().unwrap()));
    assert!(app.clipboard.read_plain_text().is_none());
    fix024_assert_document_state(&app.tabs.canvas, &before);
    assert!(app.export_notice.as_deref().unwrap().starts_with("Copied PNG and Markdown:"));
}

#[test]
fn ux026_path_is_only_markdown_with_notes_or_image_without_notes() {
    for notes in [false, true] {
        let (mut app, _, ctx) = fix024_fixture();
        app.config.set_quick_clip_mode(crate::config::QuickClipMode::Path);
        app.config.prefer_markdown_path_when_notes_exist = false;
        if !notes {
            app.tabs.canvas.update_overview_notes("");
        }
        app.tabs.canvas.add_rectangle(Pos2::new(2.0, 2.0), Pos2::new(12.0, 10.0));
        ux026_trigger_main_copy(&mut app, &ctx);
        let snapshot = app.clipboard.latest_snapshot();
        snapshot.verify_for_mode(crate::config::QuickSnipClipboardMode::Path).unwrap();
        assert!(snapshot.file_drop.is_none() && !snapshot.has_cf_hdrop);
        let receipt = app.tabs.review_margin.last_quick_copy_receipt.as_ref().unwrap();
        let target = if notes {
            receipt.saved_md_path.as_ref().unwrap()
        } else {
            assert!(receipt.saved_md_path.is_none());
            &receipt.saved_png_path
        };
        assert!(target.is_absolute() && target.is_file());
        assert_eq!(
            snapshot.plain_text.unwrap(),
            crate::clipboard::normalize_clean_clipboard_path(target).unwrap()
        );
    }
}

#[test]
fn ux026_prompt_only_reuses_export_name_and_allows_metadata_updates_but_rejects_changed_pixels() {
    let (mut app, _, ctx) = fix024_fixture();
    app.config.set_quick_clip_mode(crate::config::QuickClipMode::Files);
    app.config.image_optimization = crate::config::ImageOptimizationPreset::Original;
    ux026_trigger_main_copy(&mut app, &ctx);
    let exported =
        app.tabs.review_margin.last_quick_copy_receipt.as_ref().unwrap().saved_png_path.clone();
    app.tabs.review_margin.export_base_name = "Unexported new name".into();
    app.tabs.canvas.update_overview_notes("Updated dictated notes");
    let id = app.tabs.canvas.add_rectangle(Pos2::new(2.0, 3.0), Pos2::new(12.0, 13.0));
    app.tabs.canvas.update_annotation_comment(id, "Follow-up target");
    ux026_trigger_prompt_only(&mut app, &ctx);
    let snapshot = app.clipboard.latest_snapshot();
    snapshot.verify_for_mode(crate::config::QuickSnipClipboardMode::Path).unwrap();
    let text = snapshot.plain_text.as_deref().unwrap();
    assert!(text.starts_with(&format!(
        "Refer to image {} (32x24 px)",
        exported.file_name().unwrap().to_str().unwrap()
    )));
    assert!(text.contains("Updated dictated notes") && text.contains("Follow-up target"));
    assert!(text.contains("(2, 3) -> (12, 13)"));
    assert!(!text.contains("Unexported new name"));
    assert!(
        snapshot.file_drop.is_none()
            && snapshot.png_bytes.is_none()
            && snapshot.cf_dib_bytes.is_none()
    );
    app.tabs
        .canvas
        .paste_replace_canvas_image(egui::ColorImage::filled([32, 24], Color32::GREEN), None);
    ux026_trigger_prompt_only(&mut app, &ctx);
    assert!(app.export_notice.as_deref().unwrap().to_lowercase().contains("image changed"));
    assert_eq!(app.clipboard.latest_snapshot(), snapshot);
}

#[test]
fn ux026_prompt_only_uses_saved_image_fallback_and_never_another_tabs_identity() {
    let (mut app, _, ctx) = fix024_fixture();
    ux026_trigger_prompt_only(&mut app, &ctx);
    assert!(app.export_notice.as_deref().unwrap().contains("Export this tab's image first"));
    assert!(app.clipboard.latest_snapshot().plain_text.is_none());
    app.execute_single_topbar_command(&ctx, TopBarCommand::SaveDocument, Rect::NOTHING);
    let saved = app.tabs.canvas.last_saved_path.clone().unwrap();
    app.tabs.canvas.update_overview_notes("Saved-image follow-up");
    ux026_trigger_prompt_only(&mut app, &ctx);
    assert!(
        app.clipboard
            .read_plain_text()
            .unwrap()
            .contains(saved.file_name().unwrap().to_str().unwrap())
    );
    let first_snapshot = app.clipboard.latest_snapshot();
    app.tabs.open_new_tab_with_canvas(
        CanvasState::from_color_image(egui::ColorImage::filled([9, 7], Color32::GREEN)),
        None,
        &mut app.chrome,
        &mut app.config,
    );
    ux026_trigger_prompt_only(&mut app, &ctx);
    assert!(app.export_notice.as_deref().unwrap().contains("Export this tab's image first"));
    assert_eq!(app.clipboard.latest_snapshot(), first_snapshot);
    assert!(app.tabs.switch_to_tab(0, &mut app.chrome, &mut app.config));
    ux026_trigger_prompt_only(&mut app, &ctx);
    assert!(app.clipboard.read_plain_text().unwrap().contains("Saved-image follow-up"));
}
fn fix024_fixture() -> (SoulSnipApp, std::path::PathBuf, egui::Context) {
    let nonce =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let root = std::env::temp_dir().join(format!("soulsnip_fix024_{}_{nonce}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let mut app = SoulSnipApp {
        path_router: resolve_portable_paths(&root, Some(&root)),
        ..Default::default()
    };
    app.config.save_directory = root.join("images");
    app.config.export_directory = root.join("manifests");
    app.config.auto_copy_on_save = false;
    app.tabs.canvas.load_captured_image(
        egui::ColorImage::filled([32, 24], Color32::from_rgb(212, 83, 45)),
        None,
    );
    app.tabs.canvas.update_overview_notes("Review the layout");
    app.tabs.review_margin.export_base_name = "Layout review".into();
    (app, root, egui::Context::default())
}

fn fix024_assert_document_state(actual: &CanvasState, expected: &CanvasState) {
    assert_eq!(actual.scene, expected.scene);
    assert_eq!(actual.raster.image_data, expected.raster.image_data);
    assert_eq!(actual.raster.base_image_data, expected.raster.base_image_data);
    assert_eq!(actual.raster.base_image_offset, expected.raster.base_image_offset);
    assert_eq!(actual.raster.pasted_layers, expected.raster.pasted_layers);
    assert_eq!(actual.viewport.image_size, expected.viewport.image_size);
    assert_eq!(actual.selection_rect_doc, expected.selection_rect_doc);
    assert_eq!(actual.raster.selected_pasted_layer_id, expected.raster.selected_pasted_layer_id);
    assert_eq!(actual.history, expected.history);
    assert_eq!(actual.is_dirty, expected.is_dirty);
    assert_eq!(actual.document_name, expected.document_name);
    assert_eq!(actual.last_saved_path, expected.last_saved_path);
    assert_eq!(actual.last_saved_smart_png, expected.last_saved_smart_png);
}

fn fix024_crop_through_layer(canvas: &mut CanvasState) -> crate::canvas::AnnotationId {
    canvas.load_captured_image(egui::ColorImage::filled([80, 24], Color32::BLUE), None);
    let layer = canvas.add_pasted_image_layer(
        &egui::ColorImage::filled([30, 12], Color32::RED),
        Some(Pos2::new(4.0, 4.0)),
    );
    assert!(canvas.crop_canvas(Rect::from_min_max(Pos2::new(20.0, 0.0), Pos2::new(70.0, 24.0))));
    assert_eq!(canvas.raster.pasted_layers[0].rect.min.x, -16.0);
    layer
}

#[test]
fn fix024_failed_save_preserves_crop_coordinate_frame_and_undo_redo() {
    let (mut app, root, ctx) = fix024_fixture();
    fix024_crop_through_layer(&mut app.tabs.canvas);
    app.tabs.canvas.add_rectangle(Pos2::new(2.0, 2.0), Pos2::new(10.0, 10.0));
    app.tabs.canvas.update_overview_notes("Review cropped layer");
    assert_eq!(app.tabs.canvas.raster.pasted_layers[0].rect.min.x, -16.0);
    let mut expected = app.tabs.canvas.clone();
    std::fs::write(root.join("blocked"), b"file").unwrap();
    app.config.save_directory = root.join("blocked");
    app.save_as_selection = Some(root.join("output.png"));
    app.execute_single_topbar_command(&ctx, TopBarCommand::SaveDocumentAs, Rect::NOTHING);
    assert!(app.export_notice.as_deref().unwrap().starts_with("Save failed:"));
    fix024_assert_document_state(&app.tabs.canvas, &expected);
    assert!(app.tabs.canvas.undo() && expected.undo());
    fix024_assert_document_state(&app.tabs.canvas, &expected);
    assert!(app.tabs.canvas.redo() && expected.redo());
    fix024_assert_document_state(&app.tabs.canvas, &expected);
}

#[test]
fn fix024_selected_layer_and_region_copy_use_the_bake_coordinate_frame() {
    let (mut app, _, ctx) = fix024_fixture();
    let layer = fix024_crop_through_layer(&mut app.tabs.canvas);
    app.tabs.canvas.add_redaction_with_mode(
        Pos2::new(0.0, 4.0),
        Pos2::new(4.0, 8.0),
        crate::canvas::RedactionMode::Blackout,
        8,
    );
    app.tabs.canvas.raster.selected_pasted_layer_id = Some(layer);
    app.execute_single_topbar_command(&ctx, TopBarCommand::CopyFlattenedImage, Rect::NOTHING);
    let copied = app.clipboard.read_image().unwrap().unwrap();
    assert_eq!(copied.size, [30, 12]);
    assert_eq!(copied.pixels[0], Color32::RED);
    assert_eq!(copied.pixels[16], Color32::BLACK);
    app.tabs.canvas.selection_rect_doc =
        Some(Rect::from_min_max(Pos2::new(-16.0, 4.0), Pos2::new(14.0, 16.0)));
    app.execute_single_topbar_command(&ctx, TopBarCommand::CopyFlattenedImage, Rect::NOTHING);
    assert_eq!(app.clipboard.read_image().unwrap().unwrap(), copied);
}

#[test]
fn fix024_share_copy_preserves_editable_file_and_live_state_without_collisions() {
    for composite in [false, true] {
        let (mut app, root, ctx) = fix024_fixture();
        app.config.composite_export = composite;
        app.config.image_optimization = crate::config::ImageOptimizationPreset::Original;
        app.config.set_quick_clip_mode(crate::config::QuickClipMode::Files);
        app.tabs.canvas.add_rectangle(Pos2::new(2.0, 2.0), Pos2::new(10.0, 10.0));
        let external = root.join("imported-editable.png");
        let original = app.tabs.canvas.export_smart_png("imported-editable.png", false).unwrap();
        std::fs::write(&external, &original).unwrap();
        app.tabs.canvas.last_saved_path = Some(external.clone());
        app.execute_single_topbar_command(&ctx, TopBarCommand::SaveDocument, Rect::NOTHING);
        let editable_path = app.tabs.canvas.last_saved_path.clone().unwrap();
        app.tabs.canvas.update_overview_notes("Unsaved review edit");
        if composite {
            crate::review_documents::transition(
                &mut app.tabs.active_session_mut().canvas,
                &mut app.config,
                "Layout review",
                crate::review_documents::ReviewDocumentAction::UpdateImage,
            )
            .unwrap();
        }
        let expected = app.tabs.canvas.clone();
        ux026_trigger_main_copy(&mut app, &ctx);
        let shared_path =
            app.tabs.review_margin.last_quick_copy_receipt.as_ref().unwrap().saved_png_path.clone();
        assert_ne!(shared_path, editable_path);
        assert!(
            crate::config::strip_verbatim_prefix(&shared_path)
                .starts_with(crate::config::strip_verbatim_prefix(&root.join("images")))
        );
        assert_eq!(std::fs::read(&external).unwrap(), original);
        let managed =
            crate::smart_png::parse_smart_png(&std::fs::read(&editable_path).unwrap()).unwrap();
        assert_eq!(managed.metadata.annotations.len(), 1);
        assert_eq!(managed.metadata.overview_notes, "Unsaved review edit");
        fix024_assert_document_state(&app.tabs.canvas, &expected);
        ux026_trigger_main_copy(&mut app, &ctx);
        assert_eq!(
            app.tabs.review_margin.last_quick_copy_receipt.as_ref().unwrap().saved_png_path,
            shared_path
        );
        assert_eq!(std::fs::read(&external).unwrap(), original);
        fix024_assert_document_state(&app.tabs.canvas, &expected);
    }
}

#[test]
fn fix024_prompt_button_action_copies_text_for_saved_image_in_all_quick_modes() {
    for mode in [
        crate::config::QuickSnipClipboardMode::Path,
        crate::config::QuickSnipClipboardMode::Image,
        crate::config::QuickSnipClipboardMode::Both,
    ] {
        let (mut app, _, ctx) = fix024_fixture();
        app.config.quick_snip_clipboard = mode;
        app.execute_single_topbar_command(&ctx, TopBarCommand::SaveDocument, Rect::NOTHING);
        let session = app.tabs.active_session_mut();
        session.review_margin.apply_action(
            crate::review_margin::ReviewMarginAction::TriggerPromptCopy,
            &mut session.canvas,
        );
        assert!(session.review_margin.prompt_copy_requested);
        assert!(!session.review_margin.quick_copy_requested);
        app.process_pending_review_exports(&ctx);
        app.clipboard
            .latest_snapshot()
            .verify_for_mode(crate::config::QuickSnipClipboardMode::Path)
            .unwrap();
        assert!(app.clipboard.read_plain_text().unwrap().contains("Review the layout"));
        assert!(app.clipboard.read_image().unwrap().is_none());
        assert!(!app.tabs.review_margin.prompt_copy_requested);
        assert_eq!(app.config.quick_snip_clipboard, mode);
    }
}

#[test]
fn fix024_save_dispatch_writes_png_metadata_and_manifest_then_reuses_last_path() {
    let (mut app, root, ctx) = fix024_fixture();
    app.execute_single_topbar_command(&ctx, TopBarCommand::SaveDocument, Rect::NOTHING);
    let path = app.tabs.canvas.last_saved_path.clone().unwrap();
    assert!(
        crate::config::strip_verbatim_prefix(&path)
            .starts_with(crate::config::strip_verbatim_prefix(&root.join("images")))
    );
    let bytes = std::fs::read(&path).unwrap();
    let image = crate::smart_png::decode_color_image_from_png(&bytes).unwrap();
    assert_eq!(image.size, [32, 24]);
    assert_eq!(image.pixels[0], Color32::from_rgb(212, 83, 45));
    let mut reopened = CanvasState::default();
    reopened.import_smart_png(&bytes).unwrap();
    assert_eq!(reopened.overview_notes, "Review the layout");
    assert!(!app.tabs.canvas.is_dirty);
    assert_eq!(app.tabs.canvas.last_saved_path.as_deref(), Some(path.as_path()));
    assert!(path.parent().unwrap().join("review-1.md").is_file());
    app.tabs.canvas.update_overview_notes("Updated review");
    app.tabs.review_margin.export_base_name = "Other name".into();
    app.execute_single_topbar_command(&ctx, TopBarCommand::SaveDocument, Rect::NOTHING);
    reopened.import_smart_png(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(reopened.overview_notes, "Updated review");
    assert!(!root.join("images/Other name.png").exists());
}

#[test]
fn fix024_save_as_uses_injected_path_and_cancellation_keeps_dirty_state() {
    let (mut app, root, ctx) = fix024_fixture();
    let history = app.tabs.canvas.history.clone();
    app.execute_single_topbar_command(&ctx, TopBarCommand::SaveDocumentAs, Rect::NOTHING);
    assert!(app.tabs.canvas.is_dirty);
    assert_eq!(app.tabs.canvas.history, history);
    assert!(app.tabs.canvas.last_saved_path.is_none());
    let path = root.join("chosen.png");
    app.save_as_selection = Some(path.clone());
    app.execute_single_topbar_command(&ctx, TopBarCommand::SaveDocumentAs, Rect::NOTHING);
    assert_eq!(
        crate::smart_png::decode_color_image_from_png(&std::fs::read(&path).unwrap()).unwrap().size,
        [32, 24]
    );
    app.tabs.canvas.update_overview_notes("Unsaved change");
    let history = app.tabs.canvas.history.clone();
    app.execute_single_topbar_command(&ctx, TopBarCommand::SaveDocumentAs, Rect::NOTHING);
    assert!(app.tabs.canvas.is_dirty);
    assert_eq!(app.tabs.canvas.history, history);
    assert_ne!(app.tabs.canvas.last_saved_path.as_deref(), Some(path.as_path()));
    assert!(app.tabs.canvas.review_workspace.is_some());
}

#[test]
fn fix024_failed_png_sidecar_and_clipboard_saves_preserve_dirty_history_and_report_errors() {
    let (mut app, root, ctx) = fix024_fixture();
    std::fs::write(root.join("blocked"), b"file").unwrap();
    app.config.save_directory = root.join("blocked");
    let history = app.tabs.canvas.history.clone();
    app.execute_single_topbar_command(&ctx, TopBarCommand::SaveDocument, Rect::NOTHING);
    assert!(app.tabs.canvas.is_dirty);
    assert_eq!(app.tabs.canvas.history, history);
    assert!(app.tabs.canvas.last_saved_path.is_none());
    assert!(app.export_notice.as_deref().unwrap().starts_with("Save failed:"));
    let (mut app, _, ctx) = fix024_fixture();
    app.config.auto_copy_on_save = true;
    app.clipboard =
        ClipboardPipeline::with_backend(crate::clipboard::ClipboardBackendKind::SimulatedFailure);
    app.execute_single_topbar_command(&ctx, TopBarCommand::SaveDocument, Rect::NOTHING);
    assert!(app.tabs.canvas.last_saved_path.as_ref().unwrap().is_file());
    assert!(
        app.export_notice.as_deref().unwrap().contains("Document saved; clipboard copy failed")
    );
    assert!(!app.tabs.canvas.is_dirty);
}

#[test]
fn fix024_manifest_dispatch_writes_associated_png_and_relative_markdown_link() {
    let (mut app, root, ctx) = fix024_fixture();
    app.execute_single_topbar_command(&ctx, TopBarCommand::ExportMarkdownManifest, Rect::NOTHING);
    let workspace = app.tabs.canvas.review_workspace.as_ref().unwrap();
    let folder = workspace.directory().unwrap();
    let md = std::fs::read_to_string(folder.join("review-1.md")).unwrap();
    assert!(md.contains("Review the layout"));
    assert!(md.contains(&format!("{}-image-1.png", workspace.id)), "{md}");
    let png = std::fs::read(folder.join(format!("{}-image-1.png", workspace.id))).unwrap();
    assert_eq!(crate::smart_png::decode_color_image_from_png(&png).unwrap().size, [32, 24]);
    app.tabs.canvas.update_overview_notes("");
    app.tabs.canvas.last_saved_path = None;
    app.tabs.review_margin.export_base_name = "Empty review".into();
    app.execute_single_topbar_command(&ctx, TopBarCommand::ExportMarkdownManifest, Rect::NOTHING);
    assert!(!root.join("manifests/Empty review.md").exists());
    assert!(!root.join("images/Empty review.png").exists());
}

#[test]
fn fix024_copy_dispatch_publishes_redacted_full_selection_and_prompt_formats() {
    let (mut app, _, ctx) = fix024_fixture();
    app.tabs.canvas.add_redaction_with_mode(
        Pos2::ZERO,
        Pos2::new(8.0, 8.0),
        crate::canvas::RedactionMode::Blackout,
        8,
    );
    app.execute_single_topbar_command(&ctx, TopBarCommand::CopyFlattenedImage, Rect::NOTHING);
    let snapshot = app.clipboard.latest_snapshot();
    assert!(snapshot.cf_dib_bytes.is_some() && snapshot.png_bytes.is_some());
    assert!(snapshot.cf_unicodetext_bytes.is_none());
    let full = app.clipboard.read_image().unwrap().unwrap();
    assert_eq!(full.size, [32, 24]);
    assert_eq!(full.pixels[0], Color32::BLACK);
    app.tabs.canvas.selection_rect_doc =
        Some(Rect::from_min_max(Pos2::ZERO, Pos2::new(12.0, 10.0)));
    app.execute_single_topbar_command(&ctx, TopBarCommand::CopyPromptBundle, Rect::NOTHING);
    let snapshot = app.clipboard.latest_snapshot();
    assert!(
        snapshot.cf_dib_bytes.is_some()
            && snapshot.png_bytes.is_some()
            && snapshot.cf_unicodetext_bytes.is_some()
    );
    assert!(app.clipboard.read_plain_text().unwrap().contains("Review the layout"));
    let selection = app.clipboard.read_image().unwrap().unwrap();
    assert_eq!(selection.size, [12, 10]);
    assert_eq!(selection.pixels[0], Color32::BLACK);
    assert!(app.pending_clipboard_flush);
}

#[test]
fn fix024_copy_failure_is_visible_and_failed_cut_preserves_pixels() {
    let (mut app, _, ctx) = fix024_fixture();
    app.clipboard =
        ClipboardPipeline::with_backend(crate::clipboard::ClipboardBackendKind::SimulatedFailure);
    app.tabs.canvas.selection_rect_doc =
        Some(Rect::from_min_max(Pos2::ZERO, Pos2::new(12.0, 10.0)));
    let before = app.tabs.canvas.bake_redacted_image();
    for command in [
        TopBarCommand::CopyFlattenedImage,
        TopBarCommand::CopyPromptBundle,
        TopBarCommand::CutSelection,
    ] {
        app.execute_single_topbar_command(&ctx, command, Rect::NOTHING);
        assert!(app.export_notice.as_deref().unwrap().starts_with("Copy failed:"));
        assert!(!app.pending_clipboard_flush);
        assert_eq!(app.tabs.canvas.bake_redacted_image(), before);
    }
}

#[test]
fn fix024_save_dispatch_respects_configured_clipboard_modes() {
    for mode in [
        crate::config::QuickSnipClipboardMode::Path,
        crate::config::QuickSnipClipboardMode::Image,
        crate::config::QuickSnipClipboardMode::Both,
    ] {
        let (mut app, root, ctx) = fix024_fixture();
        app.config.auto_copy_on_save = true;
        app.config.quick_snip_clipboard = mode;
        app.config.prefer_markdown_path_when_notes_exist = false;
        app.execute_single_topbar_command(&ctx, TopBarCommand::SaveDocument, Rect::NOTHING);
        assert!(!app.tabs.canvas.is_dirty);
        let saved = app.tabs.canvas.last_saved_path.as_ref().unwrap();
        assert!(saved.is_file());
        assert!(
            crate::config::strip_verbatim_prefix(saved)
                .starts_with(crate::config::strip_verbatim_prefix(&root.join("images")))
        );
        app.clipboard.latest_snapshot().verify_for_mode(mode).unwrap();
        assert!(app.pending_clipboard_flush);
    }
}

#[test]
fn fix024_review_margin_copy_trigger_exports_and_copies_original_or_optimized_composite() {
    for composite in [false, true] {
        let (mut app, root, _) = fix024_fixture();
        app.tabs.canvas.load_captured_image(
            egui::ColorImage::filled([1800, 24], Color32::from_rgb(212, 83, 45)),
            None,
        );
        app.tabs.canvas.update_overview_notes("Review the layout");
        app.config.composite_export = composite;
        app.config.image_optimization = if composite {
            crate::config::ImageOptimizationPreset::Max1280
        } else {
            crate::config::ImageOptimizationPreset::Original
        };
        app.config.quick_snip_clipboard = crate::config::QuickSnipClipboardMode::Both;
        app.config.set_quick_clip_mode(crate::config::QuickClipMode::Files);
        assert!(!app.config.auto_copy_on_save);
        let session = app.tabs.active_session_mut();
        session.review_margin.apply_action(
            crate::review_margin::ReviewMarginAction::TriggerQuickCopy,
            &mut session.canvas,
        );
        assert!(session.review_margin.quick_copy_requested);
        app.process_pending_review_exports(&egui::Context::default());
        assert!(!app.tabs.review_margin.quick_copy_requested);
        let receipt = app.tabs.review_margin.last_quick_copy_receipt.as_ref().unwrap();
        assert!(
            crate::config::strip_verbatim_prefix(&receipt.saved_png_path)
                .starts_with(crate::config::strip_verbatim_prefix(&root.join("images")))
        );
        let disk_image = crate::smart_png::decode_color_image_from_png(
            &std::fs::read(&receipt.saved_png_path).unwrap(),
        )
        .unwrap();
        if composite {
            assert_eq!(disk_image.size[0].max(disk_image.size[1]), 1280);
        } else {
            assert_eq!(disk_image.size, [1800, 24]);
        }
        let files = app.clipboard.latest_snapshot().verify_file_drop(2).unwrap();
        assert_eq!(
            files.file_paths[0],
            crate::config::strip_verbatim_prefix(&receipt.saved_png_path)
        );
        assert!(
            std::fs::read_to_string(&files.file_paths[1]).unwrap().contains("Review the layout")
        );
        assert!(app.clipboard.read_image().unwrap().is_none());
        assert!(app.clipboard.read_plain_text().is_none());
        assert!(receipt.saved_png_path.parent().unwrap().join("review-1.md").is_file());
        assert!(app.pending_clipboard_flush);
        assert!(
            !app.config.auto_copy_on_save,
            "Explicit copy must not change the saved preference"
        );
    }
}

#[test]
fn fix024_review_margin_copy_trigger_reports_clipboard_failure_after_file_export() {
    let (mut app, root, _) = fix024_fixture();
    app.clipboard =
        ClipboardPipeline::with_backend(crate::clipboard::ClipboardBackendKind::SimulatedFailure);
    let session = app.tabs.active_session_mut();
    session.review_margin.apply_action(
        crate::review_margin::ReviewMarginAction::TriggerQuickCopy,
        &mut session.canvas,
    );
    app.process_pending_review_exports(&egui::Context::default());
    assert!(
        app.tabs.canvas.review_workspace.as_ref().unwrap().active_smart_png().unwrap().0.is_file()
    );
    assert!(root.join("images").is_dir());
    assert!(app.export_notice.as_deref().unwrap().contains("clipboard copy failed"));
    assert!(app.tabs.review_margin.last_quick_copy_receipt.is_none());
    assert!(!app.pending_clipboard_flush);
}

#[test]
fn ux025_menu_open_os_close_honors_ask_and_keep_running() {
    for behavior in [WindowCloseBehavior::Ask, WindowCloseBehavior::KeepRunningInTray] {
        for menu in [
            crate::topbar::TopBarMenu::File,
            crate::topbar::TopBarMenu::Edit,
            crate::topbar::TopBarMenu::View,
            crate::topbar::TopBarMenu::Help,
        ] {
            let ctx = egui::Context::default();
            let mut app = SoulSnipApp::default();
            app.config.window_close_behavior = behavior;
            app.chrome.topbar.active_menu = Some(menu);
            let mut input = egui::RawInput::default();
            input
                .viewports
                .entry(egui::ViewportId::ROOT)
                .or_default()
                .events
                .push(egui::ViewportEvent::Close);
            let output =
                ctx.run_ui(input, |_| app.process_shortcuts_and_commands(&ctx, Rect::EVERYTHING));
            let commands = &output.viewport_output[&egui::ViewportId::ROOT].commands;
            assert!(commands.contains(&ViewportCommand::CancelClose));
            assert!(!commands.contains(&ViewportCommand::Close));
            assert_eq!(app.chrome.topbar.active_menu, None);
            assert!(!app.close_confirmed_quit);
            match behavior {
                WindowCloseBehavior::Ask => assert!(app.close_prompt_open),
                WindowCloseBehavior::KeepRunningInTray => {
                    assert_eq!(
                        app.last_close_window_decision,
                        Some(CloseWindowDecision::ParkedInTray)
                    );
                    assert!(app.chrome.state.is_minimized);
                }
                _ => unreachable!(),
            }
        }
    }
}

#[test]
fn ux025_pending_shortcuts_use_active_labels_in_tray_menus_and_close_prompt() {
    let ctx = egui::Context::default();
    let mut app = SoulSnipApp::default();
    app.config.region_hotkey = "Ctrl+Alt+F8".into();
    app.config.window_hotkey = "Alt+F8".into();
    app.config.scroll_hotkey = "Ctrl+Shift+F8".into();
    let saved = app.config.clone();
    let runtime = app.active_runtime_config();
    app.sync_tray_runtime_config();
    assert_eq!(app.tray_daemon.region_hotkey, "F9");
    assert_eq!(app.tray_daemon.window_hotkey, "Alt+F9");
    assert_eq!(app.tray_daemon.scroll_hotkey, "Ctrl+Shift+F9");
    assert!(!app.tray_daemon.tooltip.contains("F8"));
    let mut state = app.chrome.topbar.clone();
    state.active_menu_group = Some(crate::topbar::MenuGroup::Capture);
    let entries = crate::topbar::menu_entries_for_with_config(
        crate::topbar::TopBarMenu::File,
        &state,
        &runtime,
    );
    assert_eq!(
        entries
            .iter()
            .find(|e| e.command == TopBarCommand::StartRegionSnip)
            .unwrap()
            .shortcut
            .as_deref(),
        Some("F9")
    );
    app.request_window_close(&ctx);
    let input = || egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1280.0, 800.0))),
        ..Default::default()
    };
    let _ = ctx.run_ui(input(), |_| {
        app.render_close_confirmation_modal(&ctx, &app.chrome.palette.clone())
    });
    let output = ctx.run_ui(input(), |_| {
        app.render_close_confirmation_modal(&ctx, &app.chrome.palette.clone())
    });
    fn text(shape: &egui::epaint::Shape, found: &mut String) {
        match shape {
            egui::epaint::Shape::Text(text) => found.push_str(text.galley.text()),
            egui::epaint::Shape::Vec(shapes) => {
                for shape in shapes {
                    text(shape, found);
                }
            }
            _ => {}
        }
    }
    let mut rendered = String::new();
    for shape in &output.shapes {
        text(&shape.shape, &mut rendered);
    }
    assert!(rendered.contains("F9"));
    assert!(!rendered.contains("F8"));
    assert_eq!(app.config, saved);
}

#[test]
fn ux025_tab_snip_button_and_tooltip_show_active_not_pending_key() {
    let ctx = egui::Context::default();

    let mut app = SoulSnipApp::default();
    app.hotkey_daemon
        .rebind_hotkey(crate::capture::CaptureMode::RegionSnip, "Ctrl+Alt+F8")
        .unwrap();
    app.config.region_hotkey = "Ctrl+Alt+F7".into();
    let input = |events| egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1280.0, 800.0))),
        events,
        ..Default::default()
    };
    let _ = ctx.run_ui(input(vec![]), |ui| app.render_ui(ui));
    ctx.all_styles_mut(|style| style.interaction.tooltip_delay = 0.0);
    let output = ctx.run_ui(input(vec![]), |ui| app.render_ui(ui));
    fn texts(shape: &egui::epaint::Shape, found: &mut Vec<(String, Rect)>) {
        match shape {
            egui::epaint::Shape::Text(text) => found.push((
                text.galley.text().into(),
                Rect::from_min_size(text.pos, text.galley.size()),
            )),
            egui::epaint::Shape::Vec(shapes) => {
                for shape in shapes {
                    texts(shape, found);
                }
            }
            _ => {}
        }
    }
    let mut rendered = Vec::new();
    for shape in output.shapes {
        texts(&shape.shape, &mut rendered);
    }
    let point = rendered
        .iter()
        .find(|(text, _)| text == "+ Snip (Ctrl+Alt+F8)")
        .expect("active capture shortcut is visible")
        .1
        .center();
    let mut tooltip_text = String::new();
    for _ in 0..3 {
        let output =
            ctx.run_ui(input(vec![egui::Event::PointerMoved(point)]), |ui| app.render_ui(ui));
        let mut rendered = Vec::new();
        for shape in output.shapes {
            texts(&shape.shape, &mut rendered);
        }
        for (text, _) in rendered {
            tooltip_text.push_str(&text);
        }
    }
    assert!(tooltip_text.contains("without closing this window (Ctrl+Alt+F8)"));
    assert!(!tooltip_text.contains("Ctrl+Alt+F7"));
    assert_eq!(app.config.region_hotkey, "Ctrl+Alt+F7");
}

#[test]
fn ux030_review_update_preserves_draft_through_save_and_all_exports() {
    use crate::config::QuickClipMode;
    use crate::review_documents::ReviewDocumentAction;
    for mode in
        [None, Some(QuickClipMode::Path), Some(QuickClipMode::SmartPng), Some(QuickClipMode::Files)]
    {
        let (mut app, root, ctx) = fix024_fixture();
        app.clipboard = ClipboardPipeline::new_simulated();
        app.tabs.review_margin.export_base_name = "Old".into();
        app.save_active_document(None);
        let original = app.tabs.canvas.review_workspace.clone().unwrap();
        assert_eq!(original.display_name.as_deref(), Some("Old"));
        let smart_path = original.active_smart_png().unwrap().0;
        app.tabs.review_margin.export_base_name = "New".into();
        app.tabs
            .canvas
            .paste_replace_canvas_image(egui::ColorImage::filled([32, 24], Color32::BLUE), None);
        app.tabs.review_margin.review_document_actions.push(ReviewDocumentAction::UpdateImage);
        app.process_review_document_actions(&ctx);
        assert!(app.tabs.review_margin.review_document_error.is_none());
        assert_eq!(app.tabs.review_margin.export_base_name, "New");
        if let Some(mode) = mode {
            app.config.set_quick_clip_mode(mode);
            app.execute_quick_copy_export().unwrap();
        } else {
            app.execute_single_topbar_command(&ctx, TopBarCommand::SaveDocument, Rect::NOTHING);
        }
        let saved = app.tabs.canvas.review_workspace.as_ref().unwrap();
        assert_eq!(saved.display_name.as_deref(), Some("New"));
        assert_eq!(saved.id, original.id);
        assert_eq!(saved.selected, original.selected);
        assert_eq!(saved.catalog_path().unwrap(), original.catalog_path().unwrap());
        assert_eq!(saved.active_smart_png().unwrap().0, smart_path);
        let reopened =
            crate::review_documents::open_managed(&saved.catalog_path().unwrap()).unwrap().unwrap();
        assert_eq!(reopened.document_name, "New.png");
        assert_eq!(app.tabs.review_margin.export_base_name, "New");
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn ux030_ordinary_review_transitions_and_failures_preserve_draft() {
    use crate::review_documents::ReviewDocumentAction;
    let (mut app, root, ctx) = fix024_fixture();
    app.clipboard = ClipboardPipeline::new_simulated();
    app.tabs.review_margin.export_base_name = "Old".into();
    app.save_active_document(None);
    app.tabs.review_margin.export_base_name = "New".into();
    for action in [
        ReviewDocumentAction::Create,
        ReviewDocumentAction::Select(1),
        ReviewDocumentAction::Delete(2),
        ReviewDocumentAction::Restore(2),
        ReviewDocumentAction::PreserveCopy,
    ] {
        app.tabs.review_margin.review_document_actions.push(action);
        app.process_review_document_actions(&ctx);
        assert!(app.tabs.review_margin.review_document_error.is_none());
        assert_eq!(app.tabs.review_margin.export_base_name, "New");
    }
    app.tabs.review_margin.review_document_actions.push(ReviewDocumentAction::Select(u32::MAX));
    app.process_review_document_actions(&ctx);
    assert!(app.tabs.review_margin.review_document_error.is_some());
    assert_eq!(app.tabs.review_margin.export_base_name, "New");
    let path = app.tabs.canvas.review_workspace.as_ref().unwrap().catalog_path().unwrap();
    let catalog = std::fs::read(&path).unwrap();
    std::fs::write(&path, b"damaged").unwrap();
    app.tabs.review_margin.review_document_actions.push(ReviewDocumentAction::ReloadSaved);
    app.process_review_document_actions(&ctx);
    assert!(app.tabs.review_margin.review_document_error.is_some());
    assert_eq!(app.tabs.review_margin.export_base_name, "New");
    std::fs::write(path, catalog).unwrap();
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn ux030_review_cleanup_failure_after_commit_preserves_draft() {
    use crate::review_documents::ReviewDocumentAction;
    let (mut app, root, ctx) = fix024_fixture();
    app.clipboard = ClipboardPipeline::new_simulated();
    app.tabs.review_margin.export_base_name = "Old".into();
    app.save_active_document(None);
    app.tabs.review_margin.review_document_actions.push(ReviewDocumentAction::Create);
    app.process_review_document_actions(&ctx);
    assert!(app.tabs.review_margin.review_document_error.is_none());
    let generation = app.tabs.canvas.review_workspace.as_ref().unwrap().generation;
    app.tabs.review_margin.export_base_name = "New".into();
    crate::review_documents::TEST_WRITE_FAILURE
        .with(|fault| *fault.borrow_mut() = Some("review-1.md".into()));
    app.tabs.review_margin.review_document_actions.push(ReviewDocumentAction::Delete(1));
    app.process_review_document_actions(&ctx);
    assert!(
        app.tabs.review_margin.review_document_error.as_deref().unwrap().contains("Document saved")
    );
    let workspace = app.tabs.canvas.review_workspace.as_ref().unwrap();
    assert!(workspace.generation > generation);
    assert!(workspace.documents.iter().find(|doc| doc.id == 1).unwrap().tombstone);
    assert_eq!(app.tabs.review_margin.export_base_name, "New");
    app.save_active_document(None);
    assert_eq!(
        app.tabs.canvas.review_workspace.as_ref().unwrap().display_name.as_deref(),
        Some("New")
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn ux030_explicit_review_reload_and_recovery_restore_saved_name() {
    use crate::review_documents::ReviewDocumentAction;
    for (action, expected) in [
        (ReviewDocumentAction::ReloadSaved, "Current"),
        (ReviewDocumentAction::RecoverPrevious, "Old"),
    ] {
        let (mut app, root, ctx) = fix024_fixture();
        app.clipboard = ClipboardPipeline::new_simulated();
        app.tabs.review_margin.export_base_name = "Old".into();
        app.save_active_document(None);
        app.tabs.active_session_mut().rename("Current").unwrap();
        app.tabs.review_margin.export_base_name = "New".into();
        app.tabs.review_margin.review_document_actions.push(action);
        app.process_review_document_actions(&ctx);
        assert!(app.tabs.review_margin.review_document_error.is_none());
        assert_eq!(app.tabs.review_margin.export_base_name, expected);
        assert_eq!(app.tabs.canvas.document_name, format!("{expected}.png"));
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn ux030_name_field_ctrl_s_and_right_click_delete_require_confirmation() {
    let (mut app, root, ctx) = fix024_fixture();
    app.clipboard = ClipboardPipeline::new_simulated();
    ux025_frame(&mut app, &ctx, vec![]);
    let field = app.tabs.review_margin.layout.last_name_input_rect.unwrap().center();
    ux025_click(&mut app, &ctx, field);
    // Native Windows/Linux input sets both flags. TextEdit selects all via `command`.
    let command = egui::Modifiers { ctrl: true, command: true, ..egui::Modifiers::NONE };
    ux024_frame(&mut app, &ctx, vec![ux025_key(egui::Key::A, command)], command);
    ux024_frame(
        &mut app,
        &ctx,
        vec![egui::Event::Text("Custom image".into())],
        egui::Modifiers::NONE,
    );
    assert_eq!(app.tabs.review_margin.export_base_name, "Custom_image");
    ux024_frame(&mut app, &ctx, vec![ux025_key(egui::Key::S, command)], command);
    assert_eq!(app.tabs.active_session().title(), "Custom_image");
    let workspace = app.tabs.canvas.review_workspace.clone().unwrap();
    let folder = workspace.directory().unwrap().to_path_buf();
    let source = root.join("source.png");
    std::fs::write(&source, b"original source").unwrap();

    fn menu(app: &mut SoulSnipApp, ctx: &egui::Context) {
        ux025_frame(app, ctx, vec![]);
        let tab = app.tabs.sessions[0].tab_rect.unwrap();
        let point = egui::pos2(tab.min.x + 25.0, tab.center().y);
        ux025_frame(app, ctx, vec![egui::Event::PointerMoved(point)]);
        for pressed in [true, false] {
            ux025_frame(
                app,
                ctx,
                vec![egui::Event::PointerButton {
                    pos: point,
                    button: egui::PointerButton::Secondary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
        }
    }
    menu(&mut app, &ctx);
    let rename = ux025_text_center(&mut app, &ctx, "Rename tab...");
    ux025_click(&mut app, &ctx, rename);
    assert!(app.tabs.rename_tab.is_some());
    let cancel = ux025_text_center(&mut app, &ctx, "Cancel");
    ux025_click(&mut app, &ctx, cancel);
    assert!(!app.tabs.tab_action_open());
    for cancel_first in [true, false] {
        menu(&mut app, &ctx);
        let delete = ux025_text_center(&mut app, &ctx, "Delete image folder...");
        ux025_click(&mut app, &ctx, delete);
        assert!(app.tabs.delete_tab.is_some());
        assert!(folder.is_dir());
        // Modal owns Ctrl+W and other underlying editor actions.
        ux025_frame(&mut app, &ctx, vec![ux025_key(egui::Key::W, egui::Modifiers::CTRL)]);
        assert_eq!(app.tabs.canvas.review_workspace.as_ref().unwrap().id, workspace.id);
        let action = ux025_text_center(
            &mut app,
            &ctx,
            if cancel_first { "Cancel" } else { "Delete folder" },
        );
        ux025_click(&mut app, &ctx, action);
        assert_eq!(folder.exists(), cancel_first);
    }
    assert!(app.tabs.canvas.review_workspace.is_none());
    assert_eq!(app.tabs.len(), 1);
    assert_eq!(std::fs::read(source).unwrap(), b"original source");
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn ux030_tab_modals_route_native_close_through_ask_and_tray_policy() {
    for behavior in [WindowCloseBehavior::Ask, WindowCloseBehavior::KeepRunningInTray] {
        for rename in [true, false] {
            let mut app = SoulSnipApp::default();
            app.config.window_close_behavior = behavior;
            let id = app.tabs.active_tab_id();
            if rename {
                app.tabs.rename_tab = Some((id, "Draft".into()));
            } else {
                app.tabs.delete_tab = Some(id);
            }
            let ctx = egui::Context::default();
            let mut input = egui::RawInput::default();
            input
                .viewports
                .entry(egui::ViewportId::ROOT)
                .or_default()
                .events
                .push(egui::ViewportEvent::Close);
            let output =
                ctx.run_ui(input, |_| app.process_shortcuts_and_commands(&ctx, Rect::EVERYTHING));
            let commands = &output.viewport_output[&egui::ViewportId::ROOT].commands;
            assert!(commands.contains(&ViewportCommand::CancelClose));
            assert!(!commands.contains(&ViewportCommand::Close));
            assert!(!app.tabs.tab_action_open());
            assert!(!app.close_confirmed_quit);
            match behavior {
                WindowCloseBehavior::Ask => assert!(app.close_prompt_open),
                WindowCloseBehavior::KeepRunningInTray => assert_eq!(
                    app.last_close_window_decision,
                    Some(CloseWindowDecision::ParkedInTray)
                ),
                _ => unreachable!(),
            }
        }
    }
}

#[test]
fn ux030_partial_cleanup_closes_tabs_and_retries_from_discovered_ticket() {
    let (mut app, root, _) = fix024_fixture();
    app.clipboard = ClipboardPipeline::new_simulated();
    app.save_active_document(None);
    let original =
        app.tabs.canvas.review_workspace.as_ref().unwrap().directory().unwrap().to_path_buf();
    crate::review_documents::ReviewWorkspace::fail_next_deletion_cleanup_for_test();
    app.tabs
        .delete_tab_workspace(app.tabs.active_tab_id(), &mut app.chrome, &mut app.config)
        .unwrap();
    assert!(!original.exists());
    assert!(app.tabs.canvas.review_workspace.is_none());
    assert_eq!(app.tabs.pending_deletions.len(), 1);
    let ticket = app.tabs.pending_deletions[0].ticket.clone();
    // Model a partial cleanup that already removed both catalogs. Recovery uses the outer ticket.
    std::fs::remove_file(ticket.join("contents.soulsnip/catalog.json")).unwrap();
    std::fs::remove_file(ticket.join("contents.soulsnip/catalog.previous.json")).unwrap();
    let source = root.join("source.png");
    std::fs::write(&source, b"source").unwrap();
    // A fresh manager has no in-memory snapshot of the deleted workspace.
    let mut tabs = WorkspaceTabManager::default();
    tabs.discover_pending_deletions(original.parent().unwrap());
    assert_eq!(tabs.pending_deletions.len(), 1);
    tabs.retry_pending_deletions();
    assert!(tabs.pending_deletions.is_empty());
    assert!(!ticket.exists());
    assert_eq!(std::fs::read(source).unwrap(), b"source");
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn ux030_delete_inactive_workspace_closes_its_duplicate_tabs_and_preserves_neighbor() {
    let (mut app, root, ctx) = fix024_fixture();
    app.clipboard = ClipboardPipeline::new_simulated();
    app.save_active_document(None);
    let first_id = app.tabs.active_tab_id();
    app.tabs.active_session_mut().rename("A meaningful name").unwrap();
    let folder =
        app.tabs.canvas.review_workspace.as_ref().unwrap().directory().unwrap().to_path_buf();
    let duplicate = app.tabs.active_session().clone();
    app.tabs.open_new_blank_tab(None, &mut app.chrome, &mut app.config);
    let active_id = app.tabs.active_tab_id();
    let mut duplicate = duplicate;
    duplicate.id = app.tabs.next_tab_id;
    app.tabs.next_tab_id += 1;
    app.tabs.sessions.push(duplicate);
    app.tabs.delete_tab_workspace(first_id, &mut app.chrome, &mut app.config).unwrap();
    assert!(!folder.exists());
    assert_eq!(app.tabs.len(), 1);
    assert_eq!(app.tabs.active_tab_id(), active_id);
    ux025_frame(&mut app, &ctx, vec![]);
    assert!(!folder.exists(), "Drawing must not recreate deleted context");
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn ux030_delete_active_workspace_restores_incoming_export_settings() {
    use crate::config::ImageOptimizationPreset;
    let (mut app, root, _) = fix024_fixture();
    app.clipboard = ClipboardPipeline::new_simulated();
    app.config.composite_export = false;
    app.config.image_optimization = ImageOptimizationPreset::Original;
    app.save_active_document(None);
    let first = app.tabs.active_tab_id();
    let canvas = CanvasState::from_color_image(egui::ColorImage::filled([40, 30], Color32::BLUE));
    let second = app.tabs.open_new_tab_with_canvas(canvas, None, &mut app.chrome, &mut app.config);
    app.tabs.review_margin.export_base_name = "Second".into();
    app.config.composite_export = true;
    app.config.image_optimization = ImageOptimizationPreset::Max1280;
    app.save_active_document(None);
    assert!(app.tabs.canvas.review_workspace.is_some());
    assert!(app.tabs.switch_to_tab_id(first, &mut app.chrome, &mut app.config));
    assert!(!app.config.composite_export);
    assert_eq!(app.config.image_optimization, ImageOptimizationPreset::Original);
    app.tabs.delete_tab_workspace(first, &mut app.chrome, &mut app.config).unwrap();
    assert_eq!(app.tabs.active_tab_id(), second);
    assert!(app.config.composite_export);
    assert_eq!(app.config.image_optimization, ImageOptimizationPreset::Max1280);
    app.save_active_document(None);
    assert!(app.export_notice.as_deref().unwrap().starts_with("Document saved:"));
    app.execute_quick_copy_export().unwrap();
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn unsaved_tab_close_saves_the_clicked_inactive_capture_only_after_success() {
    let (mut app, root, ctx) = fix024_fixture();
    let cached = app.tabs.canvas.export_smart_png("Clipboard.png", false).unwrap();
    app.tabs.canvas.last_saved_smart_png = Some(cached);
    let target = app.tabs.active_tab_id();
    let kept = app.tabs.open_new_blank_tab(None, &mut app.chrome, &mut app.config);
    app.tabs.canvas.update_overview_notes("Notes on the active tab");
    let click_x = |app: &mut SoulSnipApp| {
        ux025_frame(app, &ctx, vec![]);
        let close = app.tabs.sessions[0].close_button_rect.unwrap().center();
        ux025_click(app, &ctx, close);
        assert_eq!(app.tabs.unsaved_close_tab, Some(target));
        assert_eq!(app.tabs.active_tab_id(), kept);
    };
    click_x(&mut app);
    let cancel = ux025_text_center(&mut app, &ctx, "Cancel");
    ux025_click(&mut app, &ctx, cancel);
    assert!(!app.tabs.tab_action_open());
    assert_eq!(app.tabs.len(), 2);

    click_x(&mut app);
    let save_directory = app.config.save_directory.clone();
    let blocked = root.join("blocked");
    std::fs::write(&blocked, b"existing file").unwrap();
    app.config.save_directory = blocked;
    let save = ux025_text_center(&mut app, &ctx, "Save");
    ux025_click(&mut app, &ctx, save);
    assert_eq!(app.tabs.unsaved_close_tab, Some(target));
    assert_eq!(app.tabs.len(), 2);
    assert_eq!(app.tabs.sessions[0].canvas.overview_notes, "Review the layout");
    assert!(app.tabs.tab_action_error.as_deref().unwrap().starts_with("Save failed:"));

    app.config.save_directory = save_directory;
    let save = ux025_text_center(&mut app, &ctx, "Save");
    ux025_click(&mut app, &ctx, save);
    assert!(!app.tabs.tab_action_open());
    assert_eq!(app.tabs.len(), 1);
    assert_eq!(app.tabs.active_tab_id(), kept);
    assert_eq!(app.tabs.canvas.overview_notes, "Notes on the active tab");
    let notice = app.export_notice.as_deref().unwrap();
    let path = std::path::Path::new(notice.strip_prefix("Document saved: ").unwrap());
    let mut reopened = CanvasState::default();
    reopened.import_smart_png_from_file(path).unwrap();
    assert_eq!(reopened.overview_notes, "Review the layout");
    assert_eq!(reopened.raster.image_data.size, [32, 24]);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn unsaved_tab_close_deletes_the_capture_and_saved_images_close_without_a_prompt() {
    let (mut app, root, ctx) = fix024_fixture();
    app.tabs.canvas.load_captured_image(egui::ColorImage::filled([32, 24], Color32::BLUE), None);
    app.tabs.active_session_mut().has_user_content = true;
    ux025_frame(&mut app, &ctx, vec![]);
    app.request_tab_close(0);
    assert_eq!(app.tabs.unsaved_close_tab, Some(app.tabs.active_tab_id()));
    ux025_frame(&mut app, &ctx, vec![]);
    let delete = ux025_text_center(&mut app, &ctx, "Delete");
    ux025_click(&mut app, &ctx, delete);
    assert!(!app.tabs.tab_action_open());
    assert!(!app.tabs.active_tab_is_populated());
    assert!(!app.config.save_directory.exists());

    app.tabs.canvas.load_captured_image(egui::ColorImage::filled([32, 24], Color32::BLUE), None);
    app.tabs.active_session_mut().has_user_content = true;
    let copied = app.execute_quick_copy_export().unwrap();
    assert!(copied.saved_png_path.is_file());
    assert!(app.tabs.canvas.last_saved_path.is_none());
    app.request_tab_close(0);
    assert!(!app.tabs.tab_action_open());
    assert!(!app.tabs.active_tab_is_populated());
    assert!(copied.saved_png_path.is_file());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn unsaved_tab_close_active_save_button_keeps_pointer_input_out_of_canvas() {
    let (mut app, root, ctx) = fix024_fixture();
    ux025_frame(&mut app, &ctx, vec![]);
    let close = app.tabs.active_session().close_button_rect.unwrap().center();
    ux025_click(&mut app, &ctx, close);
    let save = ux025_text_center(&mut app, &ctx, "Save");
    assert!(app.tabs.canvas.viewport.last_viewport_rect.unwrap().contains(save));
    ux025_frame(
        &mut app,
        &ctx,
        vec![
            egui::Event::PointerMoved(save),
            egui::Event::PointerButton {
                pos: save,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    assert!(app.tabs.canvas.drag_mode.is_none());
    ux025_frame(
        &mut app,
        &ctx,
        vec![egui::Event::PointerButton {
            pos: save,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    assert!(!app.tabs.tab_action_open());
    assert!(!app.tabs.active_tab_is_populated());
    assert!(app.export_notice.as_deref().unwrap().starts_with("Document saved: "));
    std::fs::remove_dir_all(root).unwrap();
}

fn ux025_text_center(app: &mut SoulSnipApp, ctx: &egui::Context, label: &str) -> Pos2 {
    fn find(shape: &egui::epaint::Shape, label: &str) -> Option<Pos2> {
        match shape {
            egui::epaint::Shape::Text(text) if text.galley.text() == label => {
                Some(Rect::from_min_size(text.pos, text.galley.size()).center())
            }
            egui::epaint::Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, label)),
            _ => None,
        }
    }
    let output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1280.0, 800.0))),
            ..Default::default()
        },
        |ui| app.render_ui(ui),
    );
    output.shapes.iter().rev().find_map(|shape| find(&shape.shape, label)).expect(label)
}

fn ux025_frame(app: &mut SoulSnipApp, ctx: &egui::Context, events: Vec<egui::Event>) {
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1280.0, 800.0))),
        events,
        ..Default::default()
    };
    let _ = ctx.run_ui(input, |ui| app.render_ui(ui));
}
fn ux025_click(app: &mut SoulSnipApp, ctx: &egui::Context, point: Pos2) {
    for pressed in [true, false] {
        ux025_frame(
            app,
            ctx,
            vec![
                egui::Event::PointerMoved(point),
                egui::Event::PointerButton {
                    pos: point,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
}
fn ux025_key(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }
}

#[test]
fn ux025_settings_actual_edit_cancel_save_reload_and_input_isolation() {
    let root =
        std::env::temp_dir().join(format!("soulsnip-ux025-ui-{}", crate::config::unique_suffix()));
    std::fs::create_dir_all(&root).unwrap();
    let mut app = SoulSnipApp::with_portable_root(&root, Some(&root)).unwrap();
    app.tabs.voice_memo = VoiceMemoState::with_simulated_backend();
    app.config.custom_entries.insert("Custom.TestFlag".into(), "retained".into());
    save_config_to_path(&app.config, &app.path_router.config_file_path).unwrap();
    let old = app.config.clone();
    let old_disk = std::fs::read(&app.path_router.config_file_path).unwrap();
    let ctx = egui::Context::default();
    ux025_frame(&mut app, &ctx, vec![ux025_key(egui::Key::Comma, egui::Modifiers::CTRL)]);
    ux025_frame(&mut app, &ctx, vec![]);
    assert!(app.settings.is_some());
    assert!(app.hotkey_daemon.is_suspended());
    let editor = app.settings.as_ref().unwrap().image_path_rect.unwrap();
    ux025_click(&mut app, &ctx, editor.center());
    ux025_frame(
        &mut app,
        &ctx,
        vec![
            ux025_key(egui::Key::A, egui::Modifiers::CTRL),
            egui::Event::Text(root.join("changed").display().to_string()),
        ],
    );
    assert!(app.settings.as_ref().unwrap().image_directory.contains("changed"));
    let tool = app.chrome.topbar.active_tool;
    let tabs = app.tabs.len();
    ux025_frame(
        &mut app,
        &ctx,
        vec![
            egui::Event::Text(" V H ".into()),
            ux025_key(egui::Key::Space, egui::Modifiers::NONE),
            ux025_key(egui::Key::V, egui::Modifiers::NONE),
            ux025_key(egui::Key::H, egui::Modifiers::NONE),
            ux025_key(egui::Key::F9, egui::Modifiers::NONE),
            ux025_key(egui::Key::Tab, egui::Modifiers::CTRL),
        ],
    );
    assert_eq!(app.chrome.topbar.active_tool, tool);
    assert_eq!(app.tabs.len(), tabs);
    assert!(!app.snip_overlay.is_active());
    let cancel = app.settings.as_ref().unwrap().cancel_rect.unwrap();
    ux025_click(&mut app, &ctx, cancel.center());
    assert!(app.settings.is_none());
    assert_eq!(app.config, old);
    assert_eq!(std::fs::read(&app.path_router.config_file_path).unwrap(), old_disk);
    assert!(!app.hotkey_daemon.is_suspended());
    ux025_frame(&mut app, &ctx, vec![ux025_key(egui::Key::Comma, egui::Modifiers::CTRL)]);
    ux025_frame(&mut app, &ctx, vec![]);
    {
        let draft = app.settings.as_mut().unwrap();
        draft.image_directory = root.join("new images").display().to_string();
        draft.keep_together = true;
        draft.draft.region_hotkey = "ctrl+alt+f8".into();
        draft.draft.auto_copy_on_save = false;
    }
    ux025_frame(&mut app, &ctx, vec![]);
    let save = app.settings.as_ref().unwrap().save_rect.unwrap();
    ux025_click(&mut app, &ctx, save.center());
    assert!(app.settings.is_none(), "{:?}", app.settings.as_ref().and_then(|s| s.error.as_ref()));
    let reloaded = crate::config::load_config_from_path(&app.path_router.config_file_path).unwrap();
    assert_eq!(reloaded, app.config);
    assert_eq!(app.config.save_directory, app.config.export_directory);
    assert_eq!(app.config.region_hotkey, "Ctrl+Alt+F8");
    assert_eq!(app.hotkey_daemon.config.region_snip_base_key, "F9");
    assert!(app.settings_notice.as_ref().unwrap().contains("Restart"));
    assert_eq!(app.config.custom_entries, old.custom_entries);
    assert!(!ctx.egui_wants_keyboard_input());
    app.chrome.topbar.active_menu = Some(crate::topbar::TopBarMenu::Edit);
    ux025_frame(&mut app, &ctx, vec![]);
    ux025_frame(&mut app, &ctx, vec![]);
    let settings_row = app
        .chrome
        .topbar
        .last_dropdown_rows
        .iter()
        .find(|row| row.label == "Settings...")
        .unwrap()
        .label_rect;
    ux025_click(&mut app, &ctx, settings_row.center());
    assert!(app.settings.is_some());
    app.cancel_settings(&ctx);
    ux025_frame(&mut app, &ctx, vec![]);
    let folder = app.tabs.review_margin.layout.last_browse_folder_button_rect.unwrap();
    ux025_click(&mut app, &ctx, folder.center());
    assert_eq!(app.settings.as_ref().unwrap().section, crate::settings::SettingsSection::Files);
    app.cancel_settings(&ctx);

    assert!(root.starts_with(std::env::temp_dir()));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn ux025_settings_failure_conflict_and_escape_keep_live_and_disk() {
    let root = std::env::temp_dir()
        .join(format!("soulsnip-ux025-fail-{}", crate::config::unique_suffix()));
    std::fs::create_dir_all(&root).unwrap();
    let mut app = SoulSnipApp::with_portable_root(&root, Some(&root)).unwrap();
    app.tabs.voice_memo = VoiceMemoState::with_simulated_backend();
    let ctx = egui::Context::default();
    let old = app.config.clone();
    let old_disk = std::fs::read(&app.path_router.config_file_path).unwrap();
    app.open_settings(&ctx);
    std::fs::write(root.join("not-folder"), b"x").unwrap();
    app.settings.as_mut().unwrap().image_directory = root.join("not-folder").display().to_string();
    assert!(app.save_settings(&ctx).is_err());
    assert_eq!(app.config, old);
    assert_eq!(std::fs::read(&app.path_router.config_file_path).unwrap(), old_disk);
    assert!(app.settings.is_some());
    app.settings.as_mut().unwrap().image_directory = root.join("valid").display().to_string();
    let original_permissions =
        std::fs::metadata(&app.path_router.config_file_path).unwrap().permissions();
    let mut permissions = original_permissions.clone();
    permissions.set_readonly(true);
    std::fs::set_permissions(&app.path_router.config_file_path, permissions).unwrap();
    assert!(app.save_settings(&ctx).is_err());
    assert_eq!(app.config, old);
    assert_eq!(std::fs::read(&app.path_router.config_file_path).unwrap(), old_disk);
    assert!(
        std::fs::read_dir(&root).unwrap().all(|e| !e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".tmp"))
    );
    std::fs::set_permissions(&app.path_router.config_file_path, original_permissions).unwrap();
    app.config.auto_copy_on_save = !app.config.auto_copy_on_save;
    assert!(app.save_settings(&ctx).unwrap_err().contains("changed elsewhere"));
    ux025_frame(&mut app, &ctx, vec![ux025_key(egui::Key::Escape, egui::Modifiers::NONE)]);
    assert!(app.settings.is_none());
    assert_eq!(app.config.auto_copy_on_save, !old.auto_copy_on_save);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn ux023_microphone_save_failure_stays_visible_until_success_without_reverting_selection() {
    let root =
        std::env::temp_dir().join(format!("soulsnip_ux023_save_failure_{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let blocked_parent = root.join("regular-file");
    std::fs::write(&blocked_parent, b"not a directory").unwrap();
    let mut app = SoulSnipApp::default();
    app.tabs.active_session_mut().voice_memo = VoiceMemoState::with_simulated_backend();
    app.config.preferred_audio_input_id = Some("wasapi:chosen-input".into());
    app.path_router.config_file_path = blocked_parent.join("config.ini");
    assert!(app.persist_audio_input_preference().is_err());
    assert_eq!(app.config.preferred_audio_input_id.as_deref(), Some("wasapi:chosen-input"));
    let ctx = egui::Context::default();
    let input = || egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1280.0, 800.0))),
        ..Default::default()
    };
    fn displays_error(shape: &egui::epaint::Shape) -> bool {
        match shape {
            egui::epaint::Shape::Text(text) => text
                .galley
                .text()
                .contains("Microphone changed for this session, but could not save"),
            egui::epaint::Shape::Vec(shapes) => shapes.iter().any(displays_error),
            _ => false,
        }
    }
    for _ in 0..2 {
        let output = ctx.run_ui(input(), |ui| app.render_ui(ui));
        assert!(output.shapes.iter().any(|shape| displays_error(&shape.shape)));
    }
    app.path_router.config_file_path = root.join("new-config-folder").join("config.ini");
    assert!(!app.path_router.config_file_path.exists());
    app.persist_audio_input_preference().unwrap();
    assert!(app.microphone_config_save_error.is_none());
    assert_eq!(
        crate::config::load_config_from_path(&app.path_router.config_file_path)
            .unwrap()
            .preferred_audio_input_id,
        app.config.preferred_audio_input_id
    );
    let output = ctx.run_ui(input(), |ui| app.render_ui(ui));
    assert!(!output.shapes.iter().any(|shape| displays_error(&shape.shape)));
    std::fs::remove_file(&blocked_parent).unwrap();
    std::fs::remove_file(&app.path_router.config_file_path).unwrap();
    std::fs::remove_dir(root.join("new-config-folder")).unwrap();
    std::fs::remove_dir(&root).unwrap();
}
#[test]
fn ux023_application_preference_reaches_existing_new_tabs_and_shortcut() {
    let mut app = SoulSnipApp::default();
    app.tabs.active_session_mut().voice_memo = VoiceMemoState::with_simulated_backend();
    app.config.preferred_audio_input_id = Some("wasapi:missing".into());
    app.sync_audio_input_preference();
    app.tabs.open_new_blank_tab(None, &mut app.chrome, &mut app.config);
    app.sync_audio_input_preference();
    assert_eq!(app.tabs.len(), 2);
    let ctx = egui::Context::default();
    app.execute_single_topbar_command(&ctx, TopBarCommand::ToggleVoiceRecording, Rect::NOTHING);
    assert_eq!(app.tabs.active_session().voice_memo.status_recording, RecordingStatus::Idle);
    assert!(
        app.tabs.active_session().voice_memo.last_error.as_deref().unwrap().contains("unavailable")
    );
    for session in &mut app.tabs.sessions {
        session.voice_memo.apply_action(
            VoiceMemoAction::StartRecording { annotation_id: None },
            &mut session.canvas,
        );
        assert!(session.voice_memo.last_error.as_deref().unwrap().contains("unavailable"));
    }
    app.config.preferred_audio_input_id = None;
    app.sync_audio_input_preference();
    app.execute_single_topbar_command(&ctx, TopBarCommand::ToggleVoiceRecording, Rect::NOTHING);
    app.sync_audio_input_preference();
    assert!(app.tabs.sessions.iter().all(|s| s.voice_memo.input_selection_locked()));
    assert!(matches!(
        app.tabs.active_session().voice_memo.status_recording,
        RecordingStatus::Recording { .. }
    ));
}
use super::*;
use crate::topbar::{CanvasTool, TopBarCommand};

#[test]
fn feat013_right_click_add_twice_renders_and_focuses_independent_editors() {
    for image_target in [false, true] {
        let ctx = egui::Context::default();
        let mut app = SoulSnipApp::default();
        app.chrome.topbar.review_margin_open = false;
        if image_target {
            app.tabs.canvas.paste_subimage(
                &egui::ColorImage::filled([80, 50], Color32::GREEN),
                Some(Pos2::new(100.0, 100.0)),
            );
        } else {
            app.tabs.canvas.add_rectangle(Pos2::new(100.0, 100.0), Pos2::new(180.0, 150.0));
        }
        ux024_frame(&mut app, &ctx, vec![], egui::Modifiers::NONE);
        let mut ids = Vec::new();
        for text in ["first review", "second review"] {
            ux024_frame(&mut app, &ctx, vec![ux024_key(egui::Key::Escape)], egui::Modifiers::NONE);
            let viewport = app.tabs.canvas.viewport.last_viewport_rect.unwrap();
            let pos = app.tabs.canvas.viewport.doc_to_screen(Pos2::new(100.0, 110.0), viewport);
            for pressed in [true, false] {
                ux024_frame(
                    &mut app,
                    &ctx,
                    vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Secondary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                    egui::Modifiers::NONE,
                );
            }
            let row = app
                .tabs
                .canvas
                .context_menu
                .as_ref()
                .unwrap()
                .rows
                .iter()
                .find(|row| row.label == "Add comment box")
                .unwrap()
                .row_rect
                .center();
            for pressed in [true, false] {
                ux024_frame(
                    &mut app,
                    &ctx,
                    vec![
                        egui::Event::PointerMoved(row),
                        egui::Event::PointerButton {
                            pos: row,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                    egui::Modifiers::NONE,
                );
            }
            assert!(app.tabs.canvas.context_menu.is_none());
            let id = app.tabs.canvas.scene.attached_comments().last().unwrap().id;
            ids.push(id);
            assert!(app.chrome.topbar.review_margin_open);
            ux024_frame(
                &mut app,
                &ctx,
                vec![egui::Event::Text(text.into())],
                egui::Modifiers::NONE,
            );
            assert_eq!(
                ctx.memory(|memory| memory.focused()),
                Some(egui::Id::new(("soulsnip_card_comment_editor", id)))
            );
            assert_eq!(app.tabs.canvas.scene.attached_comments().last().unwrap().text, text);
            assert!(app.tabs.canvas.is_comment_target_selected(id));
        }
        assert_ne!(ids[0], ids[1]);
        for id in ids {
            let editor = egui::Id::new(("soulsnip_card_comment_editor", id));
            assert!(ctx.read_response(editor).is_some(), "each comment renders independently");
        }
        assert_eq!(app.tabs.canvas.scene.attached_comments()[0].text, "first review");
        assert_eq!(app.tabs.canvas.scene.attached_comments()[1].text, "second review");
        assert_eq!(app.tabs.canvas.scene.annotations.len(), usize::from(!image_target));
    }
}

fn ux024_frame(
    app: &mut SoulSnipApp,
    ctx: &egui::Context,
    events: Vec<egui::Event>,
    modifiers: egui::Modifiers,
) {
    let _ = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0))),
            events,
            modifiers,
            ..Default::default()
        },
        |ui| app.render_ui(ui),
    );
}

fn ux024_key(key: egui::Key) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}

#[test]
fn overview_links_add_selected_button_and_point_placement() {
    let ctx = egui::Context::default();
    let mut app = SoulSnipApp::default();
    app.chrome.topbar.review_margin_open = true;
    let rectangle = app.tabs.canvas.add_rectangle(Pos2::new(30.0, 40.0), Pos2::new(200.0, 180.0));
    app.tabs.canvas.update_annotation_comment(rectangle, "Move this down");
    let frame = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0))),
            ..Default::default()
        },
        |ui| app.render_ui(ui),
    );
    let button = frame
        .shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) if text.galley.text() == "Add selected to Overview" => {
                Some(text.visual_bounding_rect().center())
            }
            _ => None,
        })
        .expect("Overview link button");
    let modifiers = egui::Modifiers::NONE;
    ux024_frame(&mut app, &ctx, vec![egui::Event::PointerMoved(button)], modifiers);
    for pressed in [true, false] {
        ux024_frame(
            &mut app,
            &ctx,
            vec![egui::Event::PointerButton {
                pos: button,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers,
            }],
            modifiers,
        );
    }
    assert!(app.tabs.canvas.scene.annotations[0].is_overview_reference());
    assert_eq!(app.tabs.canvas.overview_notes, "Move this down");
    ux024_create_with_pointer(&mut app, &ctx, CanvasTool::PointOfInterest, modifiers);
    assert_eq!(app.tabs.canvas.scene.annotations.len(), 2);
    assert!(app.tabs.canvas.scene.annotations.iter().all(|item| item.is_overview_reference()));
    assert_eq!(app.tabs.canvas.overview_notes, "Move this down");
    assert!(app.tabs.review_margin.layout.card_screen_rects.is_empty());
}

#[test]
fn point_step_and_text_reuse_the_selected_comment_editor() {
    for tool in [CanvasTool::PointOfInterest, CanvasTool::StepSequence, CanvasTool::TextCallout] {
        for independently_attached in [false, true] {
            let ctx = egui::Context::default();
            let mut app = SoulSnipApp::default();
            app.chrome.topbar.review_margin_open = true;
            let session = app.tabs.active_session_mut();
            let target = if independently_attached {
                let point = session.canvas.add_point_of_interest(Pos2::new(25.0, 25.0));
                session
                    .canvas
                    .add_comment_box(crate::canvas::CanvasContextMenuTarget::Annotation(point))
                    .unwrap()
            } else {
                session.canvas.add_rectangle(Pos2::new(15.0, 15.0), Pos2::new(45.0, 45.0))
            };
            assert!(session.canvas.update_annotation_comment(target, "First"));
            assert!(session.review_margin.apply_action(
                crate::review_margin::ReviewMarginAction::SelectCard(target),
                &mut session.canvas,
            ));

            ux024_create_with_pointer(&mut app, &ctx, tool, egui::Modifiers::NONE);
            let tag = app.tabs.canvas.scene.annotations.last().unwrap().marker_tag();
            assert_eq!(app.tabs.review_margin.pending_comment_focus_id, Some(target));
            assert!(app.tabs.canvas.active_callout_editor_id.is_none());
            assert!(app.tabs.canvas.overview_notes.is_empty());
            ux024_frame(
                &mut app,
                &ctx,
                vec![egui::Event::Text(" next".into())],
                egui::Modifiers::NONE,
            );
            let review_items = app.tabs.canvas.review_annotations();
            let groups =
                crate::canvas::AnnotationScene::build_consolidated_review_groups(&review_items);
            assert_eq!(groups.len(), 1);
            assert_eq!(app.tabs.canvas.review_comment_count(), 1);
            assert_eq!(groups[0].primary_item().id, target);
            assert_eq!(groups[0].comment, format!("First {tag} next"));
        }
    }
}

#[test]
fn feat012_shift_click_restores_comment_focus_and_continues_typing() {
    let ctx = egui::Context::default();
    let mut app = SoulSnipApp::default();
    ux024_create_with_pointer(&mut app, &ctx, CanvasTool::Rectangle, egui::Modifiers::NONE);
    let anchor = app.tabs.canvas.scene.selected_id.unwrap();
    ux024_frame(&mut app, &ctx, vec![egui::Event::Text("Swap".into())], egui::Modifiers::NONE);
    for (index, suffix) in [" with", " please"].into_iter().enumerate() {
        let viewport = app.tabs.canvas.viewport.last_viewport_rect.unwrap();
        let pos = viewport.center() + Vec2::new(120.0 + 50.0 * index as f32, 100.0);
        let modifiers = egui::Modifiers::SHIFT;
        ux024_frame(&mut app, &ctx, vec![egui::Event::PointerMoved(pos)], modifiers);
        ux024_frame(
            &mut app,
            &ctx,
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers,
            }],
            modifiers,
        );
        ux024_frame(
            &mut app,
            &ctx,
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers,
            }],
            modifiers,
        );
        assert_eq!(app.tabs.review_margin.pending_comment_focus_id, Some(anchor));
        ux024_frame(&mut app, &ctx, vec![egui::Event::Text(suffix.into())], egui::Modifiers::NONE);
        let editor = egui::Id::new(("soulsnip_card_comment_editor", anchor));
        assert_eq!(ctx.memory(|memory| memory.focused()), Some(editor));
        assert_eq!(app.tabs.review_margin.active_editor_id, Some(anchor));
        let expected = if index == 0 { "Swap [P1] with" } else { "Swap [P1] with [P2] please" };
        assert_eq!(app.tabs.canvas.scene.annotations.len(), index + 2);
        assert!(
            app.tabs
                .canvas
                .scene
                .annotations
                .iter()
                .all(|item| item.group_id == Some(anchor) && item.comment == expected)
        );
        assert_eq!(
            crate::canvas::AnnotationScene::build_consolidated_review_groups(
                &app.tabs.canvas.scene.annotations
            )
            .len(),
            1
        );
    }
}

fn ux024_create_with_pointer(
    app: &mut SoulSnipApp,
    ctx: &egui::Context,
    tool: CanvasTool,
    modifiers: egui::Modifiers,
) {
    app.chrome.topbar.set_active_tool(tool);
    ux024_frame(app, ctx, vec![], modifiers);
    let vp = app.tabs.canvas.viewport.last_viewport_rect.unwrap();
    let start = vp.center() - Vec2::new(80.0, 45.0);
    let end = start + Vec2::new(100.0, 70.0);
    ux024_frame(app, ctx, vec![egui::Event::PointerMoved(start)], modifiers);
    ux024_frame(
        app,
        ctx,
        vec![egui::Event::PointerButton {
            pos: start,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers,
        }],
        modifiers,
    );
    ux024_frame(app, ctx, vec![egui::Event::PointerMoved(end)], modifiers);
    ux024_frame(
        app,
        ctx,
        vec![egui::Event::PointerButton {
            pos: end,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers,
        }],
        modifiers,
    );
}

#[test]
fn ux024_pointer_creation_focuses_note_shapes_and_keeps_space_v_h_as_text() {
    for tool in [CanvasTool::Rectangle, CanvasTool::Ellipse] {
        let ctx = egui::Context::default();
        let mut app = SoulSnipApp::default();
        app.chrome.topbar.review_margin_open = false;
        ux024_create_with_pointer(&mut app, &ctx, tool, egui::Modifiers::NONE);
        let id = app.tabs.canvas.scene.selected_id.expect("pointer created a component");
        assert_eq!(app.tabs.review_margin.pending_comment_focus_id, Some(id), "{tool:?}");
        assert!(app.chrome.topbar.review_margin_open);
        assert!(app.tabs.canvas.active_callout_editor_id.is_none());
        // The very next frame can already contain typing, including conflicting tool keys.
        ux024_frame(
            &mut app,
            &ctx,
            vec![
                ux024_key(egui::Key::Space),
                egui::Event::Text(" ".into()),
                ux024_key(egui::Key::V),
                egui::Event::Text("v".into()),
                ux024_key(egui::Key::H),
                egui::Event::Text("h".into()),
            ],
            egui::Modifiers::NONE,
        );
        assert_eq!(app.chrome.topbar.active_tool, tool);
        assert_eq!(app.tabs.canvas.scene.annotations[0].comment, " vh", "{tool:?}");
        let editor = egui::Id::new(("soulsnip_card_comment_editor", id));
        assert_eq!(ctx.memory(|m| m.focused()), Some(editor));
        assert_eq!(app.tabs.review_margin.pending_comment_focus_id, None);
        ux024_frame(
            &mut app,
            &ctx,
            vec![
                egui::Event::Key {
                    key: egui::Key::Space,
                    physical_key: None,
                    pressed: false,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                },
                ux024_key(egui::Key::Escape),
            ],
            egui::Modifiers::NONE,
        );
        ux024_frame(&mut app, &ctx, vec![], egui::Modifiers::NONE);
        assert_ne!(ctx.memory(|m| m.focused()), Some(editor), "focus must not repeat");
        ux024_frame(&mut app, &ctx, vec![ux024_key(egui::Key::Space)], egui::Modifiers::NONE);
        assert_eq!(app.chrome.topbar.active_tool, CanvasTool::Select);
    }
}

#[test]
fn ux024_grouped_creation_expands_shared_comment_and_scrolls_editor_into_view() {
    let ctx = egui::Context::default();
    let mut app = SoulSnipApp::default();
    let mut anchor = 0;
    for index in 0..18 {
        anchor = app.tabs.canvas.add_rectangle(
            Pos2::new(5.0, 5.0 + index as f32),
            Pos2::new(35.0, 25.0 + index as f32),
        );
    }
    let annotations = app.tabs.canvas.scene.annotations.clone();
    app.tabs.review_margin.collapse_all(&annotations);
    ux024_create_with_pointer(&mut app, &ctx, CanvasTool::Arrow, egui::Modifiers::SHIFT);
    let added = app.tabs.canvas.scene.selected_id.unwrap();
    assert_ne!(added, anchor);
    assert_eq!(app.tabs.review_margin.pending_comment_focus_id, Some(anchor));
    ux024_frame(
        &mut app,
        &ctx,
        vec![egui::Event::Text("group note".into())],
        egui::Modifiers::NONE,
    );
    assert!(app.tabs.review_margin.is_card_expanded(anchor));
    assert!(app.tabs.review_margin.is_card_expanded(added));
    for id in [anchor, added] {
        assert_eq!(
            app.tabs.canvas.scene.annotations.iter().find(|a| a.id == id).unwrap().comment,
            "[#19]group note"
        );
    }
    // Scroll requests are applied on the subsequent layout pass.
    for _ in 0..8 {
        ux024_frame(&mut app, &ctx, vec![], egui::Modifiers::NONE);
    }
    let editor = egui::Id::new(("soulsnip_card_comment_editor", anchor));
    assert_eq!(ctx.memory(|m| m.focused()), Some(editor));
    let editor_rect = ctx.read_response(editor).unwrap().rect;
    let panel_rect = app.tabs.review_margin.layout.last_panel_rect.unwrap();
    assert!(panel_rect.contains(editor_rect.center()), "{editor_rect:?} outside {panel_rect:?}");
}

#[test]
fn ux024_hiding_before_comment_render_restores_shortcuts_without_delayed_focus() {
    for (key, expected) in [
        (egui::Key::Space, CanvasTool::Select),
        (egui::Key::V, CanvasTool::CutVertical),
        (egui::Key::H, CanvasTool::CutHorizontal),
    ] {
        let ctx = egui::Context::default();
        let mut app = SoulSnipApp::default();
        ux024_create_with_pointer(&mut app, &ctx, CanvasTool::Rectangle, egui::Modifiers::NONE);
        assert!(app.tabs.review_margin.pending_comment_focus_id.is_some());
        app.chrome.topbar.apply_command(TopBarCommand::ToggleReviewMargin);
        ux024_frame(&mut app, &ctx, vec![ux024_key(key)], egui::Modifiers::NONE);
        assert_eq!(app.chrome.topbar.active_tool, expected);
        assert_eq!(app.tabs.review_margin.pending_comment_focus_id, None);
        assert_eq!(app.tabs.review_margin.active_editor_id, None);
        app.chrome.topbar.apply_command(TopBarCommand::ToggleReviewMargin);
        ux024_frame(&mut app, &ctx, vec![], egui::Modifiers::NONE);
        assert!(!ctx.egui_wants_keyboard_input(), "reopening must not revive creation focus");
    }
    let ctx = egui::Context::default();
    let mut app = SoulSnipApp::default();
    ux024_create_with_pointer(&mut app, &ctx, CanvasTool::Rectangle, egui::Modifiers::NONE);
    let image = egui::ColorImage::filled([8, 8], Color32::RED);
    app.clipboard.copy_image_dib_and_png(&image).unwrap();
    app.chrome.topbar.apply_command(TopBarCommand::ToggleReviewMargin);
    ux024_frame(
        &mut app,
        &ctx,
        vec![egui::Event::Key {
            key: egui::Key::V,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::CTRL,
        }],
        egui::Modifiers::CTRL,
    );
    assert_eq!(app.tabs.canvas.raster.pasted_layers.len(), 1, "Ctrl+V must paste immediately");
    assert_eq!(app.tabs.review_margin.pending_comment_focus_id, None);
    app.chrome.topbar.apply_command(TopBarCommand::ToggleReviewMargin);
    ux024_frame(&mut app, &ctx, vec![], egui::Modifiers::NONE);
    assert!(!ctx.egui_wants_keyboard_input());
}

#[test]
fn ux024_leaving_before_comment_render_cancels_handoff_on_tab_return() {
    let ctx = egui::Context::default();
    let mut app = SoulSnipApp::default();
    app.tabs.open_new_blank_tab(None, &mut app.chrome, &mut app.config);
    assert!(app.tabs.switch_to_tab(0, &mut app.chrome, &mut app.config));
    ux024_create_with_pointer(&mut app, &ctx, CanvasTool::Rectangle, egui::Modifiers::NONE);
    assert!(app.tabs.review_margin.pending_comment_focus_id.is_some());
    // Leave between the creation frame and the sidebar's first rendering opportunity.
    assert!(app.tabs.switch_to_tab(1, &mut app.chrome, &mut app.config));
    assert_eq!(app.tabs.sessions[0].review_margin.pending_comment_focus_id, None);
    assert_eq!(app.tabs.sessions[0].review_margin.active_editor_id, None);
    ux024_frame(&mut app, &ctx, vec![ux024_key(egui::Key::H)], egui::Modifiers::NONE);
    assert_eq!(app.chrome.topbar.active_tool, CanvasTool::CutHorizontal);
    assert!(app.tabs.switch_to_tab(0, &mut app.chrome, &mut app.config));
    ux024_frame(&mut app, &ctx, vec![ux024_key(egui::Key::V)], egui::Modifiers::NONE);
    assert_eq!(app.chrome.topbar.active_tool, CanvasTool::CutVertical);
    assert_eq!(app.tabs.canvas.scene.annotations[0].comment, "");
    assert!(!ctx.egui_wants_keyboard_input(), "returning must not revive creation focus");
}

#[test]
fn ux024_redaction_restore_and_existing_selection_do_not_request_comment_focus() {
    let ctx = egui::Context::default();
    let mut app = SoulSnipApp::default();
    app.chrome.topbar.review_margin_open = false;
    ux024_create_with_pointer(&mut app, &ctx, CanvasTool::Redaction, egui::Modifiers::NONE);
    assert_eq!(app.tabs.review_margin.pending_comment_focus_id, None);
    assert!(!app.chrome.topbar.review_margin_open);
    let id = app.tabs.canvas.add_rectangle(Pos2::new(10.0, 10.0), Pos2::new(80.0, 60.0));
    ux024_frame(&mut app, &ctx, vec![], egui::Modifiers::NONE);
    assert_eq!(app.tabs.review_margin.pending_comment_focus_id, None);
    assert!(app.tabs.canvas.undo());
    ux024_frame(&mut app, &ctx, vec![], egui::Modifiers::NONE);
    assert!(app.tabs.canvas.redo());
    ux024_frame(&mut app, &ctx, vec![], egui::Modifiers::NONE);
    app.tabs.canvas.scene.selected_id = Some(id);
    app.chrome.topbar.review_margin_open = true;
    ux024_frame(&mut app, &ctx, vec![], egui::Modifiers::NONE);
    assert_eq!(app.tabs.review_margin.pending_comment_focus_id, None);
    assert!(!ctx.egui_wants_keyboard_input());
}

#[test]
fn headless_ui_pass_renders_csd_chrome_and_canvas_well() {
    let ctx = egui::Context::default();
    let mut app = SoulSnipApp::default();

    let raw_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::Vec2::new(1280.0, 800.0),
        )),
        ..Default::default()
    };

    let _output = ctx.run_ui(raw_input, |ui| {
        app.render_ui(ui);
    });

    assert!(app.theme_initialized);
    assert_eq!(app.rendered_frames, 1);
    assert!(app.tabs.canvas.viewport.last_viewport_rect.is_some());
}

#[test]
fn topbar_commands_synchronize_with_canvas_state() {
    let ctx = egui::Context::default();
    let mut app = SoulSnipApp::default();
    app.tabs.canvas.add_rectangle(Pos2::new(10.0, 10.0), Pos2::new(120.0, 90.0));
    assert_eq!(app.tabs.canvas.scene.annotations.len(), 1);

    app.chrome.topbar.apply_command(TopBarCommand::ZoomIn);
    app.chrome.topbar.apply_command(TopBarCommand::SelectTool(CanvasTool::Arrow));
    app.chrome.topbar.apply_command(TopBarCommand::DeleteSelected);

    let raw_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::Vec2::new(1280.0, 800.0),
        )),
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_input, |ui| {
        app.render_ui(ui);
    });

    assert_eq!(app.chrome.topbar.active_tool, CanvasTool::Arrow);
    assert_eq!(app.tabs.canvas.viewport.zoom_percent(), 125);
    assert_eq!(app.chrome.topbar.zoom_percent, 125);
    assert_eq!(app.tabs.canvas.scene.annotations.len(), 0);
    assert!(app.chrome.topbar.can_undo);
    assert!(!app.chrome.topbar.can_redo);

    app.chrome.topbar.apply_command(TopBarCommand::Undo);
    let raw_input_2 = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::Vec2::new(1280.0, 800.0),
        )),
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_input_2, |ui| {
        app.render_ui(ui);
    });
    assert_eq!(app.tabs.canvas.scene.annotations.len(), 1);
    assert!(app.chrome.topbar.can_redo);

    app.chrome.topbar.apply_command(TopBarCommand::Redo);
    let raw_input_3 = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::Vec2::new(1280.0, 800.0),
        )),
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_input_3, |ui| {
        app.render_ui(ui);
    });
    assert_eq!(app.tabs.canvas.scene.annotations.len(), 0);
}

#[test]
fn headless_review_margin_cards_bidirectional_hover_and_prompt_bundle() {
    let ctx = egui::Context::default();
    let mut app = SoulSnipApp::default();

    let id1 = app.tabs.canvas.add_rectangle(Pos2::new(40.0, 50.0), Pos2::new(200.0, 150.0));
    let id2 = app.tabs.canvas.add_arrow(Pos2::new(260.0, 90.0), Pos2::new(420.0, 210.0));
    assert!(app.tabs.canvas.attach_comment_box(id2));
    app.tabs.canvas.update_annotation_comment(id1, "Align primary CTA with left grid");

    // 1. Render initial frame with review margin open
    let raw_input_1 = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::Vec2::new(1280.0, 800.0),
        )),
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_input_1, |ui| {
        app.render_ui(ui);
    });

    let panel_rect = app
        .tabs
        .review_margin
        .layout
        .last_panel_rect
        .expect("Review margin panel must be rendered when review_margin_open is true");
    let canvas_rect =
        app.tabs.canvas.viewport.last_viewport_rect.expect("Canvas viewport rect must be recorded");
    assert!(canvas_rect.max.x <= panel_rect.min.x + 1.0);
    assert!(app.tabs.review_margin.layout.card_screen_rects.contains_key(&id1));
    assert!(app.tabs.review_margin.layout.card_screen_rects.contains_key(&id2));

    // 2. Hover over card #1 inside the review margin -> synchronizes canvas.scene.hovered_id = Some(id1)
    let card1_center = app.tabs.review_margin.layout.card_screen_rects[&id1].center();
    let raw_input_2 = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::Vec2::new(1280.0, 800.0),
        )),
        events: vec![egui::Event::PointerMoved(card1_center)],
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_input_2, |ui| {
        app.render_ui(ui);
    });
    assert_eq!(app.tabs.review_margin.hovered_card_id, Some(id1));
    assert_eq!(app.tabs.canvas.scene.hovered_id, Some(id1));

    // 3. Copy AI Prompt Bundle command records markdown with comments
    app.chrome.topbar.apply_command(TopBarCommand::CopyPromptBundle);
    let raw_input_3 = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::Vec2::new(1280.0, 800.0),
        )),
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_input_3, |ui| {
        app.render_ui(ui);
    });
    let bundle = app
        .tabs
        .review_margin
        .last_copied_prompt_bundle
        .as_deref()
        .expect("CopyPromptBundle must populate last_copied_prompt_bundle");
    assert!(bundle.contains("Align primary CTA with left grid"));

    // 4. Toggle review margin closed -> clears last_panel_rect and card_screen_rects
    app.chrome.topbar.apply_command(TopBarCommand::ToggleReviewMargin);
    let raw_input_4 = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::Vec2::new(1280.0, 800.0),
        )),
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_input_4, |ui| {
        app.render_ui(ui);
    });
    assert!(!app.chrome.topbar.review_margin_open);
    assert!(app.tabs.review_margin.layout.last_panel_rect.is_none());
    assert!(app.tabs.review_margin.layout.card_screen_rects.is_empty());
}

#[test]
fn headless_voice_memo_recording_inline_playback_and_smart_png_roundtrip() {
    let ctx = egui::Context::default();
    let mut app = SoulSnipApp::default();
    app.tabs.voice_memo = VoiceMemoState::with_simulated_backend();

    let ann_id = app.tabs.canvas.add_rectangle(Pos2::new(30.0, 40.0), Pos2::new(180.0, 120.0));
    app.tabs.canvas.update_annotation_comment(ann_id, "Attach spoken walkthrough here");

    // 1. ToggleVoiceRecording starts recording attached to selected annotation #1
    app.chrome.topbar.apply_command(TopBarCommand::ToggleVoiceRecording);
    let raw_input_1 = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::Vec2::new(1280.0, 800.0),
        )),
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_input_1, |ui| {
        app.render_ui(ui);
    });
    assert!(matches!(
        app.tabs.voice_memo.status_recording,
        RecordingStatus::Recording {
            target_annotation_id: Some(id),
            ..
        } if id == ann_id
    ));

    // 2. Feed 300ms of 48kHz stereo samples and stop recording via ToggleVoiceRecording
    let stereo_48k = vec![0.4_f32; 28_800]; // 14,400 stereo frames = 300ms
    app.tabs.voice_memo.push_captured_samples_f32(&stereo_48k, 48_000, 2);
    app.chrome.topbar.apply_command(TopBarCommand::ToggleVoiceRecording);
    let raw_input_2 = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::Vec2::new(1280.0, 800.0),
        )),
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_input_2, |ui| {
        app.render_ui(ui);
    });
    assert_eq!(app.tabs.voice_memo.status_recording, RecordingStatus::Idle);
    assert_eq!(app.tabs.canvas.voice_memos.len(), 1);
    assert_eq!(app.tabs.canvas.voice_memos[0].annotation_id, Some(ann_id));
    assert_eq!(app.tabs.canvas.voice_memos[0].duration_ms, 300);

    // 3. Start inline playback and render a frame
    let memo_id = app.tabs.canvas.voice_memos[0].id;
    {
        let session = app.tabs.active_session_mut();
        session.voice_memo.apply_action(VoiceMemoAction::PlayMemo(memo_id), &mut session.canvas);
    }
    let raw_input_3 = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::Vec2::new(1280.0, 800.0),
        )),
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_input_3, |ui| {
        app.render_ui(ui);
    });

    // 4. Copy AI Prompt Bundle includes Voice Memos section
    app.chrome.topbar.apply_command(TopBarCommand::CopyPromptBundle);
    let raw_input_4 = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::Vec2::new(1280.0, 800.0),
        )),
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_input_4, |ui| {
        app.render_ui(ui);
    });
    let bundle = app
        .tabs
        .review_margin
        .last_copied_prompt_bundle
        .as_deref()
        .expect("Prompt bundle should be copied");
    assert!(bundle.contains("## Voice Memos (1 clips)"));
    assert!(bundle.contains("16000 Hz 1ch"));

    // 5. Export Smart PNG and import into a fresh CanvasState -> restores voice memo audio track
    let smart_png_bytes = app
        .tabs
        .canvas
        .export_smart_png("voice-review.png", false)
        .expect("Smart PNG export with voice memo should succeed");
    let mut restored_canvas = CanvasState::new(Vec2::new(16.0, 16.0));
    let doc = restored_canvas
        .import_smart_png(&smart_png_bytes)
        .expect("Smart PNG import with voice memo should succeed");
    assert_eq!(doc.metadata.voice_memos.len(), 1);
    assert_eq!(restored_canvas.voice_memos.len(), 1);
    assert_eq!(restored_canvas.voice_memos[0].annotation_id, Some(ann_id));
    assert_eq!(restored_canvas.voice_memos[0].sample_rate, 16_000);
    assert_eq!(restored_canvas.voice_memos[0].channels, 1);
    assert_eq!(
        restored_canvas.voice_memos[0].samples_i16,
        app.tabs.canvas.voice_memos[0].samples_i16
    );
}

#[test]
fn headless_multi_monitor_snip_crop_overlay_escape_arbitration_and_hotkey_daemon() {
    let ctx = egui::Context::default();
    let mut app = SoulSnipApp::default();

    let ann_id = app.tabs.canvas.add_rectangle(Pos2::new(20.0, 20.0), Pos2::new(140.0, 100.0));
    assert_eq!(app.tabs.canvas.scene.selected_id, Some(ann_id));

    // 1. Trigger StartRegionSnip -> activates snip overlay and records daemon event
    app.chrome.topbar.apply_command(TopBarCommand::StartRegionSnip);
    let raw_input_1 = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::Vec2::new(1280.0, 800.0),
        )),
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_input_1, |ui| {
        app.render_ui(ui);
    });
    assert!(app.snip_overlay.is_active());
    assert!(app.snip_overlay.hit_test_absorbs_pointer);
    assert!(app.snip_overlay.snapshot_texture.is_some());
    assert_eq!(app.hotkey_daemon.triggered_events.len(), 1);

    // 2. Pressing Escape while snip overlay is active cancels snip session WITHOUT clearing canvas.scene.selected_id (bvy-ui-004)
    let raw_input_2 = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::Vec2::new(1280.0, 800.0),
        )),
        events: vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_input_2, |ui| {
        app.render_ui(ui);
    });
    assert!(!app.snip_overlay.is_active());
    assert_eq!(
        app.tabs.canvas.scene.selected_id,
        Some(ann_id),
        "Escape consumed by snip overlay must not clear underlying canvas selection"
    );

    // 3. Re-enter snip overlay while minimized with Arrow tool active and OpenWindowAfterCapture enabled,
    // drag a crop rectangle, and commit -> apply_snip_outcome loads cropped image into CanvasState,
    // un-minimizes window, and resets tool to Select.
    app.chrome.state.is_minimized = true;
    app.config.open_window_after_capture = true;
    app.chrome.topbar.active_tool = CanvasTool::Arrow;
    app.chrome.topbar.apply_command(TopBarCommand::StartRegionSnip);
    let raw_input_3 = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::Vec2::new(1280.0, 800.0),
        )),
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_input_3, |ui| {
        app.render_ui(ui);
    });
    assert!(app.snip_overlay.is_active());

    let ov_rect = app.snip_overlay.last_overlay_rect.expect("Overlay rect should be recorded");
    assert!(app.snip_overlay.begin_drag(Pos2::new(100.0, 100.0)));
    let outcome = app
        .snip_overlay
        .commit_drag(Pos2::new(500.0, 400.0), ov_rect)
        .expect("Valid drag commit should succeed");
    match &outcome {
        SnipOverlayOutcome::Committed { cropped_image, region, routing_target } => {
            assert_eq!(*routing_target, CaptureRoutingTarget::AnnotateInStudio);
            assert!(region.width >= 4 && region.height >= 4);
            let expected_size = cropped_image.size;
            app.apply_snip_outcome(&ctx, outcome);
            assert_eq!(app.tabs.canvas.raster.image_data.size, expected_size);
            assert!(app.tabs.canvas.scene.annotations.is_empty());
            assert!(!app.tabs.canvas.is_dirty);
            assert!(!app.chrome.state.is_minimized);
            assert!(app.chrome.state.is_focused);
            assert_eq!(app.chrome.topbar.active_tool, CanvasTool::Select);
        }
        other => panic!("Expected Committed outcome, got {other:?}"),
    }
    assert!(!app.snip_overlay.is_active());
}

#[test]
fn headless_snip_overlay_magnifier_loupe_and_window_auto_snapping() {
    let ctx = egui::Context::default();
    let mut app = SoulSnipApp::default();

    // 1. Start region snip session -> initializes 10x magnifier loupe sample and window snap targets
    app.chrome.topbar.apply_command(TopBarCommand::StartRegionSnip);
    let raw_input_1 = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::Vec2::new(1280.0, 800.0),
        )),
        events: vec![egui::Event::PointerMoved(Pos2::new(240.0, 180.0))],
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_input_1, |ui| {
        app.render_ui(ui);
    });

    assert!(app.snip_overlay.is_active());
    assert_eq!(app.snip_overlay.loupe_magnification, 10);
    let sample_10x = app
        .snip_overlay
        .last_loupe_sample
        .as_ref()
        .expect("Active snip overlay must populate 10x LoupeSample");
    assert_eq!(sample_10x.magnification, 10);
    assert_eq!(sample_10x.grid_dimension, 15);
    assert_eq!(sample_10x.grid_pixels.len(), 225);
    assert!(sample_10x.hex_color.starts_with('#') && sample_10x.hex_color.len() == 7);
    assert!(app.snip_overlay.last_loupe_panel_rect.is_some());

    // 2. Toggle loupe magnification to 8x and back to 10x
    assert_eq!(app.snip_overlay.toggle_loupe_magnification(), 8);
    assert_eq!(app.snip_overlay.last_loupe_sample.as_ref().unwrap().magnification, 8);
    assert_eq!(app.snip_overlay.toggle_loupe_magnification(), 10);

    // 3. Snap directly to hovered window target
    let outcome = app
        .snip_overlay
        .snap_to_hovered_window()
        .expect("Snapping to hovered window target must succeed");
    match outcome {
        SnipOverlayOutcome::Committed { cropped_image, region, .. } => {
            assert!(region.width >= 4 && region.height >= 4);
            assert_eq!(cropped_image.size, [region.width as usize, region.height as usize]);
        }
        other => panic!("Expected Committed outcome from window auto-snap, got {other:?}"),
    }
    assert!(!app.snip_overlay.is_active());
}

#[test]
fn headless_poi_step_sequence_and_text_callout_tools_and_smart_png_roundtrip() {
    let ctx = egui::Context::default();
    let mut app = SoulSnipApp::default();

    // 1. Place Point of Interest [P1], Step Sequence [S1], [S2], and Text Callout [T1]
    let p1 = app.tabs.canvas.add_point_of_interest(Pos2::new(150.0, 110.0));
    let s1 = app.tabs.canvas.add_step_sequence(Pos2::new(260.0, 180.0));
    let s2 = app.tabs.canvas.add_step_sequence(Pos2::new(380.0, 240.0));
    let t1 = app.tabs.canvas.add_text_callout(
        Pos2::new(480.0, 120.0),
        "Multi-line text callout\nwith dynamic border wrapping",
        Some(Pos2::new(620.0, 210.0)),
    );
    for id in [p1, s1, s2, t1] {
        assert!(app.tabs.canvas.attach_comment_box(id));
    }
    app.tabs.canvas.update_annotation_comment(p1, "Point of interest marker");
    app.tabs.canvas.update_annotation_comment(s1, "Click step 1");
    app.tabs.canvas.update_annotation_comment(s2, "Click step 2");

    let raw_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::Vec2::new(1280.0, 800.0),
        )),
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_input, |ui| {
        app.render_ui(ui);
    });

    assert_eq!(app.tabs.canvas.scene.annotations.len(), 4);
    assert_eq!(app.tabs.canvas.scene.annotations[0].marker_tag(), "[P1]");
    assert_eq!(app.tabs.canvas.scene.annotations[1].marker_tag(), "[S1]");
    assert_eq!(app.tabs.canvas.scene.annotations[2].marker_tag(), "[S2]");
    assert_eq!(app.tabs.canvas.scene.annotations[3].marker_tag(), "[T1]");
    assert_eq!(app.tabs.review_margin.layout.card_screen_rects.len(), 4);
    assert!(app.tabs.review_margin.layout.card_screen_rects.contains_key(&t1));

    // 2. Verify Escape closes the active on-canvas callout editor before clearing selection
    assert_eq!(app.tabs.canvas.active_callout_editor_id, Some(t1));
    assert!(app.tabs.canvas.consume_escape());
    assert_eq!(app.tabs.canvas.active_callout_editor_id, None);
}

#[test]
fn headless_non_destructive_redaction_and_blur_masks_and_smart_png_roundtrip() {
    let ctx = egui::Context::default();
    let mut app = SoulSnipApp::default();

    let initial_ptr = app.tabs.canvas.raster.bitmap_pixel_ptr();
    let initial_pixels = app.tabs.canvas.raster.image_data.pixels.clone();

    // 1. Select Redaction tool [R] and add both Pixelate [R1] and Blackout [R2] masks
    app.chrome.topbar.apply_command(TopBarCommand::SelectTool(CanvasTool::Redaction));
    assert_eq!(app.chrome.topbar.active_tool, CanvasTool::Redaction);

    let r1 = app.tabs.canvas.add_redaction_with_mode(
        Pos2::new(20.0, 20.0),
        Pos2::new(80.0, 60.0),
        crate::canvas::RedactionMode::Pixelate,
        10,
    );
    let r2 = app.tabs.canvas.add_redaction_with_mode(
        Pos2::new(100.0, 40.0),
        Pos2::new(160.0, 90.0),
        crate::canvas::RedactionMode::Blackout,
        10,
    );
    app.tabs.canvas.update_annotation_comment(r1, "Pixelated API token");
    app.tabs.canvas.update_annotation_comment(r2, "Blacked out customer email");

    let raw_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::Vec2::new(1280.0, 800.0),
        )),
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_input, |ui| {
        app.render_ui(ui);
    });

    // Underlying memory pixels remain untouched after live rendering
    // Redact masks do not generate review margin comment cards
    assert_eq!(app.tabs.canvas.raster.bitmap_pixel_ptr(), initial_ptr);
    assert_eq!(app.tabs.canvas.raster.image_data.pixels, initial_pixels);
    assert_eq!(app.tabs.canvas.scene.annotations[0].marker_tag(), "[R1]");
    assert_eq!(app.tabs.canvas.scene.annotations[1].marker_tag(), "[R2]");
    assert_eq!(app.tabs.review_margin.layout.card_screen_rects.len(), 0);

    // 2. Saved redactions protect both visible pixels and editable recovery data.
    let smart_png = app
        .tabs
        .canvas
        .export_smart_png("redacted-capture.png", false)
        .expect("Smart PNG export must succeed");
    let visible_exported = crate::smart_png::decode_color_image_from_png(&smart_png)
        .expect("Visible exported PNG must decode");
    assert_eq!(
        visible_exported.pixels[50 * visible_exported.size[0] + 120],
        egui::Color32::BLACK,
        "Exported visible PNG must bake Blackout redaction into IDAT pixels"
    );

    let mut restored = CanvasState::new(Vec2::new(32.0, 32.0));
    restored.import_smart_png(&smart_png).expect("Smart PNG import must succeed");
    assert_eq!(restored.scene.annotations.len(), 2);
    assert_eq!(restored.scene.annotations[0].marker_tag(), "[R1]");
    assert_eq!(restored.scene.annotations[1].marker_tag(), "[R2]");
    assert!(
        restored.raster.image_data.pixels == visible_exported.pixels,
        "Editable recovery must contain only the redacted source pixels"
    );

    // Removing redaction annotations after reopening must not recover concealed pixels.
    assert!(restored.delete_annotation_by_id(r1));
    assert!(restored.delete_annotation_by_id(r2));
    assert!(restored.bake_redacted_image().pixels == visible_exported.pixels);
}

#[test]
fn headless_crop_and_snagit_cutout_splicing_with_annotation_shifting() {
    let ctx = egui::Context::default();
    let mut app = SoulSnipApp::default();

    // 1. Select Crop [C] and CutVertical / CutHorizontal tools through topbar
    app.chrome.topbar.apply_command(TopBarCommand::SelectTool(CanvasTool::Crop));
    assert_eq!(app.chrome.topbar.active_tool, CanvasTool::Crop);

    app.chrome.topbar.apply_command(TopBarCommand::SelectTool(CanvasTool::CutVertical));
    assert_eq!(app.chrome.topbar.active_tool, CanvasTool::CutVertical);

    // Place downstream annotations before splicing
    let rect_id = app.tabs.canvas.add_rectangle(Pos2::new(300.0, 220.0), Pos2::new(420.0, 310.0));
    let poi_id = app.tabs.canvas.add_point_of_interest(Pos2::new(500.0, 260.0));
    let _ = (rect_id, poi_id);

    let raw_input_1 = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::Vec2::new(1280.0, 800.0),
        )),
        events: vec![egui::Event::PointerMoved(egui::Pos2::new(420.0, 320.0))],
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_input_1, |ui| {
        app.render_ui(ui);
    });

    // 2. Splice vertical cutout [100..200] (cut_span = 100px) -> canvas width shrinks by 100px and annotations shift left by 100px
    assert!(app.tabs.canvas.splice_vertical_band(100.0, 200.0));
    assert_eq!(app.tabs.canvas.viewport.image_size, Vec2::new(860.0, 540.0));
    assert_eq!(
        app.tabs.canvas.scene.annotations[0].kind,
        crate::canvas::AnnotationKind::Rectangle {
            rect: egui::Rect::from_min_max(Pos2::new(200.0, 220.0), Pos2::new(320.0, 310.0)),
        }
    );
    assert!(matches!(
        app.tabs.canvas.scene.annotations[1].kind,
        crate::canvas::AnnotationKind::PointOfInterest { position, .. } if position == Pos2::new(400.0, 260.0)
    ));

    // 3. Splice horizontal cutout [50..150] (cut_span = 100px) -> canvas height shrinks by 100px and annotations shift up by 100px
    assert!(app.tabs.canvas.splice_horizontal_band(50.0, 150.0));
    assert_eq!(app.tabs.canvas.viewport.image_size, Vec2::new(860.0, 440.0));
    assert_eq!(
        app.tabs.canvas.scene.annotations[0].kind,
        crate::canvas::AnnotationKind::Rectangle {
            rect: egui::Rect::from_min_max(Pos2::new(200.0, 120.0), Pos2::new(320.0, 210.0)),
        }
    );
    assert!(matches!(
        app.tabs.canvas.scene.annotations[1].kind,
        crate::canvas::AnnotationKind::PointOfInterest { position, .. } if position == Pos2::new(400.0, 160.0)
    ));

    // 4. Rectangular crop to [100, 50]..[500, 350] (400x300) -> canvas dimensions become 400x300 and annotations shift by (-100, -50)
    assert!(
        app.tabs
            .canvas
            .crop_canvas(
                egui::Rect::from_min_max(Pos2::new(100.0, 50.0), Pos2::new(500.0, 350.0),)
            )
    );
    assert_eq!(app.tabs.canvas.viewport.image_size, Vec2::new(400.0, 300.0));
    assert_eq!(
        app.tabs.canvas.scene.annotations[0].kind,
        crate::canvas::AnnotationKind::Rectangle {
            rect: egui::Rect::from_min_max(Pos2::new(100.0, 70.0), Pos2::new(220.0, 160.0)),
        }
    );
    assert!(matches!(
        app.tabs.canvas.scene.annotations[1].kind,
        crate::canvas::AnnotationKind::PointOfInterest { position, .. } if position == Pos2::new(300.0, 110.0)
    ));
}

#[test]
fn headless_pinned_overview_section_blank_sketchpad_and_contextual_file_menu() {
    let ctx = egui::Context::default();
    let mut app = SoulSnipApp::default();

    // 1. Trigger NewBlankSketchpad (1920x1080) via contextual File menu command
    app.chrome.topbar.apply_command(TopBarCommand::NewBlankSketchpad);
    let raw_input_1 = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0))),
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_input_1, |ui| {
        app.render_ui(ui);
    });

    assert_eq!(app.tabs.canvas.viewport.image_size, Vec2::new(1920.0, 1080.0));
    assert_eq!(app.tabs.canvas.raster.image_data.size, [1920, 1080]);
    assert!(app.tabs.canvas.scene.annotations.is_empty());
    assert!(app.tabs.canvas.is_blank_sketchpad);
    assert!(app.chrome.topbar.is_blank_sketchpad);
    assert_eq!(
        app.chrome.state.active_document_name,
        crate::canvas::DEFAULT_SKETCHPAD_DOCUMENT_NAME
    );

    // 2. Verify pinned Overview card rect is rendered at top of review margin panel, separate from regional cards
    let overview_rect = app
        .tabs
        .review_margin
        .layout
        .last_overview_card_rect
        .expect("Expected pinned Overview card rect");
    let panel_rect =
        app.tabs.review_margin.layout.last_panel_rect.expect("Expected review margin panel rect");
    assert!(overview_rect.min.x >= panel_rect.min.x);
    assert!(overview_rect.max.x <= panel_rect.max.x);
    assert!(app.tabs.review_margin.layout.card_screen_rects.is_empty());

    // 3. Edit whole-image Overview notes and add a regional annotation card -> verify Overview card stays pinned above regional card
    {
        let session = app.tabs.active_session_mut();
        assert!(session.review_margin.apply_action(
            crate::review_margin::ReviewMarginAction::UpdateOverviewNotes(
                "Sketchpad wireframe for onboarding wizard".to_owned()
            ),
            &mut session.canvas
        ));
    }
    let reg_id = app.tabs.canvas.add_rectangle(Pos2::new(200.0, 180.0), Pos2::new(620.0, 460.0));

    let raw_input_2 = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0))),
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_input_2, |ui| {
        app.render_ui(ui);
    });

    let overview_rect_2 = app
        .tabs
        .review_margin
        .layout
        .last_overview_card_rect
        .expect("Expected pinned Overview card rect");
    let reg_card_rect = app
        .tabs
        .review_margin
        .layout
        .card_screen_rects
        .get(&reg_id)
        .copied()
        .expect("Expected regional card rect");
    assert!(overview_rect_2.max.y <= reg_card_rect.min.y);

    // 4. SaveDocument and OpenDocument round-trip preserves 1920x1080 sketchpad, overview_notes, and regional annotation
    let (_, save_root, _) = fix024_fixture();
    app.path_router = resolve_portable_paths(&save_root, Some(&save_root));
    app.config.save_directory = save_root.join("images");
    app.config.export_directory = save_root.join("manifests");
    app.chrome.topbar.apply_command(TopBarCommand::SaveDocument);
    let raw_input_3 = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0))),
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_input_3, |ui| {
        app.render_ui(ui);
    });
    assert!(app.chrome.topbar.has_saved_path);
    assert!(!app.tabs.canvas.is_dirty);

    app.tabs.canvas.overview_notes = "Mutated unsaved notes".to_owned();
    // Select the saved artifact, exercising the real open-file path rather than
    // the test-only managed-document reload that persists current edits first.
    app.open_document_selection = Some(app.tabs.canvas.last_saved_path.clone().unwrap());
    app.chrome.topbar.apply_command(TopBarCommand::OpenDocument);
    let raw_input_4 = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0))),
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_input_4, |ui| {
        app.render_ui(ui);
    });
    assert_eq!(app.tabs.canvas.overview_notes, "Sketchpad wireframe for onboarding wizard");
    assert_eq!(app.tabs.canvas.viewport.image_size, Vec2::new(1920.0, 1080.0));
    assert_eq!(app.tabs.canvas.scene.annotations.len(), 1);
}

#[test]
fn headless_single_window_capture_f9_point_click_and_instant_aero_shadow_trimming() {
    let ctx = egui::Context::default();
    let mut app = SoulSnipApp::default();

    // 1. Trigger F9 Region Snip Overlay and perform a point-and-click (< 2px drag) on a window target
    let vb = crate::capture::VirtualDesktopBounds { min_x: 0, min_y: 0, max_x: 1280, max_y: 800 };
    let mon = crate::capture::MonitorDescriptor::new(
        1,
        "Primary 1280x800",
        true,
        [0, 0],
        [1280, 800],
        1.0,
    );
    let targets = crate::capture::DesktopTopology::default_workstation_window_targets(&vb);
    assert!(!targets.is_empty());

    let snapshot = crate::capture::FrozenDesktopSnapshot {
        captured_at_seq: 42,
        virtual_bounds: vb,
        monitors: vec![mon.clone()],
        window_targets: targets,
        image: egui::ColorImage::filled([1280, 800], Color32::from_rgb(45, 55, 72)),
        pre_enumeration_freeze: true,
    };

    app.snip_overlay.begin_session_with_snapshot(
        SnipSelectionPurpose::StandardSnip,
        snapshot.clone(),
        CaptureRoutingTarget::AnnotateInStudio,
    );
    let ov_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0));
    app.snip_overlay.last_overlay_rect = Some(ov_rect);

    // Single-click inside Window #1 ("Code Editor - main.rs", visible DWM bounds [80, 60]..[960, 680] = 880x620,
    // raw GetWindowRect [73, 60]..[967, 687] with 7px left/right/bottom Aero shadows)
    let click_pos = Pos2::new(220.0, 140.0);
    assert!(app.snip_overlay.begin_drag(click_pos));
    let click_outcome = app
        .snip_overlay
        .commit_drag(click_pos, ov_rect)
        .expect("Point-and-click window capture must succeed");
    app.apply_snip_outcome(&ctx, click_outcome);

    // Canvas dimensions strictly match the 880x620 DWM visible bounds (excluding 7px Aero shadows)
    assert_eq!(app.tabs.canvas.raster.image_data.size, [880, 620]);
    assert_eq!(app.tabs.canvas.viewport.image_size, Vec2::new(880.0, 620.0));
    let receipt_1 = app
        .snip_overlay
        .last_window_capture_receipt
        .as_ref()
        .expect("Window capture receipt must be recorded");
    assert_eq!(receipt_1.hwnd_id, 0x1001);
    assert_eq!(receipt_1.visible_bounds.width(), 880);
    assert_eq!(receipt_1.visible_bounds.height(), 620);
    assert_eq!(
        receipt_1.shadow_trim_margins,
        crate::capture::AeroShadowTrimMargins { left: 7, top: 0, right: 7, bottom: 7 }
    );

    // 2. Capture obscured Window #2 ("Browser Preview", z_order = 1, overlapped by Window #1) via instant window capture
    app.snip_overlay.begin_session_with_snapshot(
        SnipSelectionPurpose::StandardSnip,
        snapshot,
        CaptureRoutingTarget::AnnotateInStudio,
    );
    let obscured_outcome = app
        .snip_overlay
        .capture_instant_single_window(&[mon], Some(0x1002), CaptureRoutingTarget::AnnotateInStudio)
        .expect("Instant capture of obscured window must succeed");
    app.apply_snip_outcome(&ctx, obscured_outcome);

    // Window #2 visible DWM bounds are [300, 180]..[1280, 800] (clamped to 1280x800 desktop -> 980x620)
    assert_eq!(app.tabs.canvas.raster.image_data.size, [980, 620]);
    let receipt_2 = app
        .snip_overlay
        .last_window_capture_receipt
        .as_ref()
        .expect("Receipt for obscured window capture must be recorded");
    assert_eq!(receipt_2.hwnd_id, 0x1002);
    assert!(
        receipt_2.was_obscured && receipt_2.brought_to_focus,
        "Obscured window must be brought to focus prior to capture"
    );
}

#[test]
fn headless_scrolling_window_capture_and_anchor_strip_stitching() {
    let ctx = egui::Context::default();
    let mut app = SoulSnipApp::default();

    // 1. Seed a tall 180x420 synthetic document and extract 5 scrolled 180x140 slices
    // (step = 70px, with moving 20px scrollbar thumb in rightmost columns [160..180)).
    let full_doc =
        crate::capture::ScrollCaptureEngine::synthesize_scrollable_document_image(180, 420);
    let slices = crate::capture::ScrollCaptureEngine::synthesize_scrollable_document_slices(
        &full_doc, 140, 70, 8, true,
    );
    assert_eq!(slices.len(), 5);
    app.snip_overlay.pending_scroll_slices = Some(slices);

    // 2. Trigger TopBarCommand::CaptureScrollingWindow and run a headless UI frame
    app.chrome.topbar.apply_command(TopBarCommand::CaptureScrollingWindow);
    let raw_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0))),
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_input, |ui| {
        app.render_ui(ui);
    });

    // 3. Verify the stitched tall bitmap (180x420) is loaded into the studio canvas
    assert_eq!(app.tabs.canvas.raster.image_data.size, [180, 420]);
    assert_eq!(app.tabs.canvas.viewport.image_size, Vec2::new(180.0, 420.0));

    let stitch_receipt = app
        .snip_overlay
        .last_scrolling_stitch_receipt
        .as_ref()
        .expect("Scrolling stitch receipt must be recorded");
    assert_eq!(stitch_receipt.slices_captured, 5);
    assert_eq!(stitch_receipt.slices_stitched, 5);
    assert_eq!(stitch_receipt.rightmost_scrollbar_mask_px, crate::capture::SCROLLBAR_RIGHT_MASK_PX);
    assert_eq!(stitch_receipt.step_displacements_px, vec![70, 70, 70, 70]);
    assert_eq!(stitch_receipt.stitched_size, [180, 420]);
    assert!(!stitch_receipt.memory_bounded_clamped);
    assert_eq!(
        stitch_receipt.termination_reason,
        crate::capture::StitchTerminationReason::CompletedAllSlices
    );
    assert_eq!(app.snip_overlay.last_wheel_dispatch_receipts.len(), 4);

    // 4. Verify inner content [0..160) across all 420 rows matches ground-truth document pixel-for-pixel
    let inner_w = (180 - crate::capture::SCROLLBAR_RIGHT_MASK_PX) as usize;
    for y in 0..420usize {
        let row_offset = y * 180;
        assert_eq!(
            &app.tabs.canvas.raster.image_data.pixels[row_offset..row_offset + inner_w],
            &full_doc.pixels[row_offset..row_offset + inner_w]
        );
    }
}

#[test]
fn headless_speech_mp3_voice_memo_per_margin_card_and_waveform_scrubber_seek() {
    let ctx = egui::Context::default();
    let mut app = SoulSnipApp::default();
    app.tabs.voice_memo = VoiceMemoState::with_simulated_backend();

    // 1. Create a regional annotation card in the review margin
    let ann_id = app.tabs.canvas.add_rectangle(Pos2::new(120.0, 100.0), Pos2::new(340.0, 220.0));
    app.tabs.canvas.update_annotation_comment(ann_id, "Check modal spacing and voice feedback");

    // 2. Record a voice memo attached directly to `ann_id`
    {
        let session = app.tabs.active_session_mut();
        session.voice_memo.apply_action(
            VoiceMemoAction::StartRecording { annotation_id: Some(ann_id) },
            &mut session.canvas,
        );
    }
    let pcm = crate::audio::synthesize_test_tone_pcm16(
        440.0,
        1200,
        crate::audio::DEFAULT_VOICE_SAMPLE_RATE,
    );
    let f32_samples = crate::audio::pcm16_to_f32(&pcm);
    app.tabs.voice_memo.push_captured_samples_f32(
        &f32_samples,
        crate::audio::DEFAULT_VOICE_SAMPLE_RATE,
        1,
    );
    {
        let session = app.tabs.active_session_mut();
        assert!(
            session.voice_memo.apply_action(VoiceMemoAction::StopRecording, &mut session.canvas)
        );
    }

    assert_eq!(app.tabs.canvas.voice_memos.len(), 1);
    let memo_id = app.tabs.canvas.voice_memos[0].id;
    let mp3_receipt = app.tabs.canvas.voice_memos[0]
        .verify_mp3_bitstream()
        .expect("Card voice memo must produce a valid 16kHz mono 32kbps MP3 bitstream");
    assert_eq!(mp3_receipt.sample_rate, 16_000);
    assert_eq!(mp3_receipt.channels, 1);
    assert_eq!(mp3_receipt.bitrate_kbps, 32);
    assert!(
        mp3_receipt.within_500kb_per_min_budget
            && mp3_receipt.bytes_per_minute <= crate::audio::MAX_MP3_BYTES_PER_MINUTE
    );

    // 3. Render a headless UI frame and verify the margin card displays its per-card voice memo and waveform scrubber
    let raw_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0))),
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_input.clone(), |ui| {
        app.render_ui(ui);
    });

    assert_eq!(
        app.tabs.review_margin.card_voice_memo_counts.get(&ann_id),
        Some(&1),
        "Margin card must report 1 attached 32kbps MP3 voice memo"
    );
    let scrubber_rect = *app
        .tabs
        .review_margin
        .layout
        .memo_scrubber_rects
        .get(&memo_id)
        .expect("Margin card must render an interactive waveform scrubber rect");
    assert!(scrubber_rect.width() >= 56.0 && scrubber_rect.height() >= 14.0);

    // 4. Play, pause, and seek via the waveform scrubber geometry
    {
        let session = app.tabs.active_session_mut();
        session.voice_memo.apply_action(VoiceMemoAction::PlayMemo(memo_id), &mut session.canvas);
    }
    let click_x = scrubber_rect.min.x + scrubber_rect.width() * 0.75;
    let expected_seek_ms = crate::audio::scrubber_pointer_to_seek_ms(
        scrubber_rect,
        click_x,
        app.tabs.canvas.voice_memos[0].duration_ms,
    );
    assert_eq!(expected_seek_ms, 900);
    {
        let session = app.tabs.active_session_mut();
        session.voice_memo.apply_action(
            VoiceMemoAction::SeekPlayback { memo_id, position_ms: expected_seek_ms },
            &mut session.canvas,
        );
    }
    assert_eq!(
        app.tabs.voice_memo.status_playback,
        crate::audio::PlaybackStatus::Playing { memo_id, position_ms: 900, duration_ms: 1200 }
    );

    {
        let session = app.tabs.active_session_mut();
        session.voice_memo.apply_action(VoiceMemoAction::PausePlayback, &mut session.canvas);
    }
    assert_eq!(
        app.tabs.voice_memo.status_playback,
        crate::audio::PlaybackStatus::Paused { memo_id, position_ms: 900, duration_ms: 1200 }
    );

    // 5. Verify AI prompt bundle includes 32kbps MP3 metadata
    let bundle = crate::review_margin::format_prompt_bundle_markdown_with_overview(
        &app.tabs.canvas.overview_notes,
        &app.tabs.canvas.scene.annotations,
        &app.tabs.canvas.voice_memos,
    );
    assert!(bundle.contains("16000 Hz 1ch"));
    assert!(bundle.contains("32kbps MP3"));
}

#[test]
fn headless_structured_markdown_manifest_vector_deltas_and_empty_note_bypass() {
    let ctx = egui::Context::default();
    let mut app = SoulSnipApp::default();
    app.tabs.canvas = CanvasState::new(Vec2::new(1000.0, 500.0));
    app.tabs.canvas.document_name = "sprint4_manifest_scene.png".to_owned();

    let rect_id = app.tabs.canvas.add_rectangle(Pos2::new(100.0, 50.0), Pos2::new(300.0, 150.0));
    let arrow_id = app.tabs.canvas.add_arrow(Pos2::new(150.0, 100.0), Pos2::new(400.0, 250.0));
    let poi_id = app.tabs.canvas.add_point_of_interest(Pos2::new(500.0, 250.0));
    let step_id = app.tabs.canvas.add_step_sequence(Pos2::new(750.0, 350.0));

    // 1. With all notes empty and bypass_empty_manifest_notes == true (default),
    // ExportMarkdownManifest and export_markdown_manifest_to_file bypass creation
    let temp_dir =
        std::env::temp_dir().join(format!("soulsnip_app_plrust019_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&temp_dir);
    std::fs::create_dir_all(&temp_dir).unwrap();
    let skipped_md_path = temp_dir.join("skipped_empty_notes.md");
    app.path_router = resolve_portable_paths(&temp_dir, Some(&temp_dir));
    app.config.save_directory = temp_dir.join("images");
    app.config.export_directory = temp_dir.join("manifests");

    let disk_outcome_empty =
        app.tabs.canvas.export_markdown_manifest_to_file(&skipped_md_path).unwrap();
    assert!(disk_outcome_empty.is_bypassed());
    assert!(
        !skipped_md_path.exists(),
        "Empty notes must bypass Markdown file creation when configured"
    );

    app.chrome.topbar.apply_command(TopBarCommand::ExportMarkdownManifest);
    let raw_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::Vec2::new(1280.0, 800.0),
        )),
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_input.clone(), |ui| {
        app.render_ui(ui);
    });
    assert!(
        app.tabs.review_margin.last_exported_manifest.as_ref().is_some_and(|o| o.is_bypassed())
    );

    // 2. Populate overview notes and regional comments, then dispatch ExportMarkdownManifest
    app.tabs
        .canvas
        .update_overview_notes("Global layout review: tighten hero spacing and align CTA.");
    app.tabs.canvas.update_annotation_comment(rect_id, "Hero CTA bounding box");
    app.tabs.canvas.update_annotation_comment(arrow_id, "Shift CTA +250px X, +150px Y");
    app.tabs.canvas.update_annotation_comment(poi_id, "Focal center anchor");
    app.tabs.canvas.update_annotation_comment(step_id, "Step 1 confirmation click");

    app.chrome.topbar.apply_command(TopBarCommand::ExportMarkdownManifest);
    let _ = ctx.run_ui(raw_input, |ui| {
        app.render_ui(ui);
    });

    let generated_outcome = app
        .tabs
        .review_margin
        .last_exported_manifest
        .as_ref()
        .expect("Manifest outcome must be recorded");
    assert!(!generated_outcome.is_bypassed());

    let manifest =
        generated_outcome.manifest().expect("StructuredMarkdownManifest must be present");
    assert_eq!(manifest.rows.len(), 4);
    assert_eq!(manifest.rows[0].coords_norm_1000, [100, 100, 300, 300]);
    assert_eq!(manifest.rows[1].coords_norm_1000, [150, 200, 400, 500]);
    assert_eq!(manifest.rows[2].coords_norm_1000, [500, 500, 500, 500]);
    assert_eq!(manifest.rows[3].coords_norm_1000, [750, 700, 750, 700]);

    let arrow_delta = manifest.rows[1].vector_delta.expect("Arrow must include VectorDelta");
    assert_eq!(arrow_delta.dx_px, 250);
    assert_eq!(arrow_delta.dy_px, 150);
    assert_eq!(arrow_delta.dx_norm_1000, 250);
    assert_eq!(arrow_delta.dy_norm_1000, 300);

    let md = &manifest.markdown;
    assert!(md.contains("## Overview"));
    assert!(md.contains("Global layout review: tighten hero spacing and align CTA."));
    assert!(md.contains("## Coordinate Table (Pixel & Normalized [0, 1000])"));
    assert!(md.contains("dx=+250, dy=+150 px (norm: +250, +300)"));
    assert!(md.contains("## Vector Displacement Deltas"));
    assert!(md.contains("## Regional Annotations"));

    let written_md_path = temp_dir.join("populated_manifest.md");
    let disk_outcome_populated =
        app.tabs.canvas.export_markdown_manifest_to_file(&written_md_path).unwrap();
    assert!(!disk_outcome_populated.is_bypassed());
    assert!(written_md_path.exists());

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[test]
fn headless_complete_smart_png_container_bidirectional_restore_with_vector_state_manifest_and_mp3_audio()
 {
    let ctx = egui::Context::default();
    let mut app = SoulSnipApp::default();
    app.tabs.voice_memo = VoiceMemoState::with_simulated_backend();
    app.tabs.canvas = CanvasState::new(Vec2::new(800.0, 500.0));
    app.tabs.canvas.document_name = "sprint4_smart_png_bundle.png".to_owned();
    app.tabs
        .canvas
        .update_overview_notes("Sprint 4 Smart PNG single-file bundle with MP3 voice memo.");

    let rect_id = app.tabs.canvas.add_rectangle(Pos2::new(80.0, 60.0), Pos2::new(280.0, 200.0));
    let arrow_id = app.tabs.canvas.add_arrow(Pos2::new(300.0, 120.0), Pos2::new(500.0, 260.0));
    let callout_id = app.tabs.canvas.add_text_callout(
        Pos2::new(540.0, 80.0),
        "Confirm contrast & spacing",
        Some(Pos2::new(400.0, 180.0)),
    );
    for id in [arrow_id, callout_id] {
        assert!(app.tabs.canvas.attach_comment_box(id));
    }
    app.tabs.canvas.update_annotation_comment(rect_id, "Card container bounds");
    app.tabs.canvas.update_annotation_comment(arrow_id, "Move CTA +200px right");

    // Record a 16kHz mono 32kbps MP3 voice memo attached to `rect_id`
    let pcm: Vec<i16> = (0..3200).map(|_| 10922i16).collect();
    let memo_id = app
        .tabs
        .canvas
        .add_voice_memo_pcm16(Some(rect_id), pcm)
        .expect("Voice memo creation must succeed");
    assert_eq!(memo_id, 1);

    let temp_dir =
        std::env::temp_dir().join(format!("soulsnip_app_plrust020_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&temp_dir);
    std::fs::create_dir_all(&temp_dir).unwrap();
    let png_path = temp_dir.join("sprint4_smart_png_bundle.png");

    // 1. Export single-file Smart PNG container to disk
    let receipt = app
        .tabs
        .canvas
        .export_smart_png_to_file(&png_path, false)
        .expect("Smart PNG single-file export must succeed");
    assert!(receipt.valid_png_signature);
    assert!(receipt.standard_viewer_compatible);
    assert!(receipt.has_version_chunk);
    assert!(receipt.has_manifest_itxt && receipt.has_manifest_ztxt);
    assert!(receipt.has_state_itxt && receipt.has_state_ztxt);
    assert!(receipt.has_audio_itxt && receipt.has_audio_ztxt);
    assert_eq!(receipt.annotation_count, 3);
    assert_eq!(receipt.voice_memo_count, 1);
    assert!(!app.tabs.canvas.is_dirty);

    // Verify only the single .png file exists in `temp_dir` (zero sidecar .json, .mp3, or .wav files)
    let dir_files: Vec<_> = std::fs::read_dir(&temp_dir).unwrap().filter_map(Result::ok).collect();
    assert_eq!(dir_files.len(), 1);
    assert_eq!(dir_files[0].path(), png_path);

    // 2. Import the exported Smart PNG into a completely fresh SoulSnipApp instance and render a headless UI frame
    let mut restored_app = SoulSnipApp::default();
    restored_app.tabs.voice_memo = VoiceMemoState::with_simulated_backend();
    let doc = restored_app
        .tabs
        .canvas
        .import_smart_png_from_file(&png_path)
        .expect("Smart PNG import from disk must succeed");
    assert_eq!(doc.metadata.annotations.len(), 3);
    assert_eq!(doc.metadata.voice_memos.len(), 1);
    assert_eq!(doc.metadata.voice_memos[0].format, crate::audio::DEFAULT_MP3_MIME_FORMAT);

    let raw_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::Vec2::new(1280.0, 800.0),
        )),
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_input, |ui| {
        restored_app.render_ui(ui);
    });

    assert_eq!(restored_app.tabs.canvas.document_name, "sprint4_smart_png_bundle.png");
    assert_eq!(restored_app.tabs.canvas.viewport.image_size, app.tabs.canvas.viewport.image_size);
    assert_eq!(
        restored_app.tabs.canvas.raster.image_data.pixels,
        app.tabs.canvas.raster.image_data.pixels
    );
    assert_eq!(restored_app.tabs.canvas.overview_notes, app.tabs.canvas.overview_notes);
    assert_eq!(restored_app.tabs.canvas.scene.annotations, app.tabs.canvas.scene.annotations);
    assert_eq!(restored_app.tabs.canvas.voice_memos, app.tabs.canvas.voice_memos);
    assert_eq!(restored_app.tabs.canvas.scene.annotations[2].id, callout_id);
    assert_eq!(restored_app.tabs.review_margin.layout.card_screen_rects.len(), 3);
    assert_eq!(restored_app.tabs.review_margin.card_voice_memo_counts.get(&rect_id), Some(&1));

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[test]
fn headless_clipboard_pipeline_auto_copy_on_save_and_portable_config_roundtrip() {
    let temp_dir =
        std::env::temp_dir().join(format!("soulsnip_app_plrust021_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&temp_dir);
    std::fs::create_dir_all(&temp_dir).unwrap();
    std::fs::write(temp_dir.join(".portable"), b"").unwrap();

    let ctx = egui::Context::default();
    let mut app = SoulSnipApp::with_portable_root(&temp_dir, None)
        .expect("Portable SoulSnipApp initialization must succeed");
    app.tabs.voice_memo = VoiceMemoState::with_simulated_backend();

    assert!(app.path_router.is_portable);
    assert!(temp_dir.join("config.ini").is_file());
    assert_eq!(app.config.quick_snip_clipboard, crate::config::QuickSnipClipboardMode::Path);

    // Add annotations and comment
    let rect_id = app.tabs.canvas.add_rectangle(Pos2::new(20.0, 20.0), Pos2::new(140.0, 100.0));
    app.tabs.canvas.update_annotation_comment(rect_id, "Check clipboard path and DIB output");
    // Ensure prefer_markdown_path_when_notes_exist is false for step 1 so we verify the .png path directly
    app.config.prefer_markdown_path_when_notes_exist = false;

    // 1. Save in default `QuickSnipClipboard=path` mode -> copies clean file path without CF_HDROP or CF_DIB
    let (saved_png, _png_rcpt, clip_rcpt_opt) = app
        .save_current_document_to_configured_dir("clipboard_path_mode.png")
        .expect("Configured save in path mode must succeed");
    assert!(saved_png.is_file());
    let receipt_path = clip_rcpt_opt.expect("Clipboard receipt must be returned on save");
    assert_eq!(receipt_path.mode, crate::config::QuickSnipClipboardMode::Path);
    assert!(receipt_path.utf16le_byte_len > 0);
    assert!(!receipt_path.has_cf_hdrop);
    assert!(receipt_path.dib_header.is_none());
    assert_eq!(receipt_path.png_byte_len, 0);
    assert_eq!(
        receipt_path.copied_plain_text.as_deref(),
        Some(crate::clipboard::normalize_clean_clipboard_path(&saved_png).unwrap().as_str())
    );

    // 2. Switch to `QuickSnipClipboard=both`, persist to config.ini, and save -> writes both CF_UNICODETEXT and CF_DIB + PNG
    app.config.quick_snip_clipboard = crate::config::QuickSnipClipboardMode::Both;
    crate::config::save_config_to_path(&app.config, &app.path_router.config_file_path)
        .expect("Saving updated config.ini must succeed");
    let reloaded_cfg = crate::config::load_config_from_path(&app.path_router.config_file_path)
        .expect("Reloading config.ini must succeed");
    assert_eq!(reloaded_cfg.quick_snip_clipboard, crate::config::QuickSnipClipboardMode::Both);

    let (saved_both_png, _both_png_rcpt, both_clip_opt) = app
        .save_current_document_to_configured_dir("clipboard_both_mode.png")
        .expect("Configured save in both mode must succeed");
    assert!(saved_both_png.is_file());
    let receipt_both = both_clip_opt.expect("Clipboard receipt must be returned in both mode");
    assert_eq!(receipt_both.mode, crate::config::QuickSnipClipboardMode::Both);
    assert!(receipt_both.utf16le_byte_len > 0);
    assert!(!receipt_both.has_cf_hdrop);
    assert!(receipt_both.dib_header.is_some());
    assert!(receipt_both.png_byte_len > 0);
    assert!(
        receipt_both
            .copied_plain_text
            .as_deref()
            .unwrap()
            .contains("Check clipboard path and DIB output")
    );

    // 3. Switch to `QuickSnipClipboard=image` and trigger `TopBarCommand::CopyFlattenedImage` + `PasteImage` through UI pass
    app.config.quick_snip_clipboard = crate::config::QuickSnipClipboardMode::Image;
    app.chrome.topbar.apply_command(TopBarCommand::CopyFlattenedImage);
    let raw_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::Vec2::new(1280.0, 800.0),
        )),
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_input, |ui| {
        app.render_ui(ui);
    });
    let receipt_img = app.clipboard.last_receipt.as_ref().unwrap();
    assert_eq!(receipt_img.mode, crate::config::QuickSnipClipboardMode::Image);
    assert!(receipt_img.copied_plain_text.is_none());
    assert!(receipt_img.dib_header.is_some());
    assert!(receipt_img.png_byte_len > 0);

    let copied_img = app
        .clipboard
        .read_image()
        .expect("read_image must succeed")
        .expect("copied image must be present");

    let mut pasted_app = SoulSnipApp::default();
    pasted_app
        .clipboard
        .copy_image_dib_and_png(&copied_img)
        .expect("seed clipboard for paste test");
    pasted_app.chrome.topbar.apply_command(TopBarCommand::PasteImage);
    let raw_input_2 = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::Vec2::new(1280.0, 800.0),
        )),
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_input_2, |ui| {
        pasted_app.render_ui(ui);
    });
    assert_eq!(
        pasted_app.tabs.canvas.viewport.image_size,
        Vec2::new(copied_img.width() as f32, copied_img.height() as f32)
    );
    assert_eq!(pasted_app.tabs.canvas.raster.image_data.pixels, copied_img.pixels);

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[test]
fn headless_air_gapped_security_tray_editor_and_inno_setup_lifecycle() {
    let temp_dir =
        std::env::temp_dir().join(format!("soulsnip_app_plrust022_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&temp_dir);
    let install_dir = temp_dir.join("SoulSnip");

    // 1. Simulate Inno Setup installation in Portable + AirGappedMode=true
    let layout = crate::installer::simulate_inno_setup_install(&install_dir, None, true, true)
        .expect("Simulated Inno Setup install must succeed");
    assert!(layout.executable_path.is_file());
    assert!(layout.config_ini_path.is_file());

    let ctx = egui::Context::default();
    let mut app = SoulSnipApp::with_portable_root(&install_dir, None)
        .expect("SoulSnipApp initialization from installed root must succeed");

    assert!(app.config.air_gapped_mode);
    assert!(app.security_guard.is_air_gapped());
    assert!(app.tray_daemon.air_gapped_mode);

    // 2. Verify the cooperative offline policy without claiming OS network isolation.
    let sec_rcpt = crate::security::verify_air_gap_policy(&mut app.security_guard);
    assert!(sec_rcpt.air_gapped_active);
    assert!(sec_rcpt.guard_policy_verified);
    assert!(!sec_rcpt.zero_egress_verified);
    assert_eq!(sec_rcpt.blocked_socket_attempts, 3);
    assert_eq!(sec_rcpt.blocked_url_attempts, 1);

    // 3. Left-click restores the editor from the tray.
    app.chrome.state.is_minimized = true;
    app.tray_daemon.studio_parked_in_tray = true;
    let default_click_action = app.handle_tray_click(
        &ctx,
        crate::tray::TrayClickKind::SingleLeftClick,
        false,
        [1840, 1050],
    );
    assert_eq!(default_click_action, crate::tray::TrayDaemonAction::RestoreStudioWindow);
    assert!(!app.tray_daemon.studio_parked_in_tray);
    assert!(!app.snip_overlay.is_active());

    let raw_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::Vec2::new(1280.0, 800.0),
        )),
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_input, |ui| {
        app.render_ui(ui);
    });
    assert_eq!(app.rendered_frames, 1);

    // 4. Simulate uninstall and verify application removal preserves user settings.
    let uninstall_rcpt = crate::installer::simulate_inno_setup_uninstall(&layout)
        .expect("Simulated Inno Setup uninstall must succeed");
    assert!(uninstall_rcpt.clean_uninstall_verified);
    assert!(install_dir.exists());
    assert!(layout.config_ini_path.is_file());

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[test]
fn headless_geometric_shapes_status_stamps_and_same_tool_selection() {
    let ctx = egui::Context::default();
    let mut app = SoulSnipApp::default();

    // 1. Select Ellipse tool via keyboard shortcut E and add an Ellipse
    app.chrome.topbar.apply_command(TopBarCommand::SelectTool(CanvasTool::Ellipse));
    assert_eq!(app.chrome.topbar.active_tool, CanvasTool::Ellipse);
    let ellipse_id = app.tabs.canvas.add_ellipse(Pos2::new(60.0, 50.0), Pos2::new(220.0, 150.0));

    // 2. Select Line tool via keyboard shortcut L and add a straight Line
    app.chrome.topbar.apply_command(TopBarCommand::SelectTool(CanvasTool::Line));
    assert_eq!(app.chrome.topbar.active_tool, CanvasTool::Line);
    let line_id = app.tabs.canvas.add_line(Pos2::new(240.0, 80.0), Pos2::new(420.0, 200.0));

    // 3. Restore legacy Checkmark, Warning, and Cross stamps through the data API.
    app.chrome.topbar.set_active_tool(CanvasTool::Select);
    let s1 = app
        .tabs
        .canvas
        .add_status_stamp(Pos2::new(120.0, 260.0), crate::canvas::StatusStampKind::Checkmark);
    let s2 = app
        .tabs
        .canvas
        .add_status_stamp(Pos2::new(200.0, 260.0), crate::canvas::StatusStampKind::Warning);
    let s3 = app
        .tabs
        .canvas
        .add_status_stamp(Pos2::new(280.0, 260.0), crate::canvas::StatusStampKind::Cross);
    app.tabs.canvas.update_annotation_comment(ellipse_id, "Circle around misaligned avatar");
    app.tabs.canvas.update_annotation_comment(line_id, "Baseline reference rule");
    app.tabs.canvas.update_annotation_comment(s1, "Approved spacing");

    assert_eq!(app.tabs.canvas.scene.annotations.len(), 5);
    assert_eq!(app.tabs.canvas.scene.annotations[2].marker_tag(), "[B1]");
    assert_eq!(app.tabs.canvas.scene.annotations[3].marker_tag(), "[B2]");
    assert_eq!(app.tabs.canvas.scene.annotations[4].marker_tag(), "[B3]");

    // 4. Render a headless UI pass and verify same-tool click-to-select
    let raw_input_1 = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::Vec2::new(1280.0, 800.0),
        )),
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_input_1, |ui| {
        app.render_ui(ui);
    });
    let vp_rect = app.tabs.canvas.viewport.last_viewport_rect.unwrap();
    let s1_screen = app.tabs.canvas.viewport.doc_to_screen(Pos2::new(120.0, 260.0), vp_rect);

    // Legacy stamps remain selectable and movable with Select.
    app.tabs.canvas.begin_pointer_interaction(s1_screen, vp_rect, CanvasTool::Select, false, false);
    assert_eq!(app.tabs.canvas.scene.selected_id, Some(s1));
    assert_eq!(app.tabs.canvas.scene.annotations.len(), 5);
    app.tabs.canvas.end_pointer_interaction(s1_screen, vp_rect);
    assert_eq!(app.tabs.canvas.scene.annotations.len(), 5);

    // 5. Smart PNG round-trip preserves Ellipse, Line, and StatusStamp kinds & coordinates
    let png_bytes = app
        .tabs
        .canvas
        .export_smart_png("plrust012_shapes.png", false)
        .expect("Smart PNG export must succeed");
    let mut restored = CanvasState::new(Vec2::new(320.0, 240.0));
    let doc = restored.import_smart_png(&png_bytes).expect("Smart PNG import must succeed");
    assert_eq!(doc.metadata.annotations.len(), 5);
    assert_eq!(restored.scene.annotations.len(), 5);
    assert_eq!(restored.scene.annotations[0].id, ellipse_id);
    assert_eq!(restored.scene.annotations[1].id, line_id);
    assert_eq!(restored.scene.annotations[2].id, s1);
    assert_eq!(restored.scene.annotations[3].id, s2);
    assert_eq!(restored.scene.annotations[4].id, s3);
}

#[test]
fn ux029_headless_toolbar_note_point_dropdowns_and_shape_only_auto_comments() {
    use crate::topbar::ToolSubmenu;
    for (submenu, expected, row_label) in [
        (ToolSubmenu::Note, CanvasTool::Ellipse, "Ellipse"),
        (ToolSubmenu::Point, CanvasTool::Arrow, "Arrow"),
        (ToolSubmenu::Cut, CanvasTool::CutVertical, "Cut Vertical"),
    ] {
        let ctx = egui::Context::default();
        let mut app = SoulSnipApp::default();
        app.chrome.topbar.active_submenu = Some(submenu);
        ux024_frame(&mut app, &ctx, vec![], egui::Modifiers::NONE);
        ux024_frame(&mut app, &ctx, vec![], egui::Modifiers::NONE);
        let dropdown = app.chrome.topbar.open_dropdown_rect.unwrap();
        assert!(is_point_in_interactive_rects(
            dropdown.center(),
            &app.chrome.topbar.interactive_rects
        ));
        let zoom = app.tabs.canvas.viewport.zoom;
        ux024_frame(
            &mut app,
            &ctx,
            vec![
                egui::Event::PointerMoved(dropdown.center()),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0.0, 40.0),
                    phase: egui::TouchPhase::Move,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            egui::Modifiers::NONE,
        );
        assert_eq!(app.tabs.canvas.viewport.zoom, zoom);
        // The button owns label_rect; row_rect also spans the non-clickable shortcut gap.
        let row = app
            .chrome
            .topbar
            .last_dropdown_rows
            .iter()
            .find(|row| row.label == row_label)
            .unwrap()
            .label_rect
            .center();
        ux024_frame(&mut app, &ctx, vec![egui::Event::PointerMoved(row)], egui::Modifiers::NONE);
        for pressed in [true, false] {
            ux024_frame(
                &mut app,
                &ctx,
                vec![egui::Event::PointerButton {
                    pos: row,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }],
                egui::Modifiers::NONE,
            );
        }
        assert_eq!(app.chrome.topbar.active_tool, expected);
        assert_eq!(app.chrome.topbar.active_submenu, None);
        assert!(app.tabs.canvas.scene.annotations.is_empty(), "menu clicks must not reach canvas");
        match submenu {
            ToolSubmenu::Note => assert_eq!(app.chrome.topbar.active_note_tool, expected),
            ToolSubmenu::Point => assert_eq!(app.chrome.topbar.active_point_tool, expected),
            ToolSubmenu::Cut => assert_eq!(app.chrome.topbar.active_cut_tool, expected),
        }
    }
    for tool in [
        CanvasTool::Rectangle,
        CanvasTool::Ellipse,
        CanvasTool::Line,
        CanvasTool::Arrow,
        CanvasTool::PointOfInterest,
        CanvasTool::StepSequence,
        CanvasTool::TextCallout,
    ] {
        let ctx = egui::Context::default();
        let mut app = SoulSnipApp::default();
        app.chrome.topbar.review_margin_open = false;
        ux024_create_with_pointer(&mut app, &ctx, tool, egui::Modifiers::NONE);
        let id = app.tabs.canvas.scene.selected_id.expect("pointer creates annotation");
        let note = matches!(tool, CanvasTool::Rectangle | CanvasTool::Ellipse);
        let auto_ref = !note;
        assert_eq!(app.tabs.canvas.scene.annotations[0].has_comment_box, note, "{tool:?}");
        assert_eq!(app.chrome.topbar.review_margin_open, note || auto_ref, "{tool:?}");
        assert_eq!(app.tabs.review_margin.pending_comment_focus_id, note.then_some(id), "{tool:?}");
        assert_eq!(app.tabs.review_margin.pending_overview_focus, auto_ref, "{tool:?}");
        if auto_ref {
            assert!(app.tabs.canvas.scene.annotations[0].is_overview_reference());
            assert!(app.tabs.canvas.active_callout_editor_id.is_none());
            ux024_frame(
                &mut app,
                &ctx,
                vec![egui::Event::Text("Overview text".into())],
                egui::Modifiers::NONE,
            );
            assert_eq!(app.tabs.canvas.overview_notes, "Overview text");
        }
        if !note {
            assert!(
                crate::canvas::AnnotationScene::build_consolidated_review_groups(
                    &app.tabs.canvas.scene.annotations
                )
                .is_empty()
            );
            assert_ne!(
                ctx.memory(|m| m.focused()),
                Some(egui::Id::new(("soulsnip_card_comment_editor", id)))
            );
        }
    }
    let mut app = SoulSnipApp::default();
    app.chrome.topbar.set_active_tool(CanvasTool::Ellipse);
    app.chrome.topbar.set_active_tool(CanvasTool::Arrow);
    app.tabs.open_new_blank_tab(None, &mut app.chrome, &mut app.config);
    app.chrome.topbar.set_active_tool(CanvasTool::Rectangle);
    app.chrome.topbar.set_active_tool(CanvasTool::Line);
    assert!(app.tabs.switch_to_tab(0, &mut app.chrome, &mut app.config));
    assert_eq!(app.chrome.topbar.active_note_tool, CanvasTool::Ellipse);
    assert_eq!(app.chrome.topbar.active_point_tool, CanvasTool::Arrow);
    assert!(app.tabs.switch_to_tab(1, &mut app.chrome, &mut app.config));
    assert_eq!(app.chrome.topbar.active_note_tool, CanvasTool::Rectangle);
    assert_eq!(app.chrome.topbar.active_point_tool, CanvasTool::Line);
}

#[test]
fn headless_topbar_streamlined_file_menu_labels_and_hotkey_column_separation() {
    for dpi_scale in [1.0_f32, 1.5_f32] {
        let ctx = egui::Context::default();
        ctx.set_pixels_per_point(dpi_scale);
        let mut app = SoulSnipApp::default();

        app.chrome.topbar.active_menu = Some(crate::topbar::TopBarMenu::File);
        let raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::Vec2::new(1280.0, 800.0),
            )),
            ..Default::default()
        };
        let _ = ctx.run_ui(raw_input, |ui| {
            app.render_ui(ui);
        });

        let rows = &app.chrome.topbar.last_dropdown_rows;
        assert_eq!(rows.len(), 8);
        assert_eq!(rows[0].label, "New >");
        assert_eq!(rows[1].label, "Capture >");
        assert_eq!(rows[5].label, "Export >");
        assert_eq!(rows[6].label, "Close Active Tab");
        assert_eq!(rows[7].label, "Exit");

        for row in rows {
            assert!(
                crate::topbar::is_concise_menu_label(&row.label),
                "policy violation on File menu row '{}'",
                row.label
            );
            assert!(
                !row.has_collision(),
                "policy violation at DPI {dpi_scale} on File menu row '{}'",
                row.label
            );
            if let Some(gap) = row.label_shortcut_gap() {
                assert!(
                    gap >= crate::topbar::MIN_MENU_SHORTCUT_GAP_PX - 1.0,
                    "Expected >= {}px gap on '{}', got {gap:.2}px",
                    crate::topbar::MIN_MENU_SHORTCUT_GAP_PX,
                    row.label
                );
            }
        }
    }
}

#[test]
fn headless_autonaming_quick_export_settings_bar_and_one_click_copy() {
    let temp_dir =
        std::env::temp_dir().join(format!("soulsnip_app_tweak004_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&temp_dir);
    std::fs::create_dir_all(&temp_dir).unwrap();
    std::fs::write(temp_dir.join(".portable"), b"").unwrap();

    let ctx = egui::Context::default();
    let mut app = SoulSnipApp::with_portable_root(&temp_dir, None)
        .expect("Portable SoulSnipApp initialization must succeed");
    app.tabs.canvas = CanvasState::new(Vec2::new(2000.0, 1000.0));
    let ann_id = app.tabs.canvas.add_rectangle(Pos2::new(100.0, 100.0), Pos2::new(600.0, 400.0));
    app.tabs.canvas.update_annotation_comment(ann_id, "Tighten button padding");

    // 1. Render initial frame -> verify Name: field, Browse Folder button, Clip, Comp, Opt, and Copy button rects exist
    let raw_input_1 = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::Vec2::new(1280.0, 800.0),
        )),
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_input_1, |ui| {
        app.render_ui(ui);
    });

    assert!(app.tabs.review_margin.export_base_name.starts_with("SoulSnip_"));
    assert!(app.tabs.review_margin.layout.last_name_input_rect.is_some());
    assert!(app.tabs.review_margin.layout.last_browse_folder_button_rect.is_some());
    assert!(app.tabs.review_margin.layout.last_clip_toggle_rect.is_some());
    assert!(app.tabs.review_margin.layout.last_comp_toggle_rect.is_some());
    assert!(app.tabs.review_margin.layout.last_opt_toggle_rect.is_some());
    assert!(app.tabs.review_margin.layout.last_quick_copy_button_rect.is_some());

    // 2. Toggle Clip -> Files, Comp -> On, Opt -> 1280, and select a custom destination subfolder inside portable root
    let custom_dest = temp_dir.join("custom_exports");
    {
        let session = app.tabs.active_session_mut();
        session.review_margin.pending_folder_selection_override = Some(custom_dest.clone());
        session.review_margin.apply_action(
            crate::review_margin::ReviewMarginAction::BrowseDestinationFolder,
            &mut session.canvas,
        );
        session.review_margin.apply_action(
            crate::review_margin::ReviewMarginAction::SetClipMode(
                crate::config::QuickClipMode::Files,
            ),
            &mut session.canvas,
        );
        session.review_margin.apply_action(
            crate::review_margin::ReviewMarginAction::ToggleCompositeExport,
            &mut session.canvas,
        );
        session.review_margin.apply_action(
            crate::review_margin::ReviewMarginAction::CycleImageOptimization,
            &mut session.canvas,
        );
        session.review_margin.apply_action(
            crate::review_margin::ReviewMarginAction::UpdateExportBaseName(
                "SoulSnip_2026-04-02_14-12".to_owned(),
            ),
            &mut session.canvas,
        );
        session.review_margin.apply_action(
            crate::review_margin::ReviewMarginAction::TriggerQuickCopy,
            &mut session.canvas,
        );
    }

    let raw_input_2 = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::Vec2::new(1280.0, 800.0),
        )),
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_input_2, |ui| {
        app.render_ui(ui);
    });

    // Verify Quick Export receipt and persisted config
    let rcpt = app
        .tabs
        .review_margin
        .last_quick_copy_receipt
        .as_ref()
        .expect("1-Click Quick Copy must populate QuickCopyExportReceipt");
    assert_eq!(rcpt.export_base_name, "Review 1");
    assert_eq!(app.tabs.review_margin.export_base_name, "SoulSnip_2026-04-02_14-12");
    let workspace_directory =
        app.tabs.canvas.review_workspace.as_ref().unwrap().directory().unwrap();
    assert_eq!(workspace_directory.file_name().unwrap(), "SoulSnip_2026-04-02_14-12.soulsnip");
    assert!(
        crate::config::strip_verbatim_prefix(workspace_directory)
            .starts_with(crate::config::strip_verbatim_prefix(&custom_dest))
    );
    assert_eq!(rcpt.saved_png_path.parent(), Some(workspace_directory));
    assert_eq!(rcpt.clip_mode, crate::config::QuickClipMode::Files);
    assert!(rcpt.composite_export);
    assert_eq!(rcpt.image_optimization, crate::config::ImageOptimizationPreset::Max1280);
    assert!(rcpt.saved_png_path.is_file());
    assert_eq!(rcpt.exported_dimensions[0], 1280);
    assert!(rcpt.clipboard_receipt.is_some());

    // Reload config.ini from disk and verify Clip, Comp, Opt, and destination directory persisted
    let reloaded_cfg = crate::config::load_config_from_path(&app.path_router.config_file_path)
        .expect("Reloading persisted config.ini must succeed");
    assert_eq!(reloaded_cfg.quick_clip_mode(), crate::config::QuickClipMode::Files);
    assert!(reloaded_cfg.composite_export);
    assert_eq!(reloaded_cfg.image_optimization, crate::config::ImageOptimizationPreset::Max1280);

    // 3. Commit a new capture with a hovered window target -> autoname updates to <WindowName>_<YYYY-MM-DD_HH-mm>
    // while Clip, Comp, and Opt persist across captures
    app.snip_overlay.hovered_window_target = Some(crate::capture::WindowSnapTarget {
        hwnd_id: 99,
        title: "Cursor Studio: src/app.rs *".to_owned(),
        visible_bounds: crate::capture::VirtualDesktopBounds {
            min_x: 0,
            min_y: 0,
            max_x: 800,
            max_y: 600,
        },
        raw_window_bounds: crate::capture::VirtualDesktopBounds {
            min_x: 0,
            min_y: 0,
            max_x: 800,
            max_y: 600,
        },
        z_order: 0,
    });
    let captured_img = egui::ColorImage::filled([640, 480], Color32::from_rgb(30, 40, 50));
    app.apply_snip_outcome(
        &ctx,
        SnipOverlayOutcome::Committed {
            cropped_image: captured_img,
            region: crate::capture::CropRegion {
                x: 0,
                y: 0,
                width: 640,
                height: 480,
                monitor_id: Some(1),
            },
            routing_target: CaptureRoutingTarget::AnnotateInStudio,
        },
    );
    assert!(app.tabs.review_margin.export_base_name.starts_with("Cursor_Studio_src_app.rs_"));
    for &ch in crate::config::FORBIDDEN_FILENAME_CHARS {
        assert!(!app.tabs.review_margin.export_base_name.contains(ch));
    }
    assert_eq!(app.config.quick_clip_mode(), crate::config::QuickClipMode::Files);
    assert!(app.config.composite_export);
    assert_eq!(app.config.image_optimization, crate::config::ImageOptimizationPreset::Max1280);

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[test]
fn headless_multi_tab_screenshots_preserve_existing_tabs_and_switch_cleanly() {
    let ctx = egui::Context::default();
    let mut app = SoulSnipApp::default();
    app.tabs.voice_memo = VoiceMemoState::with_simulated_backend();

    assert_eq!(app.tabs.len(), 1);
    assert_eq!(app.tabs.active_tab_index, 0);

    // 1. First screenshot populates Tab #1 (since initial tab is untouched)
    let img1 = egui::ColorImage::filled([640, 400], Color32::from_rgb(20, 60, 120));
    app.apply_snip_outcome(
        &ctx,
        SnipOverlayOutcome::Committed {
            cropped_image: img1,
            region: crate::capture::CropRegion {
                x: 0,
                y: 0,
                width: 640,
                height: 400,
                monitor_id: Some(1),
            },
            routing_target: CaptureRoutingTarget::AnnotateInStudio,
        },
    );
    assert_eq!(app.tabs.len(), 1);
    assert_eq!(app.tabs.active_tab_index, 0);
    assert_eq!(app.tabs.canvas.raster.image_data.size, [640, 400]);

    // Add annotations and overview notes on Tab #1
    let tab1_rect_id =
        app.tabs.canvas.add_rectangle(Pos2::new(40.0, 50.0), Pos2::new(200.0, 160.0));
    app.tabs.canvas.update_annotation_comment(tab1_rect_id, "Tab 1 primary annotation");
    app.tabs.canvas.update_overview_notes("Tab 1 overview notes preserved across captures");

    // 2. Second screenshot automatically opens Tab #2 without closing or overwriting Tab #1!
    let img2 = egui::ColorImage::filled([900, 520], Color32::from_rgb(120, 40, 60));
    app.apply_snip_outcome(
        &ctx,
        SnipOverlayOutcome::Committed {
            cropped_image: img2,
            region: crate::capture::CropRegion {
                x: 0,
                y: 0,
                width: 900,
                height: 520,
                monitor_id: Some(1),
            },
            routing_target: CaptureRoutingTarget::AnnotateInStudio,
        },
    );
    assert_eq!(
        app.tabs.len(),
        2,
        "Second screenshot must open a new tab rather than overwriting Tab #1"
    );
    assert_eq!(app.tabs.active_tab_index, 1);
    assert_eq!(app.tabs.canvas.raster.image_data.size, [900, 520]);
    assert!(app.tabs.canvas.scene.annotations.is_empty());
    assert!(app.tabs.canvas.overview_notes.is_empty());

    // Add an arrow annotation on Tab #2
    let tab2_arrow_id = app.tabs.canvas.add_arrow(Pos2::new(100.0, 100.0), Pos2::new(300.0, 240.0));
    app.tabs.canvas.update_annotation_comment(tab2_arrow_id, "Tab 2 arrow annotation");

    // 3. Render a UI pass -> verify tab bar and tab pill rects are recorded and gated
    let raw_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::Vec2::new(1280.0, 800.0),
        )),
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_input.clone(), |ui| {
        app.render_ui(ui);
    });
    assert!(app.tabs.last_tab_bar_rect.is_some());
    assert!(app.tabs.last_new_tab_button_rect.is_some());
    assert!(app.tabs.last_new_window_button_rect.is_some());
    assert!(app.tabs[0].tab_rect.is_some());
    assert!(app.tabs[1].tab_rect.is_some());

    // 4. Switch back to Tab #1 -> verify Tab #1's 640x400 image, rectangle annotation, and overview notes are intact
    assert!(app.tabs.switch_to_tab(0, &mut app.chrome, &mut app.config));
    assert_eq!(app.tabs.active_tab_index, 0);
    assert_eq!(app.tabs.canvas.raster.image_data.size, [640, 400]);
    assert_eq!(app.tabs.canvas.scene.annotations.len(), 1);
    assert_eq!(app.tabs.canvas.scene.annotations[0].id, tab1_rect_id);
    assert_eq!(app.tabs.canvas.scene.annotations[0].comment, "Tab 1 primary annotation");
    assert_eq!(app.tabs.canvas.overview_notes, "Tab 1 overview notes preserved across captures");

    // 5. Cycle tabs with TopBarCommand::NextTab (Ctrl+Tab) and PreviousTab (Ctrl+Shift+Tab)
    app.chrome.topbar.apply_command(TopBarCommand::NextTab);
    let _ = ctx.run_ui(raw_input.clone(), |ui| {
        app.render_ui(ui);
    });
    assert_eq!(app.tabs.active_tab_index, 1);
    assert_eq!(app.tabs.canvas.raster.image_data.size, [900, 520]);
    assert_eq!(app.tabs.canvas.scene.annotations.len(), 1);
    assert_eq!(app.tabs.canvas.scene.annotations[0].id, tab2_arrow_id);

    app.chrome.topbar.apply_command(TopBarCommand::PreviousTab);
    let _ = ctx.run_ui(raw_input.clone(), |ui| {
        app.render_ui(ui);
    });
    assert_eq!(app.tabs.active_tab_index, 0);

    // 6. Open a 3rd tab via TopBarCommand::NewTab (Ctrl+T) and test OpenInNewWindow (Ctrl+Shift+N)
    app.chrome.topbar.apply_command(TopBarCommand::NewTab);
    app.chrome.topbar.apply_command(TopBarCommand::OpenInNewWindow);
    let _ = ctx.run_ui(raw_input.clone(), |ui| {
        app.render_ui(ui);
    });
    assert_eq!(app.tabs.len(), 3);
    assert_eq!(app.tabs.active_tab_index, 2);
    assert!(app.tabs.canvas.is_blank_sketchpad);
    assert_eq!(app.tabs.spawned_window_count, 1);
    let handoff_path = app
        .tabs
        .last_spawned_window_path
        .clone()
        .expect("OpenInNewWindow must write a Smart PNG snapshot handoff file");
    assert!(handoff_path.is_file());
    let _ = std::fs::remove_file(&handoff_path);

    // 7. Close active Tab #3 via TopBarCommand::CloseActiveTab (Ctrl+W) and confirm Delete.
    app.chrome.topbar.apply_command(TopBarCommand::CloseActiveTab);
    let _ = ctx.run_ui(raw_input, |ui| {
        app.render_ui(ui);
    });
    assert_eq!(app.tabs.len(), 3);
    let delete = ux025_text_center(&mut app, &ctx, "Delete");
    ux025_click(&mut app, &ctx, delete);
    assert_eq!(app.tabs.len(), 2);
    assert_eq!(app.tabs.active_tab_index, 1);
    assert_eq!(app.tabs.canvas.raster.image_data.size, [900, 520]);
}

#[test]
fn headless_thinner_tether_outside_deselect_and_cross_tab_select_box_cut_copy_paste() {
    let ctx = egui::Context::default();
    let mut app = SoulSnipApp::default();

    // 1. Populate Tab #1 with a 300x200 image and add a component annotation
    let mut img_tab1 = egui::ColorImage::filled([300, 200], Color32::from_rgb(30, 60, 90));
    // Paint a distinct bright gold block inside (120..220, 90..170) so we can verify region copy/cut/paste
    for y in 90..170 {
        for x in 120..220 {
            img_tab1.pixels[y * 300 + x] = Color32::from_rgb(240, 200, 40);
        }
    }
    app.tabs.canvas.load_captured_image(img_tab1, None);
    let ann_id = app.tabs.canvas.add_rectangle(Pos2::new(20.0, 20.0), Pos2::new(80.0, 70.0));
    app.tabs.canvas.update_annotation_comment(ann_id, "Dictation note attached to component");
    assert_eq!(app.tabs.canvas.scene.selected_id, Some(ann_id));

    // 2. Render frame and verify thinner connector tether line width (1.0 when selected, 0.85 hovered, 0.75 normal)
    let raw_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::Vec2::new(1280.0, 800.0),
        )),
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_input.clone(), |ui| {
        app.render_ui(ui);
    });

    let vp_rect = app.tabs.canvas.viewport.last_viewport_rect.unwrap();
    let card_rect = *app
        .tabs
        .review_margin
        .layout
        .card_screen_rects
        .get(&ann_id)
        .expect("Annotation card rect must be tracked");
    let ann_screen_bounds = crate::canvas::annotation_screen_bounds(
        &app.tabs.canvas.scene.annotations[0],
        &app.tabs.canvas.viewport,
        vp_rect,
    );
    let tether_selected = crate::review_margin::compute_connector_tether(
        ann_id,
        ann_screen_bounds,
        card_rect,
        app.tabs.canvas.scene.annotations[0].color,
        true,
        false,
    );
    assert!(
        (tether_selected.stroke_width - 1.0).abs() < 1e-5,
        "Selected dictation tether must use thinner 1.0px stroke width"
    );
    let tether_normal = crate::review_margin::compute_connector_tether(
        ann_id,
        ann_screen_bounds,
        card_rect,
        app.tabs.canvas.scene.annotations[0].color,
        false,
        false,
    );
    assert!(
        (tether_normal.stroke_width - 0.75).abs() < 1e-5,
        "Unselected dictation tether must use thinner 0.75px stroke width"
    );

    // 3. Clicking on the canvas outside the component deselects `selected_id`
    let outside_doc_pos = Pos2::new(220.0, 160.0);
    let outside_screen_pos = app.tabs.canvas.viewport.doc_to_screen(outside_doc_pos, vp_rect);
    app.tabs.canvas.begin_pointer_interaction(
        outside_screen_pos,
        vp_rect,
        CanvasTool::Rectangle,
        false,
        false,
    );
    app.tabs.canvas.end_pointer_interaction(outside_screen_pos, vp_rect);
    assert_eq!(
        app.tabs.canvas.scene.selected_id, None,
        "Clicking outside any component on the canvas must deselect it"
    );

    // Re-select annotation and verify clicking on the review margin panel outside any card deselects it
    app.tabs.canvas.scene.selected_id = Some(ann_id);
    app.tabs.review_margin.active_editor_id = Some(ann_id);
    {
        let session = app.tabs.active_session_mut();
        session.review_margin.apply_action(
            crate::review_margin::ReviewMarginAction::DeselectAll,
            &mut session.canvas,
        );
    }
    assert_eq!(
        app.tabs.canvas.scene.selected_id, None,
        "Clicking on the review margin panel outside cards must deselect the component"
    );
    assert_eq!(app.tabs.review_margin.active_editor_id, None);

    // 4. Use Select box (`CanvasTool::Select`) to drag a selection region (120..220, 90..170) and Cut it to clipboard
    let sel_start_screen = app.tabs.canvas.viewport.doc_to_screen(Pos2::new(120.0, 90.0), vp_rect);
    let sel_end_screen = app.tabs.canvas.viewport.doc_to_screen(Pos2::new(220.0, 170.0), vp_rect);
    app.tabs.canvas.begin_pointer_interaction(
        sel_start_screen,
        vp_rect,
        CanvasTool::Select,
        false,
        false,
    );
    app.tabs.canvas.update_pointer_interaction(sel_end_screen, vp_rect);
    app.tabs.canvas.end_pointer_interaction(sel_end_screen, vp_rect);
    let sel_rect = app
        .tabs
        .canvas
        .selection_rect_doc
        .expect("Dragging with Select tool must commit selection_rect_doc");
    assert!((sel_rect.width() - 100.0).abs() < 2.0);
    assert!((sel_rect.height() - 80.0).abs() < 2.0);

    // Cut selected region to clipboard via TopBarCommand::CutSelection (Ctrl+X)
    app.chrome.topbar.apply_command(TopBarCommand::CutSelection);
    let _ = ctx.run_ui(raw_input.clone(), |ui| {
        app.render_ui(ui);
    });
    let clipboard_cut = app
        .clipboard
        .read_image()
        .expect("Clipboard read must succeed")
        .expect("CutSelection must place the selected subimage on the clipboard");
    assert_eq!(clipboard_cut.size, [100, 80]);
    assert_eq!(clipboard_cut.pixels[0], Color32::from_rgb(240, 200, 40));
    // Verify the cut region on Tab #1 was cleared to the canvas background fill
    assert_eq!(
        app.tabs.canvas.raster.image_data.pixels[120 * 300 + 150],
        Color32::from_rgb(24, 28, 36),
        "Cut region on source tab must be cleared"
    );

    // 5. Open a new Blank Sketchpad tab (Tab #2) and Paste the cut region into the blank image
    app.tabs.open_new_blank_tab(Some(vp_rect), &mut app.chrome, &mut app.config);
    assert_eq!(app.tabs.len(), 2);
    assert_eq!(app.tabs.active_tab_index, 1);
    assert!(app.tabs.canvas.is_blank_sketchpad);
    app.chrome.topbar.apply_command(TopBarCommand::PasteImage);
    let _ = ctx.run_ui(raw_input.clone(), |ui| {
        app.render_ui(ui);
    });
    assert_eq!(app.tabs.canvas.raster.pasted_layers.len(), 1);
    assert_eq!(
        app.tabs.canvas.effective_pixel_at(10, 10),
        Some(Color32::from_rgb(240, 200, 40)),
        "Pasting into a blank tab must create a movable layer visible at (10, 10)"
    );

    // 6. Open a 3rd tab with an existing image, place a target selection box at (40, 30), and Paste onto the existing image
    let img_tab3 = egui::ColorImage::filled([400, 300], Color32::from_rgb(20, 120, 80));
    let mut tab3_canvas = CanvasState::default();
    tab3_canvas.load_captured_image(img_tab3, Some(vp_rect));
    app.tabs.open_new_tab_with_canvas(
        tab3_canvas,
        Some("Capture #3.png"),
        &mut app.chrome,
        &mut app.config,
    );
    assert_eq!(app.tabs.len(), 3);
    assert_eq!(app.tabs.active_tab_index, 2);
    app.tabs.canvas.selection_rect_doc =
        Some(Rect::from_min_size(Pos2::new(40.0, 30.0), Vec2::new(100.0, 80.0)));
    app.chrome.topbar.apply_command(TopBarCommand::PasteImage);
    let _ = ctx.run_ui(raw_input.clone(), |ui| {
        app.render_ui(ui);
    });
    // Pixel inside pasted layer destination (50, 40) is gold, while background outside (10, 10) remains green
    assert_eq!(app.tabs.canvas.raster.pasted_layers.len(), 1);
    assert_eq!(app.tabs.canvas.effective_pixel_at(50, 40), Some(Color32::from_rgb(240, 200, 40)));
    assert_eq!(app.tabs.canvas.effective_pixel_at(10, 10), Some(Color32::from_rgb(20, 120, 80)));

    // 7. Copy full image from Tab #3 (no selection_rect_doc or selected_pasted_layer_id) and paste into Tab #2
    app.tabs.canvas.selection_rect_doc = None;
    app.tabs.canvas.raster.selected_pasted_layer_id = None;
    app.chrome.topbar.apply_command(TopBarCommand::CopyFlattenedImage);
    let _ = ctx.run_ui(raw_input, |ui| {
        app.render_ui(ui);
    });
    let full_copied = app
        .clipboard
        .read_image()
        .expect("Clipboard read must succeed")
        .expect("CopyFlattenedImage without selection must copy full tab image");
    assert_eq!(full_copied.size, [400, 300]);
}

#[test]
fn headless_unfocused_and_minimized_os_global_hotkey_capture_across_all_modes() {
    let ctx = egui::Context::default();
    let mut app = SoulSnipApp::default();
    app.hotkey_daemon.monitors = crate::capture::DesktopTopology::default_workstation_monitors();

    // Simulate Soul Snip running unfocused and minimized to the system tray while another app is active
    app.chrome.state.is_focused = false;
    app.chrome.state.is_minimized = true;
    // Even if a text editor had focus before minimizing/unfocusing, OS global hotkeys must still fire
    app.tabs.review_margin.overview_editor_active = true;

    // 1. Queue OS-level F9 (Region Snip) while unfocused & minimized -> activates snip_overlay and wakes window
    app.hotkey_daemon.queue_os_hotkey_str("F9").unwrap();
    let dispatched_1 = app.poll_and_dispatch_global_hotkeys(&ctx);
    assert_eq!(dispatched_1.len(), 1);
    assert_eq!(dispatched_1[0].mode, crate::capture::CaptureMode::RegionSnip);
    assert_eq!(dispatched_1[0].routing_target, CaptureRoutingTarget::AnnotateInStudio);
    assert!(
        app.snip_overlay.is_active(),
        "Pressing F9 while unfocused/minimized must activate the region snip overlay"
    );
    assert!(
        app.chrome.state.is_minimized,
        "Pressing F9 while minimized must keep the main Soul Snip window in the background during snipping"
    );
    app.snip_overlay.consume_escape();

    // 2. Queue Shift+F9 while unfocused -> inverts routing target to QuickCopyClipboard
    app.chrome.state.is_focused = false;
    app.hotkey_daemon.queue_os_hotkey_str("Shift+F9").unwrap();
    let dispatched_2 = app.poll_and_dispatch_global_hotkeys(&ctx);
    assert_eq!(dispatched_2.len(), 1);
    assert_eq!(dispatched_2[0].mode, crate::capture::CaptureMode::RegionSnip);
    assert_eq!(dispatched_2[0].routing_target, CaptureRoutingTarget::QuickCopyClipboard);
    assert_eq!(app.snip_overlay.active_routing_target, CaptureRoutingTarget::QuickCopyClipboard);
    app.snip_overlay.consume_escape();

    // 3. Queue Alt+F9 (Single Window Capture) while unfocused -> captures single window into Studio tab
    app.chrome.state.is_focused = false;
    app.hotkey_daemon.queue_os_hotkey_str("Alt+F9").unwrap();
    let dispatched_3 = app.poll_and_dispatch_global_hotkeys(&ctx);
    assert_eq!(dispatched_3.len(), 1);
    assert_eq!(dispatched_3[0].mode, crate::capture::CaptureMode::SingleWindow);
    assert!(
        app.snip_overlay.last_window_capture_receipt.is_some(),
        "Alt+F9 must execute instant single-window capture when unfocused"
    );
    assert!(app.tabs.has_user_content);

    // 4. Queue Ctrl+Shift+F9 (Scrolling Window Capture) while unfocused -> opens new tab with stitched capture
    app.chrome.state.is_focused = false;
    app.hotkey_daemon.queue_os_hotkey_str("Ctrl+Shift+F9").unwrap();
    let dispatched_4 = app.poll_and_dispatch_global_hotkeys(&ctx);
    assert_eq!(dispatched_4.len(), 1);
    assert_eq!(dispatched_4[0].mode, crate::capture::CaptureMode::ScrollingWindow);
    assert!(
        app.snip_overlay.last_scrolling_stitch_receipt.is_some(),
        "Ctrl+Shift+F9 must execute scrolling window capture when unfocused"
    );
    assert_eq!(app.tabs.len(), 2);

    // 5. Queue PrintScreen (Fullscreen Snip) and F10 (Active Monitor Snip) while unfocused
    app.chrome.state.is_focused = false;
    app.hotkey_daemon.queue_os_hotkey_str("PrintScreen").unwrap();
    let dispatched_5 = app.poll_and_dispatch_global_hotkeys(&ctx);
    assert_eq!(dispatched_5.len(), 1);
    assert_eq!(dispatched_5[0].mode, crate::capture::CaptureMode::FullscreenSnip);
    assert_eq!(app.tabs.len(), 3);

    app.chrome.state.is_focused = false;
    app.hotkey_daemon.queue_os_hotkey_str("F10").unwrap();
    let dispatched_6 = app.poll_and_dispatch_global_hotkeys(&ctx);
    assert_eq!(dispatched_6.len(), 1);
    assert_eq!(dispatched_6[0].mode, crate::capture::CaptureMode::ActiveMonitorSnip);
    assert_eq!(app.tabs.len(), 4);

    // 6. Modal suspension: when focused and typing in an in-app editor or modal dialog,
    // global hotkeys are suppressed so typing is never hijacked.
    app.chrome.state.is_focused = true;
    app.chrome.state.is_minimized = false;
    app.tabs.review_margin.overview_editor_active = true;
    app.hotkey_daemon.queue_os_hotkey_str("F9").unwrap();
    let suppressed = app.poll_and_dispatch_global_hotkeys(&ctx);
    assert!(
        suppressed.is_empty(),
        "Focused in-app text editor must suspend global hotkey triggers"
    );
    assert!(!app.snip_overlay.is_active());

    // 7. ExitApplication unregisters OS hotkeys cleanly
    app.apply_tray_daemon_action(&ctx, crate::tray::TrayDaemonAction::ExitApplication);
    assert_eq!(app.hotkey_daemon.status, crate::capture::DaemonLifecycleStatus::Stopped);
    assert!(!app.hotkey_daemon.os_hotkeys_registered);
    assert!(!app.tray_daemon.os_hotkeys_active);
}

#[test]
fn headless_egui_event_copy_cut_paste_and_reversible_undo_redo_on_selected_region() {
    let ctx = egui::Context::default();
    let mut app = SoulSnipApp::default();
    app.tabs.canvas.ensure_document_resolution_image();
    let initial_canvas_pixels = app.tabs.canvas.raster.image_data.pixels.clone();

    let sel_rect = Rect::from_min_max(Pos2::new(20.0, 20.0), Pos2::new(70.0, 60.0));
    app.tabs.canvas.selection_rect_doc = Some(sel_rect);
    let expected_subimage = app.tabs.canvas.extract_selected_subimage().expect("selected subimage");

    let ctrl_mod = egui::Modifiers { ctrl: true, command: true, ..Default::default() };

    // 1. Send egui::Event::Copy (emitted by egui-winit on Ctrl+C) -> copies subimage + bundle without PlatformOutput CopyText clobbering
    let raw_copy = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0))),
        modifiers: ctrl_mod,
        events: vec![egui::Event::Copy],
        ..Default::default()
    };
    let out_copy = ctx.run_ui(raw_copy, |ui| {
        app.render_ui(ui);
    });
    assert!(
        !out_copy
            .platform_output
            .commands
            .iter()
            .any(|c| matches!(c, egui::OutputCommand::CopyText(_))),
        "PlatformOutput must not contain CopyText that would overwrite Win32 CF_DIB image clipboard"
    );
    let copied_img = app
        .clipboard
        .read_image()
        .expect("read_image")
        .expect("image on clipboard after Event::Copy");
    assert_eq!(copied_img.size, [50, 40]);
    assert_eq!(copied_img.pixels, expected_subimage.pixels);

    // 2. Move selection to (140, 100) and send egui::Event::Paste -> pastes subimage at (140, 100) without replacing whole canvas
    app.tabs.canvas.selection_rect_doc =
        Some(Rect::from_min_size(Pos2::new(140.0, 100.0), Vec2::new(50.0, 40.0)));
    let raw_paste = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0))),
        modifiers: ctrl_mod,
        events: vec![egui::Event::Paste("bundle".to_owned())],
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_paste, |ui| {
        app.render_ui(ui);
    });
    assert_eq!(app.tabs.canvas.raster.image_data.size, [960, 540]);
    assert_eq!(app.tabs.canvas.raster.pasted_layers.len(), 1);
    assert_eq!(app.tabs.canvas.effective_pixel_at(140, 100), Some(expected_subimage.pixels[0]));
    assert!(app.tabs.canvas.can_undo());

    // 3. Undo Paste via Ctrl+Z -> removes movable layer and restores exact initial canvas pixels; Redo via Ctrl+Y -> re-applies paste
    let raw_undo = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0))),
        modifiers: ctrl_mod,
        events: vec![egui::Event::Key {
            key: egui::Key::Z,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: ctrl_mod,
        }],
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_undo, |ui| {
        app.render_ui(ui);
    });
    assert!(app.tabs.canvas.raster.pasted_layers.is_empty());
    assert_eq!(app.tabs.canvas.raster.image_data.pixels, initial_canvas_pixels);

    let raw_redo = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0))),
        modifiers: ctrl_mod,
        events: vec![egui::Event::Key {
            key: egui::Key::Y,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: ctrl_mod,
        }],
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_redo, |ui| {
        app.render_ui(ui);
    });
    assert_eq!(app.tabs.canvas.raster.pasted_layers.len(), 1);
    assert_eq!(app.tabs.canvas.effective_pixel_at(140, 100), Some(expected_subimage.pixels[0]));

    // Undo paste again so we are back at initial_canvas_pixels before testing Cut
    assert!(app.tabs.canvas.undo());
    assert!(app.tabs.canvas.raster.pasted_layers.is_empty());
    assert_eq!(app.tabs.canvas.raster.image_data.pixels, initial_canvas_pixels);

    // 4. Select region and send egui::Event::Cut (emitted by egui-winit on Ctrl+X) -> cuts region and supports Undo/Redo
    app.tabs.canvas.selection_rect_doc = Some(sel_rect);
    let raw_cut = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0))),
        modifiers: ctrl_mod,
        events: vec![egui::Event::Cut],
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_cut, |ui| {
        app.render_ui(ui);
    });
    assert!(app.tabs.canvas.selection_rect_doc.is_none());
    assert_eq!(
        app.tabs.canvas.raster.raw_pixel_at(25, 25),
        Some(crate::canvas::DEFAULT_SKETCHPAD_BG_COLOR)
    );
    let cut_clip_img =
        app.clipboard.read_image().expect("read_image after cut").expect("cut image on clipboard");
    assert_eq!(cut_clip_img.size, [50, 40]);
    assert_eq!(cut_clip_img.pixels, expected_subimage.pixels);

    // 5. Undo Cut -> restores exact initial pixels and selection_rect_doc; Redo Cut -> re-applies cut
    assert!(app.tabs.canvas.undo());
    assert_eq!(app.tabs.canvas.raster.image_data.pixels, initial_canvas_pixels);
    assert_eq!(app.tabs.canvas.selection_rect_doc, Some(sel_rect));

    assert!(app.tabs.canvas.redo());
    assert!(app.tabs.canvas.selection_rect_doc.is_none());
    assert_eq!(
        app.tabs.canvas.raster.raw_pixel_at(25, 25),
        Some(crate::canvas::DEFAULT_SKETCHPAD_BG_COLOR)
    );

    // 6. Test egui-winit image-only Ctrl+V fallback (where key-down is swallowed by arboard.get_text() Err
    // and only Key::V { pressed: false, modifiers: ctrl } is delivered on key release)
    app.tabs.canvas.selection_rect_doc =
        Some(Rect::from_min_size(Pos2::new(300.0, 200.0), Vec2::new(50.0, 40.0)));
    let raw_key_release_paste = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0))),
        modifiers: ctrl_mod,
        events: vec![egui::Event::Key {
            key: egui::Key::V,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: ctrl_mod,
        }],
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_key_release_paste, |ui| {
        app.render_ui(ui);
    });
    assert_eq!(app.tabs.canvas.effective_pixel_at(300, 200), Some(expected_subimage.pixels[0]));
}

#[test]
fn fix004_cut_selection_across_all_entry_points_prevents_eframe_output_overwrite_and_persists_to_os_clipboard()
 {
    let ctx = egui::Context::default();
    let mut app = SoulSnipApp {
        clipboard: crate::clipboard::ClipboardPipeline::new_win32_native(),
        ..Default::default()
    };
    let external_reader = crate::clipboard::ClipboardPipeline::new_win32_native();
    app.tabs.canvas.ensure_document_resolution_image();

    let ctrl_mod = egui::Modifiers { ctrl: true, ..Default::default() };

    // Entry Point 1: egui::Event::Cut (emitted by egui-winit on Ctrl+X) even when a widget pushes OutputCommand::CopyText
    let sel1 = Rect::from_min_max(Pos2::new(10.0, 10.0), Pos2::new(42.0, 34.0));
    app.tabs.canvas.selection_rect_doc = Some(sel1);
    let expected_cut1 = app.tabs.canvas.extract_selected_subimage().expect("sel1 subimage");
    let raw_event_cut = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0))),
        modifiers: ctrl_mod,
        events: vec![egui::Event::Cut],
        ..Default::default()
    };
    let full_out_1 = ctx.run_ui(raw_event_cut, |ui| {
        // Simulate a rogue widget or egui handler emitting OutputCommand::CopyText during the Cut frame
        ui.ctx().output_mut(|out| {
            out.commands.push(egui::OutputCommand::CopyText("rogue text overwrite".to_owned()));
        });
        app.render_ui(ui);
    });
    assert!(
        !full_out_1.platform_output.commands.iter().any(|c| matches!(
            c,
            egui::OutputCommand::CopyText(_) | egui::OutputCommand::CopyImage(_)
        )),
        "platform_output.commands must not contain competing CopyText/CopyImage after CutSelection"
    );
    assert!(app.tabs.canvas.selection_rect_doc.is_none());
    let read1 = external_reader
        .read_image()
        .expect("external read_image after Event::Cut")
        .expect("OS clipboard must hold cut image after Event::Cut");
    assert_eq!(read1.size, expected_cut1.size);
    assert_eq!(read1.pixels, expected_cut1.pixels);

    // Entry Point 2: egui::Event::Key { key: Key::X, pressed: true, modifiers: ctrl }
    let sel2 = Rect::from_min_max(Pos2::new(60.0, 40.0), Pos2::new(100.0, 70.0));
    app.tabs.canvas.selection_rect_doc = Some(sel2);
    let expected_cut2 = app.tabs.canvas.extract_selected_subimage().expect("sel2 subimage");
    let raw_key_x = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0))),
        modifiers: ctrl_mod,
        events: vec![egui::Event::Key {
            key: egui::Key::X,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: ctrl_mod,
        }],
        ..Default::default()
    };
    let full_out_2 = ctx.run_ui(raw_key_x, |ui| {
        app.render_ui(ui);
    });
    assert!(!full_out_2.platform_output.commands.iter().any(|c| matches!(
        c,
        egui::OutputCommand::CopyText(_) | egui::OutputCommand::CopyImage(_)
    )));
    let read2 = external_reader
        .read_image()
        .expect("external read_image after Key::X")
        .expect("OS clipboard must hold cut image after Key::X");
    assert_eq!(read2.size, expected_cut2.size);
    assert_eq!(read2.pixels, expected_cut2.pixels);

    // Entry Point 3: Edit -> Cut Selection menu command (TopBarCommand::CutSelection)
    let sel3 = Rect::from_min_max(Pos2::new(120.0, 80.0), Pos2::new(156.0, 108.0));
    app.tabs.canvas.selection_rect_doc = Some(sel3);
    let expected_cut3 = app.tabs.canvas.extract_selected_subimage().expect("sel3 subimage");
    app.chrome.topbar.apply_command(TopBarCommand::CutSelection);
    let raw_menu_cut = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0))),
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_menu_cut, |ui| {
        app.render_ui(ui);
    });
    let read3 = external_reader
        .read_image()
        .expect("external read_image after Edit -> Cut Selection")
        .expect("OS clipboard must hold cut image after Edit -> Cut Selection");
    assert_eq!(read3.size, expected_cut3.size);
    assert_eq!(read3.pixels, expected_cut3.pixels);

    // Entry Point 4: Cut Selection of a movable pasted image layer with Undo/Redo
    let layer_id =
        app.tabs.canvas.add_pasted_image_layer(&expected_cut1, Some(Pos2::new(200.0, 150.0)));
    assert_eq!(app.tabs.canvas.raster.selected_pasted_layer_id, Some(layer_id));
    assert!(app.tabs.canvas.has_cuttable_selection());

    let raw_layer_cut = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0))),
        modifiers: ctrl_mod,
        events: vec![egui::Event::Cut],
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_layer_cut, |ui| {
        app.render_ui(ui);
    });
    assert!(app.tabs.canvas.raster.pasted_layers.is_empty());
    let read4 = external_reader
        .read_image()
        .expect("external read_image after cutting movable pasted layer")
        .expect("OS clipboard must hold cut movable pasted layer image");
    assert_eq!(read4.size, expected_cut1.size);
    assert_eq!(read4.pixels, expected_cut1.pixels);

    // Undo restores the cut movable pasted image layer; Redo removes it again
    assert!(app.tabs.canvas.undo());
    assert_eq!(app.tabs.canvas.raster.pasted_layers.len(), 1);
    assert_eq!(app.tabs.canvas.raster.selected_pasted_layer_id, Some(layer_id));
    assert!(app.tabs.canvas.redo());
    assert!(app.tabs.canvas.raster.pasted_layers.is_empty());
}

#[test]
fn feat001_movable_pasted_image_layers_select_drag_and_z_order_controls_with_undo_redo_and_smart_png()
 {
    let ctx = egui::Context::default();
    let mut app = SoulSnipApp::default();
    app.tabs.canvas.ensure_document_resolution_image();
    let base_pixels = app.tabs.canvas.raster.image_data.pixels.clone();

    // Populate active tab so pasting creates movable layers rather than replacing initial blank canvas
    app.tabs.has_user_content = true;

    // 1. Copy a red 40x30 image to clipboard and paste at (50, 50)
    let red_img = egui::ColorImage::filled([40, 30], Color32::from_rgb(230, 50, 50));
    app.clipboard.copy_image_dib_and_png(&red_img).unwrap();
    app.tabs.canvas.selection_rect_doc =
        Some(Rect::from_min_size(Pos2::new(50.0, 50.0), Vec2::new(40.0, 30.0)));
    app.chrome.topbar.apply_command(TopBarCommand::PasteImage);

    let raw_frame = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0))),
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_frame.clone(), |ui| {
        app.render_ui(ui);
    });

    assert_eq!(app.tabs.canvas.raster.pasted_layers.len(), 1);
    assert_eq!(
        app.tabs.canvas.raster.image_data.pixels, base_pixels,
        "Pasting onto an existing canvas must not flatten into base image_data"
    );
    let red_id = app.tabs.canvas.raster.pasted_layers[0].id;
    assert_eq!(app.tabs.canvas.raster.selected_pasted_layer_id, Some(red_id));
    assert_eq!(app.chrome.topbar.active_tool, CanvasTool::Select);
    assert!(
        app.tabs.canvas.raster.pasted_layers[0].texture_handle.is_some(),
        "PastedImageLayer must cache its TextureHandle after canvas render"
    );
    assert!(
        app.tabs.review_margin.layout.card_screen_rects.is_empty()
            && app.tabs.canvas.scene.annotations.is_empty(),
        "Pasted image layers must not create review margin comment cards"
    );

    // 2. Paste a second (blue) 40x30 layer overlapping at (60, 60)
    let blue_img = egui::ColorImage::filled([40, 30], Color32::from_rgb(50, 110, 240));
    app.clipboard.copy_image_dib_and_png(&blue_img).unwrap();
    app.tabs.canvas.selection_rect_doc =
        Some(Rect::from_min_size(Pos2::new(60.0, 60.0), Vec2::new(40.0, 30.0)));
    app.chrome.topbar.apply_command(TopBarCommand::PasteImage);
    let _ = ctx.run_ui(raw_frame.clone(), |ui| {
        app.render_ui(ui);
    });
    assert_eq!(app.tabs.canvas.raster.pasted_layers.len(), 2);
    let blue_id = app.tabs.canvas.raster.pasted_layers[1].id;
    assert_eq!(app.tabs.canvas.raster.selected_pasted_layer_id, Some(blue_id));

    // 3. Paste a third (green) 40x30 layer overlapping at (70, 65)
    let green_img = egui::ColorImage::filled([40, 30], Color32::from_rgb(50, 210, 90));
    app.clipboard.copy_image_dib_and_png(&green_img).unwrap();
    app.tabs.canvas.selection_rect_doc =
        Some(Rect::from_min_size(Pos2::new(70.0, 65.0), Vec2::new(40.0, 30.0)));
    app.chrome.topbar.apply_command(TopBarCommand::PasteImage);
    let _ = ctx.run_ui(raw_frame.clone(), |ui| {
        app.render_ui(ui);
    });
    assert_eq!(app.tabs.canvas.raster.pasted_layers.len(), 3);
    let green_id = app.tabs.canvas.raster.pasted_layers[2].id;

    // Overlap pixel (75, 70) currently shows green (topmost)
    assert_eq!(app.tabs.canvas.effective_pixel_at(75, 70), Some(Color32::from_rgb(50, 210, 90)));

    // 4. Send green to back via Ctrl+Shift+[ shortcut -> [green, red, blue]
    let ctrl_shift = egui::Modifiers { ctrl: true, shift: true, ..Default::default() };
    let raw_send_back = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0))),
        modifiers: ctrl_shift,
        events: vec![egui::Event::Key {
            key: egui::Key::OpenBracket,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: ctrl_shift,
        }],
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_send_back, |ui| {
        app.render_ui(ui);
    });
    assert_eq!(
        app.tabs.canvas.raster.pasted_layers.iter().map(|l| l.id).collect::<Vec<_>>(),
        vec![green_id, red_id, blue_id]
    );
    assert_eq!(app.tabs.canvas.effective_pixel_at(75, 70), Some(Color32::from_rgb(50, 110, 240)));

    // 5. Move green forward one step via Ctrl+] shortcut -> [red, green, blue]
    let ctrl_only = egui::Modifiers { ctrl: true, ..Default::default() };
    let raw_bring_forward = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0))),
        modifiers: ctrl_only,
        events: vec![egui::Event::Key {
            key: egui::Key::CloseBracket,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: ctrl_only,
        }],
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_bring_forward, |ui| {
        app.render_ui(ui);
    });
    assert_eq!(
        app.tabs.canvas.raster.pasted_layers.iter().map(|l| l.id).collect::<Vec<_>>(),
        vec![red_id, green_id, blue_id]
    );

    // 6. Export Smart PNG and re-import into a fresh CanvasState -> preserves pasted_layers and z-order
    let smart_bytes = app
        .tabs
        .canvas
        .export_smart_png("feat001.png", false)
        .expect("export_smart_png must succeed");
    let mut restored = CanvasState::default();
    restored.import_smart_png(&smart_bytes).expect("import_smart_png must succeed");
    assert_eq!(
        restored.raster.pasted_layers.iter().map(|l| l.id).collect::<Vec<_>>(),
        vec![red_id, green_id, blue_id]
    );
    assert_eq!(restored.effective_pixel_at(75, 70), Some(Color32::from_rgb(50, 110, 240)));
}

#[test]
fn feat006_quick_copy_export_and_clipboard_copy_include_all_placed_pasted_image_layers_outside_initial_capture()
 {
    let temp_dir =
        std::env::temp_dir().join(format!("soulsnip_feat006_quick_copy_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&temp_dir);
    std::fs::create_dir_all(&temp_dir).unwrap();

    let mut app = SoulSnipApp::default();
    app.set_destination_directory(temp_dir.clone());
    app.tabs.review_margin.export_base_name = "FEAT006_DualImage".to_owned();
    app.config.composite_export = false;
    app.config.image_optimization = crate::config::ImageOptimizationPreset::Original;

    // 1. Capture/load Image 1 (240x160) onto the canvas
    let img1_color = Color32::from_rgb(40, 105, 215);
    let img1 = egui::ColorImage::filled([240, 160], img1_color);
    app.tabs.canvas.load_captured_image(img1, None);
    assert_eq!(app.tabs.canvas.viewport.image_size, Vec2::new(240.0, 160.0));

    // 2. Paste Image 2 (90x70) and drag it outside Image 1 to the right (+260, +40) -> spans 260..350 x 40..110
    let img2_color = Color32::from_rgb(235, 95, 55);
    let img2 = egui::ColorImage::filled([90, 70], img2_color);
    let layer_id = app.tabs.canvas.add_pasted_image_layer(&img2, Some(Pos2::new(20.0, 20.0)));
    assert!(app.tabs.canvas.translate_pasted_image_layer(layer_id, Vec2::new(240.0, 20.0)));
    assert_eq!(
        app.tabs.canvas.viewport.image_size,
        Vec2::new(350.0, 160.0),
        "Canvas must auto-resize to 350x160 when Image 2 is dragged to the right of Image 1"
    );

    // 3. Also paste Image 3 (60x50) and drag it above/left of Image 1 to (-50, -30)
    let img3_color = Color32::from_rgb(45, 200, 115);
    let img3 = egui::ColorImage::filled([60, 50], img3_color);
    let layer3_id = app.tabs.canvas.add_pasted_image_layer(&img3, Some(Pos2::new(10.0, 10.0)));
    assert!(app.tabs.canvas.translate_pasted_image_layer(layer3_id, Vec2::new(-60.0, -40.0)));
    assert_eq!(
        app.tabs.canvas.viewport.image_size,
        Vec2::new(400.0, 190.0),
        "Canvas must auto-resize to 400x190 to encompass negative top-left layer, base capture, and right layer"
    );

    // 4. Execute 1-Click Quick Copy / Export
    let receipt = app.execute_quick_copy_export().expect("execute_quick_copy_export must succeed");
    assert_eq!(
        receipt.exported_dimensions,
        [400, 190],
        "Exported PNG dimensions must match the full 400x190 union bounding box"
    );
    assert!(receipt.saved_png_path.is_file());

    // 5. Decode the exported PNG from disk and verify all three images are present in full
    let png_bytes = std::fs::read(&receipt.saved_png_path).unwrap();
    let exported_img = crate::smart_png::decode_color_image_from_png(&png_bytes)
        .expect("decode exported PNG must succeed");
    assert_eq!(exported_img.size, [400, 190]);
    // Image 3 at top-left (0..60, 0..50)
    assert_eq!(exported_img.pixels[10 * 400 + 10], img3_color);
    // Image 1 shifted by (+50, +30) -> (50..290, 30..190)
    assert_eq!(exported_img.pixels[100 * 400 + 150], img1_color);
    // Image 2 shifted by (+50, +30) -> (310..400, 70..140)
    assert_eq!(exported_img.pixels[100 * 400 + 350], img2_color);

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[test]
fn feat007_hotkey_capture_stays_in_background_by_default_and_opens_after_snip_when_toggled_on() {
    let ctx = egui::Context::default();
    let mut app = SoulSnipApp::default();
    app.hotkey_daemon.monitors = crate::capture::DesktopTopology::default_workstation_monitors();

    // 1. Default setting: open_window_after_capture is false ("Open: Off") on canonical SoulSnipConfig
    assert!(!app.config.open_window_after_capture);
    assert!(!app.tray_daemon.open_window_after_capture);
    assert_eq!(
        crate::config::format_open_after_capture_button_label(app.config.open_window_after_capture),
        "Open: Off"
    );

    // Simulate Soul Snip running minimized and unfocused in the background
    app.chrome.state.is_minimized = true;
    app.chrome.state.is_focused = false;

    // 2. Press F9 (RegionSnip) while in background -> overlay activates, main window stays minimized/unfocused
    app.hotkey_daemon.queue_os_hotkey_str("F9").unwrap();
    let dispatched = app.poll_and_dispatch_global_hotkeys(&ctx);
    assert_eq!(dispatched.len(), 1);
    assert!(app.snip_overlay.is_active());
    assert!(
        app.chrome.state.is_minimized && !app.chrome.state.is_focused,
        "Main Soul Snip window must stay minimized and unfocused when capture hotkey is pressed"
    );

    // 3. Cancel snip -> main window stays minimized and unfocused
    app.apply_snip_outcome(&ctx, SnipOverlayOutcome::Cancelled);
    assert!(app.chrome.state.is_minimized && !app.chrome.state.is_focused);

    // 4. Commit a snip while Open: Off (open_window_after_capture == false) ->
    // image is ingested into Tab #1 and copied to clipboard, while main window stays minimized and unfocused
    let img1 = egui::ColorImage::filled([320, 200], Color32::from_rgb(35, 110, 205));
    app.apply_snip_outcome(
        &ctx,
        SnipOverlayOutcome::Committed {
            cropped_image: img1,
            region: crate::capture::CropRegion {
                x: 10,
                y: 10,
                width: 320,
                height: 200,
                monitor_id: Some(1),
            },
            routing_target: CaptureRoutingTarget::AnnotateInStudio,
        },
    );
    assert_eq!(app.tabs.len(), 1);
    assert_eq!(app.tabs.canvas.raster.image_data.size, [320, 200]);
    assert!(
        app.tabs.canvas.last_saved_smart_png.is_some(),
        "Background capture with Open: Off must populate last_saved_smart_png"
    );
    assert!(
        app.clipboard.last_receipt.is_some(),
        "Background capture with Open: Off must auto-copy captured image/path to clipboard"
    );
    assert!(
        app.chrome.state.is_minimized && !app.chrome.state.is_focused,
        "When open_window_after_capture is false, Soul Snip window must remain in background after snip finishes"
    );

    // 5. Toggle Open: On via ReviewMarginAction::ToggleOpenWindowAfterCapture on canonical SoulSnipConfig
    {
        let session = app.tabs.active_session_mut();
        assert!(session.review_margin.apply_action_with_config(
            crate::review_margin::ReviewMarginAction::ToggleOpenWindowAfterCapture,
            &mut session.canvas,
            &mut app.config,
        ));
    }
    app.persist_quick_export_config();
    assert!(app.config.open_window_after_capture);
    assert!(app.tray_daemon.open_window_after_capture);
    assert_eq!(
        crate::config::format_open_after_capture_button_label(app.config.open_window_after_capture),
        "Open: On"
    );

    // Also verify TopBarCommand::ToggleOpenWindowAfterCapture and TrayDaemonAction::OpenWindowAfterCaptureUpdated sync cleanly
    let vp_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 720.0));
    app.chrome.topbar.apply_command(TopBarCommand::ToggleOpenWindowAfterCapture);
    let cmd = app.chrome.topbar.command_history.last().cloned().unwrap();
    app.execute_single_topbar_command(&ctx, cmd, vp_rect);
    assert!(!app.config.open_window_after_capture);
    assert!(!app.tray_daemon.open_window_after_capture);

    app.apply_tray_daemon_action(
        &ctx,
        crate::tray::TrayDaemonAction::OpenWindowAfterCaptureUpdated(true),
    );
    assert!(app.config.open_window_after_capture);
    assert!(app.tray_daemon.open_window_after_capture);

    // 6. Trigger another F9 capture with Open: On -> BEFORE and DURING the snip, window STILL stays minimized/unfocused
    app.hotkey_daemon.queue_os_hotkey_str("F9").unwrap();
    let dispatched_2 = app.poll_and_dispatch_global_hotkeys(&ctx);
    assert_eq!(dispatched_2.len(), 1);
    assert!(app.snip_overlay.is_active());
    assert!(
        app.chrome.state.is_minimized && !app.chrome.state.is_focused,
        "Even when Open: On is enabled, main window must stay in background before and during the snip"
    );

    // 7. Commit the second snip with Open: On -> NOW the main window opens and focuses, with Capture #2 in Tab #2
    let img2 = egui::ColorImage::filled([480, 300], Color32::from_rgb(205, 85, 45));
    app.apply_snip_outcome(
        &ctx,
        SnipOverlayOutcome::Committed {
            cropped_image: img2,
            region: crate::capture::CropRegion {
                x: 20,
                y: 20,
                width: 480,
                height: 300,
                monitor_id: Some(1),
            },
            routing_target: CaptureRoutingTarget::AnnotateInStudio,
        },
    );
    assert_eq!(app.tabs.len(), 2);
    assert_eq!(app.tabs.active_tab_index, 1);
    assert_eq!(app.tabs.canvas.raster.image_data.size, [480, 300]);
    assert!(
        !app.chrome.state.is_minimized && app.chrome.state.is_focused,
        "When open_window_after_capture is true, Soul Snip window must restore and focus after SnipOverlayOutcome::Committed"
    );
}

#[test]
fn tray_left_click_restores_editor_with_latest_captures() {
    let ctx = egui::Context::default();
    let mut app = SoulSnipApp::default();
    app.config.open_window_after_capture = false;
    app.chrome.state.is_minimized = true;
    app.chrome.state.is_focused = false;
    app.tray_daemon.studio_parked_in_tray = true;

    for (color, routing_target) in [
        (Color32::RED, CaptureRoutingTarget::AnnotateInStudio),
        (Color32::GREEN, CaptureRoutingTarget::QuickCopyClipboard),
    ] {
        app.apply_snip_outcome(
            &ctx,
            SnipOverlayOutcome::Committed {
                cropped_image: egui::ColorImage::filled([12, 9], color),
                region: crate::capture::CropRegion {
                    x: 0,
                    y: 0,
                    width: 12,
                    height: 9,
                    monitor_id: Some(1),
                },
                routing_target,
            },
        );
    }
    app.tabs.canvas.update_overview_notes("Unsaved work");
    let active = app.tabs.active_tab_id();
    assert!(app.tray_daemon.studio_parked_in_tray);
    assert_eq!(
        app.handle_tray_click(&ctx, TrayClickKind::SingleLeftClick, false, [1850, 1050]),
        TrayDaemonAction::RestoreStudioWindow
    );
    assert!(!app.tray_daemon.studio_parked_in_tray);
    assert!(!app.chrome.state.is_minimized);
    assert!(app.chrome.state.is_focused);
    assert!(!app.snip_overlay.is_active());
    assert_eq!(app.tabs.len(), 2);
    assert_eq!(app.tabs.active_tab_id(), active);
    assert_eq!(app.tabs.canvas.bake_redacted_image().pixels[0], Color32::GREEN);
    assert_eq!(app.tabs.sessions[0].canvas.bake_redacted_image().pixels[0], Color32::RED);
    assert_eq!(app.tabs.canvas.overview_notes, "Unsaved work");
}

#[test]
fn feat008_scrolling_capture_tray_action_enters_interactive_area_selection_without_opening_background_window()
 {
    let ctx = egui::Context::default();
    let mut app = SoulSnipApp::default();
    app.hotkey_daemon.monitors = crate::capture::DesktopTopology::default_workstation_monitors();
    app.config.open_window_after_capture = false;

    // Simulate Studio parked in tray while unfocused/minimized
    app.chrome.state.is_minimized = true;
    app.chrome.state.is_focused = false;
    app.tray_daemon.studio_parked_in_tray = true;

    // Trigger TrayDaemonAction::CaptureScrollingWindow without queued synthetic slices ->
    // enters interactive ScrollCaptureArea selection mode without opening or focusing Studio window
    app.apply_tray_daemon_action(
        &ctx,
        crate::tray::TrayDaemonAction::CaptureScrollingWindow {
            routing_target: CaptureRoutingTarget::AnnotateInStudio,
        },
    );
    assert!(app.snip_overlay.is_active());
    assert_eq!(
        app.snip_overlay.selection_purpose,
        crate::capture::SnipSelectionPurpose::ScrollCaptureArea
    );
    assert!(
        app.chrome.state.is_minimized && !app.chrome.state.is_focused,
        "Studio window must remain minimized/backgrounded when entering ScrollCaptureArea selection"
    );

    // User drags a custom scroll capture box (240x180 px) and commits -> stitches and stays in background
    let vb = crate::capture::DesktopTopology::compute_virtual_desktop_bounds(
        &app.hotkey_daemon.monitors,
    );
    let overlay_rect =
        Rect::from_min_size(Pos2::ZERO, Vec2::new(vb.width() as f32, vb.height() as f32));
    app.snip_overlay.last_overlay_rect = Some(overlay_rect);
    let p0 = crate::capture::DesktopTopology::physical_point_to_overlay_pos(
        [200, 160],
        overlay_rect,
        &vb,
    );
    let p1 = crate::capture::DesktopTopology::physical_point_to_overlay_pos(
        [440, 340],
        overlay_rect,
        &vb,
    );
    app.snip_overlay.begin_drag(p0);
    app.snip_overlay.update_drag(p1, overlay_rect);
    let outcome = app.snip_overlay.commit_drag(p1, overlay_rect).expect("custom scroll box commit");
    app.apply_snip_outcome(&ctx, outcome);

    assert!(!app.snip_overlay.is_active());
    assert!(app.snip_overlay.last_scrolling_stitch_receipt.is_some());
    assert_eq!(app.tabs.canvas.raster.image_data.size[0], 240);
    assert!(app.tabs.canvas.raster.image_data.size[1] > 180);
    assert!(
        app.chrome.state.is_minimized && !app.chrome.state.is_focused,
        "Studio window must remain in background after scroll capture when open_window_after_capture == false"
    );
}

#[test]
fn feat010_scrollbar_auto_capture_entry_point_and_full_range_stitch() {
    let ctx = egui::Context::default();
    let mut app = SoulSnipApp::default();
    app.hotkey_daemon.monitors = crate::capture::DesktopTopology::default_workstation_monitors();
    app.config.open_window_after_capture = false;

    // 0. Global hotkey `Ctrl+Alt+F9` while unfocused/minimized routes to `CaptureMode::ScrollbarAutoCapture`
    // and enters `SnipSelectionPurpose::ScrollCaptureScrollbar`, while configuring manual scrolling
    // as `Ctrl+Alt+F8` still routes to `CaptureMode::ScrollingWindow` without collision.
    app.chrome.state.is_focused = false;
    app.chrome.state.is_minimized = true;
    app.hotkey_daemon
        .rebind_hotkey(crate::capture::CaptureMode::ScrollingWindow, "Ctrl+Alt+F8")
        .expect("rebind manual scrolling to Ctrl+Alt+F8");
    app.hotkey_daemon.queue_os_hotkey_str("Ctrl+Alt+F9").expect("queue Ctrl+Alt+F9");
    let hotkey_events = app.poll_and_dispatch_global_hotkeys(&ctx);
    assert_eq!(hotkey_events.len(), 1);
    assert_eq!(hotkey_events[0].mode, crate::capture::CaptureMode::ScrollbarAutoCapture);
    assert!(app.snip_overlay.is_active());
    assert_eq!(
        app.snip_overlay.selection_purpose,
        crate::capture::SnipSelectionPurpose::ScrollCaptureScrollbar
    );
    app.snip_overlay.consume_escape();

    app.hotkey_daemon.queue_os_hotkey_str("Ctrl+Alt+F8").expect("queue Ctrl+Alt+F8");
    let manual_events = app.poll_and_dispatch_global_hotkeys(&ctx);
    assert_eq!(manual_events.len(), 1);
    assert_eq!(manual_events[0].mode, crate::capture::CaptureMode::ScrollingWindow);

    // Trigger TrayDaemonAction::CaptureScrollbarAuto -> enters dedicated ScrollCaptureScrollbar mode
    app.apply_tray_daemon_action(
        &ctx,
        crate::tray::TrayDaemonAction::CaptureScrollbarAuto {
            routing_target: CaptureRoutingTarget::AnnotateInStudio,
        },
    );
    assert!(app.snip_overlay.is_active());
    assert_eq!(
        app.snip_overlay.selection_purpose,
        crate::capture::SnipSelectionPurpose::ScrollCaptureScrollbar
    );

    let (vb, target_win_bounds) = match &app.snip_overlay.phase {
        crate::capture::SnipOverlayPhase::Selecting { snapshot, .. } => {
            (snapshot.virtual_bounds, snapshot.window_targets[0].visible_bounds)
        }
        other => panic!("Expected Selecting phase, got {other:?}"),
    };
    let overlay_rect =
        Rect::from_min_size(Pos2::ZERO, Vec2::new(vb.width() as f32, vb.height() as f32));
    app.snip_overlay.last_overlay_rect = Some(overlay_rect);
    let click_phys = [
        target_win_bounds.max_x - 8,
        target_win_bounds.min_y + (target_win_bounds.height() as i32 / 2),
    ];
    let click_pos = crate::capture::DesktopTopology::physical_point_to_overlay_pos(
        click_phys,
        overlay_rect,
        &vb,
    );
    app.snip_overlay.begin_drag(click_pos);
    app.snip_overlay.update_drag(click_pos, overlay_rect);
    assert!(
        app.snip_overlay.hovered_scrollbar_pane.is_some(),
        "ScrollCaptureScrollbar mode must highlight scrollbar pane on click/hover near scrollbar edge"
    );
    let outcome =
        app.snip_overlay.commit_drag(click_pos, overlay_rect).expect("scrollbar click commit");
    app.apply_snip_outcome(&ctx, outcome);

    assert!(!app.snip_overlay.is_active());
    let rcpt = app
        .snip_overlay
        .last_scrolling_stitch_receipt
        .as_ref()
        .expect("Scrollbar auto-capture must populate stitch receipt");
    assert!(rcpt.slices_stitched >= 2);
    assert!(rcpt.step_displacements_px.iter().sum::<u32>() > 0);
    assert!(
        !app.snip_overlay.last_wheel_dispatch_receipts.is_empty(),
        "Scrollbar auto-capture must record synthetic wheel dispatch receipts"
    );
}

#[test]
fn rel002_about_and_support_donate_flow_is_air_gap_safe() {
    let ctx = egui::Context::default();
    let mut app = SoulSnipApp::default();
    assert!(!app.about_dialog_open);
    assert!(app.last_about_dialog_rect.is_none());

    // 1. Press F1 -> opens About Soul Snip modal and populates modal & button rects
    let raw_f1 = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0))),
        events: vec![egui::Event::Key {
            key: egui::Key::F1,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_f1, |ui| {
        app.render_ui(ui);
    });
    assert!(app.about_dialog_open);
    assert!(app.last_about_dialog_rect.is_some());
    let donate_rect =
        app.last_about_donate_button_rect.expect("About modal must render Support & Donate button");

    // 2. Click Support & Donate button in standard mode (AirGappedMode=false) -> succeeds
    let click_donate = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0))),
        events: vec![
            egui::Event::PointerMoved(donate_rect.center()),
            egui::Event::PointerButton {
                pos: donate_rect.center(),
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos: donate_rect.center(),
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ],
        ..Default::default()
    };
    let _ = ctx.run_ui(click_donate, |ui| {
        app.render_ui(ui);
    });
    let std_res =
        app.last_support_url_result.clone().expect("Clicking Support & Donate must record result");
    assert_eq!(
        std_res,
        Ok(crate::security::SupportUrlOpenReceipt {
            url: crate::config::DEFAULT_SUPPORT_DONATE_URL.to_owned(),
            air_gapped_checked: true,
            dispatched_to_os_shell: false,
        })
    );

    // 3. Enable AirGappedMode and trigger OpenSupportDonate -> fails closed with SecurityError::ExternalUrlBlocked
    app.chrome.topbar.apply_command(TopBarCommand::ToggleAirGappedMode);
    app.chrome.topbar.apply_command(TopBarCommand::OpenSupportDonate);
    let raw_airgap = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0))),
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_airgap, |ui| {
        app.render_ui(ui);
    });
    assert!(app.security_guard.is_air_gapped());
    assert_eq!(
        app.last_support_url_result,
        Some(Err(crate::security::SecurityError::ExternalUrlBlocked {
            url: crate::config::DEFAULT_SUPPORT_DONATE_URL.to_owned(),
        }))
    );

    // 4. Press Escape -> closes About modal cleanly
    let raw_esc = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0))),
        events: vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_esc, |ui| {
        app.render_ui(ui);
    });
    assert!(!app.about_dialog_open);
    assert!(app.last_about_dialog_rect.is_none());
}

fn ux022_render_frame(
    app: &mut SoulSnipApp,
    ctx: &egui::Context,
    events: Vec<egui::Event>,
) -> egui::FullOutput {
    ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0))),
            events,
            ..Default::default()
        },
        |ui| app.render_ui(ui),
    )
}

fn ux022_click_at(app: &mut SoulSnipApp, ctx: &egui::Context, pos: Pos2) -> egui::FullOutput {
    // Separate press/release frames exercise the same widget dispatch as a real click.
    let _ = ux022_render_frame(app, ctx, vec![egui::Event::PointerMoved(pos)]);
    let _ = ux022_render_frame(
        app,
        ctx,
        vec![egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    ux022_render_frame(
        app,
        ctx,
        vec![egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }],
    )
}

fn ux022_click_titlebar_close(app: &mut SoulSnipApp, ctx: &egui::Context) -> egui::FullOutput {
    let _ = ux022_render_frame(app, ctx, Vec::new());
    let close_rect = app
        .chrome
        .topbar
        .interactive_rects
        .iter()
        .filter(|rect| rect.center().y < app.chrome.config.titlebar_height)
        .max_by(|a, b| a.right().total_cmp(&b.right()))
        .copied()
        .expect("The rendered titlebar must expose its rightmost Close button");
    ux022_click_at(app, ctx, close_rect.center())
}

#[test]
fn ux022_titlebar_close_opens_prompt_and_cancel_stays_cancelled() {
    let ctx = egui::Context::default();
    let mut app = SoulSnipApp::default();

    let output = ux022_click_titlebar_close(&mut app, &ctx);
    assert!(app.close_prompt_open, "Clicking the titlebar X must open the close prompt");
    assert_eq!(app.last_close_window_decision, Some(CloseWindowDecision::PromptOpened));
    assert!(!app.close_confirmed_quit);
    assert!(!app.tray_daemon.studio_parked_in_tray);
    assert!(
        !output.viewport_output[&egui::ViewportId::ROOT].commands.contains(&ViewportCommand::Close)
    );

    let _ = ux022_render_frame(&mut app, &ctx, Vec::new());
    let cancel_rect = app.last_close_cancel_button_rect.expect("Cancel must be rendered");
    let _ = ux022_click_at(&mut app, &ctx, cancel_rect.center());
    for _ in 0..3 {
        let output = ux022_render_frame(&mut app, &ctx, Vec::new());
        assert!(
            !app.close_prompt_open,
            "A stale chrome action must not reopen the cancelled prompt"
        );
        assert_eq!(app.last_close_window_decision, Some(CloseWindowDecision::Cancelled));
        assert!(!app.close_confirmed_quit);
        assert!(!app.tray_daemon.studio_parked_in_tray);
        assert!(
            !output.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .contains(&ViewportCommand::Close)
        );
    }
    assert!(app.tray_daemon.is_registered);
    assert_eq!(app.hotkey_daemon.status, crate::capture::DaemonLifecycleStatus::RunningResident);
}

#[test]
fn ux022_titlebar_close_honors_remembered_keep_running_policy() {
    let ctx = egui::Context::default();
    let mut app = SoulSnipApp::default();
    app.config.window_close_behavior = WindowCloseBehavior::KeepRunningInTray;

    let output = ux022_click_titlebar_close(&mut app, &ctx);
    assert_eq!(app.last_close_window_decision, Some(CloseWindowDecision::ParkedInTray));
    assert!(!app.close_prompt_open);
    assert!(!app.close_confirmed_quit);
    assert!(app.tray_daemon.studio_parked_in_tray);
    assert!(app.chrome.state.is_minimized);
    assert!(app.tray_daemon.is_registered);
    assert_eq!(app.hotkey_daemon.status, crate::capture::DaemonLifecycleStatus::RunningResident);
    assert!(
        !output.viewport_output[&egui::ViewportId::ROOT].commands.contains(&ViewportCommand::Close)
    );
}

#[test]
fn ux022_titlebar_close_honors_remembered_quit_policy() {
    let ctx = egui::Context::default();
    let mut app = SoulSnipApp::default();
    app.config.window_close_behavior = WindowCloseBehavior::QuitApplication;

    let output = ux022_click_titlebar_close(&mut app, &ctx);
    assert_eq!(app.last_close_window_decision, Some(CloseWindowDecision::QuitApplication));
    assert!(!app.close_prompt_open);
    assert!(app.close_confirmed_quit);
    assert!(!app.tray_daemon.is_registered);
    assert_eq!(app.hotkey_daemon.status, crate::capture::DaemonLifecycleStatus::Stopped);
    assert!(
        output.viewport_output[&egui::ViewportId::ROOT].commands.contains(&ViewportCommand::Close)
    );
}

#[test]
fn ux022_window_close_offers_keep_running_modal_escape_cancels_and_keep_running_parks_to_tray_with_active_hotkeys()
 {
    let ctx = egui::Context::default();
    let mut app = SoulSnipApp::default();
    app.hotkey_daemon.monitors = crate::capture::DesktopTopology::default_workstation_monitors();

    // Seed a selected canvas annotation so we can verify Escape arbitration (bvy-ui-004)
    let ann_id = app.tabs.canvas.add_rectangle(Pos2::new(40.0, 40.0), Pos2::new(220.0, 160.0));
    assert_eq!(app.tabs.canvas.scene.selected_id, Some(ann_id));
    assert_eq!(app.config.window_close_behavior, WindowCloseBehavior::Ask);
    assert!(!app.close_prompt_open);

    // 1. Trigger window close (Alt+F4 / ExitApp) -> under default WindowCloseBehavior::Ask,
    // intercepts close, opens confirmation modal, and keeps hotkey_daemon + tray_daemon active (NEG-UX022-001)
    let alt_mod = egui::Modifiers { alt: true, ..Default::default() };
    let raw_close_req = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0))),
        modifiers: alt_mod,
        events: vec![egui::Event::Key {
            key: egui::Key::F4,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: alt_mod,
        }],
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_close_req, |ui| {
        app.render_ui(ui);
    });
    assert!(app.close_prompt_open);
    assert!(!app.close_confirmed_quit);
    assert_eq!(app.last_close_window_decision, Some(CloseWindowDecision::PromptOpened));
    assert_eq!(
        app.hotkey_daemon.status,
        crate::capture::DaemonLifecycleStatus::RunningResident,
        "NEG-UX022-001: Closing window with Ask policy must NOT stop hotkey_daemon"
    );
    assert!(
        app.tray_daemon.is_registered,
        "NEG-UX022-001: Closing window with Ask policy must NOT unregister tray_daemon"
    );
    assert!(app.last_close_prompt_dialog_rect.is_some());
    assert!(app.last_close_keep_running_button_rect.is_some());
    assert!(app.last_close_quit_button_rect.is_some());
    assert!(app.last_close_cancel_button_rect.is_some());
    assert!(app.last_close_remember_checkbox_rect.is_some());

    // 2. Press Escape while close confirmation modal is open -> dismisses modal WITHOUT clearing canvas.scene.selected_id
    let raw_esc = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0))),
        events: vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_esc, |ui| {
        app.render_ui(ui);
    });
    assert!(!app.close_prompt_open);
    assert_eq!(app.last_close_window_decision, Some(CloseWindowDecision::Cancelled));
    assert_eq!(
        app.tabs.canvas.scene.selected_id,
        Some(ann_id),
        "Escape consumed by close confirmation modal must not clear underlying canvas selection"
    );

    // 3. Re-open close confirmation modal via OS viewport close_requested() and click "Keep Running in System Tray"
    let mut raw_os_close = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0))),
        ..Default::default()
    };
    raw_os_close
        .viewports
        .entry(egui::ViewportId::ROOT)
        .or_default()
        .events
        .push(egui::ViewportEvent::Close);
    let _ = ctx.run_ui(raw_os_close, |ui| {
        app.render_ui(ui);
    });
    assert!(app.close_prompt_open);
    let keep_btn_rect = app
        .last_close_keep_running_button_rect
        .expect("Keep Running in System Tray button rect must be recorded");

    let click_keep = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0))),
        events: vec![
            egui::Event::PointerMoved(keep_btn_rect.center()),
            egui::Event::PointerButton {
                pos: keep_btn_rect.center(),
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos: keep_btn_rect.center(),
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ],
        ..Default::default()
    };
    let _ = ctx.run_ui(click_keep, |ui| {
        app.render_ui(ui);
    });

    assert!(!app.close_prompt_open);
    assert!(!app.close_confirmed_quit);
    assert_eq!(app.last_close_window_decision, Some(CloseWindowDecision::ParkedInTray));
    assert!(app.tray_daemon.studio_parked_in_tray);
    assert!(app.chrome.state.is_minimized);
    assert!(!app.chrome.state.is_focused);
    assert_eq!(
        app.hotkey_daemon.status,
        crate::capture::DaemonLifecycleStatus::RunningResident,
        "Keep Running in System Tray must keep GlobalHotkeyDaemon running"
    );
    assert!(
        app.tray_daemon.is_registered,
        "Keep Running in System Tray must keep SystemTrayDaemon registered"
    );

    // 4. Verify global F9 hotkey capture works while parked in tray, and double-clicking tray icon restores Studio window
    app.hotkey_daemon.queue_os_hotkey_str("F9").unwrap();
    let dispatched = app.poll_and_dispatch_global_hotkeys(&ctx);
    assert_eq!(dispatched.len(), 1);
    assert!(app.snip_overlay.is_active());
    app.apply_snip_outcome(&ctx, SnipOverlayOutcome::Cancelled);

    app.handle_tray_click(&ctx, TrayClickKind::DoubleLeftClick, false, [1850, 1050]);
    assert!(!app.tray_daemon.studio_parked_in_tray);
    assert!(!app.chrome.state.is_minimized);
    assert!(app.chrome.state.is_focused);
}

#[test]
fn ux022_remember_choice_and_direct_keep_running_or_quit_policies_persist_and_route_deterministically()
 {
    let temp_dir =
        std::env::temp_dir().join(format!("soulsnip_ux022_close_policy_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&temp_dir);
    std::fs::create_dir_all(&temp_dir).unwrap();
    std::fs::write(temp_dir.join(crate::config::PORTABLE_MARKER_FILE_NAME), b"portable=1\n")
        .unwrap();

    let ctx = egui::Context::default();
    let mut app = SoulSnipApp::with_portable_root(&temp_dir, None)
        .expect("with_portable_root must initialize");
    assert_eq!(app.config.window_close_behavior, WindowCloseBehavior::Ask);

    // 1. Open close modal, check "Remember my choice", and click "Keep Running in System Tray" ->
    // persists WindowCloseBehavior=keep_running to config.ini and parks immediately on subsequent close requests
    assert_eq!(app.request_window_close(&ctx), CloseWindowDecision::PromptOpened);
    let raw_1 = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0))),
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_1, |ui| {
        app.render_ui(ui);
    });
    let remember_rect = app
        .last_close_remember_checkbox_rect
        .expect("Remember my choice checkbox rect must be recorded");
    let click_remember = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0))),
        events: vec![
            egui::Event::PointerMoved(remember_rect.center()),
            egui::Event::PointerButton {
                pos: remember_rect.center(),
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos: remember_rect.center(),
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ],
        ..Default::default()
    };
    let _ = ctx.run_ui(click_remember, |ui| {
        app.render_ui(ui);
    });
    assert!(app.close_prompt_remember_choice);

    let keep_rect = app.last_close_keep_running_button_rect.unwrap();
    let click_keep = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0))),
        events: vec![
            egui::Event::PointerMoved(keep_rect.center()),
            egui::Event::PointerButton {
                pos: keep_rect.center(),
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos: keep_rect.center(),
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ],
        ..Default::default()
    };
    let _ = ctx.run_ui(click_keep, |ui| {
        app.render_ui(ui);
    });
    assert!(!app.close_prompt_open);
    assert_eq!(app.config.window_close_behavior, WindowCloseBehavior::KeepRunningInTray);
    assert_eq!(app.tray_daemon.window_close_behavior, WindowCloseBehavior::KeepRunningInTray);
    let saved_cfg =
        crate::config::load_config_from_path(&app.path_router.config_file_path).unwrap();
    assert_eq!(saved_cfg.window_close_behavior, WindowCloseBehavior::KeepRunningInTray);

    // Restore window and close again -> immediately parks to tray without opening modal
    app.handle_tray_click(&ctx, TrayClickKind::DoubleLeftClick, false, [1850, 1050]);
    assert!(!app.tray_daemon.studio_parked_in_tray);
    assert_eq!(app.request_window_close(&ctx), CloseWindowDecision::ParkedInTray);
    assert!(!app.close_prompt_open);
    assert!(app.tray_daemon.studio_parked_in_tray);

    // 2. Cycle close behavior via TopBarCommand::CycleWindowCloseBehavior -> QuitApplication
    let vp_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 720.0));
    app.execute_single_topbar_command(&ctx, TopBarCommand::CycleWindowCloseBehavior, vp_rect);
    assert_eq!(app.config.window_close_behavior, WindowCloseBehavior::QuitApplication);
    assert_eq!(app.request_window_close(&ctx), CloseWindowDecision::QuitApplication);
    assert!(app.close_confirmed_quit);
    assert_eq!(
        app.hotkey_daemon.status,
        crate::capture::DaemonLifecycleStatus::Stopped,
        "QuitApplication must stop GlobalHotkeyDaemon"
    );
    assert!(!app.tray_daemon.is_registered, "QuitApplication must unregister SystemTrayDaemon");

    let _ = std::fs::remove_dir_all(&temp_dir);
}
