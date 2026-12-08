//! Hotkey normalization, Win32 encoding and capture routing rules.
use super::*;

/// Win32 `MOD_ALT` modifier flag (`0x0001`) for `RegisterHotKey`.
pub const WIN32_MOD_ALT: u32 = 0x0001;

/// Win32 `MOD_CONTROL` modifier flag (`0x0002`) for `RegisterHotKey`.
pub const WIN32_MOD_CONTROL: u32 = 0x0002;

/// Win32 `MOD_SHIFT` modifier flag (`0x0004`) for `RegisterHotKey`.
pub const WIN32_MOD_SHIFT: u32 = 0x0004;

/// Win32 `MOD_WIN` modifier flag (`0x0008`) for `RegisterHotKey`.
pub const WIN32_MOD_WIN: u32 = 0x0008;

/// Win32 `MOD_NOREPEAT` modifier flag (`0x4000`) preventing auto-repeat spam while a global hotkey is held.
pub const WIN32_MOD_NOREPEAT: u32 = 0x4000;

/// Capture geometry mode triggered by a global hotkey or topbar command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureMode {
    RegionSnip,
    FullscreenSnip,
    ActiveMonitorSnip,
    SingleWindow,
    ScrollingWindow,
    ScrollbarAutoCapture,
}

/// Post-capture action target governed by unified single-modifier routing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CaptureRoutingTarget {
    #[default]
    AnnotateInStudio,
    QuickCopyClipboard,
}

impl CaptureRoutingTarget {
    /// Inverts the routing target when the single routing modifier (`Shift`) is held.
    pub fn inverted(self) -> Self {
        match self {
            Self::AnnotateInStudio => Self::QuickCopyClipboard,
            Self::QuickCopyClipboard => Self::AnnotateInStudio,
        }
    }
}

/// Normalized global hotkey chord supporting function keys (`F9`, `F10`), `PrintScreen`, and modifiers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HotkeyChord {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    pub key: String,
}

impl HotkeyChord {
    pub fn new(ctrl: bool, alt: bool, shift: bool, win: bool, key: impl Into<String>) -> Self {
        Self { ctrl, alt, shift, win, key: key.into() }
    }
}

/// Normalizes a raw key token into a canonical key name (`F1`..`F24`, `PrintScreen`, `A`..`Z`, `0`..`9`).
fn normalize_key_token(raw_token: &str) -> Result<String, CaptureError> {
    let trimmed = raw_token.trim();
    if trimmed.is_empty() {
        return Err(CaptureError::InvalidHotkeySpec(
            "Missing base key in hotkey specification".to_owned(),
        ));
    }

    let upper = trimmed.to_ascii_uppercase();
    match upper.as_str() {
        "PRINTSCREEN" | "PRTSC" | "PRTSCN" | "SNAPSHOT" | "VK_SNAPSHOT" => {
            return Ok("PrintScreen".to_owned());
        }
        "ESC" | "ESCAPE" => return Ok("Escape".to_owned()),
        "ENTER" | "RETURN" => return Ok("Enter".to_owned()),
        "SPACE" => return Ok("Space".to_owned()),
        "TAB" => return Ok("Tab".to_owned()),
        _ => {}
    }

    if let Some(num_str) = upper.strip_prefix('F')
        && let Ok(n) = num_str.parse::<u8>()
        && (1..=24).contains(&n)
    {
        return Ok(format!("F{n}"));
    }

    if upper.len() == 1 {
        let ch = upper.chars().next().unwrap();
        if ch.is_ascii_alphanumeric() {
            return Ok(ch.to_string());
        }
    }

    Err(CaptureError::InvalidHotkeySpec(format!("Unsupported key token: '{trimmed}'")))
}

/// Maps a canonical or raw hotkey base key token (`"F1"`..`"F24"`, `"PrintScreen"`, `"Escape"`, `"Enter"`,
/// `"Space"`, `"Tab"`, `"A"`..`"Z"`, `"0"`..`"9"`) to its Win32 virtual-key code (`VK_*`).
pub fn hotkey_key_to_win32_vk(key: &str) -> Result<u32, CaptureError> {
    let canonical = normalize_key_token(key)?;
    match canonical.as_str() {
        "PrintScreen" => return Ok(0x2C), // VK_SNAPSHOT
        "Escape" => return Ok(0x1B),      // VK_ESCAPE
        "Enter" => return Ok(0x0D),       // VK_RETURN
        "Space" => return Ok(0x20),       // VK_SPACE
        "Tab" => return Ok(0x09),         // VK_TAB
        _ => {}
    }

    if let Some(num_str) = canonical.strip_prefix('F')
        && let Ok(n) = num_str.parse::<u32>()
        && (1..=24).contains(&n)
    {
        return Ok(0x70 + (n - 1)); // VK_F1 (0x70) .. VK_F24 (0x87)
    }

    if canonical.len() == 1 {
        let ch = canonical.chars().next().unwrap();
        if ch.is_ascii_uppercase() || ch.is_ascii_digit() {
            return Ok(ch as u32);
        }
    }

    Err(CaptureError::InvalidHotkeySpec(format!("No Win32 virtual-key mapping for '{key}'")))
}

