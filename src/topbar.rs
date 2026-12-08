//! Integrated titlebar menus, tool submenus, shortcut evaluation, and dropdown layout.

mod menu_row;

use egui::{
    Align, Align2, Button, Color32, CornerRadius, Frame, Id, Layout, Margin, Pos2, Rect, RichText,
    Sense, Stroke, Ui, Vec2, vec2,
};

use crate::chrome::CsdAction;
use crate::theme::SoulSnipPalette;

/// Top-level dropdown menus exposed on the integrated Snagit-style titlebar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TopBarMenu {
    File,
    Edit,
    View,
    Help,
}

/// Compact grouped tool dropdown submenus exposed on the topbar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolSubmenu {
    Note,
    Point,
    Cut,
}

/// Active creation and canvas interaction tools (`StatusStamp` removed from interactive UI).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum CanvasTool {
    #[default]
    Select,
    Rectangle,
    Ellipse,
    Line,
    Arrow,
    PointOfInterest,
    StepSequence,
    TextCallout,
    Redaction,
    Crop,
    CutVertical,
    CutHorizontal,
    Pan,
}

/// Commands dispatched from menus, tool switches, and keyboard shortcuts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TopBarCommand {
    OpenSettings,
    OpenMenuGroup(MenuGroup),
    BackToMenu,
    NewCapture,
    NewBlankSketchpad,
    StartRegionSnip,
    CaptureSingleWindow,
    CaptureScrollingWindow,
    CaptureScrollbarAuto,
    OpenDocument,
    SaveDocument,
    SaveDocumentAs,
    ExportMarkdownManifest,
    CopyFlattenedImage,
    ToggleOpenWindowAfterCapture,
    CycleWindowCloseBehavior,
    ToggleAirGappedMode,
    ExitApp,
    Undo,
    Redo,
    CopyPromptBundle,
    CopyPromptOnly,
    CutSelection,
    PasteImage,
    MergePastedImageIntoBase,
    AddCommentBox,
    BringForward,
    SendBackward,
    BringToFront,
    SendToBack,
    GroupSelected,
    UngroupSelected,
    DeleteSelected,
    ClearAnnotations,
    ZoomIn,
    ZoomOut,
    ResetZoom,
    FitToWindow,
    ToggleReviewMargin,
    ToggleVoiceRecording,
    NewTab,
    CloseActiveTab,
    NextTab,
    PreviousTab,
    OpenInNewWindow,
    OpenQuickGuide,
    OpenAboutDialog,
    OpenSupportDonate,
    SelectTool(CanvasTool),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuGroup {
    New,
    Capture,
    Export,
    Arrange,
}

/// Minimum horizontal padding between a dropdown menu item label and its right-aligned shortcut.
pub const MIN_MENU_SHORTCUT_GAP_PX: f32 = 24.0;

/// Minimum width for top-level dropdown menus (`File`, `Edit`, `View`).
pub const DEFAULT_TOP_MENU_MIN_WIDTH_PX: f32 = 280.0;

/// Minimum width for compact tool submenus (`Note`, `Point`, `Cut`).
pub const DEFAULT_TOOL_SUBMENU_MIN_WIDTH_PX: f32 = 185.0;

/// Specification for a single dropdown menu item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuEntrySpec {
    pub label: String,
    pub shortcut: Option<String>,
    pub tooltip: Option<String>,
    pub command: TopBarCommand,
    pub enabled: bool,
}

/// Measured layout and bounding boxes for a rendered dropdown menu row.
#[derive(Clone, Debug, PartialEq)]
pub struct DropdownRowLayout {
    pub label: String,
    pub shortcut: Option<String>,
    pub row_rect: Rect,
    pub label_rect: Rect,
    pub shortcut_rect: Option<Rect>,
}

impl DropdownRowLayout {
    /// Returns `true` if the item label bounding box intersects or overlaps the right-aligned shortcut bounding box.
    pub fn has_collision(&self) -> bool {
        if let Some(shortcut_rect) = self.shortcut_rect {
            self.label_rect.intersects(shortcut_rect) || shortcut_rect.min.x < self.label_rect.max.x
        } else {
            false
        }
    }

    /// Returns the horizontal gap in logical pixels between the right edge of `label_rect` and the left edge of `shortcut_rect`.
    pub fn label_shortcut_gap(&self) -> Option<f32> {
        self.shortcut_rect.map(|sr| sr.min.x - self.label_rect.max.x)
    }
}

/// Partitioned horizontal layout zones for the titlebar per `bvy-ui-009`.
#[derive(Clone, Debug, PartialEq)]
pub struct TitlebarLayoutZones {
    pub left_cluster_rect: Rect,
    pub center_title_rect: Rect,
    pub right_controls_rect: Rect,
}

/// State tracking for topbar menus, tools, and layout interactions.
#[derive(Clone, Debug, PartialEq)]
pub struct TopBarState {
    pub active_tool: CanvasTool,
    pub active_note_tool: CanvasTool,
    pub active_point_tool: CanvasTool,
    pub active_cut_tool: CanvasTool,
    pub zoom_percent: u32,
    pub review_margin_open: bool,
    pub is_dirty: bool,
    pub is_blank_sketchpad: bool,
    pub has_saved_path: bool,
    pub can_undo: bool,
    pub can_redo: bool,
    pub quick_guide_open: bool,
    pub about_dialog_open: bool,
    pub active_menu: Option<TopBarMenu>,
    pub active_menu_group: Option<MenuGroup>,
    pub menu_keyboard_index: Option<usize>,
    pub active_submenu: Option<ToolSubmenu>,
    pub note_button_rect: Option<Rect>,
    pub point_button_rect: Option<Rect>,
    pub cut_button_rect: Option<Rect>,
    pub open_dropdown_rect: Option<Rect>,
    pub last_dropdown_rows: Vec<DropdownRowLayout>,
    pub interactive_rects: Vec<Rect>,
    pub last_command: Option<TopBarCommand>,
    pub command_history: Vec<TopBarCommand>,
}

impl Default for TopBarState {
    fn default() -> Self {
        Self {
            active_tool: CanvasTool::Select,
            active_note_tool: CanvasTool::Rectangle,
            active_point_tool: CanvasTool::PointOfInterest,
            active_cut_tool: CanvasTool::Crop,
            zoom_percent: 100,
            review_margin_open: true,
            is_dirty: false,
            is_blank_sketchpad: false,
            has_saved_path: false,
            can_undo: false,
            can_redo: false,
            quick_guide_open: false,
            about_dialog_open: false,
            active_menu: None,
            active_menu_group: None,
            menu_keyboard_index: None,
            active_submenu: None,
            note_button_rect: None,
            point_button_rect: None,
            cut_button_rect: None,
            open_dropdown_rect: None,
            last_dropdown_rows: Vec::new(),
            interactive_rects: Vec::new(),
            last_command: None,
            command_history: Vec::new(),
        }
    }
}

impl TopBarState {
    /// Synchronizes derived canvas metadata (`zoom_percent`, `is_dirty`, `is_blank_sketchpad`,
    /// `has_saved_path`, `can_undo`, `can_redo`) from the active `CanvasState`.
    pub fn sync_from_canvas(&mut self, canvas: &crate::canvas::CanvasState) {
        self.zoom_percent = canvas.viewport.zoom_percent();
        self.is_dirty = canvas.is_dirty;
        self.is_blank_sketchpad = canvas.is_blank_sketchpad;
        self.has_saved_path = canvas.last_saved_path.is_some();
        self.can_undo = canvas.can_undo();
        self.can_redo = canvas.can_redo();
    }

    /// Synchronizes active tool, subtool memory, and review margin visibility from a `DocumentSession`.
    pub fn sync_tool_and_panel_state(
        &mut self,
        active_tool: CanvasTool,
        active_note_tool: CanvasTool,
        active_point_tool: CanvasTool,
        active_cut_tool: CanvasTool,
        review_margin_open: bool,
    ) {
        self.active_tool = active_tool;
        self.active_note_tool = active_note_tool;
        self.active_point_tool = active_point_tool;
        self.active_cut_tool = active_cut_tool;
        self.review_margin_open = review_margin_open;
    }

