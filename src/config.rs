//! Portable path routing, INI configuration parsing and persistence, autonaming, and release documentation checks.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use crate::capture::{
    CaptureRoutingTarget, DEFAULT_LOUPE_MAGNIFICATION, DEFAULT_MAX_SCROLL_SLICES,
    DEFAULT_MAX_STITCH_HEIGHT_PX, MagnifierLoupe, format_canonical_hotkey,
    parse_and_normalize_hotkey,
};
use crate::manifest::DEFAULT_BYPASS_EMPTY_NOTES;

/// Canonical configuration filename stored in the active configuration root.
pub const CONFIG_FILE_NAME: &str = "config.ini";

/// Marker filename that activates self-contained Portable Mode when present in the application root.
pub const PORTABLE_MARKER_FILE_NAME: &str = ".portable";

/// Default subdirectory name for saved Smart PNG screen captures.
pub const DEFAULT_CAPTURES_SUBDIR: &str = "captures";

/// Default subdirectory name for exported AI Markdown manifests and bundles.
pub const DEFAULT_EXPORTS_SUBDIR: &str = "exports";

/// Default application directory name under `%APPDATA%` when running in non-portable installed mode.
pub const APP_DIRECTORY_NAME: &str = "SoulSnip";

/// Default prefix used when no active process or window name is available during autonaming.
pub const DEFAULT_AUTONAME_PREFIX: &str = "SoulSnip";

/// Default public release Support & Donate URL on Itch.io.
pub const DEFAULT_SUPPORT_DONATE_URL: &str = "https://kynous.itch.io/soulsnip";

/// Canonical standalone MIT license filename at the repository root.
pub const LICENSE_MIT_FILE_NAME: &str = "LICENSE-MIT";

/// Canonical standalone Apache-2.0 license filename at the repository root.
pub const LICENSE_APACHE_FILE_NAME: &str = "LICENSE-APACHE";

/// Canonical public release README filename at the repository root.
pub const README_FILE_NAME: &str = "README.md";

/// Canonical SPDX dual-license expression for SoulSnip public distribution.
pub const DUAL_LICENSE_SPDX: &str = "MIT OR Apache-2.0";

/// Forbidden Windows/POSIX filename characters that must be stripped during autonaming.
pub const FORBIDDEN_FILENAME_CHARS: &[char] = &['\\', '/', ':', '*', '?', '"', '<', '>', '|'];

/// Sanitizes a raw window title, process name, or user filename stem by stripping all forbidden
/// characters (`\`, `/`, `:`, `*`, `?`, `"`, `<`, `>`, `|`) and control characters, collapsing
/// consecutive whitespace/underscores into `_`, and trimming leading/trailing dots and underscores.
pub fn sanitize_filename_component(raw: &str) -> String {
    let mut cleaned = String::with_capacity(raw.len());
    let mut last_was_sep = false;

    for ch in raw.chars() {
        if ch.is_control() || FORBIDDEN_FILENAME_CHARS.contains(&ch) {
            if !last_was_sep && !cleaned.is_empty() {
                cleaned.push('_');
                last_was_sep = true;
            }
            continue;
        }
        if ch.is_whitespace() || ch == '_' {
            if !last_was_sep && !cleaned.is_empty() {
                cleaned.push('_');
                last_was_sep = true;
            }
            continue;
        }
        cleaned.push(ch);
        last_was_sep = false;
    }

    cleaned.trim_matches(|c: char| c == '_' || c == '.' || c.is_whitespace()).to_owned()
}

/// Sanitizes live user input inside the `Name:` `TextEdit` while the editor has focus.
///
/// Strips forbidden characters (`FORBIDDEN_FILENAME_CHARS`), collapses consecutive whitespace/underscores
/// into a single `_`, and trims leading `_`/`.`/whitespace, while preserving a single trailing `_` or `.`
/// so typing separator characters mid-word never truncates the user's in-progress filename stem.
pub fn sanitize_filename_input_while_editing(raw: &str) -> String {
    let mut cleaned = String::with_capacity(raw.len());
    let mut last_was_sep = false;

    for ch in raw.chars() {
        if ch.is_control() || FORBIDDEN_FILENAME_CHARS.contains(&ch) {
            if !last_was_sep && !cleaned.is_empty() {
                cleaned.push('_');
                last_was_sep = true;
            }
            continue;
        }
        if ch.is_whitespace() || ch == '_' {
            if !last_was_sep && !cleaned.is_empty() {
                cleaned.push('_');
                last_was_sep = true;
            }
            continue;
        }
        cleaned.push(ch);
        last_was_sep = false;
    }

    cleaned.trim_start_matches(|c: char| c == '_' || c == '.' || c.is_whitespace()).to_owned()
}

/// Formats a calendar timestamp as `YYYY-MM-DD_HH-mm`.
pub fn format_timestamp_ymd_hm(year: u16, month: u16, day: u16, hour: u16, minute: u16) -> String {
    let m = month.clamp(1, 12);
    let d = day.clamp(1, 31);
    let h = hour.min(23);
    let min = minute.min(59);
    format!("{year:04}-{m:02}-{d:02}_{h:02}-{min:02}")
}

/// Computes the current calendar timestamp formatted as `YYYY-MM-DD_HH-mm`.
pub fn current_timestamp_ymd_hm() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(1_775_139_120);

    let days = secs.div_euclid(86_400);
    let rem_secs = secs.rem_euclid(86_400);
    let hour = (rem_secs / 3_600) as u16;
    let minute = ((rem_secs % 3_600) / 60) as u16;

    // Civil date from days since 1970-01-01 (Howard Hinnant algorithm)
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u32;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = (if m <= 2 { y + 1 } else { y }).clamp(1970, 9999) as u16;

    format_timestamp_ymd_hm(year, m as u16, d as u16, hour, minute)
}

/// Formats an autonamed capture base name as `<ProcessOrWindowName>_<YYYY-MM-DD_HH-mm>`.
///
/// Falls back to `SoulSnip_<YYYY-MM-DD_HH-mm>` when `process_or_window_name` is `None` or sanitizes to empty.
pub fn format_autoname(process_or_window_name: Option<&str>, timestamp: &str) -> String {
    let prefix = process_or_window_name
        .map(sanitize_filename_component)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_AUTONAME_PREFIX.to_owned());

    let clean_ts = sanitize_filename_component(timestamp);
    let effective_ts = if clean_ts.is_empty() { current_timestamp_ymd_hm() } else { clean_ts };

    format!("{prefix}_{effective_ts}")
}

/// Generates a default autonamed base filename `<ProcessOrWindowName>_<YYYY-MM-DD_HH-mm>` using the current timestamp.
pub fn generate_default_autoname(process_or_window_name: Option<&str>) -> String {
    format_autoname(process_or_window_name, &current_timestamp_ymd_hm())
}

/// Quick-toggle clipboard scenario exposed in the Notations / Quick Export settings bar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum QuickClipMode {
    /// One editable Smart PNG attachment with embedded Markdown.
    SmartPng,
    /// Copies the Markdown/image file path as plain text (`Clip: Path`, ideal for local agent sessions).
    #[default]
    Path,
    /// Copies the exported PNG and Markdown as two filesystem attachments.
    Files,
}

