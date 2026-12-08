use super::*;

#[test]
fn perf001_compact_geometry_scales_logical_minimum_without_growing_full_surface() {
    let minimum = crate::chrome::CsdChromeConfig::default().min_inner_size;
    assert_eq!(compact_parked_outer_size([120, 80, 2560, 1440], [0, 0], minimum, 1.0), [640, 420]);
    assert_eq!(
        compact_parked_outer_size([-1920, 80, 2560, 1440], [0, 0], minimum, 1.5),
        [960, 630]
    );
    assert_eq!(
        compact_parked_outer_size([120, 80, 2560, 1440], [16, 39], minimum, 2.0),
        [1296, 879]
    );
    assert_eq!(compact_parked_outer_size([120, 80, 800, 600], [0, 0], minimum, 2.0), [800, 600]);
}

#[test]
fn perf001_repeated_park_and_worker_first_restore_preserve_complete_placement() {
    let mut state = StudioCaptureRuntimeState {
        pre_captured_snapshot: None,
        parked_in_tray: false,
        saved_placement: None,
        compact_backing: false,
        awaiting_full_frame: false,
        placement_transition: false,
        next_pre_capture_seq: 0,
        live_scroll_session_active: false,
        live_scroll_finish_requested: false,
        live_scroll_session_id: 0,
    };
    let original = StudioWindowPlacement {
        bounds: [-1920, 63, 1873, 1097],
        has_desktop_bounds: true,
        #[cfg(target_os = "windows")]
        native: windows::Win32::UI::WindowsAndMessaging::WINDOWPLACEMENT {
            showCmd: windows::Win32::UI::WindowsAndMessaging::SW_SHOWMAXIMIZED.0 as u32,
            rcNormalPosition: RECT { left: -1800, top: 120, right: -600, bottom: 920 },
            ..Default::default()
        },
    };
    assert!(state.begin_park(original));
    state.finish_park(true);
    state.compact_backing = true;
    let compact = StudioWindowPlacement { bounds: [-32000, -32000, 640, 420], ..original };
    assert!(!state.begin_park(compact));
    assert_eq!(state.saved_placement.unwrap().bounds, original.bounds);
    let restored = state.begin_restore().unwrap();
    assert_eq!(restored.bounds, original.bounds);
    assert!(restored.has_desktop_bounds);
    #[cfg(target_os = "windows")]
    assert_eq!(restored.native, original.native);
    assert!(state.compact_backing);
    assert!(state.parked_in_tray);
    assert!(state.placement_transition);
    assert_eq!(state.saved_placement.unwrap().bounds, original.bounds);
    state.finish_restore(true);
    assert!(!state.compact_backing);
    assert!(!state.parked_in_tray);
    assert!(state.awaiting_full_frame);
    // The later queued app action cannot replace the worker's placement or
    // forget that egui still needs full-size resize input.
    assert!(state.begin_restore().is_none());
    assert!(state.awaiting_full_frame);
    state.finish_restore(true);
    assert!(state.begin_park(original));
    assert_eq!(state.saved_placement.unwrap().bounds, original.bounds);
}

fn perf001_placement_fixture() -> (StudioCaptureRuntimeState, StudioWindowPlacement) {
    (
        StudioCaptureRuntimeState {
            pre_captured_snapshot: None,
            parked_in_tray: false,
            saved_placement: None,
            compact_backing: false,
            awaiting_full_frame: false,
            placement_transition: false,
            next_pre_capture_seq: 0,
            live_scroll_session_active: false,
            live_scroll_finish_requested: false,
            live_scroll_session_id: 0,
        },
        StudioWindowPlacement {
            bounds: [-1920, 63, 1873, 1097],
            has_desktop_bounds: true,
            #[cfg(target_os = "windows")]
            native: windows::Win32::UI::WindowsAndMessaging::WINDOWPLACEMENT {
                showCmd: windows::Win32::UI::WindowsAndMessaging::SW_SHOWMAXIMIZED.0 as u32,
                rcNormalPosition: RECT { left: -1800, top: 120, right: -600, bottom: 920 },
                ..Default::default()
            },
        },
    )
}

#[test]
fn perf001_owner_queue_serializes_restore_arriving_inside_native_park() {
    let (sender, dispatcher) = StudioPlacementDispatcher::channel();
    let (mut state, original) = perf001_placement_fixture();
    let mut native_bounds = original.bounds;
    let mut native_visible = true;
    let mut completed = Vec::new();
    assert!(sender.submit(7, StudioPlacementIntent::Park).is_some());
    let (park_started, wait_for_park) = std::sync::mpsc::channel();
    let (restore_submitted, wait_for_restore) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        let worker_sender = &sender;
        scope.spawn(move || {
            wait_for_park.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
            assert!(worker_sender.submit(7, StudioPlacementIntent::Restore).is_some());
            restore_submitted.send(()).unwrap();
        });
        assert!(dispatcher.drain(|request| {
            match request.intent {
                StudioPlacementIntent::Park => {
                    assert!(state.begin_park(original));
                    // Controlled native-operation barrier: the worker's restore
                    // arrives after placement is saved but before any move.
                    park_started.send(()).unwrap();
                    wait_for_restore.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
                    assert!(dispatcher.drain(|_| panic!("restore overtook park")));
                    assert!(completed.is_empty());
                    assert!(state.placement_transition);
                    assert_eq!(state.saved_placement.unwrap().bounds, original.bounds);
                    assert_eq!(native_bounds, original.bounds);
                    native_bounds = [-32000, -32000, 640, 420];
                    native_visible = false;
                    state.finish_park(true);
                }
                StudioPlacementIntent::Restore => {
                    assert!(!native_visible);
                    let saved = state.begin_restore().unwrap();
                    assert_eq!(saved.bounds, original.bounds);
                    #[cfg(target_os = "windows")]
                    assert_eq!(saved.native, original.native);
                    assert!(state.saved_placement.is_some());
                    native_bounds = saved.bounds;
                    native_visible = true;
                    state.finish_restore(true);
                }
                StudioPlacementIntent::ParkIfIconic => panic!("unexpected conditional park"),
            }
            completed.push(request.intent);
            true
        }));
    });
    assert_eq!(completed, [StudioPlacementIntent::Park, StudioPlacementIntent::Restore]);
    assert!(native_visible);
    assert_eq!(native_bounds, original.bounds);
    assert!(!state.parked_in_tray);
    assert!(!state.placement_transition);
    assert!(state.saved_placement.is_none());
    assert!(state.awaiting_full_frame);
}

#[test]
fn perf001_duplicate_restores_queued_before_and_during_native_completion_keep_barrier() {
    let (sender, dispatcher) = StudioPlacementDispatcher::channel();
    let (mut state, original) = perf001_placement_fixture();
    let mut native_bounds = original.bounds;
    let mut restore_count = 0;
    for intent in [
        StudioPlacementIntent::Park,
        StudioPlacementIntent::Restore,
        StudioPlacementIntent::Restore,
    ] {
        assert!(sender.submit(7, intent).is_some());
    }
    assert!(dispatcher.drain(|request| {
        match request.intent {
            StudioPlacementIntent::Park => {
                assert!(state.begin_park(original));
                assert_eq!(dispatcher.queue.borrow().pending.len(), 2);
                assert!(dispatcher.drain(|_| panic!("duplicate restore ran during park")));
                assert!(state.placement_transition);
                native_bounds = [-32000, -32000, 640, 420];
                state.finish_park(true);
            }
            StudioPlacementIntent::Restore => {
                let saved = state.begin_restore();
                restore_count += 1;
                if restore_count == 1 {
                    let saved = saved.unwrap();
                    assert_eq!(saved.bounds, original.bounds);
                    assert!(sender.submit(7, StudioPlacementIntent::Restore).is_some());
                    assert!(dispatcher.drain(|_| panic!("duplicate cleared restore barrier")));
                    assert!(state.placement_transition);
                    assert!(state.begin_restore().is_none());
                    assert!(state.placement_transition);
                    assert_eq!(state.saved_placement.unwrap().bounds, original.bounds);
                    assert_eq!(native_bounds[0], -32000);
                    native_bounds = saved.bounds;
                } else {
                    assert!(saved.is_none());
                    assert!(state.placement_transition);
                    assert_eq!(native_bounds, original.bounds);
                }
                state.finish_restore(true);
            }
            StudioPlacementIntent::ParkIfIconic => panic!("unexpected conditional park"),
        }
        true
    }));
    assert_eq!(restore_count, 3);
    assert_eq!(native_bounds, original.bounds);
    assert!(!state.placement_transition);
    assert!(!state.parked_in_tray);
    assert!(state.saved_placement.is_none());
    assert!(state.awaiting_full_frame);
}

#[test]
fn perf001_stale_iconic_parks_after_final_restore_do_not_repark() {
    let (sender, dispatcher) = StudioPlacementDispatcher::channel();
    let mut is_iconic = true;
    let mut native_parked = false;
    let mut executed = Vec::new();
    for intent in [
        StudioPlacementIntent::ParkIfIconic,
        StudioPlacementIntent::Restore,
        StudioPlacementIntent::ParkIfIconic,
        StudioPlacementIntent::ParkIfIconic,
    ] {
        assert!(sender.submit(7, intent).is_some());
    }
    assert!(dispatcher.drain(|request| {
        if request.intent.should_execute(is_iconic) {
            native_parked = request.intent != StudioPlacementIntent::Restore;
            is_iconic = false;
            executed.push(request.intent);
        }
        true
    }));
    assert_eq!(executed, [StudioPlacementIntent::ParkIfIconic, StudioPlacementIntent::Restore]);
    assert!(!native_parked);
    assert!(StudioPlacementIntent::Park.should_execute(false));
}

#[test]
fn perf001_failed_restore_keeps_recovery_until_successful_native_completion() {
    let (mut state, original) = perf001_placement_fixture();
    assert!(state.begin_park(original));
    state.finish_park(false);
    assert!(!state.parked_in_tray);
    assert_eq!(state.saved_placement.unwrap().bounds, original.bounds);
    let partial = StudioWindowPlacement { bounds: [-32000, -32000, 640, 420], ..original };
    assert!(state.begin_park(partial));
    assert_eq!(state.saved_placement.unwrap().bounds, original.bounds);
    state.finish_park(true);
    state.compact_backing = true;
    assert_eq!(state.begin_restore().unwrap().bounds, original.bounds);
    state.finish_restore(false);
    assert_eq!(state.saved_placement.unwrap().bounds, original.bounds);
    assert!(state.parked_in_tray);
    assert!(state.compact_backing);
    assert!(!state.placement_transition);
    assert_eq!(state.begin_restore().unwrap().bounds, original.bounds);
    state.finish_restore(true);
    assert!(state.saved_placement.is_none());
    assert!(!state.parked_in_tray);
    assert!(!state.compact_backing);
    assert!(state.awaiting_full_frame);
}

#[test]
fn perf001_mailbox_rejects_unknown_targets_tokens_replays_and_disconnected_submission() {
    let (sender, dispatcher) = StudioPlacementDispatcher::channel();
    assert!(!dispatcher.validates(7, 1));
    let token = sender.submit(7, StudioPlacementIntent::Restore).unwrap();
    assert!(dispatcher.validates(7, token));
    assert!(!dispatcher.validates(8, token));
    assert!(!dispatcher.validates(7, 0));
    assert!(!dispatcher.validates(7, token + 1));
    let mut executed = Vec::new();
    assert!(dispatcher.drain(|request| {
        executed.push(request.intent);
        true
    }));
    assert_eq!(executed, [StudioPlacementIntent::Restore]);
    assert!(!dispatcher.validates(7, token));
    drop(dispatcher);
    assert!(sender.submit(7, StudioPlacementIntent::Park).is_none());
}

#[test]
fn multi_monitor_virtual_desktop_bounds_and_mixed_dpi_reconciliation() {
    let monitors = DesktopTopology::default_workstation_monitors();
    let bounds = DesktopTopology::compute_virtual_desktop_bounds(&monitors);
    // Left monitor at [-1920, 0] (1920x1080) + Primary at [0, 0] (3840x2160)
    assert_eq!(bounds.min_x, -1920);
    assert_eq!(bounds.min_y, 0);
    assert_eq!(bounds.max_x, 3840);
    assert_eq!(bounds.max_y, 2160);
    assert_eq!(bounds.width(), 5760);
    assert_eq!(bounds.height(), 2160);

    // Find monitor at negative physical coordinate (-500, 300) -> monitor #2
    let left_mon = DesktopTopology::find_monitor_at_physical_point(&monitors, -500, 300)
        .expect("Left monitor should contain (-500, 300)");
    assert_eq!(left_mon.id, 2);

    // Find monitor at primary 4K coordinate (1200, 800) -> monitor #1
    let primary_mon = DesktopTopology::find_monitor_at_physical_point(&monitors, 1200, 800)
        .expect("Primary monitor should contain (1200, 800)");
    assert_eq!(primary_mon.id, 1);

    // Mixed-DPI logical <-> physical roundtrip on 1.5x 4K primary monitor
    let logical = Pos2::new(400.0, 200.0);
    let phys = DesktopTopology::logical_to_physical_point(logical, primary_mon);
    assert_eq!(phys, [600, 300]);
    let roundtrip = DesktopTopology::physical_to_logical_point(phys, primary_mon);
    assert!((roundtrip.x - logical.x).abs() <= 1e-3);
    assert!((roundtrip.y - logical.y).abs() <= 1e-3);
}

