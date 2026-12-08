//! Procedural annotation geometry, text wrapping, screen bounds, and hit-testing.

use egui::{Color32, Pos2, Rect, Vec2, vec2};

use super::{
    AnnotationItem, AnnotationKind, ArrowScreenGeometry, CalloutLeaderScreenGeometry,
    CanvasContextMenuState, CanvasContextMenuTarget, CanvasViewport,
    DEFAULT_CONTEXT_MENU_MIN_WIDTH_PX, DEFAULT_CONTEXT_MENU_ROW_HEIGHT_PX, DEFAULT_POI_RADIUS,
    DEFAULT_STATUS_STAMP_RADIUS, DEFAULT_STEP_BADGE_RADIUS, DEFAULT_TEXT_CALLOUT_FONT_SIZE,
    DEFAULT_TEXT_CALLOUT_MAX_WIDTH, DEFAULT_TEXT_CALLOUT_MIN_SIZE, DEFAULT_TEXT_CALLOUT_PADDING,
    REDACTION_HANDLE_HALF_SIZE, StatusStampGlyphGeometry, StatusStampKind,
    hit_test_redaction_resize_handle,
};
use crate::theme::SoulSnipPalette;
use crate::topbar::{
    DropdownRowLayout, MIN_MENU_SHORTCUT_GAP_PX, MenuEntrySpec, anchor_dropdown_rect,
    compute_dropdown_menu_width,
};

/// Computes the viewport-clamped popup rectangle for a canvas component context menu anchored at `anchor_screen_pos`.
pub fn compute_canvas_context_menu_rect(
    anchor_screen_pos: Pos2,
    viewport_rect: Rect,
    entries: &[MenuEntrySpec],
) -> Rect {
    let menu_width = compute_dropdown_menu_width(entries, DEFAULT_CONTEXT_MENU_MIN_WIDTH_PX);
    let menu_height = entries.len() as f32 * DEFAULT_CONTEXT_MENU_ROW_HEIGHT_PX + 8.0;
    let trigger_rect = Rect::from_min_size(anchor_screen_pos, Vec2::ZERO);
    let mut rect = anchor_dropdown_rect(trigger_rect, vec2(menu_width, menu_height), viewport_rect);
    let min_x = rect
        .min
        .x
        .clamp(viewport_rect.min.x, (viewport_rect.max.x - menu_width).max(viewport_rect.min.x));
    let min_y = rect
        .min
        .y
        .clamp(viewport_rect.min.y, (viewport_rect.max.y - menu_height).max(viewport_rect.min.y));
    rect = Rect::from_min_size(Pos2::new(min_x, min_y), vec2(menu_width, menu_height));
    rect
}

/// Computes the initial deterministic layout for a canvas component context menu.
pub fn compute_canvas_context_menu_layout(
    target: CanvasContextMenuTarget,
    anchor_screen_pos: Pos2,
    viewport_rect: Rect,
    entries: &[MenuEntrySpec],
) -> CanvasContextMenuState {
    let popup_rect = compute_canvas_context_menu_rect(anchor_screen_pos, viewport_rect, entries);
    let inner_left = popup_rect.min.x + 4.0;
    let inner_right = (popup_rect.max.x - 4.0).max(inner_left + 1.0);
    let inner_top = popup_rect.min.y + 4.0;
    let mut rows = Vec::with_capacity(entries.len());

    for (idx, entry) in entries.iter().enumerate() {
        let row_min_y = inner_top + idx as f32 * DEFAULT_CONTEXT_MENU_ROW_HEIGHT_PX;
        let row_rect = Rect::from_min_size(
            Pos2::new(inner_left, row_min_y),
            vec2(inner_right - inner_left, DEFAULT_CONTEXT_MENU_ROW_HEIGHT_PX),
        );
        let approx_label_w = (entry.label.chars().count() as f32 * 7.2 + 12.0)
            .min((row_rect.width() * 0.58).max(40.0));
        let label_rect = Rect::from_min_size(
            Pos2::new(inner_left + 4.0, row_min_y + 2.0),
            vec2(approx_label_w, (DEFAULT_CONTEXT_MENU_ROW_HEIGHT_PX - 4.0).max(16.0)),
        );
        let shortcut_rect = entry.shortcut.as_ref().map(|sc| {
            let approx_sc_w = (sc.chars().count() as f32 * 6.2 + 6.0).min(88.0);
            let sc_min_x =
                (inner_right - 4.0 - approx_sc_w).max(label_rect.max.x + MIN_MENU_SHORTCUT_GAP_PX);
            Rect::from_min_size(
                Pos2::new(sc_min_x, row_min_y + 4.0),
                vec2(approx_sc_w, (DEFAULT_CONTEXT_MENU_ROW_HEIGHT_PX - 8.0).max(12.0)),
            )
        });
        rows.push(DropdownRowLayout {
            label: entry.label.clone(),
            shortcut: entry.shortcut.clone(),
            row_rect,
            label_rect,
            shortcut_rect,
        });
    }

    CanvasContextMenuState { target, anchor_screen_pos, popup_rect, rows }
}