    /// Sets the active canvas tool and updates the remembered parent group subtool for `Note`, `Point`, or `Cut`.
    pub fn set_active_tool(&mut self, tool: CanvasTool) {
        self.active_tool = tool;
        match tool_submenu_group_for(tool) {
            Some(ToolSubmenu::Note) => self.active_note_tool = tool,
            Some(ToolSubmenu::Point) => self.active_point_tool = tool,
            Some(ToolSubmenu::Cut) => self.active_cut_tool = tool,
            None => {}
        }
    }

    /// Applies a command deterministically, updating tool selection, zoom bounds,
    /// review margin state, command logs, and returning window actions (e.g. Close on ExitApp).
    pub fn apply_command(&mut self, cmd: TopBarCommand) -> Option<CsdAction> {
        if let TopBarCommand::OpenMenuGroup(group) = cmd {
            self.active_menu_group = Some(group);
            self.menu_keyboard_index = None;
            return None;
        }
        if cmd == TopBarCommand::BackToMenu {
            self.active_menu_group = None;
            self.menu_keyboard_index = None;
            return None;
        }
        self.active_menu = None;
        self.active_menu_group = None;
        self.menu_keyboard_index = None;
        self.active_submenu = None;
        self.open_dropdown_rect = None;
        self.last_dropdown_rows.clear();
        self.last_command = Some(cmd.clone());
        self.command_history.push(cmd.clone());

        match cmd {
            TopBarCommand::NewBlankSketchpad => {
                self.is_blank_sketchpad = true;
                self.has_saved_path = false;
                self.is_dirty = false;
                self.can_undo = false;
                self.can_redo = false;
                None
            }
            TopBarCommand::NewCapture => {
                self.is_blank_sketchpad = false;
                self.has_saved_path = false;
                self.is_dirty = false;
                self.can_undo = false;
                self.can_redo = false;
                None
            }
            TopBarCommand::SaveDocument | TopBarCommand::SaveDocumentAs => {
                // Saved state is synchronized from the document after a successful disk write.
                None
            }
            TopBarCommand::SelectTool(tool) => {
                self.set_active_tool(tool);
                None
            }
            TopBarCommand::ZoomIn => {
                self.zoom_percent = (self.zoom_percent + 25).min(400);
                None
            }
            TopBarCommand::ZoomOut => {
                self.zoom_percent = self.zoom_percent.saturating_sub(25).max(25);
                None
            }
            TopBarCommand::ResetZoom | TopBarCommand::FitToWindow => {
                self.zoom_percent = 100;
                None
            }
            TopBarCommand::ToggleReviewMargin => {
                self.review_margin_open = !self.review_margin_open;
                None
            }
            TopBarCommand::ToggleOpenWindowAfterCapture => None,
            TopBarCommand::CycleWindowCloseBehavior => None,
            TopBarCommand::OpenQuickGuide => {
                self.quick_guide_open = true;
                self.about_dialog_open = false;
                None
            }
            TopBarCommand::OpenAboutDialog => {
                self.about_dialog_open = true;
                self.quick_guide_open = false;
                None
            }
            TopBarCommand::OpenSupportDonate => None,
            TopBarCommand::ExitApp => Some(CsdAction::Close),
            _ => None,
        }
    }

    pub fn process_menu_keyboard(
        &mut self,
        ctx: &egui::Context,
        config: &crate::config::SoulSnipConfig,
    ) -> bool {
        let Some(menu) = self.active_menu else {
            return false;
        };
        let entries = menu_entries_for_with_config(menu, self, config);
        let (escape, down, up, enter, right, left) = ctx.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::NONE, egui::Key::Escape),
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                i.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight),
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft),
            )
        });
        if escape {
            self.consume_escape();
            return true;
        }
        if left && self.active_menu_group.is_some() {
            self.active_menu_group = None;
            self.menu_keyboard_index = None;
            return true;
        }
        if down || up {
            let count = entries.len();
            if count > 0 {
                let mut index = match self.menu_keyboard_index {
                    Some(index) if down => (index + 1) % count,
                    Some(index) => (index + count - 1) % count,
                    None if down => 0,
                    None => count - 1,
                };
                for _ in 0..count {
                    if entries[index].enabled {
                        break;
                    }
                    index = if down { (index + 1) % count } else { (index + count - 1) % count };
                }
                self.menu_keyboard_index = Some(index);
            }
        }
        if (enter || right)
            && let Some(entry) = self
                .menu_keyboard_index
                .and_then(|index| entries.get(index))
                .filter(|entry| entry.enabled)
            && (enter || matches!(entry.command, TopBarCommand::OpenMenuGroup(_)))
        {
            self.apply_command(entry.command.clone());
        }
        true
    }

    /// Consumes the Escape key if a dropdown menu, tool submenu, or About modal is open, closing it and returning `true`.
    pub fn consume_escape(&mut self) -> bool {
        if self.active_menu_group.take().is_some() {
            self.menu_keyboard_index = None;
            return true;
        }
        if self.active_menu.is_some() || self.active_submenu.is_some() {
            self.active_menu = None;
            self.active_submenu = None;
            self.open_dropdown_rect = None;
            self.last_dropdown_rows.clear();
            true
        } else if self.quick_guide_open {
            self.quick_guide_open = false;
            true
        } else if self.about_dialog_open {
            self.about_dialog_open = false;
            true
        } else {
            false
        }
    }
}

/// Validates menu item titles must be non-empty and must not contain parenthetical verbiage `(` or `)`.
pub fn is_concise_menu_label(label: &str) -> bool {
    let trimmed = label.trim();
    !trimmed.is_empty() && !trimmed.contains('(') && !trimmed.contains(')')
}

/// Computes a conservative minimum dropdown menu width so that every row preserves at least
/// `MIN_MENU_SHORTCUT_GAP_PX` between the item label and right-aligned shortcut.
pub fn compute_dropdown_menu_width(entries: &[MenuEntrySpec], min_width: f32) -> f32 {
    let label_char_advance = 7.5_f32;
    let shortcut_char_advance = 6.5_f32;
    let row_chrome_padding = 36.0_f32;

    entries
        .iter()
        .map(|entry| {
            let label_w = (entry.label.chars().count() as f32) * label_char_advance;
            let shortcut_w = entry
                .shortcut
                .as_ref()
                .map_or(0.0, |sc| (sc.chars().count() as f32) * shortcut_char_advance);
            if shortcut_w > 0.0 {
                label_w + MIN_MENU_SHORTCUT_GAP_PX + shortcut_w + row_chrome_padding
            } else {
                label_w + row_chrome_padding
            }
        })
        .fold(min_width, f32::max)
}

/// Returns `Some(ToolSubmenu)` if `tool` belongs to the consolidated `Note`, `Point`, or `Cut` topbar submenu.
pub fn tool_submenu_group_for(tool: CanvasTool) -> Option<ToolSubmenu> {
    match tool {
        CanvasTool::Rectangle | CanvasTool::Ellipse => Some(ToolSubmenu::Note),
        CanvasTool::PointOfInterest | CanvasTool::Line | CanvasTool::Arrow => {
            Some(ToolSubmenu::Point)
        }
        CanvasTool::Crop | CanvasTool::CutVertical | CanvasTool::CutHorizontal => {
            Some(ToolSubmenu::Cut)
        }
        _ => None,
    }
}

