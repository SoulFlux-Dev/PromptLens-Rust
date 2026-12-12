//! Right-hand review margin panel state, layout caching, presentation helpers, and panel entrypoints.

mod cards_ui;
mod export_render;
#[path = "review_margin_focus.rs"]
mod focus;
mod overview_ui;
mod panel;
mod prompt;
pub(crate) use prompt::append_overview_references;
mod voice_ui;

pub use cards_ui::{
    paint_review_margin_tethers, process_review_margin_drag_and_drop,
    render_consolidated_card_header_and_chip_bar, render_pinned_overview_card,
    render_quick_export_header_bar,
};
pub use export_render::{optimize_image_for_export, render_composite_export_image};
use panel::render_review_margin_panel_impl;
pub use prompt::{
    format_prompt_bundle_markdown, format_prompt_bundle_markdown_with_memos,
    format_prompt_bundle_markdown_with_overview,
};
pub use voice_ui::{
    render_card_voice_memo_controls, render_microphone_selector, render_voice_memo_section,
};

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use egui::{
    Align, Button, Color32, CornerRadius, Frame, Id, Label, Layout, Margin, Pos2, Rect, RichText,
    ScrollArea, Sense, Stroke, TextEdit, Ui, UiBuilder, vec2,
};

use crate::audio::{
    DEFAULT_MP3_BITRATE_KBPS, VoiceMemoAction, VoiceMemoClip, VoiceMemoId, VoiceMemoState,
    format_duration_ms,
};
use crate::canvas::{
    AnnotationId, AnnotationItem, AnnotationKind, AnnotationScene, CanvasState,
    MIN_REDACTION_BLOCK_SIZE, RedactionMode, StatusStampKind,
};
pub use crate::canvas::{ConsolidatedReviewCardGroup, format_component_chip_label};
#[cfg(test)]
use crate::config::sanitize_filename_input_while_editing;
use crate::config::{
    ImageOptimizationPreset, QuickClipMode, SoulSnipConfig, generate_default_autoname,
    sanitize_filename_component,
};
use crate::manifest::{UNTRUSTED_SOURCE_WARNING, escape_markdown_source_text, safe_markdown_title};
pub use crate::smart_png::{ExportCoordinator, QuickCopyExportReceipt};
use crate::theme::SoulSnipPalette;
use crate::topbar::TopBarState;

/// Default docked width in logical points for the right-hand Word-style review margin panel.
pub const DEFAULT_REVIEW_MARGIN_WIDTH: f32 = 320.0;

/// Font size in logical points used for the `Name:` autonaming `TextEdit` so full `ProcessName_YYYY-MM-DD_HH-mm`
/// filenames display without horizontal truncation.
pub const NAME_INPUT_FONT_SIZE: f32 = 11.0;

/// Minimum allowed width in logical points for the review margin panel.
pub const MIN_REVIEW_MARGIN_WIDTH: f32 = 240.0;

/// Maximum allowed width in logical points for the review margin panel.
pub const MAX_REVIEW_MARGIN_WIDTH: f32 = 480.0;

/// Standardized 2em (24pt) edge and scrollbar clearance buffer per `bvy-ui-007`.
pub const MARGIN_2EM: f32 = 24.0;

/// Pixel width of the rendered side-by-side review margin column when `Comp: On` (`composite_export == true`).
pub const COMPOSITE_MARGIN_EXPORT_WIDTH_PX: usize = 280;

/// Minimum pointer displacement in logical points required before a comment card or component pill drag activates.
pub const CARD_DRAG_THRESHOLD_PX: f32 = 5.0;

/// High-visibility cyan stroke color (`#00E5FF`) painted around a hovered drop-target comment card during drag-and-drop.
pub const DROP_TARGET_HIGHLIGHT_COLOR: Color32 = Color32::from_rgb(0, 229, 255);

/// Payload carried during an active review margin drag-and-drop gesture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReviewMarginDragPayload {
    /// Dragging an entire review comment card (`source_id`) to merge it onto another comment card.
    Card { source_id: AnnotationId },
    /// Dragging a single component badge pill (`component_id`) out of a grouped comment card (`source_card_id`)
    /// to ungroup it into its own standalone card or move it onto another comment card.
    ComponentPill { component_id: AnnotationId, source_card_id: AnnotationId },
}

/// Live state for an in-progress review margin comment card or component pill drag gesture.
#[derive(Clone, Debug, PartialEq)]
pub struct ReviewMarginDragState {
    pub payload: ReviewMarginDragPayload,
    pub start_pos: Pos2,
    pub current_pos: Pos2,
    pub is_active: bool,
    pub drop_target_card_id: Option<AnnotationId>,
    pub will_ungroup_to_standalone: bool,
    pub indicator_text: String,
}

/// Only non-Redaction annotations with `item.has_comment_box == true` (auto-created exclusively for
/// Note shapes `Rectangle` / `Ellipse`, or explicitly attached / grouped) render comment cards.
pub fn is_review_margin_annotation(item: &AnnotationItem) -> bool {
    item.is_review_margin_annotation()
}

/// Clamps the review margin panel width to finite bounds `[MIN_REVIEW_MARGIN_WIDTH, MAX_REVIEW_MARGIN_WIDTH]`.
pub fn clamp_margin_width(width: f32) -> f32 {
    if !width.is_finite() {
        DEFAULT_REVIEW_MARGIN_WIDTH
    } else {
        width.clamp(MIN_REVIEW_MARGIN_WIDTH, MAX_REVIEW_MARGIN_WIDTH)
    }
}

/// Computed visual and semantic presentation model for a single Word-style review comment card.
#[derive(Clone, Debug, PartialEq)]
pub struct ReviewCardPresentation {
    pub annotation_id: AnnotationId,
    pub badge_number: u32,
    pub marker_tag: String,
    pub kind_label: &'static str,
    pub geometry_summary: String,
    pub comment_preview: String,
    pub is_expanded: bool,
    pub is_selected: bool,
    pub is_hovered: bool,
    pub card_fill: Color32,
    pub border_stroke: Stroke,
    pub badge_fill: Color32,
    pub badge_text_color: Color32,
    pub connector_active: bool,
}

/// Computed visual and semantic presentation model for the pinned whole-image Overview section.
#[derive(Clone, Debug, PartialEq)]
pub struct OverviewCardPresentation {
    pub badge_tag: &'static str,
    pub title_label: &'static str,
    pub dimension_summary: String,
    pub notes_preview: String,
    pub has_notes: bool,
    pub is_expanded: bool,
    pub is_focused: bool,
    pub is_hovered: bool,
    pub is_pinned: bool,
    pub card_fill: Color32,
    pub border_stroke: Stroke,
    pub badge_fill: Color32,
    pub badge_text_color: Color32,
}

