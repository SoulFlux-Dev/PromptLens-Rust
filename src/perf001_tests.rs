use super::*;

fn input(size: Vec2) -> egui::RawInput {
    egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
        ..Default::default()
    }
}

#[test]
#[cfg(target_os = "windows")]
fn perf001_titlebar_minimize_leaves_native_transition_to_controller() {
    let ctx = egui::Context::default();
    let mut chrome = CsdWindowChrome::default();
    let output = ctx.run_ui(input(Vec2::new(1280.0, 800.0)), |_| {
        chrome.dispatch_action(&ctx, crate::chrome::CsdAction::Minimize);
    });
    assert_eq!(chrome.state.last_action, Some(crate::chrome::CsdAction::Minimize));
    assert!(chrome.state.is_minimized);
    for viewport in output.viewport_output.values() {
        assert!(
            !viewport.commands.iter().any(|cmd| matches!(cmd, egui::ViewportCommand::Minimized(_))),
            "a second native transition must not follow controller parking"
        );
    }
}

#[test]
fn perf001_failed_native_park_keeps_visible_editor_drawing_and_unsaved_work() {
    let ctx = egui::Context::default();
    let mut app = SoulSnipApp::default();
    let full_size = Vec2::new(1280.0, 800.0);
    app.tabs.canvas.update_overview_notes("unsaved after failed park");
    let _ = ctx.run_ui(input(full_size), |ui| app.render_ui(ui));
    let before = app.tabs.canvas.clone();
    // A unit-test process owns no Studio HWND. Exercise the actual failed
    // close-to-tray path without overriding native confirmation.
    assert!(!Win32StudioWindowController::park_viewport_to_tray(
        &ctx,
        &mut app.chrome.state,
        &mut app.tray_daemon,
    ));
    assert!(app.tray_daemon.studio_parked_in_tray);
    assert!(!Win32StudioWindowController::is_parked_in_tray());
    for _ in 0..3 {
        let output = ctx.run_ui(input(full_size), |ui| {
            assert!(!app.can_use_parked_idle_path(&ctx));
            app.render_ui(ui);
        });
        assert!(output.shapes.len() > 20, "visible editor must still draw");
        assert_eq!(app.tabs.canvas.overview_notes, before.overview_notes);
        assert_eq!(app.tabs.canvas.history, before.history);
        assert_eq!(app.tabs.canvas.raster.image_data, before.raster.image_data);
        assert_eq!(app.tabs.canvas.is_dirty, before.is_dirty);
    }
}

#[test]
fn perf001_default_history_evicts_fifo_without_losing_redo_or_dirty_tracking() {
    let mut canvas = CanvasState::default();
    assert_eq!(canvas.history.max_entries, 64);
    for n in 1..=65 {
        assert!(canvas.update_overview_notes(format!("note {n}")));
    }
    assert_eq!(canvas.history.undo_count(), 64);
    for _ in 0..64 {
        assert!(canvas.undo());
    }
    assert!(!canvas.undo());
    assert_eq!(canvas.overview_notes, "note 1");
    assert!(canvas.is_dirty);
    assert_eq!(canvas.history.saved_undo_depth, None);
    for _ in 0..64 {
        assert!(canvas.redo());
    }
    assert!(!canvas.redo());
    assert_eq!(canvas.overview_notes, "note 65");
}

#[test]
fn perf001_saved_depth_survives_eviction_and_branch_invalidates_redo() {
    let mut canvas = CanvasState::default();
    for n in 1..=32 {
        canvas.update_overview_notes(format!("note {n}"));
    }
    canvas.history.mark_saved();
    for n in 33..=65 {
        canvas.update_overview_notes(format!("note {n}"));
    }
    assert_eq!(canvas.history.saved_undo_depth, Some(31));
    for _ in 0..33 {
        assert!(canvas.undo());
    }
    assert_eq!(canvas.overview_notes, "note 32");
    assert!(!canvas.is_dirty);
    assert!(canvas.redo());
    assert!(canvas.is_dirty);
    assert!(canvas.undo());
    assert!(canvas.undo());
    canvas.update_overview_notes("branched");
    assert!(!canvas.can_redo());
    assert!(canvas.is_dirty);
    assert_eq!(canvas.history.saved_undo_depth, None);
}

