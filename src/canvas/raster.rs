//! Canvas raster authority. State remains with the existing canvas owners.
use super::*;

mod pasted_layers;

impl CanvasRasterSurface {
    /// Creates a new raster surface with a synthetic studio preview grid and logical `image_size`.
    pub fn new_preview(image_size: Vec2) -> Self {
        let doc_size = vec2(image_size.x.max(1.0), image_size.y.max(1.0));
        let safe_w = (image_size.x.max(16.0) as usize).min(256);
        let safe_h = (image_size.y.max(16.0) as usize).min(256);
        let image_data = Self::synthesize_preview_image(safe_w, safe_h);
        let mut base_image_data = image_data.clone();
        base_image_data.source_size = doc_size;
        Self {
            image_data,
            base_image_data,
            base_image_offset: Pos2::ZERO,
            texture_handle: None,
            pasted_layers: Vec::new(),
            selected_pasted_layer_id: None,
        }
    }

    /// Creates a clean uniform blank sketchpad raster surface of `(width, height)` filled with `bg_color`.
    pub fn new_blank_sketchpad(width: u32, height: u32, bg_color: Color32) -> Self {
        let w = width.max(1) as usize;
        let h = height.max(1) as usize;
        let image_data = Self::synthesize_blank_sketchpad_image(w, h, bg_color);
        Self::from_color_image(image_data)
    }

    /// Creates a `CanvasRasterSurface` directly from an existing `ColorImage` with 1:1 pixel dimensions.
    pub fn from_color_image(image: ColorImage) -> Self {
        let base_image_data = image.clone();
        Self {
            image_data: image,
            base_image_data,
            base_image_offset: Pos2::ZERO,
            texture_handle: None,
            pasted_layers: Vec::new(),
            selected_pasted_layer_id: None,
        }
    }

    /// Resets this raster surface in place to a clean blank sketchpad of `(width, height)` with `bg_color`.
    pub fn reset_to_blank_sketchpad(&mut self, width: u32, height: u32, bg_color: Color32) {
        let w = width.max(1) as usize;
        let h = height.max(1) as usize;
        self.replace_base_image(Self::synthesize_blank_sketchpad_image(w, h, bg_color));
        self.clear_pasted_layers();
    }

    /// Replaces the base capture bitmap and composited bitmap with `image`, resetting `base_image_offset` to `Pos2::ZERO`
    /// and invalidating `texture_handle`.
    pub fn replace_base_image(&mut self, image: ColorImage) {
        self.base_image_data = image.clone();
        self.base_image_offset = Pos2::ZERO;
        self.image_data = image;
        self.texture_handle = None;
    }

    /// Clears all movable pasted image layers, deselects `selected_pasted_layer_id`, and invalidates `texture_handle`.
    pub fn clear_pasted_layers(&mut self) {
        self.pasted_layers.clear();
        self.selected_pasted_layer_id = None;
        self.texture_handle = None;
    }

    /// Invalidates the cached GPU texture handle so the next frame re-uploads `self.image_data`.
    pub fn invalidate_texture(&mut self) {
        self.texture_handle = None;
    }

    /// Ensures GPU/CPU `TextureHandle`s are initialized for the canvas document bitmap and all movable pasted image layers.
    pub fn ensure_textures(&mut self, ctx: &egui::Context) {
        if self.texture_handle.is_none() {
            self.texture_handle = Some(ctx.load_texture(
                "soulsnip_canvas_document",
                self.image_data.clone(),
                TextureOptions::LINEAR,
            ));
        }
        for layer in &mut self.pasted_layers {
            if layer.texture_handle.is_none() {
                layer.texture_handle = Some(ctx.load_texture(
                    format!("soulsnip_pasted_layer_{}", layer.id),
                    layer.image.clone(),
                    TextureOptions::LINEAR,
                ));
            }
        }
    }

    /// Returns the raw pixel buffer pointer of `image_data` to verify zero bitmap reallocation or cloning.
    pub fn bitmap_pixel_ptr(&self) -> *const Color32 {
        self.image_data.pixels.as_ptr()
    }

