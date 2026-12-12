//! Procedural annotation painting and interactive 2D canvas workspace rendering.

use egui::{
    Align2, Color32, ColorImage, CornerRadius, CursorIcon, FontId, Frame, Id, Margin, Order, Pos2,
    Rect, Sense, Shape, Stroke, TextEdit, Ui, Vec2, vec2,
};

use super::{
    AnnotationItem, AnnotationKind, CUTOUT_DASH_LENGTH_PX, CUTOUT_GAP_LENGTH_PX, CanvasDragMode,
    CanvasPointerFrameInput, CanvasRasterSurface, CanvasState, CanvasViewport, CropSubTool,
    CutoutOrientation, DEFAULT_POI_RADIUS, DEFAULT_STATUS_STAMP_RADIUS, DEFAULT_STEP_BADGE_RADIUS,
    DEFAULT_TEXT_CALLOUT_FONT_SIZE, DEFAULT_TEXT_CALLOUT_MIN_SIZE, DEFAULT_TEXT_CALLOUT_PADDING,
    MIN_SHAPE_DRAG_DISTANCE, REDACTION_HANDLE_HALF_SIZE, RedactionMode, WHEEL_ZOOM_DELTA_EPSILON,
    annotation_handle_screen_rect, annotation_screen_bounds, compute_arrow_geometry,
    compute_callout_leader_geometry, compute_canvas_context_menu_rect,
    compute_cutout_drag_band_rect, compute_cutout_hover_guide, compute_dashed_line_segments,
    compute_status_stamp_glyph_geometry, compute_text_callout_wrapped_rect, effective_stroke_width,
    hit_test_redaction_resize_handle, redaction_handle_positions, resize_handle_cursor,
    wrap_callout_text_lines,
};
use crate::theme::SoulSnipPalette;
use crate::topbar::{CanvasTool, TopBarCommand, TopBarState, is_point_in_interactive_rects};

#[derive(Clone, Copy, Debug, Default)]
struct AnnotationPaintState {
    is_selected: bool,
    is_hovered: bool,
    suppress_callout_text: bool,
}

/// Paints one annotation with the original public selection and hover arguments.
#[expect(clippy::too_many_arguments, reason = "Preserve the public eight-argument API")]
pub fn paint_annotation_item(
    painter: &egui::Painter,
    item: &AnnotationItem,
    image_data: &ColorImage,
    viewport: &CanvasViewport,
    viewport_rect: Rect,
    is_selected: bool,
    is_hovered: bool,
    palette: &SoulSnipPalette,
) {
    paint_annotation_item_with_inline_state(
        painter,
        item,
        image_data,
        viewport,
        viewport_rect,
        AnnotationPaintState { is_selected, is_hovered, ..Default::default() },
        palette,
    );
}

/// Compatibility entry point for rendering one annotation.
#[expect(clippy::too_many_arguments, reason = "Preserve the public eight-argument API")]
pub fn render_annotation_item(
    painter: &egui::Painter,
    item: &AnnotationItem,
    image_data: &ColorImage,
    viewport: &CanvasViewport,
    viewport_rect: Rect,
    is_selected: bool,
    is_hovered: bool,
    palette: &SoulSnipPalette,
) {
    paint_annotation_item(
        painter,
        item,
        image_data,
        viewport,
        viewport_rect,
        is_selected,
        is_hovered,
        palette,
    );
}