/// `Stroke_display = max(1.0, Stroke_document * Scale_layer * Zoom_viewport)`.
pub fn effective_stroke_width(doc_stroke_width: f32, layer_scale: f32, viewport_zoom: f32) -> f32 {
    let raw = doc_stroke_width.max(0.1)
        * layer_scale.max(0.1)
        * CanvasViewport::clamp_zoom(viewport_zoom);
    if raw.is_finite() { raw.max(1.0) } else { 1.0 }
}

/// Computes deterministic screen-space procedural arrow geometry (shaft and arrowhead wings)
/// scaled proportionally to `effective_stroke` (per `bvy-ui-012`).
pub fn compute_arrow_geometry(
    start_screen: Pos2,
    end_screen: Pos2,
    effective_stroke: f32,
) -> ArrowScreenGeometry {
    let stroke = effective_stroke.max(1.0);
    let delta = end_screen - start_screen;
    let len = delta.length();
    let head_length = (stroke * 4.2).max(10.0);
    let head_half_width = (stroke * 2.3).max(5.5);

    let dir = if len > 1e-4 && len.is_finite() { delta / len } else { Vec2::new(1.0, 0.0) };
    let normal = Vec2::new(-dir.y, dir.x);
    let clamped_head_len =
        if len > 1e-4 { head_length.min(len.max(head_length * 0.5)) } else { head_length };

    let base_center = end_screen - dir * clamped_head_len;
    let left_wing = base_center + normal * head_half_width;
    let right_wing = base_center - normal * head_half_width;
    let shaft_end = if len > clamped_head_len * 0.75 {
        end_screen - dir * (clamped_head_len * 0.75)
    } else {
        start_screen
    };

    ArrowScreenGeometry {
        start: start_screen,
        end: end_screen,
        shaft_end,
        tip: end_screen,
        left_wing,
        right_wing,
        head_length: clamped_head_len,
        head_half_width,
    }
}

