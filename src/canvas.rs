//! Interactive 2D annotation canvas, scene model, undo-backed editing, and persistence bridges.

#[path = "canvas_badges.rs"]
mod badges;
#[path = "canvas_comment_attachments.rs"]
mod comment_attachments;
#[path = "canvas_comment_cards.rs"]
mod comment_cards;
mod geometry;
mod interaction;
mod merge;
mod overview;
mod raster;
mod render;
mod resize;
mod viewport;

use overview::ReferencePlacement;

pub use comment_attachments::{AttachedComment, FlattenedImageTarget};
pub use geometry::{
    annotation_handle_screen_rect, annotation_screen_bounds, compute_arrow_geometry,
    compute_callout_leader_geometry, compute_canvas_context_menu_layout,
    compute_canvas_context_menu_rect, compute_status_stamp_glyph_geometry,
    compute_text_callout_wrapped_rect, effective_stroke_width, hit_test_annotation,
    hit_test_ellipse_region, point_to_segment_distance, wrap_callout_text_lines,
};
pub use render::{paint_annotation_item, render_annotation_item, render_canvas_workspace};
pub use resize::*;
pub use viewport::CanvasViewport;

#[cfg(test)]
use egui::Shape;
use egui::{
    Color32, ColorImage, CornerRadius, CursorIcon, Pos2, Rect, Stroke, TextureHandle,
    TextureOptions, Vec2, vec2,
};

use crate::audio::{
    DEFAULT_VOICE_CHANNELS, DEFAULT_VOICE_SAMPLE_RATE, VoiceMemoClip, VoiceMemoError, VoiceMemoId,
};
pub use crate::history::PastedImageLayer;
use crate::history::{CanvasBounds, CanvasCommand, CanvasGeometrySnapshot, UndoHistoryStack};
use crate::theme::SoulSnipPalette;
#[cfg(test)]
use crate::topbar::TopBarState;
use crate::topbar::{
    CanvasTool, DropdownRowLayout, MenuEntrySpec, TopBarCommand, layer_z_order_menu_entries,
};

/// Minimum allowed canvas zoom factor (25%).
pub const MIN_CANVAS_ZOOM: f32 = 0.25;

/// Maximum allowed canvas zoom factor (400%).
pub const MAX_CANVAS_ZOOM: f32 = 4.00;

/// Multiplicative canvas zoom ratio per standard mouse wheel notch (`1.15` = +15% per notch).
pub const WHEEL_ZOOM_NOTCH_RATIO: f32 = 1.15;

/// Standard `egui` smooth-scroll delta in points accumulated across one physical mouse wheel notch (`40.0`).
pub const DEFAULT_WHEEL_NOTCH_DELTA: f32 = 40.0;

/// Minimum absolute scroll delta threshold in points required to trigger a wheel zoom update (`1e-4`).
pub const WHEEL_ZOOM_DELTA_EPSILON: f32 = 1e-4;

/// Minimum pointer drag distance in document pixels required to commit a new shape.
pub const MIN_SHAPE_DRAG_DISTANCE: f32 = 4.0;

/// Default blank sketchpad canvas width in pixels (`1920`).
pub const DEFAULT_SKETCHPAD_WIDTH: u32 = 1920;

/// Default blank sketchpad canvas height in pixels (`1080`).
pub const DEFAULT_SKETCHPAD_HEIGHT: u32 = 1080;

/// Default blank sketchpad canvas logical size (`1920x1080`).
pub const DEFAULT_SKETCHPAD_SIZE: Vec2 = vec2(1920.0, 1080.0);

/// Default clean studio background color for a blank sketchpad.
pub const DEFAULT_SKETCHPAD_BG_COLOR: Color32 = Color32::from_rgb(24, 28, 36);

/// Default document title for a blank sketchpad.
pub const DEFAULT_SKETCHPAD_DOCUMENT_NAME: &str = "Blank Sketchpad.png";

/// Default document title for an untitled screen capture.
pub const DEFAULT_CAPTURE_DOCUMENT_NAME: &str = "Untitled Capture.png";

/// Default unscaled document radius in pixels for a Point of Interest (`[P1]`) target reticle.
pub const DEFAULT_POI_RADIUS: f32 = 12.0;

/// Default unscaled document radius in pixels for a Step Sequence (`[S1]`, `[S2]`...) badge.
pub const DEFAULT_STEP_BADGE_RADIUS: f32 = 14.0;

/// Default unscaled document radius in pixels for a Status Stamp (`[B1]`, `Checkmark`/`Warning`/`Cross`) badge.
pub const DEFAULT_STATUS_STAMP_RADIUS: f32 = 15.0;

/// Default screen-space hit-testing slop in points for same-tool click-to-select.
pub const DEFAULT_SAME_TOOL_HIT_SLOP: f32 = 5.0;

/// Minimum unscaled document dimensions (`width`, `height`) for an on-canvas Text Callout (`[T1]`) box.
pub const DEFAULT_TEXT_CALLOUT_MIN_SIZE: Vec2 = vec2(140.0, 44.0);

/// Maximum automatic wrap width in document pixels for an on-canvas Text Callout (`[T1]`) box.
pub const DEFAULT_TEXT_CALLOUT_MAX_WIDTH: f32 = 320.0;

/// Inner document-space padding `(horizontal, vertical)` inside a Text Callout box.
pub const DEFAULT_TEXT_CALLOUT_PADDING: Vec2 = vec2(10.0, 8.0);

/// Default unscaled font size in document pixels for on-canvas Text Callouts.
pub const DEFAULT_TEXT_CALLOUT_FONT_SIZE: f32 = 13.0;

/// Default pixelate mosaic block size in document pixels for non-destructive redaction masks.
pub const DEFAULT_REDACTION_BLOCK_SIZE: u32 = 10;

/// Minimum allowed pixelate mosaic block size in document pixels.
pub const MIN_REDACTION_BLOCK_SIZE: u32 = 4;

/// Maximum allowed pixelate mosaic block size in document pixels.
pub const MAX_REDACTION_BLOCK_SIZE: u32 = 32;

/// Screen-space half-width in points for the 8 interactive resize handles around a selected redaction mask.
pub const REDACTION_HANDLE_HALF_SIZE: f32 = 5.0;

/// Minimum allowed pixel span (`width` or `height`) for canvas crop and cut-out splice operations.
pub const MIN_CROP_SPAN_PX: usize = 1;

/// Screen-space dash segment length in points for the live cut-out hover guide and splice boundary.
pub const CUTOUT_DASH_LENGTH_PX: f32 = 6.0;

/// Screen-space gap length in points between dashes on the live cut-out hover guide.
pub const CUTOUT_GAP_LENGTH_PX: f32 = 4.0;

/// Orientation for Snagit-style straight-cut band splicing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum CutoutOrientation {
    /// Slices out a vertical band `[start_px..end_px]` along X across the full canvas height
    /// and stitches the remaining left and right sections horizontally together.
    #[default]
    Vertical,
    /// Slices out a horizontal band `[start_px..end_px]` along Y across the full canvas width
    /// and stitches the remaining top and bottom sections vertically together.
    Horizontal,
}

/// Sub-tool mode for the Crop & Cut-Out splice workflow.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum CropSubTool {
    #[default]
    RectangularCrop,
    CutVertical,
    CutHorizontal,
}

/// Resolved integer pixel bounds and span for a vertical or horizontal cut-out band.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CutoutBandSpec {
    pub orientation: CutoutOrientation,
    pub start_px: usize,
    pub end_px: usize,
    pub cut_span: usize,
    pub remaining_extent: usize,
}

/// A single screen-space dash segment `[start, end]` used to render live dashed hover guides.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DashedGuideSegment {
    pub start: Pos2,
    pub end: Pos2,
}

/// Non-destructive masking style for a redaction box.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum RedactionMode {
    #[default]
    Pixelate,
    Blackout,
}

impl RedactionMode {
    /// Canonical lowercase identifier for Smart PNG serialization.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pixelate => "pixelate",
            Self::Blackout => "blackout",
        }
    }

    /// Parses a `RedactionMode` from a serialized identifier string (defaulting to `Pixelate`).
    pub fn from_str_name(s: &str) -> Self {
        if s.trim().eq_ignore_ascii_case("blackout") { Self::Blackout } else { Self::Pixelate }
    }

    /// Human-readable display label.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Pixelate => "Pixelate",
            Self::Blackout => "Blackout",
        }
    }

    /// Toggles between `Pixelate` and `Blackout`.
    pub fn toggle(&self) -> Self {
        match self {
            Self::Pixelate => Self::Blackout,
            Self::Blackout => Self::Pixelate,
        }
    }
}

/// Interactive 8-point resize handles (4 corners + 4 edge midpoints) on a redaction mask.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RedactionResizeHandle {
    TopLeft,
    Top,
    TopRight,
    Right,
    BottomRight,
    Bottom,
    BottomLeft,
    Left,
}

/// A single non-destructively sampled mosaic block cell in document coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RedactionMosaicCell {
    pub doc_rect: Rect,
    pub color: Color32,
}

/// High-contrast semantic status stamp badge variants.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum StatusStampKind {
    #[default]
    Checkmark,
    Warning,
    Cross,
}

impl StatusStampKind {
    /// Canonical lowercase identifier for Smart PNG serialization.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Checkmark => "checkmark",
            Self::Warning => "warning",
            Self::Cross => "cross",
        }
    }

    /// Parses a `StatusStampKind` from a serialized identifier string (defaulting to `Checkmark`).
    pub fn from_str_name(s: &str) -> Self {
        let trimmed = s.trim();
        if trimmed.eq_ignore_ascii_case("warning") || trimmed.eq_ignore_ascii_case("warn") {
            Self::Warning
        } else if trimmed.eq_ignore_ascii_case("cross")
            || trimmed.eq_ignore_ascii_case("error")
            || trimmed.eq_ignore_ascii_case("err")
            || trimmed.eq_ignore_ascii_case("x")
        {
            Self::Cross
        } else {
            Self::Checkmark
        }
    }

    /// Human-readable display label (`Checkmark`, `Warning`, `Cross`).
    pub fn label(&self) -> &'static str {
        match self {
            Self::Checkmark => "Checkmark",
            Self::Warning => "Warning",
            Self::Cross => "Cross",
        }
    }

    /// Compact uppercase status badge code (`OK`, `WARN`, `ERR`).
    pub fn short_tag(&self) -> &'static str {
        match self {
            Self::Checkmark => "OK",
            Self::Warning => "WARN",
            Self::Cross => "ERR",
        }
    }

    /// High-contrast semantic badge fill color for this status stamp.
    pub fn default_color(&self) -> Color32 {
        match self {
            Self::Checkmark => Color32::from_rgb(46, 204, 113),
            Self::Warning => Color32::from_rgb(245, 166, 35),
            Self::Cross => Color32::from_rgb(255, 92, 87),
        }
    }

    /// Cycles to the next `StatusStampKind` (`Checkmark -> Warning -> Cross -> Checkmark`).
    pub fn cycle_next(&self) -> Self {
        match self {
            Self::Checkmark => Self::Warning,
            Self::Warning => Self::Cross,
            Self::Cross => Self::Checkmark,
        }
    }
}

/// Screen-space vector glyph stroke segments and contrast colors for a Status Stamp badge.
#[derive(Clone, Debug, PartialEq)]
pub struct StatusStampGlyphGeometry {
    pub kind: StatusStampKind,
    pub center: Pos2,
    pub radius: f32,
    pub badge_fill: Color32,
    pub glyph_color: Color32,
    pub glyph_stroke_width: f32,
    pub segments: Vec<(Pos2, Pos2)>,
    pub dot_center: Option<Pos2>,
    pub dot_radius: f32,
}

/// Unique monotonic identifier for a vector annotation item on the canvas.
pub type AnnotationId = u64;

/// Geometric primitive variants for procedural canvas annotations.
#[derive(Clone, Debug, PartialEq)]
pub enum AnnotationKind {
    Rectangle { rect: Rect },
    Ellipse { rect: Rect },
    Line { start: Pos2, end: Pos2 },
    Arrow { start: Pos2, end: Pos2 },
    PointOfInterest { position: Pos2, poi_number: u32 },
    StepSequence { position: Pos2, step_number: u32 },
    StatusStamp { position: Pos2, stamp_kind: StatusStampKind, stamp_number: u32 },
    TextCallout { rect: Rect, leader_target: Option<Pos2>, callout_number: u32 },
    Redaction { rect: Rect, mode: RedactionMode, block_size: u32, redact_number: u32 },
}

/// Returns `true` exclusively for Note shapes (`Rectangle` and `Ellipse`) that automatically
/// create a `ReviewMargin` comment box on creation.
///
/// `TextCallout`, `PointOfInterest`, `Line`, `Arrow`, `StepSequence`, `StatusStamp`, and `Redaction`
/// never auto-create comment boxes on standalone creation.
pub fn auto_creates_comment_box(kind: &AnnotationKind) -> bool {
    matches!(kind, AnnotationKind::Rectangle { .. } | AnnotationKind::Ellipse { .. })
}

/// Formats the canonical bracketed marker tag for an `AnnotationItem`
/// (`[#1]` for Rectangle/Ellipse/Line/Arrow, `[P1]` for Point of Interest, `[S1]` for Step Sequence,
/// `[B1]` for Status Stamp, `[T1]` for Text Callout, `[R1]` for Redaction).
pub fn format_annotation_marker_tag(item: &AnnotationItem) -> String {
    match &item.kind {
        AnnotationKind::Rectangle { .. }
        | AnnotationKind::Ellipse { .. }
        | AnnotationKind::Line { .. }
        | AnnotationKind::Arrow { .. } => {
            format!("[#{}]", item.badge_number.max(1))
        }
        AnnotationKind::PointOfInterest { poi_number, .. } => {
            format!("[P{}]", (*poi_number).max(1))
        }
        AnnotationKind::StepSequence { step_number, .. } => {
            format!("[S{}]", (*step_number).max(1))
        }
        AnnotationKind::StatusStamp { stamp_number, .. } => {
            format!("[B{}]", (*stamp_number).max(1))
        }
        AnnotationKind::TextCallout { callout_number, .. } => {
            format!("[T{}]", (*callout_number).max(1))
        }
        AnnotationKind::Redaction { redact_number, .. } => {
            format!("[R{}]", (*redact_number).max(1))
        }
    }
}

/// A single vector annotation layer on the 2D image canvas.
#[derive(Clone, Debug, PartialEq)]
pub struct AnnotationItem {
    pub id: AnnotationId,
    pub badge_number: u32,
    pub kind: AnnotationKind,
    pub stroke_width: f32,
    pub scale: f32,
    pub color: Color32,
    pub comment: String,
    pub group_id: Option<AnnotationId>,
    pub has_comment_box: bool,
    pub linked_to_overview: bool,
}

impl AnnotationItem {
    /// Canonical card-membership predicate, owned by the annotation state.
    pub fn is_review_margin_annotation(&self) -> bool {
        self.has_comment_box && !self.linked_to_overview && self.can_link_to_overview()
    }

    /// Returns the bracketed marker tag for this annotation (`[#1]`, `[P1]`, `[S1]`, `[B1]`, `[T1]`, or `[R1]`).
    pub fn marker_tag(&self) -> String {
        format_annotation_marker_tag(self)
    }

    /// Returns the effective group identifier for this annotation (`self.group_id.unwrap_or(self.id)`).
    pub fn effective_group_id(&self) -> AnnotationId {
        self.group_id.unwrap_or(self.id)
    }

    /// Returns `true` when this annotation is linked into a shared comment group.
    pub fn is_grouped(&self) -> bool {
        self.group_id.is_some()
    }

    /// Translates the annotation geometry in document coordinate space by `delta_doc`.
    pub fn translate_in_document(&mut self, delta_doc: Vec2) {
        match &mut self.kind {
            AnnotationKind::Rectangle { rect }
            | AnnotationKind::Ellipse { rect }
            | AnnotationKind::Redaction { rect, .. } => {
                *rect = rect.translate(delta_doc);
            }
            AnnotationKind::Line { start, end } | AnnotationKind::Arrow { start, end } => {
                *start += delta_doc;
                *end += delta_doc;
            }
            AnnotationKind::PointOfInterest { position, .. }
            | AnnotationKind::StepSequence { position, .. }
            | AnnotationKind::StatusStamp { position, .. } => {
                *position += delta_doc;
            }
            AnnotationKind::TextCallout { rect, leader_target, .. } => {
                *rect = rect.translate(delta_doc);
                if let Some(target) = leader_target {
                    *target += delta_doc;
                }
            }
        }
    }
}