fn paint_annotation_item_with_inline_state(
    painter: &egui::Painter,
    item: &AnnotationItem,
    image_data: &ColorImage,
    viewport: &CanvasViewport,
    viewport_rect: Rect,
    state: AnnotationPaintState,
    palette: &SoulSnipPalette,
) {
    let AnnotationPaintState { is_selected, is_hovered, suppress_callout_text } = state;
    let z = CanvasViewport::clamp_zoom(viewport.zoom);
    let eff_stroke = effective_stroke_width(item.stroke_width, item.scale, viewport.zoom);
    let stroke = Stroke::new(eff_stroke, item.color);

    match &item.kind {
        AnnotationKind::Rectangle { rect } => {
            let p_min = viewport.doc_to_screen(rect.min, viewport_rect);
            let p_max = viewport.doc_to_screen(rect.max, viewport_rect);
            let screen_rect = Rect::from_two_pos(p_min, p_max);
            let cr = (3.0 * item.scale * z).round().clamp(1.0, 12.0) as u8;
            painter.rect_stroke(
                screen_rect,
                CornerRadius::same(cr),
                stroke,
                egui::StrokeKind::Middle,
            );
            let badge_radius = (9.0 * z.sqrt()).clamp(8.0, 14.0);
            let badge_center = screen_rect.min + vec2(-badge_radius * 0.5, -badge_radius * 0.5);
            painter.circle(
                badge_center,
                badge_radius,
                item.color,
                Stroke::new(1.5, palette.window_bg),
            );
            painter.text(
                badge_center,
                Align2::CENTER_CENTER,
                item.badge_number.to_string(),
                FontId::proportional(badge_radius * 1.15),
                palette.contrast_text(item.color),
            );
        }
        AnnotationKind::Ellipse { rect } => {
            let p_min = viewport.doc_to_screen(rect.min, viewport_rect);
            let p_max = viewport.doc_to_screen(rect.max, viewport_rect);
            let screen_rect = Rect::from_two_pos(p_min, p_max);
            let radius = screen_rect.size() * 0.5;
            painter.add(Shape::ellipse_stroke(
                screen_rect.center(),
                vec2(radius.x.max(1.0), radius.y.max(1.0)),
                stroke,
            ));
            let badge_radius = (9.0 * z.sqrt()).clamp(8.0, 14.0);
            let badge_center = screen_rect.min + vec2(-badge_radius * 0.5, -badge_radius * 0.5);
            painter.circle(
                badge_center,
                badge_radius,
                item.color,
                Stroke::new(1.5, palette.window_bg),
            );
            painter.text(
                badge_center,
                Align2::CENTER_CENTER,
                item.badge_number.to_string(),
                FontId::proportional(badge_radius * 1.15),
                palette.contrast_text(item.color),
            );
        }
        AnnotationKind::Line { start, end } => {
            let s_start = viewport.doc_to_screen(*start, viewport_rect);
            let s_end = viewport.doc_to_screen(*end, viewport_rect);
            painter.line_segment([s_start, s_end], stroke);
            let badge_radius = (9.0 * z.sqrt()).clamp(8.0, 14.0);
            let badge_center = s_start + vec2(-badge_radius * 0.5, -badge_radius * 0.5);
            painter.circle(
                badge_center,
                badge_radius,
                item.color,
                Stroke::new(1.5, palette.window_bg),
            );
            painter.text(
                badge_center,
                Align2::CENTER_CENTER,
                item.badge_number.to_string(),
                FontId::proportional(badge_radius * 1.15),
                palette.contrast_text(item.color),
            );
        }
        AnnotationKind::Arrow { start, end } => {
            let s_start = viewport.doc_to_screen(*start, viewport_rect);
            let s_end = viewport.doc_to_screen(*end, viewport_rect);
            let geom = compute_arrow_geometry(s_start, s_end, eff_stroke);
            painter.line_segment([geom.start, geom.shaft_end], stroke);
            painter.add(Shape::convex_polygon(
                vec![geom.tip, geom.left_wing, geom.right_wing],
                item.color,
                Stroke::new(1.0, item.color),
            ));
            let badge_radius = (9.0 * z.sqrt()).clamp(8.0, 14.0);
            let badge_center = geom.start + vec2(-badge_radius * 0.5, -badge_radius * 0.5);
            painter.circle(
                badge_center,
                badge_radius,
                item.color,
                Stroke::new(1.5, palette.window_bg),
            );
            painter.text(
                badge_center,
                Align2::CENTER_CENTER,
                item.badge_number.to_string(),
                FontId::proportional(badge_radius * 1.15),
                palette.contrast_text(item.color),
            );
        }
        AnnotationKind::PointOfInterest { position, poi_number } => {
            let center = viewport.doc_to_screen(*position, viewport_rect);
            let s = item.scale.clamp(0.25, 4.0);
            let r = (DEFAULT_POI_RADIUS * s * z).clamp(9.0 * s.min(1.0), 36.0 * s.max(1.0));
            painter.circle_stroke(center, r, Stroke::new(eff_stroke.max(1.5), item.color));
            let tick_outer = r + 3.0;
            let tick_inner = r * 0.45;
            painter.line_segment(
                [center - vec2(tick_outer, 0.0), center - vec2(tick_inner, 0.0)],
                stroke,
            );
            painter.line_segment(
                [center + vec2(tick_inner, 0.0), center + vec2(tick_outer, 0.0)],
                stroke,
            );
            painter.line_segment(
                [center - vec2(0.0, tick_outer), center - vec2(0.0, tick_inner)],
                stroke,
            );
            painter.line_segment(
                [center + vec2(0.0, tick_inner), center + vec2(0.0, tick_outer)],
                stroke,
            );
            let dot_r = (r * 0.28).max(2.5);
            painter.circle(center, dot_r, item.color, Stroke::new(1.0, palette.window_bg));

            let pill_center = center + vec2(r * 0.85, -r * 0.85);
            let pill_size = vec2((r * 1.75).max(22.0), (r * 1.1).max(16.0));
            let pill_rect = Rect::from_center_size(pill_center, pill_size);
            painter.rect(
                pill_rect,
                CornerRadius::same(4),
                item.color,
                Stroke::new(1.5, palette.window_bg),
                egui::StrokeKind::Middle,
            );
            painter.text(
                pill_center,
                Align2::CENTER_CENTER,
                format!("P{}", (*poi_number).max(1)),
                FontId::proportional((pill_size.y * 0.68).max(10.0)),
                palette.contrast_text(item.color),
            );
        }
        AnnotationKind::StepSequence { position, step_number } => {
            let center = viewport.doc_to_screen(*position, viewport_rect);
            let s = item.scale.clamp(0.25, 4.0);
            let r = (DEFAULT_STEP_BADGE_RADIUS * s * z).clamp(11.0 * s.min(1.0), 40.0 * s.max(1.0));
            painter.circle(
                center,
                r + 1.5,
                palette.window_bg,
                Stroke::new(1.0, palette.border_stroke),
            );
            painter.circle(
                center,
                r,
                item.color,
                Stroke::new(eff_stroke.clamp(1.5, 3.0), palette.window_bg),
            );
            painter.text(
                center,
                Align2::CENTER_CENTER,
                format!("S{}", (*step_number).max(1)),
                FontId::proportional((r * 0.92).max(10.5)),
                palette.contrast_text(item.color),
            );
        }
        AnnotationKind::StatusStamp { position, stamp_kind, stamp_number } => {
            let center = viewport.doc_to_screen(*position, viewport_rect);
            let s = item.scale.clamp(0.25, 4.0);
            let r =
                (DEFAULT_STATUS_STAMP_RADIUS * s * z).clamp(11.0 * s.min(1.0), 42.0 * s.max(1.0));
            painter.circle(
                center,
                r + 1.5,
                palette.window_bg,
                Stroke::new(1.0, palette.border_stroke),
            );
            painter.circle(
                center,
                r,
                item.color,
                Stroke::new(eff_stroke.clamp(1.5, 3.0), palette.window_bg),
            );

            let glyph = compute_status_stamp_glyph_geometry(
                *stamp_kind,
                center,
                r,
                item.color,
                eff_stroke,
                palette,
            );
            let glyph_stroke = Stroke::new(glyph.glyph_stroke_width, glyph.glyph_color);
            for (seg_a, seg_b) in &glyph.segments {
                painter.line_segment([*seg_a, *seg_b], glyph_stroke);
            }
            if let Some(dot_center) = glyph.dot_center {
                painter.circle_filled(dot_center, glyph.dot_radius, glyph.glyph_color);
            }

            let pill_center = center + vec2(r * 0.88, -r * 0.88);
            let pill_size = vec2((r * 1.65).max(22.0), (r * 1.05).max(15.0));
            let pill_rect = Rect::from_center_size(pill_center, pill_size);
            painter.rect(
                pill_rect,
                CornerRadius::same(4),
                item.color,
                Stroke::new(1.5, palette.window_bg),
                egui::StrokeKind::Middle,
            );
            painter.text(
                pill_center,
                Align2::CENTER_CENTER,
                format!("B{}", (*stamp_number).max(1)),
                FontId::proportional((pill_size.y * 0.68).max(9.5)),
                palette.contrast_text(item.color),
            );
        }
        AnnotationKind::TextCallout { rect, leader_target, callout_number } => {
            let p_min = viewport.doc_to_screen(rect.min, viewport_rect);
            let p_max = viewport.doc_to_screen(rect.max, viewport_rect);
            let screen_rect = Rect::from_two_pos(p_min, p_max);

            if let Some(target_doc) = leader_target {
                let target_screen = viewport.doc_to_screen(*target_doc, viewport_rect);
                let leader =
                    compute_callout_leader_geometry(screen_rect, target_screen, eff_stroke);
                painter.add(Shape::convex_polygon(
                    vec![leader.tip, leader.base_left, leader.base_right],
                    palette.panel_bg.gamma_multiply(0.95),
                    Stroke::NONE,
                ));
                painter.circle(
                    leader.tip,
                    (eff_stroke * 1.1).max(3.0),
                    item.color,
                    Stroke::new(1.0, palette.window_bg),
                );
            }

            let cr = (5.0 * item.scale * z).round().clamp(2.0, 12.0) as u8;
            painter.rect_filled(
                screen_rect,
                CornerRadius::same(cr),
                palette.panel_bg.gamma_multiply(0.95),
            );

            // Render wrapped multi-line callout text when the live inline TextEdit overlay is not active
            if !suppress_callout_text {
                let s = item.scale.max(0.1);
                let char_advance = (DEFAULT_TEXT_CALLOUT_FONT_SIZE * 0.56 * s).max(4.0);
                let max_inner_w = (rect.width() - DEFAULT_TEXT_CALLOUT_PADDING.x * 2.0 * s)
                    .max(char_advance * 8.0);
                let max_chars = ((max_inner_w / char_advance).floor() as usize).max(8);
                let display_text = if item.comment.trim().is_empty() {
                    "Click to edit callout..."
                } else {
                    item.comment.as_str()
                };
                let text_color = if item.comment.trim().is_empty() {
                    palette.text_secondary
                } else {
                    palette.text_primary
                };
                let lines = wrap_callout_text_lines(display_text, max_chars);
                let font_px = (DEFAULT_TEXT_CALLOUT_FONT_SIZE * s * z).clamp(9.0, 28.0);
                let line_step = font_px * 1.35;
                let text_origin = screen_rect.min
                    + vec2(
                        DEFAULT_TEXT_CALLOUT_PADDING.x * s * z,
                        DEFAULT_TEXT_CALLOUT_PADDING.y * s * z + 4.0 * z,
                    );
                for (line_idx, line) in lines.iter().enumerate() {
                    let line_pos = text_origin + vec2(0.0, (line_idx as f32) * line_step);
                    if line_pos.y + font_px <= screen_rect.max.y + 4.0 {
                        painter.text(
                            line_pos,
                            Align2::LEFT_TOP,
                            line,
                            FontId::proportional(font_px),
                            text_color,
                        );
                    }
                }
            }

            // [T1] Callout badge pill anchored at top-left corner of the callout box
            let pill_size =
                vec2((22.0 * z.sqrt()).clamp(20.0, 32.0), (16.0 * z.sqrt()).clamp(14.0, 22.0));
            let pill_rect = Rect::from_center_size(screen_rect.min, pill_size);
            painter.rect(
                pill_rect,
                CornerRadius::same(4),
                item.color,
                Stroke::new(1.5, palette.window_bg),
                egui::StrokeKind::Middle,
            );
            painter.text(
                screen_rect.min,
                Align2::CENTER_CENTER,
                format!("T{}", (*callout_number).max(1)),
                FontId::proportional((pill_size.y * 0.68).max(9.5)),
                palette.contrast_text(item.color),
            );
        }
        AnnotationKind::Redaction { rect, mode, block_size, .. } => {
            let p_min = viewport.doc_to_screen(rect.min, viewport_rect);
            let p_max = viewport.doc_to_screen(rect.max, viewport_rect);
            let screen_rect = Rect::from_two_pos(p_min, p_max);

            match mode {
                RedactionMode::Blackout => {
                    painter.rect_filled(screen_rect, CornerRadius::same(2), Color32::BLACK);
                }
                RedactionMode::Pixelate => {
                    let cells = CanvasRasterSurface::compute_pixelated_mosaic_cells(
                        image_data,
                        *rect,
                        *block_size,
                    );
                    if cells.is_empty() {
                        painter.rect_filled(
                            screen_rect,
                            CornerRadius::same(2),
                            Color32::from_rgb(20, 22, 28),
                        );
                    } else {
                        for cell in cells {
                            let c0 = viewport.doc_to_screen(cell.doc_rect.min, viewport_rect);
                            let c1 = viewport.doc_to_screen(cell.doc_rect.max, viewport_rect);
                            painter.rect_filled(
                                Rect::from_two_pos(c0, c1),
                                CornerRadius::ZERO,
                                cell.color,
                            );
                        }
                    }
                }
            }
        }
    }

    // Selection or hover bounding frame synchronized with scaled stroke (per bvy-ui-012).
    // For Redaction masks, never render an outer colored border; instead show
    // only the 8 interactive resize handles when selected or hovered.
    if is_selected || is_hovered {
        let highlight_color =
            if is_selected { palette.border_focused_stroke } else { palette.text_secondary };

        if let AnnotationKind::Redaction { rect, .. } | AnnotationKind::TextCallout { rect, .. } =
            item.kind
        {
            let p_min = viewport.doc_to_screen(rect.min, viewport_rect);
            let p_max = viewport.doc_to_screen(rect.max, viewport_rect);
            let screen_rect = Rect::from_two_pos(p_min, p_max);
            let handle_half = if matches!(item.kind, AnnotationKind::Redaction { .. }) {
                REDACTION_HANDLE_HALF_SIZE
            } else {
                4.0
            };
            if is_selected || matches!(item.kind, AnnotationKind::Redaction { .. }) {
                for (_, handle_pos) in redaction_handle_positions(screen_rect) {
                    let handle_rect =
                        Rect::from_center_size(handle_pos, Vec2::splat(handle_half * 2.0));
                    painter.rect(
                        handle_rect,
                        CornerRadius::same(1),
                        palette.window_bg,
                        Stroke::new(1.5, highlight_color),
                        egui::StrokeKind::Middle,
                    );
                }
            }
        } else {
            let bounds = annotation_screen_bounds(item, viewport, viewport_rect);
            painter.rect_stroke(
                bounds,
                CornerRadius::same(2),
                Stroke::new(1.0, highlight_color),
                egui::StrokeKind::Outside,
            );

            if is_selected {
                let handle_screen_rect =
                    annotation_handle_screen_rect(item, viewport, viewport_rect);
                let handle_half = 4.0;
                for (_, handle_pos) in redaction_handle_positions(handle_screen_rect) {
                    let handle_rect = Rect::from_center_size(
                        handle_pos,
                        vec2(handle_half * 2.0, handle_half * 2.0),
                    );
                    painter.rect(
                        handle_rect,
                        CornerRadius::same(1),
                        palette.window_bg,
                        Stroke::new(1.5, highlight_color),
                        egui::StrokeKind::Middle,
                    );
                }
            }
        }
    }
}