/// Maps a Win32 virtual-key code (`VK_*`) back to a canonical key name.
pub fn win32_vk_to_hotkey_key(vk: u32) -> Option<String> {
    match vk {
        0x2C => Some("PrintScreen".to_owned()),
        0x1B => Some("Escape".to_owned()),
        0x0D => Some("Enter".to_owned()),
        0x20 => Some("Space".to_owned()),
        0x09 => Some("Tab".to_owned()),
        0x70..=0x87 => Some(format!("F{}", (vk - 0x70) + 1)),
        0x41..=0x5A | 0x30..=0x39 => char::from_u32(vk).map(|c| c.to_string()),
        _ => None,
    }
}

/// Encodes `HotkeyChord` modifiers into Win32 `RegisterHotKey` `fsModifiers` bitflags.
pub fn encode_win32_hotkey_modifiers(chord: &HotkeyChord, include_norepeat: bool) -> u32 {
    let mut mods = 0u32;
    if chord.alt {
        mods |= WIN32_MOD_ALT;
    }
    if chord.ctrl {
        mods |= WIN32_MOD_CONTROL;
    }
    if chord.shift {
        mods |= WIN32_MOD_SHIFT;
    }
    if chord.win {
        mods |= WIN32_MOD_WIN;
    }
    if include_norepeat {
        mods |= WIN32_MOD_NOREPEAT;
    }
    mods
}

/// Encodes a `HotkeyChord` into a Win32 `WM_HOTKEY` `LPARAM` (`MAKELPARAM(fsModifiers, vk)`).
pub fn encode_win32_wm_hotkey_lparam(chord: &HotkeyChord) -> Result<isize, CaptureError> {
    let vk = hotkey_key_to_win32_vk(&chord.key)?;
    let mods = encode_win32_hotkey_modifiers(chord, false);
    let packed = ((vk & 0xFFFF) << 16) | (mods & 0xFFFF);
    Ok(packed as isize)
}

/// Decodes a Win32 `WM_HOTKEY` `LPARAM` (`low_word = fsModifiers`, `high_word = vk`) into a canonical `HotkeyChord`.
pub fn decode_win32_wm_hotkey_lparam(lparam: isize) -> Option<HotkeyChord> {
    let raw = lparam as usize as u32;
    let mods = raw & 0xFFFF;
    let vk = (raw >> 16) & 0xFFFF;
    let key = win32_vk_to_hotkey_key(vk)?;
    Some(HotkeyChord {
        ctrl: (mods & WIN32_MOD_CONTROL) != 0,
        alt: (mods & WIN32_MOD_ALT) != 0,
        shift: (mods & WIN32_MOD_SHIFT) != 0,
        win: (mods & WIN32_MOD_WIN) != 0,
        key,
    })
}

/// Parses and normalizes human-readable (`"Shift+F9"`, `"Ctrl+Alt+S"`, `"PrintScreen"`) or AutoHotkey-style
/// (`"+F9"`, `"^!s"`, `"$+PrintScreen"`) hotkey strings into a canonical `HotkeyChord`.
pub fn parse_and_normalize_hotkey(spec: &str) -> Result<HotkeyChord, CaptureError> {
    let mut working = spec.trim();
    if working.is_empty() {
        return Err(CaptureError::InvalidHotkeySpec(
            "Hotkey specification cannot be empty".to_owned(),
        ));
    }

    let mut ctrl = false;
    let mut alt = false;
    let mut shift = false;
    let mut win = false;

    while let Some(first) = working.chars().next() {
        match first {
            '$' | '~' | '*' => {
                working = &working[first.len_utf8()..];
            }
            '^' => {
                ctrl = true;
                working = &working[1..];
            }
            '!' => {
                alt = true;
                working = &working[1..];
            }
            '+' if !working[1..].contains('+') && working.len() > 1 => {
                shift = true;
                working = &working[1..];
            }
            '#' => {
                win = true;
                working = &working[1..];
            }
            _ => break,
        }
    }

    let parts: Vec<&str> = working.split('+').map(str::trim).filter(|s| !s.is_empty()).collect();

    if parts.is_empty() {
        return Err(CaptureError::InvalidHotkeySpec(format!("No base key found in '{spec}'")));
    }

    let mut base_key: Option<String> = None;
    for (idx, part) in parts.iter().enumerate() {
        let upper = part.to_ascii_uppercase();
        let is_last = idx + 1 == parts.len();
        match upper.as_str() {
            "CTRL" | "CONTROL" | "LCTRL" | "RCTRL" if !is_last => ctrl = true,
            "ALT" | "LALT" | "RALT" if !is_last => alt = true,
            "SHIFT" | "LSHIFT" | "RSHIFT" if !is_last => shift = true,
            "WIN" | "SUPER" | "META" | "CMD" | "COMMAND" if !is_last => win = true,
            _ => {
                if !is_last {
                    return Err(CaptureError::InvalidHotkeySpec(format!(
                        "Unknown modifier '{part}' in '{spec}'"
                    )));
                }
                base_key = Some(normalize_key_token(part)?);
            }
        }
    }

    let key = base_key
        .ok_or_else(|| CaptureError::InvalidHotkeySpec(format!("Missing base key in '{spec}'")))?;

    Ok(HotkeyChord { ctrl, alt, shift, win, key })
}