/// Computes deterministic high-contrast vector glyph stroke segments in screen space for a `StatusStampKind`.
pub fn compute_status_stamp_glyph_geometry(
    kind: StatusStampKind,
    center: Pos2,
    radius: f32,
    badge_fill: Color32,
    effective_stroke: f32,
    palette: &SoulSnipPalette,
) -> StatusStampGlyphGeometry {
    let r = radius.max(8.0);
    let glyph_color = palette.contrast_text(badge_fill);
    let glyph_stroke_width = (effective_stroke * 0.95).clamp(2.0, (r * 0.28).max(2.5));

    match kind {
        StatusStampKind::Checkmark => {
            let p_left = center + vec2(-r * 0.42, r * 0.02);
            let p_mid = center + vec2(-r * 0.10, r * 0.34);
            let p_right = center + vec2(r * 0.46, -r * 0.30);
            StatusStampGlyphGeometry {
                kind,
                center,
                radius: r,
                badge_fill,
                glyph_color,
                glyph_stroke_width,
                segments: vec![(p_left, p_mid), (p_mid, p_right)],
                dot_center: None,
                dot_radius: 0.0,
            }
        }
        StatusStampKind::Warning => {
            let tri_top = center + vec2(0.0, -r * 0.56);
            let tri_left = center + vec2(-r * 0.52, r * 0.42);
            let tri_right = center + vec2(r * 0.52, r * 0.42);
            let stem_top = center + vec2(0.0, -r * 0.24);
            let stem_bottom = center + vec2(0.0, r * 0.10);
            let dot = center + vec2(0.0, r * 0.28);
            StatusStampGlyphGeometry {
                kind,
                center,
                radius: r,
                badge_fill,
                glyph_color,
                glyph_stroke_width: (glyph_stroke_width * 0.85).max(1.8),
                segments: vec![
                    (tri_top, tri_left),
                    (tri_left, tri_right),
                    (tri_right, tri_top),
                    (stem_top, stem_bottom),
                ],
                dot_center: Some(dot),
                dot_radius: (glyph_stroke_width * 0.58).max(1.6),
            }
        }
        StatusStampKind::Cross => {
            let d = r * 0.38;
            let a0 = center + vec2(-d, -d);
            let a1 = center + vec2(d, d);
            let b0 = center + vec2(-d, d);
            let b1 = center + vec2(d, -d);
            StatusStampGlyphGeometry {
                kind,
                center,
                radius: r,
                badge_fill,
                glyph_color,
                glyph_stroke_width,
                segments: vec![(a0, a1), (b0, b1)],
                dot_center: None,
                dot_radius: 0.0,
            }
        }
    }
}

/// Hit-tests `screen_pos` against an axis-aligned ellipse bounded by `screen_rect` expanded by `threshold`.
pub fn hit_test_ellipse_region(screen_rect: Rect, screen_pos: Pos2, threshold: f32) -> bool {
    let norm_rect = Rect::from_two_pos(screen_rect.min, screen_rect.max);
    let tol = threshold.max(0.0);
    let rx = (norm_rect.width() * 0.5 + tol).max(1.0);
    let ry = (norm_rect.height() * 0.5 + tol).max(1.0);
    let d = screen_pos - norm_rect.center();
    let normalized = (d.x / rx) * (d.x / rx) + (d.y / ry) * (d.y / ry);
    normalized <= 1.0
}

/// Splits and word-wraps multi-line callout text into deterministic lines bounded by `max_chars_per_line`.
pub fn wrap_callout_text_lines(text: &str, max_chars_per_line: usize) -> Vec<String> {
    let cap = max_chars_per_line.max(8);
    let normalized = text.replace("\r\n", "\n");
    let raw_paragraphs: Vec<&str> = normalized.split('\n').collect();
    let mut wrapped = Vec::new();

    for paragraph in raw_paragraphs {
        let trimmed_end = paragraph.trim_end();
        if trimmed_end.is_empty() {
            wrapped.push(String::new());
            continue;
        }

        let mut current_line = String::new();
        for word in trimmed_end.split_whitespace() {
            let word_chars = word.chars().count();
            if word_chars > cap {
                if !current_line.is_empty() {
                    wrapped.push(std::mem::take(&mut current_line));
                }
                let mut chunk = String::new();
                for ch in word.chars() {
                    chunk.push(ch);
                    if chunk.chars().count() >= cap {
                        wrapped.push(std::mem::take(&mut chunk));
                    }
                }
                if !chunk.is_empty() {
                    current_line = chunk;
                }
            } else if current_line.is_empty() {
                current_line.push_str(word);
            } else if current_line.chars().count() + 1 + word_chars <= cap {
                current_line.push(' ');
                current_line.push_str(word);
            } else {
                wrapped.push(std::mem::take(&mut current_line));
                current_line.push_str(word);
            }
        }
        if !current_line.is_empty() {
            wrapped.push(current_line);
        }
    }

    if wrapped.is_empty() {
        wrapped.push(String::new());
    }
    wrapped
}