/// Screen-space geometry for a Word-style elbow connector tether linking a canvas annotation
/// to its corresponding comment card in the right review margin.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ConnectorTetherGeometry {
    pub annotation_id: AnnotationId,
    pub canvas_anchor_screen: Pos2,
    pub elbow_screen: Pos2,
    pub card_anchor_screen: Pos2,
    pub color: Color32,
    pub stroke_width: f32,
    pub is_emphasized: bool,
}

/// Deterministic user and programmatic actions dispatched within the Word-style review margin panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReviewMarginAction {
    SelectCard(AnnotationId),
    ToggleSelectCard(AnnotationId),
    ShiftAddToGroup(AnnotationId),
    GroupSelected,
    LinkSelectedToOverview,
    SelectOverviewReference(AnnotationId),
    RemoveOverviewReference(AnnotationId),
    GroupAnnotations(Vec<AnnotationId>),
    MergeWithPrevious(AnnotationId),
    UngroupCard(AnnotationId),
    DragMergeCards { source_id: AnnotationId, target_id: AnnotationId },
    UngroupComponentPill(AnnotationId),
    RemoveComponentFromGroup(AnnotationId),
    MoveComponentToCard { component_id: AnnotationId, target_card_id: AnnotationId },
    ToggleExpand(AnnotationId),
    SetExpanded { id: AnnotationId, expanded: bool },
    UpdateComment { id: AnnotationId, comment: String },
    DeleteAnnotation(AnnotationId),
    HoverCard(Option<AnnotationId>),
    ExpandAll,
    CollapseAll,
    ToggleOverviewExpand,
    SetOverviewExpanded(bool),
    UpdateOverviewNotes(String),
    ClearOverviewNotes,
    HoverOverview(bool),
    UpdateExportBaseName(String),
    SetDestinationDirectory(PathBuf),
    BrowseDestinationFolder,
    ToggleClipMode,
    SetClipMode(QuickClipMode),
    ToggleCompositeExport,
    SetCompositeExport(bool),
    CycleImageOptimization,
    SetImageOptimization(ImageOptimizationPreset),
    ToggleOpenWindowAfterCapture,
    SetOpenWindowAfterCapture(bool),
    TriggerQuickCopy,
    TriggerPromptCopy,
    FlattenImage,
    DeselectAll,
}

/// Formats a compact geometry summary string in document pixel coordinates for an `AnnotationItem`.
pub fn format_annotation_geometry_summary(item: &AnnotationItem) -> (&'static str, String) {
    match &item.kind {
        AnnotationKind::Rectangle { rect } => (
            "Rectangle",
            format!(
                "({:.0}, {:.0}) {}x{} px",
                rect.min.x,
                rect.min.y,
                rect.width().round().max(1.0) as i32,
                rect.height().round().max(1.0) as i32
            ),
        ),
        AnnotationKind::Ellipse { rect } => (
            "Ellipse",
            format!(
                "({:.0}, {:.0}) {}x{} px",
                rect.min.x,
                rect.min.y,
                rect.width().round().max(1.0) as i32,
                rect.height().round().max(1.0) as i32
            ),
        ),
        AnnotationKind::Line { start, end } => {
            ("Line", format!("({:.0}, {:.0}) -> ({:.0}, {:.0})", start.x, start.y, end.x, end.y))
        }
        AnnotationKind::Arrow { start, end } => {
            ("Arrow", format!("({:.0}, {:.0}) -> ({:.0}, {:.0})", start.x, start.y, end.x, end.y))
        }
        AnnotationKind::PointOfInterest { position, .. } => {
            ("Point of Interest", format!("({:.0}, {:.0}) px", position.x, position.y))
        }
        AnnotationKind::StepSequence { position, .. } => {
            ("Step Sequence", format!("({:.0}, {:.0}) px", position.x, position.y))
        }
        AnnotationKind::StatusStamp { position, stamp_kind, .. } => {
            let label = match stamp_kind {
                StatusStampKind::Checkmark => "Status Stamp (Checkmark)",
                StatusStampKind::Warning => "Status Stamp (Warning)",
                StatusStampKind::Cross => "Status Stamp (Cross)",
            };
            (label, format!("({:.0}, {:.0}) px", position.x, position.y))
        }
        AnnotationKind::TextCallout { rect, leader_target, .. } => {
            let geom = match leader_target {
                Some(target) => format!(
                    "({:.0}, {:.0}) {}x{} px -> ({:.0}, {:.0})",
                    rect.min.x,
                    rect.min.y,
                    rect.width().round().max(1.0) as i32,
                    rect.height().round().max(1.0) as i32,
                    target.x,
                    target.y
                ),
                None => format!(
                    "({:.0}, {:.0}) {}x{} px",
                    rect.min.x,
                    rect.min.y,
                    rect.width().round().max(1.0) as i32,
                    rect.height().round().max(1.0) as i32
                ),
            };
            ("Text Callout", geom)
        }
        AnnotationKind::Redaction { rect, mode, block_size, .. } => match mode {
            RedactionMode::Pixelate => (
                "Redaction (Pixelate)",
                format!(
                    "({:.0}, {:.0}) {}x{} px ({}px mosaic)",
                    rect.min.x,
                    rect.min.y,
                    rect.width().round().max(1.0) as i32,
                    rect.height().round().max(1.0) as i32,
                    (*block_size).max(MIN_REDACTION_BLOCK_SIZE)
                ),
            ),
            RedactionMode::Blackout => (
                "Redaction (Blackout)",
                format!(
                    "({:.0}, {:.0}) {}x{} px (solid mask)",
                    rect.min.x,
                    rect.min.y,
                    rect.width().round().max(1.0) as i32,
                    rect.height().round().max(1.0) as i32
                ),
            ),
        },
    }
}

/// Truncates a single-line comment preview cleanly at a character boundary for collapsed cards.
pub fn format_collapsed_comment_preview(comment: &str, max_chars: usize) -> String {
    let normalized: String = comment.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.is_empty() {
        return "No comment yet (click to expand)".to_owned();
    }
    let limit = max_chars.max(8);
    let char_count = normalized.chars().count();
    if char_count <= limit {
        normalized
    } else {
        let prefix: String = normalized.chars().take(limit.saturating_sub(3)).collect();
        format!("{prefix}...")
    }
}

