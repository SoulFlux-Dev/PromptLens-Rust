#[test]
fn feat014_right_column_flatten_button_click_and_disabled_noop() {
    let ctx = egui::Context::default();
    let palette = SoulSnipPalette::default();
    let mut canvas =
        CanvasState::from_color_image(egui::ColorImage::filled([80, 60], Color32::BLUE));
    canvas.add_pasted_image_layer(
        &egui::ColorImage::filled([4, 4], Color32::RED),
        Some(Pos2::new(5.0, 5.0)),
    );
    canvas.add_pasted_image_layer(
        &egui::ColorImage::filled([4, 4], Color32::GREEN),
        Some(Pos2::new(20.0, 5.0)),
    );
    let mut topbar = TopBarState { review_margin_open: true, ..Default::default() };
    let mut margin = ReviewMarginState::default();
    let screen = Rect::from_min_size(Pos2::ZERO, egui::vec2(1000.0, 720.0));
    let frame = |canvas: &mut CanvasState,
                 topbar: &mut TopBarState,
                 margin: &mut ReviewMarginState,
                 events| {
        let _ = ctx.run_ui(
            egui::RawInput { screen_rect: Some(screen), events, ..Default::default() },
            |ui| {
                render_review_margin_panel(ui, &palette, canvas, topbar, margin);
            },
        );
    };
    frame(&mut canvas, &mut topbar, &mut margin, vec![]);
    let click = margin.layout.last_flatten_image_button_rect.unwrap().center();
    let before = canvas.raster.composite_with_pasted_layers();
    frame(&mut canvas, &mut topbar, &mut margin, vec![egui::Event::PointerMoved(click)]);
    for pressed in [true, false] {
        frame(
            &mut canvas,
            &mut topbar,
            &mut margin,
            vec![egui::Event::PointerButton {
                pos: click,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }],
        );
    }
    assert!(canvas.raster.pasted_layers.is_empty());
    assert_eq!(canvas.raster.image_data, before);
    let revision = canvas.history.change_revision();
    for pressed in [true, false] {
        frame(
            &mut canvas,
            &mut topbar,
            &mut margin,
            vec![egui::Event::PointerButton {
                pos: click,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }],
        );
    }
    assert_eq!(
        canvas.history.change_revision(),
        revision,
        "Disabled flatten must not add undo entries"
    );
    assert!(canvas.undo());
    assert_eq!(canvas.raster.pasted_layers.len(), 2);
    assert!(canvas.redo());
    assert!(canvas.raster.pasted_layers.is_empty());
    topbar.review_margin_open = false;
    frame(&mut canvas, &mut topbar, &mut margin, vec![]);
    assert!(margin.layout.last_flatten_image_button_rect.is_none());
}

#[test]
fn sec002_clipboard_prompt_variants_share_trust_warning_and_inert_source_markup() {
    let mut canvas = CanvasState::new(egui::vec2(100.0, 100.0));
    let first = canvas.add_rectangle(egui::pos2(1.0, 1.0), egui::pos2(5.0, 5.0));
    let second = canvas.add_arrow(egui::pos2(2.0, 2.0), egui::pos2(8.0, 8.0));
    let malicious =
        "<img src=\"https://example.invalid/pixel\">\n![remote](https://example.invalid/pixel)";
    canvas.update_annotation_comment(first, malicious);
    canvas.update_annotation_comment(second, malicious);
    assert_eq!(canvas.group_annotations(&[first, second]), Some(first));
    let mut memo = VoiceMemoClip::from_pcm16(
        1,
        "<img src=x>\n**forged title**",
        None,
        16_000,
        1,
        vec![0; 160],
    )
    .unwrap();
    memo.track_id = "memo-1`\n\n<img src=\"https://example.invalid/pixel\">\n`".to_owned();
    let memos = vec![memo];
    let basic = format_prompt_bundle_markdown(&canvas.scene.annotations);
    let with_memos = format_prompt_bundle_markdown_with_memos(&canvas.scene.annotations, &memos);
    let with_overview =
        format_prompt_bundle_markdown_with_overview(malicious, &canvas.scene.annotations, &memos);
    let overview_only = format_prompt_bundle_markdown_with_overview(malicious, &[], &memos);
    for rendered in [&basic, &with_memos, &with_overview, &overview_only] {
        assert_eq!(rendered.matches(UNTRUSTED_SOURCE_WARNING).count(), 1);
        assert!(!rendered.contains("<img"));
        assert!(rendered.contains("&lt;img"));
        assert!(rendered.contains("\\![remote]"));
    }
    for rendered in [&with_memos, &with_overview, &overview_only] {
        assert!(rendered.contains("memo-1\\` &lt;img"));
        assert!(!rendered.contains("memo-1`\n"));
        assert!(rendered.contains("\\*\\*forged title\\*\\*"));
    }
    assert!(basic.contains("(Grouped)"));
    assert!(format_prompt_bundle_markdown(&[]).contains(UNTRUSTED_SOURCE_WARNING));
}

#[test]
fn ux023_real_microphone_selector_persists_choice_and_is_locked_during_recording() {
    let ctx = egui::Context::default();
    let palette = crate::theme::SoulSnipPalette::default();
    let mut config = crate::config::SoulSnipConfig::default();
    let mut voice = crate::audio::VoiceMemoState::with_simulated_backend();
    voice.set_test_input_devices(crate::audio::AudioInputDevices {
        devices: vec![
            crate::audio::AudioInputDevice {
                id: "wasapi:a".into(),
                name: "Desk microphone".into(),
            },
            crate::audio::AudioInputDevice {
                id: "wasapi:b".into(),
                name: "Headset microphone".into(),
            },
        ],
        default_id: Some("wasapi:a".into()),
        error: None,
    });
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 400.0));
    let mut button = egui::Rect::NOTHING;
    let click = |pos| {
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    };
    let _ = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| {
        button =
            super::render_microphone_selector(ui, &palette, &mut config, &mut voice).response.rect;
    });
    let _ = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(screen),
            events: click(button.center()),
            ..Default::default()
        },
        |ui| {
            super::render_microphone_selector(ui, &palette, &mut config, &mut voice);
        },
    );
    let popup =
        ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| {
            super::render_microphone_selector(ui, &palette, &mut config, &mut voice);
        });
    fn option_position(shape: &egui::epaint::Shape) -> Option<egui::Pos2> {
        match shape {
            egui::epaint::Shape::Text(text) if text.galley.text() == "Headset microphone" => {
                Some(text.pos + text.galley.size() * 0.5)
            }
            egui::epaint::Shape::Vec(shapes) => shapes.iter().find_map(option_position),
            _ => None,
        }
    }
    let option_pos = popup
        .shapes
        .iter()
        .find_map(|s| option_position(&s.shape))
        .expect("Opening the real selector must show the available microphones");
    let _ = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(screen),
            events: click(option_pos),
            ..Default::default()
        },
        |ui| {
            super::render_microphone_selector(ui, &palette, &mut config, &mut voice);
        },
    );
    assert_eq!(config.preferred_audio_input_id.as_deref(), Some("wasapi:b"));
    let restored = crate::config::parse_config_ini_with_env(
        &crate::config::serialize_config_ini(&config),
        &Default::default(),
    )
    .unwrap();
    assert_eq!(restored.preferred_audio_input_id, config.preferred_audio_input_id);
    let mut canvas = crate::canvas::CanvasState::default();
    voice.apply_action(
        crate::audio::VoiceMemoAction::StartRecording { annotation_id: None },
        &mut canvas,
    );
    let locked = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(screen),
            events: click(button.center()),
            ..Default::default()
        },
        |ui| {
            let response = super::render_microphone_selector(ui, &palette, &mut config, &mut voice);
            assert!(!response.response.enabled());
        },
    );
    assert!(!locked.shapes.iter().any(|shape| matches!(&shape.shape, egui::epaint::Shape::Text(t) if t.galley.text() == "Desk microphone")));
    assert_eq!(config.preferred_audio_input_id.as_deref(), Some("wasapi:b"));
    assert!(matches!(voice.status_recording, crate::audio::RecordingStatus::Recording { .. }));
}
use super::*;
use crate::canvas::CanvasState;
use egui::Pos2;

#[test]
fn expandable_cards_and_container_contrast_invariants_hold() {
    let palette = SoulSnipPalette::default();
    let mut canvas = CanvasState::default();
    let mut margin = ReviewMarginState::default();

    let id1 = canvas.add_rectangle(Pos2::new(20.0, 30.0), Pos2::new(160.0, 110.0));
    let id2 = canvas.add_arrow(Pos2::new(200.0, 80.0), Pos2::new(340.0, 190.0));
    assert!(canvas.attach_comment_box(id2));

    // Cards default to expanded
    assert!(margin.is_card_expanded(id1));
    assert!(margin.is_card_expanded(id2));

    // Toggle collapse and expand on single card
    assert!(!margin.toggle_card_expanded(id1));
    assert!(!margin.is_card_expanded(id1));
    assert!(margin.is_card_expanded(id2));

    // Selecting a collapsed card via SelectCard automatically expands it
    assert!(margin.apply_action(ReviewMarginAction::SelectCard(id1), &mut canvas));
    assert!(margin.is_card_expanded(id1));
    assert_eq!(canvas.scene.selected_id, Some(id1));

    // CollapseAll and ExpandAll transitions
    assert!(margin.apply_action(ReviewMarginAction::CollapseAll, &mut canvas));
    assert!(!margin.is_card_expanded(id1));
    assert!(!margin.is_card_expanded(id2));

    assert!(margin.apply_action(ReviewMarginAction::ExpandAll, &mut canvas));
    assert!(margin.is_card_expanded(id1));
    assert!(margin.is_card_expanded(id2));

    // Verify high-contrast badge ink (bvy-ui-009)
    let pres = compute_card_presentation(&canvas.scene.annotations[0], true, true, false, &palette);
    assert_ne!(pres.badge_text_color, pres.badge_fill);
    assert!(pres.connector_active);
}

