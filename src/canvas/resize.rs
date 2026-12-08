//! Shared bounded annotation resizing, unbounded layer resizing and cutout transforms.
use super::*;

/// Returns the 8 screen-space resize handle centers (4 corners + 4 edge midpoints) for a redaction rectangle.
pub fn redaction_handle_positions(screen_rect: Rect) -> [(RedactionResizeHandle, Pos2); 8] {
    let center = screen_rect.center();
    [
        (RedactionResizeHandle::TopLeft, screen_rect.left_top()),
        (RedactionResizeHandle::Top, Pos2::new(center.x, screen_rect.min.y)),
        (RedactionResizeHandle::TopRight, screen_rect.right_top()),
        (RedactionResizeHandle::Right, Pos2::new(screen_rect.max.x, center.y)),
        (RedactionResizeHandle::BottomRight, screen_rect.right_bottom()),
        (RedactionResizeHandle::Bottom, Pos2::new(center.x, screen_rect.max.y)),
        (RedactionResizeHandle::BottomLeft, screen_rect.left_bottom()),
        (RedactionResizeHandle::Left, Pos2::new(screen_rect.min.x, center.y)),
    ]
}

/// Hit-tests `pointer_screen` against the 8 resize handles of `screen_rect`.
pub fn hit_test_redaction_resize_handle(
    screen_rect: Rect,
    pointer_screen: Pos2,
    handle_slop: f32,
) -> Option<RedactionResizeHandle> {
    let reach = (REDACTION_HANDLE_HALF_SIZE + handle_slop.max(0.0)).max(4.0);
    let mut best: Option<(RedactionResizeHandle, f32)> = None;
    for (handle, pos) in redaction_handle_positions(screen_rect) {
        let half_vec = vec2(reach, reach);
        let handle_rect = Rect::from_min_max(pos - half_vec, pos + half_vec);
        if handle_rect.contains(pointer_screen) {
            let dist_sq = (pointer_screen - pos).length_sq();
            if best.is_none_or(|(_, best_d)| dist_sq < best_d) {
                best = Some((handle, dist_sq));
            }
        }
    }
    best.map(|(h, _)| h)
}

/// Computes the updated document-space rectangle when dragging `handle` to `pointer_doc`.
pub fn compute_resized_redaction_rect(
    initial_doc_rect: Rect,
    handle: RedactionResizeHandle,
    pointer_doc: Pos2,
    image_size: Vec2,
) -> Rect {
    resize_rect_with_bounds(
        initial_doc_rect,
        handle,
        pointer_doc,
        Rect::from_min_max(
            Pos2::ZERO,
            Pos2::new(
                image_size.x.max(MIN_SHAPE_DRAG_DISTANCE),
                image_size.y.max(MIN_SHAPE_DRAG_DISTANCE),
            ),
        ),
    )
}

/// Computes the updated document-space rectangle when dragging `handle` on a movable pasted image layer
/// to `pointer_doc` without clamping to current `image_size` so the layer can resize beyond initial capture bounds.
pub fn compute_resized_pasted_layer_rect(
    initial_doc_rect: Rect,
    handle: RedactionResizeHandle,
    pointer_doc: Pos2,
) -> Rect {
    resize_rect_with_bounds(
        initial_doc_rect,
        handle,
        pointer_doc,
        Rect::from_min_max(
            Pos2::new(f32::NEG_INFINITY, f32::NEG_INFINITY),
            Pos2::new(f32::INFINITY, f32::INFINITY),
        ),
    )
}

