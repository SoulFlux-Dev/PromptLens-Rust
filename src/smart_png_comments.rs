//! Serialization helpers for image-attached comments in Smart PNG state metadata.

use super::*;
use crate::canvas::{AttachedComment, CanvasContextMenuTarget};
use std::collections::BTreeMap;

pub(super) fn preserves_layer_identity(canvas: &CanvasState) -> bool {
    canvas.scene.attached_comments().iter().any(|note| match note.target {
        CanvasContextMenuTarget::PastedImageLayer(id) => {
            canvas.raster.pasted_layers.iter().any(|layer| layer.id == id)
        }
        _ => false,
    })
}

fn copy_baked_mask_pixels(
    target: &mut ColorImage,
    origin: [isize; 2],
    baked: &ColorImage,
    annotations: &[AnnotationItem],
) {
    for item in annotations {
        let AnnotationKind::Redaction { rect, .. } = item.kind else {
            continue;
        };
        let [x0, y0, x1, y1] =
            crate::canvas::CanvasRasterSurface::redaction_pixel_bounds(rect, baked.size);
        let left = (x0 as isize).max(origin[0]);
        let top = (y0 as isize).max(origin[1]);
        let right = (x1 as isize).min(origin[0] + target.width() as isize);
        let bottom = (y1 as isize).min(origin[1] + target.height() as isize);
        let width = target.width();
        for y in top..bottom {
            for x in left..right {
                target.pixels[(y - origin[1]) as usize * width + (x - origin[0]) as usize] =
                    baked.pixels[y as usize * baked.width() + x as usize];
            }
        }
    }
}

impl SmartPngMetadata {
    /// Same aggregate accounting as import, including the visible outer PNG.
    pub(super) fn validate_recovery_budget(
        &self,
        outer_size: [usize; 2],
    ) -> Result<(), SmartPngError> {
        let mut total = validate_image_dimensions(outer_size[0], outer_size[1])?;
        if let Some(base) = &self.clean_png_b64 {
            preflight_nested_png(base, &mut total)?;
        }
        for layer in &self.pasted_layers {
            preflight_nested_png(&layer.image_png_b64, &mut total)?;
        }
        Ok(())
    }

    pub(super) fn recovery_base(canvas: &CanvasState, baked: Option<&ColorImage>) -> ColorImage {
        let Some(baked) = baked else {
            return canvas.raster.image_data.clone();
        };
        if !preserves_layer_identity(canvas) {
            return baked.clone();
        }
        let mut base = canvas.raster.image_data.clone();
        copy_baked_mask_pixels(&mut base, [0, 0], baked, &canvas.scene.annotations);
        base
    }