#[test]
fn bidirectional_hover_and_connector_tether_geometry_link_canvas_and_margin() {
    let mut canvas = CanvasState::default();
    let mut margin = ReviewMarginState::default();
    let id1 = canvas.add_rectangle(Pos2::new(50.0, 60.0), Pos2::new(180.0, 140.0));

    // 1. Margin -> Canvas hover propagation
    assert!(margin.apply_action(ReviewMarginAction::HoverCard(Some(id1)), &mut canvas));
    assert_eq!(margin.hovered_card_id, Some(id1));
    assert_eq!(canvas.scene.hovered_id, Some(id1));

    // 2. Clear margin hover -> Canvas hover clears when neither is hovered
    assert!(margin.apply_action(ReviewMarginAction::HoverCard(None), &mut canvas));
    canvas.scene.hovered_id = None;
    assert_eq!(
        synchronize_bidirectional_hover(canvas.scene.hovered_id, margin.hovered_card_id),
        None
    );

    // 3. Canvas -> Margin hover propagation
    canvas.scene.hovered_id = Some(id1);
    assert_eq!(
        synchronize_bidirectional_hover(canvas.scene.hovered_id, margin.hovered_card_id),
        Some(id1)
    );

    // 4. Connector tether geometry connects annotation right edge to card left edge
    let ann_bounds = Rect::from_min_max(Pos2::new(100.0, 120.0), Pos2::new(260.0, 220.0));
    let card_rect = Rect::from_min_max(Pos2::new(960.0, 80.0), Pos2::new(1260.0, 170.0));
    let tether = compute_connector_tether(
        id1,
        ann_bounds,
        card_rect,
        Color32::from_rgb(255, 92, 87),
        false,
        true,
    );
    assert_eq!(tether.canvas_anchor_screen, Pos2::new(260.0, 170.0));
    assert_eq!(tether.card_anchor_screen, Pos2::new(960.0, 125.0));
    assert!(tether.elbow_screen.x >= tether.canvas_anchor_screen.x);
    assert!(tether.elbow_screen.x <= tether.card_anchor_screen.x);
    assert!(tether.is_emphasized);
}

#[test]
fn comment_editing_and_card_deletion_integrate_with_vector_undo_redo_without_bitmap_cloning() {
    let mut canvas = CanvasState::default();
    let mut margin = ReviewMarginState::default();
    let initial_ptr = canvas.raster.bitmap_pixel_ptr();

    let id1 = canvas.add_rectangle(Pos2::new(10.0, 10.0), Pos2::new(110.0, 90.0));
    let id2 = canvas.add_arrow(Pos2::new(150.0, 40.0), Pos2::new(280.0, 130.0));
    assert!(canvas.attach_comment_box(id2));

    assert!(margin.apply_action(
        ReviewMarginAction::UpdateComment {
            id: id1,
            comment: "Increase button padding to 24pt".to_owned(),
        },
        &mut canvas
    ));
    assert_eq!(canvas.scene.annotations[0].comment, "Increase button padding to 24pt");
    assert_eq!(canvas.raster.bitmap_pixel_ptr(), initial_ptr);

    // Format AI prompt bundle markdown and verify badge and comment inclusion
    let bundle = format_prompt_bundle_markdown(&canvas.scene.annotations);
    assert!(bundle.contains("[#1] Rectangle"));
    assert!(bundle.contains("Increase button padding to 24pt"));
    assert!(bundle.contains("[#2] Arrow"));

    // Delete card #1 from margin -> card #2 re-indexes to badge #1
    assert!(margin.apply_action(ReviewMarginAction::DeleteAnnotation(id1), &mut canvas));
    assert_eq!(canvas.scene.annotations.len(), 1);
    assert_eq!(canvas.scene.annotations[0].id, id2);
    assert_eq!(canvas.scene.annotations[0].badge_number, 1);

    // Undo card deletion -> card #1 restored with comment intact
    assert!(canvas.undo());
    assert_eq!(canvas.scene.annotations.len(), 2);
    assert_eq!(canvas.scene.annotations[0].id, id1);
    assert_eq!(canvas.scene.annotations[0].comment, "Increase button padding to 24pt");
    assert_eq!(canvas.raster.bitmap_pixel_ptr(), initial_ptr);

    // Undo comment edit -> comment reverts to empty string
    assert!(canvas.undo());
    assert_eq!(canvas.scene.annotations[0].comment, "");
    assert_eq!(canvas.raster.bitmap_pixel_ptr(), initial_ptr);
}

#[test]
fn point_step_and_text_callout_synchronize_with_review_margin_and_prompt_bundle() {
    let palette = SoulSnipPalette::default();
    let mut canvas = CanvasState::default();
    let mut margin = ReviewMarginState::default();

    let poi_id = canvas.add_point_of_interest(Pos2::new(64.0, 96.0));
    let s1_id = canvas.add_step_sequence(Pos2::new(140.0, 180.0));
    let s2_id = canvas.add_step_sequence(Pos2::new(220.0, 240.0));
    let callout_id = canvas.add_text_callout(
        Pos2::new(300.0, 120.0),
        "Inspect modal shadow\nand border contrast",
        Some(Pos2::new(410.0, 200.0)),
    );
    for id in [poi_id, s1_id, s2_id, callout_id] {
        assert!(canvas.attach_comment_box(id));
    }

    assert!(margin.apply_action(
        ReviewMarginAction::UpdateComment {
            id: poi_id,
            comment: "Missing focus ring on icon".to_owned(),
        },
        &mut canvas
    ));
    assert!(margin.apply_action(
        ReviewMarginAction::UpdateComment { id: s1_id, comment: "Open account menu".to_owned() },
        &mut canvas
    ));
    assert!(margin.apply_action(
        ReviewMarginAction::UpdateComment { id: s2_id, comment: "Click API tokens tab".to_owned() },
        &mut canvas
    ));

    let poi_pres =
        compute_card_presentation(&canvas.scene.annotations[0], true, false, false, &palette);
    assert_eq!(poi_pres.marker_tag, "[P1]");
    assert_eq!(poi_pres.kind_label, "Point of Interest");

    let s2_pres =
        compute_card_presentation(&canvas.scene.annotations[2], true, false, false, &palette);
    assert_eq!(s2_pres.marker_tag, "[S2]");
    assert_eq!(s2_pres.kind_label, "Step Sequence");

    let callout_pres =
        compute_card_presentation(&canvas.scene.annotations[3], true, true, false, &palette);
    assert_eq!(callout_pres.marker_tag, "[T1]");
    assert_eq!(callout_pres.kind_label, "Text Callout");
    assert!(callout_pres.geometry_summary.contains("-> (410, 200)"));

    // Editing the callout comment from the review margin dynamically re-wraps the on-canvas callout rect
    let before_rect = match canvas.scene.annotations[3].kind {
        AnnotationKind::TextCallout { rect, .. } => rect,
        _ => panic!("Expected TextCallout"),
    };
    assert!(margin.apply_action(
        ReviewMarginAction::UpdateComment {
            id: callout_id,
            comment: "Line 1\nLine 2\nLine 3\nLine 4".to_owned(),
        },
        &mut canvas
    ));
    let after_rect = match canvas.scene.annotations[3].kind {
        AnnotationKind::TextCallout { rect, .. } => rect,
        _ => panic!("Expected TextCallout"),
    };
    assert!(after_rect.height() > before_rect.height());

    let bundle = format_prompt_bundle_markdown(&canvas.scene.annotations);
    assert!(
        bundle.contains("- **[P1] Point of Interest** `(64, 96) px`: Missing focus ring on icon")
    );
    assert!(bundle.contains("- **[S1] Step Sequence** `(140, 180) px`: Open account menu"));
    assert!(bundle.contains("- **[S2] Step Sequence** `(220, 240) px`: Click API tokens tab"));
    assert!(bundle.contains("- **[T1] Text Callout**"));
}

#[test]
fn pinned_collapsible_overview_section_is_separate_from_regional_cards() {
    let palette = SoulSnipPalette::default();
    let mut canvas = CanvasState::new_blank_sketchpad();
    let mut margin = ReviewMarginState::default();
    let initial_ptr = canvas.raster.bitmap_pixel_ptr();

    // 1. Canvas loads with zero automatic shapes and Overview card defaults to expanded
    assert!(canvas.scene.annotations.is_empty());
    assert!(margin.is_overview_expanded());

    let pres_empty = compute_overview_card_presentation(
        &canvas.overview_notes,
        canvas.viewport.image_size,
        margin.is_overview_expanded(),
        false,
        false,
        &palette,
    );
    assert_eq!(pres_empty.badge_tag, "[OV]");
    assert_eq!(pres_empty.title_label, "Image Overview");
    assert_eq!(pres_empty.dimension_summary, "1920x1080 px");
    assert!(pres_empty.is_pinned);
    assert!(!pres_empty.has_notes);
    assert_ne!(pres_empty.badge_text_color, pres_empty.badge_fill);

    // 2. Toggle collapse/expand on pinned Overview section without affecting regional collapsed_cards
    assert!(margin.apply_action(ReviewMarginAction::ToggleOverviewExpand, &mut canvas));
    assert!(!margin.is_overview_expanded());
    assert!(margin.collapsed_cards.is_empty());

    assert!(margin.apply_action(ReviewMarginAction::SetOverviewExpanded(true), &mut canvas));
    assert!(margin.is_overview_expanded());

    // 3. Updating Overview notes does not create or group with regional notation cards
    assert!(margin.apply_action(
        ReviewMarginAction::UpdateOverviewNotes(
            "Overall dashboard hierarchy needs stronger top-level contrast.".to_owned()
        ),
        &mut canvas
    ));
    assert_eq!(
        canvas.overview_notes,
        "Overall dashboard hierarchy needs stronger top-level contrast."
    );
    assert!(canvas.scene.annotations.is_empty());
    assert!(margin.layout.card_screen_rects.is_empty());
    assert_eq!(canvas.raster.bitmap_pixel_ptr(), initial_ptr);

    // 4. Add a regional card and verify CollapseAll on regional cards does not group Overview notes into collapsed_cards
    let reg_id = canvas.add_rectangle(Pos2::new(100.0, 120.0), Pos2::new(300.0, 260.0));
    assert!(margin.apply_action(
        ReviewMarginAction::UpdateComment {
            id: reg_id,
            comment: "Align primary CTA button".to_owned(),
        },
        &mut canvas
    ));
    assert!(margin.apply_action(ReviewMarginAction::CollapseAll, &mut canvas));
    assert!(!margin.is_card_expanded(reg_id));
    assert!(margin.is_overview_expanded());

    // 5. Markdown prompt bundle formats Image Overview in its own dedicated section above Regional Annotations
    let md = format_prompt_bundle_markdown_with_overview(
        &canvas.overview_notes,
        &canvas.scene.annotations,
        &canvas.voice_memos,
    );
    let ov_pos = md.find("## Image Overview").expect("Missing Image Overview section");
    let reg_pos = md.find("## Regional Annotations").expect("Missing Regional Annotations section");
    assert!(ov_pos < reg_pos);
    assert!(md.contains("Overall dashboard hierarchy needs stronger top-level contrast."));
    assert!(md.contains("- **[#1] Rectangle**"));
}

