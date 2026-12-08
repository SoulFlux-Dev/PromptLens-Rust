#[test]
fn alpha_config_rejects_lossy_directories_before_writing_or_creating_parents() {
    let root = std::env::temp_dir().join(format!("soulsnip-lossless-config-{}", unique_suffix()));
    std::fs::create_dir_all(&root).unwrap();
    let config_path = root.join("config.ini");
    std::fs::write(&config_path, b"prior config bytes").unwrap();
    for suffix in [
        "trailing space ",
        "trailing quote\"",
        "trailing apostrophe'",
        "line\nbreak",
        "tab\tname",
        "%HOME%",
        "%not/variable%HOME%",
    ] {
        let mut config = SoulSnipConfig { save_directory: root.join(suffix), ..Default::default() };
        assert!(save_config_to_path(&config, &config_path).is_err(), "must reject {suffix:?}");
        assert_eq!(std::fs::read(&config_path).unwrap(), b"prior config bytes");
        let new_parent = root.join("must-not-be-created");
        config.export_directory = config.save_directory.clone();
        config.save_directory = root.join("valid-captures");
        assert!(save_config_to_path(&config, &new_parent.join("config.ini")).is_err());
        assert!(!new_parent.exists());
    }
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
#[cfg(unix)]
fn alpha_config_rejects_non_utf8_and_roundtrips_representable_literal_paths() {
    use std::os::unix::ffi::OsStringExt;
    let invalid = PathBuf::from(std::ffi::OsString::from_vec(b"/tmp/output-\xff".to_vec()));
    assert!(config_directory_text(&invalid).is_err());
    let valid = PathBuf::from("/tmp/  inner whitespace \"quotes\"  /captures");
    assert_eq!(config_directory_text(&valid).unwrap(), valid.to_str().unwrap());
    let config = SoulSnipConfig {
        save_directory: valid.clone(),
        export_directory: valid,
        ..Default::default()
    };
    let restored = parse_config_ini(&serialize_config_ini(&config)).unwrap();
    assert_eq!(restored.save_directory, config.save_directory);
    assert_eq!(restored.export_directory, config.export_directory);
}

#[test]
fn alpha_platform_config_locations_preserve_platform_and_override_contracts() {
    let base = std::env::temp_dir();
    let appdata = base.join("appdata");
    let user_home = base.join("home");
    let xdg = base.join("xdg-config");
    assert_eq!(
        platform_user_config_dir("windows", Some(&appdata), Some(&user_home), Some(&xdg)),
        Some(appdata.join(APP_DIRECTORY_NAME))
    );
    assert_eq!(
        platform_user_config_dir("linux", Some(&appdata), Some(&user_home), Some(&xdg)),
        Some(xdg.join(APP_DIRECTORY_NAME))
    );
    assert_eq!(
        platform_user_config_dir(
            "linux",
            None,
            Some(&user_home),
            Some(Path::new("relative-config"))
        ),
        Some(user_home.join(".config").join(APP_DIRECTORY_NAME))
    );
    assert_eq!(
        platform_user_config_dir("linux", None, Some(&user_home), Some(Path::new(""))),
        Some(user_home.join(".config").join(APP_DIRECTORY_NAME))
    );
    assert_eq!(
        platform_user_config_dir("macos", Some(&appdata), Some(&user_home), Some(&xdg)),
        Some(user_home.join("Library/Application Support").join(APP_DIRECTORY_NAME))
    );
    assert_eq!(platform_user_config_dir("linux", Some(&appdata), None, None), None);
}

#[test]
#[cfg(not(windows))]
fn alpha_unix_portable_paths_are_case_sensitive_and_reject_parent_escape() {
    let root = Path::new("/tmp/SoulSnip");
    assert!(path_is_within_root(Path::new("/tmp/SoulSnip/captures"), root));
    assert!(!path_is_within_root(Path::new("/tmp/soulsnip/captures"), root));
    assert!(!path_is_within_root(Path::new("/tmp/SoulSnip-extra/captures"), root));
    assert!(!path_is_within_root(Path::new("/tmp/SoulSnip/../outside"), root));
    assert_eq!(
        enforce_portable_path_containment(Path::new("/tmp/SoulSnip/../outside"), root, "captures"),
        root.join("captures")
    );
}

#[test]
fn ux026_clip_modes_roundtrip_migrate_and_leave_legacy_on_save_mode_unchanged() {
    for mode in [QuickClipMode::SmartPng, QuickClipMode::Files, QuickClipMode::Path] {
        let mut config = SoulSnipConfig {
            quick_snip_clipboard: QuickSnipClipboardMode::Image,
            ..Default::default()
        };
        config.set_quick_clip_mode(mode);
        let restored = SoulSnipConfig::from_ini_str(&config.to_ini_string()).unwrap();
        assert_eq!(restored, config);
        assert_eq!(restored.quick_snip_clipboard, QuickSnipClipboardMode::Image);
    }
    assert_eq!(
        SoulSnipConfig::from_ini_str("QuickSnipClipboard=both").unwrap().quick_clip_mode(),
        QuickClipMode::Files
    );
    assert_eq!(
        SoulSnipConfig::from_ini_str("QuickSnipClipboard=path").unwrap().quick_clip_mode(),
        QuickClipMode::Path
    );
    for ini in [
        "QuickClipMode=smartpng\nQuickSnipClipboard=image",
        "QuickSnipClipboard=image\nQuickClipMode=smartpng",
    ] {
        assert_eq!(
            SoulSnipConfig::from_ini_str(ini).unwrap().quick_clip_mode(),
            QuickClipMode::SmartPng
        );
    }
    assert_eq!(QuickClipMode::SmartPng.toggle(), QuickClipMode::Files);
    assert_eq!(QuickClipMode::Files.toggle(), QuickClipMode::Path);
    assert_eq!(QuickClipMode::Path.toggle(), QuickClipMode::SmartPng);
}

#[test]
fn ux026_handoff_action_labels_and_tooltips_match_requested_workflows() {
    assert_eq!(QuickClipMode::SmartPng.action_label(), "Copy SmartPNG");
    assert_eq!(QuickClipMode::Files.action_label(), "Separate PNG and Markdown");
    assert_eq!(QuickClipMode::Path.action_label(), "Copy local Markdown/Image Path");
    assert!(
        QuickClipMode::SmartPng
            .action_tooltip()
            .contains("Uploading it as an image alone does not guarantee the notes are read.")
    );
    assert!(
        QuickClipMode::Files
            .action_tooltip()
            .contains("keep coordinates tied to that unchanged image.")
    );
    assert!(QuickClipMode::Path.action_tooltip().contains("requires filesystem access"));
}
#[test]
fn ux023_microphone_preference_roundtrips_and_legacy_config_follows_default() {
    let legacy =
        super::parse_config_ini_with_env("[Clipboard]\nAutoCopyOnSave=true\n", &Default::default())
            .unwrap();
    assert_eq!(legacy.preferred_audio_input_id, None);
    let mut config = legacy;
    config.preferred_audio_input_id =
        Some("wasapi:{0.0.1.00000000}.{opaque}=ID ' \" %PATH%".into());
    let restored = super::parse_config_ini_with_env(
        &super::serialize_config_ini(&config),
        &Default::default(),
    )
    .unwrap();
    assert_eq!(restored, config);
    let directory = create_temp_test_dir("ux023");
    let path = directory.join("config.ini");
    super::save_config_to_path(&config, &path).unwrap();
    assert_eq!(super::load_config_from_path(&path).unwrap(), config);
    std::fs::remove_file(&path).unwrap();
    std::fs::remove_dir(&directory).unwrap();
    config.preferred_audio_input_id = None;
    assert_eq!(
        super::parse_config_ini_with_env(
            &super::serialize_config_ini(&config),
            &Default::default()
        )
        .unwrap(),
        config
    );
    assert!(
        super::parse_config_ini_with_env(
            "[Audio]\nPreferredAudioInputIdHex=0ff",
            &Default::default()
        )
        .is_err()
    );
}
use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

static TEST_COUNTER: AtomicU64 = AtomicU64::new(1);

fn create_temp_test_dir(prefix: &str) -> PathBuf {
    let seq = TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir =
        std::env::temp_dir().join(format!("soulsnip_cfg_{prefix}_{}_{seq}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp test dir");
    dir
}

#[test]
fn config_ini_roundtrip_preserves_all_fields_and_custom_entries() {
    let mut cfg = SoulSnipConfig {
        preferred_audio_input_id: Some("wasapi:test-persisted-input".to_owned()),
        quick_export_clip_mode: QuickClipMode::Files,
        quick_snip_clipboard: QuickSnipClipboardMode::Both,
        auto_copy_on_save: true,
        prefer_markdown_path_when_notes_exist: false,
        save_directory: PathBuf::from(r"D:\SoulSnip\Captures"),
        export_directory: PathBuf::from(r"D:\SoulSnip\Exports"),
        bypass_empty_manifest_notes: false,
        composite_export: true,
        image_optimization: ImageOptimizationPreset::Max1280,
        default_capture_target: CaptureRoutingTarget::QuickCopyClipboard,
        open_window_after_capture: true,
        window_close_behavior: WindowCloseBehavior::KeepRunningInTray,
        region_hotkey: "Shift+F9".to_owned(),
        window_hotkey: "Alt+F9".to_owned(),
        scroll_hotkey: "Ctrl+Shift+F9".to_owned(),
        single_modifier: "Ctrl".to_owned(),
        loupe_magnification: 8,
        max_scroll_slices: 16,
        max_scroll_height_px: 6400,
        air_gapped_mode: true,
        single_click_tray_capture: false,
        show_status_bar: true,
        custom_entries: BTreeMap::new(),
    };
    cfg.custom_entries.insert("Telemetry.Enabled".to_owned(), "false".to_owned());

    let ini_text = serialize_config_ini(&cfg);
    assert!(ini_text.contains("QuickSnipClipboard=both"));
    assert!(ini_text.contains("AutoCopyOnSave=true"));
    assert!(ini_text.contains("CompositeExport=true"));
    assert!(ini_text.contains("ImageOptimization=1280"));
    assert!(ini_text.contains("AirGappedMode=true"));

    let parsed = parse_config_ini(&ini_text).expect("round-trip INI parse must succeed");
    assert_eq!(parsed, cfg);
}

#[test]
fn autonaming_formats_process_and_timestamp_and_sanitizes_forbidden_chars() {
    // 1. Standard window/process name + timestamp
    let name1 = format_autoname(Some("Cursor"), "2026-04-02_14-12");
    assert_eq!(name1, "Cursor_2026-04-02_14-12");

    // 2. Fallback to SoulSnip_<YYYY-MM-DD_HH-mm> when no process/window name is detected
    let name_fallback = format_autoname(None, "2026-04-02_14-12");
    assert_eq!(name_fallback, "SoulSnip_2026-04-02_14-12");

    let name_empty = format_autoname(Some("   /:*?\"<>|\\   "), "2026-04-02_14-12");
    assert_eq!(name_empty, "SoulSnip_2026-04-02_14-12");

    // 3. Sanitizes all forbidden characters
    let dirty_window = r#"Visual Studio Code: C:\repo\src/main.rs * ? "draft" <v1> | build"#;
    let sanitized_autoname = format_autoname(Some(dirty_window), "2026-04-02_14-12");
    for &ch in FORBIDDEN_FILENAME_CHARS {
        assert!(
            !sanitized_autoname.contains(ch),
            "autoname '{sanitized_autoname}' contains forbidden char '{ch}'"
        );
    }
    assert!(sanitized_autoname.ends_with("_2026-04-02_14-12"));

    // 4. Live default autoname generator matches <Prefix>_<YYYY-MM-DD_HH-mm>
    let live_default = generate_default_autoname(None);
    assert!(live_default.starts_with("SoulSnip_"));
    for &ch in FORBIDDEN_FILENAME_CHARS {
        assert!(!live_default.contains(ch));
    }
}

#[test]
fn quick_export_settings_toggle_and_cycle_and_persist_in_config_ini() {
    let mut cfg = SoulSnipConfig::default();
    assert_eq!(cfg.quick_clip_mode(), QuickClipMode::Path);
    assert_eq!(cfg.quick_clip_mode().button_label(), "Clip: Path");
    assert!(!cfg.composite_export);
    assert_eq!(format_composite_button_label(cfg.composite_export), "Comp: Off");
    assert_eq!(cfg.image_optimization, ImageOptimizationPreset::Max1600);
    assert_eq!(cfg.image_optimization.button_label(), "Opt: 1600");

    // Clip cycles Path -> SmartPNG -> Files -> Path without changing automatic on-save copying.
    let next_clip = cfg.quick_clip_mode().toggle();
    assert_eq!(next_clip, QuickClipMode::SmartPng);
    assert_eq!(next_clip.button_label(), "Clip: SmartPNG");
    cfg.set_quick_clip_mode(next_clip.toggle());
    assert_eq!(cfg.quick_snip_clipboard, QuickSnipClipboardMode::Path);

    // Toggle Comp: Off -> Comp: On
    cfg.composite_export = !cfg.composite_export;
    assert_eq!(format_composite_button_label(cfg.composite_export), "Comp: On");

    // Cycle Opt: 1600 -> Opt: 1280 -> Opt: Orig -> Opt: 1600
    cfg.image_optimization = cfg.image_optimization.cycle_next();
    assert_eq!(cfg.image_optimization, ImageOptimizationPreset::Max1280);
    assert_eq!(cfg.image_optimization.button_label(), "Opt: 1280");
    assert_eq!(cfg.image_optimization.max_dimension_px(), Some(1280));

    cfg.image_optimization = cfg.image_optimization.cycle_next();
    assert_eq!(cfg.image_optimization, ImageOptimizationPreset::Original);
    assert_eq!(cfg.image_optimization.button_label(), "Opt: Orig");
    assert_eq!(cfg.image_optimization.max_dimension_px(), None);

    let wrapped = cfg.image_optimization.cycle_next();
    assert_eq!(wrapped, ImageOptimizationPreset::Max1600);

    // Verify persistence round-trip
    let ini = cfg.to_ini_string();
    let restored = SoulSnipConfig::from_ini_str(&ini).expect("INI roundtrip");
    assert_eq!(restored.quick_clip_mode(), QuickClipMode::Files);
    assert!(restored.composite_export);
    assert_eq!(restored.image_optimization, ImageOptimizationPreset::Original);
}

#[test]
fn portable_mode_marker_routes_all_settings_and_directories_into_app_folder() {
    let app_dir = create_temp_test_dir("portable_root");
    let appdata_dir = create_temp_test_dir("appdata_fallback");

    // 1. Without .portable marker -> routes to appdata_dir
    let non_portable_router = resolve_portable_paths(&app_dir, Some(&appdata_dir));
    assert!(!non_portable_router.is_portable);
    assert_eq!(non_portable_router.config_dir, appdata_dir);
    assert_eq!(non_portable_router.config_file_path, appdata_dir.join(CONFIG_FILE_NAME));

    // 2. Create.portable marker -> routes config.ini, captures, and exports into app_dir
    std::fs::write(app_dir.join(PORTABLE_MARKER_FILE_NAME), b"portable=1\n")
        .expect("write .portable marker");

    // Also verify bin/ subdirectory promotion
    let bin_subdir = app_dir.join("bin");
    std::fs::create_dir_all(&bin_subdir).expect("create bin subdir");
    let (cfg, router) =
        load_or_init_config(&bin_subdir, Some(&appdata_dir)).expect("load_or_init_config");

    assert!(router.is_portable);
    assert_eq!(router.app_root, strip_verbatim_prefix(&app_dir));
    assert_eq!(router.config_dir, strip_verbatim_prefix(&app_dir));
    assert_eq!(router.config_file_path, strip_verbatim_prefix(&app_dir).join(CONFIG_FILE_NAME));
    assert!(router.config_file_path.is_file());
    assert!(!appdata_dir.join(CONFIG_FILE_NAME).exists());
    assert_eq!(cfg.save_directory, strip_verbatim_prefix(&app_dir).join(DEFAULT_CAPTURES_SUBDIR));
    assert_eq!(cfg.export_directory, strip_verbatim_prefix(&app_dir).join(DEFAULT_EXPORTS_SUBDIR));

    // Verify escaping paths are rejected by verify_portable_containment and rebased by enforce_portable_path_containment
    let outside = app_dir.parent().unwrap().join("outside-portable-root");
    assert!(router.verify_portable_containment(&outside.join("secret.png")).is_err());
    let rebased = enforce_portable_path_containment(
        &outside.join("captures"),
        &app_dir,
        DEFAULT_CAPTURES_SUBDIR,
    );
    assert_eq!(rebased, strip_verbatim_prefix(&app_dir).join(DEFAULT_CAPTURES_SUBDIR));

    let _ = std::fs::remove_dir_all(&app_dir);
    let _ = std::fs::remove_dir_all(&appdata_dir);
}

#[test]
fn parse_config_ini_expands_env_vars_and_rejects_malformed_values() {
    let mut env_map = BTreeMap::new();
    env_map.insert("USERPROFILE".to_owned(), r"C:\Users\Developer".to_owned());

    let ini = r#"
[Clipboard]
QuickSnipClipboard=path
AutoCopyOnSave=true

[Paths]
SaveDirectory=%USERPROFILE%\Pictures\SoulSnip
ExportDirectory=%USERPROFILE%\Documents\SoulSnip
"#;
    let cfg = parse_config_ini_with_map_helper(ini, &env_map).expect("valid INI");
    assert_eq!(cfg.quick_snip_clipboard, QuickSnipClipboardMode::Path);
    assert_eq!(cfg.save_directory, PathBuf::from(r"C:\Users\Developer\Pictures\SoulSnip"));
    assert_eq!(cfg.export_directory, PathBuf::from(r"C:\Users\Developer\Documents\SoulSnip"));

    // Negative checks: invalid clipboard mode, invalid syntax, invalid loupe magnification
    assert!(parse_config_ini("QuickSnipClipboard=invalid_mode").is_err());
    assert!(parse_config_ini("MalformedLineWithoutEquals").is_err());
    assert!(parse_config_ini("[UnclosedSection").is_err());
    assert!(parse_config_ini("LoupeMagnification=15").is_err());
}

fn parse_config_ini_with_map_helper(
    ini: &str,
    env_map: &BTreeMap<String, String>,
) -> Result<SoulSnipConfig, ConfigError> {
    parse_config_ini_with_env(ini, env_map)
}

#[test]
fn hotkey_daemon_config_bridge_preserves_custom_chords_and_shift_modifier() {
    let cfg = SoulSnipConfig {
        region_hotkey: "Ctrl+Alt+S".to_owned(),
        window_hotkey: "Alt+F10".to_owned(),
        scroll_hotkey: "Ctrl+Shift+F10".to_owned(),
        default_capture_target: CaptureRoutingTarget::QuickCopyClipboard,
        single_modifier: "Shift".to_owned(),
        ..Default::default()
    };

    let daemon_cfg = cfg.to_hotkey_daemon_config();
    assert_eq!(daemon_cfg.region_snip_base_key, "Ctrl+Alt+S");
    assert_eq!(daemon_cfg.single_window_hotkey, "Alt+F10");
    assert_eq!(daemon_cfg.scrolling_window_hotkey, "Ctrl+Shift+F10");
    assert_eq!(daemon_cfg.default_target, CaptureRoutingTarget::QuickCopyClipboard);
    assert!(daemon_cfg.single_modifier_shift_inverts);

    let mut restored = SoulSnipConfig::default();
    restored.sync_hotkeys_from_daemon(&daemon_cfg);
    assert_eq!(restored.region_hotkey, "Ctrl+Alt+S");
    assert_eq!(restored.window_hotkey, "Alt+F10");
    assert_eq!(restored.scroll_hotkey, "Ctrl+Shift+F10");
    assert_eq!(restored.default_capture_target, CaptureRoutingTarget::QuickCopyClipboard);
}

#[test]
fn feat007_open_window_after_capture_defaults_false_and_roundtrips_config_ini() {
    let mut cfg = SoulSnipConfig::default();
    assert!(!cfg.open_window_after_capture, "open_window_after_capture must default to false");
    assert_eq!(format_open_after_capture_button_label(cfg.open_window_after_capture), "Open: Off");

    let default_ini = serialize_config_ini(&cfg);
    assert!(default_ini.contains("OpenWindowAfterCapture=false"));
    let parsed_default = parse_config_ini(&default_ini).expect("parse default INI");
    assert!(!parsed_default.open_window_after_capture);

    cfg.open_window_after_capture = true;
    assert_eq!(format_open_after_capture_button_label(cfg.open_window_after_capture), "Open: On");
    let enabled_ini = serialize_config_ini(&cfg);
    assert!(enabled_ini.contains("OpenWindowAfterCapture=true"));
    let parsed_enabled = parse_config_ini(&enabled_ini).expect("parse enabled INI");
    assert!(parsed_enabled.open_window_after_capture);
}

#[test]
fn rel002_public_release_docs_and_support_donate_url_verified() {
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let receipt = verify_public_release_docs(repo_root)
        .expect("Repository root must contain valid README.md, LICENSE-MIT, and LICENSE-APACHE");
    assert!(receipt.readme_bytes >= 1024);
    assert!(receipt.license_mit_bytes >= 800);
    assert!(receipt.license_apache_bytes >= 8000);
    assert!(receipt.version_matched);
    assert!(receipt.dual_license_documented);
    assert!(receipt.air_gap_documented);
    assert!(receipt.portable_and_installer_documented);

    // Negative verification: placeholder README or missing license files must fail closed
    let bad_dir = create_temp_test_dir("rel002_bad_docs");
    assert!(verify_public_release_docs(&bad_dir).is_err());
    std::fs::write(
        bad_dir.join(README_FILE_NAME),
        "# SoulSnip-Rust\nScaffolded by AI Cockpit using template minimal-git.",
    )
    .unwrap();
    std::fs::write(bad_dir.join(LICENSE_MIT_FILE_NAME), "short").unwrap();
    std::fs::write(bad_dir.join(LICENSE_APACHE_FILE_NAME), "short").unwrap();
    assert!(verify_public_release_docs(&bad_dir).is_err());
    let _ = std::fs::remove_dir_all(&bad_dir);

    // Verify Support & Donate URL default and custom INI round-trip
    let mut cfg = SoulSnipConfig::default();
    assert_eq!(cfg.support_donate_url(), DEFAULT_SUPPORT_DONATE_URL);
    cfg.set_support_donate_url("https://example.org/donate");
    assert_eq!(cfg.support_donate_url(), "https://example.org/donate");
    let ini = serialize_config_ini(&cfg);
    let parsed = parse_config_ini(&ini).expect("parse INI with custom Support.DonateUrl");
    assert_eq!(parsed.support_donate_url(), "https://example.org/donate");
}

#[test]
fn ux022_window_close_behavior_defaults_to_ask_cycles_and_roundtrips_config_ini() {
    let mut cfg = SoulSnipConfig::default();
    assert_eq!(
        cfg.window_close_behavior,
        WindowCloseBehavior::Ask,
        "window_close_behavior must default to Ask"
    );
    assert_eq!(format_window_close_behavior_label(cfg.window_close_behavior), "Close Button: Ask");

    let default_ini = serialize_config_ini(&cfg);
    assert!(default_ini.contains("WindowCloseBehavior=ask"));
    let parsed_default = parse_config_ini(&default_ini).expect("parse default INI");
    assert_eq!(parsed_default.window_close_behavior, WindowCloseBehavior::Ask);

    // Cycle Ask -> KeepRunningInTray
    assert_eq!(cfg.cycle_window_close_behavior(), WindowCloseBehavior::KeepRunningInTray);
    assert_eq!(
        format_window_close_behavior_label(cfg.window_close_behavior),
        "Close Button: Keep Running"
    );
    let keep_ini = serialize_config_ini(&cfg);
    assert!(keep_ini.contains("WindowCloseBehavior=keep_running"));
    let parsed_keep = parse_config_ini(&keep_ini).expect("parse keep_running INI");
    assert_eq!(parsed_keep.window_close_behavior, WindowCloseBehavior::KeepRunningInTray);

    // Cycle KeepRunningInTray -> QuitApplication
    assert_eq!(cfg.cycle_window_close_behavior(), WindowCloseBehavior::QuitApplication);
    assert_eq!(format_window_close_behavior_label(cfg.window_close_behavior), "Close Button: Quit");
    let quit_ini = serialize_config_ini(&cfg);
    assert!(quit_ini.contains("WindowCloseBehavior=quit"));
    let parsed_quit = parse_config_ini(&quit_ini).expect("parse quit INI");
    assert_eq!(parsed_quit.window_close_behavior, WindowCloseBehavior::QuitApplication);

    // Cycle QuitApplication -> Ask
    assert_eq!(cfg.cycle_window_close_behavior(), WindowCloseBehavior::Ask);

    // Invalid value fails closed with ConfigError::InvalidValue
    assert!(parse_config_ini("[Capture]\nWindowCloseBehavior=invalid_policy").is_err());
}