#[test]
fn perf001_idle_park_keeps_all_tabs_pixels_history_viewports_and_texture_ids() {
    let ctx = egui::Context::default();
    let mut app = SoulSnipApp { native_parked_override: Some(true), ..Default::default() };
    app.tabs.canvas.load_captured_image(egui::ColorImage::filled([64, 48], Color32::BLUE), None);
    app.tabs.canvas.add_pasted_image_layer(
        &egui::ColorImage::filled([8, 8], Color32::RED),
        Some(Pos2::new(4.0, 4.0)),
    );
    app.tabs.canvas.add_rectangle(Pos2::new(10.0, 10.0), Pos2::new(30.0, 25.0));
    app.tabs.canvas.update_overview_notes("unsaved original");
    app.tabs.open_new_blank_tab(None, &mut app.chrome, &mut app.config);
    app.tabs.canvas.update_overview_notes("unsaved second tab");
    let full_size = Vec2::new(1280.0, 800.0);
    let _ = ctx.run_ui(input(full_size), |ui| app.render_ui(ui));
    // Warm inactive tabs too. Drain all initial uploads before measuring retention.
    let _ = ctx.run_ui(input(full_size), |_| {
        for session in &mut app.tabs.sessions {
            session.canvas.raster.ensure_textures(&ctx);
            session.canvas.viewport.zoom = 1.7;
            session.canvas.viewport.pan_offset = Vec2::new(21.0, -13.0);
        }
    });
    let before: Vec<_> = app.tabs.sessions.iter().map(|s| s.canvas.clone()).collect();
    let pointers: Vec<_> =
        app.tabs.sessions.iter().map(|s| s.canvas.raster.bitmap_pixel_ptr()).collect();
    let active = app.tabs.active_tab_index;
    app.tray_daemon.studio_parked_in_tray = true;
    app.pending_clipboard_flush = true;
    for _ in 0..3 {
        let output = ctx.run_ui(input(Vec2::new(640.0, 420.0)), |ui| {
            assert!(app.can_use_parked_idle_path(&ctx));
            ctx.copy_text("competing egui clipboard output".into());
            app.render_ui(ui);
        });
        assert!(!app.pending_clipboard_flush);
        assert!(output.platform_output.commands.is_empty());
        assert!(output.textures_delta.set.is_empty());
        assert!(output.textures_delta.free.is_empty());
    }
    assert_eq!(app.tabs.active_tab_index, active);
    assert_eq!(app.tabs.len(), before.len());
    for ((session, previous), pointer) in app.tabs.sessions.iter().zip(&before).zip(pointers) {
        let canvas = &session.canvas;
        assert_eq!(canvas.raster.bitmap_pixel_ptr(), pointer);
        assert_eq!(canvas.raster.image_data, previous.raster.image_data);
        assert_eq!(canvas.raster.base_image_data, previous.raster.base_image_data);
        assert_eq!(canvas.scene, previous.scene);
        assert_eq!(canvas.history, previous.history);
        assert_eq!(canvas.viewport, previous.viewport);
        assert_eq!(canvas.selection_rect_doc, previous.selection_rect_doc);
        assert_eq!(canvas.overview_notes, previous.overview_notes);
        assert_eq!(canvas.is_dirty, previous.is_dirty);
        assert_eq!(
            canvas.raster.texture_handle.as_ref().unwrap().id(),
            previous.raster.texture_handle.as_ref().unwrap().id()
        );
        for (layer, old) in canvas.raster.pasted_layers.iter().zip(&previous.raster.pasted_layers) {
            assert_eq!(layer.image, old.image);
            assert_eq!(layer.rect, old.rect);
            assert_eq!(
                layer.texture_handle.as_ref().unwrap().id(),
                old.texture_handle.as_ref().unwrap().id()
            );
        }
    }
    app.apply_tray_daemon_action(&ctx, TrayDaemonAction::RestoreStudioWindow);
    let reopened = ctx.run_ui(input(full_size), |ui| app.render_ui(ui));
    for (session, previous) in app.tabs.sessions.iter().zip(&before) {
        assert_eq!(
            session.canvas.raster.texture_handle.as_ref().unwrap().id(),
            previous.raster.texture_handle.as_ref().unwrap().id()
        );
        for (layer, old) in
            session.canvas.raster.pasted_layers.iter().zip(&previous.raster.pasted_layers)
        {
            assert_eq!(
                layer.texture_handle.as_ref().unwrap().id(),
                old.texture_handle.as_ref().unwrap().id()
            );
        }
    }
    let document_ids: Vec<_> = before
        .iter()
        .flat_map(|c| {
            std::iter::once(c.raster.texture_handle.as_ref().unwrap().id()).chain(
                c.raster.pasted_layers.iter().map(|l| l.texture_handle.as_ref().unwrap().id()),
            )
        })
        .collect();
    assert!(!reopened.textures_delta.set.iter().any(|(id, _)| document_ids.contains(id)));
    assert!(!reopened.textures_delta.free.iter().any(|id| document_ids.contains(id)));
}