/// Generates deterministic submenu entries for the consolidated `Note`, `Point`, and `Cut` topbar tool groups.
pub fn tool_submenu_entries_for(submenu: ToolSubmenu) -> Vec<MenuEntrySpec> {
    match submenu {
        ToolSubmenu::Note => vec![
            MenuEntrySpec {
                label: "Rectangle".to_owned(),
                shortcut: Some("R".to_owned()),
                tooltip: Some(
                    "Draws a rectangular note region with an attached comment card".to_owned(),
                ),
                command: TopBarCommand::SelectTool(CanvasTool::Rectangle),
                enabled: true,
            },
            MenuEntrySpec {
                label: "Ellipse".to_owned(),
                shortcut: Some("E".to_owned()),
                tooltip: Some(
                    "Draws an elliptical note region with an attached comment card".to_owned(),
                ),
                command: TopBarCommand::SelectTool(CanvasTool::Ellipse),
                enabled: true,
            },
        ],
        ToolSubmenu::Point => vec![
            MenuEntrySpec {
                label: "Point".to_owned(),
                shortcut: Some("P".to_owned()),
                tooltip: Some("Places a numbered point of interest marker".to_owned()),
                command: TopBarCommand::SelectTool(CanvasTool::PointOfInterest),
                enabled: true,
            },
            MenuEntrySpec {
                label: "Line".to_owned(),
                shortcut: Some("L".to_owned()),
                tooltip: Some("Draws a straight line annotation".to_owned()),
                command: TopBarCommand::SelectTool(CanvasTool::Line),
                enabled: true,
            },
            MenuEntrySpec {
                label: "Arrow".to_owned(),
                shortcut: Some("A".to_owned()),
                tooltip: Some("Draws a directional arrow annotation".to_owned()),
                command: TopBarCommand::SelectTool(CanvasTool::Arrow),
                enabled: true,
            },
        ],
        ToolSubmenu::Cut => vec![
            MenuEntrySpec {
                label: "Crop".to_owned(),
                shortcut: Some("C".to_owned()),
                tooltip: Some("Crops the canvas to a selected rectangular region".to_owned()),
                command: TopBarCommand::SelectTool(CanvasTool::Crop),
                enabled: true,
            },
            MenuEntrySpec {
                label: "Cut Vertical".to_owned(),
                shortcut: Some("V".to_owned()),
                tooltip: Some(
                    "Slices a vertical band and stitches left and right halves".to_owned(),
                ),
                command: TopBarCommand::SelectTool(CanvasTool::CutVertical),
                enabled: true,
            },
            MenuEntrySpec {
                label: "Cut Horizontal".to_owned(),
                shortcut: Some("H".to_owned()),
                tooltip: Some(
                    "Slices a horizontal band and stitches top and bottom halves".to_owned(),
                ),
                command: TopBarCommand::SelectTool(CanvasTool::CutHorizontal),
                enabled: true,
            },
        ],
    }
}

/// Returns the compact subtool badge/label for a canvas tool.
pub fn subtool_compact_label(tool: CanvasTool) -> &'static str {
    match tool {
        CanvasTool::Select => "Select (Space)",
        CanvasTool::Rectangle => "Rect (R)",
        CanvasTool::Ellipse => "Ellipse (E)",
        CanvasTool::Line => "Line (L)",
        CanvasTool::Arrow => "Arrow (A)",
        CanvasTool::PointOfInterest => "Point (P)",
        CanvasTool::StepSequence => "Step (S)",
        CanvasTool::TextCallout => "Text (T)",
        CanvasTool::Redaction => "Redact (X)",
        CanvasTool::Crop => "Crop (C)",
        CanvasTool::CutVertical => "Vertical (V)",
        CanvasTool::CutHorizontal => "Horizontal (H)",
        CanvasTool::Pan => "Pan",
    }
}

/// Formats the parent group button label (`Note`, `Point`, or `Cut`) displaying the active or remembered subtool.
pub fn format_tool_submenu_button_label(submenu: ToolSubmenu, state: &TopBarState) -> String {
    match submenu {
        ToolSubmenu::Note => {
            let current = if tool_submenu_group_for(state.active_tool) == Some(ToolSubmenu::Note) {
                state.active_tool
            } else {
                state.active_note_tool
            };
            format!("Note: {} ▾", subtool_compact_label(current))
        }
        ToolSubmenu::Point => {
            let current = if tool_submenu_group_for(state.active_tool) == Some(ToolSubmenu::Point) {
                state.active_tool
            } else {
                state.active_point_tool
            };
            format!("Point: {} ▾", subtool_compact_label(current))
        }
        ToolSubmenu::Cut => {
            let current = if tool_submenu_group_for(state.active_tool) == Some(ToolSubmenu::Cut) {
                state.active_tool
            } else {
                state.active_cut_tool
            };
            format!("Cut: {} ▾", subtool_compact_label(current))
        }
    }
}

/// Generates deterministic menu entries and shortcut tags for the requested menu.
pub fn menu_entries_for(menu: TopBarMenu, state: &TopBarState) -> Vec<MenuEntrySpec> {
    menu_entries_for_with_config(menu, state, &crate::config::SoulSnipConfig::default())
}

fn menu_entry(label: &str, shortcut: Option<&str>, command: TopBarCommand) -> MenuEntrySpec {
    MenuEntrySpec {
        label: label.into(),
        shortcut: shortcut.map(str::to_owned),
        tooltip: Some(label.trim_end_matches(" >").to_owned()),
        command,
        enabled: true,
    }
}

pub fn menu_entries_for_with_config(
    menu: TopBarMenu,
    state: &TopBarState,
    config: &crate::config::SoulSnipConfig,
) -> Vec<MenuEntrySpec> {
    use TopBarCommand::*;
    let mut raw = raw_menu_entries_for_with_config(
        if state.active_menu_group == Some(MenuGroup::Arrange) {
            TopBarMenu::Edit
        } else if state.active_menu_group.is_some() {
            TopBarMenu::File
        } else {
            menu
        },
        state,
        config,
    );
    apply_desktop_capability_to_menu(&mut raw, crate::capture::desktop_integration_enabled());
    let find = |command: TopBarCommand| raw.iter().find(|e| e.command == command).cloned().unwrap();
    if let Some(group) = state.active_menu_group {
        let mut rows = vec![menu_entry("< Back", None, BackToMenu)];
        match group {
            MenuGroup::New => rows.extend([
                find(NewBlankSketchpad),
                menu_entry("New Document Tab", Some("Ctrl+T"), NewTab),
            ]),
            MenuGroup::Capture => rows.extend([
                find(StartRegionSnip),
                find(CaptureSingleWindow),
                find(CaptureScrollingWindow),
                find(CaptureScrollbarAuto),
            ]),
            MenuGroup::Export => {
                rows.extend([find(ExportMarkdownManifest), find(CopyFlattenedImage)])
            }
            MenuGroup::Arrange => rows.extend([
                find(BringForward),
                find(SendBackward),
                find(BringToFront),
                find(SendToBack),
            ]),
        }
        return rows;
    }
    match menu {
        TopBarMenu::File => vec![
            menu_entry("New >", None, OpenMenuGroup(MenuGroup::New)),
            menu_entry("Capture >", None, OpenMenuGroup(MenuGroup::Capture)),
            find(OpenDocument),
            find(SaveDocument),
            find(SaveDocumentAs),
            menu_entry("Export >", None, OpenMenuGroup(MenuGroup::Export)),
            menu_entry("Close Active Tab", Some("Ctrl+W"), CloseActiveTab),
            find(ExitApp),
        ],
        TopBarMenu::Edit => vec![
            find(Undo),
            find(Redo),
            find(CutSelection),
            find(CopyPromptBundle),
            find(PasteImage),
            find(GroupSelected),
            find(UngroupSelected),
            menu_entry("Arrange >", None, OpenMenuGroup(MenuGroup::Arrange)),
            find(DeleteSelected),
            menu_entry("Settings...", Some("Ctrl+,"), OpenSettings),
        ],
        TopBarMenu::View => {
            raw.into_iter().filter(|e| !matches!(e.command, NewTab | CloseActiveTab)).collect()
        }
        TopBarMenu::Help => raw,
    }
}

fn apply_desktop_capability_to_menu(entries: &mut [MenuEntrySpec], available: bool) {
    if available {
        return;
    }
    for entry in entries {
        if matches!(
            entry.command,
            TopBarCommand::NewCapture
                | TopBarCommand::StartRegionSnip
                | TopBarCommand::CaptureSingleWindow
                | TopBarCommand::CaptureScrollingWindow
                | TopBarCommand::CaptureScrollbarAuto
                | TopBarCommand::ToggleOpenWindowAfterCapture
                | TopBarCommand::CycleWindowCloseBehavior
        ) {
            entry.enabled = false;
            entry.shortcut = None;
            entry.tooltip = Some(crate::capture::ALPHA_CAPABILITY_NOTE.to_owned());
        }
    }
}