/// Computes container-level selection/hover framing and high-contrast badge ink (`bvy-ui-009`)
/// for a single annotation's review card.
pub fn compute_card_presentation(
    item: &AnnotationItem,
    is_expanded: bool,
    is_selected: bool,
    is_hovered: bool,
    palette: &SoulSnipPalette,
) -> ReviewCardPresentation {
    let (kind_label, geometry_summary) = format_annotation_geometry_summary(item);
    let comment_preview = format_collapsed_comment_preview(&item.comment, 52);

    let (card_fill, border_stroke) = if is_selected {
        (Color32::from_rgb(33, 39, 50), Stroke::new(1.75, palette.border_focused_stroke))
    } else if is_hovered {
        (palette.control_hover_bg, Stroke::new(1.5, item.color))
    } else {
        (palette.panel_bg, Stroke::new(1.0, palette.border_stroke))
    };

    let badge_fill = item.color;
    let badge_text_color = palette.contrast_text(badge_fill);

    ReviewCardPresentation {
        annotation_id: item.id,
        badge_number: item.badge_number,
        marker_tag: item.marker_tag(),
        kind_label,
        geometry_summary,
        comment_preview,
        is_expanded,
        is_selected,
        is_hovered,
        card_fill,
        border_stroke,
        badge_fill,
        badge_text_color,
        connector_active: is_selected || is_hovered,
    }
}

/// Computes container-level framing and high-contrast badge ink (`bvy-ui-009`) for the pinned
/// collapsible Image Overview section.
pub fn compute_overview_card_presentation(
    overview_notes: &str,
    image_size: egui::Vec2,
    is_expanded: bool,
    is_focused: bool,
    is_hovered: bool,
    palette: &SoulSnipPalette,
) -> OverviewCardPresentation {
    let w = image_size.x.round().max(1.0) as u32;
    let h = image_size.y.round().max(1.0) as u32;
    let dimension_summary = format!("{w}x{h} px");
    let has_notes = !overview_notes.trim().is_empty();
    let notes_preview = if has_notes {
        format_collapsed_comment_preview(overview_notes, 52)
    } else {
        "No overview notes yet (click to expand)".to_owned()
    };

    let (card_fill, border_stroke) = if is_focused {
        (Color32::from_rgb(33, 39, 50), Stroke::new(1.75, palette.border_focused_stroke))
    } else if is_hovered {
        (palette.control_hover_bg, Stroke::new(1.5, palette.accent_primary))
    } else {
        (palette.panel_bg, Stroke::new(1.0, palette.border_stroke))
    };

    let badge_fill = palette.accent_primary;
    let badge_text_color = palette.contrast_text(badge_fill);

    OverviewCardPresentation {
        badge_tag: "[OV]",
        title_label: "Image Overview",
        dimension_summary,
        notes_preview,
        has_notes,
        is_expanded,
        is_focused,
        is_hovered,
        is_pinned: true,
        card_fill,
        border_stroke,
        badge_fill,
        badge_text_color,
    }
}

/// Computes the screen-space Word-style elbow tether connecting the right edge of `annotation_bounds`
/// on the 2D canvas to the left edge of `card_rect` in the review margin panel.
pub fn compute_connector_tether(
    annotation_id: AnnotationId,
    annotation_bounds: Rect,
    card_rect: Rect,
    color: Color32,
    is_selected: bool,
    is_hovered: bool,
) -> ConnectorTetherGeometry {
    let canvas_anchor_screen = Pos2::new(annotation_bounds.max.x, annotation_bounds.center().y);
    let card_anchor_screen = Pos2::new(card_rect.min.x, card_rect.center().y);
    let mid_x = ((canvas_anchor_screen.x + card_anchor_screen.x) * 0.5).max(canvas_anchor_screen.x);
    let elbow_screen = Pos2::new(mid_x, card_anchor_screen.y);
    let is_emphasized = is_selected || is_hovered;
    let stroke_width = if is_selected {
        1.0
    } else if is_hovered {
        0.85
    } else {
        0.75
    };

    ConnectorTetherGeometry {
        annotation_id,
        canvas_anchor_screen,
        elbow_screen,
        card_anchor_screen,
        color,
        stroke_width,
        is_emphasized,
    }
}

/// Unifies hover state across the 2D canvas and the review margin panel.
/// Hovering either a review card in the margin or a shape on the canvas highlights both.
pub fn synchronize_bidirectional_hover(
    canvas_hovered_id: Option<AnnotationId>,
    margin_hovered_id: Option<AnnotationId>,
) -> Option<AnnotationId> {
    margin_hovered_id.or(canvas_hovered_id)
}

/// Transient per-frame UI hit-test rectangles and layout caches for the Review Margin.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReviewMarginLayoutCache {
    pub last_name_input_rect: Option<Rect>,
    pub last_browse_folder_button_rect: Option<Rect>,
    pub last_clip_toggle_rect: Option<Rect>,
    pub last_comp_toggle_rect: Option<Rect>,
    pub last_opt_toggle_rect: Option<Rect>,
    pub last_open_toggle_rect: Option<Rect>,
    pub last_quick_copy_button_rect: Option<Rect>,
    pub last_flatten_image_button_rect: Option<Rect>,
    pub last_overview_card_rect: Option<Rect>,
    pub last_panel_rect: Option<Rect>,
    pub card_screen_rects: BTreeMap<AnnotationId, Rect>,
    pub consolidated_card_rects: BTreeMap<AnnotationId, Rect>,
    pub group_header_badge_rects: BTreeMap<AnnotationId, Rect>,
    pub component_chip_bar_rects: BTreeMap<AnnotationId, Rect>,
    pub component_pill_rects: BTreeMap<AnnotationId, Rect>,
    pub component_chip_remove_rects: BTreeMap<AnnotationId, Rect>,
    pub memo_scrubber_rects: BTreeMap<VoiceMemoId, Rect>,
}