/// Formats a `HotkeyChord` into deterministic canonical notation (e.g. `"Ctrl+Shift+F9"`, `"PrintScreen"`).
pub fn format_canonical_hotkey(chord: &HotkeyChord) -> String {
    let mut tokens = Vec::with_capacity(5);
    if chord.ctrl {
        tokens.push("Ctrl");
    }
    if chord.alt {
        tokens.push("Alt");
    }
    if chord.shift {
        tokens.push("Shift");
    }
    if chord.win {
        tokens.push("Win");
    }
    tokens.push(chord.key.as_str());
    tokens.join("+")
}

/// Configuration for the resident global hotkey daemon.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HotkeyDaemonConfig {
    pub region_snip_base_key: String,
    pub fullscreen_snip_base_key: String,
    pub active_monitor_base_key: String,
    pub single_window_hotkey: String,
    pub scrolling_window_hotkey: String,
    /// When `true`, holding `Shift` inverts `default_target` across all capture modes.
    pub single_modifier_shift_inverts: bool,
    pub default_target: CaptureRoutingTarget,
    /// Suppresses Windows 11 Snipping Tool `PrintScreen` hijack.
    pub suppress_windows_printscreen_hijack: bool,
}

impl Default for HotkeyDaemonConfig {
    fn default() -> Self {
        Self {
            region_snip_base_key: "F9".to_owned(),
            fullscreen_snip_base_key: "PrintScreen".to_owned(),
            active_monitor_base_key: "F10".to_owned(),
            single_window_hotkey: "Alt+F9".to_owned(),
            scrolling_window_hotkey: "Ctrl+Shift+F9".to_owned(),
            single_modifier_shift_inverts: true,
            default_target: CaptureRoutingTarget::AnnotateInStudio,
            suppress_windows_printscreen_hijack: true,
        }
    }
}

/// Descriptor for a single OS-level Win32 `RegisterHotKey` binding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Win32HotkeyBinding {
    pub hotkey_id: i32,
    pub chord: HotkeyChord,
    pub mode: CaptureMode,
    pub routing_target: CaptureRoutingTarget,
    pub win32_modifiers: u32,
    pub win32_vk: u32,
    pub is_registered_os: bool,
}

/// Auditable receipt produced when registering or unregistering OS-level Win32 global hotkeys.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Win32HotkeyRegistrationReceipt {
    pub registered_count: usize,
    pub unregistered_count: usize,
    pub active_hotkey_ids: Vec<i32>,
    pub modal_suspended: bool,
    pub printscreen_bound: bool,
}