#[test]
fn bgra8_dib_conversion_and_win32_native_resolution_snapshot() {
    // 1. Verify BGRA8 -> ColorImage channel swizzle and opaque alpha enforcement
    let bgra = vec![
        10, 20, 30, 0, // pixel (0,0): B=10, G=20, R=30, A=0 -> RGBA(30, 20, 10, 255)
        40, 50, 60, 128, // pixel (1,0): B=40, G=50, R=60, A=128 -> RGBA(60, 50, 40, 255)
        70, 80, 90, 255, // pixel (0,1)
        100, 110, 120, 255, // pixel (1,1)
    ];
    let img = bgra8_to_color_image(&bgra, 2, 2).expect("2x2 BGRA8 conversion must succeed");
    assert_eq!(img.size, [2, 2]);
    assert_eq!(img.pixels[0], Color32::from_rgba_unmultiplied(30, 20, 10, 255));
    assert_eq!(img.pixels[1], Color32::from_rgba_unmultiplied(60, 50, 40, 255));
    assert_eq!(img.pixels[2], Color32::from_rgba_unmultiplied(90, 80, 70, 255));
    assert_eq!(img.pixels[3], Color32::from_rgba_unmultiplied(120, 110, 100, 255));

    // 2. Verify live Win32 GDI BitBlt capture returns full physical virtual screen resolution
    let snapshot = DesktopTopology::capture_frozen_desktop_snapshot(&[], 1);
    assert!(snapshot.pre_enumeration_freeze);
    assert_eq!(
        snapshot.image.size,
        [snapshot.virtual_bounds.width() as usize, snapshot.virtual_bounds.height() as usize],
        "Frozen desktop snapshot must match full physical virtual desktop dimensions"
    );
    assert!(snapshot.image.size[0] > 180 && snapshot.image.size[1] > 180);

    // 3. Verify OverlayWindowConfig and build_snip_overlay_viewport configure topmost borderless bounds
    let cfg = OverlayWindowConfig::from_virtual_bounds(snapshot.virtual_bounds);
    assert!(cfg.borderless);
    assert!(cfg.always_on_top);
    assert!(cfg.absorbs_mouse_input);
    assert!(cfg.taskbar_hidden);
    let vp = build_snip_overlay_viewport(&snapshot.virtual_bounds);
    assert_eq!(vp.decorations, Some(false));
    assert_eq!(vp.window_level, Some(WindowLevel::AlwaysOnTop));
    assert_eq!(vp.mouse_passthrough, Some(false));
}

#[test]
fn pre_enumeration_freeze_snapshot_and_non_destructive_image_crop() {
    let monitors = DesktopTopology::default_workstation_monitors();
    let snapshot = DesktopTopology::capture_frozen_desktop_snapshot(&monitors, 1);
    assert!(snapshot.pre_enumeration_freeze);
    let orig_w = snapshot.image.size[0];
    let orig_h = snapshot.image.size[1];
    assert_eq!(orig_w, snapshot.virtual_bounds.width() as usize);
    assert_eq!(orig_h, snapshot.virtual_bounds.height() as usize);
    let orig_ptr = snapshot.image.pixels.as_ptr();

    let region = CropRegion { x: 10, y: 12, width: 48, height: 36, monitor_id: Some(1) };
    let cropped =
        crop_color_image(&snapshot.image, &region).expect("Valid crop region should succeed");
    assert_eq!(cropped.size, [48, 36]);
    assert_eq!(snapshot.image.size, [orig_w, orig_h]);
    assert_eq!(snapshot.image.pixels.as_ptr(), orig_ptr);

    // Verify exact pixel correspondence at top-left of cropped region
    let expected_top_left = snapshot.image.pixels[12 * orig_w + 10];
    assert_eq!(cropped.pixels[0], expected_top_left);

    // Reject sub-minimum (< 4px) crop regions
    let tiny_region = CropRegion { x: 5, y: 5, width: 2, height: 10, monitor_id: Some(1) };
    assert!(matches!(
        crop_color_image(&snapshot.image, &tiny_region),
        Err(CaptureError::RegionTooSmall { .. })
    ));
}

#[test]
fn hotkey_normalization_modal_suspension_and_single_modifier_routing() {
    let f9 = parse_and_normalize_hotkey("f9").expect("F9 should parse");
    assert_eq!(format_canonical_hotkey(&f9), "F9");

    let shift_f9 = parse_and_normalize_hotkey("Shift + F9").expect("Shift+F9 should parse");
    assert_eq!(format_canonical_hotkey(&shift_f9), "Shift+F9");

    let ahk_shift_f10 = parse_and_normalize_hotkey("$+F10").expect("$+F10 should parse");
    assert_eq!(format_canonical_hotkey(&ahk_shift_f10), "Shift+F10");

    let prtsc = parse_and_normalize_hotkey("PrtSc").expect("PrtSc should normalize");
    assert_eq!(format_canonical_hotkey(&prtsc), "PrintScreen");

    let mut daemon = GlobalHotkeyDaemon::default();
    assert!(daemon.printscreen_hijack_suppressed);

    // Base key F9 -> RegionSnip + AnnotateInStudio
    let ev1 =
        daemon.handle_hotkey_str("F9").expect("Valid hotkey").expect("Should route when active");
    assert_eq!(ev1.mode, CaptureMode::RegionSnip);
    assert_eq!(ev1.routing_target, CaptureRoutingTarget::AnnotateInStudio);
    assert!(ev1.wake_latency_ms <= DAEMON_LAUNCH_BUDGET_MS);

    // Single modifier Shift+F9 -> inverts target to QuickCopyClipboard
    let ev2 = daemon
        .handle_hotkey_str("Shift+F9")
        .expect("Valid hotkey")
        .expect("Should route inverted target");
    assert_eq!(ev2.mode, CaptureMode::RegionSnip);
    assert_eq!(ev2.routing_target, CaptureRoutingTarget::QuickCopyClipboard);

    // Modal suspension blocks self-triggering while settings/rebind dialog is open
    daemon.set_modal_suspension(true);
    assert!(daemon.is_suspended());
    let blocked = daemon.handle_hotkey_str("F9").expect("Valid hotkey string");
    assert!(blocked.is_none());

    daemon.set_modal_suspension(false);
    assert!(!daemon.is_suspended());
    assert!(daemon.handle_hotkey_str("PrintScreen").unwrap().is_some());
}

#[test]
fn magnifier_loupe_10x_8x_sampling_color_inspector_and_edge_clamping() {
    let vb = VirtualDesktopBounds { min_x: 0, min_y: 0, max_x: 32, max_y: 32 };
    let mon = MonitorDescriptor::new(1, "Test 32x32", true, [0, 0], [32, 32], 1.0);
    let mut pixels = vec![Color32::from_rgb(20, 40, 60); 32 * 32];
    // Plant a distinct target color at (10, 15): RGB(30, 144, 255) -> #1E90FF
    pixels[15 * 32 + 10] = Color32::from_rgb(30, 144, 255);
    // Plant a distinct neighbor at (11, 15): RGB(255, 128, 0) -> #FF8000
    pixels[15 * 32 + 11] = Color32::from_rgb(255, 128, 0);

    let snapshot = FrozenDesktopSnapshot {
        captured_at_seq: 7,
        virtual_bounds: vb,
        monitors: vec![mon],
        window_targets: Vec::new(),
        image: ColorImage { size: [32, 32], source_size: Vec2::new(32.0, 32.0), pixels },
        pre_enumeration_freeze: true,
    };

    // 1. Sample at (10, 15) with default 10x magnification and radius 7 (15x15 grid = 225 cells)
    let sample_10x = MagnifierLoupe::sample_magnifier_loupe(
        &snapshot,
        [10, 15],
        DEFAULT_LOUPE_MAGNIFICATION,
        DEFAULT_LOUPE_SAMPLE_RADIUS,
    );
    assert_eq!(sample_10x.center_pixel, [10, 15]);
    assert_eq!(sample_10x.magnification, 10);
    assert_eq!(sample_10x.grid_dimension, 15);
    assert_eq!(sample_10x.grid_pixels.len(), 225);
    assert_eq!(sample_10x.rgb, [30, 144, 255]);
    assert_eq!(sample_10x.hex_color, "#1E90FF");
    assert_eq!(
        MagnifierLoupe::format_rgb_tuple_label(sample_10x.center_color),
        "RGB(30, 144, 255)"
    );

    // Verify center cell (7, 7) and right neighbor (8, 7) inside the 15x15 grid
    let center_idx = 7 * 15 + 7;
    assert_eq!(sample_10x.grid_pixels[center_idx], Color32::from_rgb(30, 144, 255));
    assert_eq!(sample_10x.grid_pixels[center_idx + 1], Color32::from_rgb(255, 128, 0));

    // 2. Verify 8x magnification mode and panel boundary flip near bottom-right corner
    let sample_8x = MagnifierLoupe::sample_magnifier_loupe(
        &snapshot,
        [10, 15],
        LOUPE_MAGNIFICATION_8X,
        DEFAULT_LOUPE_SAMPLE_RADIUS,
    );
    assert_eq!(sample_8x.magnification, 8);
    let overlay_rect = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
    let (panel_near_edge, grid_near_edge) = MagnifierLoupe::compute_loupe_panel_rect(
        Pos2::new(790.0, 590.0),
        overlay_rect,
        sample_8x.grid_dimension,
        sample_8x.magnification,
    );
    assert!(
        panel_near_edge.max.x <= overlay_rect.max.x,
        "Loupe panel must flip left to stay inside overlay_rect"
    );
    assert!(
        panel_near_edge.max.y <= overlay_rect.max.y,
        "Loupe panel must flip up to stay inside overlay_rect"
    );
    assert_eq!(grid_near_edge.width(), 15.0 * 8.0);
    assert_eq!(grid_near_edge.height(), 15.0 * 8.0);
}

#[test]
fn dwm_extended_frame_bounds_and_magnetic_window_edge_snapping() {
    let virtual_desktop = VirtualDesktopBounds { min_x: 0, min_y: 0, max_x: 1920, max_y: 1080 };

    // Raw GetWindowRect includes 7px invisible Aero shadow borders on left/right/bottom
    let raw_bounds = VirtualDesktopBounds { min_x: 193, min_y: 100, max_x: 1007, max_y: 707 };
    // DWMWA_EXTENDED_FRAME_BOUNDS reports the true visible frame [200, 100, 1000, 700]
    let dwm_bounds = VirtualDesktopBounds { min_x: 200, min_y: 100, max_x: 1000, max_y: 700 };
    let resolved = DesktopTopology::resolve_dwm_visible_window_bounds(
        raw_bounds,
        Some(dwm_bounds),
        &virtual_desktop,
    )
    .expect("Visible DWM bounds must resolve");
    assert_eq!(
        resolved, dwm_bounds,
        "Window edge snapping must respect DWMWA_EXTENDED_FRAME_BOUNDS rather than Aero shadow bounds"
    );

    let targets = vec![
        WindowSnapTarget {
            hwnd_id: 1,
            title: "Topmost Studio Window".to_owned(),
            visible_bounds: resolved,
            raw_window_bounds: raw_bounds,
            z_order: 0,
        },
        WindowSnapTarget {
            hwnd_id: 2,
            title: "Background Terminal".to_owned(),
            visible_bounds: VirtualDesktopBounds {
                min_x: 400,
                min_y: 250,
                max_x: 1400,
                max_y: 900,
            },
            raw_window_bounds: VirtualDesktopBounds {
                min_x: 393,
                min_y: 250,
                max_x: 1407,
                max_y: 907,
            },
            z_order: 1,
        },
    ];

    // 1. Hover at (500, 300) overlaps both windows -> selects z_order 0 ("Topmost Studio Window")
    let hovered = DesktopTopology::find_hovered_window_snap_target(&targets, 500, 300)
        .expect("Point inside window must match");
    assert_eq!(hovered.hwnd_id, 1);

    // 2. Cursor at (194, 106) is within 12px of left edge (200) and top edge (100) -> snaps to (200, 100)
    let (snapped_pt, snap_x, snap_y) = DesktopTopology::snap_physical_point_to_window_edges(
        [194, 106],
        &targets,
        DEFAULT_WINDOW_SNAP_THRESHOLD_PX,
    );
    assert_eq!(snapped_pt, [200, 100]);
    assert_eq!(snap_x, Some(200));
    assert_eq!(snap_y, Some(100));

    // 3. Cursor far from edges (550, 400) does not snap
    let (unsnapped_pt, no_x, no_y) = DesktopTopology::snap_physical_point_to_window_edges(
        [550, 400],
        &targets,
        DEFAULT_WINDOW_SNAP_THRESHOLD_PX,
    );
    assert_eq!(unsnapped_pt, [550, 400]);
    assert_eq!(no_x, None);
    assert_eq!(no_y, None);
}