#[test]
fn perf001_busy_parked_sessions_keep_original_ui_services_and_modal_recovery() {
    let ctx = egui::Context::default();
    let mut app = SoulSnipApp { native_parked_override: Some(true), ..Default::default() };
    app.tray_daemon.studio_parked_in_tray = true;
    let full_size = Vec2::new(1280.0, 800.0);
    let _ = ctx.run_ui(input(full_size), |_| assert!(app.can_use_parked_idle_path(&ctx)));
    app.open_about_dialog();
    let _ = ctx.run_ui(input(full_size), |ui| {
        assert!(!app.can_use_parked_idle_path(&ctx));
        app.render_ui(ui);
    });
    assert!(app.last_about_dialog_rect.is_some());
    app.close_about_dialog();
    app.config.window_close_behavior = WindowCloseBehavior::Ask;
    app.request_window_close(&ctx);
    let _ = ctx.run_ui(input(full_size), |ui| {
        assert!(!app.can_use_parked_idle_path(&ctx));
        app.render_ui(ui);
    });
    assert!(app.last_close_prompt_dialog_rect.is_some());
    app.close_window_close_prompt();
    app.open_settings(&ctx);
    let _ = ctx.run_ui(input(full_size), |ui| {
        assert!(!app.can_use_parked_idle_path(&ctx));
        app.render_ui(ui);
    });
    app.cancel_settings(&ctx);
    app.tabs.voice_memo = VoiceMemoState::with_simulated_backend();
    app.chrome.topbar.apply_command(TopBarCommand::ToggleVoiceRecording);
    let _ = ctx.run_ui(input(full_size), |ui| app.render_ui(ui));
    let previous = match app.tabs.voice_memo.status_recording {
        RecordingStatus::Recording { elapsed_ms, .. } => elapsed_ms,
        _ => panic!("recording must remain live while parked"),
    };
    let _ = ctx.run_ui(input(full_size), |ui| {
        assert!(!app.can_use_parked_idle_path(&ctx));
        app.render_ui(ui);
    });
    assert!(matches!(app.tabs.voice_memo.status_recording,
        RecordingStatus::Recording { elapsed_ms, .. } if elapsed_ms > previous));
    app.chrome.topbar.apply_command(TopBarCommand::ToggleVoiceRecording);
    let _ = ctx.run_ui(input(full_size), |ui| app.render_ui(ui));
    assert!(matches!(app.tabs.voice_memo.status_recording, RecordingStatus::Idle));
    assert!(!app.tabs.canvas.voice_memos.is_empty());
    let memo_id = app.tabs.canvas.voice_memos[0].id;
    {
        let session = app.tabs.active_session_mut();
        session.voice_memo.apply_action(VoiceMemoAction::PlayMemo(memo_id), &mut session.canvas);
    }
    let _ = ctx.run_ui(input(full_size), |ui| {
        assert!(!app.can_use_parked_idle_path(&ctx));
        app.render_ui(ui);
    });
    assert!(matches!(app.tabs.voice_memo.status_playback,
        crate::audio::PlaybackStatus::Playing { position_ms, .. } if position_ms > 0));
    app.tabs.voice_memo.status_playback =
        crate::audio::PlaybackStatus::Paused { memo_id, position_ms: 0, duration_ms: 100 };
    let _ = ctx.run_ui(input(full_size), |_| assert!(!app.can_use_parked_idle_path(&ctx)));
    app.tabs.voice_memo.status_playback = crate::audio::PlaybackStatus::Stopped;
    app.tabs.canvas.active_drag_button = Some(crate::canvas::CanvasDragButton::Primary);
    let _ = ctx.run_ui(input(full_size), |_| assert!(!app.can_use_parked_idle_path(&ctx)));
    app.tabs.canvas.active_drag_button = None;
    app.snip_overlay.pending_scroll_slices = Some(Vec::new());
    let _ = ctx.run_ui(input(full_size), |_| assert!(!app.can_use_parked_idle_path(&ctx)));
    app.snip_overlay.pending_scroll_slices = None;
    let output = ctx.run_ui(input(full_size), |ui| {
        app.confirm_quit_application(&ctx, false);
        app.render_ui(ui);
    });
    assert!(app.close_confirmed_quit);
    assert!(
        output.viewport_output[&egui::ViewportId::ROOT].commands.contains(&ViewportCommand::Close)
    );
}