    /// Returns the untouched raw source pixel at `(x, y)` from `image_data`.
    pub fn raw_pixel_at(&self, x: usize, y: usize) -> Option<Color32> {
        let w = self.image_data.size[0];
        let h = self.image_data.size[1];
        if x < w && y < h { self.image_data.pixels.get(y * w + x).copied() } else { None }
    }

    /// Returns the logical pixel dimensions `(width, height)` of the base capture image.
    pub fn base_image_logical_size(&self) -> Vec2 {
        let w = self
            .base_image_data
            .source_size
            .x
            .max(self.base_image_data.size[0] as f32)
            .round()
            .max(1.0);
        let h = self
            .base_image_data
            .source_size
            .y
            .max(self.base_image_data.size[1] as f32)
            .round()
            .max(1.0);
        vec2(w, h)
    }

    /// Ensures `self.base_image_data` has pixel dimensions matching `base_image_logical_size`.
    pub fn ensure_base_document_resolution(&mut self) {
        let logical = self.base_image_logical_size();
        let base_w = logical.x as usize;
        let base_h = logical.y as usize;
        if self.base_image_offset == Pos2::ZERO && self.image_data.size == [base_w, base_h] {
            self.base_image_data = self.image_data.clone();
            self.base_image_data.source_size = logical;
            return;
        }
        if self.base_image_data.size != [base_w, base_h] {
            let old_w = self.base_image_data.size[0].max(1);
            let old_h = self.base_image_data.size[1].max(1);
            let mut pixels = Vec::with_capacity(base_w * base_h);
            for y in 0..base_h {
                let src_y = (y * old_h / base_h).min(old_h - 1);
                for x in 0..base_w {
                    let src_x = (x * old_w / base_w).min(old_w - 1);
                    let px = self
                        .base_image_data
                        .pixels
                        .get(src_y * old_w + src_x)
                        .copied()
                        .unwrap_or(Color32::BLACK);
                    pixels.push(px);
                }
            }
            self.base_image_data =
                ColorImage { size: [base_w, base_h], source_size: logical, pixels };
        }
    }

    /// Ensures `self.image_data` has pixel dimensions matching `viewport_image_size` before executing
    /// a pixel-exact crop or splice when `self.image_data` was initialized with the capped preview size.
    pub fn ensure_document_resolution_image(&mut self, viewport_image_size: Vec2) {
        let doc_w = viewport_image_size.x.round().max(1.0) as usize;
        let doc_h = viewport_image_size.y.round().max(1.0) as usize;
        if self.image_data.size != [doc_w, doc_h] {
            let old_w = self.image_data.size[0].max(1);
            let old_h = self.image_data.size[1].max(1);
            let mut pixels = Vec::with_capacity(doc_w * doc_h);
            for y in 0..doc_h {
                let src_y = (y * old_h / doc_h).min(old_h - 1);
                for x in 0..doc_w {
                    let src_x = (x * old_w / doc_w).min(old_w - 1);
                    let px = self
                        .image_data
                        .pixels
                        .get(src_y * old_w + src_x)
                        .copied()
                        .unwrap_or(Color32::BLACK);
                    pixels.push(px);
                }
            }
            self.image_data = ColorImage {
                size: [doc_w, doc_h],
                source_size: vec2(doc_w as f32, doc_h as f32),
                pixels,
            };
            self.texture_handle = None;
            if self.pasted_layers.is_empty() && self.base_image_offset == Pos2::ZERO {
                self.base_image_data = self.image_data.clone();
            }
        }
        self.ensure_base_document_resolution();
    }