/// Computes the dynamically wrapped document-space bounding box for a `TextCallout`.
/// Expands width up to `DEFAULT_TEXT_CALLOUT_MAX_WIDTH * scale` and grows height proportionally
/// to wrap all multi-line text rows cleanly inside the callout border.
pub fn compute_text_callout_wrapped_rect(
    anchor_min: Pos2,
    requested_size: Vec2,
    text: &str,
    scale: f32,
) -> Rect {
    let s = if scale.is_finite() { scale.max(0.1) } else { 1.0 };
    let min_w = DEFAULT_TEXT_CALLOUT_MIN_SIZE.x * s;
    let min_h = DEFAULT_TEXT_CALLOUT_MIN_SIZE.y * s;
    let max_w = DEFAULT_TEXT_CALLOUT_MAX_WIDTH * s;
    let pad = DEFAULT_TEXT_CALLOUT_PADDING * s;
    let char_advance = (DEFAULT_TEXT_CALLOUT_FONT_SIZE * 0.56 * s).max(4.0);
    let line_height = (DEFAULT_TEXT_CALLOUT_FONT_SIZE * 1.38 * s).max(12.0);

    let max_inner_w = (max_w - pad.x * 2.0).max(char_advance * 8.0);
    let max_chars = ((max_inner_w / char_advance).floor() as usize).max(8);
    let lines = wrap_callout_text_lines(text, max_chars);

    let longest_line_chars = lines.iter().map(|line| line.chars().count()).max().unwrap_or(0);
    let content_w = (longest_line_chars as f32) * char_advance + pad.x * 2.0;
    let base_w = if requested_size.x.is_finite() { requested_size.x.max(min_w) } else { min_w };
    let final_w = base_w.max(content_w.clamp(min_w, max_w));

    let effective_inner_w = (final_w - pad.x * 2.0).max(char_advance * 8.0);
    let effective_max_chars = ((effective_inner_w / char_advance).floor() as usize).max(8);
    let wrapped_lines = wrap_callout_text_lines(text, effective_max_chars);
    let line_count = wrapped_lines.len().max(1) as f32;
    let content_h = line_count * line_height + pad.y * 2.0 + 6.0 * s;
    let final_h = content_h.max(min_h);

    Rect::from_min_size(anchor_min, vec2(final_w, final_h))
}

/// Computes the screen-space pointer leader triangle connecting a `TextCallout` box border to `leader_target_screen`.
pub fn compute_callout_leader_geometry(
    callout_screen_rect: Rect,
    leader_target_screen: Pos2,
    effective_stroke: f32,
) -> CalloutLeaderScreenGeometry {
    let clamped_x =
        leader_target_screen.x.clamp(callout_screen_rect.min.x, callout_screen_rect.max.x);
    let clamped_y =
        leader_target_screen.y.clamp(callout_screen_rect.min.y, callout_screen_rect.max.y);
    let anchor_on_box = Pos2::new(clamped_x, clamped_y);

    let delta = leader_target_screen - anchor_on_box;
    let len = delta.length();
    let dir = if len > 1e-4 && len.is_finite() { delta / len } else { Vec2::new(1.0, 0.0) };
    let normal = Vec2::new(-dir.y, dir.x);
    let base_half_w = (effective_stroke.max(1.0) * 2.2).clamp(4.0, 12.0);

    CalloutLeaderScreenGeometry {
        anchor_on_box,
        base_left: anchor_on_box + normal * base_half_w,
        base_right: anchor_on_box - normal * base_half_w,
        tip: leader_target_screen,
    }
}