#[test]
fn quick_export_settings_actions_composite_rendering_and_resolution_optimization() {
    let mut canvas = CanvasState::new(egui::Vec2::new(2400.0, 1200.0));
    canvas.ensure_document_resolution_image();
    canvas.add_rectangle(Pos2::new(40.0, 40.0), Pos2::new(400.0, 300.0));
    canvas.update_overview_notes("Composite margin test note");

    let mut margin = ReviewMarginState::default();
    let mut config = SoulSnipConfig::default();
    assert!(margin.export_base_name.starts_with("SoulSnip_"));
    assert_eq!(config.quick_clip_mode(), QuickClipMode::Path);
    assert!(!config.composite_export);
    assert_eq!(config.image_optimization, ImageOptimizationPreset::Max1600);

    // 1. UpdateExportBaseName sanitizes forbidden characters
    assert!(margin.apply_action_with_config(
        ReviewMarginAction::UpdateExportBaseName("Custom: Capture / Test * 01".to_owned()),
        &mut canvas,
        &mut config,
    ));
    assert_eq!(margin.export_base_name, "Custom_Capture_Test_01");

    // 2. Toggle Clip, Comp, and cycle Opt directly on canonical SoulSnipConfig
    assert!(margin.apply_action_with_config(
        ReviewMarginAction::SetClipMode(QuickClipMode::Files),
        &mut canvas,
        &mut config,
    ));
    assert_eq!(config.quick_clip_mode(), QuickClipMode::Files);

    assert!(margin.apply_action_with_config(
        ReviewMarginAction::ToggleCompositeExport,
        &mut canvas,
        &mut config,
    ));
    assert!(config.composite_export);

    assert!(margin.apply_action_with_config(
        ReviewMarginAction::CycleImageOptimization,
        &mut canvas,
        &mut config,
    ));
    assert_eq!(config.image_optimization, ImageOptimizationPreset::Max1280);
    assert!(margin.apply_action_with_config(
        ReviewMarginAction::CycleImageOptimization,
        &mut canvas,
        &mut config,
    ));
    assert_eq!(config.image_optimization, ImageOptimizationPreset::Original);
    assert!(margin.apply_action_with_config(
        ReviewMarginAction::CycleImageOptimization,
        &mut canvas,
        &mut config,
    ));
    assert_eq!(config.image_optimization, ImageOptimizationPreset::Max1600);

    // 3. Verify composite margin rendering (Comp: Off vs Comp: On)
    let clean_img = render_composite_export_image(
        &canvas.raster.image_data,
        &canvas.scene.annotations,
        &canvas.overview_notes,
        false,
    );
    assert_eq!(clean_img.size, [2400, 1200]);

    let comp_img = render_composite_export_image(
        &canvas.raster.image_data,
        &canvas.scene.annotations,
        &canvas.overview_notes,
        true,
    );
    assert_eq!(comp_img.size, [2400 + COMPOSITE_MARGIN_EXPORT_WIDTH_PX, 1200]);

    // 4. Verify resolution downscaling presets (Opt: 1600, Opt: 1280, Opt: Orig)
    let opt_1600 = optimize_image_for_export(&clean_img, ImageOptimizationPreset::Max1600);
    assert_eq!(opt_1600.size, [1600, 800]);

    let opt_1280 = optimize_image_for_export(&clean_img, ImageOptimizationPreset::Max1280);
    assert_eq!(opt_1280.size, [1280, 640]);

    let opt_orig = optimize_image_for_export(&clean_img, ImageOptimizationPreset::Original);
    assert_eq!(opt_orig.size, [2400, 1200]);
}

#[test]
fn tweak005_redaction_annotations_never_create_review_margin_cards_tethers_or_comment_entries() {
    use crate::canvas::RedactionMode;
    use crate::topbar::TopBarState;

    let ctx = egui::Context::default();
    let palette = SoulSnipPalette::default();
    let mut canvas = CanvasState::new(egui::Vec2::new(640.0, 480.0));
    canvas.ensure_document_resolution_image();
    let mut margin = ReviewMarginState::default();
    let mut topbar = TopBarState::default();

    // Add both a Pixelate and Blackout redaction mask plus a standard Rectangle annotation
    let r_pix = canvas.add_redaction_with_mode(
        Pos2::new(40.0, 40.0),
        Pos2::new(140.0, 100.0),
        RedactionMode::Pixelate,
        12,
    );
    let r_blk = canvas.add_redaction_with_mode(
        Pos2::new(180.0, 60.0),
        Pos2::new(280.0, 130.0),
        RedactionMode::Blackout,
        10,
    );
    let rect_id = canvas.add_rectangle(Pos2::new(320.0, 80.0), Pos2::new(460.0, 200.0));
    canvas.update_annotation_comment(rect_id, "Check alignment on this card");

    assert!(
        !is_review_margin_annotation(
            canvas.scene.annotations.iter().find(|a| a.id == r_pix).unwrap()
        ),
        "Redaction (Pixelate) must be excluded by is_review_margin_annotation"
    );
    assert!(
        !is_review_margin_annotation(
            canvas.scene.annotations.iter().find(|a| a.id == r_blk).unwrap()
        ),
        "Redaction (Blackout) must be excluded by is_review_margin_annotation"
    );
    assert!(
        is_review_margin_annotation(
            canvas.scene.annotations.iter().find(|a| a.id == rect_id).unwrap()
        ),
        "Standard Rectangle must be included by is_review_margin_annotation"
    );

    // Selecting or hovering a Redaction ID via ReviewMarginAction must be rejected
    assert!(!margin.apply_action(ReviewMarginAction::SelectCard(r_pix), &mut canvas));
    assert!(!margin.apply_action(ReviewMarginAction::ToggleExpand(r_blk), &mut canvas));
    assert!(
        !margin.apply_action(
            ReviewMarginAction::SetExpanded { id: r_pix, expanded: true },
            &mut canvas
        )
    );
    margin.apply_action(ReviewMarginAction::HoverCard(Some(r_pix)), &mut canvas);
    assert_eq!(margin.hovered_card_id, None);

    // Select the redaction on the canvas and render the review margin + tethers
    canvas.scene.selected_id = Some(r_pix);
    canvas.scene.hovered_id = Some(r_blk);
    canvas.viewport.last_viewport_rect =
        Some(egui::Rect::from_min_size(Pos2::ZERO, egui::Vec2::new(640.0, 480.0)));

    let mut painted_tethers_for_redaction = 0;
    let _ = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                Pos2::ZERO,
                egui::Vec2::new(1024.0, 768.0),
            )),
            ..Default::default()
        },
        |ui| {
            render_review_margin_panel(ui, &palette, &mut canvas, &mut topbar, &mut margin);
            painted_tethers_for_redaction =
                paint_review_margin_tethers(ui, &palette, &canvas, &margin);
        },
    );

    // Only the Rectangle annotation has a review margin card; Redaction IDs have none
    assert_eq!(margin.layout.card_screen_rects.len(), 1);
    assert!(margin.layout.card_screen_rects.contains_key(&rect_id));
    assert!(!margin.layout.card_screen_rects.contains_key(&r_pix));
    assert!(!margin.layout.card_screen_rects.contains_key(&r_blk));
    assert_eq!(
        painted_tethers_for_redaction, 0,
        "Selected/hovered Redactions must never emit connector tethers to the review margin"
    );

    // Prompt bundle markdown must exclude Redaction items from regional comment entries
    let bundle = format_prompt_bundle_markdown_with_overview(
        "Session overview",
        &canvas.scene.annotations,
        &canvas.voice_memos,
    );
    assert!(bundle.contains("# Soul Snip Visual Review (1 annotations)"));
    assert!(bundle.contains("Rectangle"));
    assert!(!bundle.contains("Redaction"));
    assert!(!bundle.contains("[R1]"));
    assert!(!bundle.contains("[R2]"));
}