impl ReviewMarginLayoutCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear_all(&mut self) {
        self.last_name_input_rect = None;
        self.last_browse_folder_button_rect = None;
        self.last_clip_toggle_rect = None;
        self.last_comp_toggle_rect = None;
        self.last_opt_toggle_rect = None;
        self.last_open_toggle_rect = None;
        self.last_quick_copy_button_rect = None;
        self.last_flatten_image_button_rect = None;
        self.last_overview_card_rect = None;
        self.last_panel_rect = None;
        self.clear_frame_maps();
    }

    pub fn clear_frame_maps(&mut self) {
        self.card_screen_rects.clear();
        self.consolidated_card_rects.clear();
        self.group_header_badge_rects.clear();
        self.component_chip_bar_rects.clear();
        self.component_pill_rects.clear();
        self.component_chip_remove_rects.clear();
        self.memo_scrubber_rects.clear();
    }

    pub fn retain_valid_cards(&mut self, valid_ids: &BTreeSet<AnnotationId>) {
        self.card_screen_rects.retain(|id, _| valid_ids.contains(id));
        self.consolidated_card_rects.retain(|id, _| valid_ids.contains(id));
        self.group_header_badge_rects.retain(|id, _| valid_ids.contains(id));
        self.component_chip_bar_rects.retain(|id, _| valid_ids.contains(id));
        self.component_pill_rects.retain(|id, _| valid_ids.contains(id));
        self.component_chip_remove_rects.retain(|id, _| valid_ids.contains(id));
    }

    pub fn remove_card(&mut self, id: AnnotationId) {
        self.card_screen_rects.remove(&id);
        self.consolidated_card_rects.remove(&id);
        self.group_header_badge_rects.remove(&id);
        self.component_chip_bar_rects.remove(&id);
        self.component_pill_rects.remove(&id);
        self.component_chip_remove_rects.remove(&id);
    }

    pub fn card_id_at_pos(&self, screen_pos: Pos2) -> Option<AnnotationId> {
        self.consolidated_card_rects
            .iter()
            .find_map(|(&id, rect)| rect.contains(screen_pos).then_some(id))
    }

    pub fn component_pill_at_pos(&self, screen_pos: Pos2) -> Option<AnnotationId> {
        self.component_pill_rects
            .iter()
            .find_map(|(&id, rect)| rect.contains(screen_pos).then_some(id))
    }

    pub fn contains_panel_pos(&self, screen_pos: Pos2, margin_open: bool) -> bool {
        margin_open && self.last_panel_rect.is_some_and(|r| r.contains(screen_pos))
    }
}

/// Stateful controller for the docked Word-style review margin panel.
#[derive(Clone, Debug, PartialEq)]
pub struct ReviewMarginState {
    pub review_document_error: Option<String>,
    pub review_recovery_path: Option<PathBuf>,
    pub review_document_actions: Vec<crate::review_documents::ReviewDocumentAction>,
    pub review_image_update_required: bool,
    pub review_image_checkpoint:
        Option<(u64, usize, bool, ImageOptimizationPreset, [usize; 2], u64)>,
    pub width: f32,
    pub export_base_name: String,
    pub name_editor_active: bool,
    pub pending_folder_selection_override: Option<PathBuf>,
    pub pending_config_actions: Vec<ReviewMarginAction>,
    pub browse_folder_requested: bool,
    pub quick_copy_requested: bool,
    pub prompt_copy_requested: bool,
    pub last_quick_copy_receipt: Option<QuickCopyExportReceipt>,
    pub last_export_identity: Option<crate::smart_png::ReviewExportIdentity>,
    pub overview_expanded: bool,
    pub overview_hovered: bool,
    pub overview_editor_active: bool,
    /// One-shot focus and cursor-to-end handoff for the pinned Image Overview editor.
    pub pending_overview_focus: bool,
    pub collapsed_cards: BTreeSet<AnnotationId>,
    pub hovered_card_id: Option<AnnotationId>,
    pub active_editor_id: Option<AnnotationId>,
    /// One-shot focus and scroll handoff from a newly created canvas component.
    pub pending_comment_focus_id: Option<AnnotationId>,
    /// Persistent last-selected comment box (`None` = Image Overview).
    pub last_selected_comment_box: Option<AnnotationId>,
    pub last_observed_selected_id: Option<AnnotationId>,
    pub show_tether_lines: bool,
    pub layout: ReviewMarginLayoutCache,
    pub active_drag: Option<ReviewMarginDragState>,
    pub last_drop_target_card_id: Option<AnnotationId>,
    pub last_drag_indicator_text: Option<String>,
    pub card_voice_memo_counts: BTreeMap<AnnotationId, usize>,
    pub last_copied_prompt_bundle: Option<String>,
    pub last_exported_manifest: Option<crate::manifest::ManifestExportOutcome>,
}

impl Default for ReviewMarginState {
    fn default() -> Self {
        Self::new(DEFAULT_REVIEW_MARGIN_WIDTH)
    }
}

impl ReviewMarginState {
    /// Creates a new `ReviewMarginState` with clamped panel width, default autoname, pinned Overview card expanded, and tether connectors enabled.
    pub fn new(width: f32) -> Self {
        Self {
            review_document_error: None,
            review_recovery_path: None,
            review_document_actions: Vec::new(),
            review_image_update_required: false,
            review_image_checkpoint: None,
            width: clamp_margin_width(width),
            export_base_name: generate_default_autoname(None),
            name_editor_active: false,
            pending_folder_selection_override: None,
            pending_config_actions: Vec::new(),
            browse_folder_requested: false,
            quick_copy_requested: false,
            prompt_copy_requested: false,
            last_quick_copy_receipt: None,
            last_export_identity: None,
            overview_expanded: true,
            overview_hovered: false,
            overview_editor_active: false,
            pending_overview_focus: false,
            collapsed_cards: BTreeSet::new(),
            hovered_card_id: None,
            active_editor_id: None,
            pending_comment_focus_id: None,
            last_selected_comment_box: None,
            last_observed_selected_id: None,
            show_tether_lines: true,
            layout: ReviewMarginLayoutCache::new(),
            active_drag: None,
            last_drop_target_card_id: None,
            last_drag_indicator_text: None,
            card_voice_memo_counts: BTreeMap::new(),
            last_copied_prompt_bundle: None,
            last_exported_manifest: None,
        }
    }

    /// Refreshes `self.export_base_name` using `generate_default_autoname(process_or_window_name)`.
    pub fn refresh_autoname(&mut self, process_or_window_name: Option<&str>) {
        self.export_base_name = generate_default_autoname(process_or_window_name);
    }

    /// Returns `true` if the pinned whole-image Overview section is currently expanded.
    pub fn is_overview_expanded(&self) -> bool {
        self.overview_expanded
    }

    /// Explicitly sets whether the pinned whole-image Overview section is expanded or collapsed.
    pub fn set_overview_expanded(&mut self, expanded: bool) {
        self.overview_expanded = expanded;
        if !expanded {
            self.overview_editor_active = false;
        }
    }

    /// Toggles the expanded/collapsed state of the pinned whole-image Overview section and returns its new `is_expanded` state.
    pub fn toggle_overview_expanded(&mut self) -> bool {
        let next = !self.overview_expanded;
        self.set_overview_expanded(next);
        next
    }

    /// Returns `true` if the comment card for `id` is currently expanded (default is `true`).
    pub fn is_card_expanded(&self, id: AnnotationId) -> bool {
        !self.collapsed_cards.contains(&id)
    }

    /// Explicitly sets whether the comment card for `id` is expanded or collapsed.
    pub fn set_card_expanded(&mut self, id: AnnotationId, expanded: bool) {
        if expanded {
            self.collapsed_cards.remove(&id);
        } else {
            self.collapsed_cards.insert(id);
            if self.active_editor_id == Some(id) {
                self.active_editor_id = None;
            }
        }
    }