    /// Computes the union bounding box in current document coordinates encompassing the base capture rect
    /// (`Rect::from_min_size(self.base_image_offset, self.base_image_logical_size())`) and all active
    /// movable `pasted_layers`.
    pub fn compute_auto_canvas_union_rect(&self) -> Rect {
        let base_size = self.base_image_logical_size();
        let base_min =
            Pos2::new(self.base_image_offset.x.round(), self.base_image_offset.y.round());
        let mut min_x = base_min.x;
        let mut min_y = base_min.y;
        let mut max_x = base_min.x + base_size.x;
        let mut max_y = base_min.y + base_size.y;

        for layer in &self.pasted_layers {
            if !layer.rect.is_finite() {
                continue;
            }
            // Automatic expansion and compositing must cover the same edge pixels.
            // Explicit crops retain their current bounds until a layer edit requests resizing.
            let ([x, y], [width, height]) = Self::pasted_layer_raster_bounds(layer);
            let (l_min_x, l_min_y) = (x as f32, y as f32);
            let l_max_x = l_min_x + width as f32;
            let l_max_y = l_min_y + height as f32;
            min_x = min_x.min(l_min_x);
            min_y = min_y.min(l_min_y);
            max_x = max_x.max(l_max_x);
            max_y = max_y.max(l_max_y);
        }

        Rect::from_min_max(
            Pos2::new(min_x, min_y),
            Pos2::new(max_x.max(min_x + 1.0), max_y.max(min_y + 1.0)),
        )
    }

    /// Rebuilds `self.image_data` of dimensions `(new_w, new_h)` from `self.base_image_data` and `self.base_image_offset`.
    pub fn rebuild_canvas_image_from_base(&mut self, new_w: usize, new_h: usize) {
        if self.base_image_offset == Pos2::ZERO && self.base_image_data.size == [new_w, new_h] {
            self.image_data = self.base_image_data.clone();
            return;
        }
        let mut pixels = vec![DEFAULT_SKETCHPAD_BG_COLOR; new_w * new_h];
        let base_w = self.base_image_data.size[0];
        let base_h = self.base_image_data.size[1];
        let ox = self.base_image_offset.x.round() as isize;
        let oy = self.base_image_offset.y.round() as isize;
        for by in 0..base_h {
            let dst_y = oy + by as isize;
            if dst_y < 0 || dst_y >= new_h as isize {
                continue;
            }
            let src_row = by * base_w;
            let dst_row = dst_y as usize * new_w;
            for bx in 0..base_w {
                let dst_x = ox + bx as isize;
                if dst_x < 0 || dst_x >= new_w as isize {
                    continue;
                }
                if let Some(&px) = self.base_image_data.pixels.get(src_row + bx) {
                    pixels[dst_row + dst_x as usize] = px;
                }
            }
        }
        self.image_data = ColorImage {
            size: [new_w, new_h],
            source_size: vec2(new_w as f32, new_h as f32),
            pixels,
        };
    }

    /// Synchronizes `self.base_image_data` with `self.image_data` after applying or unapplying a `CanvasCommand::PatchImageRegion`.
    pub fn sync_base_image_from_patch_command(
        &mut self,
        cmd: &CanvasCommand,
        viewport_image_size: Vec2,
    ) {
        if let CanvasCommand::PatchImageRegion { x, y, width, height, .. } = cmd {
            if self.base_image_offset == Pos2::ZERO && self.pasted_layers.is_empty() {
                self.base_image_data = self.image_data.clone();
                self.base_image_data.source_size = viewport_image_size;
                return;
            }
            let ox = self.base_image_offset.x.round() as isize;
            let oy = self.base_image_offset.y.round() as isize;
            let cw = self.image_data.size[0];
            let ch = self.image_data.size[1];
            let bw = self.base_image_data.size[0];
            let bh = self.base_image_data.size[1];
            for ry in 0..*height {
                let cy = *y + ry;
                if cy >= ch {
                    break;
                }
                let by = cy as isize - oy;
                if by < 0 || (by as usize) >= bh {
                    continue;
                }
                for rx in 0..*width {
                    let cx = *x + rx;
                    if cx >= cw {
                        break;
                    }
                    let bx = cx as isize - ox;
                    if bx < 0 || (bx as usize) >= bw {
                        continue;
                    }
                    if let Some(&px) = self.image_data.pixels.get(cy * cw + cx)
                        && let Some(bpx) =
                            self.base_image_data.pixels.get_mut(by as usize * bw + bx as usize)
                    {
                        *bpx = px;
                    }
                }
            }
        }
    }