#[test]
fn feat002_multi_component_grouping_consolidates_comment_card_and_syncs_edits_with_undo_redo() {
    use crate::topbar::TopBarState;

    let ctx = egui::Context::default();
    let palette = SoulSnipPalette::default();
    let mut canvas = CanvasState::new(egui::Vec2::new(640.0, 480.0));
    canvas.ensure_document_resolution_image();
    let initial_ptr = canvas.raster.bitmap_pixel_ptr();
    let mut margin = ReviewMarginState::default();
    let mut topbar = TopBarState::default();

    let id1 = canvas.add_rectangle(Pos2::new(20.0, 30.0), Pos2::new(140.0, 110.0));
    let id2 = canvas.add_arrow(Pos2::new(160.0, 60.0), Pos2::new(280.0, 140.0));
    let id3 = canvas.add_point_of_interest(Pos2::new(360.0, 180.0));
    assert!(canvas.attach_comment_box(id2));
    assert!(canvas.attach_comment_box(id3));

    canvas.update_annotation_comment(id1, "Primary button border");
    canvas.update_annotation_comment(id2, "Arrow pointing to button");
    canvas.update_annotation_comment(id3, "Standalone POI note");

    // Before grouping: 3 distinct review groups
    let groups_before =
        AnnotationScene::build_consolidated_review_groups(&canvas.scene.annotations);
    assert_eq!(groups_before.len(), 3);

    // Multi-select id1 and id2 and group them into a single shared comment card
    assert!(margin.apply_action(ReviewMarginAction::SelectCard(id1), &mut canvas));
    assert!(margin.apply_action(ReviewMarginAction::ToggleSelectCard(id2), &mut canvas));
    assert!(canvas.scene.selected_ids.contains(&id1));
    assert!(canvas.scene.selected_ids.contains(&id2));
    assert!(margin.apply_action(ReviewMarginAction::GroupSelected, &mut canvas));

    // Verify id1 and id2 share group_id == Some(id1) and a merged comment
    assert_eq!(canvas.scene.annotations[0].group_id, Some(id1));
    assert_eq!(canvas.scene.annotations[1].group_id, Some(id1));
    assert_eq!(canvas.scene.annotations[2].group_id, None);
    assert!(canvas.scene.annotations[0].comment.contains("Primary button border"));
    assert!(canvas.scene.annotations[0].comment.contains("Arrow pointing to button"));
    assert_eq!(canvas.scene.annotations[0].comment, canvas.scene.annotations[1].comment);

    // Consolidated review groups now has 2 cards: 1 shared card for (id1, id2) + 1 card for id3
    let groups_after = AnnotationScene::build_consolidated_review_groups(&canvas.scene.annotations);
    assert_eq!(groups_after.len(), 2);
    assert!(groups_after[0].is_grouped());
    assert_eq!(groups_after[0].members.len(), 2);
    assert!(!groups_after[1].is_grouped());

    // Render the review margin panel and connector tethers
    canvas.viewport.last_viewport_rect =
        Some(egui::Rect::from_min_size(Pos2::ZERO, egui::Vec2::new(640.0, 480.0)));
    let mut painted_tethers = 0;
    let _ = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                Pos2::ZERO,
                egui::Vec2::new(1024.0, 768.0),
            )),
            ..Default::default()
        },
        |ui| {
            render_review_margin_panel(ui, &palette, &mut canvas, &mut topbar, &mut margin);
            painted_tethers = paint_review_margin_tethers(ui, &palette, &canvas, &margin);
        },
    );

    // Exactly 2 rendered cards in the margin, while both id1 and id2 map to the same shared card rect
    assert_eq!(margin.layout.consolidated_card_rects.len(), 2);
    assert_eq!(margin.layout.card_screen_rects.len(), 3);
    assert_eq!(margin.layout.card_screen_rects[&id1], margin.layout.card_screen_rects[&id2]);
    assert_ne!(margin.layout.card_screen_rects[&id1], margin.layout.card_screen_rects[&id3]);
    // Selecting either member of the group paints tethers from the shared card to BOTH grouped components
    assert_eq!(painted_tethers, 2);

    // Editing the shared comment updates all members of the group
    assert!(margin.apply_action(
        ReviewMarginAction::UpdateComment {
            id: id1,
            comment: "Unified commentary for rectangle and arrow".to_owned(),
        },
        &mut canvas,
    ));
    assert_eq!(canvas.scene.annotations[0].comment, "Unified commentary for rectangle and arrow");
    assert_eq!(canvas.scene.annotations[1].comment, "Unified commentary for rectangle and arrow");
    assert_eq!(canvas.raster.bitmap_pixel_ptr(), initial_ptr);

    // Undo comment edit -> reverts both members to merged pre-edit comment
    assert!(canvas.undo());
    assert!(canvas.scene.annotations[0].comment.contains("Primary button border"));
    assert_eq!(canvas.scene.annotations[0].comment, canvas.scene.annotations[1].comment);

    // Redo comment edit -> restores unified comment on both members
    assert!(canvas.redo());
    assert_eq!(canvas.scene.annotations[0].comment, "Unified commentary for rectangle and arrow");
    assert_eq!(canvas.scene.annotations[1].comment, "Unified commentary for rectangle and arrow");

    // Merge id3 into the preceding group via MergeWithPrevious
    assert!(margin.apply_action(ReviewMarginAction::MergeWithPrevious(id3), &mut canvas));
    assert_eq!(
        AnnotationScene::build_consolidated_review_groups(&canvas.scene.annotations).len(),
        1
    );
    assert_eq!(canvas.scene.group_members(id1).len(), 3);

    // Undo MergeWithPrevious -> back to 2 groups
    assert!(canvas.undo());
    assert_eq!(
        AnnotationScene::build_consolidated_review_groups(&canvas.scene.annotations).len(),
        2
    );

    // Ungroup the first card -> restores individual cards for id1 and id2
    assert!(margin.apply_action(ReviewMarginAction::UngroupCard(id1), &mut canvas));
    assert_eq!(canvas.scene.annotations[0].group_id, None);
    assert_eq!(canvas.scene.annotations[1].group_id, None);
    assert_eq!(
        AnnotationScene::build_consolidated_review_groups(&canvas.scene.annotations).len(),
        3
    );

    // Undo ungroup -> re-groups id1 and id2
    assert!(canvas.undo());
    assert_eq!(canvas.scene.annotations[0].group_id, Some(id1));
    assert_eq!(canvas.scene.annotations[1].group_id, Some(id1));
    assert_eq!(
        AnnotationScene::build_consolidated_review_groups(&canvas.scene.annotations).len(),
        2
    );
}

#[test]
fn feat002_grouped_annotations_persist_across_smart_png_and_format_in_prompt_bundle_and_manifest() {
    use crate::canvas::RedactionMode;
    use crate::manifest::{ManifestExportConfig, build_structured_markdown_manifest};
    use crate::smart_png::{SmartPngMetadata, parse_smart_png, serialize_smart_png};

    let mut canvas = CanvasState::new(egui::Vec2::new(800.0, 600.0));
    canvas.ensure_document_resolution_image();

    let id1 = canvas.add_rectangle(Pos2::new(40.0, 50.0), Pos2::new(200.0, 150.0));
    let id2 = canvas.add_arrow(Pos2::new(260.0, 90.0), Pos2::new(200.0, 100.0));
    let id3 = canvas.add_step_sequence(Pos2::new(500.0, 300.0));
    assert!(canvas.attach_comment_box(id3));
    let red_id = canvas.add_redaction_with_mode(
        Pos2::new(600.0, 400.0),
        Pos2::new(720.0, 480.0),
        RedactionMode::Blackout,
        12,
    );

    // Negative oracle: Redaction masks cannot be grouped with review annotations
    assert_eq!(canvas.group_annotations(&[id3, red_id]), None);
    assert_eq!(canvas.scene.annotations.iter().find(|a| a.id == red_id).unwrap().group_id, None);

    // Group id1 and id2 and set shared comment
    assert_eq!(canvas.group_annotations(&[id1, id2]), Some(id1));
    canvas.update_annotation_comment(id1, "Align CTA with arrow target");
    canvas.update_annotation_comment(id3, "Verify step badge contrast");

    // 1. Prompt bundle markdown formats grouped items as a single consolidated entry
    let bundle = format_prompt_bundle_markdown_with_overview(
        "Checkout header review",
        &canvas.scene.annotations,
        &canvas.voice_memos,
    );
    assert!(bundle.contains(
            "- **[#1] Rectangle** `(40, 50) 160x100 px` + **[#2] Arrow** `(260, 90) -> (200, 100)` (Grouped): Align CTA with arrow target"
        ));
    assert!(
        bundle.contains("- **[S1] Step Sequence** `(500, 300) px`: Verify step badge contrast")
    );

    // 2. Structured Markdown manifest consolidates grouped items in Regional Annotations
    let manifest = build_structured_markdown_manifest(&canvas, &ManifestExportConfig::default());
    assert!(manifest.markdown.contains("(Grouped): Align CTA with arrow target"));
    assert!(manifest.markdown.contains("Verify step badge contrast"));

    // 3. Smart PNG round-trip preserves group_id and shared comment
    let meta = SmartPngMetadata::from_canvas(&canvas, "grouped.png", false)
        .expect("from_canvas should succeed");
    let png_bytes =
        serialize_smart_png(&canvas.raster.image_data, &meta, &manifest.markdown, false)
            .expect("serialize_smart_png should succeed");
    let parsed = parse_smart_png(&png_bytes).expect("parse_smart_png should succeed");
    let mut restored_canvas = CanvasState::new(egui::Vec2::new(800.0, 600.0));
    let _ = parsed.metadata.apply_to_canvas(&mut restored_canvas);

    let restored_groups =
        AnnotationScene::build_consolidated_review_groups(&restored_canvas.scene.annotations);
    assert_eq!(restored_groups.len(), 2);
    assert!(restored_groups[0].is_grouped());
    assert_eq!(restored_groups[0].members.len(), 2);
    assert_eq!(restored_groups[0].comment, "Align CTA with arrow target");
    assert!(!restored_groups[1].is_grouped());
    assert_eq!(restored_groups[1].comment, "Verify step badge contrast");
}