impl QuickClipMode {
    pub fn action_label(self) -> &'static str {
        match self {
            Self::SmartPng => "Copy SmartPNG",
            Self::Files => "Separate PNG and Markdown",
            Self::Path => "Copy local Markdown/Image Path",
        }
    }

    pub fn action_tooltip(self) -> &'static str {
        match self {
            Self::SmartPng => {
                "A self-contained file containing image, Markdown, and editable data. Useful when the receiving AI or tool can explicitly extract that metadata. Uploading it as an image alone does not guarantee the notes are read."
            }
            Self::Files => {
                "The more reliable cloud workflow because both are explicitly provided. Subsequent messages could contain only updated Markdown, provided the original image remains accessible. Use a unique image name or ID and its dimensions, and keep coordinates tied to that unchanged image."
            }
            Self::Path => {
                "Usually the lightest handoff for a CLI/IDE agent. The agent opens the Markdown, follows its local PNG reference, and inspects the image. This requires filesystem access; sending a local path to a cloud-only session generally won’t work."
            }
        }
    }
    /// Canonical lowercase quick-export mode written to `config.ini`.
    pub fn as_ini_str(&self) -> &'static str {
        match self {
            Self::Path => "path",
            Self::Files => "files",
            Self::SmartPng => "smartpng",
        }
    }

    /// Parses a `QuickClipMode` token from `config.ini` (case-insensitive).
    pub fn from_ini_str(raw: &str) -> Result<Self, ConfigError> {
        let trimmed = raw.trim().trim_matches('"').trim_matches('\'').trim();
        match trimmed.to_ascii_lowercase().as_str() {
            "path" | "local" | "clip: path" | "filepath" => Ok(Self::Path),
            "files" | "both" | "remote" | "image" | "clip: files" => Ok(Self::Files),
            "smartpng" | "smart_png" | "clip: smartpng" => Ok(Self::SmartPng),
            _ => Err(ConfigError::InvalidValue {
                key: "QuickClipMode".to_owned(),
                value: raw.to_owned(),
                reason: "expected 'smartpng', 'files', or 'path'".to_owned(),
            }),
        }
    }

    /// Cycles SmartPNG -> Files -> Path -> SmartPNG.
    pub fn toggle(&self) -> Self {
        match self {
            Self::Path => Self::SmartPng,
            Self::SmartPng => Self::Files,
            Self::Files => Self::Path,
        }
    }

    /// Concise scenario label rendered in the Quick Export settings bar.
    pub fn button_label(&self) -> &'static str {
        match self {
            Self::Path => "Clip: Path",
            Self::Files => "Clip: Files",
            Self::SmartPng => "Clip: SmartPNG",
        }
    }

    /// Lossy compatibility projection for legacy bitmap/text callers; attachments use a separate job.
    pub fn to_clipboard_mode(&self) -> QuickSnipClipboardMode {
        match self {
            Self::Path => QuickSnipClipboardMode::Path,
            Self::Files => QuickSnipClipboardMode::Both,
            Self::SmartPng => QuickSnipClipboardMode::Both,
        }
    }

    /// Derives the `QuickClipMode` corresponding to `mode`.
    pub fn from_clipboard_mode(mode: QuickSnipClipboardMode) -> Self {
        match mode {
            QuickSnipClipboardMode::Path => Self::Path,
            QuickSnipClipboardMode::Image | QuickSnipClipboardMode::Both => Self::Files,
        }
    }
}

/// Quick-toggle resolution optimization preset exposed in the Notations / Quick Export settings bar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ImageOptimizationPreset {
    /// Scales exported image so its maximum dimension does not exceed `1600` pixels (`Opt: 1600`).
    #[default]
    Max1600,
    /// Scales exported image so its maximum dimension does not exceed `1280` pixels (`Opt: 1280`).
    Max1280,
    /// Preserves the original unscaled image resolution (`Opt: Orig`).
    Original,
}

impl ImageOptimizationPreset {
    /// Canonical lowercase value written to `config.ini` (`"1600"`, `"1280"`, `"orig"`).
    pub fn as_ini_str(&self) -> &'static str {
        match self {
            Self::Max1600 => "1600",
            Self::Max1280 => "1280",
            Self::Original => "orig",
        }
    }

    /// Parses an `ImageOptimization` value from `config.ini` (case-insensitive).
    pub fn from_ini_str(raw: &str) -> Result<Self, ConfigError> {
        let trimmed = raw.trim().trim_matches('"').trim_matches('\'').trim();
        match trimmed.to_ascii_lowercase().as_str() {
            "1600" | "max1600" | "opt: 1600" => Ok(Self::Max1600),
            "1280" | "max1280" | "opt: 1280" => Ok(Self::Max1280),
            "orig" | "original" | "none" | "unscaled" | "opt: orig" => Ok(Self::Original),
            _ => Err(ConfigError::InvalidValue {
                key: "ImageOptimization".to_owned(),
                value: raw.to_owned(),
                reason: "expected one of: 1600, 1280, orig".to_owned(),
            }),
        }
    }

    /// Cycles to the next optimization preset (`Opt: 1600 -> Opt: 1280 -> Opt: Orig -> Opt: 1600`).
    pub fn cycle_next(&self) -> Self {
        match self {
            Self::Max1600 => Self::Max1280,
            Self::Max1280 => Self::Original,
            Self::Original => Self::Max1600,
        }
    }

    /// Concise button label rendered in the Quick Export settings bar (`"Opt: 1600"`, `"Opt: 1280"`, `"Opt: Orig"`).
    pub fn button_label(&self) -> &'static str {
        match self {
            Self::Max1600 => "Opt: 1600",
            Self::Max1280 => "Opt: 1280",
            Self::Original => "Opt: Orig",
        }
    }

    /// Maximum allowed pixel dimension along the longest edge, or `None` for `Original`.
    pub fn max_dimension_px(&self) -> Option<u32> {
        match self {
            Self::Max1600 => Some(1600),
            Self::Max1280 => Some(1280),
            Self::Original => None,
        }
    }
}

/// Formats the concise button label for the Composite Margin toggle (`"Comp: On"` or `"Comp: Off"`).
pub fn format_composite_button_label(enabled: bool) -> &'static str {
    if enabled { "Comp: On" } else { "Comp: Off" }
}

/// Formats the concise button label for the Open Window After Capture toggle (`"Open: On"` or `"Open: Off"`).
pub fn format_open_after_capture_button_label(open_window_after_capture: bool) -> &'static str {
    if open_window_after_capture { "Open: On" } else { "Open: Off" }
}

/// Clipboard output target for Quick Snip and auto-copy on save (`QuickSnipClipboard=path|image|both`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum QuickSnipClipboardMode {
    /// Copies strictly the clean absolute file path as plain Unicode text (`CF_UNICODETEXT`),
    /// omitting `CF_HDROP` and bitmap formats so `Ctrl+V` in IDE chat pastes the path string.
    #[default]
    Path,
    /// Copies the flattened/baked image bitmap (`CF_DIB` + registered `PNG`) without text.
    Image,
    /// Atomically publishes both the image bitmap (`CF_DIB` + `PNG`) and plain Unicode text (`CF_UNICODETEXT`)
    /// in a single clipboard transaction.
    Both,
}

impl QuickSnipClipboardMode {
    /// Canonical lowercase value written to `config.ini` (`"path"`, `"image"`, `"both"`).
    pub fn as_ini_str(&self) -> &'static str {
        match self {
            Self::Path => "path",
            Self::Image => "image",
            Self::Both => "both",
        }
    }

    /// Parses a `QuickSnipClipboard` value from `config.ini` (case-insensitive), rejecting unknown tokens.
    pub fn from_ini_str(raw: &str) -> Result<Self, ConfigError> {
        let trimmed = raw.trim().trim_matches('"').trim_matches('\'').trim();
        match trimmed.to_ascii_lowercase().as_str() {
            "path" | "local" | "filepath" | "file_path" => Ok(Self::Path),
            "image" | "bitmap" | "dib" | "png" => Ok(Self::Image),
            "both" | "remote" | "all" | "image+text" => Ok(Self::Both),
            _ => Err(ConfigError::InvalidValue {
                key: "QuickSnipClipboard".to_owned(),
                value: raw.to_owned(),
                reason: "expected one of: path, image, both".to_owned(),
            }),
        }
    }

    /// Lossy parser that falls back to `QuickSnipClipboardMode::Path`.
    pub fn parse_lossy(raw: &str) -> Self {
        Self::from_ini_str(raw).unwrap_or(Self::Path)
    }

    /// Cycles to the next clipboard mode (`Path -> Image -> Both -> Path`).
    pub fn cycle_next(&self) -> Self {
        match self {
            Self::Path => Self::Image,
            Self::Image => Self::Both,
            Self::Both => Self::Path,
        }
    }

    /// Returns `true` if this mode publishes plain Unicode text (`CF_UNICODETEXT`).
    pub fn includes_text(&self) -> bool {
        matches!(self, Self::Path | Self::Both)
    }

    /// Returns `true` if this mode publishes image bitmap data (`CF_DIB` and `PNG`).
    pub fn includes_image(&self) -> bool {
        matches!(self, Self::Image | Self::Both)
    }

    /// Human-readable UI label for menus and status bars.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Path => "Path (Plain Text)",
            Self::Image => "Image (DIB + PNG)",
            Self::Both => "Both (Image + Text)",
        }
    }
}