/// Generates deterministic menu entries and shortcut tags for the requested menu using the single-authority `SoulSnipConfig`.
fn raw_menu_entries_for_with_config(
    menu: TopBarMenu,
    state: &TopBarState,
    config: &crate::config::SoulSnipConfig,
) -> Vec<MenuEntrySpec> {
    match menu {
        TopBarMenu::File => {
            let (save_label, save_tooltip) = if state.is_blank_sketchpad && !state.has_saved_path {
                (
                    "Save Sketchpad".to_owned(),
                    Some("Saves the blank sketchpad as a Smart PNG container".to_owned()),
                )
            } else {
                (
                    "Save Smart PNG".to_owned(),
                    Some("Saves the current document as a re-editable Smart PNG container".to_owned()),
                )
            };
            vec![
                MenuEntrySpec {
                    label: "New Blank Sketchpad".to_owned(),
                    shortcut: Some("Ctrl+Shift+N".to_owned()),
                    tooltip: Some("Creates a new 1920x1080 default size blank sketchpad".to_owned()),
                    command: TopBarCommand::NewBlankSketchpad,
                    enabled: true,
                },
                MenuEntrySpec {
                    label: "New Capture".to_owned(),
                    shortcut: Some("Ctrl+N".to_owned()),
                    tooltip: Some("Starts a new screen capture session".to_owned()),
                    command: TopBarCommand::NewCapture,
                    enabled: true,
                },
                MenuEntrySpec {
                    label: "Region Snip Overlay...".to_owned(),
                    shortcut: Some(config.region_hotkey.clone()),
                    tooltip: Some("Opens the interactive multi-monitor region snip overlay".to_owned()),
                    command: TopBarCommand::StartRegionSnip,
                    enabled: true,
                },
                MenuEntrySpec {
                    label: "Capture Single Window".to_owned(),
                    shortcut: Some(config.window_hotkey.clone()),
                    tooltip: Some("Captures a single window and trims Aero drop shadow margins".to_owned()),
                    command: TopBarCommand::CaptureSingleWindow,
                    enabled: true,
                },
                MenuEntrySpec {
                    label: "Scrolling Window Capture".to_owned(),
                    shortcut: Some(config.scroll_hotkey.clone()),
                    tooltip: Some("Captures a scrolling window using anchor strip stitching".to_owned()),
                    command: TopBarCommand::CaptureScrollingWindow,
                    enabled: true,
                },
                MenuEntrySpec {
                    label: "Scrollbar Auto Capture".to_owned(),
                    shortcut: Some("Ctrl+Alt+F9".to_owned()),
                    tooltip: Some("Click a scrollbar to automatically scroll and stitch its full range".to_owned()),
                    command: TopBarCommand::CaptureScrollbarAuto,
                    enabled: true,
                },
                MenuEntrySpec {
                    label: "Open Image...".to_owned(),
                    shortcut: Some("Ctrl+O".to_owned()),
                    tooltip: Some("Opens an existing PNG or Smart PNG document".to_owned()),
                    command: TopBarCommand::OpenDocument,
                    enabled: true,
                },
                MenuEntrySpec {
                    label: save_label,
                    shortcut: Some("Ctrl+S".to_owned()),
                    tooltip: save_tooltip,
                    command: TopBarCommand::SaveDocument,
                    enabled: true,
                },
                MenuEntrySpec {
                    label: "Save As...".to_owned(),
                    shortcut: Some("Ctrl+Shift+S".to_owned()),
                    tooltip: Some("Saves the current document to a new file path".to_owned()),
                    command: TopBarCommand::SaveDocumentAs,
                    enabled: true,
                },
                MenuEntrySpec {
                    label: "Markdown Manifest".to_owned(),
                    shortcut: Some("Ctrl+Shift+M".to_owned()),
                    tooltip: Some("Exports structured AI Markdown coordinate and note manifest".to_owned()),
                    command: TopBarCommand::ExportMarkdownManifest,
                    enabled: true,
                },
                MenuEntrySpec {
                    label: "Copy Flattened Image".to_owned(),
                    shortcut: Some("Ctrl+Shift+C".to_owned()),
                    tooltip: Some("Copies the flattened image with baked redactions to the clipboard".to_owned()),
                    command: TopBarCommand::CopyFlattenedImage,
                    enabled: true,
                },
                MenuEntrySpec {
                    label: if config.open_window_after_capture {
                        "Open Window After Capture: On".to_owned()
                    } else {
                        "Open Window After Capture: Off".to_owned()
                    },
                    shortcut: None,
                    tooltip: Some("Toggles whether the SoulSnip window opens after finishing a hotkey snip or stays in the background".to_owned()),
                    command: TopBarCommand::ToggleOpenWindowAfterCapture,
                    enabled: true,
                },
                MenuEntrySpec {
                    label: crate::config::format_window_close_behavior_label(
                        config.window_close_behavior,
                    ),
                    shortcut: None,
                    tooltip: Some("Cycles what happens when the Studio window is closed: Ask, Keep Running in System Tray, or Quit SoulSnip".to_owned()),
                    command: TopBarCommand::CycleWindowCloseBehavior,
                    enabled: true,
                },
                MenuEntrySpec {
                    label: "Toggle Air-Gapped Security Mode".to_owned(),
                    shortcut: None,
                    tooltip: Some("Blocks external links through the application policy. Does not replace Windows Firewall or block network folders.".to_owned()),
                    command: TopBarCommand::ToggleAirGappedMode,
                    enabled: true,
                },
                MenuEntrySpec {
                    label: "Exit".to_owned(),
                    shortcut: Some("Alt+F4".to_owned()),
                    tooltip: Some("Closes SoulSnip".to_owned()),
                    command: TopBarCommand::ExitApp,
                    enabled: true,
                },
            ]
        }
        TopBarMenu::Edit => vec![
            MenuEntrySpec {
                label: "Undo".to_owned(),
                shortcut: Some("Ctrl+Z".to_owned()),
                tooltip: Some("Undoes the most recent annotation or canvas edit".to_owned()),
                command: TopBarCommand::Undo,
                enabled: state.can_undo,
            },
            MenuEntrySpec {
                label: "Redo".to_owned(),
                shortcut: Some("Ctrl+Y".to_owned()),
                tooltip: Some("Redoes the most recently undone edit".to_owned()),
                command: TopBarCommand::Redo,
                enabled: state.can_redo,
            },
            MenuEntrySpec {
                label: "Copy AI Prompt Bundle".to_owned(),
                shortcut: Some("Ctrl+C".to_owned()),
                tooltip: Some("Copies the Markdown AI prompt bundle or selected image region to the clipboard".to_owned()),
                command: TopBarCommand::CopyPromptBundle,
                enabled: true,
            },
            MenuEntrySpec {
                label: "Cut Selected Region".to_owned(),
                shortcut: Some("Ctrl+X".to_owned()),
                tooltip: Some("Cuts the selected canvas region to the system clipboard".to_owned()),
                command: TopBarCommand::CutSelection,
                enabled: true,
            },
            MenuEntrySpec {
                label: "Paste Image".to_owned(),
                shortcut: Some("Ctrl+V".to_owned()),
                tooltip: Some("Pastes an image from the system clipboard into the active canvas tab".to_owned()),
                command: TopBarCommand::PasteImage,
                enabled: true,
            },
            MenuEntrySpec {
                label: "Move Forward".to_owned(),
                shortcut: Some("Ctrl+]".to_owned()),
                tooltip: Some("Moves the selected canvas layer forward one step in z-order".to_owned()),
                command: TopBarCommand::BringForward,
                enabled: true,
            },
            MenuEntrySpec {
                label: "Move Backward".to_owned(),
                shortcut: Some("Ctrl+[".to_owned()),
                tooltip: Some("Moves the selected canvas layer backward one step in z-order".to_owned()),
                command: TopBarCommand::SendBackward,
                enabled: true,
            },
            MenuEntrySpec {
                label: "Move to Front".to_owned(),
                shortcut: Some("Ctrl+Shift+]".to_owned()),
                tooltip: Some("Moves the selected canvas layer to the front of the z-order stack".to_owned()),
                command: TopBarCommand::BringToFront,
                enabled: true,
            },
            MenuEntrySpec {
                label: "Move to Back".to_owned(),
                shortcut: Some("Ctrl+Shift+[".to_owned()),
                tooltip: Some("Moves the selected canvas layer to the back of the z-order stack".to_owned()),
                command: TopBarCommand::SendToBack,
                enabled: true,
            },
            MenuEntrySpec {
                label: "Group Selected".to_owned(),
                shortcut: Some("Ctrl+G".to_owned()),
                tooltip: Some("Groups selected canvas components into a single shared comment card".to_owned()),
                command: TopBarCommand::GroupSelected,
                enabled: true,
            },
            MenuEntrySpec {
                label: "Ungroup Selected".to_owned(),
                shortcut: Some("Ctrl+Shift+G".to_owned()),
                tooltip: Some("Ungroups the selected shared comment card into individual components".to_owned()),
                command: TopBarCommand::UngroupSelected,
                enabled: true,
            },
            MenuEntrySpec {
                label: "Delete Selected".to_owned(),
                shortcut: Some("Del".to_owned()),
                tooltip: Some("Deletes the currently selected annotation".to_owned()),
                command: TopBarCommand::DeleteSelected,
                enabled: true,
            },
            MenuEntrySpec {
                label: "Clear All Annotations".to_owned(),
                shortcut: None,
                tooltip: Some("Removes all annotations from the current canvas".to_owned()),
                command: TopBarCommand::ClearAnnotations,
                enabled: true,
            },
            MenuEntrySpec {
                label: "Record / Stop Voice Memo".to_owned(),
                shortcut: Some("Ctrl+R".to_owned()),
                tooltip: Some("Starts or stops recording a speech MP3 voice memo".to_owned()),
                command: TopBarCommand::ToggleVoiceRecording,
                enabled: true,
            },
        ],
        TopBarMenu::View => vec![
            MenuEntrySpec {
                label: "Zoom In".to_owned(),
                shortcut: Some("Ctrl++".to_owned()),
                tooltip: Some("Zooms in on the canvas".to_owned()),
                command: TopBarCommand::ZoomIn,
                enabled: true,
            },
            MenuEntrySpec {
                label: "Zoom Out".to_owned(),
                shortcut: Some("Ctrl+-".to_owned()),
                tooltip: Some("Zooms out on the canvas".to_owned()),
                command: TopBarCommand::ZoomOut,
                enabled: true,
            },
            MenuEntrySpec {
                label: "Reset Zoom".to_owned(),
                shortcut: Some("Ctrl+0".to_owned()),
                tooltip: Some("Resets canvas zoom to 100%".to_owned()),
                command: TopBarCommand::ResetZoom,
                enabled: true,
            },
            MenuEntrySpec {
                label: "Fit To Window".to_owned(),
                shortcut: Some("F".to_owned()),
                tooltip: Some("Fits the entire document inside the canvas viewport".to_owned()),
                command: TopBarCommand::FitToWindow,
                enabled: true,
            },
            MenuEntrySpec {
                label: "Toggle Review Margin".to_owned(),
                shortcut: Some("Ctrl+M".to_owned()),
                tooltip: Some("Shows or hides the right-hand review margin panel".to_owned()),
                command: TopBarCommand::ToggleReviewMargin,
                enabled: true,
            },
            MenuEntrySpec {
                label: "New Document Tab".to_owned(),
                shortcut: Some("Ctrl+T".to_owned()),
                tooltip: Some("Opens a new blank sketchpad tab without closing current work".to_owned()),
                command: TopBarCommand::NewTab,
                enabled: true,
            },
            MenuEntrySpec {
                label: "Close Active Tab".to_owned(),
                shortcut: Some("Ctrl+W".to_owned()),
                tooltip: Some("Closes the currently active document tab".to_owned()),
                command: TopBarCommand::CloseActiveTab,
                enabled: true,
            },
            MenuEntrySpec {
                label: "Next Document Tab".to_owned(),
                shortcut: Some("Ctrl+Tab".to_owned()),
                tooltip: Some("Switches to the next open document tab".to_owned()),
                command: TopBarCommand::NextTab,
                enabled: true,
            },
            MenuEntrySpec {
                label: "Previous Document Tab".to_owned(),
                shortcut: Some("Ctrl+Shift+Tab".to_owned()),
                tooltip: Some("Switches to the previous open document tab".to_owned()),
                command: TopBarCommand::PreviousTab,
                enabled: true,
            },
            MenuEntrySpec {
                label: "Open In New Window".to_owned(),
                shortcut: None,
                tooltip: Some("Opens the current document in a new SoulSnip window".to_owned()),
                command: TopBarCommand::OpenInNewWindow,
                enabled: true,
            },
        ],
        TopBarMenu::Help => vec![
            MenuEntrySpec {
                label: "Quick Guide".to_owned(),
                shortcut: None,
                tooltip: Some(
                    "Shows a quick summary of how to capture, mark up, and share".to_owned(),
                ),
                command: TopBarCommand::OpenQuickGuide,
                enabled: true,
            },
            MenuEntrySpec {
                label: "About SoulSnip".to_owned(),
                shortcut: Some("F1".to_owned()),
                tooltip: Some(
                    "Displays SoulSnip version, dual license, and security mode information"
                        .to_owned(),
                ),
                command: TopBarCommand::OpenAboutDialog,
                enabled: true,
            },
            MenuEntrySpec {
                label: "Support & Donate".to_owned(),
                shortcut: None,
                tooltip: Some(
                    "Opens the SoulSnip Itch.io support and donation page when not in Air-Gapped Mode"
                        .to_owned(),
                ),
                command: TopBarCommand::OpenSupportDonate,
                enabled: true,
            },
        ],
    }
}