/// Screen-space procedural arrow geometry with proportional shaft and wing coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ArrowScreenGeometry {
    pub start: Pos2,
    pub end: Pos2,
    pub shaft_end: Pos2,
    pub tip: Pos2,
    pub left_wing: Pos2,
    pub right_wing: Pos2,
    pub head_length: f32,
    pub head_half_width: f32,
}

/// Screen-space geometry for a Text Callout pointer leader triangle linking the callout border to `tip`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CalloutLeaderScreenGeometry {
    pub anchor_on_box: Pos2,
    pub base_left: Pos2,
    pub base_right: Pos2,
    pub tip: Pos2,
}

/// Identifies which mouse button initiated and owns the currently active canvas drag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CanvasDragButton {
    Primary,
    Middle,
}

/// Frame-level pointer button and modifier state for deterministic canvas drag lifecycle routing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CanvasPointerFrameInput {
    pub pointer_pos: Option<Pos2>,
    pub primary_pressed: bool,
    pub primary_down: bool,
    pub primary_released: bool,
    pub middle_pressed: bool,
    pub middle_down: bool,
    pub middle_released: bool,
    pub shift_down: bool,
    pub blocked_by_overlay: bool,
}

/// Minimum width in logical pixels for the right-click canvas component context menu.
pub const DEFAULT_CONTEXT_MENU_MIN_WIDTH_PX: f32 = 224.0;

/// Row height in logical pixels for each entry in the right-click canvas component context menu.
pub const DEFAULT_CONTEXT_MENU_ROW_HEIGHT_PX: f32 = 25.0;

/// Identifies the canvas component (vector annotation or movable pasted image layer) targeted by a right-click context menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CanvasContextMenuTarget {
    Annotation(AnnotationId),
    PastedImageLayer(AnnotationId),
}

impl CanvasContextMenuTarget {
    /// Returns the underlying `AnnotationId` of the targeted annotation or movable pasted image layer.
    pub fn id(self) -> AnnotationId {
        match self {
            Self::Annotation(id) | Self::PastedImageLayer(id) => id,
        }
    }
}

/// Active right-click canvas component context menu state.
#[derive(Clone, Debug, PartialEq)]
pub struct CanvasContextMenuState {
    pub target: CanvasContextMenuTarget,
    pub anchor_screen_pos: Pos2,
    pub popup_rect: Rect,
    pub rows: Vec<DropdownRowLayout>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CanvasDragMode {
    Panning {
        last_screen_pos: Pos2,
    },
    CreatingRectangle {
        start_doc: Pos2,
        current_doc: Pos2,
    },
    CreatingEllipse {
        start_doc: Pos2,
        current_doc: Pos2,
    },
    CreatingLine {
        start_doc: Pos2,
        current_doc: Pos2,
    },
    CreatingArrow {
        start_doc: Pos2,
        current_doc: Pos2,
    },
    PlacingPointOfInterest {
        doc_pos: Pos2,
    },
    PlacingStepSequence {
        doc_pos: Pos2,
    },
    CreatingTextCallout {
        start_doc: Pos2,
        current_doc: Pos2,
    },
    CreatingRedaction {
        start_doc: Pos2,
        current_doc: Pos2,
        mode: RedactionMode,
    },
    ResizingRedaction {
        id: AnnotationId,
        handle: RedactionResizeHandle,
        initial_rect: Rect,
        current_rect: Rect,
    },
    ResizingSegment {
        id: AnnotationId,
        handle: RedactionResizeHandle,
        endpoint_target: Option<bool>,
        initial_start: Pos2,
        initial_end: Pos2,
        current_start: Pos2,
        current_end: Pos2,
    },
    ScalingAnnotation {
        id: AnnotationId,
        handle: RedactionResizeHandle,
        anchor_doc: Pos2,
        initial_distance_doc: f32,
        initial_scale: f32,
        current_scale: f32,
    },
    ResizingPastedImageLayer {
        id: AnnotationId,
        handle: RedactionResizeHandle,
        initial_rect: Rect,
        current_rect: Rect,
    },
    CroppingCanvas {
        start_doc: Pos2,
        current_doc: Pos2,
    },
    SplicingCutout {
        orientation: CutoutOrientation,
        start_coord_doc: f32,
        current_coord_doc: f32,
    },
    MovingAnnotation {
        id: AnnotationId,
        start_doc_pos: Pos2,
        last_doc_pos: Pos2,
    },
    MovingPastedImageLayer {
        id: AnnotationId,
        start_doc_pos: Pos2,
        last_doc_pos: Pos2,
    },
    SelectingRegion {
        start_doc: Pos2,
        current_doc: Pos2,
    },
}

/// Formats the compact bracketed badge pill label (`[#1]`, `[#2]`, `[P1]`, `[S1]`, `[T1]`, `[B1]`)
/// for a single canvas component chip.
pub fn format_component_chip_label(item: &AnnotationItem) -> String {
    item.marker_tag()
}

/// Consolidated group of one or more non-Redaction review annotations that share a single
/// comment card in the review margin.
#[derive(Clone, Debug, PartialEq)]
pub struct ConsolidatedReviewCardGroup {
    pub primary_id: AnnotationId,
    pub group_id: Option<AnnotationId>,
    pub group_number: Option<u32>,
    pub header_badge_label: String,
    pub members: Vec<AnnotationItem>,
    pub combined_title: String,
    pub comment: String,
}

impl ConsolidatedReviewCardGroup {
    pub fn is_grouped(&self) -> bool {
        self.group_id.is_some() && self.members.len() > 1
    }

    pub fn primary_item(&self) -> &AnnotationItem {
        &self.members[0]
    }

    pub fn contains_id(&self, id: AnnotationId) -> bool {
        self.members.iter().any(|m| m.id == id)
    }
}

/// Single annotation scene authority owning vector annotation storage, primary and multi-selection
/// invariants, hover state, sequence badge numbering/reindexing, and review card group consolidation.
#[derive(Clone, Debug, PartialEq)]
pub struct AnnotationScene {
    attached_comments: Vec<AttachedComment>,
    pub(crate) flattened_image_targets: Vec<FlattenedImageTarget>,
    pub annotations: Vec<AnnotationItem>,
    pub selected_id: Option<AnnotationId>,
    pub selected_ids: std::collections::BTreeSet<AnnotationId>,
    pub pending_shift_group_target_id: Option<AnnotationId>,
    pub hovered_id: Option<AnnotationId>,
    pub next_annotation_id: AnnotationId,
}

impl Default for AnnotationScene {
    fn default() -> Self {
        Self::new()
    }
}

impl AnnotationScene {
    /// Creates an empty `AnnotationScene` with `next_annotation_id = 1`.
    pub fn new() -> Self {
        Self {
            attached_comments: Vec::new(),
            flattened_image_targets: Vec::new(),
            annotations: Vec::new(),
            selected_id: None,
            selected_ids: std::collections::BTreeSet::new(),
            pending_shift_group_target_id: None,
            hovered_id: None,
            next_annotation_id: 1,
        }
    }

    /// Resets all annotations, selection/hover state, and resets `next_annotation_id` to `1`.
    pub fn clear(&mut self) {
        self.annotations.clear();
        self.attached_comments.clear();
        self.flattened_image_targets.clear();
        self.selected_id = None;
        self.selected_ids.clear();
        self.pending_shift_group_target_id = None;
        self.hovered_id = None;
        self.next_annotation_id = 1;
    }

    /// Allocates the next monotonic `AnnotationId` and advances `next_annotation_id`.
    pub fn allocate_id(&mut self) -> AnnotationId {
        let id = self.next_annotation_id;
        self.next_annotation_id = self.next_annotation_id.saturating_add(1);
        id
    }

    /// Ensures `next_annotation_id` is strictly greater than `id`.
    pub fn advance_id_past(&mut self, id: AnnotationId) {
        self.next_annotation_id = self.next_annotation_id.max(id.saturating_add(1));
    }

    /// Returns the next chronological 1-based Point of Interest index (`[P1]`, `[P2]`...).
    pub fn next_poi_number(&self) -> u32 {
        let count = self
            .annotations
            .iter()
            .filter(|a| matches!(a.kind, AnnotationKind::PointOfInterest { .. }))
            .count() as u32;
        count.saturating_add(1)
    }

    /// Returns the next chronological 1-based Step Sequence badge number (`[S1]`, `[S2]`...).
    pub fn next_step_sequence_number(&self) -> u32 {
        let count = self
            .annotations
            .iter()
            .filter(|a| matches!(a.kind, AnnotationKind::StepSequence { .. }))
            .count() as u32;
        count.saturating_add(1)
    }

    /// Returns the next chronological 1-based Status Stamp badge number (`[B1]`, `[B2]`...).
    pub fn next_status_stamp_number(&self) -> u32 {
        let count = self
            .annotations
            .iter()
            .filter(|a| matches!(a.kind, AnnotationKind::StatusStamp { .. }))
            .count() as u32;
        count.saturating_add(1)
    }

    /// Returns the next chronological 1-based Text Callout badge number (`[T1]`, `[T2]`...).
    pub fn next_text_callout_number(&self) -> u32 {
        let count = self
            .annotations
            .iter()
            .filter(|a| matches!(a.kind, AnnotationKind::TextCallout { .. }))
            .count() as u32;
        count.saturating_add(1)
    }

    /// Returns the next chronological 1-based Redaction badge number (`[R1]`, `[R2]`...).
    pub fn next_redaction_number(&self) -> u32 {
        let count = self
            .annotations
            .iter()
            .filter(|a| matches!(a.kind, AnnotationKind::Redaction { .. }))
            .count() as u32;
        count.saturating_add(1)
    }

    /// Clears primary and multi-selection state (`selected_id = None`, `selected_ids.clear()`).
    pub fn deselect_all(&mut self) {
        self.selected_id = None;
        self.selected_ids.clear();
    }

    /// Sets `selected_id = id` and atomically synchronizes `selected_ids` with the group members of `id`.
    pub fn set_primary_selection(&mut self, id: Option<AnnotationId>) {
        self.selected_id = id;
        self.reconcile_selection();
    }

    /// Reconciles `selected_id` and `selected_ids` against `self.annotations` and group membership.
    pub fn reconcile_selection(&mut self) {
        let valid_ids: std::collections::BTreeSet<AnnotationId> =
            self.annotations.iter().map(|a| a.id).collect();
        self.selected_ids.retain(|id| valid_ids.contains(id));
        if let Some(primary) = self.selected_id {
            if valid_ids.contains(&primary) {
                self.selected_ids = self.group_members(primary).into_iter().collect();
            } else {
                self.selected_id = self.selected_ids.iter().copied().next_back();
            }
        } else {
            self.selected_ids.clear();
        }
    }

    /// Resolves the canonical `AnnotationId` of the newly created or currently selected comment-box
    /// annotation or annotation group, or `None` if no comment-box annotation is selected.
    pub fn active_group_target_id(&self) -> Option<AnnotationId> {
        if let Some(primary) = self.selected_id
            && let Some(item) =
                self.annotations.iter().find(|a| a.id == primary && a.is_review_margin_annotation())
        {
            return Some(item.group_id.unwrap_or(item.id));
        }
        for &sel_id in &self.selected_ids {
            if let Some(item) =
                self.annotations.iter().find(|a| a.id == sel_id && a.is_review_margin_annotation())
            {
                return Some(item.group_id.unwrap_or(item.id));
            }
        }
        None
    }

    /// Arms `self.pending_shift_group_target_id` from the currently selected review-eligible annotation
    /// or group so the next review component created on the canvas joins that group.
    pub fn begin_shift_add_to_active_group(&mut self) -> Option<AnnotationId> {
        let target = self.active_group_target_id();
        self.pending_shift_group_target_id = target;
        target
    }

    /// Returns `true` if `id` is currently selected directly, via multi-selection (`selected_ids`),
    /// or as a member of the same shared comment group as a selected annotation.
    pub fn is_annotation_selected(&self, id: AnnotationId) -> bool {
        let multi_select_active =
            self.selected_id.is_some_and(|primary| self.selected_ids.contains(&primary));
        if self.selected_id == Some(id) || (multi_select_active && self.selected_ids.contains(&id))
        {
            return true;
        }
        let Some(target) = self.annotations.iter().find(|a| a.id == id) else {
            return false;
        };
        let Some(gid) = target.group_id else {
            return false;
        };
        self.annotations.iter().any(|a| {
            a.group_id == Some(gid)
                && (self.selected_id == Some(a.id)
                    || (multi_select_active && self.selected_ids.contains(&a.id)))
        })
    }

    /// Returns `true` if `id` is hovered directly or belongs to the same shared comment group as `effective_hover_id`.
    pub fn is_annotation_in_hovered_group(
        &self,
        id: AnnotationId,
        effective_hover_id: Option<AnnotationId>,
    ) -> bool {
        let id = self.comment_component_id(id);
        let effective_hover_id = effective_hover_id.map(|hover| self.comment_component_id(hover));
        let Some(hid) = effective_hover_id else {
            return false;
        };
        if hid == id {
            return true;
        }
        let Some(hovered_item) = self.annotations.iter().find(|a| a.id == hid) else {
            return false;
        };
        let Some(gid) = hovered_item.group_id else {
            return false;
        };
        self.annotations.iter().any(|a| a.id == id && a.group_id == Some(gid))
    }

    /// Returns `true` if `id` is hovered directly or via its shared comment group.
    pub fn is_annotation_hovered(&self, id: AnnotationId) -> bool {
        self.is_annotation_in_hovered_group(id, self.hovered_id)
    }

    /// Returns all member `AnnotationId`s in canvas order that share the group of `id_or_group_id`.
    pub fn group_members(&self, id_or_group_id: AnnotationId) -> Vec<AnnotationId> {
        let target_gid = self
            .annotations
            .iter()
            .find(|a| a.id == id_or_group_id)
            .and_then(|a| a.group_id)
            .unwrap_or(id_or_group_id);
        let grouped: Vec<AnnotationId> = self
            .annotations
            .iter()
            .filter(|a| a.group_id == Some(target_gid))
            .map(|a| a.id)
            .collect();
        if !grouped.is_empty() {
            grouped
        } else if self.annotations.iter().any(|a| a.id == id_or_group_id) {
            vec![id_or_group_id]
        } else {
            Vec::new()
        }
    }

    /// Returns `true` when `id_a` and `id_b` refer to the same annotation or belong to the same
    /// consolidated comment card group.
    pub fn are_in_same_group(&self, id_a: AnnotationId, id_b: AnnotationId) -> bool {
        if id_a == id_b {
            return self
                .annotations
                .iter()
                .any(|a| a.id == id_a && !matches!(a.kind, AnnotationKind::Redaction { .. }));
        }
        let Some(item_a) = self
            .annotations
            .iter()
            .find(|a| a.id == id_a && !matches!(a.kind, AnnotationKind::Redaction { .. }))
        else {
            return false;
        };
        let Some(item_b) = self
            .annotations
            .iter()
            .find(|a| a.id == id_b && !matches!(a.kind, AnnotationKind::Redaction { .. }))
        else {
            return false;
        };
        item_a.group_id.is_some() && item_a.group_id == item_b.group_id
    }

    /// Returns the human-readable badge pill label (`#1`, `#2`, `[P1]`, `[S1]`, `[T1]`, etc.)
    /// displayed on a review comment card or component pill.
    pub fn annotation_badge_label(&self, id: AnnotationId) -> String {
        let Some(item) = self.annotations.iter().find(|a| a.id == id) else {
            return format!("#{id}");
        };
        match item.kind {
            AnnotationKind::Rectangle { .. } | AnnotationKind::Arrow { .. } => {
                format!("#{}", item.badge_number)
            }
            _ => item.marker_tag(),
        }
    }