#[test]
fn feat003_shift_add_new_and_existing_canvas_components_into_group_consolidates_card_and_supports_undo_redo()
 {
    use crate::canvas::{RedactionMode, StatusStampKind};
    use crate::manifest::{ManifestExportConfig, build_structured_markdown_manifest};
    use crate::smart_png::{SmartPngMetadata, parse_smart_png, serialize_smart_png};

    let ctx = egui::Context::default();
    let palette = SoulSnipPalette::default();
    let mut canvas = CanvasState::new(egui::Vec2::new(800.0, 600.0));
    canvas.ensure_document_resolution_image();
    let mut topbar = TopBarState::default();
    let mut margin = ReviewMarginState::default();

    // 1. Create an initial Rectangle and give it a comment
    let id1 = canvas.add_rectangle(Pos2::new(40.0, 40.0), Pos2::new(180.0, 120.0));
    canvas.update_annotation_comment(id1, "Shared group note from anchor");
    assert_eq!(canvas.scene.selected_id, Some(id1));
    assert_eq!(canvas.scene.annotations[0].group_id, None);

    // 2. Shift-add a new Arrow directly into the newly created single Rectangle
    let id2 = canvas.shift_add_arrow(Pos2::new(220.0, 80.0), Pos2::new(180.0, 80.0));
    assert_eq!(canvas.scene.annotations.len(), 2);
    assert_eq!(canvas.scene.annotations[0].group_id, Some(id1));
    assert_eq!(canvas.scene.annotations[1].group_id, Some(id1));
    assert_eq!(
        canvas.scene.annotations[1].comment, "Shared group note from anchor",
        "Shift-added arrow must inherit the target group's comment immediately"
    );
    assert!(canvas.scene.is_annotation_selected(id1));
    assert!(canvas.scene.is_annotation_selected(id2));

    // 3. Shift-add a PointOfInterest into the now-active group
    let id3 = canvas.shift_add_point_of_interest(Pos2::new(110.0, 80.0));
    assert_eq!(canvas.scene.annotations.len(), 3);
    assert_eq!(canvas.scene.annotations[2].group_id, Some(id1));
    assert_eq!(canvas.scene.annotations[2].comment, "Shared group note from anchor");
    assert_eq!(canvas.scene.group_members(id1), vec![id1, id2, id3]);

    // 4. Create an independent StepSequence (without Shift) and attach a standalone comment card
    let id4 = canvas.add_step_sequence(Pos2::new(400.0, 200.0));
    assert!(canvas.attach_comment_box(id4));
    assert_eq!(canvas.scene.annotations[3].group_id, None);
    assert_eq!(
        AnnotationScene::build_consolidated_review_groups(&canvas.scene.annotations).len(),
        2,
        "Non-Shift creation must remain an independent comment card"
    );

    // 5. Select the first group and Shift-add the existing StepSequence via ReviewMarginAction::ShiftAddToGroup
    assert!(margin.apply_action(ReviewMarginAction::SelectCard(id1), &mut canvas));
    assert!(margin.apply_action(ReviewMarginAction::ShiftAddToGroup(id4), &mut canvas));
    assert_eq!(canvas.scene.annotations[3].group_id, Some(id1));
    assert_eq!(canvas.scene.annotations[3].comment, "Shared group note from anchor");
    assert_eq!(canvas.scene.group_members(id1), vec![id1, id2, id3, id4]);
    assert_eq!(
        AnnotationScene::build_consolidated_review_groups(&canvas.scene.annotations).len(),
        1
    );

    // 6. Also verify Shift+click (ToggleSelectCard) on another standalone StatusStamp joins the group
    let id5 = canvas.add_status_stamp(Pos2::new(520.0, 260.0), StatusStampKind::Warning);
    assert!(canvas.attach_comment_box(id5));
    assert_eq!(canvas.scene.annotations[4].group_id, None);
    assert!(margin.apply_action(ReviewMarginAction::SelectCard(id1), &mut canvas));
    assert!(margin.apply_action(ReviewMarginAction::ToggleSelectCard(id5), &mut canvas));
    assert_eq!(canvas.scene.annotations[4].group_id, Some(id1));
    assert_eq!(canvas.scene.group_members(id1), vec![id1, id2, id3, id4, id5]);

    // 7. Verify Undo/Redo of Shift+click grouping of id5
    assert!(canvas.undo());
    assert_eq!(canvas.scene.annotations.iter().find(|a| a.id == id5).unwrap().group_id, None);
    assert!(canvas.redo());
    assert_eq!(canvas.scene.annotations.iter().find(|a| a.id == id5).unwrap().group_id, Some(id1));

    // 8. Negative oracle: Redaction masks cannot be Shift-added into any group
    let red_id = canvas.add_redaction_with_mode(
        Pos2::new(600.0, 400.0),
        Pos2::new(720.0, 500.0),
        RedactionMode::Blackout,
        12,
    );
    assert!(margin.apply_action(ReviewMarginAction::SelectCard(id1), &mut canvas));
    assert!(!margin.apply_action(ReviewMarginAction::ShiftAddToGroup(red_id), &mut canvas));
    assert!(!margin.apply_action(ReviewMarginAction::ToggleSelectCard(red_id), &mut canvas));
    assert_eq!(canvas.scene.annotations.iter().find(|a| a.id == red_id).unwrap().group_id, None);

    // 9. Render the review margin panel and verify all 5 grouped components map to 1 consolidated card rect
    let screen_rect = Rect::from_min_size(Pos2::ZERO, egui::Vec2::new(1280.0, 720.0));
    let _ =
        ctx.run_ui(egui::RawInput { screen_rect: Some(screen_rect), ..Default::default() }, |ui| {
            let _ = render_review_margin_panel(ui, &palette, &mut canvas, &mut topbar, &mut margin);
        });
    assert_eq!(margin.layout.consolidated_card_rects.len(), 1);
    for member_id in [id1, id2, id3, id4, id5] {
        assert_eq!(
            margin.layout.card_screen_rects.get(&member_id),
            margin.layout.consolidated_card_rects.get(&id1),
            "All Shift-added group members must tether to the shared consolidated card rect"
        );
    }

    // 10. Verify Prompt Bundle, Markdown Manifest, and Smart PNG round-trip
    let review_items: Vec<_> = canvas
        .scene
        .annotations
        .iter()
        .filter(|a| is_review_margin_annotation(a))
        .cloned()
        .collect();
    let bundle = format_prompt_bundle_markdown_with_overview(
        "Shift-add group verification",
        &review_items,
        &canvas.voice_memos,
    );
    assert!(bundle.contains("(Grouped): Shared group note from anchor"));

    let manifest = build_structured_markdown_manifest(&canvas, &ManifestExportConfig::default());
    assert!(manifest.markdown.contains("(Grouped): Shared group note from anchor"));

    let meta = SmartPngMetadata::from_canvas(&canvas, "shift-grouped.png", false)
        .expect("from_canvas should succeed");
    let png_bytes =
        serialize_smart_png(&canvas.raster.image_data, &meta, &manifest.markdown, false)
            .expect("serialize_smart_png should succeed");
    let parsed = parse_smart_png(&png_bytes).expect("parse_smart_png should succeed");
    let mut restored_canvas = CanvasState::new(egui::Vec2::new(800.0, 600.0));
    let _ = parsed.metadata.apply_to_canvas(&mut restored_canvas);
    let restored_review: Vec<_> = restored_canvas
        .scene
        .annotations
        .iter()
        .filter(|a| is_review_margin_annotation(a))
        .cloned()
        .collect();
    let restored_groups = AnnotationScene::build_consolidated_review_groups(&restored_review);
    assert_eq!(restored_groups.len(), 1);
    assert_eq!(restored_groups[0].members.len(), 5);
    assert_eq!(restored_groups[0].comment, "Shared group note from anchor");
}

#[test]
fn feat004_drag_group_card_drop_merges_comment_cards_and_highlights_target() {
    use crate::topbar::TopBarState;

    let ctx = egui::Context::default();
    let palette = SoulSnipPalette::default();
    let mut canvas = CanvasState::new(egui::Vec2::new(800.0, 600.0));
    canvas.ensure_document_resolution_image();
    let initial_ptr = canvas.raster.bitmap_pixel_ptr();
    let mut margin = ReviewMarginState::default();
    let mut topbar = TopBarState::default();

    let id1 = canvas.add_rectangle(Pos2::new(30.0, 40.0), Pos2::new(140.0, 110.0));
    let id2 = canvas.add_arrow(Pos2::new(180.0, 70.0), Pos2::new(300.0, 150.0));
    let id3 = canvas.add_point_of_interest(Pos2::new(380.0, 210.0));
    assert!(canvas.attach_comment_box(id2));
    assert!(canvas.attach_comment_box(id3));
    let red_id = canvas.add_redaction_with_mode(
        Pos2::new(440.0, 90.0),
        Pos2::new(540.0, 170.0),
        RedactionMode::Pixelate,
        12,
    );

    canvas.update_annotation_comment(id1, "Card 1 header spacing");
    canvas.update_annotation_comment(id2, "Card 2 arrow alignment");
    canvas.update_annotation_comment(id3, "Card 3 POI icon");

    // Collapse cards so their headers are compact and non-editor drag regions are easy to hit
    margin.collapse_all(&canvas.scene.annotations);

    let screen_rect = Rect::from_min_size(Pos2::ZERO, egui::Vec2::new(1280.0, 720.0));

    // Frame 1: Render margin panel to populate consolidated_card_rects and component_pill_rects
    let _ =
        ctx.run_ui(egui::RawInput { screen_rect: Some(screen_rect), ..Default::default() }, |ui| {
            let _ = render_review_margin_panel(ui, &palette, &mut canvas, &mut topbar, &mut margin);
        });
    assert_eq!(margin.layout.consolidated_card_rects.len(), 3);
    let card1_rect = margin.layout.consolidated_card_rects[&id1];
    let card2_rect = margin.layout.consolidated_card_rects[&id2];
    let card1_drag_pt = Pos2::new(card1_rect.min.x + 28.0, card1_rect.min.y + 14.0);
    let card2_drop_pt = card2_rect.center();

    // Negative oracle: Redaction masks cannot start a card drag, and pointer move <= 5.0px does not activate drag
    assert!(!margin.begin_card_drag(red_id, card1_drag_pt, &canvas));
    assert!(margin.begin_card_drag(id2, card2_drop_pt, &canvas));
    assert!(!margin.update_drag(card2_drop_pt + egui::Vec2::new(3.0, 4.0), &canvas));
    assert!(!margin.is_dragging());
    assert_eq!(
        margin.finish_drag(Some(card2_drop_pt + egui::Vec2::new(3.0, 4.0)), &canvas),
        None,
        "Pointer move within <= CARD_DRAG_THRESHOLD_PX (5.0px) must not trigger a card merge"
    );

    // Frame 2: Press on Card 2 header and drag onto Card 1 through the egui review margin panel
    let _ = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(screen_rect),
            events: vec![
                egui::Event::PointerMoved(card2_drop_pt),
                egui::Event::PointerButton {
                    pos: card2_drop_pt,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            ..Default::default()
        },
        |ui| {
            let _ = render_review_margin_panel(ui, &palette, &mut canvas, &mut topbar, &mut margin);
        },
    );
    assert!(margin.active_drag.is_some());
    assert!(!margin.is_dragging());

    // Frame 3: Move pointer to Card 1 -> drag activates, highlights Card 1 as drop target, and shows indicator text
    let _ = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(screen_rect),
            events: vec![egui::Event::PointerMoved(card1_drag_pt)],
            ..Default::default()
        },
        |ui| {
            let _ = render_review_margin_panel(ui, &palette, &mut canvas, &mut topbar, &mut margin);
        },
    );
    assert!(margin.is_dragging());
    assert_eq!(margin.last_drop_target_card_id, Some(id1));
    assert_eq!(margin.last_drag_indicator_text.as_deref(), Some("Drop to group #2 with #1"));

    // Frame 4: Release pointer over Card 1 -> merges Card 2 into Card 1
    let _ = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(screen_rect),
            events: vec![egui::Event::PointerButton {
                pos: card1_drag_pt,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        },
        |ui| {
            let _ = render_review_margin_panel(ui, &palette, &mut canvas, &mut topbar, &mut margin);
        },
    );
    assert!(margin.active_drag.is_none());
    assert_eq!(canvas.scene.group_members(id1), vec![id1, id2]);
    assert_eq!(
        canvas.scene.annotations[0].comment,
        "Card 1 header spacing\nCard 2 arrow alignment"
    );
    assert!(margin.is_card_expanded(id1));
    assert_eq!(canvas.raster.bitmap_pixel_ptr(), initial_ptr);

    // Undo reverts the drag-merge atomically
    assert!(canvas.undo());
    assert_eq!(canvas.scene.annotations[0].group_id, None);
    assert_eq!(canvas.scene.annotations[1].group_id, None);
    assert!(canvas.redo());
    assert_eq!(canvas.scene.group_members(id1), vec![id1, id2]);
}