/// Returns the canonical 4-item layer z-order menu specification (`Move Forward`, `Move Backward`,
/// `Move to Front`, `Move to Back`) shared by the topbar `Edit` menu and the right-click canvas
/// component context menu.
pub fn layer_z_order_menu_entries(enabled: bool) -> Vec<MenuEntrySpec> {
    vec![
        MenuEntrySpec {
            label: "Move Forward".to_owned(),
            shortcut: Some("Ctrl+]".to_owned()),
            tooltip: Some("Moves the selected canvas layer forward one step in z-order".to_owned()),
            command: TopBarCommand::BringForward,
            enabled,
        },
        MenuEntrySpec {
            label: "Move Backward".to_owned(),
            shortcut: Some("Ctrl+[".to_owned()),
            tooltip: Some(
                "Moves the selected canvas layer backward one step in z-order".to_owned(),
            ),
            command: TopBarCommand::SendBackward,
            enabled,
        },
        MenuEntrySpec {
            label: "Move to Front".to_owned(),
            shortcut: Some("Ctrl+Shift+]".to_owned()),
            tooltip: Some(
                "Moves the selected canvas layer to the front of the z-order stack".to_owned(),
            ),
            command: TopBarCommand::BringToFront,
            enabled,
        },
        MenuEntrySpec {
            label: "Move to Back".to_owned(),
            shortcut: Some("Ctrl+Shift+[".to_owned()),
            tooltip: Some(
                "Moves the selected canvas layer to the back of the z-order stack".to_owned(),
            ),
            command: TopBarCommand::SendToBack,
            enabled,
        },
    ]
}

/// Evaluates horizontal layout zones with guaranteed non-overlapping bounds (per `bvy-ui-009`).
pub fn compute_titlebar_zones(
    titlebar_rect: Rect,
    left_cluster_width: f32,
    right_controls_width: f32,
    min_title_width: f32,
) -> TitlebarLayoutZones {
    let total_width = titlebar_rect.width();
    let left_w =
        left_cluster_width.min(total_width - right_controls_width - min_title_width).max(0.0);
    let right_w = right_controls_width.min(total_width - left_w).max(0.0);

    let left_cluster_rect =
        Rect::from_min_size(titlebar_rect.min, vec2(left_w, titlebar_rect.height()));

    let right_controls_rect = Rect::from_min_size(
        Pos2::new(titlebar_rect.max.x - right_w, titlebar_rect.min.y),
        vec2(right_w, titlebar_rect.height()),
    );

    let center_left = left_cluster_rect.max.x;
    let center_right = right_controls_rect.min.x.max(center_left);
    let center_title_rect = Rect::from_min_max(
        Pos2::new(center_left, titlebar_rect.min.y),
        Pos2::new(center_right, titlebar_rect.max.y),
    );

    TitlebarLayoutZones { left_cluster_rect, center_title_rect, right_controls_rect }
}