    /// Toggles the expanded/collapsed state of card `id` and returns its new `is_expanded` state.
    pub fn toggle_card_expanded(&mut self, id: AnnotationId) -> bool {
        let next_expanded = !self.is_card_expanded(id);
        self.set_card_expanded(id, next_expanded);
        next_expanded
    }

    /// Expands all comment cards in the review margin.
    pub fn expand_all(&mut self, _annotations: &[AnnotationItem]) {
        self.collapsed_cards.clear();
    }

    /// Collapses all comment cards currently present in `annotations` (excluding Redaction masks).
    pub fn collapse_all(&mut self, annotations: &[AnnotationItem]) {
        for item in annotations.iter().filter(|a| is_review_margin_annotation(a)) {
            self.collapsed_cards.insert(item.id);
        }
        self.active_editor_id = None;
    }

    /// Prunes any card state referencing annotation IDs no longer present on the canvas
    /// or belonging to Redaction masks.
    pub fn prune_stale_cards(&mut self, annotations: &[AnnotationItem]) {
        let valid_ids: BTreeSet<AnnotationId> =
            annotations.iter().filter(|a| is_review_margin_annotation(a)).map(|a| a.id).collect();
        self.collapsed_cards.retain(|id| valid_ids.contains(id));
        self.layout.retain_valid_cards(&valid_ids);
        self.card_voice_memo_counts.retain(|id, _| valid_ids.contains(id));
        if self.hovered_card_id.is_some_and(|id| !valid_ids.contains(&id)) {
            self.hovered_card_id = None;
        }
        if self.pending_comment_focus_id.is_some_and(|id| !valid_ids.contains(&id)) {
            self.pending_comment_focus_id = None;
        }
        if self.active_editor_id.is_some_and(|id| !valid_ids.contains(&id)) {
            self.active_editor_id = None;
        }
        if self.last_selected_comment_box.is_some_and(|id| !valid_ids.contains(&id)) {
            self.last_selected_comment_box = None;
        }
        if self.last_observed_selected_id.is_some_and(|id| !valid_ids.contains(&id)) {
            self.last_observed_selected_id = None;
        }
        if let Some(drag) = &self.active_drag {
            let valid_drag = match drag.payload {
                ReviewMarginDragPayload::Card { source_id } => valid_ids.contains(&source_id),
                ReviewMarginDragPayload::ComponentPill { component_id, source_card_id } => {
                    valid_ids.contains(&component_id) && valid_ids.contains(&source_card_id)
                }
            };
            if !valid_drag {
                self.cancel_drag();
            }
        }
    }

    /// Returns `true` when a comment card or component pill drag has crossed `CARD_DRAG_THRESHOLD_PX`.
    pub fn is_dragging(&self) -> bool {
        self.active_drag.as_ref().is_some_and(|d| d.is_active)
    }

    /// Initiates a comment card drag candidate for `source_id` at `start_pos`.
    /// The drag remains inactive until the pointer moves beyond `CARD_DRAG_THRESHOLD_PX` (`5.0px`).
    pub fn begin_card_drag(
        &mut self,
        source_id: AnnotationId,
        start_pos: Pos2,
        canvas: &CanvasState,
    ) -> bool {
        let is_eligible = canvas.can_group_comment_card(source_id);
        if !is_eligible {
            return false;
        }
        self.active_drag = Some(ReviewMarginDragState {
            payload: ReviewMarginDragPayload::Card { source_id },
            start_pos,
            current_pos: start_pos,
            is_active: false,
            drop_target_card_id: None,
            will_ungroup_to_standalone: false,
            indicator_text: String::new(),
        });
        self.last_drop_target_card_id = None;
        self.last_drag_indicator_text = None;
        true
    }

    /// Initiates a component badge pill drag candidate for `component_id` inside grouped card `source_card_id`
    /// at `start_pos`.
    pub fn begin_component_pill_drag(
        &mut self,
        component_id: AnnotationId,
        source_card_id: AnnotationId,
        start_pos: Pos2,
        canvas: &CanvasState,
    ) -> bool {
        let is_eligible = canvas.can_group_comment_card(component_id)
            && canvas.scene.group_members(component_id).len() >= 2;
        if !is_eligible {
            return false;
        }
        self.active_drag = Some(ReviewMarginDragState {
            payload: ReviewMarginDragPayload::ComponentPill { component_id, source_card_id },
            start_pos,
            current_pos: start_pos,
            is_active: false,
            drop_target_card_id: None,
            will_ungroup_to_standalone: false,
            indicator_text: String::new(),
        });
        self.last_drop_target_card_id = None;
        self.last_drag_indicator_text = None;
        true
    }

    /// Updates an in-progress comment card or component pill drag at `current_pos`, evaluating the
    /// `CARD_DRAG_THRESHOLD_PX` (`5.0px`) activation gate, drop-target card highlight, and floating
    /// drag indicator text.
    pub fn update_drag(&mut self, current_pos: Pos2, canvas: &CanvasState) -> bool {
        let hovered_card =
            self.layout.card_id_at_pos(current_pos).filter(|id| canvas.can_group_comment_card(*id));
        let Some(drag) = &mut self.active_drag else {
            return false;
        };
        drag.current_pos = current_pos;
        if !drag.is_active {
            let delta = current_pos - drag.start_pos;
            if delta.x.abs() <= CARD_DRAG_THRESHOLD_PX && delta.y.abs() <= CARD_DRAG_THRESHOLD_PX {
                return false;
            }
            drag.is_active = true;
        }

        match drag.payload {
            ReviewMarginDragPayload::Card { source_id } => {
                let source_label = canvas.scene.annotation_badge_label(source_id);
                if let Some(target_id) =
                    hovered_card.filter(|&tid| !canvas.scene.are_in_same_group(source_id, tid))
                {
                    let target_label = canvas.scene.annotation_badge_label(target_id);
                    drag.drop_target_card_id = Some(target_id);
                    drag.will_ungroup_to_standalone = false;
                    drag.indicator_text =
                        format!("Drop to group {source_label} with {target_label}");
                } else {
                    drag.drop_target_card_id = None;
                    drag.will_ungroup_to_standalone = false;
                    drag.indicator_text = format!("Drop on another card to group {source_label}");
                }
            }
            ReviewMarginDragPayload::ComponentPill { component_id, source_card_id } => {
                let comp_label = canvas.scene.annotation_badge_label(component_id);
                if let Some(target_id) = hovered_card {
                    if target_id == source_card_id
                        || canvas.scene.are_in_same_group(component_id, target_id)
                    {
                        drag.drop_target_card_id = None;
                        drag.will_ungroup_to_standalone = false;
                        drag.indicator_text =
                            format!("Drag {comp_label} out to ungroup or onto another card");
                    } else {
                        let target_label = canvas.scene.annotation_badge_label(target_id);
                        drag.drop_target_card_id = Some(target_id);
                        drag.will_ungroup_to_standalone = false;
                        drag.indicator_text =
                            format!("Drop to move {comp_label} to {target_label}");
                    }
                } else {
                    drag.drop_target_card_id = None;
                    drag.will_ungroup_to_standalone = true;
                    drag.indicator_text =
                        format!("Release to ungroup {comp_label} into its own card");
                }
            }
        }

        self.last_drop_target_card_id = drag.drop_target_card_id;
        self.last_drag_indicator_text =
            (!drag.indicator_text.is_empty()).then(|| drag.indicator_text.clone());
        true
    }