/// Computes the screen-space selection and hit-testing bounding box of an `AnnotationItem`,
/// expanding by half the `effective_stroke_width` (and arrowhead wings for arrows) per `bvy-ui-012`.
pub fn annotation_screen_bounds(
    item: &AnnotationItem,
    viewport: &CanvasViewport,
    viewport_rect: Rect,
) -> Rect {
    let eff_stroke = effective_stroke_width(item.stroke_width, item.scale, viewport.zoom);
    let half_stroke = eff_stroke * 0.5;
    let z = CanvasViewport::clamp_zoom(viewport.zoom);

    match &item.kind {
        AnnotationKind::Rectangle { rect } | AnnotationKind::Ellipse { rect } => {
            let p_min = viewport.doc_to_screen(rect.min, viewport_rect);
            let p_max = viewport.doc_to_screen(rect.max, viewport_rect);
            Rect::from_two_pos(p_min, p_max).expand(half_stroke)
        }
        AnnotationKind::Redaction { rect, .. } => {
            let p_min = viewport.doc_to_screen(rect.min, viewport_rect);
            let p_max = viewport.doc_to_screen(rect.max, viewport_rect);
            Rect::from_two_pos(p_min, p_max).expand(half_stroke.max(REDACTION_HANDLE_HALF_SIZE))
        }
        AnnotationKind::Line { start, end } => {
            let s_start = viewport.doc_to_screen(*start, viewport_rect);
            let s_end = viewport.doc_to_screen(*end, viewport_rect);
            Rect::from_two_pos(s_start, s_end).expand(half_stroke)
        }
        AnnotationKind::Arrow { start, end } => {
            let s_start = viewport.doc_to_screen(*start, viewport_rect);
            let s_end = viewport.doc_to_screen(*end, viewport_rect);
            let geom = compute_arrow_geometry(s_start, s_end, eff_stroke);
            let mut bounds = Rect::from_two_pos(geom.start, geom.tip);
            bounds = bounds.union(Rect::from_two_pos(geom.left_wing, geom.right_wing));
            bounds.expand(half_stroke)
        }
        AnnotationKind::PointOfInterest { position, .. } => {
            let center = viewport.doc_to_screen(*position, viewport_rect);
            let s = item.scale.clamp(0.25, 4.0);
            let r = (DEFAULT_POI_RADIUS * s * z).clamp(9.0 * s.min(1.0), 36.0 * s.max(1.0));
            let reticle_rect = Rect::from_center_size(center, Vec2::splat(r * 2.0));
            let pill_center = center + vec2(r * 0.85, -r * 0.85);
            let pill_rect = Rect::from_center_size(pill_center, vec2(r * 1.8, r * 1.15));
            reticle_rect.union(pill_rect).expand(half_stroke)
        }
        AnnotationKind::StepSequence { position, .. } => {
            let center = viewport.doc_to_screen(*position, viewport_rect);
            let s = item.scale.clamp(0.25, 4.0);
            let r = (DEFAULT_STEP_BADGE_RADIUS * s * z).clamp(11.0 * s.min(1.0), 40.0 * s.max(1.0));
            Rect::from_center_size(center, Vec2::splat(r * 2.0)).expand(half_stroke)
        }
        AnnotationKind::StatusStamp { position, .. } => {
            let center = viewport.doc_to_screen(*position, viewport_rect);
            let s = item.scale.clamp(0.25, 4.0);
            let r =
                (DEFAULT_STATUS_STAMP_RADIUS * s * z).clamp(11.0 * s.min(1.0), 42.0 * s.max(1.0));
            let badge_rect = Rect::from_center_size(center, Vec2::splat(r * 2.0));
            let pill_center = center + vec2(r * 0.88, -r * 0.88);
            let pill_rect = Rect::from_center_size(pill_center, vec2(r * 1.65, r * 1.05));
            badge_rect.union(pill_rect).expand(half_stroke)
        }
        AnnotationKind::TextCallout { rect, leader_target, .. } => {
            let p_min = viewport.doc_to_screen(rect.min, viewport_rect);
            let p_max = viewport.doc_to_screen(rect.max, viewport_rect);
            let mut bounds = Rect::from_two_pos(p_min, p_max);
            if let Some(target_doc) = leader_target {
                let target_screen = viewport.doc_to_screen(*target_doc, viewport_rect);
                bounds = bounds.union(Rect::from_center_size(target_screen, Vec2::splat(6.0)));
            }
            bounds.expand(half_stroke)
        }
    }
}