    /// Consolidates comment-box annotations (`a.has_comment_box`) by `group_id` so that grouped components share a single
    /// comment card while ungrouped comment-box components each render their own card.
    pub fn build_consolidated_review_groups(
        annotations: &[AnnotationItem],
    ) -> Vec<ConsolidatedReviewCardGroup> {
        let review_items: Vec<&AnnotationItem> =
            annotations.iter().filter(|a| a.is_review_margin_annotation()).collect();
        let mut visited_groups: std::collections::BTreeSet<AnnotationId> =
            std::collections::BTreeSet::new();
        let mut groups: Vec<ConsolidatedReviewCardGroup> = Vec::new();
        let mut next_group_number: u32 = 1;

        for item in &review_items {
            if let Some(gid) = item.group_id {
                if !visited_groups.insert(gid) {
                    continue;
                }
                let members: Vec<AnnotationItem> = review_items
                    .iter()
                    .filter(|a| a.group_id == Some(gid))
                    .map(|a| (*a).clone())
                    .collect();
                if members.is_empty() {
                    continue;
                }
                let primary_id = members[0].id;
                let (group_number, header_badge_label, combined_title) = if members.len() > 1 {
                    let gnum = next_group_number;
                    next_group_number = next_group_number.saturating_add(1);
                    (Some(gnum), format!("[Group {gnum}]"), String::new())
                } else {
                    (None, format_component_chip_label(&members[0]), String::new())
                };
                let comment = members
                    .iter()
                    .find(|m| !m.comment.trim().is_empty())
                    .map(|m| m.comment.clone())
                    .unwrap_or_else(|| members[0].comment.clone());
                groups.push(ConsolidatedReviewCardGroup {
                    primary_id,
                    group_id: Some(gid),
                    group_number,
                    header_badge_label,
                    members,
                    combined_title,
                    comment,
                });
            } else {
                groups.push(ConsolidatedReviewCardGroup {
                    primary_id: item.id,
                    group_id: None,
                    group_number: None,
                    header_badge_label: format_component_chip_label(item),
                    members: vec![(*item).clone()],
                    combined_title: String::new(),
                    comment: item.comment.clone(),
                });
            }
        }

        groups
    }

    /// Returns the consolidated review card groups for `self.annotations`.
    pub fn consolidated_review_groups(&self) -> Vec<ConsolidatedReviewCardGroup> {
        Self::build_consolidated_review_groups(&self.annotations)
    }
}

/// Single raster authority owning the composited canvas bitmap, base capture bitmap and offset,
/// cached GPU texture handle, movable pasted image layers, and non-destructive redaction baking.
#[derive(Clone)]
pub struct CanvasRasterSurface {
    pub image_data: ColorImage,
    pub base_image_data: ColorImage,
    pub base_image_offset: Pos2,
    pub texture_handle: Option<TextureHandle>,
    pub pasted_layers: Vec<PastedImageLayer>,
    pub selected_pasted_layer_id: Option<AnnotationId>,
}

impl std::fmt::Debug for CanvasRasterSurface {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CanvasRasterSurface")
            .field("image_size", &self.image_data.size)
            .field("base_image_size", &self.base_image_data.size)
            .field("base_image_offset", &self.base_image_offset)
            .field("pasted_layers", &self.pasted_layers)
            .field("selected_pasted_layer_id", &self.selected_pasted_layer_id)
            .finish()
    }
}

impl Default for CanvasRasterSurface {
    fn default() -> Self {
        Self::new_preview(Vec2::new(960.0, 540.0))
    }
}

/// Exact layer geometry and coordinate frame captured before live pointer edits.
#[derive(Clone, Copy, Debug)]
struct PastedLayerInteractionStart {
    bounds: CanvasBounds,
    id: AnnotationId,
    rect: Rect,
}

/// Stateful 2D image and procedural vector annotation canvas.
#[derive(Clone)]
pub struct CanvasState {
    pub review_workspace: Option<crate::review_documents::ReviewWorkspace>,
    pub viewport: CanvasViewport,
    pub scene: AnnotationScene,
    pub raster: CanvasRasterSurface,
    pub overview_notes: String,
    pub document_name: String,
    pub is_blank_sketchpad: bool,
    pub history: UndoHistoryStack,
    pub active_callout_editor_id: Option<AnnotationId>,
    pub pending_callout_focus_id: Option<AnnotationId>,
    pub selection_rect_doc: Option<Rect>,
    pub drag_mode: Option<CanvasDragMode>,
    pub active_drag_button: Option<CanvasDragButton>,
    active_layer_edit_start: Option<PastedLayerInteractionStart>,
    pub default_stroke_width: f32,
    pub default_color: Color32,
    pub default_stamp_kind: StatusStampKind,
    pub default_redaction_mode: RedactionMode,
    pub default_redaction_block_size: u32,
    pub active_crop_subtool: CropSubTool,
    pub is_dirty: bool,
    pub last_saved_smart_png: Option<Vec<u8>>,
    pub last_saved_path: Option<std::path::PathBuf>,
    pub bypass_empty_manifest_notes: bool,
    pub last_exported_manifest: Option<crate::manifest::ManifestExportOutcome>,
    pub voice_memos: Vec<VoiceMemoClip>,
    pub next_voice_memo_id: VoiceMemoId,
    pub context_menu: Option<CanvasContextMenuState>,
    /// Last-selected comment box target synced from `ReviewMarginState` (`None` = Image Overview).
    pub active_comment_target_id: Option<AnnotationId>,
}

impl std::fmt::Debug for CanvasState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CanvasState")
            .field("viewport", &self.viewport)
            .field("scene", &self.scene)
            .field("raster", &self.raster)
            .field("overview_notes", &self.overview_notes)
            .field("document_name", &self.document_name)
            .field("is_blank_sketchpad", &self.is_blank_sketchpad)
            .field("history", &self.history)
            .field("active_callout_editor_id", &self.active_callout_editor_id)
            .field("pending_callout_focus_id", &self.pending_callout_focus_id)
            .field("selection_rect_doc", &self.selection_rect_doc)
            .field("drag_mode", &self.drag_mode)
            .field("active_drag_button", &self.active_drag_button)
            .field("default_stroke_width", &self.default_stroke_width)
            .field("default_color", &self.default_color)
            .field("default_stamp_kind", &self.default_stamp_kind)
            .field("default_redaction_mode", &self.default_redaction_mode)
            .field("default_redaction_block_size", &self.default_redaction_block_size)
            .field("active_crop_subtool", &self.active_crop_subtool)
            .field("is_dirty", &self.is_dirty)
            .field("last_saved_smart_png_len", &self.last_saved_smart_png.as_ref().map(|b| b.len()))
            .field("last_saved_path", &self.last_saved_path)
            .field("bypass_empty_manifest_notes", &self.bypass_empty_manifest_notes)
            .field("last_exported_manifest", &self.last_exported_manifest)
            .field("voice_memos", &self.voice_memos)
            .field("next_voice_memo_id", &self.next_voice_memo_id)
            .field("context_menu", &self.context_menu)
            .finish()
    }
}

impl Default for CanvasState {
    fn default() -> Self {
        Self::new(Vec2::new(960.0, 540.0))
    }
}

impl CanvasState {
    /// Creates a new 2D image canvas with the specified logical image dimensions and a synthetic studio preview surface.
    ///
    /// Conforms to loads with zero automatic shapes (`annotations.is_empty`).
    pub fn new(image_size: Vec2) -> Self {
        let doc_size = vec2(image_size.x.max(1.0), image_size.y.max(1.0));

        Self {
            review_workspace: None,
            viewport: CanvasViewport::new(doc_size),
            scene: AnnotationScene::new(),
            raster: CanvasRasterSurface::new_preview(doc_size),
            overview_notes: String::new(),
            document_name: DEFAULT_CAPTURE_DOCUMENT_NAME.to_owned(),
            is_blank_sketchpad: false,
            history: UndoHistoryStack::default(),
            active_callout_editor_id: None,
            pending_callout_focus_id: None,
            selection_rect_doc: None,
            drag_mode: None,
            active_drag_button: None,
            active_layer_edit_start: None,
            default_stroke_width: 3.0,
            default_color: Color32::from_rgb(255, 92, 87),
            default_stamp_kind: StatusStampKind::Checkmark,
            default_redaction_mode: RedactionMode::Pixelate,
            default_redaction_block_size: DEFAULT_REDACTION_BLOCK_SIZE,
            active_crop_subtool: CropSubTool::RectangularCrop,
            is_dirty: false,
            last_saved_smart_png: None,
            last_saved_path: None,
            bypass_empty_manifest_notes: crate::manifest::DEFAULT_BYPASS_EMPTY_NOTES,
            last_exported_manifest: None,
            voice_memos: Vec::new(),
            next_voice_memo_id: 1,
            context_menu: None,
            active_comment_target_id: None,
        }
    }

    /// Initializes a clean, editable `1920x1080` blank sketchpad canvas with zero automatic shapes.
    pub fn new_blank_sketchpad() -> Self {
        Self::new_blank_sketchpad_with_size(
            DEFAULT_SKETCHPAD_WIDTH,
            DEFAULT_SKETCHPAD_HEIGHT,
            DEFAULT_SKETCHPAD_BG_COLOR,
        )
    }

    /// Initializes a clean, editable blank sketchpad canvas of `(width, height)` with uniform `bg_color` and zero automatic shapes.
    pub fn new_blank_sketchpad_with_size(width: u32, height: u32, bg_color: Color32) -> Self {
        let w = width.max(1);
        let h = height.max(1);
        let mut state = Self::new(vec2(w as f32, h as f32));
        state.viewport.image_size = vec2(w as f32, h as f32);
        state.raster = CanvasRasterSurface::new_blank_sketchpad(w, h, bg_color);
        state.scene.clear();
        state.overview_notes.clear();
        state.document_name = DEFAULT_SKETCHPAD_DOCUMENT_NAME.to_owned();
        state.is_blank_sketchpad = true;
        state.is_dirty = false;
        state
    }

    /// Resets this canvas in place to a clean, editable `1920x1080` blank sketchpad with zero automatic shapes.
    pub fn init_blank_sketchpad(&mut self, fit_viewport: Option<Rect>) {
        self.review_workspace = None;
        self.cancel_active_drag();
        self.viewport.image_size = DEFAULT_SKETCHPAD_SIZE;
        self.raster.reset_to_blank_sketchpad(
            DEFAULT_SKETCHPAD_WIDTH,
            DEFAULT_SKETCHPAD_HEIGHT,
            DEFAULT_SKETCHPAD_BG_COLOR,
        );
        self.scene.clear();
        self.overview_notes.clear();
        self.document_name = DEFAULT_SKETCHPAD_DOCUMENT_NAME.to_owned();
        self.is_blank_sketchpad = true;
        self.reset_document_edits();
        self.context_menu = None;
        if let Some(vp) = fit_viewport {
            self.viewport.fit_to_viewport(vp, 24.0);
        } else {
            self.viewport.reset_view();
        }
        self.is_dirty = false;
    }

    /// Clears editing metadata when replacing the document, retaining tool preferences.
    fn reset_document_edits(&mut self) {
        self.history.clear();
        self.scene.selected_id = None;
        self.scene.selected_ids.clear();
        self.scene.pending_shift_group_target_id = None;
        self.active_comment_target_id = None;
        self.scene.hovered_id = None;
        self.active_callout_editor_id = None;
        self.pending_callout_focus_id = None;
        self.selection_rect_doc = None;
        self.drag_mode = None;
        self.active_drag_button = None;
        self.last_saved_smart_png = None;
        self.last_saved_path = None;
        self.last_exported_manifest = None;
        self.voice_memos.clear();
        self.next_voice_memo_id = 1;
    }

    /// Updates the whole-image Overview commentary and records a reversible
    /// `CanvasCommand::EditOverviewNotes` entry without cloning or modifying the raster bitmap buffer.
    pub fn update_overview_notes(&mut self, new_notes: impl Into<String>) -> bool {
        let next_notes = new_notes.into();
        if self.overview_notes == next_notes {
            return false;
        }
        self.cancel_active_drag();
        let cmd = CanvasCommand::EditOverviewNotes {
            old_notes: self.overview_notes.clone(),
            new_notes: next_notes.clone(),
        };
        self.overview_notes = next_notes;
        self.history.push_executed(cmd);
        self.is_dirty = !self.history.is_at_saved_state();
        true
    }

    /// Clears the whole-image Overview commentary via an undo-backed mutation.
    pub fn clear_overview_notes(&mut self) -> bool {
        self.update_overview_notes(String::new())
    }

    /// Creates a `CanvasState` directly from an existing `ColorImage` with 1:1 document pixel dimensions.
    pub fn from_color_image(image: ColorImage) -> Self {
        let w = image.size[0].max(1) as f32;
        let h = image.size[1].max(1) as f32;
        let mut state = Self::new(vec2(w, h));
        state.viewport.image_size = vec2(w, h);
        state.raster = CanvasRasterSurface::from_color_image(image);
        state
    }

    /// Ensures `self.raster.image_data` has pixel dimensions matching `self.viewport.image_size` before executing
    /// a pixel-exact crop or splice when `self.raster.image_data` was initialized with the capped preview size.
    pub fn ensure_document_resolution_image(&mut self) {
        self.raster.ensure_document_resolution_image(self.viewport.image_size);
    }

    fn translate_active_drag_doc_coords(&mut self, shift: Vec2) {
        if shift.length_sq() <= 1e-6 || !shift.is_finite() {
            return;
        }
        let Some(mode) = &mut self.drag_mode else {
            return;
        };
        match mode {
            CanvasDragMode::CreatingRectangle { start_doc, current_doc }
            | CanvasDragMode::CreatingEllipse { start_doc, current_doc }
            | CanvasDragMode::CreatingLine { start_doc, current_doc }
            | CanvasDragMode::CreatingArrow { start_doc, current_doc }
            | CanvasDragMode::CreatingTextCallout { start_doc, current_doc }
            | CanvasDragMode::CreatingRedaction { start_doc, current_doc, .. }
            | CanvasDragMode::CroppingCanvas { start_doc, current_doc }
            | CanvasDragMode::SelectingRegion { start_doc, current_doc } => {
                *start_doc += shift;
                *current_doc += shift;
            }
            CanvasDragMode::PlacingPointOfInterest { doc_pos }
            | CanvasDragMode::PlacingStepSequence { doc_pos } => {
                *doc_pos += shift;
            }
            CanvasDragMode::ResizingRedaction { initial_rect, current_rect, .. }
            | CanvasDragMode::ResizingPastedImageLayer { initial_rect, current_rect, .. } => {
                *initial_rect = initial_rect.translate(shift);
                *current_rect = current_rect.translate(shift);
            }
            CanvasDragMode::ResizingSegment {
                initial_start,
                initial_end,
                current_start,
                current_end,
                ..
            } => {
                *initial_start += shift;
                *initial_end += shift;
                *current_start += shift;
                *current_end += shift;
            }
            CanvasDragMode::ScalingAnnotation { anchor_doc, .. } => {
                *anchor_doc += shift;
            }
            CanvasDragMode::MovingAnnotation { start_doc_pos, last_doc_pos, .. }
            | CanvasDragMode::MovingPastedImageLayer { start_doc_pos, last_doc_pos, .. } => {
                *start_doc_pos += shift;
                *last_doc_pos += shift;
            }
            CanvasDragMode::SplicingCutout { orientation, start_coord_doc, current_coord_doc } => {
                let d = match orientation {
                    CutoutOrientation::Vertical => shift.x,
                    CutoutOrientation::Horizontal => shift.y,
                };
                *start_coord_doc += d;
                *current_coord_doc += d;
            }
            CanvasDragMode::Panning { .. } => {}
        }
    }

    /// Dynamically resizes (expands or shrinks) the canvas document bounds to the union bounding box
    /// of the base capture image and all active movable `pasted_layers`.
    ///
    /// When the union bounding box extends into negative coordinates (`min.x < 0` or `min.y < 0`) or
    /// shrinks back inward, all document-space coordinates (`base_image_offset`, `pasted_layers`,
    /// `annotations`, `selection_rect_doc`, active drag anchors, and undo/redo history) are shifted by
    /// `-union_rect.min` so the canvas top-left remains `(0, 0)`, and `pan_offset` is compensated by
    /// `(union_rect.center() - old_image_size * 0.5) * zoom` so nothing visually jumps on screen.
    pub fn sync_auto_canvas_bounds(&mut self) -> Vec2 {
        let union_rect = self.raster.compute_auto_canvas_union_rect();
        let shift = -union_rect.min.to_vec2();
        self.restore_canvas_bounds(CanvasBounds {
            image_size: union_rect.size(),
            base_image_offset: self.raster.base_image_offset + shift,
        })
    }

    fn canvas_bounds(&self) -> CanvasBounds {
        CanvasBounds {
            image_size: self.viewport.image_size,
            base_image_offset: self.raster.base_image_offset,
        }
    }

