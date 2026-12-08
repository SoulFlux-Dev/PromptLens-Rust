//! Draft settings UI and the synchronous native folder boundary.
use crate::capture::{CaptureRoutingTarget, format_canonical_hotkey, parse_and_normalize_hotkey};
use crate::config::{
    ImageOptimizationPreset, PortablePathRouter, QuickSnipClipboardMode, SoulSnipConfig,
    WindowCloseBehavior,
};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SettingsSection {
    #[default]
    Files,
    Capture,
    Audio,
    General,
}

#[derive(Clone, Debug)]
pub struct SettingsDialog {
    pub draft: SoulSnipConfig,
    pub original: SoulSnipConfig,
    pub image_directory: String,
    pub markdown_directory: String,
    pub keep_together: bool,
    pub section: SettingsSection,
    pub error: Option<String>,
    pub save_rect: Option<egui::Rect>,
    pub cancel_rect: Option<egui::Rect>,
    pub image_path_rect: Option<egui::Rect>,
    pub markdown_path_rect: Option<egui::Rect>,
    pub tabs_rect: Option<egui::Rect>,
    pub dialog_rect: Option<egui::Rect>,
}

impl SettingsDialog {
    pub fn new(config: &SoulSnipConfig) -> Self {
        let image_directory = crate::config::config_directory_text(&config.save_directory);
        let markdown_directory = crate::config::config_directory_text(&config.export_directory);
        let error = image_directory
            .as_ref()
            .err()
            .or(markdown_directory.as_ref().err())
            .map(ToString::to_string);
        Self {
            draft: config.clone(),
            original: config.clone(),
            image_directory: image_directory.unwrap_or_default(),
            markdown_directory: markdown_directory.unwrap_or_default(),
            keep_together: config.save_directory == config.export_directory,
            section: SettingsSection::Files,
            error,
            save_rect: None,
            cancel_rect: None,
            image_path_rect: None,
            markdown_path_rect: None,
            tabs_rect: None,
            dialog_rect: None,
        }
    }

    pub fn validated(&self, router: &PortablePathRouter) -> Result<SoulSnipConfig, String> {
        if self.image_directory.is_empty() {
            crate::config::config_directory_text(&self.original.save_directory)
                .map_err(|error| error.to_string())?;
        }
        if !self.keep_together && self.markdown_directory.is_empty() {
            crate::config::config_directory_text(&self.original.export_directory)
                .map_err(|error| error.to_string())?;
        }
        // Check both proposed paths before creating either output directory.
        validated_directory_path(&self.image_directory, router)?;
        if !self.keep_together {
            validated_directory_path(&self.markdown_directory, router)?;
        }
        let mut next = self.draft.clone();
        next.save_directory = validated_directory(&self.image_directory, router)?;
        next.export_directory = if self.keep_together {
            next.save_directory.clone()
        } else {
            validated_directory(&self.markdown_directory, router)?
        };
        for key in [&mut next.region_hotkey, &mut next.window_hotkey, &mut next.scroll_hotkey] {
            *key = format_canonical_hotkey(
                &parse_and_normalize_hotkey(key).map_err(|e| e.to_string())?,
            );
        }
        let cfg = next.to_hotkey_daemon_config();
        let specs = [
            &cfg.region_snip_base_key,
            &cfg.single_window_hotkey,
            &cfg.scrolling_window_hotkey,
            &cfg.fullscreen_snip_base_key,
            &cfg.active_monitor_base_key,
        ];
        let mut chords = Vec::new();
        for spec in specs {
            let chord = parse_and_normalize_hotkey(spec).map_err(|e| e.to_string())?;
            if chords.contains(&chord) || format_canonical_hotkey(&chord) == "Ctrl+Alt+F9" {
                return Err(format!("Shortcut {spec} is already used by another capture action."));
            }
            chords.push(chord);
        }
        for binding in crate::capture::build_win32_hotkey_bindings(&cfg) {
            if crate::topbar::app_command_conflicting_with_capture(&binding.chord).is_some() {
                return Err(format!(
                    "Shortcut {} is already used by a SoulSnip command.",
                    format_canonical_hotkey(&binding.chord)
                ));
            }
        }
        if !(2..=128).contains(&next.max_scroll_slices)
            || !(256..=32_768).contains(&next.max_scroll_height_px)
        {
            return Err("Scrolling limits must be 2 to 128 slices and 256 to 32768 pixels.".into());
        }
        Ok(next)
    }