    /// Hit-tests all movable pasted image layers in reverse paint order (topmost first) at `doc_pos`.
    pub fn hit_test_topmost_pasted_layer(&self, doc_pos: Pos2) -> Option<AnnotationId> {
        self.pasted_layers.iter().rev().find(|l| l.rect.contains(doc_pos)).map(|l| l.id)
    }

    /// Returns the effective rendered pixel at `(x, y)` after evaluating movable `pasted_layers`
    /// and non-destructive `Redaction` layers without mutating `self.image_data`.
    pub fn effective_pixel_at(
        &self,
        x: usize,
        y: usize,
        annotations: &[AnnotationItem],
    ) -> Option<Color32> {
        let w = self.image_data.size[0];
        let h = self.image_data.size[1];
        if x >= w || y >= h {
            return None;
        }

        let composite_pixel_at = |px: usize, py: usize| -> Option<Color32> {
            let mut pixel = self.raw_pixel_at(px, py)?;
            for layer in &self.pasted_layers {
                if let Some(source) = Self::pasted_layer_pixel_at(layer, px, py) {
                    pixel = pixel.blend(source);
                }
            }
            Some(pixel)
        };

        for item in annotations.iter().rev() {
            if let AnnotationKind::Redaction { rect, mode, block_size, .. } = item.kind {
                let x_start = (rect.min.x.floor().max(0.0) as usize).min(w);
                let y_start = (rect.min.y.floor().max(0.0) as usize).min(h);
                let x_end = (rect.max.x.ceil().max(0.0) as usize).min(w);
                let y_end = (rect.max.y.ceil().max(0.0) as usize).min(h);
                if x >= x_start && x < x_end && y >= y_start && y < y_end {
                    return match mode {
                        RedactionMode::Blackout => Some(Color32::BLACK),
                        RedactionMode::Pixelate => {
                            let step = block_size
                                .clamp(MIN_REDACTION_BLOCK_SIZE, MAX_REDACTION_BLOCK_SIZE)
                                as usize;
                            let bx = x_start + ((x - x_start) / step) * step;
                            let by = y_start + ((y - y_start) / step) * step;
                            let cx_end = (bx + step).min(x_end);
                            let cy_end = (by + step).min(y_end);
                            let mut r_sum: u64 = 0;
                            let mut g_sum: u64 = 0;
                            let mut b_sum: u64 = 0;
                            let mut count: u64 = 0;
                            for sy in by..cy_end {
                                for sx in bx..cx_end {
                                    if let Some(c) = composite_pixel_at(sx, sy) {
                                        r_sum += c.r() as u64;
                                        g_sum += c.g() as u64;
                                        b_sum += c.b() as u64;
                                        count += 1;
                                    }
                                }
                            }
                            Some(match r_sum.checked_div(count) {
                                None => Color32::BLACK,
                                Some(r) => Color32::from_rgb(
                                    r as u8,
                                    (g_sum / count) as u8,
                                    (b_sum / count) as u8,
                                ),
                            })
                        }
                    };
                }
            }
        }

        composite_pixel_at(x, y)
    }

    /// Bakes all movable `pasted_layers` and `Redaction` masks into a cloned `ColorImage` assuming
    /// canvas bounds are already synchronized with `compute_auto_canvas_union_rect`.
    pub fn bake_redacted_image_aligned(&self, annotations: &[AnnotationItem]) -> ColorImage {
        let composited = self.composite_with_pasted_layers();
        Self::bake_redactions_into_image(&composited, annotations)
    }