    /// Changes the document frame through one authority, for live union sizing
    /// and exact history restoration. Layer edits retain bounds, not pixel copies.
    fn restore_canvas_bounds(&mut self, bounds: CanvasBounds) -> Vec2 {
        let shift = bounds.base_image_offset - self.raster.base_image_offset;
        let new_w = bounds.image_size.x.round().max(1.0) as usize;
        let new_h = bounds.image_size.y.round().max(1.0) as usize;
        let new_size = vec2(new_w as f32, new_h as f32);
        let old_image_size = self.viewport.image_size;

        let origin_shifted = shift.length_sq() > 1e-6;
        let size_changed = (new_size - old_image_size).length_sq() > 1e-6;
        if !origin_shifted && !size_changed {
            return Vec2::ZERO;
        }

        self.raster.ensure_base_document_resolution();

        if origin_shifted {
            self.raster.base_image_offset += shift;
            self.raster.base_image_offset = Pos2::new(
                self.raster.base_image_offset.x.round(),
                self.raster.base_image_offset.y.round(),
            );
            for layer in &mut self.raster.pasted_layers {
                layer.rect = layer.rect.translate(shift);
            }
            for item in &mut self.scene.annotations {
                item.translate_in_document(shift);
            }
            for target in &mut self.scene.flattened_image_targets {
                target.rect = target.rect.translate(shift);
            }
            if let Some(sel) = &mut self.selection_rect_doc {
                *sel = sel.translate(shift);
            }
            if let Some(cursor) = &mut self.viewport.last_cursor_doc_pos {
                *cursor += shift;
            }
            self.translate_active_drag_doc_coords(shift);
            self.history.translate_document_coords(shift);
        }

        let zoom = CanvasViewport::clamp_zoom(self.viewport.zoom);
        let center_delta_doc = (new_size - old_image_size) * 0.5 - shift;
        self.viewport.pan_offset += center_delta_doc * zoom;

        self.viewport.image_size = new_size;
        self.raster.rebuild_canvas_image_from_base(new_w, new_h);
        self.raster.texture_handle = None;
        shift
    }

    fn record_pasted_layer_edit(&mut self, command: CanvasCommand, before: CanvasBounds) {
        let command = if let CanvasCommand::DeletePastedImageLayer { layer, .. } = &command {
            let target = CanvasContextMenuTarget::PastedImageLayer(layer.id);
            self.retire_comment_targets(command, &[target])
        } else {
            command
        };
        self.history.push_executed(command);
        self.sync_auto_canvas_bounds();
        let after = self.canvas_bounds();
        // Sync may rebase absolute coordinates in the just-recorded command.
        let command = self.history.undo_stack.pop().expect("just recorded layer edit");
        self.history.undo_stack.push(CanvasCommand::WithCanvasBounds {
            command: Box::new(command),
            before,
            after,
        });
        self.is_dirty = !self.history.is_at_saved_state();
    }

    fn restore_pasted_layer_interaction(&mut self, start: PastedLayerInteractionStart) {
        self.restore_canvas_bounds(start.bounds);
        if let Some(layer) = self.raster.pasted_layers.iter_mut().find(|l| l.id == start.id) {
            // The captured rectangle is in the restored frame. Pointer deltas may
            // include sub-threshold motion that was never applied to this layer.
            layer.rect = start.rect;
        }
    }

    /// Returns the mouse button that initiated and owns the currently active canvas drag.
    pub fn active_drag_owner(&self) -> Option<CanvasDragButton> {
        self.drag_mode.map(|_| self.active_drag_button.unwrap_or(CanvasDragButton::Primary))
    }

    /// Cancels any active pointer drag interaction, reverting uncommitted live mutations
    /// (such as mid-drag annotation moves or redaction handle resizes) so switching tools
    /// or executing commands mid-drag never leaves an unrecorded mutation.
    pub fn cancel_active_drag(&mut self) {
        self.scene.pending_shift_group_target_id = None;
        self.active_drag_button = None;
        let layer_edit_start = self.active_layer_edit_start.take();
        let Some(mode) = self.drag_mode.take() else {
            return;
        };
        match mode {
            CanvasDragMode::MovingAnnotation { id, start_doc_pos, last_doc_pos } => {
                let delta = start_doc_pos - last_doc_pos;
                if delta.length_sq() > 1e-6
                    && delta.is_finite()
                    && let Some(item) = self.scene.annotations.iter_mut().find(|a| a.id == id)
                {
                    item.translate_in_document(delta);
                }
            }
            CanvasDragMode::MovingPastedImageLayer { .. }
            | CanvasDragMode::ResizingPastedImageLayer { .. } => {}
            CanvasDragMode::ResizingRedaction { id, initial_rect, current_rect, .. }
                if (current_rect.min - initial_rect.min).length_sq() > 1e-6
                    || (current_rect.max - initial_rect.max).length_sq() > 1e-6 =>
            {
                if let Some(item) = self.scene.annotations.iter_mut().find(|a| a.id == id)
                    && let AnnotationKind::Redaction { rect, .. }
                    | AnnotationKind::Rectangle { rect }
                    | AnnotationKind::Ellipse { rect }
                    | AnnotationKind::TextCallout { rect, .. } = &mut item.kind
                {
                    *rect = initial_rect;
                }
            }
            CanvasDragMode::ResizingSegment {
                id,
                initial_start,
                initial_end,
                current_start,
                current_end,
                ..
            } if (current_start - initial_start).length_sq() > 1e-6
                || (current_end - initial_end).length_sq() > 1e-6 =>
            {
                if let Some(item) = self.scene.annotations.iter_mut().find(|a| a.id == id)
                    && let AnnotationKind::Line { start, end }
                    | AnnotationKind::Arrow { start, end } = &mut item.kind
                {
                    *start = initial_start;
                    *end = initial_end;
                }
            }
            CanvasDragMode::ScalingAnnotation { id, initial_scale, current_scale, .. }
                if (current_scale - initial_scale).abs() > 1e-5 =>
            {
                if let Some(item) = self.scene.annotations.iter_mut().find(|a| a.id == id) {
                    item.scale = initial_scale;
                }
            }
            _ => {}
        }
        // A stationary or out-and-back update can still re-union clipped layers.
        // Cancellation must restore the starting frame even without a layer delta.
        if let Some(start) = layer_edit_start {
            self.restore_pasted_layer_interaction(start);
        }
    }

    fn geometry_snapshot(&self) -> std::sync::Arc<CanvasGeometrySnapshot> {
        std::sync::Arc::new(CanvasGeometrySnapshot::capture(
            &self.raster,
            &self.scene,
            self.viewport.image_size,
            self.selection_rect_doc,
        ))
    }

    fn record_geometry_edit(&mut self, before: std::sync::Arc<CanvasGeometrySnapshot>) {
        let after = self.geometry_snapshot();
        self.history.push_executed(CanvasCommand::ResizeCanvas { before, after });
        self.is_dirty = !self.history.is_at_saved_state();
    }

    /// Crops the canvas image to `crop_rect_doc` in document coordinates, reduces `image_size` and `image_data.size`,
    /// translates annotations by `-crop_origin`, and invalidates the GPU texture handle.
    pub fn crop_canvas(&mut self, crop_rect_doc: Rect) -> bool {
        if !crop_rect_doc.is_finite() {
            return false;
        }
        let doc_w = self.viewport.image_size.x.round().max(1.0) as usize;
        let doc_h = self.viewport.image_size.y.round().max(1.0) as usize;
        if doc_w < MIN_CROP_SPAN_PX || doc_h < MIN_CROP_SPAN_PX {
            return false;
        }
        let norm = Rect::from_two_pos(crop_rect_doc.min, crop_rect_doc.max);
        let x0 = (norm.min.x.round().max(0.0) as usize).min(doc_w);
        let y0 = (norm.min.y.round().max(0.0) as usize).min(doc_h);
        let x1 = (norm.max.x.round().max(0.0) as usize).min(doc_w);
        let y1 = (norm.max.y.round().max(0.0) as usize).min(doc_h);
        if x1 <= x0 || y1 <= y0 || (x1 - x0) < MIN_CROP_SPAN_PX || (y1 - y0) < MIN_CROP_SPAN_PX {
            return false;
        }

        self.cancel_active_drag();
        let before = self.geometry_snapshot();
        self.ensure_document_resolution_image();
        let Some((cropped_img, resolved_rect)) =
            CanvasRasterSurface::crop_canvas_image(&self.raster.image_data, crop_rect_doc)
        else {
            return false;
        };

        let new_w = cropped_img.size[0].max(1) as f32;
        let new_h = cropped_img.size[1].max(1) as f32;
        self.raster.image_data = cropped_img;
        self.viewport.image_size = vec2(new_w, new_h);
        self.raster.base_image_data = self.raster.image_data.clone();
        self.raster.base_image_offset = Pos2::ZERO;
        self.raster.texture_handle = None;

        if !self.scene.annotations.is_empty() && resolved_rect.min.to_vec2().length_sq() > 1e-6 {
            translate_annotations_for_crop(&mut self.scene.annotations, resolved_rect.min);
        }

        for layer in &mut self.raster.pasted_layers {
            layer.rect = layer.rect.translate(-resolved_rect.min.to_vec2());
        }
        self.map_flattened_image_targets(|rect| {
            Some(rect.intersect(resolved_rect).translate(-resolved_rect.min.to_vec2()))
        });
        self.selection_rect_doc = None;
        self.record_geometry_edit(before);
        true
    }

    /// Cleanly slices out a vertical or horizontal band `[start_coord_doc..end_coord_doc]`, stitches the
    /// remaining sections seamlessly, and translates downstream annotations by `-cut_span`.
    pub fn splice_cutout(
        &mut self,
        orientation: CutoutOrientation,
        start_coord_doc: f32,
        end_coord_doc: f32,
    ) -> bool {
        let doc_w = self.viewport.image_size.x.round().max(1.0) as usize;
        let doc_h = self.viewport.image_size.y.round().max(1.0) as usize;
        let Some(spec) =
            resolve_cutout_band(orientation, start_coord_doc, end_coord_doc, doc_w, doc_h)
        else {
            return false;
        };

        self.cancel_active_drag();
        let mut before = self.geometry_snapshot();
        self.ensure_document_resolution_image();
        let Some(spliced_img) = CanvasRasterSurface::splice_image_cutout(
            &self.raster.image_data,
            orientation,
            spec.start_px,
            spec.end_px,
        ) else {
            return false;
        };

        let new_w = spliced_img.size[0].max(1) as f32;
        let new_h = spliced_img.size[1].max(1) as f32;
        self.raster.image_data = spliced_img;
        self.viewport.image_size = vec2(new_w, new_h);
        self.raster.base_image_data = self.raster.image_data.clone();
        self.raster.base_image_offset = Pos2::ZERO;
        self.raster.texture_handle = None;

        if !self.scene.annotations.is_empty() {
            translate_annotations_for_cutout(
                &mut self.scene.annotations,
                orientation,
                spec.start_px as f32,
                spec.end_px as f32,
            );
        }

        for mut layer in std::mem::take(&mut self.raster.pasted_layers) {
            layer.rect = Rect::from_min_max(
                translate_point_for_cutout(
                    layer.rect.min,
                    orientation,
                    spec.start_px as f32,
                    spec.end_px as f32,
                ),
                translate_point_for_cutout(
                    layer.rect.max,
                    orientation,
                    spec.start_px as f32,
                    spec.end_px as f32,
                ),
            );
            if layer.rect.width() <= 0.0 || layer.rect.height() <= 0.0 {
                self.scene.retire_pasted_layer_comments(layer.id);
                // Keep source pixels only in undo history, never as invalid live geometry.
                std::sync::Arc::get_mut(&mut before)
                    .expect("new geometry snapshot")
                    .removed_pasted_layers
                    .push(crate::history::RemovedPastedLayerSnapshot {
                        id: layer.id,
                        image: std::sync::Arc::new(layer.image),
                    });
            } else {
                self.raster.pasted_layers.push(layer);
            }
        }
        self.map_flattened_image_targets(|rect| {
            Some(Rect::from_min_max(
                translate_point_for_cutout(
                    rect.min,
                    orientation,
                    spec.start_px as f32,
                    spec.end_px as f32,
                ),
                translate_point_for_cutout(
                    rect.max,
                    orientation,
                    spec.start_px as f32,
                    spec.end_px as f32,
                ),
            ))
        });
        if self
            .raster
            .selected_pasted_layer_id
            .is_some_and(|id| self.image_comment_target_rect(id).is_none())
        {
            self.raster.selected_pasted_layer_id = None;
        }
        self.selection_rect_doc = None;
        self.record_geometry_edit(before);
        true
    }

    /// Slices out a vertical band `[x_start..x_end]`, stitches left and right sections seamlessly,
    /// and shifts downstream annotations left by `-cut_span`.
    pub fn splice_vertical_band(&mut self, x_start: f32, x_end: f32) -> bool {
        self.splice_cutout(CutoutOrientation::Vertical, x_start, x_end)
    }

    /// Slices out a horizontal band `[y_start..y_end]`, stitches top and bottom sections seamlessly,
    /// and shifts downstream annotations up by `-cut_span`.
    pub fn splice_horizontal_band(&mut self, y_start: f32, y_end: f32) -> bool {
        self.splice_cutout(CutoutOrientation::Horizontal, y_start, y_end)
    }

    /// Consumes the Escape key if a right-click component context menu, on-canvas Text Callout `TextEdit`,
    /// or marquee region selection is active (`bvy-ui-004`, `bvy-ui-005`).
    pub fn consume_escape(&mut self) -> bool {
        self.pending_callout_focus_id = None;
        if self.context_menu.is_some() {
            self.context_menu = None;
            true
        } else if self.active_callout_editor_id.is_some() {
            self.active_callout_editor_id = None;
            true
        } else if self.selection_rect_doc.is_some() {
            self.selection_rect_doc = None;
            true
        } else if self.raster.selected_pasted_layer_id.is_some() {
            self.raster.selected_pasted_layer_id = None;
            true
        } else {
            false
        }
    }

    /// Returns `true` when either a selection marquee (`selection_rect_doc`) or a movable pasted image layer
    /// (`selected_pasted_layer_id`) is active and eligible for `CutSelection`.
    pub fn has_cuttable_selection(&self) -> bool {
        self.selection_rect_doc.is_some() || self.raster.selected_pasted_layer_id.is_some()
    }

    /// Adds a movable pasted image layer onto the canvas, selects it (`selected_pasted_layer_id`),
    /// records `CanvasCommand::AddPastedImageLayer` on `self.history`, and auto-resizes canvas bounds
    /// if the layer extends outside the current document bounds.
    pub fn add_pasted_image_layer(
        &mut self,
        subimage: &ColorImage,
        dest_top_left_doc: Option<Pos2>,
    ) -> AnnotationId {
        self.cancel_active_drag();
        if self.raster.pasted_layers.is_empty() && self.raster.base_image_offset == Pos2::ZERO {
            let doc_w = self.viewport.image_size.x.round().max(1.0) as usize;
            let doc_h = self.viewport.image_size.y.round().max(1.0) as usize;
            if self.raster.image_data.size == [doc_w, doc_h] {
                self.raster.base_image_data = self.raster.image_data.clone();
                self.raster.base_image_data.source_size = vec2(doc_w as f32, doc_h as f32);
            }
        }
        let id = self.scene.next_annotation_id;
        self.scene.next_annotation_id = self.scene.next_annotation_id.saturating_add(1);
        let index = self.raster.pasted_layers.len();
        let previous_selected_layer_id = self.raster.selected_pasted_layer_id;

        let sub_w = subimage.size[0].max(1) as f32;
        let sub_h = subimage.size[1].max(1) as f32;
        let anchor = dest_top_left_doc
            .or_else(|| self.selection_rect_doc.map(|r| r.min))
            .unwrap_or(Pos2::ZERO);
        let rect =
            Rect::from_min_size(Pos2::new(anchor.x.round(), anchor.y.round()), vec2(sub_w, sub_h));
        let layer = PastedImageLayer::new(id, rect, subimage.clone());
        self.raster.pasted_layers.push(layer.clone());
        self.raster.selected_pasted_layer_id = Some(id);
        self.scene.selected_id = None;
        self.scene.selected_ids.clear();
        self.active_callout_editor_id = None;
        self.selection_rect_doc = None;
        self.raster.texture_handle = None;
        self.record_pasted_layer_edit(
            CanvasCommand::AddPastedImageLayer { layer, index, previous_selected_layer_id },
            self.canvas_bounds(),
        );
        id
    }