/// Computes the screen-space handle rectangle on which the 8 interactive resize/scale handles
/// are positioned for an `AnnotationItem`.
pub fn annotation_handle_screen_rect(
    item: &AnnotationItem,
    viewport: &CanvasViewport,
    viewport_rect: Rect,
) -> Rect {
    match &item.kind {
        AnnotationKind::Rectangle { rect }
        | AnnotationKind::Ellipse { rect }
        | AnnotationKind::TextCallout { rect, .. }
        | AnnotationKind::Redaction { rect, .. } => {
            let p_min = viewport.doc_to_screen(rect.min, viewport_rect);
            let p_max = viewport.doc_to_screen(rect.max, viewport_rect);
            Rect::from_two_pos(p_min, p_max)
        }
        AnnotationKind::Line { start, end } | AnnotationKind::Arrow { start, end } => {
            let s_start = viewport.doc_to_screen(*start, viewport_rect);
            let s_end = viewport.doc_to_screen(*end, viewport_rect);
            Rect::from_two_pos(s_start, s_end)
        }
        AnnotationKind::PointOfInterest { .. }
        | AnnotationKind::StepSequence { .. }
        | AnnotationKind::StatusStamp { .. } => {
            annotation_screen_bounds(item, viewport, viewport_rect)
        }
    }
}

/// Computes shortest Euclidean distance from `point` to line segment `[a, b]`.
pub fn point_to_segment_distance(point: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let len_sq = ab.length_sq();
    if len_sq <= 1e-6 || !len_sq.is_finite() {
        return (point - a).length();
    }
    let t = ((point - a).dot(ab) / len_sq).clamp(0.0, 1.0);
    let proj = a + ab * t;
    (point - proj).length()
}