#[test]
fn single_window_frame_calculation_across_win32_uwp_and_frameless_windows() {
    let virtual_desktop = VirtualDesktopBounds { min_x: 0, min_y: 0, max_x: 2560, max_y: 1440 };
    let monitors = vec![MonitorDescriptor::new(1, "Primary QHD", true, [0, 0], [2560, 1440], 1.25)];

    // 1. Standard Win32 overlapped window: GetWindowRect has 7px left/right/bottom Aero shadow margins
    let win32_raw = VirtualDesktopBounds { min_x: 193, min_y: 100, max_x: 1007, max_y: 707 };
    let win32_dwm = VirtualDesktopBounds { min_x: 200, min_y: 100, max_x: 1000, max_y: 700 };
    let (vis_win32, margins_win32, kind_win32) = DesktopTopology::calculate_trimmed_window_frame(
        win32_raw,
        Some(win32_dwm),
        "Notepad",
        true,
        &virtual_desktop,
    )
    .expect("Standard Win32 frame must resolve");
    assert_eq!(vis_win32, win32_dwm);
    assert_eq!(vis_win32.width(), 800);
    assert_eq!(vis_win32.height(), 600);
    assert_eq!(margins_win32, AeroShadowTrimMargins { left: 7, top: 0, right: 7, bottom: 7 });
    assert!(margins_win32.has_shadow_margins());
    assert_eq!(margins_win32.total_horizontal_trim(), 14);
    assert_eq!(margins_win32.total_vertical_trim(), 7);
    assert_eq!(kind_win32, WindowFrameKind::StandardWin32);

    let crop_win32 = DesktopTopology::window_bounds_to_crop_region(
        &vis_win32,
        &virtual_desktop,
        [2560, 1440],
        &monitors,
    )
    .expect("Standard Win32 crop region must resolve");
    assert_eq!(
        crop_win32,
        CropRegion { x: 200, y: 100, width: 800, height: 600, monitor_id: Some(1) }
    );

    // 2. UWP ApplicationFrameWindow with DPI-scaled Aero shadow margins on all four sides
    let uwp_raw = VirtualDesktopBounds { min_x: 288, min_y: 142, max_x: 1312, max_y: 874 };
    let uwp_dwm = VirtualDesktopBounds { min_x: 300, min_y: 150, max_x: 1300, max_y: 860 };
    let (vis_uwp, margins_uwp, kind_uwp) = DesktopTopology::calculate_trimmed_window_frame(
        uwp_raw,
        Some(uwp_dwm),
        "ApplicationFrameWindow",
        true,
        &virtual_desktop,
    )
    .expect("UWP ApplicationFrameWindow must resolve");
    assert_eq!(vis_uwp, uwp_dwm);
    assert_eq!(vis_uwp.width(), 1000);
    assert_eq!(vis_uwp.height(), 710);
    assert_eq!(margins_uwp, AeroShadowTrimMargins { left: 12, top: 8, right: 12, bottom: 14 });
    assert_eq!(kind_uwp, WindowFrameKind::UwpApplicationFrame);

    // 3. Modern Frameless (custom CSD) window where raw bounds equal DWM visible bounds
    let frameless_bounds = VirtualDesktopBounds { min_x: 400, min_y: 220, max_x: 1400, max_y: 820 };
    let (vis_frameless, margins_frameless, kind_frameless) =
        DesktopTopology::calculate_trimmed_window_frame(
            frameless_bounds,
            Some(frameless_bounds),
            "Chrome_WidgetWin_1",
            false,
            &virtual_desktop,
        )
        .expect("Modern frameless window must resolve");
    assert_eq!(vis_frameless, frameless_bounds);
    assert!(margins_frameless.is_zero());
    assert_eq!(kind_frameless, WindowFrameKind::ModernFrameless);

    // 4. Verify non-goals: minimized (iconic) and DWM-cloaked windows are strictly rejected
    assert!(DesktopTopology::is_window_eligible_for_capture(
        true,
        false,
        0,
        "Active Studio Window"
    ));
    assert!(
        !DesktopTopology::is_window_eligible_for_capture(true, true, 0, "Minimized Window"),
        "Minimized (IsIconic) windows must never be captured"
    );
    assert!(
        !DesktopTopology::is_window_eligible_for_capture(
            true,
            false,
            1,
            "Suspended Cloaked UWP App"
        ),
        "Cloaked (DWMWA_CLOAKED != 0) windows must never be captured"
    );
    assert!(!DesktopTopology::is_window_eligible_for_capture(false, false, 0, "Hidden Window"));
    assert!(!DesktopTopology::is_window_eligible_for_capture(
        true,
        false,
        0,
        SNIP_OVERLAY_WINDOW_TITLE
    ));
}

#[test]
fn obscured_window_focus_promotion_and_shadow_trimmed_point_click_capture() {
    let vb = VirtualDesktopBounds { min_x: 0, min_y: 0, max_x: 200, max_y: 160 };
    let mon = MonitorDescriptor::new(1, "Test Display", true, [0, 0], [200, 160], 1.0);

    // Build a synthetic desktop image where:
    // - Background is dark gray (20, 20, 20)
    // - Aero shadow rim [33..127, 20..107] around Window #1 is bright red (250, 0, 0)
    // - Visible DWM client area [40..120, 20..100] of Window #1 is pure green (0, 220, 90)
    let mut pixels = vec![Color32::from_rgb(20, 20, 20); 200 * 160];
    for y in 20..107 {
        for x in 33..127 {
            pixels[y * 200 + x] = Color32::from_rgb(250, 0, 0);
        }
    }
    for y in 20..100 {
        for x in 40..120 {
            pixels[y * 200 + x] = Color32::from_rgb(0, 220, 90);
        }
    }

    let win_front = WindowSnapTarget {
        hwnd_id: 0x2001,
        title: "Foreground Inspector".to_owned(),
        visible_bounds: VirtualDesktopBounds { min_x: 40, min_y: 20, max_x: 120, max_y: 100 },
        raw_window_bounds: VirtualDesktopBounds { min_x: 33, min_y: 20, max_x: 127, max_y: 107 },
        z_order: 0,
    };

    // Window #2 is behind Window #1 (z_order = 1) and spatially overlapped by Window #1
    let win_obscured = WindowSnapTarget {
        hwnd_id: 0x2002,
        title: "Obscured UWP Terminal (ApplicationFrameWindow)".to_owned(),
        visible_bounds: VirtualDesktopBounds { min_x: 60, min_y: 40, max_x: 180, max_y: 140 },
        raw_window_bounds: VirtualDesktopBounds { min_x: 52, min_y: 34, max_x: 188, max_y: 148 },
        z_order: 1,
    };

    let targets = vec![win_front.clone(), win_obscured.clone()];
    assert!(!DesktopTopology::is_window_obscured_by_higher_z(&win_front, &targets));
    assert!(
        DesktopTopology::is_window_obscured_by_higher_z(&win_obscured, &targets),
        "Window #2 overlapped by z_order 0 window must be detected as obscured"
    );

    let snapshot = FrozenDesktopSnapshot {
        captured_at_seq: 1,
        virtual_bounds: vb,
        monitors: vec![mon],
        window_targets: targets,
        image: ColorImage { size: [200, 160], source_size: Vec2::new(200.0, 160.0), pixels },
        pre_enumeration_freeze: true,
    };

    // 1. Point-and-click on the 7px Aero shadow rim at (35, 50) -> selects Window #1 and trims out ALL red Aero shadow pixels
    let mut overlay = SnipOverlayState::default();
    overlay.begin_session_with_snapshot(
        SnipSelectionPurpose::StandardSnip,
        snapshot.clone(),
        CaptureRoutingTarget::AnnotateInStudio,
    );
    let overlay_rect = Rect::from_min_size(Pos2::ZERO, vec2(200.0, 160.0));
    let outcome = overlay
        .capture_window_at_overlay_pos(Pos2::new(35.0, 50.0), overlay_rect)
        .expect("Point-and-click window capture must succeed");
    match outcome {
        SnipOverlayOutcome::Committed { cropped_image, region, .. } => {
            assert_eq!(region.x, 40);
            assert_eq!(region.y, 20);
            assert_eq!(region.width, 80);
            assert_eq!(region.height, 80);
            assert_eq!(cropped_image.size, [80, 80]);
            assert!(
                cropped_image.pixels.iter().all(|&px| px == Color32::from_rgb(0, 220, 90)),
                "Captured window image must contain strictly visible client/frame pixels with zero red Aero drop-shadow bleed"
            );
        }
        other => panic!("Expected Committed outcome, got {other:?}"),
    }
    let receipt_1 = overlay.last_window_capture_receipt.as_ref().expect("Receipt must be recorded");
    assert_eq!(receipt_1.hwnd_id, 0x2001);
    assert_eq!(
        receipt_1.shadow_trim_margins,
        AeroShadowTrimMargins { left: 7, top: 0, right: 7, bottom: 7 }
    );
    assert!(!receipt_1.was_obscured);
    assert!(!receipt_1.brought_to_focus);

    // 2. Capture obscured Window #2 -> promotes to focus (z_order = 0) and trims UWP Aero shadows
    overlay.begin_session_with_snapshot(
        SnipSelectionPurpose::StandardSnip,
        snapshot,
        CaptureRoutingTarget::AnnotateInStudio,
    );
    let outcome_2 = overlay
        .capture_single_window_by_hwnd(0x2002)
        .expect("Capturing obscured window must succeed");
    match outcome_2 {
        SnipOverlayOutcome::Committed { cropped_image, region, .. } => {
            assert_eq!(region.x, 60);
            assert_eq!(region.y, 40);
            assert_eq!(region.width, 120);
            assert_eq!(region.height, 100);
            assert_eq!(cropped_image.size, [120, 100]);
        }
        other => panic!("Expected Committed outcome, got {other:?}"),
    }
    let receipt_2 = overlay
        .last_window_capture_receipt
        .as_ref()
        .expect("Receipt for obscured window must be recorded");
    assert_eq!(receipt_2.hwnd_id, 0x2002);
    assert_eq!(receipt_2.frame_kind, WindowFrameKind::UwpApplicationFrame);
    assert!(
        receipt_2.was_obscured && receipt_2.brought_to_focus,
        "Obscured target window must be marked was_obscured and brought_to_focus"
    );
    assert_eq!(
        overlay.hovered_window_target.as_ref().unwrap().z_order,
        0,
        "Promoted window must hold z_order 0 after focus promotion"
    );
}

#[test]
fn scrolling_window_inner_strip_correlation_masks_rightmost_20px_scrollbar() {
    let cfg = ScrollingCaptureConfig::default();
    assert_eq!(cfg.effective_right_scrollbar_mask_px(), SCROLLBAR_RIGHT_MASK_PX);
    assert!(!cfg.direction.supports_horizontal_2d_grid());

    // Synthesize a 160x360 tall document and extract 160x120 viewport slices scrolled by 45px per step
    // with an animated, high-contrast moving scrollbar thumb in the rightmost 20px [140..160).
    let full_doc = ScrollCaptureEngine::synthesize_scrollable_document_image(160, 360);
    let slices =
        ScrollCaptureEngine::synthesize_scrollable_document_slices(&full_doc, 120, 45, 8, true);
    assert!(slices.len() >= 5);

    // Verify that the rightmost 20px scrollbar column differs between slice 0 and slice 1,
    // yet inner-strip correlation masks [140..160) and detects exact delta_y_px == 45 with 0.0 MAD.
    let m01 = ScrollCaptureEngine::compute_inner_strip_displacement(&slices[0], &slices[1], &cfg)
        .expect("Inner-strip correlation must succeed")
        .expect("Valid anchor match expected");
    assert_eq!(m01.inner_x_end, 160 - SCROLLBAR_RIGHT_MASK_PX);
    assert_eq!(m01.delta_y_px, 45);
    assert_eq!(m01.mean_abs_diff, 0.0);

    //Verify synthetic Win32 WM_MOUSEWHEEL parameter encoding for 3 downward wheel ticks (-360 delta)
    let wheel_rcpt =
        ScrollCaptureEngine::dispatch_synthetic_mouse_wheel_ticks(0x1001, [500, 340], 3);
    assert_eq!(wheel_rcpt.wheel_ticks, 3);
    assert_eq!(wheel_rcpt.wheel_delta, -3 * WIN32_WHEEL_DELTA);
    assert_ne!(wheel_rcpt.wm_mousewheel_wparam, 0);
}

#[test]
fn scrolling_window_stitch_continuity_end_of_scroll_and_memory_height_bounds() {
    let width = 140u32;
    let total_height = 340u32;
    let viewport_height = 120u32;
    let scroll_step = 55u32;
    let full_doc = ScrollCaptureEngine::synthesize_scrollable_document_image(width, total_height);

    // Extract scrolled slices with moving 20px scrollbar thumb, plus a duplicate bottom slice
    // simulating the scrollbar hitting the bottom of the document (delta_y == 0 -> EndOfScrollReached).
    let mut slices = ScrollCaptureEngine::synthesize_scrollable_document_slices(
        &full_doc,
        viewport_height,
        scroll_step,
        10,
        true,
    );
    let last_slice = slices.last().unwrap().clone();
    slices.push(last_slice);

    let cfg = ScrollingCaptureConfig::default();
    let (stitched, receipt) =
        ScrollCaptureEngine::stitch_scrolling_slices(&slices, &cfg, Some(0x1001))
            .expect("Scrolling slice stitching must succeed");

    assert_eq!(stitched.size, [width as usize, total_height as usize]);
    assert_eq!(receipt.stitched_size, [width, total_height]);
    assert_eq!(receipt.rightmost_scrollbar_mask_px, SCROLLBAR_RIGHT_MASK_PX);
    assert_eq!(receipt.termination_reason, StitchTerminationReason::EndOfScrollReached);
    assert!(!receipt.memory_bounded_clamped);
    assert_eq!(receipt.step_displacements_px, vec![55, 55, 55, 55, 0]);

    // Verify 100% pixel-for-pixel continuity across the entire stitched inner document [0..width-20)
    let inner_w = (width - SCROLLBAR_RIGHT_MASK_PX) as usize;
    for y in 0..(total_height as usize) {
        let row_offset = y * (width as usize);
        assert_eq!(
            &stitched.pixels[row_offset..row_offset + inner_w],
            &full_doc.pixels[row_offset..row_offset + inner_w],
            "Stitched bitmap inner content diverged from ground-truth document at row {y}"
        );
    }

    // Verify Maximum stitch height is memory-bounded (test both max_stitch_height_px and max_stitch_bytes)
    let height_bounded_cfg =
        ScrollingCaptureConfig { max_stitch_height_px: 210, ..Default::default() };
    let (clamped_img, clamped_rcpt) =
        ScrollCaptureEngine::stitch_scrolling_slices(&slices, &height_bounded_cfg, Some(0x1001))
            .expect("Height-bounded stitch must succeed");
    assert_eq!(clamped_img.size, [width as usize, 210]);
    assert!(clamped_rcpt.memory_bounded_clamped);
    assert_eq!(clamped_rcpt.termination_reason, StitchTerminationReason::MaxStitchHeightBounded);

    // 180 rows * 140 px * 4 bytes/px = 100_800 bytes
    let mem_bounded_cfg = ScrollingCaptureConfig {
        max_stitch_bytes: 180 * (width as usize) * 4,
        ..Default::default()
    };
    let (mem_img, mem_rcpt) =
        ScrollCaptureEngine::stitch_scrolling_slices(&slices, &mem_bounded_cfg, Some(0x1001))
            .expect("Memory-bounded stitch must succeed");
    assert_eq!(mem_img.size, [width as usize, 180]);
    assert!(mem_rcpt.memory_bounded_clamped);
    assert!(mem_rcpt.stitched_bytes <= mem_bounded_cfg.max_stitch_bytes);
    assert_eq!(mem_rcpt.termination_reason, StitchTerminationReason::MaxStitchMemoryBounded);
}