    /// Translates movable pasted image layer `id` by `delta_doc` in document coordinates, records
    /// `CanvasCommand::MovePastedImageLayer` on `self.history`, and auto-resizes canvas bounds.
    pub fn translate_pasted_image_layer(&mut self, id: AnnotationId, delta_doc: Vec2) -> bool {
        if delta_doc.length_sq() <= 1e-6 || !delta_doc.is_finite() {
            return false;
        }
        let Some(layer) = self.raster.pasted_layers.iter_mut().find(|l| l.id == id) else {
            return false;
        };
        layer.rect = layer.rect.translate(delta_doc);
        self.raster.texture_handle = None;
        self.record_pasted_layer_edit(
            CanvasCommand::MovePastedImageLayer { id, delta_doc },
            self.canvas_bounds(),
        );
        true
    }

    /// Resizes movable pasted image layer `id` to `new_rect` in document coordinates, records
    /// `CanvasCommand::ResizePastedImageLayer` on `self.history`, and auto-resizes canvas bounds.
    pub fn resize_pasted_image_layer(&mut self, id: AnnotationId, new_rect: Rect) -> bool {
        if !new_rect.is_finite()
            || new_rect.width() < MIN_SHAPE_DRAG_DISTANCE
            || new_rect.height() < MIN_SHAPE_DRAG_DISTANCE
        {
            return false;
        }
        let Some(layer) = self.raster.pasted_layers.iter_mut().find(|l| l.id == id) else {
            return false;
        };
        let old_rect = layer.rect;
        if (old_rect.min - new_rect.min).length_sq() <= 1e-6
            && (old_rect.max - new_rect.max).length_sq() <= 1e-6
        {
            return false;
        }
        layer.rect = new_rect;
        self.raster.texture_handle = None;
        self.record_pasted_layer_edit(
            CanvasCommand::ResizePastedImageLayer { id, old_rect, new_rect },
            self.canvas_bounds(),
        );
        true
    }

    /// Returns the effective rendered pixel at `(x, y)` after evaluating movable `pasted_layers`
    /// and non-destructive `Redaction` layers without mutating `self.raster.image_data`.
    pub fn effective_pixel_at(&self, x: usize, y: usize) -> Option<Color32> {
        self.raster.effective_pixel_at(x, y, &self.scene.annotations)
    }

    /// Produces a copy of `self.raster.image_data` with all active movable `pasted_layers` and `Redaction` masks baked in for export
    /// while leaving `self.raster.image_data` untouched in memory.
    pub fn bake_redacted_image(&self) -> ColorImage {
        self.raster.bake_redacted_image(self.viewport.image_size, &self.scene.annotations)
    }

    /// Extracts the cropped `ColorImage` corresponding to `self.selection_rect_doc` (with redactions baked in)
    /// or the currently selected movable pasted image layer (`self.raster.selected_pasted_layer_id`),
    /// or returns `None` if neither is active.
    pub fn extract_selected_subimage(&self) -> Option<ColorImage> {
        let selected_rect = self.selection_rect_doc.or_else(|| {
            let id = self.raster.selected_pasted_layer_id?;
            self.raster.pasted_layers.iter().find(|layer| layer.id == id).map(|layer| layer.rect)
        })?;
        // Baking expands/rebases the document to its auto bounds. Crop in that same coordinate frame.
        let shift = -self.raster.compute_auto_canvas_union_rect().min.to_vec2();
        CanvasRasterSurface::crop_canvas_image(
            &self.bake_redacted_image(),
            selected_rect.translate(shift),
        )
        .map(|(image, _)| image)
    }
    /// Returns the cropped sub-image for `self.selection_rect_doc` or `self.raster.selected_pasted_layer_id` when active,
    /// or the full baked document image otherwise.
    pub fn copy_selection_or_full_image(&self) -> ColorImage {
        self.extract_selected_subimage().unwrap_or_else(|| self.bake_redacted_image())
    }

    /// Cuts the pixels inside `self.selection_rect_doc` or removes the selected movable pasted image layer
    /// (`self.raster.selected_pasted_layer_id`), returning the extracted `ColorImage` and recording a reversible
    /// `CanvasCommand` (`PatchImageRegion` or `DeletePastedImageLayer`) on `self.history`.
    pub fn cut_selected_region(&mut self) -> Option<ColorImage> {
        if let Some(sel_rect) = self.selection_rect_doc {
            self.cancel_active_drag();
            self.ensure_document_resolution_image();
            let baked = self.bake_redacted_image();
            let (cut_img, resolved_rect) =
                CanvasRasterSurface::crop_canvas_image(&baked, sel_rect)?;

            let w = self.raster.image_data.size[0];
            let h = self.raster.image_data.size[1];
            let x0 = (resolved_rect.min.x.round().max(0.0) as usize).min(w);
            let y0 = (resolved_rect.min.y.round().max(0.0) as usize).min(h);
            let x1 = (resolved_rect.max.x.round().max(0.0) as usize).min(w);
            let y1 = (resolved_rect.max.y.round().max(0.0) as usize).min(h);
            if x1 <= x0 || y1 <= y0 {
                return None;
            }
            let sub_w = x1 - x0;
            let sub_h = y1 - y0;

            let mut old_pixels = Vec::with_capacity(sub_w * sub_h);
            let new_pixels = vec![DEFAULT_SKETCHPAD_BG_COLOR; sub_w * sub_h];

            let ox = self.raster.base_image_offset.x.round() as isize;
            let oy = self.raster.base_image_offset.y.round() as isize;
            let bw = self.raster.base_image_data.size[0];
            let bh = self.raster.base_image_data.size[1];

            for y in y0..y1 {
                for x in x0..x1 {
                    if let Some(px) = self.raster.image_data.pixels.get_mut(y * w + x) {
                        old_pixels.push(*px);
                        *px = DEFAULT_SKETCHPAD_BG_COLOR;
                    }
                    let bx = x as isize - ox;
                    let by = y as isize - oy;
                    if bx >= 0
                        && (bx as usize) < bw
                        && by >= 0
                        && (by as usize) < bh
                        && let Some(bpx) = self
                            .raster
                            .base_image_data
                            .pixels
                            .get_mut(by as usize * bw + bx as usize)
                    {
                        *bpx = DEFAULT_SKETCHPAD_BG_COLOR;
                    }
                }
            }

            let old_selection_rect_doc = self.selection_rect_doc;
            self.raster.texture_handle = None;
            self.selection_rect_doc = None;
            self.history.push_executed(CanvasCommand::PatchImageRegion {
                x: x0,
                y: y0,
                width: sub_w,
                height: sub_h,
                old_pixels,
                new_pixels,
                old_image_size: [w, h],
                new_image_size: [w, h],
                old_selection_rect_doc,
                new_selection_rect_doc: None,
            });
            self.is_dirty = !self.history.is_at_saved_state();
            return Some(cut_img);
        }

        if let Some(layer_id) = self.raster.selected_pasted_layer_id {
            self.cancel_active_drag();
            if let Some(index) = self.raster.pasted_layers.iter().position(|l| l.id == layer_id) {
                let removed_layer = self.raster.pasted_layers.remove(index);
                let cut_img = removed_layer.image.clone();
                self.raster.selected_pasted_layer_id = None;
                self.raster.texture_handle = None;
                self.record_pasted_layer_edit(
                    CanvasCommand::DeletePastedImageLayer {
                        layer: removed_layer,
                        index,
                        previous_selected_layer_id: Some(layer_id),
                    },
                    self.canvas_bounds(),
                );
                return Some(cut_img);
            }
        }

        None
    }

    /// Adds `subimage` onto this canvas as a movable `PastedImageLayer` at `dest_top_left_doc`
    /// (or `self.selection_rect_doc.min`, or `(0, 0)` when `None`), selects the newly created
    /// layer (`self.raster.selected_pasted_layer_id`), records a reversible `CanvasCommand::AddPastedImageLayer`
    /// on `self.history`, and returns the layer's document-space `Rect`.
    pub fn paste_subimage(
        &mut self,
        subimage: &ColorImage,
        dest_top_left_doc: Option<Pos2>,
    ) -> Rect {
        let layer_id = self.add_pasted_image_layer(subimage, dest_top_left_doc);
        self.raster.pasted_layers.iter().find(|l| l.id == layer_id).map(|l| l.rect).unwrap_or_else(
            || {
                Rect::from_min_size(
                    Pos2::ZERO,
                    vec2(subimage.size[0].max(1) as f32, subimage.size[1].max(1) as f32),
                )
            },
        )
    }

    /// Replaces an unpopulated initial canvas image with `image` while recording a reversible
    /// `CanvasCommand::PatchImageRegion` on `self.history` so `Ctrl+Z` / `Ctrl+Y` can undo/redo the paste.
    pub fn paste_replace_canvas_image(&mut self, image: ColorImage, fit_viewport: Option<Rect>) {
        self.cancel_active_drag();
        let old_image_size = self.raster.image_data.size;
        let old_pixels = self.raster.image_data.pixels.clone();
        let old_selection_rect_doc = self.selection_rect_doc;

        let new_w = image.size[0].max(1);
        let new_h = image.size[1].max(1);
        let new_pixels = image.pixels.clone();
        self.viewport.image_size = vec2(new_w as f32, new_h as f32);
        self.raster.base_image_data = image.clone();
        self.raster.base_image_offset = Pos2::ZERO;
        self.raster.image_data = image;
        self.raster.texture_handle = None;
        self.scene.selected_id = None;
        self.scene.selected_ids.clear();
        self.active_callout_editor_id = None;
        self.selection_rect_doc = None;
        self.is_blank_sketchpad = false;
        if let Some(vp) = fit_viewport {
            self.viewport.fit_to_viewport(vp, 24.0);
        } else {
            self.viewport.reset_view();
        }
        self.history.push_executed(CanvasCommand::PatchImageRegion {
            x: 0,
            y: 0,
            width: new_w,
            height: new_h,
            old_pixels,
            new_pixels,
            old_image_size,
            new_image_size: [new_w, new_h],
            old_selection_rect_doc,
            new_selection_rect_doc: None,
        });
        self.is_dirty = !self.history.is_at_saved_state();
    }

    /// Returns `true` if there is at least one vector command on the undo stack.
    pub fn can_undo(&self) -> bool {
        self.history.can_undo()
    }

    /// Returns `true` if there is at least one vector command on the redo stack.
    pub fn can_redo(&self) -> bool {
        self.history.can_redo()
    }

    /// Reverses the most recent vector, pasted-layer, or pixel-patch command.
    pub fn undo(&mut self) -> bool {
        self.cancel_active_drag();
        if let Some(cmd) =
            self.history.undo_with_overview(&mut self.scene, &mut self.overview_notes)
        {
            if let CanvasCommand::ResizeCanvas { before, .. } = &cmd {
                before.restore_raster(
                    &mut self.raster,
                    &mut self.viewport.image_size,
                    &mut self.selection_rect_doc,
                );
            }
            let _ = cmd.unapply_image_patch(
                &mut self.raster,
                &mut self.viewport.image_size,
                &mut self.selection_rect_doc,
                DEFAULT_SKETCHPAD_BG_COLOR,
            );
            if cmd.unapply_pasted_layer(&mut self.raster, &mut self.scene.next_annotation_id) {
                if let CanvasCommand::WithCanvasBounds { before, .. } = &cmd {
                    self.restore_canvas_bounds(*before);
                } else {
                    self.sync_auto_canvas_bounds();
                }
            }
            self.is_dirty = !self.history.is_at_saved_state();
            true
        } else {
            false
        }
    }

    /// Re-applies the most recently undone vector, pasted-layer, or pixel-patch command.
    pub fn redo(&mut self) -> bool {
        self.cancel_active_drag();
        if let Some(cmd) =
            self.history.redo_with_overview(&mut self.scene, &mut self.overview_notes)
        {
            if let CanvasCommand::ResizeCanvas { after, .. } = &cmd {
                after.restore_raster(
                    &mut self.raster,
                    &mut self.viewport.image_size,
                    &mut self.selection_rect_doc,
                );
            }
            let _ = cmd.apply_image_patch(
                &mut self.raster,
                &mut self.viewport.image_size,
                &mut self.selection_rect_doc,
                DEFAULT_SKETCHPAD_BG_COLOR,
            );
            if cmd.apply_pasted_layer(&mut self.raster, &mut self.scene.next_annotation_id) {
                if let CanvasCommand::WithCanvasBounds { after, .. } = &cmd {
                    self.restore_canvas_bounds(*after);
                } else {
                    self.sync_auto_canvas_bounds();
                }
            }
            self.is_dirty = !self.history.is_at_saved_state();
            true
        } else {
            false
        }
    }

    /// Adds a rectangle annotation in document coordinates, pushes `AddAnnotation` to history, and returns its `AnnotationId`.
    pub fn add_rectangle(&mut self, start_doc: Pos2, end_doc: Pos2) -> AnnotationId {
        let id = self.scene.next_annotation_id;
        self.scene.next_annotation_id = self.scene.next_annotation_id.saturating_add(1);
        let badge_number = (self.scene.annotations.len() as u32).saturating_add(1);
        let rect = Rect::from_two_pos(start_doc, end_doc);

        let item = AnnotationItem {
            id,
            badge_number,
            kind: AnnotationKind::Rectangle { rect },
            stroke_width: self.default_stroke_width,
            scale: 1.0,
            color: self.default_color,
            comment: String::new(),
            group_id: None,
            has_comment_box: false,
            linked_to_overview: false,
        };
        self.commit_added_review_annotation(item, false, ReferencePlacement::Standalone)
    }

    /// Shift-adds a rectangle annotation into the newly created or currently selected annotation group.
    pub fn shift_add_rectangle(&mut self, start_doc: Pos2, end_doc: Pos2) -> AnnotationId {
        self.scene.begin_shift_add_to_active_group();
        self.add_rectangle(start_doc, end_doc)
    }

    /// Adds an ellipse annotation bounded by `start_doc` and `end_doc` in document coordinates,
    /// pushes `AddAnnotation` to history, and returns its `AnnotationId`.
    pub fn add_ellipse(&mut self, start_doc: Pos2, end_doc: Pos2) -> AnnotationId {
        let id = self.scene.next_annotation_id;
        self.scene.next_annotation_id = self.scene.next_annotation_id.saturating_add(1);
        let badge_number = (self.scene.annotations.len() as u32).saturating_add(1);
        let rect = Rect::from_two_pos(start_doc, end_doc);

        let item = AnnotationItem {
            id,
            badge_number,
            kind: AnnotationKind::Ellipse { rect },
            stroke_width: self.default_stroke_width,
            scale: 1.0,
            color: self.default_color,
            comment: String::new(),
            group_id: None,
            has_comment_box: false,
            linked_to_overview: false,
        };
        self.commit_added_review_annotation(item, false, ReferencePlacement::Standalone)
    }

    /// Shift-adds an ellipse annotation into the newly created or currently selected annotation group.
    pub fn shift_add_ellipse(&mut self, start_doc: Pos2, end_doc: Pos2) -> AnnotationId {
        self.scene.begin_shift_add_to_active_group();
        self.add_ellipse(start_doc, end_doc)
    }

    /// Returns `true` for components whose placement automatically inserts their badge reference
    /// into the last-selected comment box (or Image Overview if none is selected).
    pub fn is_auto_reference_kind(kind: &AnnotationKind) -> bool {
        matches!(
            kind,
            AnnotationKind::PointOfInterest { .. }
                | AnnotationKind::Arrow { .. }
                | AnnotationKind::Line { .. }
                | AnnotationKind::StepSequence { .. }
                | AnnotationKind::TextCallout { .. }
        )
    }

    /// Appends a badge token to an independently attached comment.
    fn append_inline_token_to_comment(
        &mut self,
        annotation_id: AnnotationId,
        target: AnnotationId,
    ) {
        let Some(tag) =
            self.scene.annotations.iter().find(|a| a.id == annotation_id).map(|a| a.marker_tag())
        else {
            return;
        };
        let Some(mut note) = self.attached_comment(target).cloned() else {
            return;
        };
        if note.text.ends_with(|c: char| !c.is_whitespace()) {
            note.text.push(' ');
        }
        note.text.push_str(&tag);
        self.change_attached_comment(target, Some(note));
    }

