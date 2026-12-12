#[test]
fn alpha_capture_menu_disables_native_actions_but_preserves_editor_import_and_export() {
    let mut entries = raw_menu_entries_for_with_config(
        TopBarMenu::File,
        &TopBarState::default(),
        &crate::config::SoulSnipConfig::default(),
    );
    apply_desktop_capability_to_menu(&mut entries, false);
    for command in [
        TopBarCommand::StartRegionSnip,
        TopBarCommand::CaptureSingleWindow,
        TopBarCommand::CaptureScrollingWindow,
        TopBarCommand::CaptureScrollbarAuto,
    ] {
        let entry = entries.iter().find(|entry| entry.command == command).unwrap();
        assert!(!entry.enabled);
        assert!(entry.shortcut.is_none());
        assert!(entry.tooltip.as_deref().unwrap().contains("OS screenshot tool"));
    }
    for command in [
        TopBarCommand::OpenDocument,
        TopBarCommand::NewBlankSketchpad,
        TopBarCommand::SaveDocument,
        TopBarCommand::ExportMarkdownManifest,
    ] {
        assert!(entries.iter().find(|entry| entry.command == command).unwrap().enabled);
    }
}

#[test]
fn ux025_grouped_menus_keyboard_and_active_shortcut_labels() {
    let ctx = egui::Context::default();
    let mut state = TopBarState { active_menu: Some(TopBarMenu::File), ..Default::default() };
    let config =
        crate::config::SoulSnipConfig { region_hotkey: "Ctrl+Alt+F8".into(), ..Default::default() };
    let file = menu_entries_for_with_config(TopBarMenu::File, &state, &config);
    assert_eq!(
        file.iter()
            .filter(|e| e.command == TopBarCommand::NewCapture
                || e.command == TopBarCommand::StartRegionSnip)
            .count(),
        0
    );
    assert!(file.iter().any(|e| e.command == TopBarCommand::CloseActiveTab));
    state.apply_command(TopBarCommand::OpenMenuGroup(MenuGroup::Capture));
    let capture = menu_entries_for_with_config(TopBarMenu::File, &state, &config);
    assert_eq!(
        capture
            .iter()
            .find(|e| e.command == TopBarCommand::StartRegionSnip)
            .unwrap()
            .shortcut
            .as_deref(),
        Some("Ctrl+Alt+F8")
    );
    assert_eq!(capture.len(), 5);
    assert!(state.consume_escape());
    assert_eq!(state.active_menu, Some(TopBarMenu::File));
    assert!(state.active_menu_group.is_none());
    let key = |key| egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    for event in [key(egui::Key::ArrowDown), key(egui::Key::Enter)] {
        let _ = ctx.run_ui(egui::RawInput { events: vec![event], ..Default::default() }, |_| {
            assert!(state.process_menu_keyboard(&ctx, &config));
        });
    }
    assert_eq!(state.active_menu_group, Some(MenuGroup::New));
    let edit = menu_entries_for(TopBarMenu::Edit, &TopBarState::default());
    assert!(edit.iter().any(
        |e| e.command == TopBarCommand::OpenSettings && e.shortcut.as_deref() == Some("Ctrl+,")
    ));
    let view = menu_entries_for(TopBarMenu::View, &TopBarState::default());
    assert!(
        !view
            .iter()
            .any(|e| matches!(e.command, TopBarCommand::NewTab | TopBarCommand::CloseActiveTab))
    );
    let daemon = config.to_hotkey_daemon_config();
    assert_eq!(
        evaluate_topbar_event_with_capture_config(
            &key(egui::Key::F9),
            egui::Modifiers::NONE,
            false,
            &daemon
        ),
        None
    );
    let configured = egui::Event::Key {
        key: egui::Key::F8,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::CTRL | egui::Modifiers::ALT,
    };
    assert_eq!(
        evaluate_topbar_event_with_capture_config(
            &configured,
            egui::Modifiers::NONE,
            false,
            &daemon
        ),
        Some(TopBarCommand::StartRegionSnip)
    );
    assert_eq!(
        evaluate_topbar_event_with_capture_config(
            &configured,
            egui::Modifiers::NONE,
            true,
            &daemon
        ),
        None
    );
}

use super::*;

#[test]
fn compute_zones_guarantees_non_overlapping_order() {
    let titlebar = Rect::from_min_size(Pos2::new(0.0, 0.0), vec2(1200.0, 38.0));
    let zones = compute_titlebar_zones(titlebar, 400.0, 100.0, 150.0);

    assert!(zones.left_cluster_rect.right() <= zones.center_title_rect.left());
    assert!(zones.center_title_rect.right() <= zones.right_controls_rect.left());
}

#[test]
fn anchor_dropdown_rect_stays_within_viewport() {
    let trigger = Rect::from_min_size(Pos2::new(950.0, 5.0), vec2(40.0, 28.0));
    let viewport = Rect::from_min_size(Pos2::new(0.0, 0.0), vec2(1000.0, 700.0));
    let dropdown = anchor_dropdown_rect(trigger, vec2(180.0, 200.0), viewport);

    assert!(dropdown.max.x <= viewport.max.x);
    assert!(dropdown.max.y <= viewport.max.y);
}