    /// Produces a copy of `self.image_data` with all active movable `pasted_layers` and `Redaction` masks baked in for export
    /// while leaving `self.image_data` untouched in memory.
    pub fn bake_redacted_image(
        &self,
        viewport_image_size: Vec2,
        annotations: &[AnnotationItem],
    ) -> ColorImage {
        let union_rect = self.compute_auto_canvas_union_rect();
        if union_rect.min.to_vec2().length_sq() > 1e-6
            || (union_rect.size() - viewport_image_size).length_sq() > 1e-6
        {
            let shift = -union_rect.min.to_vec2();
            let new_w = union_rect.width().round().max(1.0) as usize;
            let new_h = union_rect.height().round().max(1.0) as usize;
            let mut aligned_raster = self.clone();
            aligned_raster.ensure_base_document_resolution();
            let mut aligned_annotations = annotations.to_vec();
            if shift.length_sq() > 1e-6 {
                aligned_raster.base_image_offset += shift;
                aligned_raster.base_image_offset = Pos2::new(
                    aligned_raster.base_image_offset.x.round(),
                    aligned_raster.base_image_offset.y.round(),
                );
                for layer in &mut aligned_raster.pasted_layers {
                    layer.rect = layer.rect.translate(shift);
                }
                for item in &mut aligned_annotations {
                    item.translate_in_document(shift);
                }
            }
            aligned_raster.rebuild_canvas_image_from_base(new_w, new_h);
            return aligned_raster.bake_redacted_image_aligned(&aligned_annotations);
        }
        self.bake_redacted_image_aligned(annotations)
    }

    /// Synthesizes a clean uniform background image for the blank sketchpad canvas.
    pub fn synthesize_blank_sketchpad_image(
        width: usize,
        height: usize,
        bg_color: Color32,
    ) -> ColorImage {
        let w = width.max(1);
        let h = height.max(1);
        ColorImage {
            size: [w, h],
            source_size: Vec2::new(w as f32, h as f32),
            pixels: vec![bg_color; w * h],
        }
    }

    /// Synthesizes a dark studio grid pattern image for the default document canvas surface.
    pub fn synthesize_preview_image(width: usize, height: usize) -> ColorImage {
        let mut pixels = Vec::with_capacity(width * height);
        for y in 0..height {
            for x in 0..width {
                let is_major_grid = (x % 32 == 0) || (y % 32 == 0);
                let is_checker = ((x / 16) + (y / 16)) % 2 == 0;
                let color = if is_major_grid {
                    Color32::from_rgb(44, 50, 62)
                } else if is_checker {
                    Color32::from_rgb(30, 34, 42)
                } else {
                    Color32::from_rgb(26, 30, 37)
                };
                pixels.push(color);
            }
        }
        ColorImage {
            size: [width, height],
            source_size: Vec2::new(width as f32, height as f32),
            pixels,
        }
    }

    /// Non-destructively samples the average RGBA color in `[x_min..x_max, y_min..y_max]` from `image`.
    pub fn sample_region_average_color(
        image: &ColorImage,
        x_min: usize,
        y_min: usize,
        x_max: usize,
        y_max: usize,
    ) -> Color32 {
        let w = image.size[0];
        let h = image.size[1];
        if w == 0 || h == 0 {
            return Color32::BLACK;
        }
        let x0 = x_min.min(w);
        let y0 = y_min.min(h);
        let x1 = x_max.min(w).max(x0);
        let y1 = y_max.min(h).max(y0);
        if x0 >= x1 || y0 >= y1 {
            return Color32::BLACK;
        }

        let mut r_sum: u64 = 0;
        let mut g_sum: u64 = 0;
        let mut b_sum: u64 = 0;
        let mut a_sum: u64 = 0;
        let mut count: u64 = 0;

        for y in y0..y1 {
            let row_offset = y * w;
            for x in x0..x1 {
                if let Some(px) = image.pixels.get(row_offset + x) {
                    let [r, g, b, a] = px.to_array();
                    r_sum += r as u64;
                    g_sum += g as u64;
                    b_sum += b as u64;
                    a_sum += a as u64;
                    count += 1;
                }
            }
        }

        match r_sum.checked_div(count) {
            None => Color32::BLACK,
            Some(r) => Color32::from_rgba_unmultiplied(
                r as u8,
                (g_sum / count) as u8,
                (b_sum / count) as u8,
                (a_sum / count) as u8,
            ),
        }
    }