#[test]
fn win32_os_hotkey_registration_all_modes_shift_inversion_modal_suspension_and_unregistration() {
    let mut daemon = GlobalHotkeyDaemon::default();
    assert_eq!(daemon.status, DaemonLifecycleStatus::RunningResident);
    assert!(daemon.os_hotkeys_registered);

    let bindings = &daemon.registered_bindings;
    assert!(
        bindings.len() >= 9,
        "All 5 base capture chords and Shift-inverted variants must be bound"
    );
    assert!(
        bindings.iter().all(|b| (b.win32_modifiers & WIN32_MOD_NOREPEAT) != 0),
        "Every Win32 hotkey binding must include MOD_NOREPEAT (0x4000)"
    );

    // 1. Verify VK and WM_HOTKEY lParam round-trip encoding/decoding
    let f9_chord = parse_and_normalize_hotkey("Shift+F9").unwrap();
    let mods = encode_win32_hotkey_modifiers(&f9_chord, true);
    let vk = hotkey_key_to_win32_vk(&f9_chord.key).unwrap();
    assert_eq!(vk, 0x78); // VK_F9
    assert_ne!(mods & WIN32_MOD_SHIFT, 0);
    assert_ne!(mods & WIN32_MOD_NOREPEAT, 0);
    let lparam = encode_win32_wm_hotkey_lparam(&f9_chord).unwrap();
    let decoded = decode_win32_wm_hotkey_lparam(lparam).expect("decode WM_HOTKEY lParam");
    assert_eq!(decoded, f9_chord);

    // 2. Dispatch all 5 capture modes + Shift-inverted variants via Win32 WM_HOTKEY messages
    let f9_base = parse_and_normalize_hotkey("F9").unwrap();
    let ev_region = daemon
        .handle_win32_wm_hotkey(0, encode_win32_wm_hotkey_lparam(&f9_base).unwrap())
        .expect("WM_HOTKEY for F9 must trigger RegionSnip");
    assert_eq!(ev_region.mode, CaptureMode::RegionSnip);
    assert_eq!(ev_region.routing_target, CaptureRoutingTarget::AnnotateInStudio);

    let ev_region_shift = daemon
        .handle_win32_wm_hotkey(0, encode_win32_wm_hotkey_lparam(&f9_chord).unwrap())
        .expect("WM_HOTKEY for Shift+F9 must trigger Shift-inverted RegionSnip");
    assert_eq!(ev_region_shift.mode, CaptureMode::RegionSnip);
    assert_eq!(ev_region_shift.routing_target, CaptureRoutingTarget::QuickCopyClipboard);

    let win_chord = parse_and_normalize_hotkey("Alt+F9").unwrap();
    let ev_window = daemon
        .handle_win32_wm_hotkey(0, encode_win32_wm_hotkey_lparam(&win_chord).unwrap())
        .expect("WM_HOTKEY for Alt+F9 must trigger SingleWindow");
    assert_eq!(ev_window.mode, CaptureMode::SingleWindow);
    assert_eq!(ev_window.routing_target, CaptureRoutingTarget::AnnotateInStudio);

    let win_shift_chord = parse_and_normalize_hotkey("Alt+Shift+F9").unwrap();
    let ev_window_shift = daemon
        .handle_win32_wm_hotkey(0, encode_win32_wm_hotkey_lparam(&win_shift_chord).unwrap())
        .expect("WM_HOTKEY for Alt+Shift+F9 must trigger Shift-inverted SingleWindow");
    assert_eq!(ev_window_shift.mode, CaptureMode::SingleWindow);
    assert_eq!(ev_window_shift.routing_target, CaptureRoutingTarget::QuickCopyClipboard);

    let scroll_chord = parse_and_normalize_hotkey("Ctrl+Shift+F9").unwrap();
    let ev_scroll = daemon
        .handle_win32_wm_hotkey(0, encode_win32_wm_hotkey_lparam(&scroll_chord).unwrap())
        .expect("WM_HOTKEY for Ctrl+Shift+F9 must trigger ScrollingWindow");
    assert_eq!(ev_scroll.mode, CaptureMode::ScrollingWindow);

    let full_chord = parse_and_normalize_hotkey("PrintScreen").unwrap();
    let ev_full = daemon
        .handle_win32_wm_hotkey(0, encode_win32_wm_hotkey_lparam(&full_chord).unwrap())
        .expect("WM_HOTKEY for PrintScreen must trigger FullscreenSnip");
    assert_eq!(ev_full.mode, CaptureMode::FullscreenSnip);

    let mon_chord = parse_and_normalize_hotkey("F10").unwrap();
    let ev_mon = daemon
        .handle_win32_wm_hotkey(0, encode_win32_wm_hotkey_lparam(&mon_chord).unwrap())
        .expect("WM_HOTKEY for F10 must trigger ActiveMonitorSnip");
    assert_eq!(ev_mon.mode, CaptureMode::ActiveMonitorSnip);

    // Also verify queuing OS hotkeys and draining via poll_pending_events
    daemon.queue_os_hotkey_str("F9").unwrap();
    daemon.queue_os_hotkey_str("Shift+F9").unwrap();
    let drained = daemon.poll_pending_events();
    assert_eq!(drained.len(), 2);
    assert!(daemon.poll_pending_events().is_empty());

    // 3. Modal hook suspension blocks OS WM_HOTKEY and queued OS chords
    daemon.set_modal_suspension(true);
    assert_eq!(daemon.status, DaemonLifecycleStatus::SuspendedForModal);
    assert!(
        daemon
            .handle_win32_wm_hotkey(0, encode_win32_wm_hotkey_lparam(&f9_base).unwrap())
            .is_none(),
        "Modal suspension must suppress WM_HOTKEY dispatch"
    );
    daemon.queue_os_hotkey_str("F9").unwrap();
    assert!(
        daemon.poll_pending_events().is_empty(),
        "Queued OS hotkeys must not fire while suspended for modal"
    );
    daemon.set_modal_suspension(false);

    // 4. Clean OS hotkey unregistration on stop()
    let unreg_receipt = daemon.unregister_os_hotkeys();
    assert_eq!(unreg_receipt.registered_count, 0);
    assert!(
        unreg_receipt.unregistered_count >= 9,
        "UnregisterHotKey must clean up all registered hotkey IDs"
    );
    assert!(!daemon.os_hotkeys_registered);
    daemon.stop();
    assert_eq!(daemon.status, DaemonLifecycleStatus::Stopped);
}

#[test]
fn feat007_hotkey_capture_keeps_soulsnip_window_in_background_before_and_during_snip() {
    // 1. / wake_minimized_soulsnip_window_if_needed never restores or focuses the main window
    assert!(
        !Win32StudioWindowController::wake_minimized_window_if_needed(),
        "Hotkey trigger must never restore or foreground the main SoulSnip window before or during snip"
    );

    // 2. Verify hotkey trigger acquires t=0 FrozenDesktopSnapshot with pre_enumeration_freeze == true
    let monitors = DesktopTopology::default_workstation_monitors();
    let mut daemon = GlobalHotkeyDaemon::new(HotkeyDaemonConfig::default(), monitors.clone());
    daemon.queue_os_hotkey_str("F9").expect("queue F9");
    let events = daemon.poll_pending_events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].mode, CaptureMode::RegionSnip);
    assert_eq!(events[0].routing_target, CaptureRoutingTarget::AnnotateInStudio);

    let mut overlay = SnipOverlayState::default();
    overlay.begin_session(SnipSelectionPurpose::StandardSnip, &monitors, events[0].routing_target);
    assert!(overlay.is_active());
    match &overlay.phase {
        SnipOverlayPhase::Selecting { snapshot, .. } => {
            assert!(
                snapshot.pre_enumeration_freeze,
                "FrozenDesktopSnapshot must be acquired at t=0 prior to any window state change"
            );
        }
        SnipOverlayPhase::Inactive => panic!("Expected active SnipOverlayPhase::Selecting"),
    }

    // 3. Verify interactive snip overlay, magnifier loupe, and window auto-snap continue to work while main window is backgrounded
    let overlay_rect = Rect::from_min_size(Pos2::ZERO, vec2(1920.0, 1080.0));
    overlay.last_overlay_rect = Some(overlay_rect);
    assert!(overlay.begin_drag(Pos2::new(120.0, 140.0)));
    assert!(overlay.update_drag(Pos2::new(420.0, 360.0), overlay_rect));
    assert!(overlay.last_loupe_sample.is_some());
    assert!(overlay.last_snapped_cursor.is_some());
}

#[test]
fn fix007_sticky_footer_and_left_sidebar_scrolling_stitch_plus_window_eligibility_and_scroll_point()
{
    // 1. SoulSnip and desktop shell windows are excluded from capture targets
    let valid_rect = VirtualDesktopBounds { min_x: 100, min_y: 100, max_x: 900, max_y: 700 };
    assert!(!DesktopTopology::is_window_eligible_for_capture(
        true,
        false,
        0,
        "SoulSnip - Annotation Studio",
    ));
    assert!(!DesktopTopology::is_window_eligible_for_capture(true, false, 0, "Program Manager",));
    assert!(!DesktopTopology::is_window_eligible_for_capture(
        true,
        false,
        0,
        "Windows Input Experience",
    ));
    assert!(DesktopTopology::is_window_eligible_for_capture(true, false, 0, "Mozilla Firefox",));

    // 2. resolve_scroll_target_point preserves interior cursor and falls back to center when on titlebar/outside
    assert_eq!(
        ScrollCaptureEngine::resolve_scroll_target_point(&valid_rect, Some([320, 260])),
        [320, 260],
        "Interior cursor point must be preserved so nested scrollable panes receive wheel input"
    );
    assert_eq!(
        ScrollCaptureEngine::resolve_scroll_target_point(&valid_rect, Some([320, 110])),
        [500, 400],
        "Cursor on top titlebar must fall back to client center"
    );
    assert_eq!(
        ScrollCaptureEngine::resolve_scroll_target_point(&valid_rect, Some([25, 25])),
        [500, 400],
        "Cursor outside window bounds must fall back to client center"
    );

    // 3. / Sticky bottom status bar (36px) + stationary left sidebar (48px)
    // + moving right scrollbar thumb (20px) correlates accurately and overwrites interior footer seams.
    let width = 160usize;
    let height = 220usize;
    let header_h = 28usize;
    let footer_h = 36usize;
    let left_sidebar_w = 48usize;
    let scrollbar_w = 20usize;
    let step_dy = 32usize;

    let make_sticky_window_slice = |scroll_offset: usize, thumb_y: usize| -> ColorImage {
        let mut pixels = vec![Color32::BLACK; width * height];
        for y in 0..height {
            for x in 0..width {
                let color = if y < header_h {
                    // Stationary top ribbon/tab bar
                    Color32::from_rgb(35, 39, 46)
                } else if y >= height - footer_h {
                    // Stationary bottom status bar / sticky footer (>= 28px tall)
                    Color32::from_rgb(28, 110, 164)
                } else if x < left_sidebar_w {
                    // Stationary left navigation sidebar
                    Color32::from_rgb(42, 46, 54)
                } else if x >= width - scrollbar_w {
                    // Right scrollbar track with moving thumb
                    if y >= thumb_y && y < thumb_y + 24 {
                        Color32::from_rgb(190, 195, 205)
                    } else {
                        Color32::from_rgb(24, 26, 31)
                    }
                } else {
                    // Scrollable main content pane with unique horizontal text-like bands
                    let doc_y = y + scroll_offset;
                    let r = ((doc_y * 37 + x * 5) % 251) as u8;
                    let g = ((doc_y * 73 + x * 11) % 241) as u8;
                    let b = ((doc_y * 19 + ((doc_y / 6) * 53)) % 239) as u8;
                    Color32::from_rgb(r, g, b)
                };
                pixels[y * width + x] = color;
            }
        }
        ColorImage {
            size: [width, height],
            source_size: egui::Vec2::new(width as f32, height as f32),
            pixels,
        }
    };

    let slice_0 = make_sticky_window_slice(0, 34);
    let slice_1 = make_sticky_window_slice(step_dy, 62);
    let slice_2 = make_sticky_window_slice(step_dy * 2, 90);
    let slice_3_duplicate = make_sticky_window_slice(step_dy * 2, 90);

    let config = ScrollingCaptureConfig::default();
    let corr = ScrollCaptureEngine::compute_inner_strip_displacement(&slice_0, &slice_1, &config)
        .expect("compute_inner_strip_displacement should not error")
        .expect("Sticky-footer + left-sidebar slice pair must correlate cleanly");
    assert_eq!(
        corr.delta_y_px, step_dy as u32,
        "Correlation must step above the 36px sticky footer and recover the exact 32px scroll delta"
    );
    assert!(
        corr.anchor_y_in_prev + corr.strip_height_px <= (height - footer_h) as u32,
        "Selected anchor strip must lie above the stationary 36px bottom footer"
    );

    let (stitched_image, receipt) = ScrollCaptureEngine::stitch_scrolling_slices(
        &[slice_0, slice_1, slice_2, slice_3_duplicate],
        &config,
        Some(0xBEEF),
    )
    .expect("Stitching sticky-footer slices must succeed");

    assert_eq!(receipt.slices_stitched, 3);
    assert_eq!(receipt.termination_reason, StitchTerminationReason::EndOfScrollReached);
    assert_eq!(stitched_image.size, [width, height + step_dy * 2]);

    // Verify that the interior row where slice_0's footer originally sat (y = height - footer_h + 10 = 194)
    // was overwritten by scrolled document content rather than retaining the blue status bar color.
    let interior_row = height - footer_h + 10;
    let content_x = left_sidebar_w + 25;
    let interior_pixel = stitched_image.pixels[interior_row * width + content_x];
    assert_ne!(
        interior_pixel,
        Color32::from_rgb(28, 110, 164),
        "Previous slice's stationary bottom footer must be overwritten at the interior stitch seam"
    );

    // And the final bottom rows of the stitched output still preserve the bottom status bar.
    let final_footer_pixel =
        stitched_image.pixels[(stitched_image.size[1] - 4) * width + content_x];
    assert_eq!(
        final_footer_pixel,
        Color32::from_rgb(28, 110, 164),
        "Final bottom footer must remain intact at the very end of the stitched image"
    );

    // 4. Verify textured stationary left sidebar cannot override true right-pane scroll displacement
    // even when full-width MAD at a false displacement would fall below threshold.
    let make_textured_sidebar_slice = |scroll_offset: usize| -> ColorImage {
        let mut pixels = vec![Color32::BLACK; width * height];
        for y in 0..height {
            for x in 0..width {
                let color = if x < left_sidebar_w {
                    // High-contrast vertical texture in stationary left sidebar that repeats every 100px
                    let v = (((y % 100) * 197) % 255) as u8;
                    Color32::from_rgb(v, v.wrapping_mul(3), 255 - v)
                } else if x >= width - scrollbar_w {
                    Color32::from_rgb(24, 26, 31)
                } else {
                    // Subtle scrollable content pane (within 10 RGB units of baseline except at exact match)
                    let doc_y = y + scroll_offset;
                    let r = 120u8.wrapping_add(((doc_y * 13 + x) % 9) as u8);
                    let g = 120u8.wrapping_add(((doc_y * 29 + x * 3) % 9) as u8);
                    let b = 120u8.wrapping_add(((doc_y * 47 + ((doc_y / 4) * 7)) % 9) as u8);
                    Color32::from_rgb(r, g, b)
                };
                pixels[y * width + x] = color;
            }
        }
        ColorImage {
            size: [width, height],
            source_size: egui::Vec2::new(width as f32, height as f32),
            pixels,
        }
    };
    let tex_prev = make_textured_sidebar_slice(0);
    let tex_next = make_textured_sidebar_slice(32);
    let tex_corr =
        ScrollCaptureEngine::compute_inner_strip_displacement(&tex_prev, &tex_next, &config)
            .expect("textured sidebar correlation should not error")
            .expect("textured sidebar slice pair must correlate");
    assert_eq!(
        tex_corr.delta_y_px, 32,
        "Right content pane displacement (32px) must win over any false stationary-sidebar periodic match"
    );
}