    /// Adds a straight line annotation from `start_doc` to `end_doc` in document coordinates,
    /// pushes `AddAnnotation` to history, and returns its `AnnotationId`.
    pub fn add_line(&mut self, start_doc: Pos2, end_doc: Pos2) -> AnnotationId {
        self.add_line_inner(start_doc, end_doc, ReferencePlacement::Standalone)
    }

    fn add_line_inner(
        &mut self,
        start_doc: Pos2,
        end_doc: Pos2,
        placement: ReferencePlacement,
    ) -> AnnotationId {
        let id = self.scene.next_annotation_id;
        self.scene.next_annotation_id = self.scene.next_annotation_id.saturating_add(1);
        let badge_number = (self.scene.annotations.len() as u32).saturating_add(1);

        let item = AnnotationItem {
            id,
            badge_number,
            kind: AnnotationKind::Line { start: start_doc, end: end_doc },
            stroke_width: self.default_stroke_width,
            scale: 1.0,
            color: self.default_color,
            comment: String::new(),
            group_id: None,
            has_comment_box: false,
            linked_to_overview: false,
        };
        self.commit_added_review_annotation(item, false, placement)
    }

    /// Shift-adds a straight line annotation into the newly created or currently selected annotation group.
    pub fn shift_add_line(&mut self, start_doc: Pos2, end_doc: Pos2) -> AnnotationId {
        self.scene.begin_shift_add_to_active_group();
        self.add_line(start_doc, end_doc)
    }

    /// Adds an arrow annotation in document coordinates, pushes `AddAnnotation` to history, and returns its `AnnotationId`.
    pub fn add_arrow(&mut self, start_doc: Pos2, end_doc: Pos2) -> AnnotationId {
        self.add_arrow_inner(start_doc, end_doc, ReferencePlacement::Standalone)
    }

    fn add_arrow_inner(
        &mut self,
        start_doc: Pos2,
        end_doc: Pos2,
        placement: ReferencePlacement,
    ) -> AnnotationId {
        let id = self.scene.next_annotation_id;
        self.scene.next_annotation_id = self.scene.next_annotation_id.saturating_add(1);
        let badge_number = (self.scene.annotations.len() as u32).saturating_add(1);

        let item = AnnotationItem {
            id,
            badge_number,
            kind: AnnotationKind::Arrow { start: start_doc, end: end_doc },
            stroke_width: self.default_stroke_width,
            scale: 1.0,
            color: self.default_color,
            comment: String::new(),
            group_id: None,
            has_comment_box: false,
            linked_to_overview: false,
        };
        self.commit_added_review_annotation(item, false, placement)
    }

    /// Shift-adds an arrow annotation into the newly created or currently selected annotation group.
    pub fn shift_add_arrow(&mut self, start_doc: Pos2, end_doc: Pos2) -> AnnotationId {
        self.scene.begin_shift_add_to_active_group();
        self.add_arrow(start_doc, end_doc)
    }

    /// Adds a Point of Interest (`[P1]`) marker at `position_doc`, pushes `AddAnnotation` to history, and returns its `AnnotationId`.
    pub fn add_point_of_interest(&mut self, position_doc: Pos2) -> AnnotationId {
        self.add_point_of_interest_inner(position_doc, ReferencePlacement::Standalone)
    }

    fn add_point_of_interest_inner(
        &mut self,
        position_doc: Pos2,
        placement: ReferencePlacement,
    ) -> AnnotationId {
        let id = self.scene.next_annotation_id;
        self.scene.next_annotation_id = self.scene.next_annotation_id.saturating_add(1);
        let badge_number = (self.scene.annotations.len() as u32).saturating_add(1);
        let poi_number = self.scene.next_poi_number();

        let item = AnnotationItem {
            id,
            badge_number,
            kind: AnnotationKind::PointOfInterest { position: position_doc, poi_number },
            stroke_width: self.default_stroke_width,
            scale: 1.0,
            color: self.default_color,
            comment: String::new(),
            group_id: None,
            has_comment_box: false,
            linked_to_overview: false,
        };
        self.commit_added_review_annotation(item, false, placement)
    }

    /// Shift-adds a Point of Interest (`[P1]`) marker into the newly created or currently selected annotation group.
    pub fn shift_add_point_of_interest(&mut self, position_doc: Pos2) -> AnnotationId {
        self.scene.begin_shift_add_to_active_group();
        self.add_point_of_interest(position_doc)
    }

    /// Adds a chronologically auto-incrementing Step Sequence (`[S1]`, `[S2]`...) badge at `position_doc`,
    /// pushes `AddAnnotation` to history, and returns its `AnnotationId`.
    pub fn add_step_sequence(&mut self, position_doc: Pos2) -> AnnotationId {
        self.add_step_sequence_inner(position_doc, ReferencePlacement::Standalone)
    }

    fn add_step_sequence_inner(
        &mut self,
        position_doc: Pos2,
        placement: ReferencePlacement,
    ) -> AnnotationId {
        let id = self.scene.next_annotation_id;
        self.scene.next_annotation_id = self.scene.next_annotation_id.saturating_add(1);
        let badge_number = (self.scene.annotations.len() as u32).saturating_add(1);
        let step_number = self.scene.next_step_sequence_number();

        let item = AnnotationItem {
            id,
            badge_number,
            kind: AnnotationKind::StepSequence { position: position_doc, step_number },
            stroke_width: self.default_stroke_width,
            scale: 1.0,
            color: self.default_color,
            comment: String::new(),
            group_id: None,
            has_comment_box: false,
            linked_to_overview: false,
        };
        self.commit_added_review_annotation(item, false, placement)
    }

    /// Shift-adds a Step Sequence (`[S1]`, `[S2]`...) badge into the newly created or currently selected annotation group.
    pub fn shift_add_step_sequence(&mut self, position_doc: Pos2) -> AnnotationId {
        self.scene.begin_shift_add_to_active_group();
        self.add_step_sequence(position_doc)
    }

    /// Adds a Status Stamp (`Checkmark`, `Warning`, or `Cross`) badge at `position_doc`,
    /// pushes `AddAnnotation` to history, and returns its `AnnotationId`.
    pub fn add_status_stamp(
        &mut self,
        position_doc: Pos2,
        stamp_kind: StatusStampKind,
    ) -> AnnotationId {
        let id = self.scene.next_annotation_id;
        self.scene.next_annotation_id = self.scene.next_annotation_id.saturating_add(1);
        let badge_number = (self.scene.annotations.len() as u32).saturating_add(1);
        let stamp_number = self.scene.next_status_stamp_number();

        let item = AnnotationItem {
            id,
            badge_number,
            kind: AnnotationKind::StatusStamp { position: position_doc, stamp_kind, stamp_number },
            stroke_width: self.default_stroke_width,
            scale: 1.0,
            color: stamp_kind.default_color(),
            comment: String::new(),
            group_id: None,
            has_comment_box: false,
            linked_to_overview: false,
        };
        self.commit_added_review_annotation(item, false, ReferencePlacement::Standalone)
    }

    /// Shift-adds a Status Stamp (`Checkmark`, `Warning`, or `Cross`) badge into the newly created or currently selected annotation group.
    pub fn shift_add_status_stamp(
        &mut self,
        position_doc: Pos2,
        stamp_kind: StatusStampKind,
    ) -> AnnotationId {
        self.scene.begin_shift_add_to_active_group();
        self.add_status_stamp(position_doc, stamp_kind)
    }

    /// Updates the `StatusStampKind` (`Checkmark`, `Warning`, or `Cross`) and semantic badge color
    /// of status stamp annotation `id` and records `UpdateStatusStampKind` on the undo stack.
    pub fn set_status_stamp_kind(&mut self, id: AnnotationId, new_kind: StatusStampKind) -> bool {
        let Some(item) = self.scene.annotations.iter_mut().find(|a| a.id == id) else {
            return false;
        };
        let old_color = item.color;
        let new_color = new_kind.default_color();
        let old_kind = match &mut item.kind {
            AnnotationKind::StatusStamp { stamp_kind, .. } => {
                if *stamp_kind == new_kind && old_color == new_color {
                    return false;
                }
                let prev = *stamp_kind;
                *stamp_kind = new_kind;
                prev
            }
            _ => return false,
        };
        item.color = new_color;
        self.history.push_executed(CanvasCommand::UpdateStatusStampKind {
            id,
            old_kind,
            new_kind,
            old_color,
            new_color,
        });
        self.is_dirty = !self.history.is_at_saved_state();
        true
    }

    /// Adds an on-canvas editable Text Callout (`[T1]`) at `origin_doc` with optional pointer `leader_target`
    /// and dynamic border wrapping.
    pub fn add_text_callout(
        &mut self,
        origin_doc: Pos2,
        initial_text: impl Into<String>,
        leader_target: Option<Pos2>,
    ) -> AnnotationId {
        self.add_text_callout_inner(
            origin_doc,
            initial_text.into(),
            leader_target,
            ReferencePlacement::Standalone,
        )
    }

    fn add_text_callout_inner(
        &mut self,
        origin_doc: Pos2,
        comment: String,
        leader_target: Option<Pos2>,
        placement: ReferencePlacement,
    ) -> AnnotationId {
        let id = self.scene.next_annotation_id;
        self.scene.next_annotation_id = self.scene.next_annotation_id.saturating_add(1);
        let badge_number = (self.scene.annotations.len() as u32).saturating_add(1);
        let callout_number = self.scene.next_text_callout_number();
        let rect = compute_text_callout_wrapped_rect(
            origin_doc,
            DEFAULT_TEXT_CALLOUT_MIN_SIZE,
            &comment,
            1.0,
        );

        let item = AnnotationItem {
            id,
            badge_number,
            kind: AnnotationKind::TextCallout { rect, leader_target, callout_number },
            stroke_width: self.default_stroke_width,
            scale: 1.0,
            color: self.default_color,
            comment,
            group_id: None,
            has_comment_box: false,
            linked_to_overview: false,
        };
        self.commit_added_review_annotation(
            item,
            placement == ReferencePlacement::Standalone,
            placement,
        )
    }

    /// Shift-adds a Text Callout (`[T1]`) into the newly created or currently selected annotation group.
    pub fn shift_add_text_callout(
        &mut self,
        origin_doc: Pos2,
        initial_text: impl Into<String>,
        leader_target: Option<Pos2>,
    ) -> AnnotationId {
        self.scene.begin_shift_add_to_active_group();
        self.add_text_callout(origin_doc, initial_text, leader_target)
    }

    /// Adds a non-destructive Redaction (`[R1]`, `[R2]`...) mask in document coordinates using default mode/block size.
    pub fn add_redaction(&mut self, start_doc: Pos2, end_doc: Pos2) -> AnnotationId {
        self.add_redaction_with_mode(
            start_doc,
            end_doc,
            self.default_redaction_mode,
            self.default_redaction_block_size,
        )
    }

    /// Adds a non-destructive Redaction (`[R1]`, `[R2]`...) mask with explicit `RedactionMode` and `block_size`.
    pub fn add_redaction_with_mode(
        &mut self,
        start_doc: Pos2,
        end_doc: Pos2,
        mode: RedactionMode,
        block_size: u32,
    ) -> AnnotationId {
        let id = self.scene.next_annotation_id;
        self.scene.next_annotation_id = self.scene.next_annotation_id.saturating_add(1);
        let index = self.scene.annotations.len();
        let badge_number = (index as u32).saturating_add(1);
        let redact_number = self.scene.next_redaction_number();
        let previous_selected_id = self.scene.selected_id;
        let rect = Rect::from_two_pos(start_doc, end_doc);
        let clamped_block = block_size.clamp(MIN_REDACTION_BLOCK_SIZE, MAX_REDACTION_BLOCK_SIZE);

        let item = AnnotationItem {
            id,
            badge_number,
            kind: AnnotationKind::Redaction {
                rect,
                mode,
                block_size: clamped_block,
                redact_number,
            },
            stroke_width: self.default_stroke_width,
            scale: 1.0,
            color: self.default_color,
            comment: String::new(),
            group_id: None,
            has_comment_box: false,
            linked_to_overview: false,
        };
        self.scene.pending_shift_group_target_id = None;
        self.scene.annotations.push(item.clone());
        self.scene.selected_id = Some(id);
        self.scene.selected_ids.clear();
        self.scene.selected_ids.insert(id);
        self.active_callout_editor_id = None;
        self.history.push_executed(CanvasCommand::AddAnnotation {
            item,
            index,
            previous_selected_id,
        });
        self.is_dirty = !self.history.is_at_saved_state();
        id
    }

    /// Resizes a rectangular, elliptical, text callout, or redaction annotation `id` to `new_rect` in document coordinates and records `ResizeAnnotation` on the undo stack.
    pub fn resize_redaction(&mut self, id: AnnotationId, new_rect: Rect) -> bool {
        let Some(item) = self.scene.annotations.iter_mut().find(|a| a.id == id) else {
            return false;
        };
        let old_rect = match &mut item.kind {
            AnnotationKind::Redaction { rect, .. }
            | AnnotationKind::Rectangle { rect }
            | AnnotationKind::Ellipse { rect }
            | AnnotationKind::TextCallout { rect, .. } => {
                let prev = *rect;
                if (prev.min - new_rect.min).length_sq() <= 1e-6
                    && (prev.max - new_rect.max).length_sq() <= 1e-6
                {
                    return false;
                }
                *rect = new_rect;
                prev
            }
            _ => return false,
        };
        self.history.push_executed(CanvasCommand::ResizeAnnotation { id, old_rect, new_rect });
        self.is_dirty = !self.history.is_at_saved_state();
        true
    }

    /// Resizes any box-bounded annotation (`Rectangle`, `Ellipse`, `TextCallout`, `Redaction`) to `new_rect`
    /// in document coordinates and records `CanvasCommand::ResizeAnnotation`.
    pub fn resize_annotation(&mut self, id: AnnotationId, new_rect: Rect) -> bool {
        self.resize_redaction(id, new_rect)
    }

    /// Reshapes a `Line` or `Arrow` annotation `id` to `(new_start, new_end)` in document coordinates
    /// and records `CanvasCommand::ReshapeSegment` on the undo stack.
    pub fn reshape_segment(&mut self, id: AnnotationId, new_start: Pos2, new_end: Pos2) -> bool {
        let Some(item) = self.scene.annotations.iter_mut().find(|a| a.id == id) else {
            return false;
        };
        let (old_start, old_end) = match &mut item.kind {
            AnnotationKind::Line { start, end } | AnnotationKind::Arrow { start, end } => {
                let prev_s = *start;
                let prev_e = *end;
                if (prev_s - new_start).length_sq() <= 1e-6
                    && (prev_e - new_end).length_sq() <= 1e-6
                {
                    return false;
                }
                *start = new_start;
                *end = new_end;
                (prev_s, prev_e)
            }
            _ => return false,
        };
        self.history.push_executed(CanvasCommand::ReshapeSegment {
            id,
            old_start,
            old_end,
            new_start,
            new_end,
        });
        self.is_dirty = !self.history.is_at_saved_state();
        true
    }

    /// Scales annotation `id` to `new_scale` (`0.25..=4.0`) and records `CanvasCommand::UpdateStyle`.
    pub fn scale_annotation(&mut self, id: AnnotationId, new_scale: f32) -> bool {
        let Some(item) = self.scene.annotations.iter().find(|a| a.id == id) else {
            return false;
        };
        let clamped_scale = new_scale.clamp(0.25, 4.0);
        self.update_annotation_style(id, item.color, item.stroke_width, clamped_scale)
    }

    /// Updates the `RedactionMode` (`Pixelate` or `Blackout`) and `block_size` of redaction annotation `id`
    /// and records `UpdateRedactionMode` on the undo stack.
    pub fn set_redaction_mode(
        &mut self,
        id: AnnotationId,
        new_mode: RedactionMode,
        new_block_size: u32,
    ) -> bool {
        let clamped_block =
            new_block_size.clamp(MIN_REDACTION_BLOCK_SIZE, MAX_REDACTION_BLOCK_SIZE);
        let Some(item) = self.scene.annotations.iter_mut().find(|a| a.id == id) else {
            return false;
        };
        let (old_mode, old_block_size) = match &mut item.kind {
            AnnotationKind::Redaction { mode, block_size, .. } => {
                if *mode == new_mode && *block_size == clamped_block {
                    return false;
                }
                let prev_m = *mode;
                let prev_b = *block_size;
                *mode = new_mode;
                *block_size = clamped_block;
                (prev_m, prev_b)
            }
            _ => return false,
        };
        self.history.push_executed(CanvasCommand::UpdateRedactionMode {
            id,
            old_mode,
            new_mode,
            old_block_size,
            new_block_size: clamped_block,
        });
        self.is_dirty = !self.history.is_at_saved_state();
        true
    }

