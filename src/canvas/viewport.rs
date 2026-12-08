//! 2D zoomable and pannable canvas viewport coordinate transforms.

use egui::{Pos2, Rect, Vec2, vec2};

use super::{
    DEFAULT_WHEEL_NOTCH_DELTA, MAX_CANVAS_ZOOM, MIN_CANVAS_ZOOM, WHEEL_ZOOM_DELTA_EPSILON,
    WHEEL_ZOOM_NOTCH_RATIO,
};

#[derive(Clone, Debug, PartialEq)]
pub struct CanvasViewport {
    /// Logical dimensions of the document/image in pixels.
    pub image_size: Vec2,
    /// Zoom factor (`1.0` = 100%, clamped to `[MIN_CANVAS_ZOOM, MAX_CANVAS_ZOOM]`).
    pub zoom: f32,
    /// Screen-space pan offset relative to the centered document origin.
    pub pan_offset: Vec2,
    /// Most recent viewport screen rectangle from the last rendered frame.
    pub last_viewport_rect: Option<Rect>,
    /// Most recent pointer position in document space (if inside the viewport).
    pub last_cursor_doc_pos: Option<Pos2>,
}

impl Default for CanvasViewport {
    fn default() -> Self {
        Self::new(Vec2::new(960.0, 540.0))
    }
}

impl CanvasViewport {
    /// Creates a new viewport for a document of `image_size` at 100% zoom and zero pan.
    pub fn new(image_size: Vec2) -> Self {
        let clamped_size = vec2(image_size.x.max(1.0), image_size.y.max(1.0));
        Self {
            image_size: clamped_size,
            zoom: 1.0,
            pan_offset: Vec2::ZERO,
            last_viewport_rect: None,
            last_cursor_doc_pos: None,
        }
    }

    /// Creates a viewport with explicit `image_size`, `zoom`, and `pan_offset`.
    pub fn with_zoom_and_pan(image_size: Vec2, zoom: f32, pan_offset: Vec2) -> Self {
        let clamped_size = vec2(image_size.x.max(1.0), image_size.y.max(1.0));
        Self {
            image_size: clamped_size,
            zoom: Self::clamp_zoom(zoom),
            pan_offset,
            last_viewport_rect: None,
            last_cursor_doc_pos: None,
        }
    }

    /// Clamps a zoom factor to finite bounds `[MIN_CANVAS_ZOOM, MAX_CANVAS_ZOOM]` (per `bvy-ui-002`).
    pub fn clamp_zoom(zoom: f32) -> f32 {
        if !zoom.is_finite() { 1.0 } else { zoom.clamp(MIN_CANVAS_ZOOM, MAX_CANVAS_ZOOM) }
    }

    /// Computes the proportional multiplicative zoom factor for a given `scroll_delta_y`.
    pub fn wheel_zoom_multiplier(scroll_delta_y: f32) -> f32 {
        if !scroll_delta_y.is_finite() || scroll_delta_y.abs() <= WHEEL_ZOOM_DELTA_EPSILON {
            return 1.0;
        }
        let normalized_notches = scroll_delta_y / DEFAULT_WHEEL_NOTCH_DELTA;
        let multiplier = WHEEL_ZOOM_NOTCH_RATIO.powf(normalized_notches);
        if multiplier.is_finite() && multiplier > 0.0 { multiplier } else { 1.0 }
    }

    /// Returns the integer zoom percentage (`25..=400`) corresponding to `self.zoom`.
    pub fn zoom_percent(&self) -> u32 {
        (Self::clamp_zoom(self.zoom) * 100.0).round() as u32
    }

    /// Sets the canvas zoom from an integer percentage (`25..=400`).
    pub fn set_zoom_percent(&mut self, percent: u32) {
        self.zoom = Self::clamp_zoom(percent as f32 / 100.0);
    }

    /// Resets zoom to 100% and centers the image in the viewport.
    pub fn reset_view(&mut self) {
        self.zoom = 1.0;
        self.pan_offset = Vec2::ZERO;
    }