/// Errors produced by `config.ini` parsing, validation, portable path routing, and persistence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConfigError {
    InvalidSyntax { line: usize, content: String },
    InvalidValue { key: String, value: String, reason: String },
    PortableContainmentViolation { path: String, app_root: String },
    IoError(String),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSyntax { line, content } => {
                write!(f, "Malformed INI syntax at line {line}: '{content}'")
            }
            Self::InvalidValue { key, value, reason } => {
                write!(f, "Invalid config.ini value for '{key}' = '{value}': {reason}")
            }
            Self::PortableContainmentViolation { path, app_root } => write!(
                f,
                "Portable mode containment violation: '{path}' escapes application root '{app_root}'"
            ),
            Self::IoError(msg) => write!(f, "Configuration I/O error: {msg}"),
        }
    }
}

impl std::error::Error for ConfigError {}

/// Strips the Windows extended-length verbatim path prefix (`\\?\UNC\` or `\\?\`) so paths written
/// to `config.ini` or copied to the clipboard are clean standard Windows paths.
pub fn strip_verbatim_prefix(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        path.to_path_buf()
    }
}

/// Resolves the canonical application root directory from an executable or module directory.
///
/// If `.portable` exists directly inside `candidate_dir`, `candidate_dir` is returned immediately.
/// Otherwise, if the immediate directory name is `bin` or `src` (case-insensitive), promotes to its parent
/// directory so `{app}/bin/soulsnip.exe` and `{app}/src/` resolve `{app}/.portable` and `{app}/config.ini` consistently.
pub fn resolve_app_root(candidate_dir: &Path) -> PathBuf {
    let base = if candidate_dir.is_file() {
        candidate_dir.parent().map(Path::to_path_buf).unwrap_or_else(|| candidate_dir.to_path_buf())
    } else {
        candidate_dir.to_path_buf()
    };
    let clean_base = strip_verbatim_prefix(&base);

    if clean_base.join(PORTABLE_MARKER_FILE_NAME).exists() {
        return clean_base;
    }

    if let Some(dir_name) = clean_base.file_name().and_then(|n| n.to_str())
        && (dir_name.eq_ignore_ascii_case("bin") || dir_name.eq_ignore_ascii_case("src"))
        && let Some(parent) = clean_base.parent()
        && !parent.as_os_str().is_empty()
    {
        return strip_verbatim_prefix(parent);
    }

    clean_base
}

/// Returns `true` if the `.portable` marker file exists in the resolved application root.
pub fn is_portable_mode(app_root: &Path) -> bool {
    let root = resolve_app_root(app_root);
    root.join(PORTABLE_MARKER_FILE_NAME).exists()
}

/// Expands `%VAR_NAME%` environment variable placeholders in `raw`, consulting
/// `overrides` (case-insensitive) first and `std::env::var` second. Unknown placeholders remain untouched.
pub fn expand_env_vars_with_map(raw: &str, overrides: &BTreeMap<String, String>) -> String {
    if !raw.contains('%') {
        return raw.to_owned();
    }

    let mut out = String::with_capacity(raw.len());
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        if chars[i] == '%'
            && let Some(rel_end) = chars[i + 1..].iter().position(|&c| c == '%')
        {
            let end_idx = i + 1 + rel_end;
            let var_name: String = chars[i + 1..end_idx].iter().collect();
            if !var_name.is_empty() && !var_name.contains(['\\', '/', ' ']) {
                let resolved = overrides
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(&var_name))
                    .map(|(_, v)| v.clone())
                    .or_else(|| std::env::var(&var_name).ok());
                if let Some(val) = resolved {
                    out.push_str(&val);
                    i = end_idx + 1;
                    continue;
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }

    out
}

/// Expands `%VAR_NAME%` environment variable placeholders using the process environment.
pub fn expand_env_vars(raw: &str) -> String {
    expand_env_vars_with_map(raw, &BTreeMap::new())
}

/// Enforces that `path` resolves inside `app_root` when Portable Mode is active.
///
/// - If `path` is empty, returns `app_root.join(default_subdir)`.
/// - If `path` is relative, joins it to `app_root` after stripping any parent traversal (`..`) components.
/// - If `path` is absolute and already starts with `app_root`, preserves it.
/// - If `path` is absolute and points outside `app_root`, rebases its leaf directory name under `app_root.join(default_subdir)`
///   so portable installations never write outside the application folder.
pub fn enforce_portable_path_containment(
    path: &Path,
    app_root: &Path,
    default_subdir: &str,
) -> PathBuf {
    let clean_root = strip_verbatim_prefix(&resolve_app_root(app_root));
    let clean_path = strip_verbatim_prefix(path);

    if clean_path.as_os_str().is_empty() {
        return clean_root.join(default_subdir);
    }

    if clean_path.is_relative() {
        let mut safe_rel = PathBuf::new();
        for comp in clean_path.components() {
            if let std::path::Component::Normal(part) = comp {
                safe_rel.push(part);
            }
        }
        if safe_rel.as_os_str().is_empty() {
            return clean_root.join(default_subdir);
        }
        return clean_root.join(safe_rel);
    }

    if path_is_within_root(&clean_path, &clean_root) {
        clean_path
    } else {
        clean_root.join(default_subdir)
    }
}

fn path_is_within_root(path: &Path, root: &Path) -> bool {
    #[cfg(windows)]
    {
        let normalize = |value: &Path| {
            value.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_ascii_lowercase()
        };
        let root = normalize(root);
        let path = normalize(path);
        path == root || path.starts_with(&format!("{root}\\"))
    }
    #[cfg(not(windows))]
    {
        // Unix paths are case sensitive. Reject lexical parent traversal before any writes.
        !path.components().any(|component| matches!(component, std::path::Component::ParentDir))
            && path.starts_with(root)
    }
}

/// Resolved directory topology for either Portable Mode (`.portable` present -> all paths inside `app_root`)
/// or standard per-user `%APPDATA%\SoulSnip` installation mode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortablePathRouter {
    pub app_root: PathBuf,
    pub is_portable: bool,
    pub config_dir: PathBuf,
    pub config_file_path: PathBuf,
    pub captures_dir: PathBuf,
    pub exports_dir: PathBuf,
}

impl PortablePathRouter {
    /// Resolves a configured directory path, enforcing strict `app_root` containment when `self.is_portable` is `true`.
    pub fn resolve_directory(&self, configured_path: &Path, default_subdir: &str) -> PathBuf {
        if self.is_portable {
            enforce_portable_path_containment(configured_path, &self.app_root, default_subdir)
        } else if configured_path.as_os_str().is_empty() {
            self.config_dir.join(default_subdir)
        } else if configured_path.is_relative() {
            self.config_dir.join(configured_path)
        } else {
            strip_verbatim_prefix(configured_path)
        }
    }