#[test]
fn perf001_parked_hotkeys_capture_and_cancel_preserve_existing_unsaved_document() {
    for hotkey in ["F9", "Shift+F9", "Alt+F9", "Ctrl+Shift+F9", "Ctrl+Alt+F9"] {
        let ctx = egui::Context::default();
        let mut app = SoulSnipApp { native_parked_override: Some(true), ..Default::default() };
        app.hotkey_daemon.monitors =
            vec![crate::capture::MonitorDescriptor::new(0, "test", true, [0, 0], [160, 120], 1.0)];
        app.tabs
            .canvas
            .load_captured_image(egui::ColorImage::filled([32, 24], Color32::GREEN), None);
        app.tabs.canvas.update_overview_notes("keep this unsaved work");
        app.tabs.has_user_content = true;
        let full_size = Vec2::new(1280.0, 800.0);
        let _ = ctx.run_ui(input(full_size), |ui| app.render_ui(ui));
        let before = app.tabs.canvas.clone();
        app.confirm_keep_running_in_tray(&ctx, false);
        let _ = ctx.run_ui(input(Vec2::new(640.0, 420.0)), |ui| app.render_ui(ui));
        app.hotkey_daemon.queue_os_hotkey_str(hotkey).unwrap();
        let _ = ctx.run_ui(input(full_size), |ui| app.render_ui(ui));
        if app.snip_overlay.is_active() {
            let mut cancel = input(full_size);
            cancel.events.push(egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            });
            let _ = ctx.run_ui(cancel, |ui| app.render_ui(ui));
            assert!(!app.snip_overlay.is_active(), "{hotkey} must still cancel");
        } else {
            assert!(app.tabs.len() > 1, "{hotkey} must deliver its capture");
        }
        let original = &app.tabs.sessions[0].canvas;
        assert_eq!(original.raster.image_data, before.raster.image_data, "{hotkey}");
        assert_eq!(original.history, before.history, "{hotkey}");
        assert_eq!(original.overview_notes, before.overview_notes, "{hotkey}");
        assert!(original.is_dirty);
        assert_eq!(
            original.raster.texture_handle.as_ref().unwrap().id(),
            before.raster.texture_handle.as_ref().unwrap().id(),
            "{hotkey}"
        );
    }
}

#[test]
fn perf001_parked_pending_scroll_outcome_and_error_still_run_after_editor_gate() {
    use crate::capture::{
        CropRegion, PendingLiveScrollCaptureRequest, ScrollCaptureEngine,
        ScrollCaptureExecutionMode, VirtualDesktopBounds,
    };
    for success in [true, false] {
        let ctx = egui::Context::default();
        let mut app = SoulSnipApp { native_parked_override: Some(true), ..Default::default() };
        app.config.open_window_after_capture = false;
        app.tabs.canvas.update_overview_notes("existing unsaved tab");
        app.tabs.has_user_content = true;
        let full_size = Vec2::new(1280.0, 800.0);
        let _ = ctx.run_ui(input(full_size), |ui| app.render_ui(ui));
        let previous = app.tabs.canvas.clone();
        app.confirm_keep_running_in_tray(&ctx, false);
        let bounds = VirtualDesktopBounds { min_x: 0, min_y: 0, max_x: 96, max_y: 96 };
        app.snip_overlay.pending_live_scroll_request = Some(PendingLiveScrollCaptureRequest {
            execution_mode: ScrollCaptureExecutionMode::ManualRegion,
            capture_bounds: bounds,
            virtual_bounds: bounds,
            region: CropRegion { x: 0, y: 0, width: 96, height: 96, monitor_id: Some(0) },
            target_hwnd_id: None,
            was_obscured: false,
            routing_target: CaptureRoutingTarget::QuickCopyClipboard,
            initial_anchor_slice: None,
            initial_snapshot_crop: None,
        });
        let document = ScrollCaptureEngine::synthesize_scrollable_document_image(96, 240);
        app.snip_overlay.pending_scroll_slices = Some(if success {
            ScrollCaptureEngine::synthesize_scrollable_document_slices(&document, 96, 32, 8, true)
        } else {
            Vec::new()
        });
        let _ = ctx.run_ui(input(full_size), |ui| {
            assert!(!app.can_use_parked_idle_path(&ctx));
            app.render_ui(ui);
        });
        assert!(!app.snip_overlay.has_pending_live_scroll_request());
        assert!(app.snip_overlay.pending_scroll_slices.is_none());
        assert_eq!(app.tabs.len(), if success { 2 } else { 1 });
        if success {
            assert!(app.snip_overlay.last_scrolling_stitch_receipt.is_some());
        }
        assert!(app.tray_daemon.studio_parked_in_tray);
        let original = &app.tabs.sessions[0].canvas;
        assert_eq!(original.history, previous.history);
        assert_eq!(original.overview_notes, previous.overview_notes);
        assert_eq!(original.raster.image_data, previous.raster.image_data);
        assert_eq!(
            original.raster.texture_handle.as_ref().unwrap().id(),
            previous.raster.texture_handle.as_ref().unwrap().id()
        );
    }
}