    /// Hit-tests whether `screen_pos` is over one of the 8 resize handles of the currently selected `Redaction` annotation.
    pub fn hit_test_selected_redaction_handle(
        &self,
        screen_pos: Pos2,
        viewport_rect: Rect,
        handle_slop: f32,
    ) -> Option<(AnnotationId, RedactionResizeHandle, Rect)> {
        let sel_id = self.scene.selected_id?;
        let item = self.scene.annotations.iter().find(|a| a.id == sel_id)?;
        if let AnnotationKind::Redaction { rect, .. } = item.kind {
            let p_min = self.viewport.doc_to_screen(rect.min, viewport_rect);
            let p_max = self.viewport.doc_to_screen(rect.max, viewport_rect);
            let screen_rect = Rect::from_two_pos(p_min, p_max);
            if let Some(handle) =
                hit_test_redaction_resize_handle(screen_rect, screen_pos, handle_slop)
            {
                return Some((sel_id, handle, rect));
            }
        }
        None
    }

    /// Hit-tests whether `screen_pos` is over one of the 8 interactive resize/scale handles of the
    /// currently selected canvas annotation.
    pub fn hit_test_selected_resize_handle(
        &self,
        screen_pos: Pos2,
        viewport_rect: Rect,
        handle_slop: f32,
    ) -> Option<(AnnotationId, RedactionResizeHandle, Rect)> {
        let sel_id = self.scene.selected_id?;
        let item = self.scene.annotations.iter().find(|a| a.id == sel_id)?;
        let handle_screen_rect = annotation_handle_screen_rect(item, &self.viewport, viewport_rect);
        if let AnnotationKind::Line { start, end } | AnnotationKind::Arrow { start, end } =
            item.kind
        {
            let s_start = self.viewport.doc_to_screen(start, viewport_rect);
            let s_end = self.viewport.doc_to_screen(end, viewport_rect);
            let reach = (REDACTION_HANDLE_HALF_SIZE + handle_slop.max(0.0)).max(4.0);
            let start_dist_sq = (screen_pos - s_start).length_sq();
            let end_dist_sq = (screen_pos - s_end).length_sq();
            if start_dist_sq <= reach * reach && start_dist_sq <= end_dist_sq {
                return Some((
                    sel_id,
                    RedactionResizeHandle::TopLeft,
                    Rect::from_two_pos(start, end),
                ));
            } else if end_dist_sq <= reach * reach {
                return Some((
                    sel_id,
                    RedactionResizeHandle::BottomRight,
                    Rect::from_two_pos(start, end),
                ));
            }
        }
        if let Some(handle) =
            hit_test_redaction_resize_handle(handle_screen_rect, screen_pos, handle_slop)
        {
            let doc_rect = match item.kind {
                AnnotationKind::Rectangle { rect }
                | AnnotationKind::Ellipse { rect }
                | AnnotationKind::TextCallout { rect, .. }
                | AnnotationKind::Redaction { rect, .. } => rect,
                AnnotationKind::Line { start, end } | AnnotationKind::Arrow { start, end } => {
                    Rect::from_two_pos(start, end)
                }
                AnnotationKind::PointOfInterest { .. }
                | AnnotationKind::StepSequence { .. }
                | AnnotationKind::StatusStamp { .. } => {
                    let doc_min =
                        self.viewport.screen_to_doc(handle_screen_rect.min, viewport_rect);
                    let doc_max =
                        self.viewport.screen_to_doc(handle_screen_rect.max, viewport_rect);
                    Rect::from_two_pos(doc_min, doc_max)
                }
            };
            return Some((sel_id, handle, doc_rect));
        }
        None
    }

    /// Hit-tests whether `screen_pos` is over one of the 8 interactive resize handles of the
    /// currently selected movable pasted image layer.
    pub fn hit_test_selected_pasted_layer_handle(
        &self,
        screen_pos: Pos2,
        viewport_rect: Rect,
        handle_slop: f32,
    ) -> Option<(AnnotationId, RedactionResizeHandle, Rect)> {
        let layer_id = self.raster.selected_pasted_layer_id?;
        let layer = self.raster.pasted_layers.iter().find(|l| l.id == layer_id)?;
        let p_min = self.viewport.doc_to_screen(layer.rect.min, viewport_rect);
        let p_max = self.viewport.doc_to_screen(layer.rect.max, viewport_rect);
        let screen_rect = Rect::from_two_pos(p_min, p_max);
        hit_test_redaction_resize_handle(screen_rect, screen_pos, handle_slop)
            .map(|handle| (layer_id, handle, layer.rect))
    }

    /// Sets or clears the optional pointer leader target on a `TextCallout` annotation.
    pub fn set_text_callout_leader(
        &mut self,
        id: AnnotationId,
        new_leader_target: Option<Pos2>,
    ) -> bool {
        let Some(item) = self.scene.annotations.iter_mut().find(|a| a.id == id) else {
            return false;
        };
        if let AnnotationKind::TextCallout { leader_target, .. } = &mut item.kind
            && *leader_target != new_leader_target
        {
            *leader_target = new_leader_target;
            self.is_dirty = true;
            return true;
        }
        false
    }

    /// Deletes the movable pasted image layer with `target_id` and records `DeletePastedImageLayer` on the undo stack.
    pub fn delete_pasted_layer_by_id(&mut self, target_id: AnnotationId) -> bool {
        self.cancel_active_drag();
        let Some(index) = self.raster.pasted_layers.iter().position(|l| l.id == target_id) else {
            return false;
        };
        let previous_selected_layer_id = self.raster.selected_pasted_layer_id;
        let removed_layer = self.raster.pasted_layers.remove(index);
        if self.raster.selected_pasted_layer_id == Some(target_id) {
            self.raster.selected_pasted_layer_id = None;
        }
        if self.scene.hovered_id == Some(target_id) {
            self.scene.hovered_id = None;
        }
        if self
            .context_menu
            .as_ref()
            .is_some_and(|m| m.target == CanvasContextMenuTarget::PastedImageLayer(target_id))
        {
            self.context_menu = None;
        }
        self.raster.texture_handle = None;
        self.record_pasted_layer_edit(
            CanvasCommand::DeletePastedImageLayer {
                layer: removed_layer,
                index,
                previous_selected_layer_id,
            },
            self.canvas_bounds(),
        );
        true
    }

    /// Deletes the currently selected annotation or movable pasted image layer.
    pub fn delete_selected(&mut self) -> bool {
        if let Some(target_id) = self.scene.selected_id {
            return self.delete_annotation_by_id(target_id);
        }
        if let Some(layer_id) = self.raster.selected_pasted_layer_id {
            return self.delete_pasted_layer_by_id(layer_id);
        }
        false
    }

    /// Reorders movable pasted image layer `id` to `to_index` and records `CanvasCommand::ReorderAnnotation`.
    pub fn reorder_pasted_layer(&mut self, id: AnnotationId, to_index: usize) -> bool {
        self.cancel_active_drag();
        let Some(from_index) = self.raster.pasted_layers.iter().position(|l| l.id == id) else {
            return false;
        };
        let clamped_to = to_index.min(self.raster.pasted_layers.len().saturating_sub(1));
        if from_index == clamped_to {
            return false;
        }
        let layer = self.raster.pasted_layers.remove(from_index);
        self.raster.pasted_layers.insert(clamped_to, layer);
        self.raster.texture_handle = None;
        let bounds = self.canvas_bounds();
        self.history.push_executed(CanvasCommand::WithCanvasBounds {
            command: Box::new(CanvasCommand::ReorderAnnotation {
                id,
                from_index,
                to_index: clamped_to,
            }),
            before: bounds,
            after: bounds,
        });
        self.is_dirty = !self.history.is_at_saved_state();
        true
    }

    /// Moves the currently selected pasted image layer or annotation one step forward in z-order.
    pub fn bring_forward(&mut self) -> bool {
        if let Some(layer_id) = self.raster.selected_pasted_layer_id {
            let Some(idx) = self.raster.pasted_layers.iter().position(|l| l.id == layer_id) else {
                return false;
            };
            let next_idx = (idx + 1).min(self.raster.pasted_layers.len().saturating_sub(1));
            return self.reorder_pasted_layer(layer_id, next_idx);
        }
        if let Some(ann_id) = self.scene.selected_id {
            let Some(idx) = self.scene.annotations.iter().position(|a| a.id == ann_id) else {
                return false;
            };
            let next_idx = (idx + 1).min(self.scene.annotations.len().saturating_sub(1));
            return self.reorder_annotation(ann_id, next_idx);
        }
        false
    }

    /// Alias for `bring_forward` (`Move Forward`).
    pub fn move_forward(&mut self) -> bool {
        self.bring_forward()
    }

    /// Moves the currently selected pasted image layer or annotation one step backward in z-order.
    pub fn send_backward(&mut self) -> bool {
        if let Some(layer_id) = self.raster.selected_pasted_layer_id {
            let Some(idx) = self.raster.pasted_layers.iter().position(|l| l.id == layer_id) else {
                return false;
            };
            let prev_idx = idx.saturating_sub(1);
            return self.reorder_pasted_layer(layer_id, prev_idx);
        }
        if let Some(ann_id) = self.scene.selected_id {
            let Some(idx) = self.scene.annotations.iter().position(|a| a.id == ann_id) else {
                return false;
            };
            let prev_idx = idx.saturating_sub(1);
            return self.reorder_annotation(ann_id, prev_idx);
        }
        false
    }

    /// Alias for `send_backward` (`Move Backward`).
    pub fn move_backward(&mut self) -> bool {
        self.send_backward()
    }

    /// Moves the currently selected pasted image layer or annotation to the front (topmost) of z-order.
    pub fn bring_to_front(&mut self) -> bool {
        if let Some(layer_id) = self.raster.selected_pasted_layer_id {
            let top_idx = self.raster.pasted_layers.len().saturating_sub(1);
            return self.reorder_pasted_layer(layer_id, top_idx);
        }
        if let Some(ann_id) = self.scene.selected_id {
            let top_idx = self.scene.annotations.len().saturating_sub(1);
            return self.reorder_annotation(ann_id, top_idx);
        }
        false
    }

    /// Alias for `bring_to_front` (`Move to Front`).
    pub fn move_to_front(&mut self) -> bool {
        self.bring_to_front()
    }

    /// Moves the currently selected pasted image layer or annotation to the back (bottommost) of z-order.
    pub fn send_to_back(&mut self) -> bool {
        if let Some(layer_id) = self.raster.selected_pasted_layer_id {
            return self.reorder_pasted_layer(layer_id, 0);
        }
        if let Some(ann_id) = self.scene.selected_id {
            return self.reorder_annotation(ann_id, 0);
        }
        false
    }

    /// Alias for `send_to_back` (`Move to Back`).
    pub fn move_to_back(&mut self) -> bool {
        self.send_to_back()
    }

    /// Clears all annotations from the canvas and records `ClearAnnotations` on the undo stack.
    pub fn clear_annotations(&mut self) -> bool {
        self.cancel_active_drag();
        self.context_menu = None;
        if self.scene.annotations.is_empty() {
            return false;
        }
        let removed_items = std::mem::take(&mut self.scene.annotations);
        let previous_selected_id = self.scene.selected_id;
        self.scene.selected_id = None;
        self.scene.selected_ids.clear();
        self.scene.pending_shift_group_target_id = None;
        self.active_comment_target_id = None;
        self.scene.hovered_id = None;
        self.active_callout_editor_id = None;
        let targets: Vec<_> =
            removed_items.iter().map(|item| CanvasContextMenuTarget::Annotation(item.id)).collect();
        let command = CanvasCommand::ClearAnnotations { removed_items, previous_selected_id };
        let command = self.retire_comment_targets(command, &targets);
        self.history.push_executed(command);
        self.is_dirty = !self.history.is_at_saved_state();
        true
    }

    /// Selects `id` (replacing the current selection when `additive == false`, or Shift-adding
    /// `id` into the newly created or currently selected annotation group when `additive == true`).
    pub fn select_annotation(&mut self, id: AnnotationId, additive: bool) -> bool {
        let Some(target_kind_is_redaction) = self
            .scene
            .annotations
            .iter()
            .find(|a| a.id == id)
            .map(|a| matches!(a.kind, AnnotationKind::Redaction { .. }))
        else {
            return false;
        };
        self.raster.selected_pasted_layer_id = None;
        self.selection_rect_doc = None;

        if !additive || target_kind_is_redaction {
            self.scene.selected_ids.clear();
            for member_id in self.scene.group_members(id) {
                self.scene.selected_ids.insert(member_id);
            }
            self.scene.selected_id = Some(id);
            return true;
        }

        let mut candidate_ids: Vec<AnnotationId> = Vec::new();
        if let Some(prev) = self.scene.selected_id
            && self
                .scene
                .annotations
                .iter()
                .any(|a| a.id == prev && !matches!(a.kind, AnnotationKind::Redaction { .. }))
        {
            candidate_ids.push(prev);
        }
        for &sel_id in &self.scene.selected_ids {
            if !candidate_ids.contains(&sel_id)
                && self
                    .scene
                    .annotations
                    .iter()
                    .any(|a| a.id == sel_id && !matches!(a.kind, AnnotationKind::Redaction { .. }))
            {
                candidate_ids.push(sel_id);
            }
        }

        if candidate_ids.is_empty() {
            self.scene.selected_ids.clear();
            for member_id in self.scene.group_members(id) {
                self.scene.selected_ids.insert(member_id);
            }
            self.scene.selected_id = Some(id);
            return true;
        }

        if !candidate_ids.contains(&id) {
            candidate_ids.push(id);
        }

        if candidate_ids.len() >= 2 {
            let _ = self.group_annotations(&candidate_ids);
            self.scene.selected_id = Some(id);
            self.scene.selected_ids.insert(id);
        } else {
            self.scene.selected_ids.clear();
            for member_id in self.scene.group_members(id) {
                self.scene.selected_ids.insert(member_id);
            }
            self.scene.selected_id = Some(id);
        }
        true
    }

    /// Shift-adds an existing review-eligible annotation `id` into the newly created or currently selected
    /// annotation group, consolidating comments and recording a reversible history command.
    pub fn shift_add_annotation_to_group(&mut self, id: AnnotationId) -> Option<AnnotationId> {
        let target_gid = self.scene.active_group_target_id()?;
        let is_eligible = self
            .scene
            .annotations
            .iter()
            .any(|a| a.id == id && !matches!(a.kind, AnnotationKind::Redaction { .. }));
        if !is_eligible {
            return None;
        }
        let gid = self.group_annotations(&[target_gid, id])?;
        self.scene.selected_id = Some(id);
        self.scene.selected_ids.insert(id);
        Some(gid)
    }

    /// Toggles or adds `id` in the multi-component selection / group (`Shift+click`).
    pub fn toggle_select_annotation(&mut self, id: AnnotationId) -> bool {
        let is_eligible = self
            .scene
            .annotations
            .iter()
            .any(|a| a.id == id && !matches!(a.kind, AnnotationKind::Redaction { .. }));
        if !is_eligible {
            return false;
        }
        self.select_annotation(id, true)
    }

    /// Translates annotation `id` by `delta_doc` in document coordinates and records `MoveAnnotation` on the undo stack.
    pub fn translate_annotation(&mut self, id: AnnotationId, delta_doc: Vec2) -> bool {
        if delta_doc.length_sq() <= 1e-6 || !delta_doc.is_finite() {
            return false;
        }
        let Some(item) = self.scene.annotations.iter_mut().find(|a| a.id == id) else {
            return false;
        };
        item.translate_in_document(delta_doc);
        self.history.push_executed(CanvasCommand::MoveAnnotation { id, delta_doc });
        self.is_dirty = !self.history.is_at_saved_state();
        true
    }