    /// Verifies that `target_path` resides inside `self.app_root` when `self.is_portable` is `true`.
    pub fn verify_portable_containment(&self, target_path: &Path) -> Result<PathBuf, ConfigError> {
        let clean_target = strip_verbatim_prefix(target_path);
        if !self.is_portable {
            return Ok(clean_target);
        }

        let resolved = if clean_target.is_relative() {
            self.app_root.join(&clean_target)
        } else {
            clean_target.clone()
        };

        for comp in resolved.components() {
            if matches!(comp, std::path::Component::ParentDir) {
                return Err(ConfigError::PortableContainmentViolation {
                    path: target_path.display().to_string(),
                    app_root: self.app_root.display().to_string(),
                });
            }
        }

        if path_is_within_root(&resolved, &self.app_root) {
            Ok(resolved)
        } else {
            Err(ConfigError::PortableContainmentViolation {
                path: target_path.display().to_string(),
                app_root: self.app_root.display().to_string(),
            })
        }
    }
}

/// Resolves the active `PortablePathRouter` for `app_root`.
///
/// When `.portable` exists in the resolved application root, all configuration, capture, and export paths
/// are rooted inside `app_root`. Otherwise, routes to `user_appdata_fallback` (or `%APPDATA%\SoulSnip`).
pub fn resolve_portable_paths(
    app_root: &Path,
    user_appdata_fallback: Option<&Path>,
) -> PortablePathRouter {
    let resolved_root = resolve_app_root(app_root);
    let portable = resolved_root.join(PORTABLE_MARKER_FILE_NAME).exists();

    let config_dir = if portable {
        resolved_root.clone()
    } else if let Some(fallback) = user_appdata_fallback {
        strip_verbatim_prefix(fallback)
    } else {
        let appdata = std::env::var_os("APPDATA").map(PathBuf::from);
        let user_home = std::env::var_os("HOME").map(PathBuf::from);
        let xdg_config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
        platform_user_config_dir(
            std::env::consts::OS,
            appdata.as_deref(),
            user_home.as_deref(),
            xdg_config.as_deref(),
        )
        .unwrap_or_else(|| resolved_root.clone())
    };

    let config_file_path = config_dir.join(CONFIG_FILE_NAME);
    let captures_dir = config_dir.join(DEFAULT_CAPTURES_SUBDIR);
    let exports_dir = config_dir.join(DEFAULT_EXPORTS_SUBDIR);

    PortablePathRouter {
        app_root: resolved_root,
        is_portable: portable,
        config_dir,
        config_file_path,
        captures_dir,
        exports_dir,
    }
}

/// Platform defaults are separate from portable and explicit caller overrides.
/// XDG requires absolute environment paths and ignores empty or relative values.
fn platform_user_config_dir(
    platform: &str,
    appdata: Option<&Path>,
    user_home: Option<&Path>,
    xdg_config: Option<&Path>,
) -> Option<PathBuf> {
    match platform {
        "windows" => appdata.map(|path| strip_verbatim_prefix(&path.join(APP_DIRECTORY_NAME))),
        "macos" => user_home
            .filter(|path| path.is_absolute())
            .map(|path| path.join("Library/Application Support").join(APP_DIRECTORY_NAME)),
        "linux" => xdg_config
            .filter(|path| path.is_absolute())
            .map(Path::to_path_buf)
            .or_else(|| {
                user_home.filter(|path| path.is_absolute()).map(|path| path.join(".config"))
            })
            .map(|path| path.join(APP_DIRECTORY_NAME)),
        _ => None,
    }
}

/// User preference controlling what happens when the SoulSnip Studio window is closed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WindowCloseBehavior {
    /// Prompt the user with a modal dialog offering to keep SoulSnip running in the system tray or quit (`Ask`).
    #[default]
    Ask,
    /// Immediately hide/park the Studio window to the system tray and keep background hotkeys active (`KeepRunningInTray`).
    KeepRunningInTray,
    /// Immediately stop background daemons and quit the application (`QuitApplication`).
    QuitApplication,
}

impl WindowCloseBehavior {
    pub fn as_ini_str(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::KeepRunningInTray => "keep_running",
            Self::QuitApplication => "quit",
        }
    }

    pub fn from_ini_str(raw: &str) -> Result<Self, ConfigError> {
        let trimmed = raw.trim().trim_matches('"').trim_matches('\'').trim();
        match trimmed.to_ascii_lowercase().as_str() {
            "ask" | "prompt" | "confirm" => Ok(Self::Ask),
            "keep_running"
            | "keeprunning"
            | "keep_running_in_tray"
            | "tray"
            | "minimize_to_tray" => Ok(Self::KeepRunningInTray),
            "quit" | "exit" | "quit_application" | "close" => Ok(Self::QuitApplication),
            _ => Err(ConfigError::InvalidValue {
                key: "WindowCloseBehavior".to_owned(),
                value: raw.to_owned(),
                reason: "expected 'ask', 'keep_running', or 'quit'".to_owned(),
            }),
        }
    }

    pub fn cycle_next(self) -> Self {
        match self {
            Self::Ask => Self::KeepRunningInTray,
            Self::KeepRunningInTray => Self::QuitApplication,
            Self::QuitApplication => Self::Ask,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Ask => "Ask Every Time",
            Self::KeepRunningInTray => "Keep Running in System Tray",
            Self::QuitApplication => "Quit SoulSnip",
        }
    }

    pub fn compact_label(self) -> &'static str {
        match self {
            Self::Ask => "Ask",
            Self::KeepRunningInTray => "Keep Running",
            Self::QuitApplication => "Quit",
        }
    }
}

/// Formats a concise parenthesis-free menu/button label for the window-close behavior setting.
pub fn format_window_close_behavior_label(behavior: WindowCloseBehavior) -> String {
    format!("Close Button: {}", behavior.compact_label())
}

/// Persistent application configuration loaded from and saved to `config.ini`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SoulSnipConfig {
    /// Stable CPAL input device ID, or `None` to follow the system default.
    pub preferred_audio_input_id: Option<String>,
    /// Clipboard payload mode (`QuickSnipClipboard=path|image|both`).
    pub quick_snip_clipboard: QuickSnipClipboardMode,
    /// Quick-export attachment scenario, independent of legacy automatic on-save copying.
    pub quick_export_clip_mode: QuickClipMode,
    /// Automatically copies the saved path/image/bundle to the clipboard upon saving (`AutoCopyOnSave=true`).
    pub auto_copy_on_save: bool,
    /// When `QuickSnipClipboard=path` and a Markdown manifest is exported alongside the image,
    /// copies the `.md` path if `true` or the `.png` path if `false` (`PreferMarkdownPath=true`).
    pub prefer_markdown_path_when_notes_exist: bool,
    /// Directory where Smart PNG captures are saved (`SaveDirectory=...`).
    pub save_directory: PathBuf,
    /// Directory where AI Markdown manifests are exported (`ExportDirectory=...`).
    pub export_directory: PathBuf,
    /// Bypasses `.md` file creation when all notes and voice memos are empty (`BypassEmptyNotes=true`).
    pub bypass_empty_manifest_notes: bool,
    /// When `true`, Quick Copy / Export includes a side-by-side rendered review margin commentary column (`CompositeExport=false`).
    pub composite_export: bool,
    /// Resolution downscaling preset for Quick Copy / Export (`ImageOptimization=1600|1280|orig`).
    pub image_optimization: ImageOptimizationPreset,
    /// Default capture routing target when pressing a base hotkey (`DefaultCaptureTarget=annotate|quick_copy`).
    pub default_capture_target: CaptureRoutingTarget,
    /// When `false` (default), SoulSnip stays in the background before, during, and after hotkey captures
    /// (auto-saving/copying the snapshot and loading it into a background tab without opening the window).
    /// When `true`, SoulSnip stays in the background during the snip and opens/focuses only after the snip commits (`OpenWindowAfterCapture=false|true`).
    pub open_window_after_capture: bool,
    /// Action taken when the SoulSnip Studio window is closed (`WindowCloseBehavior=ask|keep_running|quit`).
    pub window_close_behavior: WindowCloseBehavior,
    /// Canonical hotkey string for Region Snip (`RegionHotkey=F9`).
    pub region_hotkey: String,
    /// Canonical hotkey string for Single Window Capture (`WindowHotkey=Alt+F9`).
    pub window_hotkey: String,
    /// Canonical hotkey string for Scrolling Window Capture (`ScrollHotkey=Ctrl+Shift+F9`).
    pub scroll_hotkey: String,
    /// Single modifier key that inverts `default_capture_target` (`SingleModifier=Shift`).
    pub single_modifier: String,
    /// Interactive snip magnifier loupe zoom factor (`8` or `10`, `LoupeMagnification=10`).
    pub loupe_magnification: u32,
    /// Maximum number of scroll slices captured before stopping on long/infinite pages (`MaxScrollSlices=20`).
    pub max_scroll_slices: usize,
    /// Maximum stitched vertical height in pixels before stopping scroll capture (`MaxScrollHeightPx=8192`).
    pub max_scroll_height_px: u32,
    /// Enterprise air-gapped security mode (`AirGappedMode=false`).
    pub air_gapped_mode: bool,
    /// Single left-click on system tray icon triggers default capture when `true`, or opens SoulSnip Studio when `false` (`SingleClickTrayCapture=false`).
    pub single_click_tray_capture: bool,
    /// When `true`, displays the bottom status/stats bar (`ShowStatusBar=false` by default).
    pub show_status_bar: bool,
    /// Preserves unknown or custom `Section.Key` INI entries across round-trip reads and writes.
    pub custom_entries: BTreeMap<String, String>,
}