#[test]
fn ux024_select_cut_shortcuts_reject_typing_and_modified_tool_keys() {
    for (key, tool, label) in [
        (egui::Key::Space, CanvasTool::Select, "Select (Space)"),
        (egui::Key::V, CanvasTool::CutVertical, "Vertical (V)"),
        (egui::Key::H, CanvasTool::CutHorizontal, "Horizontal (H)"),
    ] {
        assert_eq!(
            evaluate_topbar_shortcut(key, egui::Modifiers::NONE, false),
            Some(TopBarCommand::SelectTool(tool))
        );
        assert_eq!(subtool_compact_label(tool), label);
        assert_eq!(evaluate_topbar_shortcut(key, egui::Modifiers::NONE, true), None);
        for modifiers in [
            egui::Modifiers::SHIFT,
            egui::Modifiers::ALT,
            egui::Modifiers::CTRL,
            egui::Modifiers::MAC_CMD,
        ] {
            assert!(!matches!(
                evaluate_topbar_shortcut(key, modifiers, false),
                Some(TopBarCommand::SelectTool(_))
            ));
        }
    }
    assert_eq!(subtool_compact_label(CanvasTool::Pan), "Pan");
    assert_eq!(
        evaluate_topbar_shortcut(egui::Key::V, egui::Modifiers::CTRL, false),
        Some(TopBarCommand::PasteImage)
    );
    let entries = tool_submenu_entries_for(ToolSubmenu::Cut);
    assert_eq!(entries[1].shortcut.as_deref(), Some("V"));
    assert_eq!(entries[2].shortcut.as_deref(), Some("H"));
}

#[test]
fn two_tier_shortcuts_differentiate_bare_and_ctrl_chords() {
    let none_typing = evaluate_topbar_shortcut(egui::Key::V, egui::Modifiers::default(), true);
    assert_eq!(none_typing, None);

    let bare_v = evaluate_topbar_shortcut(egui::Key::V, egui::Modifiers::default(), false);
    assert_eq!(bare_v, Some(TopBarCommand::SelectTool(CanvasTool::CutVertical)));

    let ctrl_v = evaluate_topbar_shortcut(egui::Key::V, egui::Modifiers::CTRL, false);
    assert_ne!(ctrl_v, Some(TopBarCommand::SelectTool(CanvasTool::Select)));

    let bare_c = evaluate_topbar_shortcut(egui::Key::C, egui::Modifiers::default(), false);
    assert_eq!(bare_c, Some(TopBarCommand::SelectTool(CanvasTool::Crop)));

    let ctrl_c = evaluate_topbar_shortcut(egui::Key::C, egui::Modifiers::CTRL, false);
    assert_ne!(ctrl_c, Some(TopBarCommand::SelectTool(CanvasTool::Crop)));
}

#[test]
fn state_command_application_and_escape_consumption() {
    let mut state = TopBarState { active_menu: Some(TopBarMenu::File), ..Default::default() };
    assert!(state.consume_escape());
    assert_eq!(state.active_menu, None);

    state.apply_command(TopBarCommand::ZoomIn);
    assert_eq!(state.zoom_percent, 125);
}

#[test]
fn contextual_file_menu_entries_and_blank_sketchpad_shortcut_work() {
    let mut state = TopBarState::default();
    let file_entries = menu_entries_for(TopBarMenu::File, &state);
    state.active_menu_group = Some(MenuGroup::New);
    let new_entries = menu_entries_for(TopBarMenu::File, &state);
    assert!(new_entries.iter().any(|e| e.command == TopBarCommand::NewBlankSketchpad
        && e.label == "New Blank Sketchpad"
        && is_concise_menu_label(&e.label)
        && e.shortcut.as_deref() == Some("Ctrl+Shift+N")));
    assert!(!file_entries.iter().any(|e| e.command == TopBarCommand::NewCapture));
    state.active_menu_group = None;
    assert!(file_entries.iter().any(
        |e| e.command == TopBarCommand::OpenDocument && e.shortcut.as_deref() == Some("Ctrl+O")
    ));
    assert!(file_entries.iter().any(|e| e.command == TopBarCommand::SaveDocument
        && e.label == "Save Smart PNG"
        && e.shortcut.as_deref() == Some("Ctrl+S")));

    let mut shift_ctrl = egui::Modifiers::CTRL;
    shift_ctrl.shift = true;
    assert_eq!(
        evaluate_topbar_shortcut(egui::Key::N, shift_ctrl, false),
        Some(TopBarCommand::NewBlankSketchpad)
    );
    assert_eq!(
        evaluate_topbar_shortcut(egui::Key::N, egui::Modifiers::CTRL, false),
        Some(TopBarCommand::NewCapture)
    );

    state.apply_command(TopBarCommand::NewBlankSketchpad);
    assert!(state.is_blank_sketchpad);
    assert!(!state.has_saved_path);
    let sketchpad_entries = menu_entries_for(TopBarMenu::File, &state);
    assert!(sketchpad_entries.iter().any(|e| e.command == TopBarCommand::SaveDocument
        && e.label == "Save Sketchpad"
        && is_concise_menu_label(&e.label)));

    state.apply_command(TopBarCommand::SaveDocument);
    assert!(!state.has_saved_path, "A command alone must not report a successful save");
    state.has_saved_path = true; // A successful disk write is synchronized by the application.
    assert!(state.has_saved_path);
    let saved_entries = menu_entries_for(TopBarMenu::File, &state);
    assert!(
        saved_entries
            .iter()
            .any(|e| e.command == TopBarCommand::SaveDocument && e.label == "Save Smart PNG")
    );
}