#[test]
fn feat004_drag_group_component_pill_drag_out_ungroups_to_standalone_card_and_persists() {
    use crate::manifest::{ManifestExportConfig, build_structured_markdown_manifest};
    use crate::smart_png::{SmartPngMetadata, parse_smart_png, serialize_smart_png};
    use crate::topbar::TopBarState;

    let ctx = egui::Context::default();
    let palette = SoulSnipPalette::default();
    let mut canvas = CanvasState::new(egui::Vec2::new(800.0, 600.0));
    canvas.ensure_document_resolution_image();
    let initial_ptr = canvas.raster.bitmap_pixel_ptr();
    let mut margin = ReviewMarginState::default();
    let mut topbar = TopBarState::default();

    let id1 = canvas.add_rectangle(Pos2::new(30.0, 40.0), Pos2::new(140.0, 110.0));
    let id2 = canvas.add_arrow(Pos2::new(180.0, 70.0), Pos2::new(300.0, 150.0));
    let id3 = canvas.add_point_of_interest(Pos2::new(380.0, 210.0));
    assert!(canvas.attach_comment_box(id2));
    assert!(canvas.attach_comment_box(id3));
    let id4 = canvas.add_step_sequence(Pos2::new(460.0, 250.0));
    assert!(canvas.attach_comment_box(id4));

    canvas.update_annotation_comment(id1, "Shared group note");
    canvas.update_annotation_comment(id4, "Step 1 target card note");

    // Group [id1, id2, id3] into one consolidated card, leaving id4 as a second card
    assert_eq!(canvas.group_annotations(&[id1, id2, id3]), Some(id1));

    let screen_rect = Rect::from_min_size(Pos2::ZERO, egui::Vec2::new(1280.0, 720.0));

    // Frame 1: Render margin to populate component_pill_rects and consolidated_card_rects
    let _ =
        ctx.run_ui(egui::RawInput { screen_rect: Some(screen_rect), ..Default::default() }, |ui| {
            let _ = render_review_margin_panel(ui, &palette, &mut canvas, &mut topbar, &mut margin);
        });
    assert_eq!(margin.layout.consolidated_card_rects.len(), 2);
    let pill2_center = margin.layout.component_pill_rects[&id2].center();
    let card1_rect = margin.layout.consolidated_card_rects[&id1];
    let card4_center = margin.layout.consolidated_card_rects[&id4].center();
    // Empty drop point outside all cards (to the left of the margin over the canvas)
    let empty_drop_pt = Pos2::new(400.0, 400.0);

    // Negative oracle: dragging pill #2 within its own source group card does NOT ungroup on release
    assert!(margin.begin_component_pill_drag(id2, id1, pill2_center, &canvas));
    let inside_same_card_pt = Pos2::new(card1_rect.center().x + 25.0, card1_rect.min.y + 12.0);
    assert!(margin.update_drag(inside_same_card_pt, &canvas));
    assert!(margin.is_dragging());
    assert!(!margin.active_drag.as_ref().unwrap().will_ungroup_to_standalone);
    assert_eq!(
        margin.finish_drag(Some(inside_same_card_pt), &canvas),
        None,
        "Dropping a component pill back inside its own group card must cancel without ungrouping"
    );
    assert_eq!(canvas.scene.group_members(id1), vec![id1, id2, id3]);

    // Frame 2: Press on component pill #2 in the grouped card
    let _ = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(screen_rect),
            events: vec![
                egui::Event::PointerMoved(pill2_center),
                egui::Event::PointerButton {
                    pos: pill2_center,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            ..Default::default()
        },
        |ui| {
            let _ = render_review_margin_panel(ui, &palette, &mut canvas, &mut topbar, &mut margin);
        },
    );
    assert!(margin.active_drag.is_some());

    // Frame 3: Drag pill #2 out into empty space -> indicator shows "Release to ungroup #2 into its own card"
    let _ = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(screen_rect),
            events: vec![egui::Event::PointerMoved(empty_drop_pt)],
            ..Default::default()
        },
        |ui| {
            let _ = render_review_margin_panel(ui, &palette, &mut canvas, &mut topbar, &mut margin);
        },
    );
    assert!(margin.is_dragging());
    assert_eq!(
        margin.last_drag_indicator_text.as_deref(),
        Some("Release to ungroup #2 into its own card")
    );

    // Frame 4: Release pill #2 in empty space -> #2 becomes its own standalone card, [id1, id3] stay grouped
    let _ = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(screen_rect),
            events: vec![egui::Event::PointerButton {
                pos: empty_drop_pt,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        },
        |ui| {
            let _ = render_review_margin_panel(ui, &palette, &mut canvas, &mut topbar, &mut margin);
        },
    );
    assert_eq!(
        canvas.scene.annotations.iter().find(|a| a.id == id2).unwrap().group_id,
        None,
        "Pill #2 dragged out to empty space must become a standalone comment card"
    );
    assert_eq!(
        canvas.scene.group_members(id1),
        vec![id1, id3],
        "Remaining members [id1, id3] must stay grouped"
    );
    assert_eq!(canvas.scene.selected_id, Some(id2));

    // Now drag component pill [P1] (id3) from [id1, id3] onto Card 4 ([S1], id4):
    // - id3 moves into id4's group ([id3, id4])
    // - id1 is left alone in its source group, so id1.group_id normalizes to None!
    let pill3_start = margin.layout.component_pill_rects[&id3].center();
    assert!(margin.begin_component_pill_drag(id3, id1, pill3_start, &canvas));
    assert!(margin.update_drag(card4_center, &canvas));
    assert_eq!(margin.last_drop_target_card_id, Some(id4));
    assert_eq!(margin.last_drag_indicator_text.as_deref(), Some("Drop to move [P1] to [S1]"));
    assert!(margin.complete_drag(Some(card4_center), &mut canvas));
    assert_eq!(canvas.scene.annotations.iter().find(|a| a.id == id1).unwrap().group_id, None);
    assert_eq!(canvas.scene.group_members(id4), vec![id3, id4]);

    // Verify Prompt Bundle, Structured Markdown Manifest, and Smart PNG persistence
    let review_items: Vec<_> = canvas
        .scene
        .annotations
        .iter()
        .filter(|a| is_review_margin_annotation(a))
        .cloned()
        .collect();
    let bundle = format_prompt_bundle_markdown_with_overview(
        "Drag-out ungroup verification",
        &review_items,
        &canvas.voice_memos,
    );
    assert!(bundle.contains("- **[#1] Rectangle**"));
    assert!(bundle.contains("- **[#2] Arrow**"));
    assert!(bundle.contains("(Grouped): Step 1 target card note"));

    let manifest = build_structured_markdown_manifest(&canvas, &ManifestExportConfig::default());
    assert!(manifest.markdown.contains("(Grouped): Step 1 target card note"));

    let meta = SmartPngMetadata::from_canvas(&canvas, "drag-ungrouped.png", false)
        .expect("from_canvas should succeed");
    let png_bytes =
        serialize_smart_png(&canvas.raster.image_data, &meta, &manifest.markdown, false)
            .expect("serialize_smart_png should succeed");
    let parsed = parse_smart_png(&png_bytes).expect("parse_smart_png should succeed");
    let mut restored = CanvasState::new(egui::Vec2::new(800.0, 600.0));
    let _ = parsed.metadata.apply_to_canvas(&mut restored);
    let restored_groups =
        AnnotationScene::build_consolidated_review_groups(&restored.scene.annotations);
    assert_eq!(restored_groups.len(), 3);
    assert!(!restored_groups[0].is_grouped()); // #1 standalone
    assert!(!restored_groups[1].is_grouped()); // #2 standalone
    assert!(restored_groups[2].is_grouped()); // [P1] + [S1] grouped
    assert_eq!(canvas.raster.bitmap_pixel_ptr(), initial_ptr);
}