/// Anchors dropdown menus below their trigger button and clamps strictly within viewport bounds.
pub fn anchor_dropdown_rect(trigger_rect: Rect, menu_size: Vec2, viewport_rect: Rect) -> Rect {
    let mut min_x = trigger_rect.min.x;
    let mut min_y = trigger_rect.max.y + 2.0;

    if min_x + menu_size.x > viewport_rect.max.x {
        min_x = (viewport_rect.max.x - menu_size.x).max(viewport_rect.min.x);
    }
    if min_y + menu_size.y > viewport_rect.max.y {
        min_y = (trigger_rect.min.y - menu_size.y - 2.0).max(viewport_rect.min.y);
    }

    Rect::from_min_size(Pos2::new(min_x, min_y), menu_size)
}

/// Two-tier modifier-gated shortcut dispatcher (per `bvy-ui-011`).
pub fn evaluate_topbar_shortcut(
    key: egui::Key,
    modifiers: egui::Modifiers,
    wants_keyboard_input: bool,
) -> Option<TopBarCommand> {
    if key == egui::Key::Comma
        && (modifiers.ctrl || modifiers.command)
        && !modifiers.alt
        && !modifiers.shift
    {
        return Some(TopBarCommand::OpenSettings);
    }
    if wants_keyboard_input {
        return None;
    }

    match key {
        egui::Key::Copy if modifiers.shift => return Some(TopBarCommand::CopyFlattenedImage),
        egui::Key::Copy => return Some(TopBarCommand::CopyPromptBundle),
        egui::Key::Cut => return Some(TopBarCommand::CutSelection),
        egui::Key::Paste => return Some(TopBarCommand::PasteImage),
        _ => {}
    }

    if modifiers.ctrl || modifiers.command {
        match key {
            egui::Key::N if modifiers.shift => Some(TopBarCommand::NewBlankSketchpad),
            egui::Key::N => Some(TopBarCommand::NewCapture),
            egui::Key::T => Some(TopBarCommand::NewTab),
            egui::Key::W => Some(TopBarCommand::CloseActiveTab),
            egui::Key::Tab if modifiers.shift => Some(TopBarCommand::PreviousTab),
            egui::Key::Tab => Some(TopBarCommand::NextTab),
            egui::Key::F9 if modifiers.alt => Some(TopBarCommand::CaptureScrollbarAuto),
            egui::Key::F9 if modifiers.shift => Some(TopBarCommand::CaptureScrollingWindow),
            egui::Key::O => Some(TopBarCommand::OpenDocument),
            egui::Key::S if modifiers.shift => Some(TopBarCommand::SaveDocumentAs),
            egui::Key::S => Some(TopBarCommand::SaveDocument),
            egui::Key::Z if modifiers.shift => Some(TopBarCommand::Redo),
            egui::Key::Z => Some(TopBarCommand::Undo),
            egui::Key::Y => Some(TopBarCommand::Redo),
            egui::Key::C if modifiers.shift => Some(TopBarCommand::CopyFlattenedImage),
            egui::Key::C => Some(TopBarCommand::CopyPromptBundle),
            egui::Key::X => Some(TopBarCommand::CutSelection),
            egui::Key::V => Some(TopBarCommand::PasteImage),
            egui::Key::CloseBracket if modifiers.shift => Some(TopBarCommand::BringToFront),
            egui::Key::CloseBracket => Some(TopBarCommand::BringForward),
            egui::Key::OpenBracket if modifiers.shift => Some(TopBarCommand::SendToBack),
            egui::Key::OpenBracket => Some(TopBarCommand::SendBackward),
            egui::Key::G if modifiers.shift => Some(TopBarCommand::UngroupSelected),
            egui::Key::G => Some(TopBarCommand::GroupSelected),
            egui::Key::M if modifiers.shift => Some(TopBarCommand::ExportMarkdownManifest),
            egui::Key::M => Some(TopBarCommand::ToggleReviewMargin),
            egui::Key::R => Some(TopBarCommand::ToggleVoiceRecording),
            egui::Key::Num0 => Some(TopBarCommand::ResetZoom),
            egui::Key::Plus | egui::Key::Equals => Some(TopBarCommand::ZoomIn),
            egui::Key::Minus => Some(TopBarCommand::ZoomOut),
            _ => None,
        }
    } else if modifiers.alt
        && !modifiers.ctrl
        && !modifiers.mac_cmd
        && !modifiers.command
        && !modifiers.shift
    {
        match key {
            egui::Key::F9 => Some(TopBarCommand::CaptureSingleWindow),
            egui::Key::F4 => Some(TopBarCommand::ExitApp),
            _ => None,
        }
    } else if !modifiers.ctrl && !modifiers.alt && !modifiers.mac_cmd && !modifiers.command {
        if modifiers.shift {
            match key {
                egui::Key::R => Some(TopBarCommand::SelectTool(CanvasTool::Redaction)),
                _ => None,
            }
        } else {
            match key {
                egui::Key::F1 => Some(TopBarCommand::OpenAboutDialog),
                egui::Key::F9 => Some(TopBarCommand::StartRegionSnip),
                egui::Key::Space => Some(TopBarCommand::SelectTool(CanvasTool::Select)),
                egui::Key::V => Some(TopBarCommand::SelectTool(CanvasTool::CutVertical)),
                egui::Key::R => Some(TopBarCommand::SelectTool(CanvasTool::Rectangle)),
                egui::Key::E => Some(TopBarCommand::SelectTool(CanvasTool::Ellipse)),
                egui::Key::L => Some(TopBarCommand::SelectTool(CanvasTool::Line)),
                egui::Key::A => Some(TopBarCommand::SelectTool(CanvasTool::Arrow)),
                egui::Key::P => Some(TopBarCommand::SelectTool(CanvasTool::PointOfInterest)),
                egui::Key::S => Some(TopBarCommand::SelectTool(CanvasTool::StepSequence)),
                egui::Key::T => Some(TopBarCommand::SelectTool(CanvasTool::TextCallout)),
                egui::Key::X => Some(TopBarCommand::SelectTool(CanvasTool::Redaction)),
                egui::Key::C => Some(TopBarCommand::SelectTool(CanvasTool::Crop)),
                egui::Key::H => Some(TopBarCommand::SelectTool(CanvasTool::CutHorizontal)),
                egui::Key::F => Some(TopBarCommand::FitToWindow),
                egui::Key::Delete => Some(TopBarCommand::DeleteSelected),
                _ => None,
            }
        }
    } else {
        None
    }
}

/// App command authority used when validating OS capture bindings and generated variants.
pub fn app_command_conflicting_with_capture(
    chord: &crate::capture::HotkeyChord,
) -> Option<TopBarCommand> {
    let key = egui::Key::from_name(&chord.key)?;
    let modifiers = egui::Modifiers {
        ctrl: chord.ctrl,
        alt: chord.alt,
        shift: chord.shift,
        mac_cmd: chord.win,
        command: chord.ctrl || chord.win,
    };
    evaluate_topbar_shortcut(key, modifiers, false).filter(|command| {
        !matches!(
            command,
            TopBarCommand::StartRegionSnip
                | TopBarCommand::CaptureSingleWindow
                | TopBarCommand::CaptureScrollingWindow
                | TopBarCommand::CaptureScrollbarAuto
        )
    })
}
/// Evaluates an `egui::Event` (including `egui::Event::Copy`, `egui::Event::Cut`, `egui::Event::Paste`,
/// and `egui::Event::Key`) into an optional `TopBarCommand`, respecting `wants_keyboard_input`
/// so text editing widgets retain exclusive ownership of clipboard events (`bvy-ui-011`).
pub fn evaluate_topbar_event(
    event: &egui::Event,
    active_modifiers: egui::Modifiers,
    wants_keyboard_input: bool,
) -> Option<TopBarCommand> {
    if wants_keyboard_input {
        return None;
    }

    match event {
        egui::Event::Copy => {
            if active_modifiers.shift {
                Some(TopBarCommand::CopyFlattenedImage)
            } else {
                Some(TopBarCommand::CopyPromptBundle)
            }
        }
        egui::Event::Cut => Some(TopBarCommand::CutSelection),
        egui::Event::Paste(_) => Some(TopBarCommand::PasteImage),
        egui::Event::Key { key, pressed: true, repeat: false, modifiers, .. } => {
            evaluate_topbar_shortcut(*key, *modifiers, wants_keyboard_input)
        }
        _ => None,
    }
}