#[test]
fn feat008_bidirectional_backtracking_static_chrome_and_floating_badge_removal() {
    // Direct Rust port of `test_scrolling_reproduction.py` Test 1:
    // - 200x420 ground-truth document with white background (RGB 252,252,254) and 16 distinct
    //   horizontal content blocks
    // - 200x160 viewport with 16px static top header, 8px static bottom border, 10px moving
    //   scrollbar thumb on the right, and a stationary red corner widget at [w-40..w-20, 75..95]
    // - Scroll sequence: down (0 -> 60 -> 120), up (60 -> 0), then down to bottom (70 -> 140 -> 210)
    let w = 200usize;
    let doc_h = 420usize;
    let vp_h = 160usize;
    let header_h = 16usize;
    let footer_h = 8usize;
    let scroll_body_h = vp_h - header_h - footer_h; // 136px
    let bg = Color32::from_rgb(252, 252, 254);

    let mut doc_pixels = vec![bg; w * doc_h];
    for i in 0..16usize {
        let y0 = 12 + i * 24;
        let bar_color = Color32::from_rgb(
            (30 + (i * 47) % 180) as u8,
            (50 + (i * 83) % 160) as u8,
            (70 + (i * 29) % 150) as u8,
        );
        let bar_w = 50 + (i * 23) % 90;
        for r in 0..3usize {
            for x in 18..(18 + bar_w).min(w - 25) {
                doc_pixels[(y0 + r) * w + x] = bar_color;
            }
        }
        for t in 0..8usize {
            let tx = 20 + t * 14 + (i % 3) * 3;
            for r in 5..9usize {
                for x in tx..(tx + 9).min(w - 25) {
                    doc_pixels[(y0 + r) * w + x] = Color32::from_rgb(40, 42, 48);
                }
            }
        }
    }

    let header_color = Color32::from_rgb(35, 38, 46);
    let footer_color = Color32::from_rgb(220, 222, 228);
    let widget_red = Color32::from_rgb(230, 50, 50);

    let scroll_positions = [0usize, 60, 120, 60, 0, 70, 140, 210];
    let mut slices = Vec::with_capacity(scroll_positions.len());

    for &sy in &scroll_positions {
        let mut pixels = vec![bg; w * vp_h];
        for y in 0..header_h {
            for x in 0..w {
                pixels[y * w + x] = header_color;
            }
        }
        for x in 12..100 {
            pixels[6 * w + x] = Color32::from_rgb(200, 205, 215);
            pixels[7 * w + x] = Color32::from_rgb(200, 205, 215);
        }
        for r in 0..scroll_body_h {
            let dst_y = header_h + r;
            let src_y = sy + r;
            pixels[dst_y * w..(dst_y + 1) * w]
                .copy_from_slice(&doc_pixels[src_y * w..(src_y + 1) * w]);
        }
        for y in (vp_h - footer_h)..vp_h {
            for x in 0..w {
                pixels[y * w + x] = footer_color;
            }
        }
        // Moving scrollbar thumb on right edge [w-10..w)
        let sb_y = header_h + ((sy as f32 / 210.0) * (scroll_body_h - 24) as f32) as usize;
        for y in sb_y..(sb_y + 24).min(vp_h - footer_h) {
            for x in (w - 10)..w {
                pixels[y * w + x] = Color32::from_rgb(160, 164, 172);
            }
        }
        // Stationary floating corner widget at [w-40..w-20, 75..95)
        for y in 75..95 {
            for x in (w - 40)..(w - 20) {
                pixels[y * w + x] = widget_red;
            }
        }
        slices.push(ColorImage {
            size: [w, vp_h],
            source_size: Vec2::new(w as f32, vp_h as f32),
            pixels,
        });
    }

    let (top_static, bottom_static) = ScrollCaptureEngine::detect_static_top_bottom_rows(&slices);
    assert_eq!(top_static, header_h);
    assert_eq!(bottom_static, footer_h);

    let cfg = ScrollingCaptureConfig::default();
    let (stitched, receipt) =
        ScrollCaptureEngine::stitch_scrolling_slices(&slices, &cfg, Some(0x1001))
            .expect("stitch must succeed");

    let expected_body_h = 210 + scroll_body_h; // 346px
    let expected_total_h = header_h + expected_body_h + footer_h; // 370px
    assert_eq!(stitched.size, [w, expected_total_h]);
    assert_eq!(receipt.slices_captured, slices.len());

    // Compare stitched body [header_h..header_h+expected_body_h, 0..w-45] against ground truth
    let mut diff_sum: u64 = 0;
    let mut sample_cnt: u64 = 0;
    for r in 0..expected_body_h {
        let st_row = (header_h + r) * w;
        let gt_row = r * w;
        for x in 0..(w - 45) {
            let sp = stitched.pixels[st_row + x];
            let gp = doc_pixels[gt_row + x];
            diff_sum += (sp.r() as i32 - gp.r() as i32).unsigned_abs() as u64;
            diff_sum += (sp.g() as i32 - gp.g() as i32).unsigned_abs() as u64;
            diff_sum += (sp.b() as i32 - gp.b() as i32).unsigned_abs() as u64;
            sample_cnt += 3;
        }
    }
    let global_mae = diff_sum as f32 / sample_cnt as f32;
    assert!(
        global_mae <= 0.5,
        "Stitched body MAE ({global_mae}) must be <= 0.5 against ground-truth document"
    );

    // Verify stationary red corner widget was masked and replaced across intermediate rows
    let mut red_artifacts = 0usize;
    for y in header_h..(expected_total_h - vp_h) {
        for x in (w - 40)..(w - 20) {
            let p = stitched.pixels[y * w + x];
            if p.r() > 200 && p.g() < 80 && p.b() < 80 {
                red_artifacts += 1;
            }
        }
    }
    assert_eq!(
        red_artifacts, 0,
        "Stationary floating corner widget must be completely masked from intermediate rows"
    );
}

#[test]
fn feat008_widget_interior_white_glyph_preserves_clean_document_text_and_disjoint_slices_fail_closed()
 {
    // Port of `test_scrolling_reproduction.py` Test 2 & Test 3:
    // 1. Disjoint uncorrelated slices fail closed (`NoAnchorCorrelation` / `Err` in strict mode).
    let w = 200usize;
    let vp_h = 160usize;
    let bg = Color32::from_rgb(252, 252, 254);

    let mut s_a = vec![bg; w * vp_h];
    let mut s_b = vec![bg; w * vp_h];
    for x in 20..120 {
        for y in 30..36 {
            s_a[y * w + x] = Color32::from_rgb(200, 40, 40);
        }
        for y in 110..118 {
            s_b[y * w + x] = Color32::from_rgb(30, 180, 90);
        }
    }
    let img_a =
        ColorImage { size: [w, vp_h], source_size: Vec2::new(w as f32, vp_h as f32), pixels: s_a };
    let img_b =
        ColorImage { size: [w, vp_h], source_size: Vec2::new(w as f32, vp_h as f32), pixels: s_b };
    let cfg = ScrollingCaptureConfig::default();
    assert!(
        ScrollCaptureEngine::stitch_scrolling_slices_strict(
            &[img_a.clone(), img_b.clone()],
            &cfg,
            None
        )
        .is_err(),
        "Strict global stitcher must reject completely disjoint non-overlapping slices"
    );
    let (_, non_strict_rcpt) =
        ScrollCaptureEngine::stitch_scrolling_slices(&[img_a, img_b], &cfg, None)
            .expect("non-strict fallback");
    assert_eq!(non_strict_rcpt.termination_reason, StitchTerminationReason::NoAnchorCorrelation);

    // 2. Stationary floating widget containing a white interior glyph at [w-58..w-28, 70..100]
    //    must not overwrite clean black document text at x = 150.
    let doc_h = 340usize;
    let mut doc_pixels = vec![bg; w * doc_h];
    for i in 0..12usize {
        let y0 = 16 + i * 24;
        let left_bar_color = Color32::from_rgb(
            (25 + (i * 53) % 180) as u8,
            (40 + (i * 79) % 160) as u8,
            (60 + (i * 37) % 150) as u8,
        );
        let left_bar_end = 45 + (i * 19) % 65;
        for r in 0..6usize {
            for x in 18..left_bar_end {
                doc_pixels[(y0 + r) * w + x] = left_bar_color;
            }
            for x in 140..165 {
                doc_pixels[(y0 + r) * w + x] = Color32::from_rgb(25, 28, 35);
            }
        }
    }

    let mut widget_slices = Vec::new();
    for sy in [0usize, 65, 130] {
        let mut pixels = doc_pixels[sy * w..(sy + vp_h) * w].to_vec();
        // Red widget border [w-58..w-28, 70..100] with white interior glyph [w-52..w-34, 76..94]
        for y in 70..100 {
            for x in (w - 58)..(w - 28) {
                pixels[y * w + x] = Color32::from_rgb(220, 45, 45);
            }
        }
        for y in 76..94 {
            for x in (w - 52)..(w - 34) {
                pixels[y * w + x] = bg;
            }
        }
        widget_slices.push(ColorImage {
            size: [w, vp_h],
            source_size: Vec2::new(w as f32, vp_h as f32),
            pixels,
        });
    }

    let (stitched_w, _) = ScrollCaptureEngine::stitch_scrolling_slices(&widget_slices, &cfg, None)
        .expect("widget stitch");
    for i in [3usize, 4, 5, 6] {
        let y0 = 16 + i * 24;
        let p = stitched_w.pixels[(y0 + 2) * w + 150];
        assert!(
            p.r() < 60 && p.g() < 60 && p.b() < 60,
            "Text bar {i} at x=150 was overwritten by white widget interior: {p:?}"
        );
    }
}

#[test]
fn feat008_interactive_scroll_capture_area_selection_window_inset_and_hollow_frame_geometry() {
    let monitors = DesktopTopology::default_workstation_monitors();
    let vb = DesktopTopology::compute_virtual_desktop_bounds(&monitors);

    // 1. Verify automatic window client inset (wx + 8, wy + 36, ww - 16, wh - 44) matching SoulSnip.ahk:2450
    let win_bounds = VirtualDesktopBounds { min_x: 100, min_y: 80, max_x: 900, max_y: 680 };
    let inset = ScrollCaptureEngine::compute_scroll_capture_window_inset_bounds(&win_bounds, &vb);
    assert_eq!(inset.min_x, 108);
    assert_eq!(inset.min_y, 116);
    assert_eq!(inset.width(), 800 - 16);
    assert_eq!(inset.height(), 600 - 44);

    // 2. Verify hollow cyan scroll frame bars and status banner never intersect capture_bounds
    let geom = ScrollCaptureEngine::compute_hollow_scroll_frame_geometry(&inset, &vb);
    assert!(!DesktopTopology::bounds_intersect(&geom.top_bar, &inset));
    assert!(!DesktopTopology::bounds_intersect(&geom.bottom_bar, &inset));
    assert!(!DesktopTopology::bounds_intersect(&geom.left_bar, &inset));
    assert!(!DesktopTopology::bounds_intersect(&geom.right_bar, &inset));
    assert!(!DesktopTopology::bounds_intersect(&geom.banner_bounds, &inset));
    assert!(
        ScrollCaptureEngine::format_manual_scroll_capture_banner_text(3)
            .contains("Manual Scroll Capture Active (3 slices)")
    );

    // 3. Verify `begin_scroll_capture_session` enters `SnipSelectionPurpose::ScrollCaptureArea`,
    // open-space single-clicking does NOT accidentally capture the whole window,
    // and dragging a rectangle commits that exact region.
    let mut overlay = SnipOverlayState::default();
    overlay.begin_session(
        SnipSelectionPurpose::ScrollCaptureArea,
        &monitors,
        CaptureRoutingTarget::AnnotateInStudio,
    );
    assert!(overlay.is_active());
    assert_eq!(overlay.selection_purpose, SnipSelectionPurpose::ScrollCaptureArea);

    let overlay_rect = Rect::from_min_size(Pos2::ZERO, vec2(vb.width() as f32, vb.height() as f32));
    overlay.last_overlay_rect = Some(overlay_rect);

    // Single-click inside open window space (`[300, 200]`) must stay in selection mode without committing whole window
    let click_pos = DesktopTopology::physical_point_to_overlay_pos([300, 200], overlay_rect, &vb);
    overlay.begin_drag(click_pos);
    let click_outcome =
        overlay.commit_drag(click_pos, overlay_rect).expect("open-space click must not error");
    assert!(matches!(click_outcome, SnipOverlayOutcome::None));
    assert!(overlay.is_active());
    assert_eq!(overlay.selection_purpose, SnipSelectionPurpose::ScrollCaptureArea);

    // Dragging an explicit rectangle `[150, 120]..[650, 480]` commits that exact custom box
    let drag_start = DesktopTopology::physical_point_to_overlay_pos([150, 120], overlay_rect, &vb);
    let drag_end = DesktopTopology::physical_point_to_overlay_pos([650, 480], overlay_rect, &vb);
    overlay.begin_drag(drag_start);
    overlay.update_drag(drag_end, overlay_rect);
    let outcome = overlay
        .commit_drag(drag_end, overlay_rect)
        .expect("scroll area rectangle drag must commit");
    assert!(!overlay.is_active());
    assert_eq!(overlay.selection_purpose, SnipSelectionPurpose::StandardSnip);
    match outcome {
        SnipOverlayOutcome::Committed { region, .. } => {
            assert_eq!(region.x, (150 - vb.min_x) as u32);
            assert_eq!(region.y, (120 - vb.min_y) as u32);
            assert_eq!(region.width, 500);
        }
        other => panic!("Expected Committed scroll capture, got {other:?}"),
    }
}