    pub(super) fn write_attached_comments(&self, out: &mut String) {
        out.push_str(",\"attached_comments\":[");
        for (index, note) in self.attached_comments.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            let (kind, target) = match note.target {
                CanvasContextMenuTarget::Annotation(id) => ("annotation", id),
                CanvasContextMenuTarget::PastedImageLayer(id) => ("image", id),
            };
            out.push_str(&format!("{{\"id\":{},\"target_id\":{}", note.id, target));
            push_json_kv_str(out, "target_kind", kind, false);
            push_json_kv_str(out, "text", &note.text, false);
            out.push('}');
        }
        out.push(']');
    }

    pub(super) fn parse_attached_comments(
        obj: &BTreeMap<String, JsonValue>,
    ) -> Result<Vec<AttachedComment>, SmartPngError> {
        let Some(value) = obj.get("attached_comments") else {
            return Ok(Vec::new());
        };
        let invalid = || SmartPngError::InvalidJson("Invalid attached comment".to_owned());
        let array = value.as_array().ok_or_else(invalid)?;
        let mut notes = Vec::with_capacity(array.len());
        for value in array {
            let note = value.as_object().ok_or_else(invalid)?;
            let id = note.get("id").and_then(JsonValue::as_u64).ok_or_else(invalid)?;
            let target_id =
                note.get("target_id").and_then(JsonValue::as_u64).ok_or_else(invalid)?;
            let target = match note.get("target_kind").and_then(JsonValue::as_str) {
                Some("annotation") => CanvasContextMenuTarget::Annotation(target_id),
                Some("image") => CanvasContextMenuTarget::PastedImageLayer(target_id),
                _ => return Err(invalid()),
            };
            let text = note.get("text").and_then(JsonValue::as_str).ok_or_else(invalid)?.to_owned();
            notes.push(AttachedComment { id, target, text });
        }
        Ok(notes)
    }

    pub(super) fn validate_attached_comments(&self) -> Result<(), SmartPngError> {
        if !crate::canvas::AnnotationScene::valid_comment_identities(
            self.annotations.iter().map(|item| item.id),
            self.pasted_layers
                .iter()
                .map(|layer| layer.id)
                .chain(self.flattened_image_targets.iter().map(|target| target.id)),
            &self.attached_comments,
        ) {
            return Err(SmartPngError::InvalidJson(
                "Invalid comment identity or target".to_owned(),
            ));
        }
        for target in &self.flattened_image_targets {
            let rect = target.rect;
            if !rect.is_finite()
                || !rect.is_positive()
                || rect.min.x < 0.0
                || rect.min.y < 0.0
                || rect.max.x > self.image_width as f32
                || rect.max.y > self.image_height as f32
            {
                return Err(SmartPngError::InvalidJson(
                    "Invalid flattened image target bounds".to_owned(),
                ));
            }
        }
        Ok(())
    }

    pub(super) fn write_flattened_image_targets(&self, out: &mut String) {
        out.push_str(",\"flattened_image_targets\":[");
        for (index, target) in self.flattened_image_targets.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            out.push_str(&format!(
                "{{\"id\":{},\"rect_px\":[{},{},{},{}]}}",
                target.id,
                format_json_f32(target.rect.min.x),
                format_json_f32(target.rect.min.y),
                format_json_f32(target.rect.max.x),
                format_json_f32(target.rect.max.y)
            ));
        }
        out.push(']');
    }

    pub(super) fn parse_flattened_image_targets(
        obj: &BTreeMap<String, JsonValue>,
    ) -> Result<Vec<crate::canvas::FlattenedImageTarget>, SmartPngError> {
        let Some(value) = obj.get("flattened_image_targets") else {
            return Ok(Vec::new());
        };
        let invalid = || SmartPngError::InvalidJson("Invalid flattened image target".to_owned());
        let array = value.as_array().ok_or_else(invalid)?;
        let mut targets = Vec::with_capacity(array.len());
        for value in array {
            let target = value.as_object().ok_or_else(invalid)?;
            let id = target.get("id").and_then(JsonValue::as_u64).ok_or_else(invalid)?;
            let rect = target.get("rect_px").and_then(JsonValue::as_array).ok_or_else(invalid)?;
            if rect.len() != 4 {
                return Err(invalid());
            }
            let mut coords = [0.0; 4];
            for (coord, value) in coords.iter_mut().zip(rect) {
                *coord = value.as_f32().ok_or_else(invalid)?;
            }
            targets.push(crate::canvas::FlattenedImageTarget {
                id,
                rect: Rect::from_min_max(
                    Pos2::new(coords[0], coords[1]),
                    Pos2::new(coords[2], coords[3]),
                ),
            });
        }
        Ok(targets)
    }
}

/// Recovery uses exactly the displayed samples. Protected source pixels, including
/// unused high-resolution samples, never survive in the stored layer image.
/// Rule Authority: extend recovery preparation to own both bitmap and placement.
pub(super) fn comment_layer_source(
    canvas: &CanvasState,
    layer: &crate::history::PastedImageLayer,
    baked: Option<&ColorImage>,
) -> Option<(ColorImage, Rect)> {
    let Some(baked) = baked else {
        return Some((layer.image.clone(), layer.rect));
    };
    if !preserves_layer_identity(canvas) {
        return None;
    }
    let (mut image, rect) = crate::canvas::CanvasRasterSurface::rasterize_pasted_layer(layer);
    let origin = [rect.min.x as isize, rect.min.y as isize];
    copy_baked_mask_pixels(&mut image, origin, baked, &canvas.scene.annotations);
    Some((image, rect))
}

#[cfg(test)]
#[path = "smart_png_comments_tests.rs"]
mod tests;