#[test]
fn cut_and_shape_tool_submenus_expose_expected_entries_and_commands() {
    let note_entries = tool_submenu_entries_for(ToolSubmenu::Note);
    assert_eq!(note_entries.len(), 2);
    assert_eq!(note_entries[0].label, "Rectangle");
    assert_eq!(note_entries[0].shortcut.as_deref(), Some("R"));
    assert_eq!(note_entries[0].command, TopBarCommand::SelectTool(CanvasTool::Rectangle));
    assert_eq!(note_entries[1].label, "Ellipse");
    assert_eq!(note_entries[1].shortcut.as_deref(), Some("E"));
    assert_eq!(note_entries[1].command, TopBarCommand::SelectTool(CanvasTool::Ellipse));

    let point_entries = tool_submenu_entries_for(ToolSubmenu::Point);
    assert_eq!(point_entries.len(), 3);
    assert_eq!(point_entries[0].label, "Point");
    assert_eq!(point_entries[0].shortcut.as_deref(), Some("P"));
    assert_eq!(point_entries[0].command, TopBarCommand::SelectTool(CanvasTool::PointOfInterest));
    assert_eq!(point_entries[1].label, "Line");
    assert_eq!(point_entries[1].shortcut.as_deref(), Some("L"));
    assert_eq!(point_entries[1].command, TopBarCommand::SelectTool(CanvasTool::Line));
    assert_eq!(point_entries[2].label, "Arrow");
    assert_eq!(point_entries[2].shortcut.as_deref(), Some("A"));
    assert_eq!(point_entries[2].command, TopBarCommand::SelectTool(CanvasTool::Arrow));

    let cut_entries = tool_submenu_entries_for(ToolSubmenu::Cut);
    assert_eq!(cut_entries.len(), 3);
    assert_eq!(cut_entries[0].label, "Crop");
    assert_eq!(cut_entries[0].shortcut.as_deref(), Some("C"));
    assert_eq!(cut_entries[0].command, TopBarCommand::SelectTool(CanvasTool::Crop));
    assert_eq!(cut_entries[1].label, "Cut Vertical");
    assert_eq!(cut_entries[1].command, TopBarCommand::SelectTool(CanvasTool::CutVertical));
    assert_eq!(cut_entries[2].label, "Cut Horizontal");
    assert_eq!(cut_entries[2].command, TopBarCommand::SelectTool(CanvasTool::CutHorizontal));
}

#[test]
fn selecting_subtool_updates_group_button_and_closes_submenu() {
    let mut state = TopBarState::default();
    assert_eq!(format_tool_submenu_button_label(ToolSubmenu::Note, &state), "Note: Rect (R) ▾");
    assert_eq!(format_tool_submenu_button_label(ToolSubmenu::Point, &state), "Point: Point (P) ▾");
    assert_eq!(format_tool_submenu_button_label(ToolSubmenu::Cut, &state), "Cut: Crop (C) ▾");

    // Open Note submenu, select Ellipse -> sets active_tool, updates Note button label, closes submenu
    state.active_submenu = Some(ToolSubmenu::Note);
    state.open_dropdown_rect =
        Some(Rect::from_min_size(Pos2::new(100.0, 40.0), vec2(185.0, 104.0)));
    let note_entries = tool_submenu_entries_for(ToolSubmenu::Note);
    state.apply_command(note_entries[1].command.clone());

    assert_eq!(state.active_tool, CanvasTool::Ellipse);
    assert_eq!(state.active_note_tool, CanvasTool::Ellipse);
    assert_eq!(state.active_submenu, None);
    assert_eq!(state.open_dropdown_rect, None);
    assert_eq!(format_tool_submenu_button_label(ToolSubmenu::Note, &state), "Note: Ellipse (E) ▾");

    // Open Point submenu, select Arrow -> sets active_tool, updates Point button label, closes submenu
    state.active_submenu = Some(ToolSubmenu::Point);
    state.open_dropdown_rect = Some(Rect::from_min_size(Pos2::new(220.0, 40.0), vec2(185.0, 96.0)));
    let point_entries = tool_submenu_entries_for(ToolSubmenu::Point);
    state.apply_command(point_entries[2].command.clone());

    assert_eq!(state.active_tool, CanvasTool::Arrow);
    assert_eq!(state.active_point_tool, CanvasTool::Arrow);
    assert_eq!(state.active_submenu, None);
    assert_eq!(state.open_dropdown_rect, None);
    assert_eq!(format_tool_submenu_button_label(ToolSubmenu::Point, &state), "Point: Arrow (A) ▾");

    // Open Cut submenu, select CutVertical -> sets active_tool, updates Cut button label, closes submenu
    state.active_submenu = Some(ToolSubmenu::Cut);
    state.open_dropdown_rect = Some(Rect::from_min_size(Pos2::new(400.0, 40.0), vec2(185.0, 80.0)));
    let cut_entries = tool_submenu_entries_for(ToolSubmenu::Cut);
    state.apply_command(cut_entries[1].command.clone());

    assert_eq!(state.active_tool, CanvasTool::CutVertical);
    assert_eq!(state.active_cut_tool, CanvasTool::CutVertical);
    assert_eq!(state.active_submenu, None);
    assert_eq!(state.open_dropdown_rect, None);
    assert_eq!(format_tool_submenu_button_label(ToolSubmenu::Cut, &state), "Cut: Vertical (V) ▾");
    // Note and Point buttons still remember Ellipse and Arrow while CutVertical is the active tool
    assert_eq!(format_tool_submenu_button_label(ToolSubmenu::Note, &state), "Note: Ellipse (E) ▾");
    assert_eq!(format_tool_submenu_button_label(ToolSubmenu::Point, &state), "Point: Arrow (A) ▾");

    // Escape also consumes and closes an open tool submenu
    state.active_submenu = Some(ToolSubmenu::Cut);
    assert!(state.consume_escape());
    assert_eq!(state.active_submenu, None);
}