    /// Completes an in-progress drag at `drop_pos` and returns the resulting `ReviewMarginAction`
    /// (`DragMergeCards`, `UngroupComponentPill`, or `MoveComponentToCard`) when the drag was active
    /// and released over a valid drop zone.
    pub fn finish_drag(
        &mut self,
        drop_pos: Option<Pos2>,
        canvas: &CanvasState,
    ) -> Option<ReviewMarginAction> {
        if let Some(pos) = drop_pos {
            self.update_drag(pos, canvas);
        }
        let drag = self.active_drag.take()?;
        if !drag.is_active {
            self.last_drop_target_card_id = None;
            return None;
        }
        match drag.payload {
            ReviewMarginDragPayload::Card { source_id } => drag
                .drop_target_card_id
                .filter(|&target_id| !canvas.scene.are_in_same_group(source_id, target_id))
                .map(|target_id| ReviewMarginAction::DragMergeCards { source_id, target_id }),
            ReviewMarginDragPayload::ComponentPill { component_id, .. } => {
                if let Some(target_card_id) = drag
                    .drop_target_card_id
                    .filter(|&tid| !canvas.scene.are_in_same_group(component_id, tid))
                {
                    Some(ReviewMarginAction::MoveComponentToCard { component_id, target_card_id })
                } else if drag.will_ungroup_to_standalone {
                    Some(ReviewMarginAction::UngroupComponentPill(component_id))
                } else {
                    None
                }
            }
        }
    }

    /// Finishes an active drag at `drop_pos` and immediately applies any resulting `ReviewMarginAction`
    /// against `self` and `canvas`.
    pub fn complete_drag(&mut self, drop_pos: Option<Pos2>, canvas: &mut CanvasState) -> bool {
        if let Some(action) = self.finish_drag(drop_pos, canvas) {
            self.apply_action(action, canvas)
        } else {
            false
        }
    }

    /// Cancels any active or pending comment card / component pill drag without mutating grouping state.
    pub fn cancel_drag(&mut self) {
        self.active_drag = None;
        self.last_drop_target_card_id = None;
        self.last_drag_indicator_text = None;
    }

    /// Returns `true` when the review margin panel is open and `screen_pos` lies inside its bounds
    /// or when a review margin card/pill drag is actively in progress (`bvy-ui-001`).
    pub fn contains_pointer(&self, screen_pos: Pos2, margin_open: bool) -> bool {
        (margin_open && self.is_dragging())
            || self.layout.contains_panel_pos(screen_pos, margin_open)
    }

    /// Resolves the canonical `AnnotationId` of the persistent last-selected comment box,
    /// returning `None` when the pinned Image Overview comment box is the active target.
    pub fn resolved_comment_target(&self, canvas: &CanvasState) -> Option<AnnotationId> {
        let id = self.last_selected_comment_box?;
        if canvas.attached_comment(id).is_some() {
            return Some(id);
        }
        let groups =
            AnnotationScene::build_consolidated_review_groups(&canvas.review_annotations());
        groups.iter().find(|group| group.contains_id(id)).map(|group| group.primary_item().id)
    }

    /// Consumes the Escape key when a comment card `TextEdit`, pinned Overview `TextEdit`, `Name:` `TextEdit`,
    /// or review margin drag gesture is active (`bvy-ui-005`).
    pub fn consume_escape(&mut self) -> bool {
        let mut consumed = false;
        self.pending_comment_focus_id = None;
        self.pending_overview_focus = false;
        if self.active_drag.is_some() {
            self.cancel_drag();
            consumed = true;
        }
        if self.active_editor_id.is_some() {
            self.active_editor_id = None;
            consumed = true;
        }
        if self.overview_editor_active {
            self.overview_editor_active = false;
            consumed = true;
        }
        if self.name_editor_active {
            self.name_editor_active = false;
            consumed = true;
        }
        consumed
    }