    pub fn render(
        &mut self,
        ctx: &egui::Context,
        inventory: &crate::audio::AudioInputDevices,
        restart_pending: bool,
    ) -> SettingsAction {
        let mut action = SettingsAction::None;
        let popup_was_open = egui::Popup::is_any_open(ctx);
        let content_height = (ctx.content_rect().height() - 250.0).clamp(80.0, 410.0);
        let modal = egui::Modal::new(egui::Id::new("soulsnip_settings")).show(ctx, |ui| {
            ui.set_width(620.0_f32.min((ctx.content_rect().width() - 48.0).max(280.0)));
            ui.heading("Settings");
            self.tabs_rect = Some(ui.horizontal_wrapped(|ui| {
                for (section, label) in [
                    (SettingsSection::Files, "Files & Export"),
                    (SettingsSection::Capture, "Capture & Shortcuts"),
                    (SettingsSection::Audio, "Audio"),
                    (SettingsSection::General, "General"),
                ] {
                    ui.selectable_value(&mut self.section, section, label);
                }
            }).response.rect);
            ui.separator();
            egui::ScrollArea::vertical()
                .max_height(content_height)
                .min_scrolled_height(content_height)
                .auto_shrink([false, false])
                .show(ui, |ui| match self.section {
                    SettingsSection::Files => self.files_ui(ui),
                    SettingsSection::Capture => self.capture_ui(ui),
                    SettingsSection::Audio => self.audio_ui(ui, inventory, &mut action),
                    SettingsSection::General => self.general_ui(ui),
                });
            ui.separator();
            egui::ScrollArea::vertical()
                .id_salt("settings_feedback")
                .max_height(52.0)
                .min_scrolled_height(52.0)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if restart_pending {
                        ui.label("Saved shortcuts take effect after restarting SoulSnip. Current bindings are unchanged.");
                    }
                    if let Some(error) = &self.error {
                        ui.colored_label(egui::Color32::LIGHT_RED, error);
                    }
                });
            ui.horizontal(|ui| {
                let save = ui.button("Save");
                self.save_rect = Some(save.rect);
                if save.clicked() {
                    action = SettingsAction::Save;
                }
                let cancel = ui.button("Cancel");
                self.cancel_rect = Some(cancel.rect);
                if cancel.clicked() {
                    action = SettingsAction::Cancel;
                }
            });
        });
        self.dialog_rect = Some(modal.response.rect);
        if !popup_was_open
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            action = SettingsAction::Cancel;
        }
        action
    }
    fn files_ui(&mut self, ui: &mut egui::Ui) {
        ui.label("Default image folder");
        let full_path = self.image_directory.clone();
        self.image_path_rect = Some(
            ui.add_sized(
                [ui.available_width(), ui.spacing().interact_size.y],
                egui::TextEdit::singleline(&mut self.image_directory),
            )
            .on_hover_text(full_path)
            .rect,
        );
        folder_buttons(ui, &mut self.image_directory, &mut self.error);
        ui.checkbox(&mut self.keep_together, "Keep images and Markdown together");
        if !self.keep_together {
            egui::CollapsingHeader::new("Separate Markdown folder").default_open(true).show(
                ui,
                |ui| {
                    let full_path = self.markdown_directory.clone();
                    self.markdown_path_rect = Some(
                        ui.add_sized(
                            [ui.available_width(), ui.spacing().interact_size.y],
                            egui::TextEdit::singleline(&mut self.markdown_directory),
                        )
                        .on_hover_text(full_path)
                        .rect,
                    );
                    folder_buttons(ui, &mut self.markdown_directory, &mut self.error);
                },
            );
        }
        ui.label("Folder changes apply to future outputs. Existing files stay where they are.");
        ui.separator();
        egui::ComboBox::from_label("Clipboard after saving")
            .selected_text(match self.draft.quick_snip_clipboard {
                QuickSnipClipboardMode::Path => "File path",
                QuickSnipClipboardMode::Image => "Image",
                QuickSnipClipboardMode::Both => "Image and text",
            })
            .show_ui(ui, |ui| {
                for (value, label) in [
                    (QuickSnipClipboardMode::Path, "File path"),
                    (QuickSnipClipboardMode::Image, "Image"),
                    (QuickSnipClipboardMode::Both, "Image and text"),
                ] {
                    if value == QuickSnipClipboardMode::Both && !cfg!(windows) {
                        continue;
                    }
                    ui.selectable_value(&mut self.draft.quick_snip_clipboard, value, label);
                }
            });
        #[cfg(not(windows))]
        ui.label(
            "Alpha: copying image and text together is unavailable. Choose file path or image.",
        );
        ui.checkbox(&mut self.draft.auto_copy_on_save, "Copy automatically when saving");
        ui.checkbox(
            &mut self.draft.prefer_markdown_path_when_notes_exist,
            "Copy Markdown path when notes exist",
        );
        ui.checkbox(
            &mut self.draft.bypass_empty_manifest_notes,
            "Skip Markdown when there are no notes",
        );
        ui.checkbox(
            &mut self.draft.composite_export,
            "Include review comments beside exported image",
        );
        egui::ComboBox::from_label("Export image size")
            .selected_text(match self.draft.image_optimization {
                ImageOptimizationPreset::Max1600 => "Up to 1600 pixels",
                ImageOptimizationPreset::Max1280 => "Up to 1280 pixels",
                ImageOptimizationPreset::Original => "Original size",
            })
            .show_ui(ui, |ui| {
                for (value, label) in [
                    (ImageOptimizationPreset::Max1600, "Up to 1600 pixels"),
                    (ImageOptimizationPreset::Max1280, "Up to 1280 pixels"),
                    (ImageOptimizationPreset::Original, "Original size"),
                ] {
                    ui.selectable_value(&mut self.draft.image_optimization, value, label);
                }
            });
    }
    fn capture_ui(&mut self, ui: &mut egui::Ui) {
        if !crate::capture::native_desktop_integration_available() {
            ui.label(crate::capture::ALPHA_CAPABILITY_NOTE);
            return;
        }
        ui.label("Default capture action");
        ui.radio_value(
            &mut self.draft.default_capture_target,
            CaptureRoutingTarget::AnnotateInStudio,
            "Annotate in SoulSnip",
        );
        ui.radio_value(
            &mut self.draft.default_capture_target,
            CaptureRoutingTarget::QuickCopyClipboard,
            "Quick copy",
        );
        ui.checkbox(&mut self.draft.open_window_after_capture, "Open SoulSnip after capture");
        ui.separator();
        ui.label("Global shortcuts (changes require restarting SoulSnip)");
        for (label, key) in [
            ("Region capture", &mut self.draft.region_hotkey),
            ("Window capture", &mut self.draft.window_hotkey),
            ("Scrolling window", &mut self.draft.scroll_hotkey),
        ] {
            ui.horizontal(|ui| {
                ui.label(label);
                ui.text_edit_singleline(key);
            });
        }
        ui.label("Full screen: PrintScreen. Active monitor: F10. Scrollbar auto: Ctrl+Alt+F9. Shift inverts the default capture action.");
        ui.horizontal(|ui| {
            ui.label("Magnifier zoom");
            ui.radio_value(&mut self.draft.loupe_magnification, 8, "8x");
            ui.radio_value(&mut self.draft.loupe_magnification, 10, "10x");
        });
        ui.horizontal(|ui| {
            ui.label("Maximum scroll slices");
            ui.add(egui::DragValue::new(&mut self.draft.max_scroll_slices).range(2..=128));
        });
        ui.horizontal(|ui| {
            ui.label("Maximum scroll height in pixels");
            ui.add(egui::DragValue::new(&mut self.draft.max_scroll_height_px).range(256..=32_768));
        });
    }
    fn audio_ui(
        &mut self,
        ui: &mut egui::Ui,
        inventory: &crate::audio::AudioInputDevices,
        action: &mut SettingsAction,
    ) {
        egui::ComboBox::from_label("Microphone")
            .selected_text(
                inventory.selection_label(self.draft.preferred_audio_input_id.as_deref()),
            )
            .show_ui(ui, |ui| {
                ui.selectable_value(
                    &mut self.draft.preferred_audio_input_id,
                    None,
                    "Follow system default",
                );
                for device in &inventory.devices {
                    ui.selectable_value(
                        &mut self.draft.preferred_audio_input_id,
                        Some(device.id.clone()),
                        inventory.device_label(device),
                    );
                }
            });
        if let Some(error) = &inventory.error {
            ui.colored_label(egui::Color32::LIGHT_RED, error);
        }
        if let Err(error) = inventory.resolve(self.draft.preferred_audio_input_id.as_deref()) {
            ui.label(error);
        }
        if ui.button("Refresh microphones").clicked() {
            *action = SettingsAction::RefreshAudio;
        }
        ui.label("Uses the same microphone preference as the recording control. No recording is started here.");
    }
    fn general_ui(&mut self, ui: &mut egui::Ui) {
        let desktop_available = crate::capture::native_desktop_integration_available();
        if !desktop_available {
            ui.label(
                "Alpha: closing the window quits SoulSnip. System tray integration is unavailable.",
            );
        }
        ui.add_enabled_ui(desktop_available, |ui| {
            egui::ComboBox::from_label("When closing the window")
                .selected_text(self.draft.window_close_behavior.label())
                .show_ui(ui, |ui| {
                    for value in [
                        WindowCloseBehavior::Ask,
                        WindowCloseBehavior::KeepRunningInTray,
                        WindowCloseBehavior::QuitApplication,
                    ] {
                        ui.selectable_value(
                            &mut self.draft.window_close_behavior,
                            value,
                            value.label(),
                        );
                    }
                });
            ui.checkbox(
                &mut self.draft.single_click_tray_capture,
                "Single-click tray icon to capture",
            );
        });
        ui.checkbox(&mut self.draft.show_status_bar, "Show bottom status bar");
        ui.checkbox(
            &mut self.draft.air_gapped_mode,
            "Offline policy (block external links)",
        ).on_hover_text("Application policy only. Use Windows Firewall or OS isolation to enforce network blocking, including network folders.");
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsAction {
    None,
    Save,
    Cancel,
    RefreshAudio,
}

fn validated_directory_path(raw: &str, router: &PortablePathRouter) -> Result<PathBuf, String> {
    if raw.trim().is_empty() {
        return Err("Choose an existing output folder.".into());
    }
    let expanded = crate::config::expand_env_vars(raw);
    crate::config::config_directory_text(Path::new(&expanded))
        .map_err(|error| error.to_string())?;
    let path = PathBuf::from(expanded);
    let path = if path.is_relative() { router.config_dir.join(path) } else { path };
    crate::config::config_directory_text(&path).map_err(|error| error.to_string())?;
    router.verify_portable_containment(&path).map_err(|e| e.to_string())?;
    let mut ancestor = path.as_path();
    while !ancestor.exists() {
        ancestor = ancestor.parent().ok_or("Output folder has no existing parent")?;
    }
    let canonical_ancestor = std::fs::canonicalize(ancestor).map_err(|e| e.to_string())?;
    crate::config::config_directory_text(&canonical_ancestor).map_err(|error| error.to_string())?;
    router.verify_portable_containment(&canonical_ancestor).map_err(|e| e.to_string())?;
    Ok(path)
}

fn validated_directory(raw: &str, router: &PortablePathRouter) -> Result<PathBuf, String> {
    let path = validated_directory_path(raw, router)?;
    std::fs::create_dir_all(&path).map_err(|e| format!("Cannot create output folder: {e}"))?;
    let canonical = std::fs::canonicalize(&path)
        .map_err(|e| format!("Cannot use folder {}: {e}", path.display()))?;
    crate::config::config_directory_text(&canonical).map_err(|error| error.to_string())?;
    router.verify_portable_containment(&canonical).map_err(|e| e.to_string())?;
    if !canonical.is_dir() {
        return Err("Output path must be a folder.".into());
    }
    let probe = canonical.join(format!(
        ".soulsnip-write-check-{}-{}",
        std::process::id(),
        crate::config::unique_suffix()
    ));
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
        .map_err(|e| format!("Folder is not writable: {e}"))?;
    drop(file);
    std::fs::remove_file(probe).map_err(|e| format!("Cannot clean up folder check: {e}"))?;
    Ok(crate::config::strip_verbatim_prefix(&canonical))
}

fn folder_buttons(ui: &mut egui::Ui, value: &mut String, error: &mut Option<String>) {
    ui.horizontal(|ui| {
        if ui.button("Browse...").clicked() {
            match pick_folder() {
                Ok(Some(path)) => match crate::config::config_directory_text(&path) {
                    Ok(text) => *value = text,
                    Err(err) => *error = Some(err.to_string()),
                },
                Ok(None) => {}
                Err(err) => *error = Some(err),
            }
        }
        if ui.button("Open Folder").clicked()
            && let Err(err) = open_folder(Path::new(value))
        {
            *error = Some(err);
        }
    });
}

#[cfg(windows)]
pub fn pick_folder() -> Result<Option<PathBuf>, String> {
    #[cfg(test)]
    if crate::native_test_io_disabled() {
        return Err("Native dialogs are disabled by the restricted test runner".into());
    }
    use windows::Win32::{System::Com::*, UI::Shell::*};
    // SAFETY: Initializes STA COM for the modal Shell folder picker and uninitializes on drop.
    unsafe {
        let initialized = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        // An existing STA belongs to the host. A different apartment is not safe for this adapter.
        initialized.ok().map_err(|e| format!("Cannot open folder picker: {e}"))?;
        struct ComGuard;
        impl Drop for ComGuard {
            fn drop(&mut self) {
                // SAFETY: Balances the successful `CoInitializeEx` call on this thread.
                unsafe {
                    CoUninitialize();
                }
            }
        }
        let _guard = ComGuard;
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| e.to_string())?;
        dialog
            .SetOptions(
                dialog.GetOptions().map_err(|e| e.to_string())?
                    | FOS_PICKFOLDERS
                    | FOS_FORCEFILESYSTEM
                    | FOS_PATHMUSTEXIST,
            )
            .map_err(|e| e.to_string())?;
        let owner = crate::capture::Win32StudioWindowController::find_main_studio_hwnd()
            .ok_or("SoulSnip window is unavailable for the folder picker")?;
        if let Err(err) = dialog.Show(Some(owner)) {
            if err.code().0 as u32 == 0x800704c7 {
                return Ok(None);
            }
            return Err(err.to_string());
        }
        let path = dialog
            .GetResult()
            .and_then(|item| item.GetDisplayName(SIGDN_FILESYSPATH))
            .map_err(|e| e.to_string())?;
        let text = path.to_string().map_err(|e| e.to_string());
        CoTaskMemFree(Some(path.0 as *const _));
        Ok(Some(PathBuf::from(text?)))
    }
}
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn pick_folder() -> Result<Option<PathBuf>, String> {
    #[cfg(test)]
    if crate::native_test_io_disabled() {
        return Err("Native dialogs are disabled by the restricted test runner".into());
    }
    Ok(rfd::FileDialog::new().set_title("Choose folder").pick_folder())
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub fn pick_folder() -> Result<Option<PathBuf>, String> {
    Err("Native folder browsing is unavailable on this platform.".into())
}

#[cfg(windows)]
fn system_explorer_path() -> Result<PathBuf, String> {
    use std::os::windows::ffi::OsStringExt;
    #[link(name = "kernel32")]
    // SAFETY: Standard Win32 kernel32 `GetWindowsDirectoryW` ABI declaration.
    unsafe extern "system" {
        fn GetWindowsDirectoryW(buffer: *mut u16, size: u32) -> u32;
    }
    let mut buffer = vec![0u16; 32768];
    // Resolve from the OS, not PATH, the application directory, or an environment variable.
    // SAFETY: `buffer` has `buffer.len()` writable UTF-16 elements for `GetWindowsDirectoryW`.
    let len = unsafe { GetWindowsDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    if len == 0 || len >= buffer.len() {
        return Err("Could not resolve the Windows directory.".into());
    }
    let directory = PathBuf::from(std::ffi::OsString::from_wide(&buffer[..len]));
    if !directory.is_absolute() {
        return Err("Windows directory was not an absolute path.".into());
    }
    Ok(directory.join("explorer.exe"))
}

#[cfg(windows)]
fn open_folder(path: &Path) -> Result<(), String> {
    #[cfg(test)]
    if crate::native_test_io_disabled() {
        return Err("Native folder opening is disabled by the restricted test runner".into());
    }
    if !path.is_dir() {
        return Err("Choose an existing folder before opening it.".into());
    }
    std::process::Command::new(system_explorer_path()?)
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn portable_folder_command(path: &Path) -> std::process::Command {
    #[cfg(target_os = "macos")]
    let executable = "/usr/bin/open";
    #[cfg(target_os = "linux")]
    let executable = "/usr/bin/xdg-open";
    let mut command = std::process::Command::new(executable);
    command.arg(path);
    command
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn open_folder(path: &Path) -> Result<(), String> {
    #[cfg(test)]
    if crate::native_test_io_disabled() {
        return Err("Native folder opening is disabled by the restricted test runner".into());
    }
    if !path.is_dir() {
        return Err("Choose an existing folder before opening it.".into());
    }
    // Canonical absolute paths cannot be interpreted as command options. No shell is used.
    let absolute = path.canonicalize().map_err(|error| error.to_string())?;
    let status = portable_folder_command(&absolute)
        .status()
        .map_err(|error| format!("Cannot open folder: {error}"))?;
    if !status.success() {
        return Err(format!("The system folder opener failed ({status})."));
    }
    Ok(())
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn open_folder(_path: &Path) -> Result<(), String> {
    Err("Opening folders is unavailable on this platform.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alpha_settings_rejects_lossy_directories_before_creating_a_substitute() {
        let root = std::env::temp_dir()
            .join(format!("soulsnip-lossless-settings-{}", crate::config::unique_suffix()));
        std::fs::create_dir_all(&root).unwrap();
        let router = crate::config::resolve_portable_paths(&root, Some(&root));
        let config = SoulSnipConfig {
            save_directory: root.join("trailing "),
            export_directory: root.join("trailing "),
            ..Default::default()
        };
        let mut dialog = SettingsDialog::new(&config);
        assert!(dialog.error.as_deref().is_some_and(|error| error.contains("cannot preserve")));
        assert!(dialog.image_directory.is_empty());
        assert!(dialog.validated(&router).is_err());
        assert_eq!(dialog.original, config);
        assert_eq!(dialog.draft, config);
        dialog.image_directory = root.join("different-invalid\"").to_str().unwrap().to_owned();
        assert!(dialog.validated(&router).is_err());
        dialog.image_directory = root.join("valid-new-folder").to_str().unwrap().to_owned();
        dialog.keep_together = false;
        dialog.markdown_directory = root.join("invalid-notes ").to_str().unwrap().to_owned();
        assert!(dialog.validated(&router).is_err());
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    #[cfg(unix)]
    fn alpha_settings_never_uses_replacement_characters_for_non_utf8_paths() {
        use std::os::unix::ffi::OsStringExt;
        let invalid = PathBuf::from(std::ffi::OsString::from_vec(b"/tmp/settings-\xff".to_vec()));
        let config = SoulSnipConfig {
            save_directory: invalid.clone(),
            export_directory: invalid,
            ..Default::default()
        };
        let dialog = SettingsDialog::new(&config);
        assert!(dialog.image_directory.is_empty() && dialog.markdown_directory.is_empty());
        assert!(dialog.error.as_deref().is_some_and(|error| error.contains("not valid UTF-8")));
        assert_eq!(dialog.original, config);
        let root = std::env::temp_dir();
        let router = crate::config::resolve_portable_paths(&root, Some(&root));
        assert!(dialog.validated(&router).is_err());
    }

    #[test]
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn alpha_folder_launcher_passes_one_literal_path_without_a_shell() {
        let path = Path::new("/tmp/alpha folder; $(no command)");
        let command = portable_folder_command(path);
        assert!(Path::new(command.get_program()).is_absolute());
        assert_eq!(command.get_args().collect::<Vec<_>>(), vec![path.as_os_str()]);
        #[cfg(target_os = "linux")]
        assert_eq!(command.get_program(), "/usr/bin/xdg-open");
        #[cfg(target_os = "macos")]
        assert_eq!(command.get_program(), "/usr/bin/open");
    }
    #[test]
    #[cfg(windows)]
    fn security_folder_launcher_uses_absolute_system_executable() {
        let executable = system_explorer_path().unwrap();
        assert!(executable.is_absolute());
        assert_eq!(executable.file_name().unwrap(), "explorer.exe");
        assert!(executable.is_file());
    }
    #[test]
    fn ux025_capture_bindings_reject_app_commands_and_generated_shift_conflicts() {
        let root = std::env::temp_dir()
            .join(format!("soulsnip-command-reservations-{}", crate::config::unique_suffix()));
        std::fs::create_dir_all(&root).unwrap();
        let router = crate::config::resolve_portable_paths(&root, Some(&root));
        let config = SoulSnipConfig::for_router(&router);
        for spec in [
            "Ctrl+S",
            "Ctrl+Shift+S",
            "Ctrl+R",
            "Ctrl+Tab",
            "Ctrl+Shift+Tab",
            "Ctrl+,",
            "Space",
            "V",
            "H",
            "R",
            "Shift+R",
            "F1",
            "Alt+F4",
        ] {
            let mut dialog = SettingsDialog::new(&config);
            dialog.draft.region_hotkey = spec.into();
            assert!(dialog.validated(&router).is_err(), "{spec} must retain its app command");
        }
        let comma = crate::capture::HotkeyChord::new(true, false, false, false, "Comma");
        assert_eq!(
            crate::topbar::app_command_conflicting_with_capture(&comma),
            Some(crate::topbar::TopBarCommand::OpenSettings)
        );
        let mut candidate = config.to_hotkey_daemon_config();
        candidate.region_snip_base_key = "Ctrl+S".into();
        let generated = crate::capture::build_win32_hotkey_bindings(&candidate);
        assert!(
            generated
                .iter()
                .any(|binding| format_canonical_hotkey(&binding.chord) == "Ctrl+Shift+S"
                    && crate::topbar::app_command_conflicting_with_capture(&binding.chord)
                        == Some(crate::topbar::TopBarCommand::SaveDocumentAs))
        );
        let mut allowed = SettingsDialog::new(&config);
        allowed.draft.region_hotkey = "Ctrl+Alt+F8".into();
        assert!(allowed.validated(&router).is_ok());
        assert!(root.starts_with(std::env::temp_dir()));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn ux025_dialog_geometry_and_full_width_paths_stay_stable_across_sections() {
        let ctx = egui::Context::default();
        let config = SoulSnipConfig {
            save_directory: PathBuf::from(
                "C:/Users/Example/AppData/Roaming/SoulSnip/capture images",
            ),
            export_directory: PathBuf::from(
                "C:/Users/Example/AppData/Roaming/SoulSnip/markdown exports",
            ),
            ..Default::default()
        };
        let mut dialog = SettingsDialog::new(&config);
        let inventory = crate::audio::AudioInputDevices::default();
        for height in [800.0, 480.0] {
            let mut positions = Vec::new();
            for section in [
                SettingsSection::Files,
                SettingsSection::Capture,
                SettingsSection::Audio,
                SettingsSection::General,
            ] {
                dialog.section = section;
                for _ in 0..2 {
                    let _ = ctx.run_ui(
                        egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(1280.0, height),
                            )),
                            ..Default::default()
                        },
                        |_| {
                            dialog.render(&ctx, &inventory, false);
                        },
                    );
                }
                let bounds = dialog.dialog_rect.unwrap();
                assert!(bounds.min.y >= 0.0 && bounds.max.y <= height, "{section:?}: {bounds:?}");
                positions.push((dialog.tabs_rect.unwrap(), dialog.save_rect.unwrap(), bounds));
                if section == SettingsSection::Files {
                    assert!(dialog.image_path_rect.unwrap().width() > bounds.width() - 40.0);
                    assert!(dialog.markdown_path_rect.unwrap().width() > bounds.width() - 65.0);
                }
            }
            for (tabs, save, bounds) in &positions[1..] {
                assert!((tabs.min.y - positions[0].0.min.y).abs() < 1.0);
                assert!((save.min.y - positions[0].1.min.y).abs() < 1.0);
                assert!((bounds.height() - positions[0].2.height()).abs() < 1.0);
            }
        }
    }

    #[test]
    fn ux025_split_paths_validation_unknown_entries_and_portable_rejection() {
        let root = std::env::temp_dir()
            .join(format!("soulsnip-settings-{}", crate::config::unique_suffix()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join(".portable"), b"").unwrap();
        let router = crate::config::resolve_portable_paths(&root, None);
        let mut config = SoulSnipConfig::for_router(&router);
        config.custom_entries.insert("Custom.FutureSetting".into(), "preserved".into());
        let mut draft = SettingsDialog::new(&config);
        assert!(!draft.keep_together);
        assert_eq!(draft.draft, config);
        let validated = draft.validated(&router).unwrap();
        assert_eq!(validated.save_directory, config.save_directory);
        assert_eq!(validated.export_directory, config.export_directory);
        draft.keep_together = true;
        let together = draft.validated(&router).unwrap();
        assert_eq!(together.save_directory, together.export_directory);
        assert_eq!(together.custom_entries, config.custom_entries);
        draft.image_directory = root.parent().unwrap().display().to_string();
        assert!(draft.validated(&router).unwrap_err().contains("Portable"));
        draft.image_directory = root.join("captures").display().to_string();
        draft.draft.window_hotkey = " f9 ".into();
        assert!(draft.validated(&router).unwrap_err().contains("already used"));
        draft.draft.window_hotkey = "Ctrl+Alt+F9".into();
        assert!(draft.validated(&router).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
}