#[test]
fn direct_hotkeys_update_parent_group_button_state() {
    let mut state = TopBarState::default();
    let mods = egui::Modifiers::NONE;

    for (key, expected_tool, expected_submenu, expected_label) in [
        (egui::Key::R, CanvasTool::Rectangle, ToolSubmenu::Note, "Note: Rect (R) ▾"),
        (egui::Key::E, CanvasTool::Ellipse, ToolSubmenu::Note, "Note: Ellipse (E) ▾"),
        (egui::Key::P, CanvasTool::PointOfInterest, ToolSubmenu::Point, "Point: Point (P) ▾"),
        (egui::Key::L, CanvasTool::Line, ToolSubmenu::Point, "Point: Line (L) ▾"),
        (egui::Key::A, CanvasTool::Arrow, ToolSubmenu::Point, "Point: Arrow (A) ▾"),
        (egui::Key::C, CanvasTool::Crop, ToolSubmenu::Cut, "Cut: Crop (C) ▾"),
    ] {
        let cmd = evaluate_topbar_shortcut(key, mods, false)
            .expect("Bare shortcut key must dispatch SelectTool command");
        assert_eq!(cmd, TopBarCommand::SelectTool(expected_tool));
        state.apply_command(cmd);
        assert_eq!(state.active_tool, expected_tool);
        assert_eq!(tool_submenu_group_for(state.active_tool), Some(expected_submenu));
        assert_eq!(format_tool_submenu_button_label(expected_submenu, &state), expected_label);
    }
}