/// Local capture keys use the same active daemon bindings as OS capture keys.
pub fn evaluate_topbar_event_with_capture_config(
    event: &egui::Event,
    modifiers: egui::Modifiers,
    wants_keyboard_input: bool,
    config: &crate::capture::HotkeyDaemonConfig,
) -> Option<TopBarCommand> {
    if !wants_keyboard_input
        && let egui::Event::Key { key, pressed: true, repeat: false, modifiers, .. } = event
    {
        let chord = crate::capture::HotkeyChord::new(
            modifiers.ctrl,
            modifiers.alt,
            modifiers.shift,
            modifiers.mac_cmd,
            format!("{key:?}"),
        );
        if let Some((mode, _)) = crate::capture::route_capture_hotkey(&chord, config, false) {
            use crate::capture::CaptureMode;
            return match mode {
                CaptureMode::RegionSnip => Some(TopBarCommand::StartRegionSnip),
                CaptureMode::SingleWindow => Some(TopBarCommand::CaptureSingleWindow),
                CaptureMode::ScrollingWindow => Some(TopBarCommand::CaptureScrollingWindow),
                CaptureMode::ScrollbarAutoCapture => Some(TopBarCommand::CaptureScrollbarAuto),
                _ => None,
            };
        }
    }
    evaluate_topbar_event(event, modifiers, wants_keyboard_input).filter(|cmd| {
        !matches!(
            cmd,
            TopBarCommand::StartRegionSnip
                | TopBarCommand::CaptureSingleWindow
                | TopBarCommand::CaptureScrollingWindow
                | TopBarCommand::CaptureScrollbarAuto
        )
    })
}

/// Formats the document title with optional unsaved dirty star and zoom scale percentage.
pub fn format_titlebar_document_label(doc_name: &str, is_dirty: bool, zoom_percent: u32) -> String {
    let dirty_suffix = if is_dirty { "*" } else { "" };
    format!("{}{} ({zoom_percent}%)", doc_name, dirty_suffix)
}

/// Returns true if `point` lies within any registered interactive titlebar region.
pub fn is_point_in_interactive_rects(point: Pos2, interactive_rects: &[Rect]) -> bool {
    interactive_rects.iter().any(|rect| rect.contains(point))
}

/// Renders the unified Snagit-style integrated topbar inside the custom CSD window frame.
pub fn render_integrated_topbar(
    ui: &mut Ui,
    titlebar_rect: Rect,
    palette: &SoulSnipPalette,
    state: &mut TopBarState,
    doc_name: &str,
    is_maximized: bool,
) -> Option<CsdAction> {
    render_integrated_topbar_with_config(
        ui,
        titlebar_rect,
        palette,
        state,
        &crate::config::SoulSnipConfig::default(),
        doc_name,
        is_maximized,
    )
}