#[test]
fn feat009_scroll_capture_rectangle_drag_and_scrollbar_associated_pane_selection() {
    let mon = MonitorDescriptor {
        id: 1,
        name: "Primary".to_owned(),
        physical_origin: [0, 0],
        physical_size: [1200, 800],
        scale_factor: 1.0,
        is_primary: true,
    };
    let monitors = vec![mon];
    let vb = DesktopTopology::compute_virtual_desktop_bounds(&monitors);
    let w = vb.width() as usize;
    let h = vb.height() as usize;

    // Build a synthetic desktop snapshot containing a split-pane window `[80, 60]..[960, 680]`:
    // - Top titlebar/toolbar: `y` in `60..96` (`RGB(30, 32, 40)`)
    // - Left navigation sidebar: `x` in `88..300`, `y` in `96..672` (`RGB(42, 46, 56)`)
    //   with its own interior vertical scrollbar at `x` in `284..300`, `y` in `96..672`:
    //   track `RGB(32, 35, 44)` and thumb `y` in `140..240` (`RGB(120, 130, 150)`)
    // - Continuous vertical split-pane divider at `x = 300`, `y` in `96..672` (`RGB(18, 20, 26)`)
    // - Right main document pane: `x` in `301..952`, `y` in `96..672` (`RGB(246, 248, 252)`)
    //   with horizontal text lines (`RGB(45, 50, 60)`) and a right-edge vertical scrollbar
    //   at `x` in `936..952`, `y` in `96..672`:
    //   track `RGB(226, 230, 238)` and thumb `y` in `180..310` (`RGB(130, 140, 160)`)
    let mut pixels = vec![Color32::from_rgb(20, 24, 32); w * h];
    for y in 60..680 {
        for x in 80..960 {
            pixels[y * w + x] = Color32::from_rgb(30, 32, 40);
        }
    }
    for y in 96..672 {
        // Left sidebar background
        for x in 88..284 {
            pixels[y * w + x] = Color32::from_rgb(42, 46, 56);
        }
        // Left sidebar interior scrollbar track & thumb (`x` in `284..300`)
        let in_left_thumb = (140..240).contains(&y);
        let left_sb_color = if in_left_thumb {
            Color32::from_rgb(120, 130, 150)
        } else {
            Color32::from_rgb(32, 35, 44)
        };
        for x in 284..300 {
            pixels[y * w + x] = left_sb_color;
        }
        // Vertical split-pane divider at `x = 300`
        pixels[y * w + 300] = Color32::from_rgb(18, 20, 26);
        // Right editor pane background + simulated text lines
        for x in 301..936 {
            let is_text_line =
                (120..640).contains(&y) && ((y - 120) % 22 < 3) && (330..860).contains(&x);
            pixels[y * w + x] = if is_text_line {
                Color32::from_rgb(45, 50, 60)
            } else {
                Color32::from_rgb(246, 248, 252)
            };
        }
        // Right editor scrollbar track & thumb (`x` in `936..952`)
        let in_right_thumb = (180..310).contains(&y);
        let right_sb_color = if in_right_thumb {
            Color32::from_rgb(130, 140, 160)
        } else {
            Color32::from_rgb(226, 230, 238)
        };
        for x in 936..952 {
            pixels[y * w + x] = right_sb_color;
        }
    }

    let win_bounds = VirtualDesktopBounds { min_x: 80, min_y: 60, max_x: 960, max_y: 680 };
    let snapshot = FrozenDesktopSnapshot {
        captured_at_seq: 1,
        virtual_bounds: vb,
        monitors: monitors.clone(),
        window_targets: vec![WindowSnapTarget {
            hwnd_id: 0x1001,
            title: "Split Pane Editor".to_owned(),
            visible_bounds: win_bounds,
            raw_window_bounds: win_bounds,
            z_order: 0,
        }],
        image: ColorImage { size: [w, h], source_size: Vec2::new(w as f32, h as f32), pixels },
        pre_enumeration_freeze: true,
    };

    // Negative Oracle: clicking on body text (`[500, 200]`), blank background (`[500, 110]`),
    // or 2px outside the scrollbar in adjacent blank content (`[934, 450]`) returns `None`.
    assert!(
        ScrollCaptureEngine::detect_vertical_scrollbar_pane_at_point(&snapshot, [500, 200])
            .is_none()
    );
    assert!(
        ScrollCaptureEngine::detect_vertical_scrollbar_pane_at_point(&snapshot, [500, 110])
            .is_none()
    );
    assert!(
        ScrollCaptureEngine::detect_vertical_scrollbar_pane_at_point(&snapshot, [934, 450])
            .is_none()
    );

    // Positive Oracle 1: clicking the right scrollbar thumb (`[944, 220]`), track (`[944, 450]`),
    // or selecting a 20x30 strip `[934, 200]..[954, 230]` enclosing the scrollbar
    // resolves the right editor pane `[301..952, 96..672]` stopping at the split-pane divider `x = 300`!
    let right_from_thumb =
        ScrollCaptureEngine::detect_vertical_scrollbar_pane_at_point(&snapshot, [944, 220])
            .expect("Right scrollbar thumb must resolve associated editor pane");
    assert_eq!(right_from_thumb.scrollbar_bounds.min_x, 936);
    assert_eq!(right_from_thumb.scrollbar_bounds.max_x, 952);
    assert_eq!(right_from_thumb.pane_bounds.min_x, 301);
    assert_eq!(right_from_thumb.pane_bounds.max_x, 952);
    assert_eq!(right_from_thumb.pane_bounds.min_y, 96);
    assert_eq!(right_from_thumb.pane_bounds.max_y, 672);

    let right_from_track =
        ScrollCaptureEngine::detect_vertical_scrollbar_pane_at_point(&snapshot, [944, 450])
            .expect("Right scrollbar track must resolve associated editor pane");
    assert_eq!(right_from_track.pane_bounds, right_from_thumb.pane_bounds);

    let strip_20x30 = VirtualDesktopBounds { min_x: 934, min_y: 200, max_x: 954, max_y: 230 };
    let right_from_20x30_strip =
        ScrollCaptureEngine::detect_vertical_scrollbar_pane_in_strip(&snapshot, &strip_20x30)
            .expect("20x30 strip over scrollbar must resolve associated editor pane");
    assert_eq!(right_from_20x30_strip.pane_bounds, right_from_thumb.pane_bounds);

    // Positive Oracle 2: clicking the left sidebar's interior scrollbar (`[292, 180]`)
    // resolves ONLY the left sidebar pane `[88..300, 96..672]`!
    let left_from_thumb =
        ScrollCaptureEngine::detect_vertical_scrollbar_pane_at_point(&snapshot, [292, 180])
            .expect("Left interior scrollbar must resolve associated sidebar pane");
    assert_eq!(left_from_thumb.scrollbar_bounds.min_x, 284);
    assert_eq!(left_from_thumb.scrollbar_bounds.max_x, 300);
    assert_eq!(left_from_thumb.pane_bounds.min_x, 88);
    assert_eq!(left_from_thumb.pane_bounds.max_x, 300);
    assert_eq!(left_from_thumb.pane_bounds.min_y, 96);
    assert_eq!(left_from_thumb.pane_bounds.max_y, 672);

    // Positive Oracle 3: interactive `SnipOverlayState` in `ScrollCaptureArea` mode:
    // - Suppresses magnetic window-edge snapping when starting a rectangle near the window edge (`[83, 200]`)
    // - Commits the associated right editor pane when clicking on the right scrollbar (`[944, 220]`)
    let overlay_rect = Rect::from_min_size(Pos2::ZERO, vec2(w as f32, h as f32));
    let mut overlay =
        SnipOverlayState { last_overlay_rect: Some(overlay_rect), ..Default::default() };
    overlay.begin_session_with_snapshot(
        SnipSelectionPurpose::ScrollCaptureArea,
        snapshot.clone(),
        CaptureRoutingTarget::AnnotateInStudio,
    );

    // Verify magnetic window-edge snap is suppressed in `ScrollCaptureArea` mode (`83` stays `83`, not snapped to `80`)
    overlay.begin_drag(Pos2::new(83.0, 200.0));
    assert_eq!(overlay.last_selection_screen_rect.unwrap().min, Pos2::new(83.0, 200.0));
    // Release at same non-scrollbar point -> resets anchor without committing whole window
    let non_sb_click =
        overlay.commit_drag(Pos2::new(83.0, 200.0), overlay_rect).expect("non-scrollbar click");
    assert!(matches!(non_sb_click, SnipOverlayOutcome::None));
    assert!(overlay.is_active());

    // Hover and click on the right scrollbar (`[944, 220]`) -> previews and commits `[301..952, 96..672]`
    overlay.update_drag(Pos2::new(944.0, 220.0), overlay_rect);
    assert_eq!(
        overlay.hovered_scrollbar_pane.as_ref().map(|t| t.pane_bounds),
        Some(right_from_thumb.pane_bounds)
    );
    overlay.begin_drag(Pos2::new(944.0, 220.0));
    let sb_commit = overlay
        .commit_drag(Pos2::new(944.0, 220.0), overlay_rect)
        .expect("scrollbar click must commit associated pane");
    match sb_commit {
        SnipOverlayOutcome::Committed { region, .. } => {
            assert_eq!(region.x, 301);
            assert_eq!(region.y, 96);
            assert_eq!(region.width, 952 - 301);
        }
        other => panic!("Expected Committed pane from scrollbar click, got {other:?}"),
    }

    // Dragging a narrow vertical strip `[282, 130]..[302, 260]` over the left sidebar scrollbar commits `[88..300, 96..672]`
    overlay.begin_session_with_snapshot(
        SnipSelectionPurpose::ScrollCaptureArea,
        snapshot.clone(),
        CaptureRoutingTarget::AnnotateInStudio,
    );
    overlay.begin_drag(Pos2::new(282.0, 130.0));
    overlay.update_drag(Pos2::new(302.0, 260.0), overlay_rect);
    let strip_commit = overlay
        .commit_drag(Pos2::new(302.0, 260.0), overlay_rect)
        .expect("scrollbar strip drag must commit associated sidebar pane");
    match strip_commit {
        SnipOverlayOutcome::Committed { region, .. } => {
            assert_eq!(region.x, 88);
            assert_eq!(region.y, 96);
            assert_eq!(region.width, 300 - 88);
        }
        other => {
            panic!("Expected Committed sidebar pane from scrollbar strip drag, got {other:?}")
        }
    }

    // Low-contrast thumb regression (contrasts 12 and 18) + 1-transition endpoint-block rejection:
    for thumb_val in [112u8, 118u8] {
        let mut low_contrast_snap = snapshot.clone();
        for y in 96..672 {
            for x in 936..952 {
                low_contrast_snap.image.pixels[y * w + x] = Color32::from_rgb(100, 100, 100);
            }
        }
        for y in 180..310 {
            for x in 936..952 {
                low_contrast_snap.image.pixels[y * w + x] =
                    Color32::from_rgb(thumb_val, thumb_val, thumb_val);
            }
        }
        let lc_hit = ScrollCaptureEngine::detect_vertical_scrollbar_pane_at_point(
            &low_contrast_snap,
            [944, 220],
        )
        .unwrap_or_else(|| {
            panic!(
                "Low-contrast thumb click at contrast {} must resolve scrollbar pane",
                thumb_val - 100
            )
        });
        assert_eq!(lc_hit.pane_bounds.min_x, 301);
        assert_eq!(lc_hit.pane_bounds.max_x, 952);
        assert_eq!(lc_hit.pane_bounds.min_y, 96);
        assert_eq!(lc_hit.pane_bounds.max_y, 672);
    }

    // Top-of-range (`y = 96..226`, `state_transitions == 1`) and bottom-of-range (`y = 542..672`)
    // scrollbar thumbs must resolve cleanly, while a 0-transition
    // uniform column (`y = 96..672` solid color) is rejected:
    let mut top_thumb_snap = snapshot.clone();
    for y in 96..672 {
        for x in 936..952 {
            top_thumb_snap.image.pixels[y * w + x] = Color32::from_rgb(226, 230, 238);
        }
    }
    for y in 96..226 {
        for x in 936..952 {
            top_thumb_snap.image.pixels[y * w + x] = Color32::from_rgb(130, 140, 160);
        }
    }
    let top_hit_thumb =
        ScrollCaptureEngine::detect_vertical_scrollbar_pane_at_point(&top_thumb_snap, [944, 150])
            .expect("Top-of-range scrollbar thumb click must resolve associated pane");
    assert!(top_hit_thumb.is_thumb_at_top());
    assert_eq!(top_hit_thumb.pane_bounds, right_from_thumb.pane_bounds);
    let top_hit_track =
        ScrollCaptureEngine::detect_vertical_scrollbar_pane_at_point(&top_thumb_snap, [944, 420])
            .expect("Top-of-range scrollbar track click must resolve associated pane");
    assert!(top_hit_track.is_thumb_at_top());
    assert_eq!(top_hit_track.pane_bounds, right_from_thumb.pane_bounds);

    let mut bottom_thumb_snap = snapshot.clone();
    for y in 96..672 {
        for x in 936..952 {
            bottom_thumb_snap.image.pixels[y * w + x] = Color32::from_rgb(226, 230, 238);
        }
    }
    for y in 542..672 {
        for x in 936..952 {
            bottom_thumb_snap.image.pixels[y * w + x] = Color32::from_rgb(130, 140, 160);
        }
    }
    let bottom_hit = ScrollCaptureEngine::detect_vertical_scrollbar_pane_at_point(
        &bottom_thumb_snap,
        [944, 600],
    )
    .expect("Bottom-of-range scrollbar thumb click must resolve associated pane");
    assert!(!bottom_hit.is_thumb_at_top());
    assert_eq!(bottom_hit.pane_bounds, right_from_thumb.pane_bounds);

    let mut zero_transition_snap = snapshot;
    for y in 96..672 {
        for x in 936..952 {
            zero_transition_snap.image.pixels[y * w + x] = Color32::from_rgb(226, 230, 238);
        }
    }
    assert!(
        ScrollCaptureEngine::detect_vertical_scrollbar_pane_at_point(
            &zero_transition_snap,
            [944, 220]
        )
        .is_none(),
        "0-transition solid vertical strip must be rejected"
    );
}