#[test]
fn topbar_tool_shortcut_labels_are_disambiguated_and_fit_to_window_f_is_wired() {
    // 1. Verify subtool_compact_label disambiguation
    let expected_labels = [
        (CanvasTool::Select, "Select (Space)"),
        (CanvasTool::Rectangle, "Rect (R)"),
        (CanvasTool::Ellipse, "Ellipse (E)"),
        (CanvasTool::Line, "Line (L)"),
        (CanvasTool::Arrow, "Arrow (A)"),
        (CanvasTool::PointOfInterest, "Point (P)"),
        (CanvasTool::StepSequence, "Step (S)"),
        (CanvasTool::TextCallout, "Text (T)"),
        (CanvasTool::Redaction, "Redact (X)"),
        (CanvasTool::Crop, "Crop (C)"),
        (CanvasTool::CutVertical, "Vertical (V)"),
        (CanvasTool::CutHorizontal, "Horizontal (H)"),
        (CanvasTool::Pan, "Pan"),
    ];
    for (tool, expected) in expected_labels {
        let label = subtool_compact_label(tool);
        assert_eq!(label, expected);
        assert!(
            !label.contains('[') && !label.contains(']'),
            "Tool label '{label}' must not mix square badge brackets"
        );
    }

    // Cut submenu buttons distinguish their shortcut tags from the dropdown chevron.
    let mut state = TopBarState::default();
    state.set_active_tool(CanvasTool::CutVertical);
    assert_eq!(format_tool_submenu_button_label(ToolSubmenu::Cut, &state), "Cut: Vertical (V) ▾");
    state.set_active_tool(CanvasTool::CutHorizontal);
    assert_eq!(format_tool_submenu_button_label(ToolSubmenu::Cut, &state), "Cut: Horizontal (H) ▾");

    // 2. Verify 1:1 shortcut truth & injectivity
    let none = egui::Modifiers::NONE;
    let shift = egui::Modifiers::SHIFT;
    let ctrl = egui::Modifiers::CTRL;
    let alt = egui::Modifiers::ALT;

    assert_eq!(
        evaluate_topbar_shortcut(egui::Key::B, none, false),
        None,
        "StatusStamp shortcut B must be removed"
    );
    assert_eq!(
        evaluate_topbar_shortcut(egui::Key::X, none, false),
        Some(TopBarCommand::SelectTool(CanvasTool::Redaction))
    );
    assert_eq!(
        evaluate_topbar_shortcut(egui::Key::R, shift, false),
        Some(TopBarCommand::SelectTool(CanvasTool::Redaction))
    );
    assert_eq!(
        evaluate_topbar_shortcut(egui::Key::R, none, false),
        Some(TopBarCommand::SelectTool(CanvasTool::Rectangle))
    );
    assert_eq!(
        evaluate_topbar_shortcut(egui::Key::Space, none, false),
        Some(TopBarCommand::SelectTool(CanvasTool::Select))
    );
    assert_eq!(
        evaluate_topbar_shortcut(egui::Key::C, none, false),
        Some(TopBarCommand::SelectTool(CanvasTool::Crop))
    );
    assert_eq!(
        evaluate_topbar_shortcut(egui::Key::F, none, false),
        Some(TopBarCommand::FitToWindow)
    );
    assert_eq!(evaluate_topbar_shortcut(egui::Key::F, shift, false), None);
    assert_eq!(evaluate_topbar_shortcut(egui::Key::F, none, true), None);
    assert_eq!(
        evaluate_topbar_shortcut(egui::Key::F9, alt, false),
        Some(TopBarCommand::CaptureSingleWindow)
    );
    assert_eq!(evaluate_topbar_shortcut(egui::Key::F4, alt, false), Some(TopBarCommand::ExitApp));
    assert_eq!(
        evaluate_topbar_shortcut(egui::Key::R, ctrl, false),
        Some(TopBarCommand::ToggleVoiceRecording)
    );

    // Verify View -> Fit To Window advertises "F" and dispatches FitToWindow
    let view_entries = menu_entries_for(TopBarMenu::View, &state);
    assert!(view_entries.iter().any(|e| {
        e.command == TopBarCommand::FitToWindow
            && e.label == "Fit To Window"
            && e.shortcut.as_deref() == Some("F")
    }));

    // 3. Verify zero horizontal collision in the topbar left cluster even with widest subtools
    let ctx = egui::Context::default();
    let palette = SoulSnipPalette::default();
    let titlebar_rect = Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 38.0));
    state.set_active_tool(CanvasTool::Ellipse);
    state.set_active_tool(CanvasTool::PointOfInterest);
    state.set_active_tool(CanvasTool::CutHorizontal);

    let raw = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 800.0))),
        ..Default::default()
    };
    let output = ctx.run_ui(raw, |ui| {
        render_integrated_topbar(ui, titlebar_rect, &palette, &mut state, "Test.png", false);
    });

    let cut_rect = state.cut_button_rect.expect("Cut submenu button rect must be recorded");
    assert!(
        cut_rect.max.x <= 800.0,
        "Cut button rect max.x ({:.1}) must stay within 800px left cluster",
        cut_rect.max.x
    );

    assert!(!output.shapes.iter().any(|entry| matches!(
        &entry.shape, egui::Shape::Text(text) if text.galley.text() == "PL"
    )));
    // The left cluster has four menus and eight tools.
    // must be strictly ordered left-to-right with zero horizontal overlap.
    assert!(state.interactive_rects.len() >= 12);
    for pair in state.interactive_rects[..12].windows(2) {
        assert!(
            pair[0].max.x <= pair[1].min.x + 0.5,
            "Horizontal overlap in topbar left cluster: {:?} vs {:?}",
            pair[0],
            pair[1]
        );
    }
}

#[test]
fn headless_topbar_renders_compact_cut_and_shape_submenus_with_pointer_gating() {
    let ctx = egui::Context::default();
    let palette = SoulSnipPalette::default();
    let mut state = TopBarState::default();
    let titlebar_rect = Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 38.0));

    // 1. Render initial frame -> records note_button_rect, point_button_rect, and cut_button_rect without horizontal overflow
    let raw_1 = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 800.0))),
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_1, |ui| {
        render_integrated_topbar(ui, titlebar_rect, &palette, &mut state, "Test.png", false);
    });

    let note_rect = state.note_button_rect.expect("Topbar must render unified Note group button");
    let point_rect =
        state.point_button_rect.expect("Topbar must render unified Point group button");
    let cut_rect = state.cut_button_rect.expect("Topbar must render unified Cut group button");
    assert!(note_rect.max.x < point_rect.min.x);
    assert!(point_rect.max.x < cut_rect.min.x);
    assert!(cut_rect.max.x <= 800.0);
    assert!(state.open_dropdown_rect.is_none());

    // 2. Open Note submenu -> registers open_dropdown_rect and interactive_rects
    state.active_submenu = Some(ToolSubmenu::Note);
    let raw_2 = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 800.0))),
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_2, |ui| {
        render_integrated_topbar(ui, titlebar_rect, &palette, &mut state, "Test.png", false);
    });
    let note_dropdown =
        state.open_dropdown_rect.expect("Opening Note submenu must populate open_dropdown_rect");
    assert!(is_point_in_interactive_rects(note_dropdown.center(), &state.interactive_rects));

    // 3. Open Point submenu -> registers open_dropdown_rect anchored below point_rect
    state.active_submenu = Some(ToolSubmenu::Point);
    let raw_point = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 800.0))),
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_point, |ui| {
        render_integrated_topbar(ui, titlebar_rect, &palette, &mut state, "Test.png", false);
    });
    let point_dropdown =
        state.open_dropdown_rect.expect("Opening Point submenu must populate open_dropdown_rect");
    assert!((point_dropdown.min.x - point_rect.min.x).abs() < 1.0);
    assert!(is_point_in_interactive_rects(point_dropdown.center(), &state.interactive_rects));

    // 4. Open Cut submenu -> registers open_dropdown_rect anchored below cut_rect
    state.active_submenu = Some(ToolSubmenu::Cut);
    let raw_3 = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 800.0))),
        ..Default::default()
    };
    let _ = ctx.run_ui(raw_3, |ui| {
        render_integrated_topbar(ui, titlebar_rect, &palette, &mut state, "Test.png", false);
    });
    let cut_dropdown =
        state.open_dropdown_rect.expect("Opening Cut submenu must populate open_dropdown_rect");
    assert!((cut_dropdown.min.x - cut_rect.min.x).abs() < 1.0);
    assert!(is_point_in_interactive_rects(cut_dropdown.center(), &state.interactive_rects));
}