fn resize_rect_with_bounds(
    initial_doc_rect: Rect,
    handle: RedactionResizeHandle,
    pointer_doc: Pos2,
    bounds: Rect,
) -> Rect {
    let max_doc_x = bounds.max.x;
    let max_doc_y = bounds.max.y;
    let px = pointer_doc.x.clamp(bounds.min.x, max_doc_x);
    let py = pointer_doc.y.clamp(bounds.min.y, max_doc_y);

    let mut min_x = initial_doc_rect.min.x.clamp(bounds.min.x, max_doc_x);
    let mut min_y = initial_doc_rect.min.y.clamp(bounds.min.y, max_doc_y);
    let mut max_x = initial_doc_rect.max.x.clamp(bounds.min.x, max_doc_x);
    let mut max_y = initial_doc_rect.max.y.clamp(bounds.min.y, max_doc_y);

    match handle {
        RedactionResizeHandle::TopLeft => {
            min_x = px.min(max_x - MIN_SHAPE_DRAG_DISTANCE).max(bounds.min.x);
            min_y = py.min(max_y - MIN_SHAPE_DRAG_DISTANCE).max(bounds.min.y);
        }
        RedactionResizeHandle::Top => {
            min_y = py.min(max_y - MIN_SHAPE_DRAG_DISTANCE).max(bounds.min.y);
        }
        RedactionResizeHandle::TopRight => {
            max_x = px.max(min_x + MIN_SHAPE_DRAG_DISTANCE).min(max_doc_x);
            min_y = py.min(max_y - MIN_SHAPE_DRAG_DISTANCE).max(bounds.min.y);
        }
        RedactionResizeHandle::Right => {
            max_x = px.max(min_x + MIN_SHAPE_DRAG_DISTANCE).min(max_doc_x);
        }
        RedactionResizeHandle::BottomRight => {
            max_x = px.max(min_x + MIN_SHAPE_DRAG_DISTANCE).min(max_doc_x);
            max_y = py.max(min_y + MIN_SHAPE_DRAG_DISTANCE).min(max_doc_y);
        }
        RedactionResizeHandle::Bottom => {
            max_y = py.max(min_y + MIN_SHAPE_DRAG_DISTANCE).min(max_doc_y);
        }
        RedactionResizeHandle::BottomLeft => {
            min_x = px.min(max_x - MIN_SHAPE_DRAG_DISTANCE).max(bounds.min.x);
            max_y = py.max(min_y + MIN_SHAPE_DRAG_DISTANCE).min(max_doc_y);
        }
        RedactionResizeHandle::Left => {
            min_x = px.min(max_x - MIN_SHAPE_DRAG_DISTANCE).max(bounds.min.x);
        }
    }

    Rect::from_min_max(Pos2::new(min_x, min_y), Pos2::new(max_x, max_y))
}

/// Computes the updated `(start, end)` endpoints in document coordinates when resizing or reshaping
/// a `Line` or `Arrow` segment via either direct endpoint handles or 8-point bounding handles.
pub fn compute_resized_segment_endpoints(
    initial_start: Pos2,
    initial_end: Pos2,
    handle: RedactionResizeHandle,
    endpoint_target: Option<bool>,
    pointer_doc: Pos2,
    image_size: Vec2,
) -> (Pos2, Pos2) {
    let max_doc_x = image_size.x.max(MIN_SHAPE_DRAG_DISTANCE);
    let max_doc_y = image_size.y.max(MIN_SHAPE_DRAG_DISTANCE);
    let clamped_ptr =
        Pos2::new(pointer_doc.x.clamp(0.0, max_doc_x), pointer_doc.y.clamp(0.0, max_doc_y));

    match endpoint_target {
        Some(false) => {
            let delta = clamped_ptr - initial_end;
            if delta.length() >= MIN_SHAPE_DRAG_DISTANCE {
                (clamped_ptr, initial_end)
            } else {
                let fallback_dir = (initial_start - initial_end).normalized();
                let dir = if fallback_dir.length_sq() > 1e-4 && fallback_dir.is_finite() {
                    fallback_dir
                } else {
                    vec2(-1.0, 0.0)
                };
                let min_start = initial_end + dir * MIN_SHAPE_DRAG_DISTANCE;
                (
                    Pos2::new(min_start.x.clamp(0.0, max_doc_x), min_start.y.clamp(0.0, max_doc_y)),
                    initial_end,
                )
            }
        }
        Some(true) => {
            let delta = clamped_ptr - initial_start;
            if delta.length() >= MIN_SHAPE_DRAG_DISTANCE {
                (initial_start, clamped_ptr)
            } else {
                let fallback_dir = (initial_end - initial_start).normalized();
                let dir = if fallback_dir.length_sq() > 1e-4 && fallback_dir.is_finite() {
                    fallback_dir
                } else {
                    vec2(1.0, 0.0)
                };
                let min_end = initial_start + dir * MIN_SHAPE_DRAG_DISTANCE;
                (
                    initial_start,
                    Pos2::new(min_end.x.clamp(0.0, max_doc_x), min_end.y.clamp(0.0, max_doc_y)),
                )
            }
        }
        None => {
            let initial_rect = Rect::from_two_pos(initial_start, initial_end);
            let new_rect =
                compute_resized_redaction_rect(initial_rect, handle, pointer_doc, image_size);
            let (sx, ex) = if initial_start.x <= initial_end.x {
                (new_rect.min.x, new_rect.max.x)
            } else {
                (new_rect.max.x, new_rect.min.x)
            };
            let (sy, ey) = if initial_start.y <= initial_end.y {
                (new_rect.min.y, new_rect.max.y)
            } else {
                (new_rect.max.y, new_rect.min.y)
            };
            (Pos2::new(sx, sy), Pos2::new(ex, ey))
        }
    }
}

