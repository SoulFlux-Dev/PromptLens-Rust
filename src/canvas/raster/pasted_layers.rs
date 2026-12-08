//! Pasted-image layer sampling, coverage checks, and isolated-layer rasterization.
use super::*;

impl CanvasRasterSurface {
    /// Match egui's LINEAR, clamp-to-edge sampling in premultiplied gamma space.
    pub(super) fn pasted_layer_pixel_at(
        layer: &PastedImageLayer,
        x: usize,
        y: usize,
    ) -> Option<Color32> {
        let [width, height] = layer.image.size;
        let center = Pos2::new(x as f32 + 0.5, y as f32 + 0.5);
        if width == 0
            || height == 0
            || !layer.rect.is_finite()
            || !layer.rect.is_positive()
            || !layer.rect.contains(center)
            || center.x >= layer.rect.max.x
            || center.y >= layer.rect.max.y
        {
            return None;
        }
        let axis = |p: f32, min: f32, span: f32, len: usize| {
            ((p - min) / span * len as f32 - 0.5).clamp(0.0, (len - 1) as f32)
        };
        let sx = axis(center.x, layer.rect.min.x, layer.rect.width(), width);
        let sy = axis(center.y, layer.rect.min.y, layer.rect.height(), height);
        let (x0, y0) = (sx.floor() as usize, sy.floor() as usize);
        let (x1, y1) = ((x0 + 1).min(width - 1), (y0 + 1).min(height - 1));
        let (tx, ty) = (sx.fract(), sy.fract());
        let samples = [
            layer.image[(x0, y0)],
            layer.image[(x1, y0)],
            layer.image[(x0, y1)],
            layer.image[(x1, y1)],
        ];
        let weights = [(1.0 - tx) * (1.0 - ty), tx * (1.0 - ty), (1.0 - tx) * ty, tx * ty];
        let rgba: [u8; 4] = std::array::from_fn(|channel| {
            samples
                .iter()
                .zip(weights)
                .map(|(color, weight)| color[channel] as f32 * weight)
                .sum::<f32>()
                .round() as u8
        });
        Some(Color32::from_rgba_premultiplied(rgba[0], rgba[1], rgba[2], rgba[3]))
    }

    /// Produces a copy of `self.image_data` with all movable `pasted_layers` composited in z-order.
    pub fn composite_with_pasted_layers(&self) -> ColorImage {
        self.composite_pasted_layers(None)
    }

    /// Shared raster authority for merging one layer or flattening all image layers.
    pub(crate) fn composite_pasted_layers(&self, target: Option<AnnotationId>) -> ColorImage {
        let mut composited = self.image_data.clone();
        let cw = composited.size[0];
        let ch = composited.size[1];
        for layer in &self.pasted_layers {
            if target.is_some_and(|id| id != layer.id) {
                continue;
            }
            if !layer.rect.is_finite() {
                continue;
            }
            let ([x, y], [width, height]) = Self::pasted_layer_raster_bounds(layer);
            let left = x.clamp(0, cw as isize) as usize;
            let top = y.clamp(0, ch as isize) as usize;
            let right = (x + width as isize).clamp(0, cw as isize) as usize;
            let bottom = (y + height as isize).clamp(0, ch as isize) as usize;
            for y in top..bottom {
                for x in left..right {
                    if let Some(src_px) = Self::pasted_layer_pixel_at(layer, x, y) {
                        let pixel = &mut composited.pixels[y * cw + x];
                        *pixel = pixel.blend(src_px);
                    }
                }
            }
        }
        composited
    }

    pub(crate) fn pasted_layer_raster_bounds(layer: &PastedImageLayer) -> ([isize; 2], [usize; 2]) {
        let origin = [layer.rect.min.x.floor() as isize, layer.rect.min.y.floor() as isize];
        let end = [layer.rect.max.x.ceil() as isize, layer.rect.max.y.ceil() as isize];
        (origin, [(end[0] - origin[0]).max(1) as usize, (end[1] - origin[1]).max(1) as usize])
    }

    /// Rasterize the original transform, returning pixels and their matching document bounds.
    /// Transparent edge pixels keep conservative coverage from changing visible geometry.
    pub(crate) fn rasterize_pasted_layer(layer: &PastedImageLayer) -> (ColorImage, Rect) {
        let ([x, y], size) = Self::pasted_layer_raster_bounds(layer);
        let origin = Pos2::new(x as f32, y as f32);
        let mut isolated = Self::from_color_image(ColorImage::filled(size, Color32::TRANSPARENT));
        let mut local_layer = layer.clone();
        local_layer.rect = layer.rect.translate(-origin.to_vec2());
        isolated.pasted_layers.push(local_layer);
        (
            isolated.composite_with_pasted_layers(),
            Rect::from_min_size(origin, vec2(size[0] as f32, size[1] as f32)),
        )
    }

    pub(crate) fn redaction_pixel_bounds(rect: Rect, size: [usize; 2]) -> [usize; 4] {
        [
            (rect.min.x.floor().max(0.0) as usize).min(size[0]),
            (rect.min.y.floor().max(0.0) as usize).min(size[1]),
            (rect.max.x.ceil().max(0.0) as usize).min(size[0]),
            (rect.max.y.ceil().max(0.0) as usize).min(size[1]),
        ]
    }
}