#[test]
fn tweak006_group_card_header_layout_and_wrappable_component_chip_bar() {
    use crate::canvas::StatusStampKind;
    use crate::topbar::TopBarState;

    let ctx = egui::Context::default();
    let palette = SoulSnipPalette::default();
    let mut canvas = CanvasState::new(egui::Vec2::new(960.0, 720.0));
    canvas.ensure_document_resolution_image();
    let mut margin = ReviewMarginState::default();
    let mut topbar = TopBarState::default();

    // Create 7 components across tool types: 6 in Group 1 + 1 standalone card
    let id1 = canvas.add_rectangle(Pos2::new(20.0, 20.0), Pos2::new(120.0, 90.0));
    let id2 = canvas.add_arrow(Pos2::new(140.0, 40.0), Pos2::new(240.0, 100.0));
    let id3 = canvas.add_point_of_interest(Pos2::new(280.0, 120.0));
    let id4 = canvas.add_step_sequence(Pos2::new(340.0, 160.0));
    let id5 = canvas.add_text_callout(
        Pos2::new(400.0, 180.0),
        "Inspect grouped header",
        Some(Pos2::new(480.0, 220.0)),
    );
    let id6 = canvas.add_status_stamp(Pos2::new(540.0, 260.0), StatusStampKind::Checkmark);
    let id7_standalone = canvas.add_rectangle(Pos2::new(620.0, 300.0), Pos2::new(760.0, 420.0));

    assert_eq!(canvas.group_annotations(&[id1, id2, id3, id4, id5, id6]), Some(id1));
    canvas.update_annotation_comment(id1, "Group 1 shared commentary");
    canvas.update_annotation_comment(id7_standalone, "Standalone card commentary");

    // 1. Verify pre-Rust group header metadata in build_consolidated_review_groups
    let groups = AnnotationScene::build_consolidated_review_groups(&canvas.scene.annotations);
    assert_eq!(groups.len(), 2);
    assert!(groups[0].is_grouped());
    assert_eq!(groups[0].group_number, Some(1));
    assert_eq!(groups[0].header_badge_label, "[Group 1]");
    assert_eq!(groups[0].members.len(), 6);
    assert!(!groups[1].is_grouped());
    assert_eq!(groups[1].group_number, None);
    assert_eq!(groups[1].header_badge_label, "[#7]");

    // 2. Render review margin panel and verify Row 1 ([Group 1] header badge) vs Row 2 (wrappable chip bar)
    let screen_rect = Rect::from_min_size(Pos2::ZERO, egui::Vec2::new(1280.0, 800.0));
    let _ =
        ctx.run_ui(egui::RawInput { screen_rect: Some(screen_rect), ..Default::default() }, |ui| {
            let _ = render_review_margin_panel(ui, &palette, &mut canvas, &mut topbar, &mut margin);
        });

    let group_card_rect = margin.layout.consolidated_card_rects[&id1];
    let group_header_badge_rect = *margin
        .layout
        .group_header_badge_rects
        .get(&id1)
        .expect("Grouped card must render [Group 1] badge in Row 1");
    let chip_bar_rect = *margin
        .layout
        .component_chip_bar_rects
        .get(&id1)
        .expect("Grouped card must render wrappable component chip bar in Row 2");

    // Standalone card must NOT have a group header badge or second-row chip bar
    assert!(!margin.layout.group_header_badge_rects.contains_key(&id7_standalone));
    assert!(!margin.layout.component_chip_bar_rects.contains_key(&id7_standalone));
    assert!(margin.layout.component_pill_rects.contains_key(&id7_standalone));

    // Row 1 [Group 1] badge is strictly above Row 2 wrappable component chip bar
    assert!(
        group_header_badge_rect.max.y <= chip_bar_rect.min.y + 2.0,
        "Group header badge rect ({group_header_badge_rect:?}) must be on Row 1 above chip bar ({chip_bar_rect:?})"
    );
    assert!(group_card_rect.contains_rect(chip_bar_rect));

    // Verify all 6 grouped members have both a component pill rect and a per-chip remove rect inside the chip bar,
    // and that 6 chips wrap across multiple rows (max_y > min_y + 12.0) without overflowing chip_bar_rect!
    let mut min_chip_y = f32::INFINITY;
    let mut max_chip_y = f32::NEG_INFINITY;
    for member_id in [id1, id2, id3, id4, id5, id6] {
        let pill_rect = *margin
            .layout
            .component_pill_rects
            .get(&member_id)
            .expect("Each grouped member must have a component pill rect in the chip bar");
        let remove_rect = *margin
            .layout
            .component_chip_remove_rects
            .get(&member_id)
            .expect("Each grouped member must have a per-chip remove button rect");
        assert!(
            pill_rect.min.x >= group_card_rect.min.x - 1.0
                && remove_rect.max.x <= group_card_rect.max.x + 1.0,
            "Chip for {member_id} must stay within group card horizontal bounds"
        );
        assert!(
            (pill_rect.center().y - remove_rect.center().y).abs() < 4.0,
            "A chip's badge pill and its 'x' remove button must never split onto different rows"
        );
        min_chip_y = min_chip_y.min(pill_rect.min.y);
        max_chip_y = max_chip_y.max(pill_rect.min.y);
    }
    assert!(
        max_chip_y > min_chip_y + 12.0,
        "6 component chips in a grouped card must wrap onto multiple rows in the chip bar (min_y={min_chip_y}, max_y={max_chip_y})"
    );

    // 3. Click the per-chip 'x' remove button on id6 -> removes id6 from the group into a standalone card
    let remove6_center = margin.layout.component_chip_remove_rects[&id6].center();
    let _ = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(screen_rect),
            events: vec![
                egui::Event::PointerMoved(remove6_center),
                egui::Event::PointerButton {
                    pos: remove6_center,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos: remove6_center,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            ..Default::default()
        },
        |ui| {
            let _ = render_review_margin_panel(ui, &palette, &mut canvas, &mut topbar, &mut margin);
        },
    );
    assert_eq!(
        canvas.scene.annotations.iter().find(|a| a.id == id6).unwrap().group_id,
        None,
        "Clicking per-chip remove button must unlink that component from the group"
    );
    assert_eq!(canvas.scene.group_members(id1), vec![id1, id2, id3, id4, id5]);

    // Undo restores id6 back into the group; Redo unlinks it again
    assert!(canvas.undo());
    assert_eq!(canvas.scene.group_members(id1), vec![id1, id2, id3, id4, id5, id6]);
    assert!(canvas.redo());
    assert_eq!(canvas.scene.group_members(id1), vec![id1, id2, id3, id4, id5]);
}

#[test]
fn tweak006_name_input_full_width_and_live_editing_no_truncation() {
    use crate::topbar::TopBarState;

    let ctx = egui::Context::default();
    let palette = SoulSnipPalette::default();
    let mut canvas = CanvasState::new(egui::Vec2::new(800.0, 600.0));
    let mut margin = ReviewMarginState::default();
    let mut topbar = TopBarState::default();

    // Set a realistic 32-character window + timestamp autoname
    let long_autoname = "WindowsTerminal_2026-04-02_14-12";
    margin.export_base_name = long_autoname.to_owned();

    let screen_rect = Rect::from_min_size(Pos2::ZERO, egui::Vec2::new(1280.0, 720.0));
    let mut galley_width = 0.0_f32;
    let _ =
        ctx.run_ui(egui::RawInput { screen_rect: Some(screen_rect), ..Default::default() }, |ui| {
            let _ = render_review_margin_panel(ui, &palette, &mut canvas, &mut topbar, &mut margin);
            let font_id = egui::FontId::proportional(NAME_INPUT_FONT_SIZE);
            let galley = ui.painter().layout_no_wrap(
                long_autoname.to_owned(),
                font_id,
                palette.text_primary,
            );
            galley_width = galley.size().x;
        });

    let name_rect =
        margin.layout.last_name_input_rect.expect("Name: TextEdit rect must be recorded");
    let browse_rect = margin
        .layout
        .last_browse_folder_button_rect
        .expect("Browse folder button rect must be recorded");
    let panel_rect = margin.layout.last_panel_rect.expect("Panel rect must be recorded");

    // 1. Verify Name: input uses full available row width up to the browse button (no bogus MARGIN_2EM gap)
    assert!(
        name_rect.width() >= 210.0,
        "Name: input rect width ({}) must be >= 210.0pt at DEFAULT_REVIEW_MARGIN_WIDTH",
        name_rect.width()
    );
    assert!(
        name_rect.max.x <= browse_rect.min.x + 0.5,
        "Name: input rect ({name_rect:?}) must not overlap browse button ({browse_rect:?})"
    );
    assert!(
        panel_rect.max.x - browse_rect.max.x <= 18.0,
        "Browse button must sit flush near the right panel margin without a 24pt MARGIN_2EM gap"
    );
    assert!(
        galley_width + 10.0 <= name_rect.width(),
        "Full 32-char autoname galley ({galley_width:.1}pt) must fit inside Name: input ({:.1}pt) without truncation",
        name_rect.width()
    );

    // 2. Verify live mid-word typing of separator characters ('_', '.', ' ') does not get truncated while focused
    assert_eq!(sanitize_filename_input_while_editing("My_"), "My_");
    assert_eq!(sanitize_filename_input_while_editing("My "), "My_");
    assert_eq!(sanitize_filename_input_while_editing("app."), "app.");
    assert_eq!(sanitize_filename_input_while_editing("My_Capture:01"), "My_Capture_01");
    // And finalization via sanitize_filename_component trims any dangling trailing separator
    assert_eq!(sanitize_filename_component("My_"), "My");
}