/// Maps a `RedactionResizeHandle` to the corresponding directional resize `CursorIcon`.
pub fn resize_handle_cursor(handle: RedactionResizeHandle) -> CursorIcon {
    match handle {
        RedactionResizeHandle::TopLeft | RedactionResizeHandle::BottomRight => {
            CursorIcon::ResizeNwSe
        }
        RedactionResizeHandle::TopRight | RedactionResizeHandle::BottomLeft => {
            CursorIcon::ResizeNeSw
        }
        RedactionResizeHandle::Top | RedactionResizeHandle::Bottom => CursorIcon::ResizeVertical,
        RedactionResizeHandle::Left | RedactionResizeHandle::Right => CursorIcon::ResizeHorizontal,
    }
}

/// Deterministically partitions a line segment `[start, end]` into dashed screen-space segments
/// of length `dash_len` separated by `gap_len`.
pub fn compute_dashed_line_segments(
    start: Pos2,
    end: Pos2,
    dash_len: f32,
    gap_len: f32,
) -> Vec<DashedGuideSegment> {
    let delta = end - start;
    let total_len = delta.length();
    if total_len <= 1e-4 || !total_len.is_finite() {
        return Vec::new();
    }
    let d_len = dash_len.max(1.0);
    let g_len = gap_len.max(0.0);
    let dir = delta / total_len;
    let step = d_len + g_len;
    let est_count = ((total_len / step).ceil() as usize).clamp(1, 4096);
    let mut segments = Vec::with_capacity(est_count);

    let mut t = 0.0_f32;
    while t < total_len && segments.len() < 4096 {
        let seg_end_t = (t + d_len).min(total_len);
        segments.push(DashedGuideSegment { start: start + dir * t, end: start + dir * seg_end_t });
        t += step;
    }
    segments
}

/// Computes the document-space endpoints `(start_doc, end_doc)` for the full-span live dashed hover guide
/// in `CutVertical` or `CutHorizontal` mode.
pub fn compute_cutout_hover_guide(
    cursor_doc: Pos2,
    orientation: CutoutOrientation,
    image_size: Vec2,
) -> (Pos2, Pos2) {
    let w = image_size.x.max(1.0);
    let h = image_size.y.max(1.0);
    match orientation {
        CutoutOrientation::Vertical => {
            let x = if cursor_doc.x.is_finite() { cursor_doc.x.clamp(0.0, w) } else { 0.0 };
            (Pos2::new(x, 0.0), Pos2::new(x, h))
        }
        CutoutOrientation::Horizontal => {
            let y = if cursor_doc.y.is_finite() { cursor_doc.y.clamp(0.0, h) } else { 0.0 };
            (Pos2::new(0.0, y), Pos2::new(w, y))
        }
    }
}

/// Computes the full-height (for `Vertical`) or full-width (for `Horizontal`) document-space highlight band
/// `Rect` during an active cut-out splice drag.
pub fn compute_cutout_drag_band_rect(
    start_coord_doc: f32,
    current_coord_doc: f32,
    orientation: CutoutOrientation,
    image_size: Vec2,
) -> Rect {
    let w = image_size.x.max(1.0);
    let h = image_size.y.max(1.0);
    let a = if start_coord_doc.is_finite() { start_coord_doc } else { 0.0 };
    let b = if current_coord_doc.is_finite() { current_coord_doc } else { a };
    let min_c = a.min(b);
    let max_c = a.max(b);

    match orientation {
        CutoutOrientation::Vertical => {
            let x0 = min_c.clamp(0.0, w);
            let x1 = max_c.clamp(0.0, w);
            Rect::from_min_max(Pos2::new(x0, 0.0), Pos2::new(x1, h))
        }
        CutoutOrientation::Horizontal => {
            let y0 = min_c.clamp(0.0, h);
            let y1 = max_c.clamp(0.0, h);
            Rect::from_min_max(Pos2::new(0.0, y0), Pos2::new(w, y1))
        }
    }
}