#[test]
fn feat010_region_stitch_bridge_fail_closed_hotkey_guard_and_scrollbar_auto_range() {
    let vp_w = 360u32;
    let vp_h = 200u32;
    let doc_h = 560u32;
    let full_doc = ScrollCaptureEngine::synthesize_scrollable_document_image(vp_w, doc_h);
    let config = ScrollingCaptureConfig::default();

    let crop_doc_slice = |y_offset: u32| -> ColorImage {
        crop_color_image(
            &full_doc,
            &CropRegion { x: 0, y: y_offset, width: vp_w, height: vp_h, monitor_id: Some(1) },
        )
        .expect("slice crop")
    };

    // 1. Positive & Negative Oracle for Region & Auto Stitching:
    // If a rapid scroll jumps from y=0 (Slice A) directly to y=260 (Slice C, > vp_h=200 so 0px overlap),
    // `[A, C]` alone has zero overlap and MUST fail closed (`Err`) in `stitch_scrolling_slices_strict`
    // (used by both live manual region scroll capture and scrollbar auto-capture) instead of silently
    // committing only the first or last slice!
    let slice_a = crop_doc_slice(0);
    let slice_b = crop_doc_slice(130); // bridges A (70px overlap) and C (70px overlap)
    let slice_c = crop_doc_slice(260);

    assert!(
        ScrollCaptureEngine::stitch_scrolling_slices_strict(
            &[slice_a.clone(), slice_c.clone()],
            &config,
            None
        )
        .is_err()
    );
    // Even if stationary duplicate [A, A] precedes disjoint C (`[A, A, C]`), or if `[A, B]` stitch
    // cleanly and terminal slice D (`y=360`, disjoint from B at `y=130`) is unregistered (`[A, B, disjoint-D]`),
    // `stitch_scrolling_slices_strict` must fail closed:
    let slice_d = crop_doc_slice(360);
    assert!(
        ScrollCaptureEngine::stitch_scrolling_slices_strict(
            &[slice_a.clone(), slice_a.clone(), slice_c.clone()],
            &config,
            None,
        )
        .is_err(),
        "[A, A, disjoint-C] in strict mode must fail closed instead of silently returning A"
    );
    assert!(
        ScrollCaptureEngine::stitch_scrolling_slices_strict(
            &[slice_a.clone(), slice_b.clone(), slice_d],
            &config,
            None,
        )
        .is_err(),
        "[A, B, disjoint-D] in strict mode must fail closed instead of silently dropping trailing disjoint D"
    );

    // Retaining the intermediate moving probe frame `slice_b` (`[A, B, C]`) bridges the rapid scroll
    // and stitches the full `460px` range (`0..460`) with zero seam error!
    let (bridged_img, bridged_rcpt) = ScrollCaptureEngine::stitch_scrolling_slices_global_canvas(
        &[slice_a.clone(), slice_b, slice_c],
        &config,
        None,
        true,
    )
    .expect("Intermediate probe slice B must bridge rapid scroll [A, B, C]");
    assert_eq!(bridged_img.size, [vp_w as usize, 460]);
    assert_eq!(bridged_rcpt.slices_stitched, 3);
    assert_eq!(bridged_rcpt.step_displacements_px.iter().sum::<u32>(), 260);
    assert_eq!(bridged_rcpt.stitched_size, [vp_w, 460]);

    // 2. Global Hotkey Session Ownership Guard:
    // While a live scroll session is active, pressing F9 or Ctrl+Shift+F9 must signal
    // `LIVE_SCROLL_FINISH_REQUESTED` and suppress `GlobalHotkeyDaemon` from queuing a new capture event!
    let mut daemon = GlobalHotkeyDaemon::new(
        HotkeyDaemonConfig::default(),
        DesktopTopology::default_workstation_monitors(),
    );
    {
        let _guard = LiveScrollSessionOwnershipGuard::acquire();
        assert!(ScrollCaptureEngine::is_live_scroll_session_active());
        let routed = daemon.handle_hotkey_str("F9").expect("valid chord");
        assert!(
            routed.is_none(),
            "F9 during active scroll session must finish scroll session, not queue a new RegionSnip"
        );
        assert!(
            ScrollCaptureEngine::take_live_scroll_finish_requested(),
            "F9 during active scroll session must set LIVE_SCROLL_FINISH_REQUESTED"
        );
        assert!(daemon.poll_pending_events().is_empty());
    }
    assert!(!ScrollCaptureEngine::is_live_scroll_session_active());

    // 3. Closed-Loop Full-Range Scrollbar Auto-Capture:
    // Starting mid-document (`initial_scroll_y = 180`), `simulate_scrollbar_auto_capture_from_document`
    // rewinds to the top (`scroll_y = 0`) and sweeps downward to the bottom (`doc_h = 560`), producing the
    // complete `360x560` document image!
    let (auto_img, auto_rcpt, auto_wheels) =
        ScrollCaptureEngine::simulate_scrollbar_auto_capture_from_document(
            &full_doc,
            vp_h,
            72,
            180,
            &config,
            Some(0x2002),
            [450, 260],
        )
        .expect(
            "Mid-page scrollbar auto-capture must rewind to top and stitch full document range",
        );
    assert_eq!(auto_img.size, [vp_w as usize, doc_h as usize]);
    assert_eq!(auto_rcpt.termination_reason, StitchTerminationReason::EndOfScrollReached);
    assert_eq!(auto_rcpt.step_displacements_px.iter().sum::<u32>(), doc_h - vp_h);
    assert!(
        auto_wheels.iter().any(|w| w.wheel_delta > 0)
            && auto_wheels.iter().any(|w| w.wheel_delta < 0),
        "Mid-page scrollbar auto-capture must record both upward rewind (+120) and downward sweep (-120) wheel receipts"
    );
    // Verify pixel-exact match against `full_doc` (excluding rightmost scrollbar mask column) at top (`y = 10`), middle (`y = 280`), and bottom (`y = 545`)
    for check_y in [10usize, 280, 545] {
        let row_start = check_y * vp_w as usize + 24;
        assert_eq!(
            &auto_img.pixels[row_start..row_start + 200],
            &full_doc.pixels[row_start..row_start + 200],
            "Stitched full-range scrollbar image must match source document at row {check_y}"
        );
    }

    // 4. Rightmost-third movement & narrow-strip Fallback 2:
    // When the left 65% of the viewport is uniform static background and moving content is confined to
    // a narrow 4px vertical feature in the rightmost third (`x = 280..284`), `find_bidirectional_viewport_displacement`
    // must NOT return a false stationary `dy == 0`, and `stitch_scrolling_slices_strict` must exercise
    // Fallback 2 (`compute_inner_strip_displacement`) + full-width `validate_canvas_consistency` to stitch `[360, 250]`.
    let make_right_third_narrow_slice = |scroll_dy: usize| -> ColorImage {
        let w = vp_w as usize;
        let h = vp_h as usize;
        let mut pixels = vec![Color32::from_rgb(245, 246, 250); w * h];
        for y in 0..h {
            let doc_y = y + scroll_dy;
            for x in 280..284 {
                let src = full_doc.pixels[doc_y * w + x];
                let r = src.r().min(200);
                let g = src.g().min(200);
                let b = src.b().min(200);
                pixels[y * w + x] = Color32::from_rgb(r, g, b);
            }
        }
        ColorImage { size: [w, h], source_size: Vec2::new(w as f32, h as f32), pixels }
    };
    let rt_0 = make_right_third_narrow_slice(0);
    let rt_1 = make_right_third_narrow_slice(50);
    let (rt_stitched, rt_rcpt) =
        ScrollCaptureEngine::stitch_scrolling_slices_strict(&[rt_0.clone(), rt_1], &config, None)
            .expect("Right-third narrow feature must stitch via full-width check + Fallback 2");
    assert_eq!(rt_stitched.size, [vp_w as usize, 250]);
    assert_eq!(rt_rcpt.step_displacements_px, vec![50]);

    // Also verify that when moving content is confined to the rightmost third (`x = 280..284`)
    // and the primary band is completely uniform, `append_scroll_step_slices_with_bridge` does NOT
    // drop a required bridge slice (`rt_bridge` at y=130 between `rt_0` at y=0 and `rt_2` at y=260):
    let rt_bridge = make_right_third_narrow_slice(130);
    let rt_2 = make_right_third_narrow_slice(260);
    let mut rt_accum = vec![rt_0];
    ScrollCaptureEngine::append_scroll_step_slices_with_bridge(
        &mut rt_accum,
        rt_bridge,
        Some(rt_2),
        config.max_slices,
        config.effective_right_scrollbar_mask_px(),
        &config,
    );
    assert_eq!(
        rt_accum.len(),
        3,
        "Blank primary band must not cause append_scroll_step_slices_with_bridge to drop a required bridge slice"
    );
    let (rt_bridged_img, _) =
        ScrollCaptureEngine::stitch_scrolling_slices_strict(&rt_accum, &config, None)
            .expect("Bridged right-third slices [0, 130, 260] must stitch cleanly");
    assert_eq!(rt_bridged_img.size, [vp_w as usize, 460]);

    // 5. Truthful Auto-Capture Endpoint Confirmation & Infinite-Scroll Cap Enforcement:
    // (a) When starting deep inside an ultra-long or never-ending page (like a Reddit feed) where
    //     upward rewind hits `config.max_rewind_steps` before reaching the very top of the feed,
    //     auto-capture must cap the upward rewind at `max_rewind_steps`, anchor at that reached
    //     position, and sweep downward up to the scroll cap (`MaxSlicesReached` / `MaxStitchHeightBounded`)
    //     rather than scrolling forever or failing closed:
    let mut infinite_feed_cfg = config.clone();
    infinite_feed_cfg.max_rewind_steps = 4;
    infinite_feed_cfg.max_slices = 4;
    let infinite_scroll_y = std::cell::Cell::new(240u32);
    let (capped_rewind_img, capped_rewind_rcpt, capped_rewind_wheels) =
        ScrollCaptureEngine::execute_scrollbar_auto_capture_with_driver(
            true,
            &infinite_feed_cfg,
            Some(0x2002),
            || Ok(crop_doc_slice(infinite_scroll_y.get())),
            |signed_ticks, _step_idx, _rewinding| {
                let cur = infinite_scroll_y.get();
                let next = if signed_ticks > 0 {
                    cur.saturating_sub(30) // after 4 rewind steps from 240 -> 120 (still > 0, so top_confirmed == false)
                } else {
                    (cur + 60).min(360)
                };
                infinite_scroll_y.set(next);
                let img = crop_doc_slice(next);
                let (wparam, lparam, wheel_delta) =
                    ScrollCaptureEngine::encode_win32_mousewheel_params_signed(
                        signed_ticks,
                        [450, 260],
                    );
                Ok(ScrollbarAutoStepOutcome::Stepped {
                    mid_slice: img.clone(),
                    settled_slice: Some(img),
                    receipt: SyntheticWheelDispatchReceipt {
                        hwnd_id: 0x2002,
                        center_physical_point: [450, 260],
                        wheel_ticks: signed_ticks.unsigned_abs(),
                        wheel_delta,
                        wm_mousewheel_wparam: wparam,
                        wm_mousewheel_lparam: lparam,
                    },
                })
            },
        )
        .expect("capped rewind on long/infinite feed must succeed")
        .expect("some capped rewind result");
    // Rewound 4 steps (240 -> 120), anchored at y=120, then captured 3 downward steps (120 -> 180 -> 240 -> 300) = 4 slices total (y=120..500 -> 380px tall)
    assert_eq!(capped_rewind_img.size, [vp_w as usize, 380]);
    assert_eq!(capped_rewind_rcpt.slices_captured, 4);
    assert_eq!(
        capped_rewind_rcpt.termination_reason,
        StitchTerminationReason::MaxSlicesReached,
        "Capped rewind + downward sweep on a long feed must report MaxSlicesReached"
    );
    assert_eq!(capped_rewind_wheels.len(), 4 + 3);

    // (b) User early finish during downward sweep must retain settle bridge frames and report `CompletedAllSlices`:
    let (early_finish_img, early_finish_rcpt, _) =
        ScrollCaptureEngine::execute_scrollbar_auto_capture_with_driver(
            false,
            &config,
            Some(0x2002),
            || Ok(crop_doc_slice(0)),
            |signed_ticks, count, _rewinding| {
                if count >= 2 {
                    return Ok(ScrollbarAutoStepOutcome::UserFinished {
                        settle_slices: vec![crop_doc_slice(190), crop_doc_slice(320)],
                    });
                }
                let img = crop_doc_slice(60);
                let (wparam, lparam, wheel_delta) =
                    ScrollCaptureEngine::encode_win32_mousewheel_params_signed(
                        signed_ticks,
                        [450, 260],
                    );
                Ok(ScrollbarAutoStepOutcome::Stepped {
                    mid_slice: img.clone(),
                    settled_slice: Some(img),
                    receipt: SyntheticWheelDispatchReceipt {
                        hwnd_id: 0x2002,
                        center_physical_point: [450, 260],
                        wheel_ticks: 3,
                        wheel_delta,
                        wm_mousewheel_wparam: wparam,
                        wm_mousewheel_lparam: lparam,
                    },
                })
            },
        )
        .expect("early finish ok")
        .expect("some result");
    assert_eq!(early_finish_img.size, [vp_w as usize, 520]);
    assert_eq!(early_finish_rcpt.termination_reason, StitchTerminationReason::CompletedAllSlices);

    // (c) Early finish whose settle slices hit `config.max_slices = 3` (retaining `[0, 60, 190]` and
    // truncating `320`) must propagate truncation and report `MaxSlicesReached`, never `CompletedAllSlices`:
    let mut capped_cfg = config.clone();
    capped_cfg.max_slices = 3;
    let (capped_early_img, capped_early_rcpt, _) =
        ScrollCaptureEngine::execute_scrollbar_auto_capture_with_driver(
            false,
            &capped_cfg,
            Some(0x2002),
            || Ok(crop_doc_slice(0)),
            |signed_ticks, count, _rewinding| {
                if count >= 2 {
                    return Ok(ScrollbarAutoStepOutcome::UserFinished {
                        settle_slices: vec![crop_doc_slice(190), crop_doc_slice(320)],
                    });
                }
                let img = crop_doc_slice(60);
                let (wparam, lparam, wheel_delta) =
                    ScrollCaptureEngine::encode_win32_mousewheel_params_signed(
                        signed_ticks,
                        [450, 260],
                    );
                Ok(ScrollbarAutoStepOutcome::Stepped {
                    mid_slice: img.clone(),
                    settled_slice: Some(img),
                    receipt: SyntheticWheelDispatchReceipt {
                        hwnd_id: 0x2002,
                        center_physical_point: [450, 260],
                        wheel_ticks: 3,
                        wheel_delta,
                        wm_mousewheel_wparam: wparam,
                        wm_mousewheel_lparam: lparam,
                    },
                })
            },
        )
        .expect("capped early finish ok")
        .expect("some capped early result");
    assert_eq!(capped_early_img.size, [vp_w as usize, 390]);
    assert_eq!(capped_early_rcpt.slices_captured, 3);
    assert_eq!(capped_early_rcpt.termination_reason, StitchTerminationReason::MaxSlicesReached);

    // (d) Exhausting `config.max_slices` before reaching bottom must honor `max_slices` and report `MaxSlicesReached`:
    let (_, capped_rcpt, _) = ScrollCaptureEngine::simulate_scrollbar_auto_capture_from_document(
        &full_doc,
        vp_h,
        60,
        0,
        &capped_cfg,
        Some(0x2002),
        [450, 260],
    )
    .expect("slice-capped simulation must succeed");
    assert_eq!(capped_rcpt.slices_captured, 3);
    assert_eq!(capped_rcpt.termination_reason, StitchTerminationReason::MaxSlicesReached);

    // (e) Manual finish settling where `max_slices = 3` retains `[A(0), B(130)]`, then receives
    // `B'` (differing from B only inside the masked right scrollbar) followed by disjoint `D(360)`:
    // `append_scroll_step_slices_with_bridge` retains `B'` (`slices.len() == 3`), truncates `D(360)`,
    // and sets `hit_slice_cap = true`. Even though `stitch_scrolling_slices_strict` classifies `B'`
    // as stationary and returns `EndOfScrollReached`, `finalize_manual_scroll_capture_slices` must
    // give `hit_slice_cap` precedence and report `MaxSlicesReached`:
    let mut manual_capped_slices = vec![crop_doc_slice(0), crop_doc_slice(130)];
    let mut slice_b_prime = crop_doc_slice(130);
    slice_b_prime.pixels[(60 * vp_w + (vp_w - 4)) as usize] = egui::Color32::from_rgb(252, 12, 240);
    let slice_d_disjoint = crop_doc_slice(360);
    let manual_step_truncated = ScrollCaptureEngine::append_scroll_step_slices_with_bridge(
        &mut manual_capped_slices,
        slice_b_prime,
        Some(slice_d_disjoint),
        capped_cfg.max_slices,
        capped_cfg.effective_right_scrollbar_mask_px(),
        &capped_cfg,
    );
    assert!(
        manual_step_truncated,
        "truncating D(360) after retaining B'(130) at max_slices=3 must report truncation"
    );
    assert_eq!(manual_capped_slices.len(), 3);
    let (manual_capped_img, manual_capped_rcpt) =
        ScrollCaptureEngine::finalize_manual_scroll_capture_slices(
            &manual_capped_slices,
            &capped_cfg,
            Some(0x2002),
            manual_step_truncated,
        )
        .expect("finalize_manual_scroll_capture_slices must succeed");
    assert_eq!(manual_capped_img.size, [vp_w as usize, 330]);
    assert_eq!(
        manual_capped_rcpt.termination_reason,
        StitchTerminationReason::MaxSlicesReached,
        "hit_slice_cap must override EndOfScrollReached when settling truncates a distinct slice"
    );

    // (f) Sticky header + footer regression (`execute_scrollbar_auto_capture_with_driver` & `append_scroll_step_slices_with_bridge`):
    // When a web page has a stationary top sticky navbar (`y = 0..28`) and stationary bottom bar (`y = vp_h-20..vp_h`),
    // `execute_scrollbar_auto_capture_with_driver` must NOT break prematurely or duplicate `mid_slice`
    // when `last_ref -> settled` correlates cleanly after static header/footer stripping:
    let make_sticky_header_slice = |scroll_dy: u32| -> ColorImage {
        let mut img = crop_doc_slice(scroll_dy);
        let w = vp_w as usize;
        let h = vp_h as usize;
        for y in 0..28usize {
            for x in 0..w {
                img.pixels[y * w + x] =
                    Color32::from_rgb(24, (40 + (x % 45)) as u8, (70 + (y * 3)) as u8);
            }
        }
        for y in (h - 20)..h {
            for x in 0..w {
                img.pixels[y * w + x] = Color32::from_rgb(32, (48 + (x % 35)) as u8, 64);
            }
        }
        img
    };
    let sticky_scroll_y = std::cell::Cell::new(0u32);
    let (sticky_img, sticky_rcpt, sticky_wheels) =
        ScrollCaptureEngine::execute_scrollbar_auto_capture_with_driver(
            false,
            &config,
            Some(0x2002),
            || Ok(make_sticky_header_slice(sticky_scroll_y.get())),
            |signed_ticks, _step_idx, _rewinding| {
                let prev = sticky_scroll_y.get();
                let next = (prev + 64).min(doc_h - vp_h);
                let mid = (prev + next) / 2;
                sticky_scroll_y.set(next);
                let mid_img = make_sticky_header_slice(mid);
                let settled_img = make_sticky_header_slice(next);
                let (wparam, lparam, wheel_delta) =
                    ScrollCaptureEngine::encode_win32_mousewheel_params_signed(
                        signed_ticks,
                        [450, 260],
                    );
                Ok(ScrollbarAutoStepOutcome::Stepped {
                    mid_slice: mid_img,
                    settled_slice: Some(settled_img),
                    receipt: SyntheticWheelDispatchReceipt {
                        hwnd_id: 0x2002,
                        center_physical_point: [450, 260],
                        wheel_ticks: signed_ticks.unsigned_abs(),
                        wheel_delta,
                        wm_mousewheel_wparam: wparam,
                        wm_mousewheel_lparam: lparam,
                    },
                })
            },
        )
        .expect("sticky header/footer auto-capture must succeed")
        .expect("some sticky header result");
    assert!(
        sticky_img.size[1] > vp_h as usize + 200,
        "Sticky header/footer page must autoscroll across full document range, got {:?}",
        sticky_img.size
    );
    assert_eq!(sticky_rcpt.termination_reason, StitchTerminationReason::EndOfScrollReached);
    assert!(sticky_wheels.len() >= 6);

    // (g) Three-sample adaptive settle sequence (`SteppedSequence` `[mid=130, s1=260, s2=320]`
    // after `anchor=0` with `vp_h=200`):
    //     `mid_slice(130)` bridges `anchor(0)` -> `s1(260)` -> `s2(320)` so all three moving samples
    //     stitch cleanly into a `520px` tall panorama (`0..520`) without dropping `mid_slice(130)`:
    let seq_done = std::cell::Cell::new(false);
    let (seq_img, seq_rcpt, _) = ScrollCaptureEngine::execute_scrollbar_auto_capture_with_driver(
        false,
        &config,
        Some(0x2002),
        || Ok(crop_doc_slice(0)),
        |signed_ticks, _step_idx, _rewinding| {
            let (wparam, lparam, wheel_delta) =
                ScrollCaptureEngine::encode_win32_mousewheel_params_signed(
                    signed_ticks,
                    [450, 260],
                );
            let receipt = SyntheticWheelDispatchReceipt {
                hwnd_id: 0x2002,
                center_physical_point: [450, 260],
                wheel_ticks: signed_ticks.unsigned_abs(),
                wheel_delta,
                wm_mousewheel_wparam: wparam,
                wm_mousewheel_lparam: lparam,
            };
            if !seq_done.get() {
                seq_done.set(true);
                Ok(ScrollbarAutoStepOutcome::SteppedSequence {
                    mid_slice: crop_doc_slice(130),
                    settled_slice: Some(crop_doc_slice(260)),
                    extra_settle_slices: vec![crop_doc_slice(320)],
                    receipt,
                })
            } else {
                let bottom = crop_doc_slice(320);
                Ok(ScrollbarAutoStepOutcome::Stepped {
                    mid_slice: bottom.clone(),
                    settled_slice: Some(bottom),
                    receipt,
                })
            }
        },
    )
    .expect("three-sample adaptive settle sequence must stitch without losing bridge")
    .expect("some three-sample result");
    assert_eq!(seq_img.size, [vp_w as usize, 520]);
    assert_eq!(seq_rcpt.termination_reason, StitchTerminationReason::EndOfScrollReached);

    // (h) Near-edge fallback selection in the top third of the track (`resolve_scrollbar_pane_at_click_or_fallback`):
    //     when exact thumb detection fails (e.g. uniform custom/overlay scrollbar),
    //     clicking near the top of the right edge (`[352, 60]`) must still mark `is_thumb_at_top() == false`
    //     so documents starting midway down (`initial_scroll_y = 180`) or at the bottom (`initial_scroll_y = 360`)
    //     perform bounded upward rewind and capture the full `360x560` document range:
    let fallback_mon = MonitorDescriptor {
        id: 1,
        name: "Primary".to_owned(),
        physical_origin: [0, 0],
        physical_size: [vp_w, vp_h],
        scale_factor: 1.0,
        is_primary: true,
    };
    let fallback_vb =
        VirtualDesktopBounds { min_x: 0, min_y: 0, max_x: vp_w as i32, max_y: vp_h as i32 };
    let mut uniform_sb_img = crop_doc_slice(180);
    for y in 0..(vp_h as usize) {
        for x in (vp_w as usize - 16)..(vp_w as usize) {
            uniform_sb_img.pixels[y * (vp_w as usize) + x] = Color32::from_rgb(40, 42, 48);
        }
    }
    let fallback_snap = FrozenDesktopSnapshot {
        captured_at_seq: 1,
        virtual_bounds: fallback_vb,
        monitors: vec![fallback_mon],
        window_targets: vec![WindowSnapTarget {
            hwnd_id: 0x2002,
            title: "Overlay Scrollbar Browser".to_owned(),
            visible_bounds: fallback_vb,
            raw_window_bounds: fallback_vb,
            z_order: 0,
        }],
        image: uniform_sb_img,
        pre_enumeration_freeze: true,
    };
    assert!(
        ScrollCaptureEngine::detect_vertical_scrollbar_pane_at_point(&fallback_snap, [352, 60])
            .is_none(),
        "Uniform 0-transition scrollbar column must require near-edge fallback"
    );
    let fallback_target = ScrollCaptureEngine::resolve_scrollbar_pane_at_click_or_fallback(
        &fallback_snap,
        [352, 60],
        true,
    )
    .expect("Near-edge fallback in top third must resolve scrollbar target");
    assert!(
        !fallback_target.is_thumb_at_top(),
        "Fallback scrollbar target with unknown thumb position must require rewind even when clicked in top third"
    );
    for start_y in [180u32, 360u32] {
        let (fb_img, fb_rcpt, fb_wheels) = ScrollCaptureEngine::simulate_scrollbar_auto_capture_from_document(
            &full_doc,
            vp_h,
            72,
            if fallback_target.is_thumb_at_top() {
                0
            } else {
                start_y
            },
            &config,
            fallback_target.target_hwnd_id,
            fallback_target.interior_scroll_point(),
        )
        .expect("Fallback target starting mid-page or at bottom must rewind and stitch full document");
        assert_eq!(fb_img.size, [vp_w as usize, doc_h as usize]);
        assert_eq!(fb_rcpt.termination_reason, StitchTerminationReason::EndOfScrollReached);
        assert!(fb_wheels.iter().any(|w| w.wheel_delta > 0));
    }
}

