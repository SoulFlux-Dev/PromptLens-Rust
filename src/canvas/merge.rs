//! Cohesive merge eligibility and transitions between canvas layers and annotations.
use super::*;

impl CanvasState {
    /// Conservative eligibility: baking below another overlapping image would change order.
    /// Check displayed geometry as well as raster coverage for fractional transforms.
    pub fn can_merge_pasted_image_into_base(&self, id: AnnotationId) -> bool {
        let Some(index) = self.raster.pasted_layers.iter().position(|layer| layer.id == id) else {
            return false;
        };
        let Some(target) = self.visible_merge_target_rect(&self.raster.pasted_layers[index]) else {
            return true;
        };
        !self.raster.pasted_layers[..index].iter().any(|layer| {
            self.visible_merge_target_rect(layer)
                .is_some_and(|lower| target.intersect(lower).is_positive())
        })
    }

    /// Merges only when remaining image layers can stay above the base without reordering.
    pub fn merge_pasted_image_into_base(&mut self, id: AnnotationId) -> bool {
        self.merge_pasted_images_into_base(Some(id))
    }

    /// Shared eligibility for the right-column control and the flatten transition.
    pub fn can_flatten_pasted_images(&self) -> bool {
        !self.raster.pasted_layers.is_empty()
    }

    /// Flattens pasted images in z-order, preserving editable vector annotations.
    pub fn flatten_pasted_images(&mut self) -> bool {
        self.merge_pasted_images_into_base(None)
    }

    /// Visible pixel bounds also define valid flattened comment targets after a crop.
    fn visible_merge_target_rect(&self, layer: &PastedImageLayer) -> Option<Rect> {
        if !layer.rect.is_finite() {
            return None;
        }
        let ([x, y], [width, height]) = CanvasRasterSurface::pasted_layer_raster_bounds(layer);
        let raster_rect =
            Rect::from_min_size(Pos2::new(x as f32, y as f32), vec2(width as f32, height as f32))
                .union(layer.rect);
        let rect = raster_rect.intersect(Rect::from_min_size(Pos2::ZERO, self.viewport.image_size));
        rect.is_positive().then_some(rect)
    }