/// Resolves document-space cut coordinates `(start_coord_doc, end_coord_doc)` into validated integer pixel
/// bounds `CutoutBandSpec`, ensuring `cut_span >= MIN_CROP_SPAN_PX` and `remaining_extent >= MIN_CROP_SPAN_PX`.
pub fn resolve_cutout_band(
    orientation: CutoutOrientation,
    start_coord_doc: f32,
    end_coord_doc: f32,
    width: usize,
    height: usize,
) -> Option<CutoutBandSpec> {
    let extent = match orientation {
        CutoutOrientation::Vertical => width,
        CutoutOrientation::Horizontal => height,
    };
    if extent <= MIN_CROP_SPAN_PX || !start_coord_doc.is_finite() || !end_coord_doc.is_finite() {
        return None;
    }

    let c_min = start_coord_doc.min(end_coord_doc).max(0.0);
    let c_max = start_coord_doc.max(end_coord_doc).max(0.0);
    let start_px = (c_min.round() as usize).min(extent);
    let end_px = (c_max.round() as usize).min(extent);
    if end_px <= start_px {
        return None;
    }

    let cut_span = end_px - start_px;
    if cut_span < MIN_CROP_SPAN_PX || cut_span >= extent {
        return None;
    }
    let remaining_extent = extent - cut_span;
    if remaining_extent < MIN_CROP_SPAN_PX {
        return None;
    }

    Some(CutoutBandSpec { orientation, start_px, end_px, cut_span, remaining_extent })
}

/// Maps a 1D coordinate across a straight cut `[cut_start, cut_end]`:
/// - Coordinates `<= cut_start` remain unchanged.
/// - Coordinates `>= cut_end` translate by `-cut_span` (`-(cut_end - cut_start)`).
/// - Coordinates strictly inside `(cut_start, cut_end)` clamp to the stitched seam `cut_start`.
pub fn translate_coord_for_cutout(coord: f32, cut_start: f32, cut_end: f32) -> f32 {
    let c0 = cut_start.min(cut_end);
    let c1 = cut_start.max(cut_end);
    let cut_span = (c1 - c0).max(0.0);
    if coord <= c0 {
        coord
    } else if coord >= c1 {
        coord - cut_span
    } else {
        c0
    }
}

/// Maps a 2D document coordinate `pt` across a vertical or horizontal cut-out band `[cut_start, cut_end]`.
pub fn translate_point_for_cutout(
    pt: Pos2,
    orientation: CutoutOrientation,
    cut_start: f32,
    cut_end: f32,
) -> Pos2 {
    match orientation {
        CutoutOrientation::Vertical => {
            Pos2::new(translate_coord_for_cutout(pt.x, cut_start, cut_end), pt.y)
        }
        CutoutOrientation::Horizontal => {
            Pos2::new(pt.x, translate_coord_for_cutout(pt.y, cut_start, cut_end))
        }
    }
}

/// Translates all annotations in `annotations` across a vertical or horizontal cut-out band `[cut_start, cut_end]`
/// so that annotations beyond the cut shift by `-cut_span`.
pub fn translate_annotations_for_cutout(
    annotations: &mut [AnnotationItem],
    orientation: CutoutOrientation,
    cut_start: f32,
    cut_end: f32,
) {
    for item in annotations.iter_mut() {
        match &mut item.kind {
            AnnotationKind::Rectangle { rect }
            | AnnotationKind::Ellipse { rect }
            | AnnotationKind::Redaction { rect, .. } => {
                let new_min = translate_point_for_cutout(rect.min, orientation, cut_start, cut_end);
                let new_max = translate_point_for_cutout(rect.max, orientation, cut_start, cut_end);
                *rect = Rect::from_min_max(new_min, new_max);
            }
            AnnotationKind::Line { start, end } | AnnotationKind::Arrow { start, end } => {
                *start = translate_point_for_cutout(*start, orientation, cut_start, cut_end);
                *end = translate_point_for_cutout(*end, orientation, cut_start, cut_end);
            }
            AnnotationKind::PointOfInterest { position, .. }
            | AnnotationKind::StepSequence { position, .. }
            | AnnotationKind::StatusStamp { position, .. } => {
                *position = translate_point_for_cutout(*position, orientation, cut_start, cut_end);
            }
            AnnotationKind::TextCallout { rect, leader_target, .. } => {
                let box_size = rect.size();
                let new_min = translate_point_for_cutout(rect.min, orientation, cut_start, cut_end);
                *rect = Rect::from_min_size(new_min, box_size);
                if let Some(target) = leader_target {
                    *target = translate_point_for_cutout(*target, orientation, cut_start, cut_end);
                }
            }
        }
    }
}

/// Translates all annotations in `annotations` by `-crop_origin_doc` after a rectangular canvas crop.
pub fn translate_annotations_for_crop(annotations: &mut [AnnotationItem], crop_origin_doc: Pos2) {
    let delta = vec2(-crop_origin_doc.x, -crop_origin_doc.y);
    for item in annotations.iter_mut() {
        item.translate_in_document(delta);
    }
}