    /// Applies a `ReviewMarginAction` deterministically against `self` and `canvas`.
    pub fn apply_action(&mut self, action: ReviewMarginAction, canvas: &mut CanvasState) -> bool {
        if !action.is_supported(canvas) {
            return false;
        }
        match action {
            ReviewMarginAction::FlattenImage => canvas.flatten_pasted_images(),
            ReviewMarginAction::SelectCard(id) => {
                if canvas.is_comment_card(id) {
                    canvas.select_comment_target(id);
                    self.last_selected_comment_box = Some(id);
                    self.last_observed_selected_id = Some(id);
                    for member_id in canvas.comment_card_members(id) {
                        self.set_card_expanded(member_id, true);
                    }
                    true
                } else {
                    false
                }
            }
            ReviewMarginAction::ToggleSelectCard(id) => {
                if canvas.toggle_select_annotation(id) {
                    self.last_observed_selected_id = canvas.scene.selected_id;
                    if let Some(sel) =
                        canvas.scene.selected_id.filter(|s| canvas.is_comment_card(*s))
                    {
                        self.last_selected_comment_box = Some(sel);
                    }
                    for member_id in canvas.comment_card_members(id) {
                        self.set_card_expanded(member_id, true);
                    }
                    true
                } else {
                    false
                }
            }
            ReviewMarginAction::ShiftAddToGroup(id) => {
                if let Some(gid) = canvas.shift_add_annotation_to_group(id) {
                    self.last_observed_selected_id = canvas.scene.selected_id;
                    self.last_selected_comment_box = Some(gid);
                    for member_id in canvas.scene.group_members(gid) {
                        self.set_card_expanded(member_id, true);
                    }
                    true
                } else {
                    false
                }
            }
            ReviewMarginAction::GroupSelected => {
                if let Some(gid) = canvas.group_selected_annotations() {
                    self.last_selected_comment_box = Some(gid);
                    self.set_card_expanded(gid, true);
                    true
                } else {
                    false
                }
            }
            ReviewMarginAction::LinkSelectedToOverview => {
                if canvas.link_selection_to_overview() {
                    self.focus_overview_comment();
                    true
                } else {
                    false
                }
            }
            ReviewMarginAction::SelectOverviewReference(id) => {
                self.last_selected_comment_box = None;
                canvas.select_annotation(id, false)
            }
            ReviewMarginAction::RemoveOverviewReference(id) => canvas.unlink_overview_reference(id),
            ReviewMarginAction::GroupAnnotations(ids) => {
                if let Some(gid) = canvas.group_annotations(&ids) {
                    self.last_selected_comment_box = Some(gid);
                    self.set_card_expanded(gid, true);
                    true
                } else {
                    false
                }
            }
            ReviewMarginAction::MergeWithPrevious(id) => {
                if let Some(gid) = canvas.merge_annotation_with_previous(id) {
                    self.last_selected_comment_box = Some(gid);
                    self.set_card_expanded(gid, true);
                    true
                } else {
                    false
                }
            }
            ReviewMarginAction::UngroupCard(id) => canvas.ungroup_annotations(id),
            ReviewMarginAction::DragMergeCards { source_id, target_id } => {
                if let Some(gid) = canvas.merge_comment_cards(source_id, target_id) {
                    self.last_observed_selected_id = canvas.scene.selected_id;
                    self.last_selected_comment_box = Some(gid);
                    for member_id in canvas.scene.group_members(gid) {
                        self.set_card_expanded(member_id, true);
                    }
                    true
                } else {
                    false
                }
            }
            ReviewMarginAction::UngroupComponentPill(component_id)
            | ReviewMarginAction::RemoveComponentFromGroup(component_id) => {
                if canvas.ungroup_component(component_id) {
                    self.last_observed_selected_id = canvas.scene.selected_id;
                    if canvas.is_comment_card(component_id) {
                        self.last_selected_comment_box = Some(component_id);
                    }
                    self.set_card_expanded(component_id, true);
                    true
                } else {
                    false
                }
            }
            ReviewMarginAction::MoveComponentToCard { component_id, target_card_id } => {
                if let Some(gid) = canvas.move_component_to_group(component_id, target_card_id) {
                    self.last_observed_selected_id = canvas.scene.selected_id;
                    self.last_selected_comment_box = Some(gid);
                    for member_id in canvas.scene.group_members(gid) {
                        self.set_card_expanded(member_id, true);
                    }
                    true
                } else {
                    false
                }
            }
            ReviewMarginAction::ToggleExpand(id) => {
                if canvas.is_comment_card(id) {
                    let next_expanded = !self.is_card_expanded(id);
                    for member_id in canvas.comment_card_members(id) {
                        self.set_card_expanded(member_id, next_expanded);
                    }
                    true
                } else {
                    false
                }
            }
            ReviewMarginAction::SetExpanded { id, expanded } => {
                if canvas.is_comment_card(id) {
                    for member_id in canvas.comment_card_members(id) {
                        self.set_card_expanded(member_id, expanded);
                    }
                    true
                } else {
                    false
                }
            }
            ReviewMarginAction::UpdateComment { id, comment } => {
                canvas.update_annotation_comment(id, comment)
            }
            ReviewMarginAction::DeleteAnnotation(id) => {
                let deleted = if canvas.attached_comment(id).is_some() {
                    canvas.change_attached_comment(id, None)
                } else {
                    canvas.delete_annotation_by_id(id)
                };
                if deleted {
                    self.collapsed_cards.remove(&id);
                    self.layout.remove_card(id);
                    self.card_voice_memo_counts.remove(&id);
                    if self.hovered_card_id == Some(id) {
                        self.hovered_card_id = None;
                    }
                    if self.active_editor_id == Some(id) {
                        self.active_editor_id = None;
                    }
                    if self.last_selected_comment_box == Some(id) {
                        self.last_selected_comment_box =
                            canvas.scene.selected_id.filter(|sid| canvas.is_comment_card(*sid));
                    }
                    if self.last_observed_selected_id == Some(id) {
                        self.last_observed_selected_id = canvas.scene.selected_id;
                    }
                }
                deleted
            }
            ReviewMarginAction::HoverCard(hovered_id) => {
                let valid_hover = hovered_id.filter(|id| canvas.is_comment_card(*id));
                self.hovered_card_id = valid_hover;
                canvas.scene.hovered_id =
                    synchronize_bidirectional_hover(canvas.scene.hovered_id, self.hovered_card_id);
                true
            }
            ReviewMarginAction::ExpandAll => {
                self.expand_all(&canvas.review_annotations());
                true
            }
            ReviewMarginAction::CollapseAll => {
                self.collapse_all(&canvas.review_annotations());
                true
            }
            ReviewMarginAction::ToggleOverviewExpand => {
                self.last_selected_comment_box = None;
                canvas.scene.deselect_all();
                self.toggle_overview_expanded();
                true
            }
            ReviewMarginAction::SetOverviewExpanded(expanded) => {
                if expanded {
                    self.last_selected_comment_box = None;
                    canvas.scene.deselect_all();
                }
                self.set_overview_expanded(expanded);
                true
            }
            ReviewMarginAction::UpdateOverviewNotes(notes) => canvas.update_overview_notes(notes),
            ReviewMarginAction::ClearOverviewNotes => canvas.clear_overview_notes(),
            ReviewMarginAction::HoverOverview(hovered) => {
                self.overview_hovered = hovered;
                true
            }
            ReviewMarginAction::UpdateExportBaseName(raw_name) => {
                let sanitized = sanitize_filename_component(&raw_name);
                self.export_base_name = sanitized;
                true
            }
            ReviewMarginAction::SetDestinationDirectory(_)
            | ReviewMarginAction::ToggleClipMode
            | ReviewMarginAction::SetClipMode(_)
            | ReviewMarginAction::ToggleCompositeExport
            | ReviewMarginAction::SetCompositeExport(_)
            | ReviewMarginAction::CycleImageOptimization
            | ReviewMarginAction::SetImageOptimization(_)
            | ReviewMarginAction::ToggleOpenWindowAfterCapture
            | ReviewMarginAction::SetOpenWindowAfterCapture(_) => {
                self.pending_config_actions.push(action);
                true
            }
            ReviewMarginAction::BrowseDestinationFolder => {
                self.browse_folder_requested = true;
                true
            }
            ReviewMarginAction::TriggerQuickCopy => {
                self.quick_copy_requested = true;
                true
            }
            ReviewMarginAction::TriggerPromptCopy => {
                self.prompt_copy_requested = true;
                true
            }
            ReviewMarginAction::DeselectAll => {
                let had_selection = canvas.scene.selected_id.is_some()
                    || !canvas.scene.selected_ids.is_empty()
                    || canvas.active_callout_editor_id.is_some()
                    || self.active_editor_id.is_some();
                canvas.scene.selected_id = None;
                canvas.scene.selected_ids.clear();
                canvas.active_callout_editor_id = None;
                self.active_editor_id = None;
                self.last_observed_selected_id = None;
                had_selection
            }
        }
    }