#[test]
fn tweak007_card_headers_show_only_bracketed_component_id_badges_without_type_names_coordinates_or_pixels()
 {
    use crate::canvas::StatusStampKind;
    use crate::manifest::{ManifestExportConfig, build_structured_markdown_manifest};
    use crate::topbar::TopBarState;

    fn collect_shape_texts_in_rects(
        shape: &egui::epaint::Shape,
        rects: &[Rect],
        out: &mut Vec<String>,
    ) {
        match shape {
            egui::epaint::Shape::Text(text_shape)
                if rects.iter().any(|r| r.contains(text_shape.pos)) =>
            {
                let text = text_shape.galley.text().trim();
                if !text.is_empty() {
                    out.push(text.to_owned());
                }
            }
            egui::epaint::Shape::Vec(children) => {
                for child in children {
                    collect_shape_texts_in_rects(child, rects, out);
                }
            }
            _ => {}
        }
    }

    let ctx = egui::Context::default();
    let palette = SoulSnipPalette::default();
    let mut canvas = CanvasState::new(egui::Vec2::new(960.0, 720.0));
    canvas.ensure_document_resolution_image();
    let mut margin = ReviewMarginState::default();
    let mut topbar = TopBarState::default();

    // Create components across all reviewable tool types matching SoulSnip_2026-11-03_20-45
    let id_rect = canvas.add_rectangle(Pos2::new(64.0, 18.0), Pos2::new(313.0, 43.0));
    let id_arrow = canvas.add_arrow(Pos2::new(140.0, 40.0), Pos2::new(240.0, 100.0));
    let id_poi = canvas.add_point_of_interest(Pos2::new(280.0, 120.0));
    let _id_step = canvas.add_step_sequence(Pos2::new(340.0, 160.0));
    let id_stamp = canvas.add_status_stamp(Pos2::new(140.0, 260.0), StatusStampKind::Checkmark);
    let _id_callout = canvas.add_text_callout(
        Pos2::new(400.0, 180.0),
        "Callout note",
        Some(Pos2::new(480.0, 220.0)),
    );
    for id in [id_arrow, id_poi, _id_step, id_stamp, _id_callout] {
        assert!(canvas.attach_comment_box(id));
    }

    canvas.update_annotation_comment(id_rect, "Box 1 comment");
    canvas.update_annotation_comment(id_stamp, "Stamp 1 comment");

    // 1. format_component_chip_label uses bracketed initial IDs matching item.marker_tag
    let expected_tags = ["[#1]", "[#2]", "[P1]", "[S1]", "[B1]", "[T1]"];
    for (item, expected) in canvas.scene.annotations.iter().zip(expected_tags.iter()) {
        assert_eq!(format_component_chip_label(item), *expected);
        assert_eq!(format_component_chip_label(item), item.marker_tag());
    }

    // 2. Standalone ConsolidatedReviewCardGroup headers have bracketed badges and empty combined_title
    let standalone_groups =
        AnnotationScene::build_consolidated_review_groups(&canvas.scene.annotations);
    assert_eq!(standalone_groups.len(), 6);
    for (group, expected_badge) in standalone_groups.iter().zip(expected_tags.iter()) {
        assert_eq!(group.header_badge_label, *expected_badge);
        assert!(
            group.combined_title.is_empty(),
            "Standalone group combined_title must be empty, got: {:?}",
            group.combined_title
        );
    }

    // 3. Render standalone cards and verify zero redundant kind names, coordinates, or pixel dimensions in painted card text
    let screen_rect = Rect::from_min_size(Pos2::ZERO, egui::Vec2::new(1280.0, 900.0));
    let out_standalone =
        ctx.run_ui(egui::RawInput { screen_rect: Some(screen_rect), ..Default::default() }, |ui| {
            let _ = render_review_margin_panel(ui, &palette, &mut canvas, &mut topbar, &mut margin);
        });
    let card_rects: Vec<Rect> = margin.layout.consolidated_card_rects.values().copied().collect();
    assert_eq!(card_rects.len(), 6);
    let mut painted_texts_standalone = Vec::new();
    for cs in &out_standalone.shapes {
        collect_shape_texts_in_rects(&cs.shape, &card_rects, &mut painted_texts_standalone);
    }
    for badge in expected_tags {
        assert!(
            painted_texts_standalone.iter().any(|t| t == badge),
            "Standalone card header must paint bracketed badge {badge}, painted: {painted_texts_standalone:?}"
        );
    }
    let forbidden_tokens = [
        "Rectangle",
        "Arrow",
        "Point of Interest",
        "Step Sequence",
        "Status Stamp",
        "Checkmark",
        "Text Callout",
        "(64, 18)",
        "249x25",
        "px",
    ];
    for token in forbidden_tokens {
        assert!(
            !painted_texts_standalone.iter().any(|t| t.contains(token)),
            "Standalone card headers must omit redundant token {token:?}, painted: {painted_texts_standalone:?}"
        );
    }

    // 4. Group [#1], [#2], and [B1] into [Group 1] and verify grouped header + wrappable chip bar
    assert_eq!(canvas.group_annotations(&[id_rect, id_arrow, id_stamp]), Some(id_rect));
    let grouped = AnnotationScene::build_consolidated_review_groups(&canvas.scene.annotations);
    assert_eq!(grouped.len(), 4);
    assert!(grouped[0].is_grouped());
    assert_eq!(grouped[0].header_badge_label, "[Group 1]");
    assert!(grouped[0].combined_title.is_empty());

    let out_grouped =
        ctx.run_ui(egui::RawInput { screen_rect: Some(screen_rect), ..Default::default() }, |ui| {
            let _ = render_review_margin_panel(ui, &palette, &mut canvas, &mut topbar, &mut margin);
        });
    let grouped_card_rects: Vec<Rect> =
        margin.layout.consolidated_card_rects.values().copied().collect();
    let mut painted_texts_grouped = Vec::new();
    for cs in &out_grouped.shapes {
        collect_shape_texts_in_rects(&cs.shape, &grouped_card_rects, &mut painted_texts_grouped);
    }
    for badge in ["[Group 1]", "[#1]", "[#2]", "[B1]", "[P1]", "[S1]", "[T1]"] {
        assert!(
            painted_texts_grouped.iter().any(|t| t == badge),
            "Grouped review margin must paint bracketed badge {badge}, painted: {painted_texts_grouped:?}"
        );
    }
    for token in forbidden_tokens {
        assert!(
            !painted_texts_grouped.iter().any(|t| t.contains(token)),
            "Grouped card headers must omit redundant token {token:?}, painted: {painted_texts_grouped:?}"
        );
    }

    // 5. Verify click-to-select on Row 1 header spacer, hover tether highlighting, and pill drag-out
    canvas.scene.selected_id = None;
    canvas.scene.selected_ids.clear();
    let poi_card_rect = margin.layout.consolidated_card_rects[&id_poi];
    let poi_header_click_pos = Pos2::new(poi_card_rect.min.x + 60.0, poi_card_rect.min.y + 14.0);
    let _ = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(screen_rect),
            events: vec![
                egui::Event::PointerMoved(poi_header_click_pos),
                egui::Event::PointerButton {
                    pos: poi_header_click_pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos: poi_header_click_pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            ..Default::default()
        },
        |ui| {
            let _ = render_review_margin_panel(ui, &palette, &mut canvas, &mut topbar, &mut margin);
        },
    );
    assert_eq!(
        canvas.scene.selected_id,
        Some(id_poi),
        "Clicking the simplified Row 1 card header must select the card"
    );

    // Verify exported AI Markdown manifest retains pixel and normalized coordinates (Non-Goal boundary)
    let manifest = build_structured_markdown_manifest(&canvas, &ManifestExportConfig::default());
    assert!(manifest.markdown.contains("(64, 18) -> (313, 43) [249x25 px]"));
}

#[test]
fn regression_review_margin_long_autoname_does_not_overflow_panel_and_remains_bounded() {
    let ctx = egui::Context::default();
    let palette = SoulSnipPalette::default();
    let mut canvas = CanvasState::new(egui::Vec2::new(800.0, 600.0));
    let mut margin = ReviewMarginState::default();
    let mut topbar = TopBarState::default();

    let long_name = "Example_Application_Window_-_Workstation_2026-11-05_16-55";
    margin.export_base_name = long_name.to_owned();

    let screen_rect = Rect::from_min_size(Pos2::ZERO, egui::Vec2::new(1280.0, 720.0));
    let _ =
        ctx.run_ui(egui::RawInput { screen_rect: Some(screen_rect), ..Default::default() }, |ui| {
            let _ = render_review_margin_panel(ui, &palette, &mut canvas, &mut topbar, &mut margin);
        });

    let panel_rect = margin.layout.last_panel_rect.expect("Panel rect must be recorded");
    let name_rect = margin.layout.last_name_input_rect.expect("Name input rect must be recorded");

    assert!(
        panel_rect.width() <= DEFAULT_REVIEW_MARGIN_WIDTH + 1.0,
        "Panel width ({}) must not overflow default width ({}) with long autoname",
        panel_rect.width(),
        DEFAULT_REVIEW_MARGIN_WIDTH
    );

    assert!(
        name_rect.max.x <= panel_rect.max.x,
        "Name input rect max x ({}) must not exceed panel max x ({})",
        name_rect.max.x,
        panel_rect.max.x
    );
}

#[test]
fn cons007_prompt_variants_preserve_sections_and_attachment_lookup() {
    assert_eq!(
        format_prompt_bundle_markdown(&[]),
        format!(
            "# Soul Snip Visual Review\n\n{UNTRUSTED_SOURCE_WARNING}\n\nNo annotations recorded.\n"
        )
    );
    let mut canvas = CanvasState::new(vec2(100.0, 100.0));
    let first = canvas.add_rectangle(Pos2::new(5.0, 5.0), Pos2::new(30.0, 30.0));
    let second = canvas.add_arrow(Pos2::new(10.0, 10.0), Pos2::new(50.0, 50.0));
    canvas.update_annotation_comment(first, "<source>\nnext");
    canvas.group_annotations(&[first, second]);
    let basic = format_prompt_bundle_markdown(&canvas.scene.annotations);
    let overview =
        format_prompt_bundle_markdown_with_overview("Overview", &canvas.scene.annotations, &[]);
    assert_eq!(
        overview.split("## Regional Annotations\n\n").nth(1).unwrap(),
        basic.split(&format!("{UNTRUSTED_SOURCE_WARNING}\n\n")).nth(1).unwrap()
    );
    assert_eq!(overview.matches(UNTRUSTED_SOURCE_WARNING).count(), 1);
    assert!(overview.contains("(Grouped)"));
    assert!(overview.contains("&lt;source&gt; next"));
    let redaction = canvas.add_redaction(Pos2::new(60.0, 60.0), Pos2::new(80.0, 80.0));
    let tag = canvas.scene.annotations.iter().find(|a| a.id == redaction).unwrap().marker_tag();
    let memo =
        VoiceMemoClip::from_pcm16(1, "Memo", Some(redaction), 16_000, 1, vec![0; 160]).unwrap();
    let basic = format_prompt_bundle_markdown_with_memos(
        &canvas.scene.annotations,
        std::slice::from_ref(&memo),
    );
    let overview =
        format_prompt_bundle_markdown_with_overview("Overview", &canvas.scene.annotations, &[memo]);
    assert!(basic.ends_with(&format!("attached to [#{redaction}]\n")));
    assert!(overview.ends_with(&format!("attached to {tag}\n")));
}

#[test]
fn cons007_panel_variants_share_card_layout_and_closed_state_cleanup() {
    for audio_enabled in [false, true] {
        let ctx = egui::Context::default();
        let palette = SoulSnipPalette::default();
        let mut canvas = CanvasState::new(vec2(100.0, 100.0));
        let id = canvas.add_rectangle(Pos2::new(5.0, 5.0), Pos2::new(30.0, 30.0));
        let mut margin = ReviewMarginState::default();
        let mut topbar = TopBarState { review_margin_open: true, ..Default::default() };
        let mut config = SoulSnipConfig::default();
        let mut audio = VoiceMemoState::with_simulated_backend();
        for open in [true, false] {
            topbar.review_margin_open = open;
            let _ = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 800.0))),
                    ..Default::default()
                },
                |ui| {
                    let panel = if audio_enabled {
                        render_review_margin_panel_with_voice_memos_and_config(
                            ui,
                            &palette,
                            &mut canvas,
                            &mut topbar,
                            &mut margin,
                            &mut audio,
                            &mut config,
                        )
                    } else {
                        render_review_margin_panel_with_config(
                            ui,
                            &palette,
                            &mut canvas,
                            &mut topbar,
                            &mut margin,
                            &mut config,
                        )
                    };
                    assert_eq!(panel.is_some(), open);
                },
            );
            assert_eq!(margin.layout.card_screen_rects.contains_key(&id), open);
            assert_eq!(margin.layout.last_panel_rect.is_some(), open);
            if !open {
                assert!(margin.card_voice_memo_counts.is_empty());
            }
        }
    }
}