    /// Updates the review comment on annotation `id` (and all members of its shared comment group if grouped,
    /// dynamically wrapping the border if any affected annotation is a `TextCallout`)
    /// and records `EditComment` on the undo stack.
    pub fn update_annotation_comment(
        &mut self,
        id: AnnotationId,
        new_comment: impl Into<String>,
    ) -> bool {
        let new_comment = new_comment.into();
        if let Some(mut note) = self.attached_comment(id).cloned() {
            note.text = new_comment;
            return self.change_attached_comment(id, Some(note));
        }
        let Some((old_comment, group_id)) = self
            .scene
            .annotations
            .iter()
            .find(|a| a.id == id)
            .map(|a| (a.comment.clone(), a.group_id))
        else {
            return false;
        };
        if old_comment == new_comment {
            return false;
        }
        for item in &mut self.scene.annotations {
            if item.id == id || (group_id.is_some() && item.group_id == group_id) {
                item.comment = new_comment.clone();
                let scale = item.scale;
                if let AnnotationKind::TextCallout { rect, .. } = &mut item.kind {
                    *rect = compute_text_callout_wrapped_rect(
                        rect.min,
                        rect.size(),
                        &item.comment,
                        scale,
                    );
                }
            }
        }
        self.history.push_executed(CanvasCommand::EditComment { id, old_comment, new_comment });
        self.is_dirty = !self.history.is_at_saved_state();
        true
    }

    /// Updates color, stroke width, and scale on annotation `id` and records `UpdateStyle` on the undo stack.
    pub fn update_annotation_style(
        &mut self,
        id: AnnotationId,
        new_color: Color32,
        new_stroke_width: f32,
        new_scale: f32,
    ) -> bool {
        let clamped_stroke = new_stroke_width.max(0.5);
        let clamped_scale = new_scale.max(0.1);
        let Some(item) = self.scene.annotations.iter_mut().find(|a| a.id == id) else {
            return false;
        };
        if item.color == new_color
            && (item.stroke_width - clamped_stroke).abs() <= 1e-5
            && (item.scale - clamped_scale).abs() <= 1e-5
        {
            return false;
        }
        let old_color = item.color;
        let old_stroke_width = item.stroke_width;
        let old_scale = item.scale;
        item.color = new_color;
        item.stroke_width = clamped_stroke;
        item.scale = clamped_scale;
        if let AnnotationKind::TextCallout { rect, .. } = &mut item.kind {
            *rect = compute_text_callout_wrapped_rect(
                rect.min,
                rect.size(),
                &item.comment,
                clamped_scale,
            );
        }
        self.history.push_executed(CanvasCommand::UpdateStyle {
            id,
            old_color,
            new_color,
            old_stroke_width,
            new_stroke_width: clamped_stroke,
            old_scale,
            new_scale: clamped_scale,
        });
        self.is_dirty = !self.history.is_at_saved_state();
        true
    }

    /// Synchronizes canvas state with a dispatched `TopBarCommand`.
    pub fn apply_topbar_command(&mut self, cmd: &TopBarCommand, viewport_rect: Rect) -> bool {
        match cmd {
            TopBarCommand::Undo => self.undo(),
            TopBarCommand::Redo => self.redo(),
            TopBarCommand::ZoomIn => {
                let target = CanvasViewport::clamp_zoom(self.viewport.zoom + 0.25);
                let (new_z, new_pan) =
                    self.viewport.zoom_toward(viewport_rect, target, viewport_rect.center());
                self.viewport.zoom = new_z;
                self.viewport.pan_offset = new_pan;
                true
            }
            TopBarCommand::ZoomOut => {
                let target = CanvasViewport::clamp_zoom(self.viewport.zoom - 0.25);
                let (new_z, new_pan) =
                    self.viewport.zoom_toward(viewport_rect, target, viewport_rect.center());
                self.viewport.zoom = new_z;
                self.viewport.pan_offset = new_pan;
                true
            }
            TopBarCommand::ResetZoom => {
                self.viewport.reset_view();
                true
            }
            TopBarCommand::FitToWindow => {
                self.viewport.fit_to_viewport(viewport_rect, 24.0);
                true
            }
            TopBarCommand::DeleteSelected => self.delete_selected(),
            TopBarCommand::MergePastedImageIntoBase => self
                .raster
                .selected_pasted_layer_id
                .is_some_and(|id| self.merge_pasted_image_into_base(id)),
            TopBarCommand::ClearAnnotations => self.clear_annotations(),
            TopBarCommand::BringForward => {
                self.context_menu = None;
                self.bring_forward()
            }
            TopBarCommand::SendBackward => {
                self.context_menu = None;
                self.send_backward()
            }
            TopBarCommand::BringToFront => {
                self.context_menu = None;
                self.bring_to_front()
            }
            TopBarCommand::SendToBack => {
                self.context_menu = None;
                self.send_to_back()
            }
            TopBarCommand::GroupSelected => self.group_selected_annotations().is_some(),
            TopBarCommand::UngroupSelected => self.ungroup_selected_annotations(),
            TopBarCommand::SaveDocument | TopBarCommand::SaveDocumentAs => {
                self.cancel_active_drag();
                let doc_name = if self.document_name.trim().is_empty() {
                    DEFAULT_CAPTURE_DOCUMENT_NAME.to_owned()
                } else {
                    self.document_name.clone()
                };
                if let Ok(bytes) = self.export_smart_png(&doc_name, false) {
                    self.last_saved_smart_png = Some(bytes);
                }
                // Serialization alone is not a save. Only ExportCoordinator marks disk writes saved.
                true
            }
            TopBarCommand::ExportMarkdownManifest => {
                self.cancel_active_drag();
                let _ = self.export_markdown_manifest();
                true
            }
            TopBarCommand::OpenDocument => {
                self.cancel_active_drag();
                if let Some(saved_bytes) = self.last_saved_smart_png.clone() {
                    self.import_smart_png(&saved_bytes).is_ok()
                } else {
                    false
                }
            }
            TopBarCommand::NewBlankSketchpad => {
                self.init_blank_sketchpad(Some(viewport_rect));
                true
            }
            TopBarCommand::NewCapture => {
                self.review_workspace = None;
                self.cancel_active_drag();
                self.scene.clear();
                self.overview_notes.clear();
                self.document_name = DEFAULT_CAPTURE_DOCUMENT_NAME.to_owned();
                self.is_blank_sketchpad = false;
                self.history.clear();
                self.scene.selected_id = None;
                self.scene.selected_ids.clear();
                self.scene.hovered_id = None;
                self.active_callout_editor_id = None;
                self.selection_rect_doc = None;
                self.drag_mode = None;
                self.last_saved_smart_png = None;
                self.last_exported_manifest = None;
                self.voice_memos.clear();
                self.next_voice_memo_id = 1;
                self.raster.pasted_layers.clear();
                self.raster.selected_pasted_layer_id = None;
                self.context_menu = None;
                self.sync_auto_canvas_bounds();
                self.viewport.reset_view();
                self.is_dirty = false;
                true
            }
            TopBarCommand::SelectTool(tool) => {
                self.cancel_active_drag();
                match tool {
                    CanvasTool::Crop => {
                        self.active_crop_subtool = CropSubTool::RectangularCrop;
                    }
                    CanvasTool::CutVertical => {
                        self.active_crop_subtool = CropSubTool::CutVertical;
                    }
                    CanvasTool::CutHorizontal => {
                        self.active_crop_subtool = CropSubTool::CutHorizontal;
                    }
                    _ => {}
                }
                true
            }
            _ => false,
        }
    }

    /// Adds a 16kHz mono PCM16 voice memo clip to this canvas and returns its assigned `VoiceMemoId`.
    pub fn add_voice_memo_pcm16(
        &mut self,
        annotation_id: Option<AnnotationId>,
        samples_i16: Vec<i16>,
    ) -> Result<VoiceMemoId, VoiceMemoError> {
        let id = self.next_voice_memo_id.max(1);
        let title = match annotation_id {
            Some(ann_id) => format!("Voice Memo #{id} (Note #{ann_id})"),
            None => format!("Voice Memo #{id}"),
        };
        let mp3_bytes = crate::audio::encode_mp3_speech_16k_mono_32kbps(
            &samples_i16,
            DEFAULT_VOICE_SAMPLE_RATE,
            DEFAULT_VOICE_CHANNELS,
        )?;
        let clip = VoiceMemoClip::from_mp3_bytes(id, title, annotation_id, &mp3_bytes)?;
        self.next_voice_memo_id = id.saturating_add(1);
        self.voice_memos.push(clip);
        self.is_dirty = true;
        Ok(id)
    }

    /// Deletes the voice memo clip with `memo_id` from this canvas.
    pub fn delete_voice_memo_by_id(&mut self, memo_id: VoiceMemoId) -> bool {
        let before = self.voice_memos.len();
        self.voice_memos.retain(|m| m.id != memo_id);
        let removed = self.voice_memos.len() != before;
        if removed {
            self.is_dirty = true;
        }
        removed
    }

    /// Builds the structured AI Markdown manifest for this `CanvasState`.
    pub fn build_markdown_manifest(&self) -> crate::manifest::StructuredMarkdownManifest {
        let mut config = crate::manifest::ManifestExportConfig::for_target_png(&self.document_name);
        config.bypass_when_notes_empty = self.bypass_empty_manifest_notes;
        crate::manifest::build_structured_markdown_manifest(self, &config)
    }

    /// Exports the structured AI Markdown manifest in memory, honoring `self.bypass_empty_manifest_notes`,
    /// and stores the outcome in `self.last_exported_manifest`.
    pub fn export_markdown_manifest(&mut self) -> crate::manifest::ManifestExportOutcome {
        let bypass = self.bypass_empty_manifest_notes;
        crate::smart_png::ExportCoordinator::export_markdown_manifest(self, bypass)
    }

    /// Exports the structured AI Markdown manifest to `md_path` on disk, bypassing file creation
    /// when `self.bypass_empty_manifest_notes` is `true` and all notes are empty.
    pub fn export_markdown_manifest_to_file(
        &mut self,
        md_path: &std::path::Path,
    ) -> std::io::Result<crate::manifest::ManifestExportOutcome> {
        let bypass = self.bypass_empty_manifest_notes;
        crate::smart_png::ExportCoordinator::export_markdown_manifest_to_file(self, md_path, bypass)
    }

    /// Exports the current `CanvasState` into a Smart PNG byte stream,
    /// baking active `Redaction` masks into the visible `IDAT` export bitmap while leaving
    /// `self.raster.image_data` untouched in memory.
    pub fn export_smart_png(
        &self,
        document_name: &str,
        sanitize_for_sharing: bool,
    ) -> Result<Vec<u8>, crate::smart_png::SmartPngError> {
        self.export_smart_png_for_target(document_name, document_name, sanitize_for_sharing)
    }

    /// Shared exporter with separate display metadata and a stable artifact link target.
    pub(crate) fn export_smart_png_for_target(
        &self,
        document_name: &str,
        artifact_target: &str,
        sanitize_for_sharing: bool,
    ) -> Result<Vec<u8>, crate::smart_png::SmartPngError> {
        let union_rect = self.raster.compute_auto_canvas_union_rect();
        if union_rect.min.to_vec2().length_sq() > 1e-6
            || (union_rect.size() - self.viewport.image_size).length_sq() > 1e-6
        {
            let mut aligned = self.clone();
            aligned.sync_auto_canvas_bounds();
            return aligned.export_smart_png_aligned(
                document_name,
                artifact_target,
                sanitize_for_sharing,
            );
        }
        self.export_smart_png_aligned(document_name, artifact_target, sanitize_for_sharing)
    }

    fn export_smart_png_aligned(
        &self,
        document_name: &str,
        artifact_target: &str,
        sanitize_for_sharing: bool,
    ) -> Result<Vec<u8>, crate::smart_png::SmartPngError> {
        let normalized_name = crate::smart_png::ensure_standard_png_filename(document_name);
        let metadata = crate::smart_png::SmartPngMetadata::from_canvas(
            self,
            &normalized_name,
            !sanitize_for_sharing,
        )?;
        let mut view = self.clone();
        view.document_name = normalized_name;
        let target = crate::smart_png::ensure_standard_png_filename(artifact_target);
        let manifest_md = crate::smart_png::build_smart_png_manifest(&view, &target);
        let baked_export_image = self.raster.bake_redacted_image_aligned(&self.scene.annotations);
        crate::smart_png::serialize_smart_png(
            &baked_export_image,
            &metadata,
            &manifest_md,
            sanitize_for_sharing,
        )
    }

    /// Exports the current `CanvasState` to a single self-contained `.png` file on disk,
    /// updating `last_saved_smart_png`, `history.mark_saved()`, and `is_dirty = false`.
    pub fn export_smart_png_to_file(
        &mut self,
        png_path: &std::path::Path,
        sanitize_for_sharing: bool,
    ) -> Result<crate::smart_png::SmartPngContainerReceipt, crate::smart_png::SmartPngError> {
        crate::smart_png::ExportCoordinator::export_smart_png_to_file(
            self,
            png_path,
            sanitize_for_sharing,
        )
    }

    /// Exports the current `CanvasState` to `png_path` on disk (and optionally writes the structured
    /// AI Markdown manifest to `md_path`), then runs the configured `QuickSnipClipboard=path|image|both`
    /// auto-copy-on-save pipeline.
    pub fn export_smart_png_with_auto_copy(
        &mut self,
        png_path: &std::path::Path,
        md_path: Option<&std::path::Path>,
        config: &crate::config::SoulSnipConfig,
        clipboard: &mut crate::clipboard::ClipboardPipeline,
        sanitize_for_sharing: bool,
    ) -> Result<
        (crate::smart_png::SmartPngContainerReceipt, Option<crate::clipboard::ClipboardReceipt>),
        crate::smart_png::SmartPngError,
    > {
        crate::smart_png::ExportCoordinator::export_smart_png_with_auto_copy(
            self,
            png_path,
            md_path,
            config,
            clipboard,
            sanitize_for_sharing,
        )
    }

    /// Imports a Smart PNG byte stream into this `CanvasState`, restoring the raster bitmap,
    /// vector annotations, view state, and resetting the undo history.
    pub fn import_smart_png(
        &mut self,
        raw_png: &[u8],
    ) -> Result<crate::smart_png::SmartPngDocument, crate::smart_png::SmartPngError> {
        let doc = crate::smart_png::parse_smart_png(raw_png)?;
        // A rejected nested image or metadata record must leave the open document intact.
        let mut imported = self.clone();
        imported.review_workspace = None;
        imported.raster.image_data = doc.image.clone();
        imported.raster.texture_handle = None;
        doc.metadata.apply_to_canvas(&mut imported)?;
        imported.last_saved_smart_png = Some(raw_png.to_vec());
        *self = imported;
        Ok(doc)
    }

    /// Imports a Smart PNG container from `png_path` on disk and restores the complete editable
    /// workspace state onto `self`.
    pub fn import_smart_png_from_file(
        &mut self,
        png_path: &std::path::Path,
    ) -> Result<crate::smart_png::SmartPngDocument, crate::smart_png::SmartPngError> {
        if let Some(loaded) = crate::review_documents::open_managed(png_path)? {
            let document = crate::smart_png::parse_smart_png(
                &loaded.export_smart_png(&loaded.document_name, false)?,
            )?;
            *self = loaded;
            return Ok(document);
        }
        let doc = crate::smart_png::import_smart_png_from_path(self, png_path)?;
        self.last_saved_path = Some(crate::config::strip_verbatim_prefix(png_path));
        Ok(doc)
    }

    /// Loads a newly captured or cropped `ColorImage` onto the canvas, resetting annotations,
    /// history, and voice memos while invalidating the cached GPU texture handle.
    pub fn load_captured_image(&mut self, image: ColorImage, fit_viewport: Option<Rect>) {
        self.review_workspace = None;
        let w = image.size[0].max(1) as f32;
        let h = image.size[1].max(1) as f32;
        self.viewport.image_size = vec2(w, h);
        self.raster.base_image_data = image.clone();
        self.raster.base_image_offset = Pos2::ZERO;
        self.raster.image_data = image;
        self.raster.texture_handle = None;
        self.scene.clear();
        self.overview_notes.clear();
        self.document_name = DEFAULT_CAPTURE_DOCUMENT_NAME.to_owned();
        self.is_blank_sketchpad = false;
        self.reset_document_edits();
        self.raster.pasted_layers.clear();
        self.raster.selected_pasted_layer_id = None;
        if let Some(vp) = fit_viewport {
            self.viewport.fit_to_viewport(vp, 24.0);
        } else {
            self.viewport.reset_view();
        }
        self.is_dirty = false;
    }
}

#[cfg(test)]
#[path = "canvas_comment_cards_tests.rs"]
mod comment_card_tests;

#[cfg(test)]
#[path = "canvas_tests.rs"]
mod tests;