/// Renders the unified Snagit-style integrated topbar reading File menu state from the single-authority `SoulSnipConfig`.
pub fn render_integrated_topbar_with_config(
    ui: &mut Ui,
    titlebar_rect: Rect,
    palette: &SoulSnipPalette,
    state: &mut TopBarState,
    config: &crate::config::SoulSnipConfig,
    doc_name: &str,
    is_maximized: bool,
) -> Option<CsdAction> {
    let mut emitted_action: Option<CsdAction> = None;
    state.interactive_rects.clear();
    state.note_button_rect = None;
    state.point_button_rect = None;
    state.cut_button_rect = None;
    state.last_dropdown_rows.clear();
    if state.active_menu.is_none() && state.active_submenu.is_none() {
        state.open_dropdown_rect = None;
    }

    state.set_active_tool(state.active_tool);

    let left_cluster_width = 800.0;
    let right_controls_width = 110.0;
    let min_title_width = 140.0;

    let zones = compute_titlebar_zones(
        titlebar_rect,
        left_cluster_width,
        right_controls_width,
        min_title_width,
    );

    // 1. Left Cluster: Logo Badge + Menus + Quick Tool Pills (with consolidated Shape and Cut submenus)
    let left_ui_rect = zones.left_cluster_rect;
    let mut left_ui = ui.new_child(
        egui::UiBuilder::new().max_rect(left_ui_rect).layout(Layout::left_to_right(Align::Center)),
    );
    left_ui.spacing_mut().item_spacing.x = 5.0;

    left_ui.add_space(4.0);

    // Logo Pill
    let logo_btn = left_ui.add(
        Button::new(RichText::new("PL").strong().color(palette.accent_primary))
            .fill(palette.control_hover_bg)
            .corner_radius(CornerRadius::same(4))
            .stroke(Stroke::new(1.0, palette.border_stroke)),
    );
    state.interactive_rects.push(logo_btn.rect);

    left_ui.add_space(4.0);

    // Dropdown Menus: File, Edit, View, Help
    let menus = [
        (TopBarMenu::File, "File"),
        (TopBarMenu::Edit, "Edit"),
        (TopBarMenu::View, "View"),
        (TopBarMenu::Help, "Help"),
    ];
    for (menu, name) in menus {
        let is_active = state.active_menu == Some(menu);
        let btn = left_ui.add(
            Button::new(RichText::new(name).size(12.0))
                .fill(if is_active { palette.control_hover_bg } else { Color32::TRANSPARENT })
                .corner_radius(CornerRadius::same(4)),
        );
        state.interactive_rects.push(btn.rect);

        if btn.clicked() {
            state.active_submenu = None;
            state.active_menu = if is_active { None } else { Some(menu) };
            state.active_menu_group = None;
            state.menu_keyboard_index = None;
        }
    }

    left_ui.add_space(4.0);
    left_ui.separator();
    left_ui.add_space(4.0);

    // Quick Canvas Tool Strip: Direct tools + grouped Note, Point, and Cut submenu buttons
    enum ToolbarStripItem {
        DirectTool(CanvasTool, &'static str),
        SubmenuGroup(ToolSubmenu),
    }

    let strip_items = [
        ToolbarStripItem::DirectTool(CanvasTool::Select, "Select (Space)"),
        ToolbarStripItem::SubmenuGroup(ToolSubmenu::Note),
        ToolbarStripItem::SubmenuGroup(ToolSubmenu::Point),
        ToolbarStripItem::DirectTool(CanvasTool::StepSequence, "Step (S)"),
        ToolbarStripItem::DirectTool(CanvasTool::TextCallout, "Text (T)"),
        ToolbarStripItem::DirectTool(CanvasTool::Redaction, "Redact (X)"),
        ToolbarStripItem::SubmenuGroup(ToolSubmenu::Cut),
        ToolbarStripItem::DirectTool(CanvasTool::Pan, "Pan"),
    ];

    for item in strip_items {
        match item {
            ToolbarStripItem::DirectTool(tool, label) => {
                let is_active = state.active_tool == tool;
                let bg_color =
                    if is_active { palette.accent_primary } else { Color32::TRANSPARENT };
                let text_color =
                    if is_active { palette.contrast_text(bg_color) } else { palette.text_primary };

                let btn = left_ui.add(
                    Button::new(RichText::new(label).size(11.0).color(text_color))
                        .fill(bg_color)
                        .corner_radius(CornerRadius::same(4)),
                );
                state.interactive_rects.push(btn.rect);

                if btn.clicked() {
                    state.apply_command(TopBarCommand::SelectTool(tool));
                }
            }
            ToolbarStripItem::SubmenuGroup(submenu) => {
                let is_group_active = tool_submenu_group_for(state.active_tool) == Some(submenu);
                let is_submenu_open = state.active_submenu == Some(submenu);
                let bg_color = if is_group_active {
                    palette.accent_primary
                } else if is_submenu_open {
                    palette.control_hover_bg
                } else {
                    Color32::TRANSPARENT
                };
                let text_color = if is_group_active {
                    palette.contrast_text(bg_color)
                } else {
                    palette.text_primary
                };
                let label = format_tool_submenu_button_label(submenu, state);

                let btn = left_ui.add(
                    Button::new(RichText::new(label).size(11.0).color(text_color))
                        .fill(bg_color)
                        .corner_radius(CornerRadius::same(4)),
                );
                state.interactive_rects.push(btn.rect);
                match submenu {
                    ToolSubmenu::Note => state.note_button_rect = Some(btn.rect),
                    ToolSubmenu::Point => state.point_button_rect = Some(btn.rect),
                    ToolSubmenu::Cut => state.cut_button_rect = Some(btn.rect),
                }

                if btn.clicked() {
                    state.active_menu = None;
                    state.active_submenu = if is_submenu_open {
                        state.open_dropdown_rect = None;
                        None
                    } else {
                        Some(submenu)
                    };
                }
            }
        }
    }

    // 2. Right Cluster: Window Control Buttons (Minimize, Maximize/Restore, Close)
    let right_ui_rect = zones.right_controls_rect;
    let mut right_ui = ui.new_child(
        egui::UiBuilder::new().max_rect(right_ui_rect).layout(Layout::right_to_left(Align::Center)),
    );

    let btn_size = vec2(32.0, 24.0);

    // Close button
    let close_btn = right_ui.add_sized(
        btn_size,
        Button::new(RichText::new("x").size(13.0).color(palette.text_primary))
            .fill(Color32::TRANSPARENT)
            .corner_radius(CornerRadius::same(4)),
    );
    state.interactive_rects.push(close_btn.rect);
    if close_btn.clicked() {
        emitted_action = Some(CsdAction::Close);
    }

    // Maximize/Restore button
    let max_glyph = if is_maximized { "[=]" } else { "[ ]" };
    let max_btn = right_ui.add_sized(
        btn_size,
        Button::new(RichText::new(max_glyph).size(11.0).color(palette.text_secondary))
            .fill(Color32::TRANSPARENT)
            .corner_radius(CornerRadius::same(4)),
    );
    state.interactive_rects.push(max_btn.rect);
    if max_btn.clicked() {
        emitted_action = Some(CsdAction::ToggleMaximize(!is_maximized));
    }

    // Minimize button
    let min_btn = right_ui.add_sized(
        btn_size,
        Button::new(RichText::new("_").size(12.0).color(palette.text_secondary))
            .fill(Color32::TRANSPARENT)
            .corner_radius(CornerRadius::same(4)),
    );
    state.interactive_rects.push(min_btn.rect);
    if min_btn.clicked() {
        emitted_action = Some(CsdAction::Minimize);
    }

    // 3. Center Titlebar Zone: Document title with double-click maximize and drag sense
    let center_rect = zones.center_title_rect;
    let center_resp = ui.allocate_rect(center_rect, Sense::click_and_drag());
    if center_resp.double_clicked() {
        emitted_action = Some(CsdAction::ToggleMaximize(!is_maximized));
    } else if center_resp.dragged() {
        emitted_action = Some(CsdAction::StartDrag);
    }

    let doc_label = format_titlebar_document_label(doc_name, state.is_dirty, state.zoom_percent);
    let painter = ui.painter();
    painter.text(
        center_rect.center(),
        Align2::CENTER_CENTER,
        doc_label,
        egui::FontId::proportional(12.0),
        palette.text_secondary,
    );

    // 4. Render Dropdown Overlay if a top menu or tool submenu is active (per bvy-ui-010)
    let dropdown_spec: Option<(Id, Vec<MenuEntrySpec>, f32, Rect)> =
        if let Some(active_menu) = state.active_menu {
            let entries = menu_entries_for_with_config(active_menu, state, config);
            let trigger_rect = match active_menu {
                TopBarMenu::File => state.interactive_rects.get(1).copied(),
                TopBarMenu::Edit => state.interactive_rects.get(2).copied(),
                TopBarMenu::View => state.interactive_rects.get(3).copied(),
                TopBarMenu::Help => state.interactive_rects.get(4).copied(),
            }
            .unwrap_or(zones.left_cluster_rect);
            Some((
                Id::new("topbar_dropdown_popup"),
                entries,
                DEFAULT_TOP_MENU_MIN_WIDTH_PX,
                trigger_rect,
            ))
        } else if let Some(active_submenu) = state.active_submenu {
            let entries = tool_submenu_entries_for(active_submenu);
            let trigger_rect = match active_submenu {
                ToolSubmenu::Note => state.note_button_rect,
                ToolSubmenu::Point => state.point_button_rect,
                ToolSubmenu::Cut => state.cut_button_rect,
            }
            .unwrap_or(zones.left_cluster_rect);
            Some((
                Id::new("topbar_tool_submenu_popup"),
                entries,
                DEFAULT_TOOL_SUBMENU_MIN_WIDTH_PX,
                trigger_rect,
            ))
        } else {
            None
        };

    if let Some((popup_id, entries, min_menu_width, trigger_rect)) = dropdown_spec {
        let base_width = compute_dropdown_menu_width(&entries, min_menu_width);
        let menu_width = entries
            .iter()
            .map(|entry| {
                let label_w = ui
                    .painter()
                    .layout_no_wrap(
                        entry.label.clone(),
                        egui::FontId::proportional(12.0),
                        Color32::WHITE,
                    )
                    .size()
                    .x;
                let shortcut_w = entry.shortcut.as_ref().map_or(0.0, |sc| {
                    ui.painter()
                        .layout_no_wrap(
                            sc.clone(),
                            egui::FontId::proportional(10.0),
                            Color32::WHITE,
                        )
                        .size()
                        .x
                });
                let chrome_pad = 36.0;
                if shortcut_w > 0.0 {
                    label_w + MIN_MENU_SHORTCUT_GAP_PX + shortcut_w + chrome_pad
                } else {
                    label_w + chrome_pad
                }
            })
            .fold(base_width, f32::max);

        let entry_height = 24.0;
        let menu_height = entries.len() as f32 * entry_height + 40.0;

        let screen_rect = ui.ctx().input(|i| i.viewport().inner_rect).unwrap_or(ui.max_rect());
        let dropdown_rect =
            anchor_dropdown_rect(trigger_rect, vec2(menu_width, menu_height), screen_rect);

        state.open_dropdown_rect = Some(dropdown_rect);
        state.interactive_rects.push(dropdown_rect);

        // Render opaque popup frame (palette.panel_bg with alpha 255)
        let popup_frame = Frame::NONE
            .fill(palette.panel_bg)
            .corner_radius(CornerRadius::same(6))
            .stroke(Stroke::new(1.0, palette.border_focused_stroke))
            .inner_margin(Margin::same(4));

        egui::Area::new(popup_id).fixed_pos(dropdown_rect.min).order(egui::Order::Foreground).show(
            ui.ctx(),
            |ui| {
                popup_frame.show(ui, |ui| {
                    ui.set_min_width(menu_width);
                    ui.set_max_width(menu_width);
                    for (entry_index, entry) in entries.into_iter().enumerate() {
                        if state.active_menu_group.is_none()
                            && matches!(
                                entry.command,
                                TopBarCommand::OpenDocument
                                    | TopBarCommand::CloseActiveTab
                                    | TopBarCommand::CutSelection
                                    | TopBarCommand::GroupSelected
                                    | TopBarCommand::OpenSettings
                                    | TopBarCommand::FitToWindow
                                    | TopBarCommand::NextTab
                            )
                        {
                            ui.separator();
                        }
                        let is_selected_tool =
                            entry.command == TopBarCommand::SelectTool(state.active_tool);
                        let item_fill =
                            if is_selected_tool || state.menu_keyboard_index == Some(entry_index) {
                                palette.control_hover_bg
                            } else {
                                Color32::TRANSPARENT
                            };
                        let (item_btn, layout) =
                            entry.render_row(ui, palette, menu_width, item_fill);
                        state.last_dropdown_rows.push(layout);

                        if item_btn.clicked()
                            && let Some(action) = state.apply_command(entry.command)
                        {
                            emitted_action = Some(action);
                        }
                    }
                });
            },
        );
    }

    emitted_action
}

#[cfg(test)]
#[path = "topbar_tests.rs"]
mod tests;