/// Builds the complete set of OS-level Win32 `RegisterHotKey` bindings for `config`, including both
/// exact base chords (`F9`, `PrintScreen`, `F10`, `Alt+F9`, `Ctrl+Shift+F9`) and single-modifier `Shift`
/// routing-inversion chords (`Shift+F9`, `Shift+PrintScreen`, `Shift+F10`, `Alt+Shift+F9`).
pub fn build_win32_hotkey_bindings(config: &HotkeyDaemonConfig) -> Vec<Win32HotkeyBinding> {
    let mode_specs: [(CaptureMode, &str); 5] = [
        (CaptureMode::RegionSnip, config.region_snip_base_key.as_str()),
        (CaptureMode::FullscreenSnip, config.fullscreen_snip_base_key.as_str()),
        (CaptureMode::ActiveMonitorSnip, config.active_monitor_base_key.as_str()),
        (CaptureMode::SingleWindow, config.single_window_hotkey.as_str()),
        (CaptureMode::ScrollingWindow, config.scrolling_window_hotkey.as_str()),
    ];

    let mut parsed_exact: Vec<(CaptureMode, HotkeyChord)> = Vec::with_capacity(5);
    for (mode, spec) in mode_specs {
        if let Ok(chord) = parse_and_normalize_hotkey(spec) {
            parsed_exact.push((mode, chord));
        }
    }

    let mut bindings = Vec::with_capacity(10);
    let mut next_id = WIN32_HOTKEY_ID_BASE.saturating_add(1);

    let push_binding = |bindings: &mut Vec<Win32HotkeyBinding>,
                        next_id: &mut i32,
                        chord: HotkeyChord,
                        mode: CaptureMode,
                        routing_target: CaptureRoutingTarget| {
        let already_present = bindings.iter().any(|b| {
            b.chord.ctrl == chord.ctrl
                && b.chord.alt == chord.alt
                && b.chord.shift == chord.shift
                && b.chord.win == chord.win
                && b.chord.key.eq_ignore_ascii_case(&chord.key)
        });
        if already_present {
            return;
        }
        if let Ok(vk) = hotkey_key_to_win32_vk(&chord.key) {
            let win32_modifiers = encode_win32_hotkey_modifiers(&chord, true);
            let id = *next_id;
            *next_id = next_id.saturating_add(1);
            bindings.push(Win32HotkeyBinding {
                hotkey_id: id,
                chord,
                mode,
                routing_target,
                win32_modifiers,
                win32_vk: vk,
                is_registered_os: false,
            });
        }
    };

    for (mode, base_chord) in &parsed_exact {
        push_binding(&mut bindings, &mut next_id, base_chord.clone(), *mode, config.default_target);

        if config.single_modifier_shift_inverts && !base_chord.shift {
            let mut shift_chord = base_chord.clone();
            shift_chord.shift = true;
            let conflicts_with_exact = parsed_exact.iter().any(|(_, exact)| {
                exact.ctrl == shift_chord.ctrl
                    && exact.alt == shift_chord.alt
                    && exact.shift == shift_chord.shift
                    && exact.win == shift_chord.win
                    && exact.key.eq_ignore_ascii_case(&shift_chord.key)
            });
            if !conflicts_with_exact {
                push_binding(
                    &mut bindings,
                    &mut next_id,
                    shift_chord,
                    *mode,
                    config.default_target.inverted(),
                );
            }
        }
    }

    // Also register the dedicated Scrollbar Auto Capture global chord (`Ctrl+Alt+F9`)
    // so it works even while SoulSnip is unfocused or parked in the system tray.
    let scrollbar_auto_chord = HotkeyChord::new(true, true, false, false, "F9");
    push_binding(
        &mut bindings,
        &mut next_id,
        scrollbar_auto_chord,
        CaptureMode::ScrollbarAutoCapture,
        config.default_target,
    );

    bindings
}

/// Evaluates unified single-modifier capture routing, multi-chord window/scrolling
/// hotkeys, and modal hook suspension.
pub fn route_capture_hotkey(
    chord: &HotkeyChord,
    config: &HotkeyDaemonConfig,
    hooks_suspended: bool,
) -> Option<(CaptureMode, CaptureRoutingTarget)> {
    if hooks_suspended {
        return None;
    }

    let mode_specs: [(CaptureMode, &str); 5] = [
        (CaptureMode::ScrollingWindow, config.scrolling_window_hotkey.as_str()),
        (CaptureMode::SingleWindow, config.single_window_hotkey.as_str()),
        (CaptureMode::RegionSnip, config.region_snip_base_key.as_str()),
        (CaptureMode::FullscreenSnip, config.fullscreen_snip_base_key.as_str()),
        (CaptureMode::ActiveMonitorSnip, config.active_monitor_base_key.as_str()),
    ];

    let mut parsed_specs = Vec::with_capacity(6);
    for (mode, spec) in mode_specs {
        if let Ok(bound) = parse_and_normalize_hotkey(spec) {
            parsed_specs.push((mode, bound));
        }
    }
    parsed_specs.push((
        CaptureMode::ScrollbarAutoCapture,
        HotkeyChord::new(true, true, false, false, "F9"),
    ));

    // Pass 1: Exact modifier + base key match
    for (mode, bound) in &parsed_specs {
        if chord.ctrl == bound.ctrl
            && chord.alt == bound.alt
            && chord.shift == bound.shift
            && chord.win == bound.win
            && chord.key.eq_ignore_ascii_case(&bound.key)
        {
            return Some((*mode, config.default_target));
        }
    }

    // Pass 2: Single-modifier Shift inversion match
    if chord.shift && config.single_modifier_shift_inverts {
        for (mode, bound) in &parsed_specs {
            if !bound.shift
                && chord.ctrl == bound.ctrl
                && chord.alt == bound.alt
                && chord.win == bound.win
                && chord.key.eq_ignore_ascii_case(&bound.key)
            {
                return Some((*mode, config.default_target.inverted()));
            }
        }
    }

    None
}