impl Default for SoulSnipConfig {
    fn default() -> Self {
        Self {
            preferred_audio_input_id: None,
            quick_snip_clipboard: QuickSnipClipboardMode::Path,
            quick_export_clip_mode: QuickClipMode::Path,
            auto_copy_on_save: true,
            prefer_markdown_path_when_notes_exist: true,
            save_directory: PathBuf::from(DEFAULT_CAPTURES_SUBDIR),
            export_directory: PathBuf::from(DEFAULT_EXPORTS_SUBDIR),
            bypass_empty_manifest_notes: DEFAULT_BYPASS_EMPTY_NOTES,
            composite_export: false,
            image_optimization: ImageOptimizationPreset::Max1600,
            default_capture_target: CaptureRoutingTarget::AnnotateInStudio,
            open_window_after_capture: false,
            window_close_behavior: WindowCloseBehavior::Ask,
            region_hotkey: "F9".to_owned(),
            window_hotkey: "Alt+F9".to_owned(),
            scroll_hotkey: "Ctrl+Shift+F9".to_owned(),
            single_modifier: "Shift".to_owned(),
            loupe_magnification: DEFAULT_LOUPE_MAGNIFICATION,
            max_scroll_slices: DEFAULT_MAX_SCROLL_SLICES,
            max_scroll_height_px: DEFAULT_MAX_STITCH_HEIGHT_PX,
            air_gapped_mode: false,
            single_click_tray_capture: false,
            show_status_bar: false,
            custom_entries: BTreeMap::new(),
        }
    }
}

impl SoulSnipConfig {
    /// Creates a `SoulSnipConfig` bound to the directory layout of `router`.
    pub fn for_router(router: &PortablePathRouter) -> Self {
        let mut cfg = Self::default();
        cfg.apply_router_bounds(router);
        cfg
    }

    /// Applies portable or standard directory bounds from `router` to `save_directory` and `export_directory`.
    pub fn apply_router_bounds(&mut self, router: &PortablePathRouter) {
        self.save_directory =
            router.resolve_directory(&self.save_directory, DEFAULT_CAPTURES_SUBDIR);
        self.export_directory =
            router.resolve_directory(&self.export_directory, DEFAULT_EXPORTS_SUBDIR);
    }

    /// Returns the active destination directory for saved captures.
    pub fn destination_directory(&self) -> &Path {
        &self.save_directory
    }

    /// Updates both `save_directory` and `export_directory` as the single State Authority,
    /// enforcing portable path bounds when `router` is provided.
    pub fn set_destination_directory(
        &mut self,
        dir: impl Into<PathBuf>,
        router: Option<&PortablePathRouter>,
    ) {
        let cleaned = strip_verbatim_prefix(&dir.into());
        self.save_directory = cleaned.clone();
        self.export_directory = cleaned;
        if let Some(router) = router {
            self.apply_router_bounds(router);
        }
    }

    /// Returns the persisted explicit quick-export scenario independently of automatic on-save mode.
    pub fn quick_clip_mode(&self) -> QuickClipMode {
        self.quick_export_clip_mode
    }

    /// Updates quick export without changing legacy on-save clipboard behavior.
    pub fn set_quick_clip_mode(&mut self, mode: QuickClipMode) {
        self.quick_export_clip_mode = mode;
    }

    /// Cycles the quick-export scenario on the canonical config authority.
    pub fn toggle_clip_mode(&mut self) -> QuickClipMode {
        let next = self.quick_clip_mode().toggle();
        self.set_quick_clip_mode(next);
        next
    }

    /// Toggles `composite_export` (`Comp: Off` <-> `Comp: On`) directly on `SoulSnipConfig`.
    pub fn toggle_composite_export(&mut self) -> bool {
        self.composite_export = !self.composite_export;
        self.composite_export
    }

    /// Cycles `image_optimization` (`1600 -> 1280 -> Orig -> 1600`) directly on `SoulSnipConfig`.
    pub fn cycle_image_optimization(&mut self) -> ImageOptimizationPreset {
        self.image_optimization = self.image_optimization.cycle_next();
        self.image_optimization
    }

    /// Toggles `open_window_after_capture` (`Open: Off` <-> `Open: On`) directly on `SoulSnipConfig`.
    pub fn toggle_open_window_after_capture(&mut self) -> bool {
        self.open_window_after_capture = !self.open_window_after_capture;
        self.open_window_after_capture
    }

    /// Cycles `window_close_behavior` (`Ask -> KeepRunningInTray -> QuitApplication -> Ask`)
    /// directly on `SoulSnipConfig`.
    pub fn cycle_window_close_behavior(&mut self) -> WindowCloseBehavior {
        self.window_close_behavior = self.window_close_behavior.cycle_next();
        self.window_close_behavior
    }