#[test]
fn all_menus_and_submenus_have_concise_labels_without_parentheses() {
    let default_state = TopBarState::default();
    let sketchpad_state =
        TopBarState { is_blank_sketchpad: true, has_saved_path: false, ..Default::default() };

    for state in [&default_state, &sketchpad_state] {
        for menu in [TopBarMenu::File, TopBarMenu::Edit, TopBarMenu::View, TopBarMenu::Help] {
            let entries = menu_entries_for(menu, state);
            assert!(!entries.is_empty());
            for entry in &entries {
                assert!(
                    is_concise_menu_label(&entry.label),
                    "policy violation in {menu:?}: label '{}' contains parentheses or is empty",
                    entry.label
                );
                assert!(
                    entry.tooltip.as_deref().is_some_and(|t| !t.trim().is_empty()),
                    "Menu entry '{}' in {menu:?} must provide hover tooltip context",
                    entry.label
                );
            }
        }
    }

    for submenu in [ToolSubmenu::Note, ToolSubmenu::Point, ToolSubmenu::Cut] {
        let entries = tool_submenu_entries_for(submenu);
        assert!(!entries.is_empty());
        for entry in &entries {
            assert!(
                is_concise_menu_label(&entry.label),
                "policy violation in {submenu:?}: label '{}' contains parentheses or is empty",
                entry.label
            );
        }
    }

    let mut grouped_state = default_state.clone();
    grouped_state.active_menu_group = Some(MenuGroup::New);
    let mut file_entries = menu_entries_for(TopBarMenu::File, &grouped_state);
    grouped_state.active_menu_group = Some(MenuGroup::Capture);
    file_entries.extend(menu_entries_for(TopBarMenu::File, &grouped_state));
    assert!(file_entries.iter().any(|e| {
        e.command == TopBarCommand::NewBlankSketchpad
            && e.label == "New Blank Sketchpad"
            && e.shortcut.as_deref() == Some("Ctrl+Shift+N")
    }));
    assert!(file_entries.iter().any(|e| {
        e.command == TopBarCommand::CaptureSingleWindow
            && e.label == "Capture Single Window"
            && e.shortcut.as_deref() == Some("Alt+F9")
    }));
    assert!(file_entries.iter().any(|e| {
        e.command == TopBarCommand::CaptureScrollingWindow
            && e.label == "Scrolling Window Capture"
            && e.shortcut.as_deref() == Some("Ctrl+Shift+F9")
    }));
}

#[test]
fn headless_file_menu_renders_clean_columns_with_zero_collision_across_dpi_scales() {
    let palette = SoulSnipPalette::default();
    let titlebar_rect = Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 38.0));

    for dpi_scale in [1.0_f32, 1.25_f32, 1.5_f32, 2.0_f32] {
        let ctx = egui::Context::default();
        ctx.set_pixels_per_point(dpi_scale);

        for menu in [TopBarMenu::File, TopBarMenu::Edit, TopBarMenu::View, TopBarMenu::Help] {
            let mut state = TopBarState { active_menu: Some(menu), ..Default::default() };
            let expected_entries = menu_entries_for(menu, &state);

            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 800.0))),
                ..Default::default()
            };
            let _ = ctx.run_ui(raw, |ui| {
                render_integrated_topbar(
                    ui,
                    titlebar_rect,
                    &palette,
                    &mut state,
                    "Test.png",
                    false,
                );
            });

            assert_eq!(
                state.last_dropdown_rows.len(),
                expected_entries.len(),
                "Dropdown row count mismatch for {menu:?} at DPI {dpi_scale}"
            );
            for row in &state.last_dropdown_rows {
                assert!(
                    is_concise_menu_label(&row.label),
                    "policy violation on rendered row '{}'",
                    row.label
                );
                assert!(
                    !row.has_collision(),
                    "policy violation in {menu:?} at DPI {dpi_scale} for '{}': label_rect={:?}, shortcut_rect={:?}",
                    row.label,
                    row.label_rect,
                    row.shortcut_rect
                );
                if let Some(gap) = row.label_shortcut_gap() {
                    assert!(
                        gap >= MIN_MENU_SHORTCUT_GAP_PX - 1.0,
                        " column gap too small in {menu:?} at DPI {dpi_scale} for '{}': gap={gap:.2}px < {:.2}px",
                        row.label,
                        MIN_MENU_SHORTCUT_GAP_PX
                    );
                }
            }
        }
    }
}