    /// Applies any queued `ReviewMarginAction` config mutations directly onto the single-authority `SoulSnipConfig`.
    pub fn drain_pending_config_actions(&mut self, config: &mut SoulSnipConfig) -> bool {
        let mut changed = false;
        let drained: Vec<ReviewMarginAction> = self.pending_config_actions.drain(..).collect();
        for action in drained {
            if Self::apply_config_action_only(action, config) {
                changed = true;
            }
        }
        changed
    }

    fn apply_config_action_only(action: ReviewMarginAction, config: &mut SoulSnipConfig) -> bool {
        match action {
            ReviewMarginAction::SetDestinationDirectory(dir) => {
                config.set_destination_directory(dir, None);
                true
            }
            ReviewMarginAction::ToggleClipMode => {
                config.toggle_clip_mode();
                true
            }
            ReviewMarginAction::SetClipMode(mode) => {
                config.set_quick_clip_mode(mode);
                true
            }
            ReviewMarginAction::ToggleCompositeExport => {
                config.toggle_composite_export();
                true
            }
            ReviewMarginAction::SetCompositeExport(enabled) => {
                config.composite_export = enabled;
                true
            }
            ReviewMarginAction::CycleImageOptimization => {
                config.cycle_image_optimization();
                true
            }
            ReviewMarginAction::SetImageOptimization(preset) => {
                config.image_optimization = preset;
                true
            }
            ReviewMarginAction::ToggleOpenWindowAfterCapture => {
                config.toggle_open_window_after_capture();
                true
            }
            ReviewMarginAction::SetOpenWindowAfterCapture(enabled) => {
                config.open_window_after_capture = enabled;
                true
            }
            _ => false,
        }
    }

    /// Applies a `ReviewMarginAction` against `self`, `canvas`, and the single-authority `SoulSnipConfig`.
    pub fn apply_action_with_config(
        &mut self,
        action: ReviewMarginAction,
        canvas: &mut CanvasState,
        config: &mut SoulSnipConfig,
    ) -> bool {
        self.drain_pending_config_actions(config);
        match action {
            ReviewMarginAction::BrowseDestinationFolder => {
                self.browse_folder_requested = true;
                if let Some(override_dir) = self.pending_folder_selection_override.take() {
                    config.set_destination_directory(override_dir, None);
                    self.browse_folder_requested = false;
                }
                true
            }
            ReviewMarginAction::SetDestinationDirectory(_)
            | ReviewMarginAction::ToggleClipMode
            | ReviewMarginAction::SetClipMode(_)
            | ReviewMarginAction::ToggleCompositeExport
            | ReviewMarginAction::SetCompositeExport(_)
            | ReviewMarginAction::CycleImageOptimization
            | ReviewMarginAction::SetImageOptimization(_)
            | ReviewMarginAction::ToggleOpenWindowAfterCapture
            | ReviewMarginAction::SetOpenWindowAfterCapture(_) => {
                Self::apply_config_action_only(action, config)
            }
            other => self.apply_action(other, canvas),
        }
    }
}

/// and bidirectional hover synchronization.
pub fn render_review_margin_panel(
    ui: &mut Ui,
    palette: &SoulSnipPalette,
    canvas: &mut CanvasState,
    topbar: &mut TopBarState,
    margin: &mut ReviewMarginState,
) -> Option<Rect> {
    let mut default_config = SoulSnipConfig::default();
    render_review_margin_panel_with_config(ui, palette, canvas, topbar, margin, &mut default_config)
}

/// Renders the docked right-hand Word-style review margin panel reading and mutating
/// Quick Export settings directly on the canonical [`SoulSnipConfig`].
pub fn render_review_margin_panel_with_config(
    ui: &mut Ui,
    palette: &SoulSnipPalette,
    canvas: &mut CanvasState,
    topbar: &mut TopBarState,
    margin: &mut ReviewMarginState,
    config: &mut SoulSnipConfig,
) -> Option<Rect> {
    render_review_margin_panel_impl(ui, palette, canvas, topbar, margin, config, None, None)
}

/// recording/playback controls and expandable comment cards.
pub fn render_review_margin_panel_with_voice_memos(
    ui: &mut Ui,
    palette: &SoulSnipPalette,
    canvas: &mut CanvasState,
    topbar: &mut TopBarState,
    margin: &mut ReviewMarginState,
    voice_memo: &mut VoiceMemoState,
) -> Option<Rect> {
    let mut default_config = SoulSnipConfig::default();
    render_review_margin_panel_with_voice_memos_and_config(
        ui,
        palette,
        canvas,
        topbar,
        margin,
        voice_memo,
        &mut default_config,
    )
}

/// Renders the docked right-hand Word-style review margin panel with integrated microphone voice memo
/// recording/playback controls, expandable comment cards, and single-authority Quick Export config state.
pub fn render_review_margin_panel_with_voice_memos_and_config(
    ui: &mut Ui,
    palette: &SoulSnipPalette,
    canvas: &mut CanvasState,
    topbar: &mut TopBarState,
    margin: &mut ReviewMarginState,
    voice_memo: &mut VoiceMemoState,
    config: &mut SoulSnipConfig,
) -> Option<Rect> {
    render_review_margin_panel_with_voice_memos_and_config_status(
        ui, palette, canvas, topbar, margin, voice_memo, config, None,
    )
}

/// Application renderer with ephemeral microphone preference persistence feedback.
#[allow(clippy::too_many_arguments)] // Preserve the existing application entry point.
pub(crate) fn render_review_margin_panel_with_voice_memos_and_config_status(
    ui: &mut Ui,
    palette: &SoulSnipPalette,
    canvas: &mut CanvasState,
    topbar: &mut TopBarState,
    margin: &mut ReviewMarginState,
    voice_memo: &mut VoiceMemoState,
    config: &mut SoulSnipConfig,
    microphone_config_save_error: Option<&str>,
) -> Option<Rect> {
    render_review_margin_panel_impl(
        ui,
        palette,
        canvas,
        topbar,
        margin,
        config,
        Some(voice_memo),
        microphone_config_save_error,
    )
}

#[cfg(test)]
#[path = "review_margin_tests.rs"]
mod tests;