    /// Computes the non-destructive pixelated mosaic grid cells over `doc_rect` by sampling `image`.
    pub fn compute_pixelated_mosaic_cells(
        image: &ColorImage,
        doc_rect: Rect,
        block_size: u32,
    ) -> Vec<RedactionMosaicCell> {
        let w = image.size[0];
        let h = image.size[1];
        if w == 0 || h == 0 {
            return Vec::new();
        }

        let step = block_size.clamp(MIN_REDACTION_BLOCK_SIZE, MAX_REDACTION_BLOCK_SIZE) as usize;
        let [x_start, y_start, x_end, y_end] = Self::redaction_pixel_bounds(doc_rect, [w, h]);
        if x_start >= x_end || y_start >= y_end {
            return Vec::new();
        }

        let cols = (x_end - x_start).div_ceil(step);
        let rows = (y_end - y_start).div_ceil(step);
        let mut cells = Vec::with_capacity(cols * rows);

        let mut by = y_start;
        while by < y_end {
            let cy_end = (by + step).min(y_end);
            let mut bx = x_start;
            while bx < x_end {
                let cx_end = (bx + step).min(x_end);
                let color = Self::sample_region_average_color(image, bx, by, cx_end, cy_end);
                cells.push(RedactionMosaicCell {
                    doc_rect: Rect::from_min_max(
                        Pos2::new(bx as f32, by as f32),
                        Pos2::new(cx_end as f32, cy_end as f32),
                    ),
                    color,
                });
                bx = cx_end;
            }
            by = cy_end;
        }

        cells
    }

    /// Applies a single redaction box (`Pixelate` or `Blackout`) onto a mutable export `ColorImage` copy.
    pub fn apply_redaction_to_image(
        target: &mut ColorImage,
        rect: Rect,
        mode: RedactionMode,
        block_size: u32,
    ) {
        let w = target.size[0];
        let h = target.size[1];
        if w == 0 || h == 0 {
            return;
        }
        let [x_start, y_start, x_end, y_end] = Self::redaction_pixel_bounds(rect, [w, h]);
        if x_start >= x_end || y_start >= y_end {
            return;
        }

        match mode {
            RedactionMode::Blackout => {
                for y in y_start..y_end {
                    let row = y * w;
                    for x in x_start..x_end {
                        target.pixels[row + x] = Color32::BLACK;
                    }
                }
            }
            RedactionMode::Pixelate => {
                let cells = Self::compute_pixelated_mosaic_cells(target, rect, block_size);
                for cell in cells {
                    let cx0 = (cell.doc_rect.min.x as usize).min(w);
                    let cy0 = (cell.doc_rect.min.y as usize).min(h);
                    let cx1 = (cell.doc_rect.max.x as usize).min(w);
                    let cy1 = (cell.doc_rect.max.y as usize).min(h);
                    for y in cy0..cy1 {
                        let row = y * w;
                        for x in cx0..cx1 {
                            target.pixels[row + x] = cell.color;
                        }
                    }
                }
            }
        }
    }

    /// Clones `raw_image` and bakes all `AnnotationKind::Redaction` masks into the returned copy
    /// without mutating `raw_image`.
    pub fn bake_redactions_into_image(
        raw_image: &ColorImage,
        annotations: &[AnnotationItem],
    ) -> ColorImage {
        let mut baked = raw_image.clone();
        for item in annotations {
            if let AnnotationKind::Redaction { rect, mode, block_size, .. } = item.kind {
                Self::apply_redaction_to_image(&mut baked, rect, mode, block_size);
            }
        }
        baked
    }