    /// Computes the screen-space bounding rectangle of the image document inside `viewport_rect`.
    pub fn doc_rect_in_screen(&self, viewport_rect: Rect) -> Rect {
        let safe_size = vec2(self.image_size.x.max(1.0), self.image_size.y.max(1.0));
        let z = Self::clamp_zoom(self.zoom);
        let pan = if self.pan_offset.is_finite() { self.pan_offset } else { Vec2::ZERO };
        let scaled_size = safe_size * z;
        let center = viewport_rect.center() + pan;
        Rect::from_center_size(center, scaled_size)
    }

    /// Transforms a point from document (image pixel) space into screen space.
    pub fn doc_to_screen(&self, doc_pos: Pos2, viewport_rect: Rect) -> Pos2 {
        let doc_rect = self.doc_rect_in_screen(viewport_rect);
        let z = Self::clamp_zoom(self.zoom);
        doc_rect.min + doc_pos.to_vec2() * z
    }

    /// Transforms a point from screen space into document (image pixel) space.
    pub fn screen_to_doc(&self, screen_pos: Pos2, viewport_rect: Rect) -> Pos2 {
        let doc_rect = self.doc_rect_in_screen(viewport_rect);
        let z = Self::clamp_zoom(self.zoom);
        let rel = (screen_pos - doc_rect.min) / z;
        Pos2::new(rel.x, rel.y)
    }

    /// Computes and applies new `(zoom, pan_offset)` when zooming toward `anchor_screen` so the document
    /// coordinate beneath `anchor_screen` remains stationary on screen.
    pub fn zoom_toward(
        &mut self,
        viewport_rect: Rect,
        target_zoom: f32,
        anchor_screen: Pos2,
    ) -> (f32, Vec2) {
        let safe_size = vec2(self.image_size.x.max(1.0), self.image_size.y.max(1.0));
        let old_z = Self::clamp_zoom(self.zoom);
        let new_z = Self::clamp_zoom(target_zoom);
        let temp_vp = Self::with_zoom_and_pan(safe_size, old_z, self.pan_offset);
        let anchor_doc = temp_vp.screen_to_doc(anchor_screen, viewport_rect);
        let new_pan = anchor_screen - viewport_rect.center()
            + (safe_size * 0.5 - anchor_doc.to_vec2()) * new_z;
        self.zoom = new_z;
        self.pan_offset = new_pan;
        (new_z, new_pan)
    }

    /// Computes and applies the uniform fit-to-viewport `(zoom, pan_offset)` with non-zero dimension clamping (`bvy-cam-001`).
    pub fn fit_to_viewport(&mut self, viewport_rect: Rect, margin: f32) -> (f32, Vec2) {
        let avail_w = (viewport_rect.width() - margin * 2.0).max(1.0);
        let avail_h = (viewport_rect.height() - margin * 2.0).max(1.0);
        let img_w = self.image_size.x.max(1.0);
        let img_h = self.image_size.y.max(1.0);
        let raw_scale = (avail_w / img_w).min(avail_h / img_h);
        self.zoom = Self::clamp_zoom(raw_scale);
        self.pan_offset = Vec2::ZERO;
        (self.zoom, self.pan_offset)
    }

    /// Applies mouse wheel zoom centered on `pointer_screen` when not gated by an active UI overlay (`bvy-ui-001`).
    pub fn handle_wheel_zoom(
        &mut self,
        scroll_delta_y: f32,
        pointer_screen: Pos2,
        viewport_rect: Rect,
        blocked_by_overlay: bool,
    ) -> bool {
        if blocked_by_overlay
            || !scroll_delta_y.is_finite()
            || scroll_delta_y.abs() <= WHEEL_ZOOM_DELTA_EPSILON
            || !viewport_rect.contains(pointer_screen)
        {
            return false;
        }

        let step_multiplier = Self::wheel_zoom_multiplier(scroll_delta_y);
        let target_zoom = Self::clamp_zoom(self.zoom * step_multiplier);
        self.zoom_toward(viewport_rect, target_zoom, pointer_screen);
        true
    }
}