    /// Returns the configured Support & Donate URL, falling back to `DEFAULT_SUPPORT_DONATE_URL`.
    pub fn support_donate_url(&self) -> &str {
        self.custom_entries
            .get("Support.DonateUrl")
            .or_else(|| self.custom_entries.get("DonateUrl"))
            .map(String::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(DEFAULT_SUPPORT_DONATE_URL)
    }

    /// Sets a custom Support & Donate URL in the configuration's preserved entries.
    pub fn set_support_donate_url(&mut self, url: impl Into<String>) {
        let trimmed = url.into().trim().to_owned();
        if trimmed.is_empty() || trimmed == DEFAULT_SUPPORT_DONATE_URL {
            self.custom_entries.remove("Support.DonateUrl");
            self.custom_entries.remove("DonateUrl");
        } else {
            self.custom_entries.insert("Support.DonateUrl".to_owned(), trimmed);
        }
    }

    /// Builds a `HotkeyDaemonConfig` synchronized with this configuration's capture hotkeys,
    /// `default_capture_target`, and `single_modifier`.
    pub fn to_hotkey_daemon_config(&self) -> crate::capture::HotkeyDaemonConfig {
        crate::capture::HotkeyDaemonConfig {
            region_snip_base_key: self.region_hotkey.clone(),
            single_window_hotkey: self.window_hotkey.clone(),
            scrolling_window_hotkey: self.scroll_hotkey.clone(),
            default_target: self.default_capture_target,
            single_modifier_shift_inverts: self
                .single_modifier
                .trim()
                .eq_ignore_ascii_case("Shift"),
            ..Default::default()
        }
    }

    /// Synchronizes `region_hotkey`, `window_hotkey`, `scroll_hotkey`, `default_capture_target`,
    /// and `single_modifier` from an active `HotkeyDaemonConfig`.
    pub fn sync_hotkeys_from_daemon(&mut self, daemon_cfg: &crate::capture::HotkeyDaemonConfig) {
        self.region_hotkey = daemon_cfg.region_snip_base_key.clone();
        self.window_hotkey = daemon_cfg.single_window_hotkey.clone();
        self.scroll_hotkey = daemon_cfg.scrolling_window_hotkey.clone();
        self.default_capture_target = daemon_cfg.default_target;
        if daemon_cfg.single_modifier_shift_inverts {
            self.single_modifier = "Shift".to_owned();
        }
    }

    /// Serializes this configuration to a `config.ini` string.
    pub fn to_ini_string(&self) -> String {
        serialize_config_ini(self)
    }

    /// Parses a `SoulSnipConfig` from a `config.ini` string.
    pub fn from_ini_str(ini_text: &str) -> Result<Self, ConfigError> {
        parse_config_ini(ini_text)
    }
}

fn parse_ini_bool(key: &str, raw: &str) -> Result<bool, ConfigError> {
    let trimmed = raw.trim().trim_matches('"').trim_matches('\'').trim();
    match trimmed.to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Ok(true),
        "false" | "0" | "no" | "off" => Ok(false),
        _ => Err(ConfigError::InvalidValue {
            key: key.to_owned(),
            value: raw.to_owned(),
            reason: "expected boolean (true/false, 1/0, yes/no)".to_owned(),
        }),
    }
}

fn format_routing_target_ini(target: CaptureRoutingTarget) -> &'static str {
    match target {
        CaptureRoutingTarget::AnnotateInStudio => "annotate",
        CaptureRoutingTarget::QuickCopyClipboard => "quick_copy",
    }
}

fn parse_routing_target_ini(raw: &str) -> Result<CaptureRoutingTarget, ConfigError> {
    let trimmed = raw.trim().trim_matches('"').trim_matches('\'').trim();
    match trimmed.to_ascii_lowercase().as_str() {
        "annotate" | "studio" | "annotate_in_studio" | "editor" => {
            Ok(CaptureRoutingTarget::AnnotateInStudio)
        }
        "quick_copy" | "quickcopy" | "clipboard" | "standard" => {
            Ok(CaptureRoutingTarget::QuickCopyClipboard)
        }
        _ => Err(ConfigError::InvalidValue {
            key: "DefaultCaptureTarget".to_owned(),
            value: raw.to_owned(),
            reason: "expected 'annotate' or 'quick_copy'".to_owned(),
        }),
    }
}

fn normalize_hotkey_for_ini(key_name: &str, raw: &str) -> Result<String, ConfigError> {
    let trimmed = raw.trim().trim_matches('"').trim_matches('\'').trim();
    let chord = parse_and_normalize_hotkey(trimmed).map_err(|e| ConfigError::InvalidValue {
        key: key_name.to_owned(),
        value: raw.to_owned(),
        reason: e.to_string(),
    })?;
    Ok(format_canonical_hotkey(&chord))
}

/// Serializes a `SoulSnipConfig` into deterministic, human-readable `config.ini` text.
pub fn serialize_config_ini(config: &SoulSnipConfig) -> String {
    let save_dir_str = strip_verbatim_prefix(&config.save_directory).to_string_lossy().into_owned();
    let export_dir_str =
        strip_verbatim_prefix(&config.export_directory).to_string_lossy().into_owned();
    let loupe_mag = MagnifierLoupe::normalize_magnification(config.loupe_magnification);

    let mut out = String::with_capacity(768);
    out.push_str("# SoulSnip Configuration File (config.ini)\n");
    out.push_str("[Audio]\n");
    // Hex encoding preserves opaque backend IDs through INI quoting and whitespace rules.
    let input_id = config.preferred_audio_input_id.as_deref().unwrap_or("");
    let encoded_id: String = input_id.as_bytes().iter().map(|b| format!("{b:02x}")).collect();
    out.push_str(&format!("PreferredAudioInputIdHex={encoded_id}\n\n"));
    out.push_str("[Clipboard]\n");
    out.push_str(&format!("QuickSnipClipboard={}\n", config.quick_snip_clipboard.as_ini_str()));
    out.push_str(&format!("AutoCopyOnSave={}\n", config.auto_copy_on_save));
    out.push_str(&format!("QuickClipMode={}\n", config.quick_clip_mode().as_ini_str()));
    out.push_str(&format!("PreferMarkdownPath={}\n", config.prefer_markdown_path_when_notes_exist));
    out.push('\n');

    out.push_str("[Paths]\n");
    out.push_str(&format!("SaveDirectory={save_dir_str}\n"));
    out.push_str(&format!("ExportDirectory={export_dir_str}\n"));
    out.push('\n');

    out.push_str("[Export]\n");
    out.push_str(&format!("BypassEmptyNotes={}\n", config.bypass_empty_manifest_notes));
    out.push_str(&format!("CompositeExport={}\n", config.composite_export));
    out.push_str(&format!("ImageOptimization={}\n", config.image_optimization.as_ini_str()));
    out.push('\n');

    out.push_str("[Capture]\n");
    out.push_str(&format!(
        "DefaultCaptureTarget={}\n",
        format_routing_target_ini(config.default_capture_target)
    ));
    out.push_str(&format!("OpenWindowAfterCapture={}\n", config.open_window_after_capture));
    out.push_str(&format!("WindowCloseBehavior={}\n", config.window_close_behavior.as_ini_str()));
    out.push_str(&format!("LoupeMagnification={loupe_mag}\n"));
    out.push_str(&format!("MaxScrollSlices={}\n", config.max_scroll_slices.clamp(2, 128)));
    out.push_str(&format!(
        "MaxScrollHeightPx={}\n",
        config.max_scroll_height_px.clamp(256, 32_768)
    ));
    out.push('\n');

    out.push_str("[Hotkeys]\n");
    out.push_str(&format!("RegionHotkey={}\n", config.region_hotkey.trim()));
    out.push_str(&format!("WindowHotkey={}\n", config.window_hotkey.trim()));
    out.push_str(&format!("ScrollHotkey={}\n", config.scroll_hotkey.trim()));
    out.push_str(&format!("SingleModifier={}\n", config.single_modifier.trim()));
    out.push('\n');

    out.push_str("[Security]\n");
    out.push_str(&format!("AirGappedMode={}\n", config.air_gapped_mode));
    out.push_str(&format!("SingleClickTrayCapture={}\n", config.single_click_tray_capture));
    out.push_str(&format!("ShowStatusBar={}\n", config.show_status_bar));

    if !config.custom_entries.is_empty() {
        out.push('\n');
        out.push_str("[Custom]\n");
        for (k, v) in &config.custom_entries {
            out.push_str(&format!("{k}={v}\n"));
        }
    }

    out
}

