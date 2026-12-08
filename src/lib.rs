//! SoulSnip desktop application library: capture, 2D annotation canvas, Smart PNG persistence, review margin, audio memos, and packaging.

pub mod app;
pub mod audio;
pub mod canvas;
pub mod capture;
pub mod chrome;
pub mod clipboard;
pub mod config;
pub mod file_dialog;
pub mod history;
pub mod installer;
pub mod manifest;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod portable_clipboard;
pub mod review_documents;
pub mod review_margin;
pub mod security;
pub mod settings;
pub mod smart_png;
pub mod theme;
pub mod topbar;
pub mod tray;

/// Process-scoped opt-in for unit-test runners that must not access native desktop or device APIs.
/// Production builds do not compile this helper or its guarded branches.
#[cfg(test)]
pub(crate) fn native_test_io_disabled() -> bool {
    std::env::var_os("SOULSNIP_TEST_NO_NATIVE_IO").is_some_and(|value| value == "1")
}

pub use app::{
    CloseWindowDecision, DocumentSession, DocumentTabId, SoulSnipApp, WorkspaceTabManager,
};
pub use audio::{
    AudioBackendKind, AudioDeviceStatus, DEFAULT_MP3_BITRATE_BPS, DEFAULT_MP3_BITRATE_KBPS,
    DEFAULT_MP3_MIME_FORMAT, DEFAULT_VOICE_CHANNELS, DEFAULT_VOICE_SAMPLE_RATE,
    DEFAULT_WAVEFORM_BUCKETS, MAX_MP3_BYTES_PER_MINUTE, MAX_VOICE_MEMO_DURATION_MS,
    MP3_FRAME_SIZE_BYTES, MP3_SAMPLES_PER_FRAME, MP3_SPEECH_FRAME_HEADER,
    Mp3BitstreamVerificationReceipt, Mp3ChannelMode, Mp3FrameHeader, PlaybackStatus,
    RecordingStatus, VoiceMemoAction, VoiceMemoClip, VoiceMemoError, VoiceMemoId, VoiceMemoState,
    WaveformScrubberBar, WaveformScrubberGeometry, compute_rms_and_peak, compute_waveform_peaks,
    compute_waveform_scrubber_geometry, decode_mp3_speech_16k_mono_32kbps, decode_wav_pcm16,
    downmix_to_mono_f32, encode_mp3_speech_16k_mono_32kbps, encode_wav_pcm16, f32_to_pcm16,
    format_duration_ms, parse_memo_id_from_track_id, parse_mp3_frame_header, pcm16_to_f32,
    probe_cpal_audio_devices, resample_linear_f32, scrubber_pointer_to_seek_ms,
    synthesize_test_tone_pcm16, verify_mp3_speech_bitstream,
};
pub use canvas::{
    AnnotationId, AnnotationItem, AnnotationKind, AnnotationScene, ArrowScreenGeometry,
    CUTOUT_DASH_LENGTH_PX, CUTOUT_GAP_LENGTH_PX, CalloutLeaderScreenGeometry,
    CanvasContextMenuState, CanvasContextMenuTarget, CanvasDragButton, CanvasDragMode,
    CanvasPointerFrameInput, CanvasRasterSurface, CanvasState, CanvasViewport, CropSubTool,
    CutoutBandSpec, CutoutOrientation, DEFAULT_CAPTURE_DOCUMENT_NAME,
    DEFAULT_CONTEXT_MENU_MIN_WIDTH_PX, DEFAULT_CONTEXT_MENU_ROW_HEIGHT_PX, DEFAULT_POI_RADIUS,
    DEFAULT_REDACTION_BLOCK_SIZE, DEFAULT_SAME_TOOL_HIT_SLOP, DEFAULT_SKETCHPAD_BG_COLOR,
    DEFAULT_SKETCHPAD_DOCUMENT_NAME, DEFAULT_SKETCHPAD_HEIGHT, DEFAULT_SKETCHPAD_SIZE,
    DEFAULT_SKETCHPAD_WIDTH, DEFAULT_STATUS_STAMP_RADIUS, DEFAULT_STEP_BADGE_RADIUS,
    DEFAULT_TEXT_CALLOUT_FONT_SIZE, DEFAULT_TEXT_CALLOUT_MAX_WIDTH, DEFAULT_TEXT_CALLOUT_MIN_SIZE,
    DEFAULT_TEXT_CALLOUT_PADDING, DEFAULT_WHEEL_NOTCH_DELTA, DashedGuideSegment, MAX_CANVAS_ZOOM,
    MAX_REDACTION_BLOCK_SIZE, MIN_CANVAS_ZOOM, MIN_CROP_SPAN_PX, MIN_REDACTION_BLOCK_SIZE,
    MIN_SHAPE_DRAG_DISTANCE, REDACTION_HANDLE_HALF_SIZE, RedactionMode, RedactionMosaicCell,
    RedactionResizeHandle, StatusStampGlyphGeometry, StatusStampKind, WHEEL_ZOOM_DELTA_EPSILON,
    WHEEL_ZOOM_NOTCH_RATIO, annotation_handle_screen_rect, annotation_screen_bounds,
    auto_creates_comment_box, compute_arrow_geometry, compute_callout_leader_geometry,
    compute_canvas_context_menu_layout, compute_canvas_context_menu_rect,
    compute_cutout_drag_band_rect, compute_cutout_hover_guide, compute_dashed_line_segments,
    compute_resized_pasted_layer_rect, compute_resized_redaction_rect,
    compute_resized_segment_endpoints, compute_status_stamp_glyph_geometry,
    compute_text_callout_wrapped_rect, effective_stroke_width, format_annotation_marker_tag,
    hit_test_annotation, hit_test_ellipse_region, hit_test_redaction_resize_handle,
    paint_annotation_item, point_to_segment_distance, redaction_handle_positions,
    render_annotation_item, render_canvas_workspace, resize_handle_cursor, resolve_cutout_band,
    translate_annotations_for_crop, translate_annotations_for_cutout, translate_coord_for_cutout,
    translate_point_for_cutout, wrap_callout_text_lines,
};
pub use capture::{
    AeroShadowTrimMargins, AnchorStripMatch, CaptureError, CaptureMode, CaptureRoutingTarget,
    CropRegion, DAEMON_LAUNCH_BUDGET_MS, DEFAULT_ANCHOR_BOTTOM_OFFSET_PX,
    DEFAULT_ANCHOR_STRIP_HEIGHT_PX, DEFAULT_DIM_SCRIM_ALPHA, DEFAULT_LEFT_BORDER_MASK_PX,
    DEFAULT_LOUPE_MAGNIFICATION, DEFAULT_LOUPE_SAMPLE_RADIUS, DEFAULT_MAX_SCROLL_REWIND_STEPS,
    DEFAULT_MAX_SCROLL_SLICES, DEFAULT_MAX_STITCH_BYTES, DEFAULT_MAX_STITCH_HEIGHT_PX,
    DEFAULT_MAX_STRIP_MAD_THRESHOLD, DEFAULT_SCROLL_WHEEL_TICKS_PER_STEP,
    DEFAULT_WINDOW_SNAP_THRESHOLD_PX, DaemonCaptureEvent, DaemonLifecycleStatus, DesktopTopology,
    FrozenDesktopSnapshot, GDI_CAPTUREBLT_SRCCOPY, GlobalHotkeyDaemon, HollowScrollFrameGeometry,
    HotkeyChord, HotkeyDaemonConfig, LOUPE_MAGNIFICATION_8X, LOUPE_MAGNIFICATION_10X,
    LiveScrollSessionOwnershipGuard, LoupeSample, MIN_SNIP_CROP_DIMENSION, MagnifierLoupe,
    MonitorDescriptor, OverlayWindowConfig, PendingLiveScrollCaptureRequest,
    SCROLLBAR_RIGHT_MASK_PX, SNIP_OVERLAY_VIEWPORT_ID, SNIP_OVERLAY_WINDOW_TITLE,
    ScrollCaptureDirection, ScrollCaptureEngine, ScrollCaptureExecutionMode,
    ScrollbarAutoStepOutcome, ScrollbarPaneTarget, ScrollingCaptureConfig,
    ScrollingStitchAccumulator, ScrollingStitchReceipt, SingleWindowCaptureReceipt,
    SnappedCursorPosition, SnipOverlayOutcome, SnipOverlayPhase, SnipOverlayState,
    SnipSelectionPurpose, StitchTerminationReason, SyntheticWheelDispatchReceipt,
    VirtualDesktopBounds, WIN32_HOTKEY_ID_BASE, WIN32_MOD_ALT, WIN32_MOD_CONTROL,
    WIN32_MOD_NOREPEAT, WIN32_MOD_SHIFT, WIN32_MOD_WIN, WIN32_WHEEL_DELTA, WIN32_WM_HOTKEY,
    WIN32_WM_MOUSEWHEEL, Win32HotkeyBinding, Win32HotkeyRegistrationReceipt,
    Win32StudioWindowController, WindowFrameKind, WindowSnapTarget,
    apply_win32_topmost_overlay_bounds, bgra8_to_color_image, build_snip_overlay_viewport,
    build_win32_hotkey_bindings, compute_dim_scrim_quadrants, crop_color_image,
    decode_win32_wm_hotkey_lparam, encode_win32_hotkey_modifiers, encode_win32_wm_hotkey_lparam,
    fit_image_for_gpu_texture, format_canonical_hotkey, hotkey_key_to_win32_vk,
    parse_and_normalize_hotkey, render_snip_crop_overlay, render_snip_overlay_viewport,
    route_capture_hotkey, win32_vk_to_hotkey_key,
};
pub use chrome::{
    CsdAction, CsdChromeConfig, CsdWindowChrome, CsdWindowState, build_native_options,
    configure_csd_viewport, hit_test_resize_border, resize_direction_cursor,
};
pub use clipboard::{
    BMP_FILE_HEADER_SIZE, CF_BITMAP_ID, CF_DIB_ID, CF_HDROP_ID, CF_IMAGE_PNG_MIME_NAME,
    CF_PNG_FORMAT_NAME, CF_TEXT_ID, CF_UNICODETEXT_ID, ClipboardBackendKind, ClipboardError,
    ClipboardJob, ClipboardPipeline, ClipboardReceipt, ClipboardSnapshot,
    DIB_BITMAPINFOHEADER_SIZE, DibHeaderReceipt, MAX_CLIPBOARD_OPEN_RETRIES,
    build_clipboard_snapshot, decode_cf_dib_to_color_image, decode_cf_unicodetext,
    encode_cf_unicodetext, encode_color_image_to_cf_dib, inspect_cf_dib_header,
    normalize_clean_clipboard_path, read_win32_clipboard_image, verify_clipboard_snapshot_for_mode,
    write_win32_clipboard_snapshot,
};
pub use config::{
    APP_DIRECTORY_NAME, CONFIG_FILE_NAME, ConfigError, DEFAULT_AUTONAME_PREFIX,
    DEFAULT_CAPTURES_SUBDIR, DEFAULT_EXPORTS_SUBDIR, DEFAULT_SUPPORT_DONATE_URL, DUAL_LICENSE_SPDX,
    FORBIDDEN_FILENAME_CHARS, ImageOptimizationPreset, LICENSE_APACHE_FILE_NAME,
    LICENSE_MIT_FILE_NAME, PORTABLE_MARKER_FILE_NAME, PortablePathRouter, QuickClipMode,
    QuickSnipClipboardMode, README_FILE_NAME, ReleaseDocumentationReceipt, SoulSnipConfig,
    WindowCloseBehavior, current_timestamp_ymd_hm, enforce_portable_path_containment,
    expand_env_vars, expand_env_vars_with_map, format_autoname, format_composite_button_label,
    format_open_after_capture_button_label, format_timestamp_ymd_hm,
    format_window_close_behavior_label, generate_default_autoname, is_portable_mode,
    load_config_from_path, load_or_init_config, parse_config_ini, parse_config_ini_with_env,
    resolve_app_root, resolve_portable_paths, sanitize_filename_component,
    sanitize_filename_input_while_editing, save_config_to_path, serialize_config_ini,
    strip_verbatim_prefix, verify_public_release_docs,
};
pub use history::{
    AnnotationGroupChange, CanvasCommand, DEFAULT_MAX_UNDO_HISTORY, UndoHistoryStack,
};
pub use installer::{
    APP_COPYRIGHT, APP_DESCRIPTION, APP_INTERNAL_NAME, APP_NAME, APP_PUBLISHER, APP_VERSION,
    APP_VERSION_PE_QUAD, EMBEDDED_PE_VERSION_INFO_BLOCK, FORBIDDEN_EXTERNAL_RUNTIMES,
    INNO_SETUP_APP_ID, INSTALLER_SCRIPT_FILENAME, InnoSetupScriptReceipt, InstallerError,
    PORTABLE_ARCHIVE_ROOT_DIR, PeVersionMetadata, PortableZipArchiveReceipt, ReleasePackageReceipt,
    ReleasePackager, STANDALONE_BINARY_NAME, SimulatedInstallLayout,
    StandalonePackageDependenciesReceipt, UninstallVerificationReceipt, VersionAuthorityReceipt,
    build_pe_version_metadata, extract_inno_setup_version, format_pe_version_quad,
    generate_inno_setup_script, inno_setup_installer_filename, inspect_pe_version_metadata,
    inspect_portable_zip_archive, package_portable_zip, package_release_artifacts,
    parse_cargo_toml_package_version, portable_zip_filename, simulate_inno_setup_install,
    simulate_inno_setup_uninstall, synthesize_pe_version_stub, validate_inno_setup_script,
    validate_inno_setup_script_for_version, verify_portable_zip_file,
    verify_standalone_import_list, verify_version_authority,
};
pub use manifest::{
    DEFAULT_BYPASS_EMPTY_NOTES, ManifestAnnotationRow, ManifestExportConfig, ManifestExportOutcome,
    NORMALIZED_COORD_SCALE, StructuredMarkdownManifest, VectorDelta, build_manifest_annotation_row,
    build_structured_markdown_manifest, compute_annotation_vector_delta, compute_vector_delta,
    export_markdown_manifest, export_markdown_manifest_to_path, format_ascii_semantic_badge,
    format_vector_delta_summary, has_any_text_notes, has_any_user_notes, normalize_coords_px_1000,
    normalize_point_1000, normalize_rect_1000, render_coordinate_markdown_table,
    render_vector_deltas_markdown_section, sanitize_markdown_table_cell, should_bypass_empty_notes,
};
pub use review_margin::{
    CARD_DRAG_THRESHOLD_PX, COMPOSITE_MARGIN_EXPORT_WIDTH_PX, ConnectorTetherGeometry,
    ConsolidatedReviewCardGroup, DEFAULT_REVIEW_MARGIN_WIDTH, DROP_TARGET_HIGHLIGHT_COLOR,
    MARGIN_2EM, MAX_REVIEW_MARGIN_WIDTH, MIN_REVIEW_MARGIN_WIDTH, NAME_INPUT_FONT_SIZE,
    OverviewCardPresentation, QuickCopyExportReceipt, ReviewCardPresentation, ReviewMarginAction,
    ReviewMarginDragPayload, ReviewMarginDragState, ReviewMarginLayoutCache, ReviewMarginState,
    clamp_margin_width, compute_card_presentation, compute_connector_tether,
    compute_overview_card_presentation, format_annotation_geometry_summary,
    format_collapsed_comment_preview, format_component_chip_label, format_prompt_bundle_markdown,
    format_prompt_bundle_markdown_with_memos, format_prompt_bundle_markdown_with_overview,
    is_review_margin_annotation, optimize_image_for_export, paint_review_margin_tethers,
    process_review_margin_drag_and_drop, render_card_voice_memo_controls,
    render_composite_export_image, render_consolidated_card_header_and_chip_bar,
    render_pinned_overview_card, render_quick_export_header_bar, render_review_margin_panel,
    render_review_margin_panel_with_config, render_review_margin_panel_with_voice_memos,
    render_review_margin_panel_with_voice_memos_and_config, render_voice_memo_section,
    synchronize_bidirectional_hover,
};
pub use security::{
    AIR_GAPPED_ENV_VAR, AirGapSecurityGuard, AirGapVerificationReceipt, SecurityError,
    SocketCreationAttempt, SocketFamily, SocketProtocol, SupportUrlOpenReceipt,
    WSAEACCES_ERROR_CODE, guard_external_url_open, guard_tcp_connect, guard_telemetry_dispatch,
    guard_udp_bind, intercept_socket_creation, intercept_winsock_socket_call,
    is_process_air_gapped, open_support_donate_url, parse_air_gap_env_flag,
    resolve_effective_air_gap_mode, set_process_air_gapped, verify_air_gap_policy,
};
pub use smart_png::{
    CHUNK_AUDIO_ITXT, CHUNK_AUDIO_ZTXT, CHUNK_MANIFEST, CHUNK_MANIFEST_ZTXT, CHUNK_STATE_ITXT,
    CHUNK_STATE_ZTXT, CHUNK_VERSION, ExportCoordinator, MAX_STATE_DECOMPRESSED_BYTES,
    MAX_TOTAL_TEXT_MEMORY, PNG_SIGNATURE, PngChunk, SMART_PNG_VERSION, STANDARD_PNG_EXTENSION,
    SmartPngAnnotationRecord, SmartPngContainerReceipt, SmartPngDocument, SmartPngError,
    SmartPngMetadata, SmartPngVoiceMemoTrack, annotation_to_record, build_itxt_chunk,
    build_smart_png_manifest, build_text_chunk, build_ztxt_chunk, compress_zlib,
    compute_chunk_crc32, decode_base64, decode_color_image_from_png, decode_text_chunk,
    denormalize_coord_1000, encode_base64, encode_color_image_to_png, encode_png_chunks,
    ensure_standard_png_filename, export_smart_png_to_path, extract_smart_png_audio_tracks,
    extract_smart_png_manifest, extract_smart_png_metadata, import_smart_png_from_path,
    inspect_smart_png_container, iter_png_chunks_crc_verified, normalize_coord_1000,
    parse_smart_png, parse_voice_memos_json, record_to_annotation, render_markdown_manifest_links,
    safe_decompress_zlib, serialize_smart_png, serialize_voice_memos_json,
    validate_standard_png_filename,
};
pub use theme::{SoulSnipPalette, apply_soulsnip_theme, configure_font_fallbacks};
pub use topbar::{
    CanvasTool, DEFAULT_TOOL_SUBMENU_MIN_WIDTH_PX, DEFAULT_TOP_MENU_MIN_WIDTH_PX,
    DropdownRowLayout, MIN_MENU_SHORTCUT_GAP_PX, MenuEntrySpec, TitlebarLayoutZones, ToolSubmenu,
    TopBarCommand, TopBarMenu, TopBarState, anchor_dropdown_rect, compute_dropdown_menu_width,
    compute_titlebar_zones, evaluate_topbar_event, evaluate_topbar_shortcut,
    format_titlebar_document_label, format_tool_submenu_button_label, is_concise_menu_label,
    is_point_in_interactive_rects, layer_z_order_menu_entries, menu_entries_for,
    menu_entries_for_with_config, render_integrated_topbar, render_integrated_topbar_with_config,
    subtool_compact_label, tool_submenu_entries_for, tool_submenu_group_for,
};
pub use tray::{
    DEFAULT_TRAY_ICON_SIZE, SystemTrayDaemon, TRAY_ICON_UID, TrayClickKind, TrayDaemonAction,
    TrayEventReceipt, TrayMenuCommand, TrayMenuEntry, WM_CONTEXTMENU_MSG, WM_LBUTTONDBLCLK_MSG,
    WM_LBUTTONUP_MSG, WM_MBUTTONUP_MSG, WM_RBUTTONUP_MSG, WM_TRAYICON_CALLBACK,
    Win32TrayIncomingEvent, build_tray_context_menu, decode_win32_tray_mouse_message,
    format_tray_tooltip, synthesize_tray_icon_rgba,
};