    fn merge_pasted_images_into_base(&mut self, target: Option<AnnotationId>) -> bool {
        if !self.can_flatten_pasted_images()
            || target.is_some_and(|id| !self.can_merge_pasted_image_into_base(id))
        {
            return false;
        }
        self.cancel_active_drag();
        // Cancelling a live drag may restore a different overlap configuration.
        if target.is_some_and(|id| !self.can_merge_pasted_image_into_base(id)) {
            return false;
        }
        let mut before = self.geometry_snapshot();
        self.ensure_document_resolution_image();
        let merged = self.raster.composite_pasted_layers(target);
        for layer in &self.raster.pasted_layers {
            if target.is_none_or(|id| id == layer.id) {
                // Retain original, potentially clipped source geometry/pixels only in history.
                std::sync::Arc::get_mut(&mut before)
                    .expect("new geometry snapshot")
                    .removed_pasted_layers
                    .push(crate::history::RemovedPastedLayerSnapshot {
                        id: layer.id,
                        image: std::sync::Arc::new(layer.image.clone()),
                    });
                if let Some(rect) = self.visible_merge_target_rect(layer) {
                    self.scene
                        .flattened_image_targets
                        .push(FlattenedImageTarget { id: layer.id, rect });
                } else {
                    self.scene.retire_pasted_layer_comments(layer.id);
                }
            }
        }
        self.scene.reconcile_selection();
        self.raster.pasted_layers.retain(|layer| target.is_some_and(|id| id != layer.id));
        if self.raster.selected_pasted_layer_id.is_some_and(|id| target.is_none_or(|t| t == id)) {
            self.raster.selected_pasted_layer_id = None;
        }
        self.raster.replace_base_image(merged);
        self.context_menu = None;
        self.record_geometry_edit(before);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feat014_overlapping_upper_merge_is_disabled_and_lower_merge_preserves_appearance() {
        let mut canvas = CanvasState::from_color_image(ColorImage::filled([32, 24], Color32::BLUE));
        let lower = canvas.add_pasted_image_layer(
            &ColorImage::filled([8, 8], Color32::RED),
            Some(Pos2::new(4.0, 4.0)),
        );
        let upper = canvas.add_pasted_image_layer(
            &ColorImage::filled([8, 8], Color32::GREEN),
            Some(Pos2::new(8.0, 8.0)),
        );
        let viewport = Rect::from_min_size(Pos2::ZERO, vec2(640.0, 480.0));
        let hit = canvas.viewport.doc_to_screen(Pos2::new(9.0, 9.0), viewport);
        assert_eq!(
            canvas.open_context_menu_at(hit, viewport),
            Some(CanvasContextMenuTarget::PastedImageLayer(upper))
        );
        canvas.history.mark_saved();
        canvas.is_dirty = false;
        let state = canvas.geometry_snapshot();
        let pixels = canvas.raster.composite_with_pasted_layers();
        let revision = canvas.history.change_revision();
        assert!(!canvas.can_merge_pasted_image_into_base(upper));
        assert!(!canvas.can_merge_pasted_image_into_base(999));
        let entries = canvas.canvas_context_menu_entries();
        let index = entries
            .iter()
            .position(|entry| entry.command == TopBarCommand::MergePastedImageIntoBase)
            .unwrap();
        assert!(!entries[index].enabled);
        let click = canvas.context_menu.as_ref().unwrap().rows[index].row_rect.center();
        assert_eq!(canvas.click_context_menu_at(click), None);
        assert!(!canvas.merge_pasted_image_into_base(upper));
        assert!(!canvas.apply_topbar_command(&TopBarCommand::MergePastedImageIntoBase, viewport));
        assert_eq!(*canvas.geometry_snapshot(), *state);
        assert_eq!(canvas.history.change_revision(), revision);
        assert!(!canvas.is_dirty);
        assert_eq!(canvas.raster.composite_with_pasted_layers(), pixels);
        assert!(canvas.can_merge_pasted_image_into_base(lower));
        assert!(canvas.merge_pasted_image_into_base(lower));
        assert_eq!(canvas.raster.pasted_layers.len(), 1);
        assert_eq!(canvas.raster.composite_with_pasted_layers(), pixels);
        assert_eq!(canvas.effective_pixel_at(9, 9), Some(Color32::GREEN));
        assert!(canvas.undo());
        assert_eq!(*canvas.geometry_snapshot(), *state);
        assert!(canvas.flatten_pasted_images());
        assert_eq!(canvas.raster.image_data, pixels);
        assert!(canvas.undo());
        // Non-overlapping logical rectangles may still share a rounded raster column.
        canvas.raster.pasted_layers[0].rect =
            Rect::from_min_max(Pos2::new(4.51, 4.0), Pos2::new(6.02, 6.0));
        canvas.raster.pasted_layers[1].rect =
            Rect::from_min_max(Pos2::new(6.02, 4.0), Pos2::new(8.0, 6.0));
        assert!(!canvas.can_merge_pasted_image_into_base(upper));
        // Displayed rectangles overlap even though their rounded raster ranges do not.
        canvas.raster.pasted_layers[0].rect =
            Rect::from_min_max(Pos2::new(4.0, 4.0), Pos2::new(12.49, 12.0));
        canvas.raster.pasted_layers[1].rect =
            Rect::from_min_max(Pos2::new(12.01, 4.0), Pos2::new(20.01, 12.0));
        for zoom in [1.0, 4.0] {
            canvas.viewport.zoom = zoom;
            let revision = canvas.history.change_revision();
            assert!(!canvas.can_merge_pasted_image_into_base(upper));
            assert!(!canvas.merge_pasted_image_into_base(upper));
            assert_eq!(canvas.history.change_revision(), revision);
        }
    }

    #[test]
    fn feat014_merge_and_flatten_match_independent_bilinear_checkerboard() {
        // Analytic GL LINEAR samples at destination pixel centers, with clamped edges.
        // Interior source fractions are 1/8, 3/8, 5/8, 7/8 on each axis.
        let levels = [
            [0, 0, 32, 96, 159, 223, 255, 255],
            [0, 0, 32, 96, 159, 223, 255, 255],
            [32, 32, 56, 104, 151, 199, 223, 223],
            [96, 96, 104, 120, 135, 151, 159, 159],
            [159, 159, 151, 135, 120, 104, 96, 96],
            [223, 223, 199, 151, 104, 56, 32, 32],
            [255, 255, 223, 159, 96, 32, 0, 0],
            [255, 255, 223, 159, 96, 32, 0, 0],
        ];
        let expected =
            ColorImage::new([8, 8], levels.into_iter().flatten().map(Color32::from_gray).collect());
        for flatten in [false, true] {
            let mut canvas =
                CanvasState::from_color_image(ColorImage::filled([8, 8], Color32::BLUE));
            let id = canvas.add_pasted_image_layer(
                &ColorImage::new(
                    [2, 2],
                    vec![Color32::BLACK, Color32::WHITE, Color32::WHITE, Color32::BLACK],
                ),
                Some(Pos2::ZERO),
            );
            assert!(
                canvas
                    .resize_pasted_image_layer(id, Rect::from_min_size(Pos2::ZERO, vec2(8.0, 8.0)))
            );
            assert!(if flatten {
                canvas.flatten_pasted_images()
            } else {
                canvas.merge_pasted_image_into_base(id)
            });
            assert_eq!(canvas.raster.image_data, expected);
            assert!(canvas.undo());
            assert_eq!(canvas.raster.composite_with_pasted_layers(), expected);
            assert!(canvas.redo());
            assert_eq!(canvas.raster.image_data, expected);
        }
    }

    #[test]
    fn feat014_crop_merge_and_flatten_clip_targets_export_and_restore_comments() {
        for flatten_all in [false, true] {
            let mut canvas =
                CanvasState::from_color_image(ColorImage::filled([32, 24], Color32::BLUE));
            let partial = canvas.add_pasted_image_layer(
                &ColorImage::filled([8, 8], Color32::RED),
                Some(Pos2::new(2.0, 2.0)),
            );
            let outside = canvas.add_pasted_image_layer(
                &ColorImage::filled([4, 4], Color32::GREEN),
                Some(Pos2::new(25.0, 18.0)),
            );
            let partial_note =
                canvas.add_comment_box(CanvasContextMenuTarget::PastedImageLayer(partial)).unwrap();
            let outside_note =
                canvas.add_comment_box(CanvasContextMenuTarget::PastedImageLayer(outside)).unwrap();
            canvas.update_annotation_comment(partial_note, "Visible note");
            canvas.update_annotation_comment(outside_note, "Clipped note");
            let original = canvas.geometry_snapshot();
            assert!(
                canvas.crop_canvas(Rect::from_min_max(Pos2::new(5.0, 5.0), Pos2::new(20.0, 15.0)))
            );
            canvas.history.mark_saved();
            canvas.is_dirty = false;
            let cropped = canvas.geometry_snapshot();
            let pixels = canvas.raster.composite_with_pasted_layers();
            let count = canvas.history.undo_count();
            if flatten_all {
                assert!(canvas.flatten_pasted_images());
            } else {
                assert!(canvas.merge_pasted_image_into_base(partial));
                let partial_bytes = canvas.export_smart_png("partial", false).unwrap();
                let mut restored = CanvasState::default();
                restored.import_smart_png(&partial_bytes).unwrap();
                assert_eq!(restored.attached_comment(partial_note).unwrap().text, "Visible note");
                assert!(canvas.merge_pasted_image_into_base(outside));
            }
            let steps = if flatten_all { 1 } else { 2 };
            assert_eq!(canvas.history.undo_count(), count + steps);
            assert!(canvas.raster.pasted_layers.is_empty());
            assert_eq!(canvas.raster.image_data, pixels);
            assert_eq!(
                canvas.scene.flattened_image_targets(),
                &[FlattenedImageTarget {
                    id: partial,
                    rect: Rect::from_min_max(Pos2::ZERO, Pos2::new(5.0, 5.0)),
                }]
            );
            assert!(canvas.attached_comment(partial_note).is_some());
            assert!(canvas.attached_comment(outside_note).is_none());
            let merged = canvas.geometry_snapshot();
            let bytes = canvas.export_smart_png("cropped", false).unwrap();
            let mut reopened = CanvasState::default();
            reopened.import_smart_png(&bytes).unwrap();
            assert_eq!(reopened.raster.image_data, pixels);
            assert_eq!(reopened.viewport.image_size, vec2(15.0, 10.0));
            assert_eq!(
                reopened.scene.flattened_image_targets(),
                canvas.scene.flattened_image_targets()
            );
            assert_eq!(reopened.attached_comment(partial_note).unwrap().text, "Visible note");
            assert!(reopened.attached_comment(outside_note).is_none());
            for _ in 0..steps {
                assert!(canvas.undo());
            }
            assert_eq!(*canvas.geometry_snapshot(), *cropped);
            assert!(!canvas.is_dirty);
            assert_eq!(canvas.attached_comment(outside_note).unwrap().text, "Clipped note");
            for _ in 0..steps {
                assert!(canvas.redo());
            }
            assert_eq!(*canvas.geometry_snapshot(), *merged);
            for _ in 0..steps {
                assert!(canvas.undo());
            }
            assert!(canvas.undo()); // The crop still restores the original outlying layers.
            assert_eq!(*canvas.geometry_snapshot(), *original);
        }
    }
}