/// Parses `config.ini` text into a `SoulSnipConfig`, expanding `%VAR%` tokens via `env_overrides` and process environment.
pub fn parse_config_ini_with_env(
    ini_text: &str,
    env_overrides: &BTreeMap<String, String>,
) -> Result<SoulSnipConfig, ConfigError> {
    let mut config = SoulSnipConfig::default();
    let mut explicit_quick_clip_mode = false;
    let mut current_section = String::from("General");

    for (idx, raw_line) in ini_text.lines().enumerate() {
        let line_num = idx + 1;
        let line = raw_line.trim().trim_start_matches('\u{feff}');
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }

        if line.starts_with('[') {
            if !line.ends_with(']') || line.len() < 3 {
                return Err(ConfigError::InvalidSyntax {
                    line: line_num,
                    content: raw_line.to_owned(),
                });
            }
            current_section = line[1..line.len() - 1].trim().to_owned();
            continue;
        }

        let Some((raw_key, raw_val)) = line.split_once('=') else {
            return Err(ConfigError::InvalidSyntax {
                line: line_num,
                content: raw_line.to_owned(),
            });
        };

        let key = raw_key.trim();
        if key.is_empty() {
            return Err(ConfigError::InvalidSyntax {
                line: line_num,
                content: raw_line.to_owned(),
            });
        }
        let val = raw_val.trim().trim_matches('"').trim_matches('\'').trim();

        match key.to_ascii_lowercase().as_str() {
            "preferredaudioinputidhex" => {
                let bytes = (0..val.len())
                    .step_by(2)
                    .map(|i| val.get(i..i + 2).and_then(|s| u8::from_str_radix(s, 16).ok()))
                    .collect::<Option<Vec<_>>>();
                let decoded = bytes.and_then(|b| String::from_utf8(b).ok()).ok_or_else(|| {
                    ConfigError::InvalidValue {
                        key: key.to_owned(),
                        value: val.to_owned(),
                        reason: "expected UTF-8 device ID encoded as hexadecimal".to_owned(),
                    }
                })?;
                config.preferred_audio_input_id = (!decoded.is_empty()).then_some(decoded);
            }
            "quicksnipclipboard" | "clipboardmode" => {
                config.quick_snip_clipboard = QuickSnipClipboardMode::from_ini_str(val)?;
            }
            "quickclipmode" => {
                let clip_mode = QuickClipMode::from_ini_str(val)?;
                config.quick_export_clip_mode = clip_mode;
                explicit_quick_clip_mode = true;
            }
            "autocopyonsave" => {
                config.auto_copy_on_save = parse_ini_bool(key, val)?;
            }
            "prefermarkdownpath" => {
                config.prefer_markdown_path_when_notes_exist = parse_ini_bool(key, val)?;
            }
            "savedirectory" | "capturesdir" => {
                let expanded = expand_env_vars_with_map(val, env_overrides);
                config.save_directory = strip_verbatim_prefix(Path::new(&expanded));
            }
            "exportdirectory" | "exportsdir" => {
                let expanded = expand_env_vars_with_map(val, env_overrides);
                config.export_directory = strip_verbatim_prefix(Path::new(&expanded));
            }
            "bypassemptynotes" | "bypassemptymanifestnotes" => {
                config.bypass_empty_manifest_notes = parse_ini_bool(key, val)?;
            }
            "compositeexport" | "compositemargin" => {
                config.composite_export = parse_ini_bool(key, val)?;
            }
            "imageoptimization" | "optimizationpreset" => {
                config.image_optimization = ImageOptimizationPreset::from_ini_str(val)?;
            }
            "defaultcapturetarget" => {
                config.default_capture_target = parse_routing_target_ini(val)?;
            }
            "openwindowaftercapture" | "openaftercapture" => {
                config.open_window_after_capture = parse_ini_bool(key, val)?;
            }
            "windowclosebehavior" | "closebehavior" => {
                config.window_close_behavior = WindowCloseBehavior::from_ini_str(val)?;
            }
            "loupemagnification" => {
                let parsed: u32 = val.parse().map_err(|_| ConfigError::InvalidValue {
                    key: key.to_owned(),
                    value: val.to_owned(),
                    reason: "expected integer magnification (8 or 10)".to_owned(),
                })?;
                if parsed != 8 && parsed != 10 {
                    return Err(ConfigError::InvalidValue {
                        key: key.to_owned(),
                        value: val.to_owned(),
                        reason: "LoupeMagnification must be 8 or 10".to_owned(),
                    });
                }
                config.loupe_magnification = MagnifierLoupe::normalize_magnification(parsed);
            }
            "maxscrollslices" => {
                let parsed: usize = val.parse().map_err(|_| ConfigError::InvalidValue {
                    key: key.to_owned(),
                    value: val.to_owned(),
                    reason: "expected integer slice cap (2..=128)".to_owned(),
                })?;
                config.max_scroll_slices = parsed.clamp(2, 128);
            }
            "maxscrollheightpx" | "maxstitchheightpx" => {
                let parsed: u32 = val.parse().map_err(|_| ConfigError::InvalidValue {
                    key: key.to_owned(),
                    value: val.to_owned(),
                    reason: "expected integer pixel height cap (256..=32768)".to_owned(),
                })?;
                config.max_scroll_height_px = parsed.clamp(256, 32_768);
            }
            "regionhotkey" => {
                config.region_hotkey = normalize_hotkey_for_ini("RegionHotkey", val)?;
            }
            "windowhotkey" => {
                config.window_hotkey = normalize_hotkey_for_ini("WindowHotkey", val)?;
            }
            "scrollhotkey" => {
                config.scroll_hotkey = normalize_hotkey_for_ini("ScrollHotkey", val)?;
            }
            "singlemodifier" => {
                let lower = val.to_ascii_lowercase();
                if !matches!(lower.as_str(), "shift" | "ctrl" | "control" | "alt") {
                    return Err(ConfigError::InvalidValue {
                        key: key.to_owned(),
                        value: val.to_owned(),
                        reason: "SingleModifier must be Shift, Ctrl, or Alt".to_owned(),
                    });
                }
                config.single_modifier = if lower.starts_with("ctrl") || lower == "control" {
                    "Ctrl".to_owned()
                } else if lower == "alt" {
                    "Alt".to_owned()
                } else {
                    "Shift".to_owned()
                };
            }
            "airgappedmode" => {
                config.air_gapped_mode = parse_ini_bool(key, val)?;
            }
            "singleclicktraycapture" => {
                config.single_click_tray_capture = parse_ini_bool(key, val)?;
            }
            "showstatusbar" | "showbottomstatusbar" => {
                config.show_status_bar = parse_ini_bool(key, val)?;
            }
            _ => {
                let custom_key = if current_section.eq_ignore_ascii_case("Custom")
                    || current_section.eq_ignore_ascii_case("General")
                    || key.contains('.')
                {
                    key.to_owned()
                } else {
                    format!("{current_section}.{key}")
                };
                config.custom_entries.insert(custom_key, val.to_owned());
            }
        }
    }

    if !explicit_quick_clip_mode {
        config.quick_export_clip_mode =
            QuickClipMode::from_clipboard_mode(config.quick_snip_clipboard);
    }
    Ok(config)
}

/// Parses `config.ini` text into a `SoulSnipConfig`.
pub fn parse_config_ini(ini_text: &str) -> Result<SoulSnipConfig, ConfigError> {
    parse_config_ini_with_env(ini_text, &BTreeMap::new())
}

pub(crate) fn unique_suffix() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
}

/// Writes `config` atomically to `config_path` on disk.
/// Returns an error before filesystem effects if an output directory would change on reload.
pub fn save_config_to_path(config: &SoulSnipConfig, config_path: &Path) -> Result<(), ConfigError> {
    config_directory_text(&config.save_directory)?;
    config_directory_text(&config.export_directory)?;
    if let Some(parent) = config_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|e| ConfigError::IoError(e.to_string()))?;
    }
    use std::io::Write;
    let serialized = serialize_config_ini(config);
    let tmp_path =
        config_path.with_extension(format!("ini.{}.{}.tmp", std::process::id(), unique_suffix()));
    let result = (|| -> std::io::Result<()> {
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp_path)?;
        file.write_all(serialized.as_bytes())?;
        file.sync_all()?;
        drop(file);
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStrExt;
            use windows::Win32::Storage::FileSystem::{
                MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
            };
            let source: Vec<u16> = tmp_path.as_os_str().encode_wide().chain(Some(0)).collect();
            let target: Vec<u16> = config_path.as_os_str().encode_wide().chain(Some(0)).collect();
            // SAFETY: Both `source` and `target` are NUL-terminated UTF-16 buffers valid for the call.
            unsafe {
                MoveFileExW(
                    windows::core::PCWSTR(source.as_ptr()),
                    windows::core::PCWSTR(target.as_ptr()),
                    MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
                )
            }
            .map_err(std::io::Error::other)?;
        }
        #[cfg(not(windows))]
        std::fs::rename(&tmp_path, config_path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp_path);
    }
    result.map_err(|e| ConfigError::IoError(e.to_string()))
}