    /// Crops `source` to the rectangular region `crop_rect_doc` in document coordinates, returning
    /// `(cropped_image, resolved_pixel_rect)`.
    pub fn crop_canvas_image(
        source: &ColorImage,
        crop_rect_doc: Rect,
    ) -> Option<(ColorImage, Rect)> {
        let w = source.size[0];
        let h = source.size[1];
        if w < MIN_CROP_SPAN_PX || h < MIN_CROP_SPAN_PX {
            return None;
        }

        let norm = Rect::from_two_pos(crop_rect_doc.min, crop_rect_doc.max);
        let x0 = (norm.min.x.round().max(0.0) as usize).min(w);
        let y0 = (norm.min.y.round().max(0.0) as usize).min(h);
        let x1 = (norm.max.x.round().max(0.0) as usize).min(w);
        let y1 = (norm.max.y.round().max(0.0) as usize).min(h);

        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let new_w = x1 - x0;
        let new_h = y1 - y0;
        if new_w < MIN_CROP_SPAN_PX || new_h < MIN_CROP_SPAN_PX {
            return None;
        }

        let mut pixels = Vec::with_capacity(new_w * new_h);
        for y in y0..y1 {
            let row_start = y * w + x0;
            let row_end = y * w + x1;
            pixels.extend_from_slice(&source.pixels[row_start..row_end]);
        }

        let cropped = ColorImage {
            size: [new_w, new_h],
            source_size: vec2(new_w as f32, new_h as f32),
            pixels,
        };
        let resolved_rect =
            Rect::from_min_max(Pos2::new(x0 as f32, y0 as f32), Pos2::new(x1 as f32, y1 as f32));
        Some((cropped, resolved_rect))
    }

    /// Cleanly slices out a straight vertical or horizontal band `[start_px..end_px]` from `source`
    /// and stitches the remaining sections seamlessly together.
    pub fn splice_image_cutout(
        source: &ColorImage,
        orientation: CutoutOrientation,
        start_px: usize,
        end_px: usize,
    ) -> Option<ColorImage> {
        let w = source.size[0];
        let h = source.size[1];
        let spec = resolve_cutout_band(orientation, start_px as f32, end_px as f32, w, h)?;

        match orientation {
            CutoutOrientation::Vertical => {
                let new_w = spec.remaining_extent;
                let mut pixels = Vec::with_capacity(new_w * h);
                for y in 0..h {
                    let row_offset = y * w;
                    if spec.start_px > 0 {
                        pixels.extend_from_slice(
                            &source.pixels[row_offset..row_offset + spec.start_px],
                        );
                    }
                    if spec.end_px < w {
                        pixels.extend_from_slice(
                            &source.pixels[row_offset + spec.end_px..row_offset + w],
                        );
                    }
                }
                Some(ColorImage {
                    size: [new_w, h],
                    source_size: vec2(new_w as f32, h as f32),
                    pixels,
                })
            }
            CutoutOrientation::Horizontal => {
                let new_h = spec.remaining_extent;
                let mut pixels = Vec::with_capacity(w * new_h);
                if spec.start_px > 0 {
                    pixels.extend_from_slice(&source.pixels[0..spec.start_px * w]);
                }
                if spec.end_px < h {
                    pixels.extend_from_slice(&source.pixels[spec.end_px * w..h * w]);
                }
                Some(ColorImage {
                    size: [w, new_h],
                    source_size: vec2(w as f32, new_h as f32),
                    pixels,
                })
            }
        }
    }

    /// Convenience helper that slices out a vertical band `[x_start..x_end]` and stitches left/right sections.
    pub fn splice_vertical_cutout(
        source: &ColorImage,
        x_start: usize,
        x_end: usize,
    ) -> Option<ColorImage> {
        Self::splice_image_cutout(source, CutoutOrientation::Vertical, x_start, x_end)
    }

    /// Convenience helper that slices out a horizontal band `[y_start..y_end]` and stitches top/bottom sections.
    pub fn splice_horizontal_cutout(
        source: &ColorImage,
        y_start: usize,
        y_end: usize,
    ) -> Option<ColorImage> {
        Self::splice_image_cutout(source, CutoutOrientation::Horizontal, y_start, y_end)
    }
}