#[test]
fn evaluate_topbar_event_routes_egui_copy_cut_paste_and_suppresses_when_text_editor_focused() {
    let ctrl_mod = egui::Modifiers { ctrl: true, command: true, ..Default::default() };
    let ctrl_shift_mod =
        egui::Modifiers { ctrl: true, command: true, shift: true, ..Default::default() };

    assert_eq!(
        evaluate_topbar_event(&egui::Event::Copy, ctrl_mod, false),
        Some(TopBarCommand::CopyPromptBundle)
    );
    assert_eq!(
        evaluate_topbar_event(&egui::Event::Copy, ctrl_shift_mod, false),
        Some(TopBarCommand::CopyFlattenedImage)
    );
    assert_eq!(
        evaluate_topbar_event(&egui::Event::Cut, ctrl_mod, false),
        Some(TopBarCommand::CutSelection)
    );
    assert_eq!(
        evaluate_topbar_event(&egui::Event::Paste("clip".to_owned()), ctrl_mod, false),
        Some(TopBarCommand::PasteImage)
    );

    // When wants_keyboard_input == true (e.g., focused TextEdit), all clipboard events return None
    assert_eq!(evaluate_topbar_event(&egui::Event::Copy, ctrl_mod, true), None);
    assert_eq!(evaluate_topbar_event(&egui::Event::Cut, ctrl_mod, true), None);
    assert_eq!(evaluate_topbar_event(&egui::Event::Paste("clip".to_owned()), ctrl_mod, true), None);
}

#[test]
fn edit_menu_and_shortcuts_expose_z_order_layer_controls() {
    let state = TopBarState { active_menu_group: Some(MenuGroup::Arrange), ..Default::default() };
    let edit_entries = menu_entries_for(TopBarMenu::Edit, &state);
    assert!(edit_entries.iter().any(|e| e.label == "Move Forward"
        && e.shortcut.as_deref() == Some("Ctrl+]")
        && e.command == TopBarCommand::BringForward));
    assert!(edit_entries.iter().any(|e| e.label == "Move Backward"
        && e.shortcut.as_deref() == Some("Ctrl+[")
        && e.command == TopBarCommand::SendBackward));
    assert!(edit_entries.iter().any(|e| e.label == "Move to Front"
        && e.shortcut.as_deref() == Some("Ctrl+Shift+]")
        && e.command == TopBarCommand::BringToFront));
    assert!(edit_entries.iter().any(|e| e.label == "Move to Back"
        && e.shortcut.as_deref() == Some("Ctrl+Shift+[")
        && e.command == TopBarCommand::SendToBack));

    let ctrl = egui::Modifiers { ctrl: true, ..Default::default() };
    let ctrl_shift = egui::Modifiers { ctrl: true, shift: true, ..Default::default() };
    assert_eq!(
        evaluate_topbar_shortcut(egui::Key::CloseBracket, ctrl, false),
        Some(TopBarCommand::BringForward)
    );
    assert_eq!(
        evaluate_topbar_shortcut(egui::Key::OpenBracket, ctrl, false),
        Some(TopBarCommand::SendBackward)
    );
    assert_eq!(
        evaluate_topbar_shortcut(egui::Key::CloseBracket, ctrl_shift, false),
        Some(TopBarCommand::BringToFront)
    );
    assert_eq!(
        evaluate_topbar_shortcut(egui::Key::OpenBracket, ctrl_shift, false),
        Some(TopBarCommand::SendToBack)
    );
}

#[test]
fn feat002_edit_menu_and_shortcuts_expose_group_and_ungroup_controls() {
    let state = TopBarState::default();
    let edit_entries = menu_entries_for(TopBarMenu::Edit, &state);
    assert!(edit_entries.iter().any(|e| e.label == "Group Selected"
        && e.shortcut.as_deref() == Some("Ctrl+G")
        && e.command == TopBarCommand::GroupSelected));
    assert!(edit_entries.iter().any(|e| e.label == "Ungroup Selected"
        && e.shortcut.as_deref() == Some("Ctrl+Shift+G")
        && e.command == TopBarCommand::UngroupSelected));

    let ctrl = egui::Modifiers { ctrl: true, ..Default::default() };
    let ctrl_shift = egui::Modifiers { ctrl: true, shift: true, ..Default::default() };
    assert_eq!(
        evaluate_topbar_shortcut(egui::Key::G, ctrl, false),
        Some(TopBarCommand::GroupSelected)
    );
    assert_eq!(
        evaluate_topbar_shortcut(egui::Key::G, ctrl_shift, false),
        Some(TopBarCommand::UngroupSelected)
    );
    assert_eq!(evaluate_topbar_shortcut(egui::Key::G, ctrl, true), None);
}

#[test]
fn rel002_help_menu_exposes_about_and_support_donate_commands() {
    let mut state = TopBarState::default();
    let help_entries = menu_entries_for(TopBarMenu::Help, &state);
    assert_eq!(help_entries.len(), 3);
    assert_eq!(help_entries[0].label, "Quick Guide");
    assert_eq!(help_entries[0].shortcut, None);
    assert_eq!(help_entries[0].command, TopBarCommand::OpenQuickGuide);
    assert_eq!(help_entries[1].label, "About Soul Snip");
    assert_eq!(help_entries[1].shortcut.as_deref(), Some("F1"));
    assert_eq!(help_entries[1].command, TopBarCommand::OpenAboutDialog);
    assert_eq!(help_entries[2].label, "Support & Donate");
    assert_eq!(help_entries[2].shortcut, None);
    assert_eq!(help_entries[2].command, TopBarCommand::OpenSupportDonate);

    assert_eq!(
        evaluate_topbar_shortcut(egui::Key::F1, egui::Modifiers::NONE, false),
        Some(TopBarCommand::OpenAboutDialog)
    );
    state.apply_command(TopBarCommand::OpenAboutDialog);
    assert!(state.about_dialog_open);
    assert!(state.consume_escape());
    assert!(!state.about_dialog_open);
}