#[test]
fn cons007_scrollbar_probe_preserves_exact_and_fallback_container_edges() {
    let bounds = VirtualDesktopBounds { min_x: -500, min_y: -200, max_x: 500, max_y: 600 };
    let window = VirtualDesktopBounds { min_x: -400, min_y: -100, max_x: 300, max_y: 500 };
    let snapshot = FrozenDesktopSnapshot {
        captured_at_seq: 1,
        virtual_bounds: bounds,
        monitors: Vec::new(),
        window_targets: vec![WindowSnapTarget {
            hwnd_id: 7,
            title: String::new(),
            visible_bounds: window,
            raw_window_bounds: window,
            z_order: 0,
        }],
        image: ColorImage::new([1000, 800], vec![Color32::WHITE; 1000 * 800]),
        pre_enumeration_freeze: true,
    };
    let (exact, outer, target) =
        ScrollCaptureEngine::scrollbar_probe_container(&snapshot, [0, 0], false);
    let (fallback, _, _) = ScrollCaptureEngine::scrollbar_probe_container(&snapshot, [0, 0], true);
    assert_eq!(outer, window);
    assert_eq!(target, Some(7));
    assert_eq!(exact, VirtualDesktopBounds { min_x: -392, min_y: -64, max_x: 300, max_y: 492 });
    assert_eq!(fallback, VirtualDesktopBounds { max_x: 292, ..exact });
    let (desktop, _, target) =
        ScrollCaptureEngine::scrollbar_probe_container(&snapshot, [400, 550], true);
    assert_eq!(desktop, bounds);
    assert_eq!(target, None);
}