/// Convert a persisted directory without lossy Unicode conversion, INI trimming,
/// quoting, line injection, or environment-variable interpretation on the next load.
pub fn config_directory_text(path: &Path) -> Result<String, ConfigError> {
    let invalid = |reason: &str| ConfigError::InvalidValue {
        key: "OutputDirectory".into(),
        value: "<unrepresentable path>".into(),
        reason: reason.into(),
    };
    if path.to_str().is_none() {
        return Err(invalid(
            "This folder is not valid UTF-8 and cannot be stored losslessly in Settings or config.ini. Choose another folder.",
        ));
    }
    let clean = strip_verbatim_prefix(path);
    let text = clean.to_str().ok_or_else(|| invalid("This folder is not valid UTF-8 and cannot be stored losslessly in Settings or config.ini. Choose another folder."))?;
    let parsed = text.trim().trim_matches('"').trim_matches('\'').trim();
    if text != parsed || text.chars().any(char::is_control) {
        return Err(invalid(
            "This folder contains whitespace, quotes, or control characters that config.ini cannot preserve. Choose another folder.",
        ));
    }
    if text.match_indices('%').any(|(start, _)| {
        text[start + 1..]
            .split_once('%')
            .is_some_and(|(name, _)| !name.is_empty() && !name.contains(['\\', '/', ' ']))
    }) {
        return Err(invalid(
            "This folder contains an environment-variable expression that config.ini cannot preserve literally. Choose another folder.",
        ));
    }
    Ok(text.to_owned())
}

/// Loads and parses a `SoulSnipConfig` from `config_path` on disk.
pub fn load_config_from_path(config_path: &Path) -> Result<SoulSnipConfig, ConfigError> {
    let raw =
        std::fs::read_to_string(config_path).map_err(|e| ConfigError::IoError(e.to_string()))?;
    parse_config_ini(&raw)
}

/// Resolves the `PortablePathRouter` for `app_root`, loads `config.ini` if it exists (or writes a default
/// `config.ini` if absent), and enforces portable path containment.
pub fn load_or_init_config(
    app_root: &Path,
    user_appdata_fallback: Option<&Path>,
) -> Result<(SoulSnipConfig, PortablePathRouter), ConfigError> {
    let router = resolve_portable_paths(app_root, user_appdata_fallback);
    let mut config = if router.config_file_path.is_file() {
        load_config_from_path(&router.config_file_path)?
    } else {
        SoulSnipConfig::for_router(&router)
    };

    config.apply_router_bounds(&router);
    if !router.config_file_path.is_file() {
        save_config_to_path(&config, &router.config_file_path)?;
    }

    Ok((config, router))
}

/// Verification receipt for public release documentation (`README.md`, `LICENSE-MIT`, `LICENSE-APACHE`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseDocumentationReceipt {
    pub readme_bytes: usize,
    pub license_mit_bytes: usize,
    pub license_apache_bytes: usize,
    pub version_matched: bool,
    pub dual_license_documented: bool,
    pub air_gap_documented: bool,
    pub portable_and_installer_documented: bool,
}

/// Verifies that `root_dir` contains a complete public release `README.md` (aligned with `APP_VERSION`),
/// standalone `LICENSE-MIT`, and standalone `LICENSE-APACHE`.
pub fn verify_public_release_docs(
    root_dir: &Path,
) -> Result<ReleaseDocumentationReceipt, ConfigError> {
    let readme_path = root_dir.join(README_FILE_NAME);
    let mit_path = root_dir.join(LICENSE_MIT_FILE_NAME);
    let apache_path = root_dir.join(LICENSE_APACHE_FILE_NAME);

    let readme = std::fs::read_to_string(&readme_path).map_err(|e| {
        ConfigError::IoError(format!("missing or unreadable {}: {e}", README_FILE_NAME))
    })?;
    let mit = std::fs::read_to_string(&mit_path).map_err(|e| {
        ConfigError::IoError(format!("missing or unreadable {}: {e}", LICENSE_MIT_FILE_NAME))
    })?;
    let apache = std::fs::read_to_string(&apache_path).map_err(|e| {
        ConfigError::IoError(format!("missing or unreadable {}: {e}", LICENSE_APACHE_FILE_NAME))
    })?;

    if readme.len() < 1024 || readme.contains("Scaffolded by AI Cockpit") {
        return Err(ConfigError::InvalidValue {
            key: README_FILE_NAME.to_owned(),
            value: format!("{} bytes", readme.len()),
            reason: "README.md is a placeholder or shorter than 1024 bytes".to_owned(),
        });
    }

    let version_matched = readme.contains(crate::installer::APP_VERSION);
    if !version_matched {
        return Err(ConfigError::InvalidValue {
            key: README_FILE_NAME.to_owned(),
            value: crate::installer::APP_VERSION.to_owned(),
            reason: "README.md does not reference the canonical APP_VERSION".to_owned(),
        });
    }

    let dual_license_documented = readme.contains(LICENSE_MIT_FILE_NAME)
        && readme.contains(LICENSE_APACHE_FILE_NAME)
        && readme.contains("MIT")
        && readme.contains("Apache-2.0");
    if !dual_license_documented {
        return Err(ConfigError::InvalidValue {
            key: README_FILE_NAME.to_owned(),
            value: "license section".to_owned(),
            reason:
                "README.md must document dual MIT OR Apache-2.0 licensing and both license files"
                    .to_owned(),
        });
    }

    let air_gap_documented = readme.contains("AirGappedMode");
    if !air_gap_documented {
        return Err(ConfigError::InvalidValue {
            key: README_FILE_NAME.to_owned(),
            value: "security section".to_owned(),
            reason: "README.md must document AirGappedMode".to_owned(),
        });
    }

    let portable_and_installer_documented = readme.contains(".portable")
        && readme.contains(crate::installer::INSTALLER_SCRIPT_FILENAME)
        && readme.contains(crate::smart_png::CHUNK_STATE_ITXT);
    if !portable_and_installer_documented {
        return Err(ConfigError::InvalidValue {
            key: README_FILE_NAME.to_owned(),
            value: "distribution section".to_owned(),
            reason: "README.md must document .portable ZIP mode, installer.iss installer, and SmartCapture:State metadata".to_owned(),
        });
    }

    if mit.len() < 800
        || !mit.contains("MIT License")
        || !mit.contains("Permission is hereby granted, free of charge")
    {
        return Err(ConfigError::InvalidValue {
            key: LICENSE_MIT_FILE_NAME.to_owned(),
            value: format!("{} bytes", mit.len()),
            reason: "LICENSE-MIT is incomplete or missing standard MIT grant text".to_owned(),
        });
    }

    if apache.len() < 8000
        || !apache.contains("Apache License")
        || !apache.contains("Version 2.0, January 2004")
        || !apache.contains("http://www.apache.org/licenses/LICENSE-2.0")
    {
        return Err(ConfigError::InvalidValue {
            key: LICENSE_APACHE_FILE_NAME.to_owned(),
            value: format!("{} bytes", apache.len()),
            reason: "LICENSE-APACHE is incomplete or missing Apache-2.0 terms".to_owned(),
        });
    }

    Ok(ReleaseDocumentationReceipt {
        readme_bytes: readme.len(),
        license_mit_bytes: mit.len(),
        license_apache_bytes: apache.len(),
        version_matched,
        dual_license_documented,
        air_gap_documented,
        portable_and_installer_documented,
    })
}

#[cfg(test)]
#[path = "config_tests.rs"]
mod tests;