#[test]
fn ux022_close_preference_is_discoverable_through_central_settings() {
    let state = TopBarState::default();
    let file = menu_entries_for(TopBarMenu::File, &state);
    assert!(!file.iter().any(|e| e.command == TopBarCommand::CycleWindowCloseBehavior));
    let edit = menu_entries_for(TopBarMenu::Edit, &state);
    assert!(edit.iter().any(|e| e.command == TopBarCommand::OpenSettings));
    let mut config = crate::config::SoulSnipConfig::default();
    for behavior in [
        crate::config::WindowCloseBehavior::Ask,
        crate::config::WindowCloseBehavior::KeepRunningInTray,
        crate::config::WindowCloseBehavior::QuitApplication,
    ] {
        config.window_close_behavior = behavior;
        let mut dialog = crate::settings::SettingsDialog::new(&config);
        dialog.section = crate::settings::SettingsSection::General;
        assert_eq!(dialog.draft.window_close_behavior, behavior);
    }
}

#[test]
fn ux029_note_and_point_submenus_remove_stamp_and_route_shortcuts() {
    fn collect_painted_texts(shape: &egui::epaint::Shape, out: &mut Vec<String>) {
        match shape {
            egui::epaint::Shape::Text(t) => out.push(t.galley.text().to_owned()),
            egui::epaint::Shape::Vec(children) => {
                for c in children {
                    collect_painted_texts(c, out);
                }
            }
            _ => {}
        }
    }

    let mut state = TopBarState::default();
    assert_eq!(state.active_note_tool, CanvasTool::Rectangle);
    assert_eq!(state.active_point_tool, CanvasTool::PointOfInterest);
    assert_eq!(format_tool_submenu_button_label(ToolSubmenu::Note, &state), "Note: Rect (R) ▾");
    assert_eq!(format_tool_submenu_button_label(ToolSubmenu::Point, &state), "Point: Point (P) ▾");

    // Note submenu exposes strictly Rectangle (R) and Ellipse (E)
    let note_entries = tool_submenu_entries_for(ToolSubmenu::Note);
    assert_eq!(
        note_entries.iter().map(|e| (e.label.as_str(), e.shortcut.as_deref())).collect::<Vec<_>>(),
        vec![("Rectangle", Some("R")), ("Ellipse", Some("E"))]
    );

    // Point submenu exposes strictly Point (P), Line (L), and Arrow (A)
    let point_entries = tool_submenu_entries_for(ToolSubmenu::Point);
    assert_eq!(
        point_entries.iter().map(|e| (e.label.as_str(), e.shortcut.as_deref())).collect::<Vec<_>>(),
        vec![("Point", Some("P")), ("Line", Some("L")), ("Arrow", Some("A")),]
    );

    for (key, tool, submenu) in [
        (egui::Key::R, CanvasTool::Rectangle, ToolSubmenu::Note),
        (egui::Key::E, CanvasTool::Ellipse, ToolSubmenu::Note),
        (egui::Key::P, CanvasTool::PointOfInterest, ToolSubmenu::Point),
        (egui::Key::L, CanvasTool::Line, ToolSubmenu::Point),
        (egui::Key::A, CanvasTool::Arrow, ToolSubmenu::Point),
    ] {
        state.apply_command(evaluate_topbar_shortcut(key, egui::Modifiers::NONE, false).unwrap());
        assert_eq!(state.active_tool, tool);
        assert_eq!(tool_submenu_group_for(tool), Some(submenu));
        assert_eq!(
            if submenu == ToolSubmenu::Note {
                state.active_note_tool
            } else {
                state.active_point_tool
            },
            tool
        );
    }
    state = TopBarState::default();

    // NEG-UX029-001: B shortcut is unbound, and rendered topbar paints Note: & Point: with zero Shape: or Stamp
    assert_eq!(evaluate_topbar_shortcut(egui::Key::B, egui::Modifiers::NONE, false), None);

    let ctx = egui::Context::default();
    let palette = SoulSnipPalette::default();
    let titlebar_rect = Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 38.0));
    let out = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 800.0))),
            ..Default::default()
        },
        |ui| {
            render_integrated_topbar(ui, titlebar_rect, &palette, &mut state, "Doc.png", false);
        },
    );
    let mut texts = Vec::new();
    for clipped in &out.shapes {
        collect_painted_texts(&clipped.shape, &mut texts);
    }
    assert!(texts.iter().any(|t| t == "Note: Rect (R) ▾"));
    assert!(texts.iter().any(|t| t == "Point: Point (P) ▾"));
    assert!(!texts.iter().any(|t| t.contains("Shape:")));
    assert!(!texts.iter().any(|t| t.contains("Stamp")));
}