/// Renders the interactive 2D zoomable/pannable image canvas and procedural annotation tools.
pub fn render_canvas_workspace(
    ui: &mut Ui,
    palette: &SoulSnipPalette,
    canvas: &mut CanvasState,
    topbar: &mut TopBarState,
) -> Rect {
    let viewport_rect = ui.available_rect_before_wrap();
    canvas.viewport.last_viewport_rect = Some(viewport_rect);

    let _response = ui.allocate_rect(viewport_rect, Sense::click_and_drag());
    let ctx = ui.ctx().clone();

    // Ensure GPU/CPU texture handle is initialized for the canvas image and movable pasted image layers
    canvas.raster.ensure_textures(&ctx);

    let (
        pointer_pos,
        scroll_delta_y,
        middle_pressed,
        middle_down,
        middle_released,
        primary_pressed,
        primary_down,
        primary_released,
        secondary_pressed,
        shift_down,
        escape_pressed,
    ) = ctx.input(|input| {
        let pos = input.pointer.hover_pos().or_else(|| input.pointer.interact_pos());
        let wheel_y = if input.smooth_scroll_delta.y.abs() > WHEEL_ZOOM_DELTA_EPSILON {
            input.smooth_scroll_delta.y
        } else {
            let z_delta = input.zoom_delta();
            if z_delta.is_finite()
                && z_delta > 0.0
                && (z_delta - 1.0).abs() > WHEEL_ZOOM_DELTA_EPSILON
            {
                z_delta.ln() * 200.0
            } else {
                0.0
            }
        };
        (
            pos,
            wheel_y,
            input.pointer.button_pressed(egui::PointerButton::Middle),
            input.pointer.button_down(egui::PointerButton::Middle),
            input.pointer.button_released(egui::PointerButton::Middle),
            input.pointer.primary_pressed(),
            input.pointer.primary_down(),
            input.pointer.primary_released(),
            input.pointer.secondary_pressed(),
            input.modifiers.shift,
            input.key_pressed(egui::Key::Escape),
        )
    });

    if escape_pressed && !ctx.egui_wants_keyboard_input() && canvas.context_menu.is_some() {
        canvas.close_context_menu();
    }
    if topbar.active_menu.is_some() || topbar.active_submenu.is_some() {
        canvas.close_context_menu();
    }

    let blocked_by_topbar = !ui.is_enabled()
        || topbar.active_menu.is_some()
        || topbar.active_submenu.is_some()
        || pointer_pos.is_some_and(|p| {
            is_point_in_interactive_rects(p, &topbar.interactive_rects)
                || topbar.open_dropdown_rect.is_some_and(|r| r.contains(p))
        });

    let pointer_in_context_menu = pointer_pos
        .is_some_and(|p| canvas.context_menu.as_ref().is_some_and(|m| m.popup_rect.contains(p)));

    if secondary_pressed {
        if let Some(pos) = pointer_pos {
            let _ = canvas.handle_secondary_click(pos, viewport_rect, blocked_by_topbar);
        } else {
            canvas.close_context_menu();
        }
    } else if (primary_pressed || middle_pressed)
        && canvas.context_menu.is_some()
        && !pointer_in_context_menu
    {
        canvas.close_context_menu();
    }

    let blocked_by_overlay = blocked_by_topbar
        || pointer_in_context_menu
        || secondary_pressed
        || canvas.context_menu.is_some();

    if let Some(pos) = pointer_pos
        && viewport_rect.contains(pos)
        && !blocked_by_overlay
    {
        canvas.viewport.last_cursor_doc_pos =
            Some(canvas.viewport.screen_to_doc(pos, viewport_rect));

        // Wheel zoom centered at pointer position
        if scroll_delta_y.abs() > 1e-4
            && canvas.viewport.handle_wheel_zoom(
                scroll_delta_y,
                pos,
                viewport_rect,
                blocked_by_overlay,
            )
        {
            topbar.zoom_percent = canvas.viewport.zoom_percent();
        }

        // Hover detection before pointer press so hit-test state is current
        if canvas.drag_mode.is_none() {
            let doc_hover_pos = canvas.viewport.screen_to_doc(pos, viewport_rect);
            canvas.scene.hovered_id = canvas
                .hit_test_topmost(pos, viewport_rect, 5.0)
                .or_else(|| canvas.raster.hit_test_topmost_pasted_layer(doc_hover_pos))
                .or_else(|| canvas.hit_test_flattened_image_target(doc_hover_pos));
        }
    }

    let blocked_by_callout_editor = canvas.active_callout_editor_id.is_some_and(|editor_id| {
        let widget_id = Id::new(("soulsnip_canvas_text_callout_editor", editor_id));
        if !ctx.memory(|mem| mem.has_focus(widget_id)) {
            return false;
        }
        let Some(pos) = pointer_pos else {
            return false;
        };
        let Some(item) = canvas.scene.annotations.iter().find(|a| a.id == editor_id) else {
            return false;
        };
        let AnnotationKind::TextCallout { rect, .. } = item.kind else {
            return false;
        };
        let full_screen_rect = Rect::from_two_pos(
            canvas.viewport.doc_to_screen(rect.min, viewport_rect),
            canvas.viewport.doc_to_screen(rect.max, viewport_rect),
        );
        if hit_test_redaction_resize_handle(full_screen_rect, pos, 4.0).is_some() {
            return false;
        }
        let z = CanvasViewport::clamp_zoom(canvas.viewport.zoom);
        let pill_size =
            vec2((22.0 * z.sqrt()).clamp(20.0, 32.0), (16.0 * z.sqrt()).clamp(14.0, 22.0));
        if Rect::from_center_size(full_screen_rect.min, pill_size).expand(2.0).contains(pos) {
            return false;
        }
        full_screen_rect.shrink(4.0).contains(pos)
    });

    // Pointer drag start / update / end with explicit button ownership
    let callout_editor_before_pointer = canvas.active_callout_editor_id;
    canvas.handle_pointer_frame_input(
        CanvasPointerFrameInput {
            pointer_pos,
            primary_pressed,
            primary_down,
            primary_released,
            middle_pressed,
            middle_down,
            middle_released,
            shift_down,
            blocked_by_overlay: blocked_by_overlay || blocked_by_callout_editor,
        },
        viewport_rect,
        topbar.active_tool,
    );

    if let Some(pos) = pointer_pos
        && viewport_rect.contains(pos)
        && !blocked_by_overlay
    {
        // Refresh hover detection on the frame a drag releases so cursor and hover state
        // transition immediately without a 1-frame lag.
        if canvas.drag_mode.is_none() {
            canvas.viewport.last_cursor_doc_pos =
                Some(canvas.viewport.screen_to_doc(pos, viewport_rect));
            let doc_hover_pos = canvas.viewport.screen_to_doc(pos, viewport_rect);
            canvas.scene.hovered_id = canvas
                .hit_test_topmost(pos, viewport_rect, 5.0)
                .or_else(|| canvas.raster.hit_test_topmost_pasted_layer(doc_hover_pos))
                .or_else(|| canvas.hit_test_flattened_image_target(doc_hover_pos));
        }

        // Cursor icon feedback for active canvas tool and interactive resize/scale handles
        let cursor = match canvas.drag_mode {
            Some(CanvasDragMode::Panning { .. }) => CursorIcon::Grabbing,
            Some(
                CanvasDragMode::ResizingRedaction { handle, .. }
                | CanvasDragMode::ResizingSegment { handle, .. }
                | CanvasDragMode::ScalingAnnotation { handle, .. }
                | CanvasDragMode::ResizingPastedImageLayer { handle, .. },
            ) => resize_handle_cursor(handle),
            _ => {
                if let Some((_, handle, _)) =
                    canvas.hit_test_selected_resize_handle(pos, viewport_rect, 4.0).or_else(|| {
                        canvas.hit_test_selected_pasted_layer_handle(pos, viewport_rect, 2.0)
                    })
                {
                    resize_handle_cursor(handle)
                } else {
                    match topbar.active_tool {
                        CanvasTool::Pan => CursorIcon::Grab,
                        CanvasTool::Rectangle
                        | CanvasTool::Ellipse
                        | CanvasTool::Line
                        | CanvasTool::Arrow
                        | CanvasTool::PointOfInterest
                        | CanvasTool::StepSequence
                        | CanvasTool::Redaction
                        | CanvasTool::Crop => {
                            if canvas.scene.hovered_id.is_some() {
                                CursorIcon::PointingHand
                            } else {
                                CursorIcon::Crosshair
                            }
                        }
                        CanvasTool::CutVertical => CursorIcon::ResizeHorizontal,
                        CanvasTool::CutHorizontal => CursorIcon::ResizeVertical,
                        CanvasTool::TextCallout => {
                            if canvas.scene.hovered_id.is_some() {
                                CursorIcon::PointingHand
                            } else {
                                CursorIcon::Text
                            }
                        }
                        CanvasTool::Select => {
                            if canvas.scene.hovered_id.is_some() {
                                CursorIcon::PointingHand
                            } else {
                                CursorIcon::Default
                            }
                        }
                    }
                }
            }
        };
        ctx.set_cursor_icon(cursor);
    }

    topbar.is_dirty = canvas.is_dirty;
    topbar.is_blank_sketchpad = canvas.is_blank_sketchpad;
    topbar.has_saved_path = canvas.last_saved_smart_png.is_some();
    topbar.can_undo = canvas.can_undo();
    topbar.can_redo = canvas.can_redo();

    // Clipped painter for the 2D canvas well
    let painter = ui.painter_at(viewport_rect);
    painter.rect_filled(viewport_rect, CornerRadius::same(4), palette.canvas_well_bg);

    let doc_screen_rect = canvas.viewport.doc_rect_in_screen(viewport_rect);

    // Subtle drop shadow behind the document surface
    let shadow_rect = doc_screen_rect.translate(vec2(0.0, 4.0)).expand(2.0);
    painter.rect_filled(shadow_rect, CornerRadius::same(4), Color32::from_black_alpha(110));

    // Document raster image surface
    if let Some(tex) = &canvas.raster.texture_handle {
        painter.image(
            tex.id(),
            doc_screen_rect,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
    } else {
        painter.rect_filled(doc_screen_rect, CornerRadius::ZERO, palette.panel_bg);
    }

    // Document border stroke
    painter.rect_stroke(
        doc_screen_rect,
        CornerRadius::ZERO,
        Stroke::new(1.0, palette.border_stroke),
        egui::StrokeKind::Outside,
    );

    // Movable pasted image layers rendered in z-order
    for layer in &canvas.raster.pasted_layers {
        let p_min = canvas.viewport.doc_to_screen(layer.rect.min, viewport_rect);
        let p_max = canvas.viewport.doc_to_screen(layer.rect.max, viewport_rect);
        let layer_screen_rect = Rect::from_two_pos(p_min, p_max);
        if let Some(tex) = &layer.texture_handle {
            painter.image(
                tex.id(),
                layer_screen_rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        let is_selected = canvas.raster.selected_pasted_layer_id == Some(layer.id);
        let is_hovered = canvas.is_image_comment_target_hovered(layer.id);
        if is_selected || is_hovered {
            let outline_color = if is_selected {
                palette.accent_primary
            } else {
                palette.accent_primary.gamma_multiply(0.55)
            };
            painter.rect_stroke(
                layer_screen_rect,
                CornerRadius::same(2),
                Stroke::new(if is_selected { 2.0 } else { 1.2 }, outline_color),
                egui::StrokeKind::Outside,
            );
            if is_selected {
                for (_, handle_pos) in redaction_handle_positions(layer_screen_rect) {
                    let handle_rect = Rect::from_center_size(
                        handle_pos,
                        Vec2::splat(REDACTION_HANDLE_HALF_SIZE * 2.0),
                    );
                    painter.rect(
                        handle_rect,
                        CornerRadius::same(1),
                        palette.window_bg,
                        Stroke::new(1.5, outline_color),
                        egui::StrokeKind::Middle,
                    );
                }
            }
        }
    }

    canvas.paint_flattened_comment_targets(&painter, viewport_rect, palette);

    // Committed procedural annotations
    for item in &canvas.scene.annotations {
        let is_selected = canvas.scene.is_annotation_selected(item.id);
        let is_hovered = canvas.scene.is_annotation_hovered(item.id);
        let suppress_callout_text = canvas.active_callout_editor_id == Some(item.id);
        paint_annotation_item_with_inline_state(
            &painter,
            item,
            &canvas.raster.image_data,
            &canvas.viewport,
            viewport_rect,
            AnnotationPaintState { is_selected, is_hovered, suppress_callout_text },
            palette,
        );
    }

    // On-canvas interactive multi-line TextEdit overlay when a TextCallout is active
    if let Some(editor_id) = canvas.active_callout_editor_id {
        let callout_info =
            canvas.scene.annotations.iter().find(|a| a.id == editor_id).map(|a| match a.kind {
                AnnotationKind::TextCallout { rect, .. } => {
                    Some((rect, a.scale, a.comment.as_str()))
                }
                _ => None,
            });
        match callout_info {
            Some(Some((rect, scale, current_comment))) => {
                let p_min = canvas.viewport.doc_to_screen(rect.min, viewport_rect);
                let p_max = canvas.viewport.doc_to_screen(rect.max, viewport_rect);
                let full_screen_rect = Rect::from_two_pos(p_min, p_max);
                if viewport_rect.intersects(full_screen_rect) {
                    let z = CanvasViewport::clamp_zoom(canvas.viewport.zoom);
                    let s = scale.max(0.1);
                    let font_px = (DEFAULT_TEXT_CALLOUT_FONT_SIZE * s * z).clamp(9.0, 28.0);
                    let pad_x = DEFAULT_TEXT_CALLOUT_PADDING.x * s * z;
                    let pad_y = DEFAULT_TEXT_CALLOUT_PADDING.y * s * z + 4.0 * z;
                    let text_origin = full_screen_rect.min + vec2(pad_x, pad_y);
                    let inner_w = (full_screen_rect.max.x - text_origin.x - pad_x).max(60.0);
                    let inner_h = (full_screen_rect.max.y - text_origin.y - 4.0).max(20.0);
                    let mut draft = current_comment.to_owned();
                    let widget_id = Id::new(("soulsnip_canvas_text_callout_editor", editor_id));
                    let mut updated_comment: Option<String> = None;

                    egui::Area::new(Id::new(("soulsnip_canvas_callout_area", editor_id)))
                        .fixed_pos(text_origin)
                        .constrain_to(viewport_rect)
                        .order(Order::Foreground)
                        .show(&ctx, |ui| {
                            let edit_resp = ui.add_sized(
                                vec2(inner_w, inner_h),
                                TextEdit::multiline(&mut draft)
                                    .id(widget_id)
                                    .font(FontId::proportional(font_px))
                                    .text_color(palette.text_primary)
                                    .desired_width(inner_w)
                                    .margin(Margin::ZERO)
                                    .hint_text("Type multi-line callout note...")
                                    .frame(egui::Frame::NONE),
                            );
                            if edit_resp.changed() && draft != current_comment {
                                updated_comment = Some(draft);
                            }
                        });
                    if let Some(new_comment) = updated_comment {
                        canvas.update_annotation_comment(editor_id, new_comment);
                        topbar.is_dirty = canvas.is_dirty;
                        topbar.can_undo = canvas.can_undo();
                        topbar.can_redo = canvas.can_redo();
                    }
                    if callout_editor_before_pointer != Some(editor_id) {
                        // Focus after the area's first sizing pass so immediate typing reaches
                        // the on-canvas editor. Later frames preserve ordinary focus changes.
                        ctx.memory_mut(|memory| memory.request_focus(widget_id));
                        ctx.request_repaint();
                    }
                }
            }
            Some(None) => {}
            None => {
                canvas.active_callout_editor_id = None;
            }
        }
    }

    // Active drag creation preview shape
    if let Some(drag_mode) = canvas.drag_mode {
        let preview_stroke_w =
            effective_stroke_width(canvas.default_stroke_width, 1.0, canvas.viewport.zoom);
        let preview_color = canvas.default_color.gamma_multiply(0.85);
        let preview_stroke = Stroke::new(preview_stroke_w, preview_color);

        match drag_mode {
            CanvasDragMode::CreatingRectangle { start_doc, current_doc } => {
                let p0 = canvas.viewport.doc_to_screen(start_doc, viewport_rect);
                let p1 = canvas.viewport.doc_to_screen(current_doc, viewport_rect);
                let preview_rect = Rect::from_two_pos(p0, p1);
                painter.rect_stroke(
                    preview_rect,
                    CornerRadius::same(3),
                    preview_stroke,
                    egui::StrokeKind::Middle,
                );
            }
            CanvasDragMode::CreatingEllipse { start_doc, current_doc } => {
                let p0 = canvas.viewport.doc_to_screen(start_doc, viewport_rect);
                let p1 = canvas.viewport.doc_to_screen(current_doc, viewport_rect);
                let preview_rect = Rect::from_two_pos(p0, p1);
                let radius = preview_rect.size() * 0.5;
                painter.add(Shape::ellipse_stroke(
                    preview_rect.center(),
                    vec2(radius.x.max(1.0), radius.y.max(1.0)),
                    preview_stroke,
                ));
            }
            CanvasDragMode::CreatingLine { start_doc, current_doc } => {
                let p0 = canvas.viewport.doc_to_screen(start_doc, viewport_rect);
                let p1 = canvas.viewport.doc_to_screen(current_doc, viewport_rect);
                painter.line_segment([p0, p1], preview_stroke);
            }
            CanvasDragMode::CreatingArrow { start_doc, current_doc } => {
                let p0 = canvas.viewport.doc_to_screen(start_doc, viewport_rect);
                let p1 = canvas.viewport.doc_to_screen(current_doc, viewport_rect);
                let geom = compute_arrow_geometry(p0, p1, preview_stroke_w);
                painter.line_segment([geom.start, geom.shaft_end], preview_stroke);
                painter.add(Shape::convex_polygon(
                    vec![geom.tip, geom.left_wing, geom.right_wing],
                    preview_color,
                    Stroke::new(1.0, preview_color),
                ));
            }
            CanvasDragMode::PlacingPointOfInterest { doc_pos } => {
                let center = canvas.viewport.doc_to_screen(doc_pos, viewport_rect);
                let r = (DEFAULT_POI_RADIUS * CanvasViewport::clamp_zoom(canvas.viewport.zoom))
                    .clamp(9.0, 36.0);
                painter.circle_stroke(center, r, preview_stroke);
            }
            CanvasDragMode::PlacingStepSequence { doc_pos } => {
                let center = canvas.viewport.doc_to_screen(doc_pos, viewport_rect);
                let r = (DEFAULT_STEP_BADGE_RADIUS
                    * CanvasViewport::clamp_zoom(canvas.viewport.zoom))
                .clamp(11.0, 40.0);
                painter.circle_stroke(center, r, preview_stroke);
            }
            CanvasDragMode::CreatingTextCallout { start_doc, current_doc } => {
                let has_leader = (current_doc - start_doc).length() >= MIN_SHAPE_DRAG_DISTANCE;
                let box_doc = if has_leader { current_doc } else { start_doc };
                let wrapped_doc = compute_text_callout_wrapped_rect(
                    box_doc,
                    DEFAULT_TEXT_CALLOUT_MIN_SIZE,
                    "",
                    1.0,
                );
                let p_min = canvas.viewport.doc_to_screen(wrapped_doc.min, viewport_rect);
                let p_max = canvas.viewport.doc_to_screen(wrapped_doc.max, viewport_rect);
                let preview_rect = Rect::from_two_pos(p_min, p_max);
                if has_leader {
                    let target_screen = canvas.viewport.doc_to_screen(start_doc, viewport_rect);
                    let leader = compute_callout_leader_geometry(
                        preview_rect,
                        target_screen,
                        preview_stroke_w,
                    );
                    painter.line_segment([leader.anchor_on_box, leader.tip], preview_stroke);
                }
                painter.rect_filled(
                    preview_rect,
                    CornerRadius::same(4),
                    palette.panel_bg.gamma_multiply(0.85),
                );
            }
            CanvasDragMode::CreatingRedaction { start_doc, current_doc, mode } => {
                let doc_rect = Rect::from_two_pos(start_doc, current_doc);
                let p0 = canvas.viewport.doc_to_screen(doc_rect.min, viewport_rect);
                let p1 = canvas.viewport.doc_to_screen(doc_rect.max, viewport_rect);
                let preview_rect = Rect::from_two_pos(p0, p1);
                match mode {
                    RedactionMode::Blackout => {
                        painter.rect_filled(
                            preview_rect,
                            CornerRadius::same(2),
                            Color32::from_black_alpha(225),
                        );
                    }
                    RedactionMode::Pixelate => {
                        let cells = CanvasRasterSurface::compute_pixelated_mosaic_cells(
                            &canvas.raster.image_data,
                            doc_rect,
                            canvas.default_redaction_block_size,
                        );
                        for cell in cells {
                            let c0 =
                                canvas.viewport.doc_to_screen(cell.doc_rect.min, viewport_rect);
                            let c1 =
                                canvas.viewport.doc_to_screen(cell.doc_rect.max, viewport_rect);
                            painter.rect_filled(
                                Rect::from_two_pos(c0, c1),
                                CornerRadius::ZERO,
                                cell.color,
                            );
                        }
                    }
                }
                painter.rect_stroke(
                    preview_rect,
                    CornerRadius::same(2),
                    preview_stroke,
                    egui::StrokeKind::Outside,
                );
            }
            CanvasDragMode::CroppingCanvas { start_doc, current_doc } => {
                let doc_rect = Rect::from_two_pos(start_doc, current_doc)
                    .intersect(Rect::from_min_size(Pos2::ZERO, canvas.viewport.image_size));
                let p0 = canvas.viewport.doc_to_screen(doc_rect.min, viewport_rect);
                let p1 = canvas.viewport.doc_to_screen(doc_rect.max, viewport_rect);
                let crop_screen_rect = Rect::from_two_pos(p0, p1);
                painter.rect_filled(
                    crop_screen_rect,
                    CornerRadius::ZERO,
                    palette.accent_primary.gamma_multiply(0.16),
                );
                let corners = [
                    (crop_screen_rect.left_top(), crop_screen_rect.right_top()),
                    (crop_screen_rect.right_top(), crop_screen_rect.right_bottom()),
                    (crop_screen_rect.right_bottom(), crop_screen_rect.left_bottom()),
                    (crop_screen_rect.left_bottom(), crop_screen_rect.left_top()),
                ];
                let dash_stroke = Stroke::new(1.8, palette.accent_primary);
                for (a, b) in corners {
                    for seg in compute_dashed_line_segments(
                        a,
                        b,
                        CUTOUT_DASH_LENGTH_PX,
                        CUTOUT_GAP_LENGTH_PX,
                    ) {
                        painter.line_segment([seg.start, seg.end], dash_stroke);
                    }
                }
            }
            CanvasDragMode::SplicingCutout { orientation, start_coord_doc, current_coord_doc } => {
                let band_doc_rect = compute_cutout_drag_band_rect(
                    start_coord_doc,
                    current_coord_doc,
                    orientation,
                    canvas.viewport.image_size,
                );
                let p0 = canvas.viewport.doc_to_screen(band_doc_rect.min, viewport_rect);
                let p1 = canvas.viewport.doc_to_screen(band_doc_rect.max, viewport_rect);
                let band_screen_rect = Rect::from_two_pos(p0, p1);
                painter.rect_filled(
                    band_screen_rect,
                    CornerRadius::ZERO,
                    Color32::from_rgba_unmultiplied(255, 84, 84, 72),
                );
                let dash_stroke = Stroke::new(1.8, Color32::from_rgb(255, 92, 87));
                let edge_lines = match orientation {
                    CutoutOrientation::Vertical => [
                        (band_screen_rect.left_top(), band_screen_rect.left_bottom()),
                        (band_screen_rect.right_top(), band_screen_rect.right_bottom()),
                    ],
                    CutoutOrientation::Horizontal => [
                        (band_screen_rect.left_top(), band_screen_rect.right_top()),
                        (band_screen_rect.left_bottom(), band_screen_rect.right_bottom()),
                    ],
                };
                for (e0, e1) in edge_lines {
                    for seg in compute_dashed_line_segments(
                        e0,
                        e1,
                        CUTOUT_DASH_LENGTH_PX,
                        CUTOUT_GAP_LENGTH_PX,
                    ) {
                        painter.line_segment([seg.start, seg.end], dash_stroke);
                    }
                }
            }
            CanvasDragMode::SelectingRegion { start_doc, current_doc } => {
                let doc_rect = Rect::from_two_pos(start_doc, current_doc)
                    .intersect(Rect::from_min_size(Pos2::ZERO, canvas.viewport.image_size));
                let p0 = canvas.viewport.doc_to_screen(doc_rect.min, viewport_rect);
                let p1 = canvas.viewport.doc_to_screen(doc_rect.max, viewport_rect);
                let sel_screen_rect = Rect::from_two_pos(p0, p1);
                painter.rect_filled(
                    sel_screen_rect,
                    CornerRadius::ZERO,
                    palette.accent_primary.gamma_multiply(0.14),
                );
                let edges = [
                    (sel_screen_rect.left_top(), sel_screen_rect.right_top()),
                    (sel_screen_rect.right_top(), sel_screen_rect.right_bottom()),
                    (sel_screen_rect.right_bottom(), sel_screen_rect.left_bottom()),
                    (sel_screen_rect.left_bottom(), sel_screen_rect.left_top()),
                ];
                let dash_stroke = Stroke::new(1.5, palette.accent_primary);
                for (a, b) in edges {
                    for seg in compute_dashed_line_segments(
                        a,
                        b,
                        CUTOUT_DASH_LENGTH_PX,
                        CUTOUT_GAP_LENGTH_PX,
                    ) {
                        painter.line_segment([seg.start, seg.end], dash_stroke);
                    }
                }
            }
            CanvasDragMode::Panning { .. }
            | CanvasDragMode::MovingAnnotation { .. }
            | CanvasDragMode::MovingPastedImageLayer { .. }
            | CanvasDragMode::ResizingRedaction { .. }
            | CanvasDragMode::ResizingSegment { .. }
            | CanvasDragMode::ScalingAnnotation { .. }
            | CanvasDragMode::ResizingPastedImageLayer { .. } => {}
        }
    } else if let Some(sel_doc_rect) = canvas.selection_rect_doc {
        let p0 = canvas.viewport.doc_to_screen(sel_doc_rect.min, viewport_rect);
        let p1 = canvas.viewport.doc_to_screen(sel_doc_rect.max, viewport_rect);
        let sel_screen_rect = Rect::from_two_pos(p0, p1);
        painter.rect_filled(
            sel_screen_rect,
            CornerRadius::ZERO,
            palette.accent_primary.gamma_multiply(0.10),
        );
        let edges = [
            (sel_screen_rect.left_top(), sel_screen_rect.right_top()),
            (sel_screen_rect.right_top(), sel_screen_rect.right_bottom()),
            (sel_screen_rect.right_bottom(), sel_screen_rect.left_bottom()),
            (sel_screen_rect.left_bottom(), sel_screen_rect.left_top()),
        ];
        let dash_stroke = Stroke::new(1.5, palette.accent_primary);
        for (a, b) in edges {
            for seg in
                compute_dashed_line_segments(a, b, CUTOUT_DASH_LENGTH_PX, CUTOUT_GAP_LENGTH_PX)
            {
                painter.line_segment([seg.start, seg.end], dash_stroke);
            }
        }
    } else if let Some(cursor_doc) = canvas.viewport.last_cursor_doc_pos {
        // Live dashed hover guide when CutVertical or CutHorizontal splice tool is active
        let active_cutout_orientation = match topbar.active_tool {
            CanvasTool::CutVertical => Some(CutoutOrientation::Vertical),
            CanvasTool::CutHorizontal => Some(CutoutOrientation::Horizontal),
            CanvasTool::Crop => match canvas.active_crop_subtool {
                CropSubTool::CutVertical => Some(CutoutOrientation::Vertical),
                CropSubTool::CutHorizontal => Some(CutoutOrientation::Horizontal),
                CropSubTool::RectangularCrop => None,
            },
            _ => None,
        };
        if let Some(orientation) = active_cutout_orientation {
            let (g0_doc, g1_doc) =
                compute_cutout_hover_guide(cursor_doc, orientation, canvas.viewport.image_size);
            let g0_screen = canvas.viewport.doc_to_screen(g0_doc, viewport_rect);
            let g1_screen = canvas.viewport.doc_to_screen(g1_doc, viewport_rect);
            let guide_stroke = Stroke::new(1.5, palette.accent_primary);
            for seg in compute_dashed_line_segments(
                g0_screen,
                g1_screen,
                CUTOUT_DASH_LENGTH_PX,
                CUTOUT_GAP_LENGTH_PX,
            ) {
                painter.line_segment([seg.start, seg.end], guide_stroke);
            }
        }
    }

    // Subtle HUD badge in top-left of canvas well showing tool and zoom
    let hud_pos = viewport_rect.min + vec2(12.0, 10.0);
    let _hud_id = Id::new("soulsnip_canvas_hud");
    painter.text(
        hud_pos,
        Align2::LEFT_TOP,
        format!(
            "{:?} | {}x{} px | {}% | {} annotations",
            topbar.active_tool,
            canvas.viewport.image_size.x as u32,
            canvas.viewport.image_size.y as u32,
            canvas.viewport.zoom_percent(),
            canvas.scene.annotations.len()
        ),
        FontId::proportional(11.5),
        palette.text_secondary,
    );

    // Right-click canvas component context menu popup for layer z-order controls
    if let Some((menu_target, menu_anchor)) =
        canvas.context_menu.as_ref().map(|m| (m.target, m.anchor_screen_pos))
    {
        let target_still_exists = canvas.comment_target_exists(menu_target);
        if !target_still_exists {
            canvas.context_menu = None;
        } else {
            let entries = canvas.canvas_context_menu_entries();
            let popup_rect = compute_canvas_context_menu_rect(menu_anchor, viewport_rect, &entries);
            let inner_width = (popup_rect.width() - 8.0).max(160.0);
            let popup_frame = Frame::NONE
                .fill(palette.panel_bg)
                .corner_radius(CornerRadius::same(6))
                .stroke(Stroke::new(1.0, palette.border_focused_stroke))
                .inner_margin(Margin::same(4));

            let mut rendered_rows = Vec::with_capacity(entries.len());
            let mut triggered_cmd: Option<TopBarCommand> = None;

            egui::Area::new(Id::new("soulsnip_canvas_context_menu"))
                .fixed_pos(popup_rect.min)
                .order(Order::Foreground)
                .show(&ctx, |ui| {
                    popup_frame.show(ui, |ui| {
                        ui.set_min_width(inner_width);
                        ui.set_max_width(inner_width);
                        for entry in entries {
                            let (item_btn, layout) =
                                entry.render_row(ui, palette, inner_width, Color32::TRANSPARENT);
                            let row_rect = layout.row_rect;
                            rendered_rows.push(layout);

                            let row_clicked_directly = entry.enabled
                                && primary_released
                                && pointer_pos.is_some_and(|p| row_rect.contains(p));
                            if (item_btn.clicked() || row_clicked_directly)
                                && triggered_cmd.is_none()
                            {
                                triggered_cmd = Some(entry.command);
                            }
                        }
                    });
                });

            if let Some(cmd) = triggered_cmd {
                let _ = canvas.apply_context_menu_command(cmd);
                topbar.is_dirty = canvas.is_dirty;
                topbar.can_undo = canvas.can_undo();
                topbar.can_redo = canvas.can_redo();
            } else if let Some(menu) = &mut canvas.context_menu {
                menu.popup_rect = popup_rect;
                if !rendered_rows.is_empty() {
                    menu.rows = rendered_rows;
                }
            }
        }
    }

    viewport_rect
}