/// Hit-tests `screen_pos` against `item` in screen space using scaled stroke bounds (`bvy-ui-012`).
pub fn hit_test_annotation(
    item: &AnnotationItem,
    screen_pos: Pos2,
    viewport: &CanvasViewport,
    viewport_rect: Rect,
    hit_slop: f32,
) -> bool {
    let slop = hit_slop.max(0.0);
    let bounds = annotation_screen_bounds(item, viewport, viewport_rect);
    if !bounds.expand(slop).contains(screen_pos) {
        return false;
    }

    let eff_stroke = effective_stroke_width(item.stroke_width, item.scale, viewport.zoom);
    let threshold = eff_stroke * 0.5 + slop;
    let z = CanvasViewport::clamp_zoom(viewport.zoom);

    match &item.kind {
        AnnotationKind::Rectangle { rect } => {
            let p_min = viewport.doc_to_screen(rect.min, viewport_rect);
            let p_max = viewport.doc_to_screen(rect.max, viewport_rect);
            let screen_rect = Rect::from_two_pos(p_min, p_max);
            // Empty rectangle interiors are click-through. Resize handles are evaluated separately
            // for the selected annotation, before this shared hover/select/context predicate.
            [
                (screen_rect.left_top(), screen_rect.right_top()),
                (screen_rect.right_top(), screen_rect.right_bottom()),
                (screen_rect.right_bottom(), screen_rect.left_bottom()),
                (screen_rect.left_bottom(), screen_rect.left_top()),
            ]
            .into_iter()
            .any(|(start, end)| point_to_segment_distance(screen_pos, start, end) <= threshold)
        }
        AnnotationKind::Redaction { rect, .. } => {
            let p_min = viewport.doc_to_screen(rect.min, viewport_rect);
            let p_max = viewport.doc_to_screen(rect.max, viewport_rect);
            let screen_rect = Rect::from_two_pos(p_min, p_max);
            screen_rect.expand(threshold).contains(screen_pos)
                || hit_test_redaction_resize_handle(screen_rect, screen_pos, slop).is_some()
        }
        AnnotationKind::Ellipse { rect } => {
            let p_min = viewport.doc_to_screen(rect.min, viewport_rect);
            let p_max = viewport.doc_to_screen(rect.max, viewport_rect);
            let screen_rect = Rect::from_two_pos(p_min, p_max);
            hit_test_ellipse_region(screen_rect, screen_pos, threshold)
                || hit_test_redaction_resize_handle(screen_rect, screen_pos, slop).is_some()
        }
        AnnotationKind::Line { start, end } => {
            let s_start = viewport.doc_to_screen(*start, viewport_rect);
            let s_end = viewport.doc_to_screen(*end, viewport_rect);
            point_to_segment_distance(screen_pos, s_start, s_end) <= threshold.max(4.0)
        }
        AnnotationKind::Arrow { start, end } => {
            let s_start = viewport.doc_to_screen(*start, viewport_rect);
            let s_end = viewport.doc_to_screen(*end, viewport_rect);
            let geom = compute_arrow_geometry(s_start, s_end, eff_stroke);
            let shaft_dist = point_to_segment_distance(screen_pos, geom.start, geom.tip);
            let wing_dist = point_to_segment_distance(screen_pos, geom.left_wing, geom.right_wing);
            shaft_dist <= threshold.max(geom.head_half_width * 0.75) || wing_dist <= threshold
        }
        AnnotationKind::PointOfInterest { position, .. } => {
            let center = viewport.doc_to_screen(*position, viewport_rect);
            let s = item.scale.clamp(0.25, 4.0);
            let r = (DEFAULT_POI_RADIUS * s * z).clamp(9.0 * s.min(1.0), 36.0 * s.max(1.0));
            (screen_pos - center).length() <= r + threshold
                || bounds.expand(slop).contains(screen_pos)
        }
        AnnotationKind::StepSequence { position, .. } => {
            let center = viewport.doc_to_screen(*position, viewport_rect);
            let s = item.scale.clamp(0.25, 4.0);
            let r = (DEFAULT_STEP_BADGE_RADIUS * s * z).clamp(11.0 * s.min(1.0), 40.0 * s.max(1.0));
            (screen_pos - center).length() <= r + threshold
        }
        AnnotationKind::StatusStamp { position, .. } => {
            let center = viewport.doc_to_screen(*position, viewport_rect);
            let s = item.scale.clamp(0.25, 4.0);
            let r =
                (DEFAULT_STATUS_STAMP_RADIUS * s * z).clamp(11.0 * s.min(1.0), 42.0 * s.max(1.0));
            (screen_pos - center).length() <= r + threshold
                || bounds.expand(slop).contains(screen_pos)
        }
        AnnotationKind::TextCallout { rect, leader_target, .. } => {
            let p_min = viewport.doc_to_screen(rect.min, viewport_rect);
            let p_max = viewport.doc_to_screen(rect.max, viewport_rect);
            let screen_rect = Rect::from_two_pos(p_min, p_max);
            if screen_rect.expand(threshold).contains(screen_pos) {
                return true;
            }
            if let Some(target_doc) = leader_target {
                let target_screen = viewport.doc_to_screen(*target_doc, viewport_rect);
                let leader =
                    compute_callout_leader_geometry(screen_rect, target_screen, eff_stroke);
                let dist = point_to_segment_distance(screen_pos, leader.anchor_on_box, leader.tip);
                return dist <= threshold.max(6.0);
            }
            false
        }
    }
}
