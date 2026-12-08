//! Canvas pointer drag state machine, hit-testing dispatch, and right-click context menus.

use egui::{Pos2, Rect, Vec2};

use super::{
    AnnotationId, AnnotationKind, CanvasContextMenuTarget, CanvasDragButton, CanvasDragMode,
    CanvasPointerFrameInput, CanvasState, CropSubTool, CutoutOrientation,
    DEFAULT_SAME_TOOL_HIT_SLOP, MIN_SHAPE_DRAG_DISTANCE, PastedLayerInteractionStart,
    REDACTION_HANDLE_HALF_SIZE, RedactionResizeHandle, annotation_handle_screen_rect,
    compute_canvas_context_menu_layout, compute_resized_pasted_layer_rect,
    compute_resized_redaction_rect, compute_resized_segment_endpoints, hit_test_annotation,
    hit_test_redaction_resize_handle,
};
use crate::history::CanvasCommand;
use crate::topbar::{CanvasTool, MenuEntrySpec, TopBarCommand};

impl CanvasState {
    /// Returns arrangement, comment and image merge actions for the targeted canvas component.
    pub fn canvas_context_menu_entries(&self) -> Vec<MenuEntrySpec> {
        let enabled = self.scene.selected_id.is_some()
            || self.raster.selected_pasted_layer_id.is_some()
            || self.context_menu.is_some();
        let mut entries = self.comment_context_menu_entries(enabled);
        let target = self.context_menu.as_ref().map(|menu| menu.target).or_else(|| {
            self.raster.selected_pasted_layer_id.map(CanvasContextMenuTarget::PastedImageLayer)
        });
        if let Some(CanvasContextMenuTarget::PastedImageLayer(id)) = target
            && self.raster.pasted_layers.iter().any(|layer| layer.id == id)
        {
            entries.push(MenuEntrySpec {
                label: "Merge into base PNG".to_owned(),
                shortcut: None,
                tooltip: Some("Merge without changing image order. If this image overlaps an image beneath it, use Flatten image instead.".to_owned()),
                command: TopBarCommand::MergePastedImageIntoBase,
                enabled: self.can_merge_pasted_image_into_base(id),
            });
        }
        entries
    }

    /// Hit-tests all canvas components at `screen_pos` in reverse paint order (topmost annotation first,
    /// then topmost movable pasted image layer) for right-click context menu targeting.
    pub fn hit_test_context_menu_target(
        &self,
        screen_pos: Pos2,
        viewport_rect: Rect,
    ) -> Option<CanvasContextMenuTarget> {
        if !viewport_rect.contains(screen_pos) {
            return None;
        }
        if let Some(ann_id) =
            self.hit_test_topmost(screen_pos, viewport_rect, DEFAULT_SAME_TOOL_HIT_SLOP)
        {
            return Some(CanvasContextMenuTarget::Annotation(ann_id));
        }
        let doc_pos = self.viewport.screen_to_doc(screen_pos, viewport_rect);
        self.raster
            .hit_test_topmost_pasted_layer(doc_pos)
            .or_else(|| self.hit_test_flattened_image_target(doc_pos))
            .map(CanvasContextMenuTarget::PastedImageLayer)
    }

    /// Handles a right-click (`secondary_pressed`) at `screen_pos` inside `viewport_rect`:
    /// - Cancels any in-progress pointer drag so no draw or move drag is active (`drag_mode == None`).
    /// - Selects the topmost hit annotation or movable pasted image layer at `screen_pos`.
    /// - Opens `self.context_menu` anchored at `screen_pos` and clamped within `viewport_rect`.
    /// - Closes `self.context_menu` and returns `None` when right-clicking empty canvas space.
    pub fn open_context_menu_at(
        &mut self,
        screen_pos: Pos2,
        viewport_rect: Rect,
    ) -> Option<CanvasContextMenuTarget> {
        self.cancel_active_drag();
        let Some(target) = self.hit_test_context_menu_target(screen_pos, viewport_rect) else {
            self.context_menu = None;
            return None;
        };

        self.active_callout_editor_id = None;
        self.selection_rect_doc = None;
        match target {
            CanvasContextMenuTarget::Annotation(ann_id) => {
                self.select_annotation(ann_id, false);
            }
            CanvasContextMenuTarget::PastedImageLayer(layer_id) => {
                self.raster.selected_pasted_layer_id = Some(layer_id);
                self.scene.selected_id = None;
                self.scene.selected_ids.clear();
            }
        }

        self.context_menu = None;
        let entries = self.canvas_context_menu_entries();
        self.context_menu =
            Some(compute_canvas_context_menu_layout(target, screen_pos, viewport_rect, &entries));
        Some(target)
    }

    /// Processes a secondary (right) mouse click at `screen_pos` when not blocked by a topbar overlay.
    pub fn handle_secondary_click(
        &mut self,
        screen_pos: Pos2,
        viewport_rect: Rect,
        blocked_by_overlay: bool,
    ) -> bool {
        if blocked_by_overlay || !viewport_rect.contains(screen_pos) {
            self.context_menu = None;
            return false;
        }
        self.open_context_menu_at(screen_pos, viewport_rect).is_some()
    }

    /// Closes any open right-click canvas component context menu.
    pub fn close_context_menu(&mut self) -> bool {
        self.context_menu.take().is_some()
    }

    /// Executes the targeted component action and closes the context menu.
    /// Reversible edits are recorded by the corresponding CanvasState transition.
    pub fn apply_context_menu_command(&mut self, cmd: TopBarCommand) -> bool {
        if let Some(menu) = &self.context_menu {
            match menu.target {
                CanvasContextMenuTarget::Annotation(ann_id) => {
                    if self.scene.annotations.iter().any(|a| a.id == ann_id) {
                        self.scene.selected_id = Some(ann_id);
                        self.raster.selected_pasted_layer_id = None;
                    }
                }
                CanvasContextMenuTarget::PastedImageLayer(layer_id) => {
                    if self.raster.pasted_layers.iter().any(|l| l.id == layer_id) {
                        self.raster.selected_pasted_layer_id = Some(layer_id);
                        self.scene.selected_id = None;
                        self.scene.selected_ids.clear();
                    }
                }
            }
        }
        let reordered = match cmd {
            TopBarCommand::MergePastedImageIntoBase => self
                .context_menu
                .as_ref()
                .and_then(|menu| match menu.target {
                    CanvasContextMenuTarget::PastedImageLayer(id) => Some(id),
                    _ => None,
                })
                .is_some_and(|id| self.merge_pasted_image_into_base(id)),
            TopBarCommand::AddCommentBox => self
                .context_menu
                .as_ref()
                .map(|menu| menu.target)
                .and_then(|target| self.add_comment_box(target))
                .is_some(),
            TopBarCommand::BringForward => self.bring_forward(),
            TopBarCommand::SendBackward => self.send_backward(),
            TopBarCommand::BringToFront => self.bring_to_front(),
            TopBarCommand::SendToBack => self.send_to_back(),
            _ => false,
        };
        self.context_menu = None;
        reordered
    }

    /// Evaluates a primary click at `screen_pos` against the open canvas component context menu:
    /// - If `screen_pos` hits a component action row, executes that command, closes `context_menu`,
    ///   and returns `Some(command)`.
    /// - If `screen_pos` is outside `popup_rect`, closes `context_menu` (click-outside dismissal) and returns `None`.
    pub fn click_context_menu_at(&mut self, screen_pos: Pos2) -> Option<TopBarCommand> {
        let clicked_row_idx = {
            let menu = self.context_menu.as_ref()?;
            if !menu.popup_rect.contains(screen_pos) {
                None
            } else {
                Some(menu.rows.iter().position(|row| row.row_rect.contains(screen_pos)))
            }
        };
        let Some(Some(idx)) = clicked_row_idx else {
            self.context_menu = None;
            return None;
        };
        let entries = self.canvas_context_menu_entries();
        if let Some(entry) = entries.get(idx)
            && entry.enabled
        {
            let cmd = entry.command.clone();
            let _ = self.apply_context_menu_command(cmd.clone());
            return Some(cmd);
        }
        self.context_menu = None;
        None
    }

    /// Hit-tests all annotations in reverse paint order (topmost first).
    pub fn hit_test_topmost(
        &self,
        screen_pos: Pos2,
        viewport_rect: Rect,
        hit_slop: f32,
    ) -> Option<AnnotationId> {
        self.scene
            .annotations
            .iter()
            .rev()
            .find(|item| {
                hit_test_annotation(item, screen_pos, &self.viewport, viewport_rect, hit_slop)
            })
            .map(|item| item.id)
    }

    /// Starts a pointer drag or click interaction on the canvas if not gated by an overlay (`bvy-ui-001`, `bvy-ui-010`).
    pub fn begin_pointer_interaction(
        &mut self,
        screen_pos: Pos2,
        viewport_rect: Rect,
        active_tool: CanvasTool,
        middle_button: bool,
        blocked_by_overlay: bool,
    ) -> bool {
        self.begin_pointer_interaction_with_modifiers(
            screen_pos,
            viewport_rect,
            active_tool,
            middle_button,
            false,
            blocked_by_overlay,
        )
    }

    /// Starts a pointer drag or click interaction on the canvas with explicit modifier support (`Shift+click` / `Shift+draw`).
    pub fn begin_pointer_interaction_with_modifiers(
        &mut self,
        screen_pos: Pos2,
        viewport_rect: Rect,
        active_tool: CanvasTool,
        middle_button: bool,
        shift_held: bool,
        blocked_by_overlay: bool,
    ) -> bool {
        let started = self.begin_pointer_interaction_inner(
            screen_pos,
            viewport_rect,
            active_tool,
            middle_button,
            shift_held,
            blocked_by_overlay,
        );
        if started {
            self.active_drag_button = self.drag_mode.map(|_| {
                if middle_button { CanvasDragButton::Middle } else { CanvasDragButton::Primary }
            });
        }
        started
    }

    fn begin_pointer_interaction_inner(
        &mut self,
        screen_pos: Pos2,
        viewport_rect: Rect,
        active_tool: CanvasTool,
        middle_button: bool,
        shift_held: bool,
        blocked_by_overlay: bool,
    ) -> bool {
        if blocked_by_overlay || !viewport_rect.contains(screen_pos) {
            return false;
        }

        self.context_menu = None;
        self.cancel_active_drag();

        if middle_button || active_tool == CanvasTool::Pan {
            self.active_callout_editor_id = None;
            self.drag_mode = Some(CanvasDragMode::Panning { last_screen_pos: screen_pos });
            return true;
        }

        let is_review_creation_tool = matches!(
            active_tool,
            CanvasTool::Rectangle
                | CanvasTool::Ellipse
                | CanvasTool::Line
                | CanvasTool::Arrow
                | CanvasTool::PointOfInterest
                | CanvasTool::StepSequence
                | CanvasTool::TextCallout
        );
        self.scene.pending_shift_group_target_id = if shift_held && is_review_creation_tool {
            self.scene.active_group_target_id()
        } else {
            None
        };
        if shift_held && self.begin_inline_point_placement(screen_pos, viewport_rect, active_tool) {
            return true;
        }

        // Priority 1 (..004): Check interactive 8-point resize/scale
        // handles on the currently selected canvas annotation or movable pasted image layer before
        // Priority 2 body hit-testing when not Shift-adding a new component.
        if !shift_held
            && matches!(
                active_tool,
                CanvasTool::Select
                    | CanvasTool::Rectangle
                    | CanvasTool::Ellipse
                    | CanvasTool::Line
                    | CanvasTool::Arrow
                    | CanvasTool::PointOfInterest
                    | CanvasTool::StepSequence
                    | CanvasTool::TextCallout
                    | CanvasTool::Redaction
            )
        {
            if let Some(sel_id) = self.scene.selected_id
                && let Some(item) = self.scene.annotations.iter().find(|a| a.id == sel_id).cloned()
            {
                let handle_screen_rect =
                    annotation_handle_screen_rect(&item, &self.viewport, viewport_rect);
                match item.kind {
                    AnnotationKind::Rectangle { rect }
                    | AnnotationKind::Ellipse { rect }
                    | AnnotationKind::TextCallout { rect, .. }
                    | AnnotationKind::Redaction { rect, .. } => {
                        if let Some(handle) =
                            hit_test_redaction_resize_handle(handle_screen_rect, screen_pos, 4.0)
                        {
                            self.active_callout_editor_id = None;
                            self.drag_mode = Some(CanvasDragMode::ResizingRedaction {
                                id: sel_id,
                                handle,
                                initial_rect: rect,
                                current_rect: rect,
                            });
                            return true;
                        }
                    }
                    AnnotationKind::Line { start, end } | AnnotationKind::Arrow { start, end } => {
                        let s_start = self.viewport.doc_to_screen(start, viewport_rect);
                        let s_end = self.viewport.doc_to_screen(end, viewport_rect);
                        let reach = REDACTION_HANDLE_HALF_SIZE + 4.0;
                        let start_dist_sq = (screen_pos - s_start).length_sq();
                        let end_dist_sq = (screen_pos - s_end).length_sq();
                        let endpoint_hit =
                            if start_dist_sq <= reach * reach && start_dist_sq <= end_dist_sq {
                                Some((false, RedactionResizeHandle::TopLeft))
                            } else if end_dist_sq <= reach * reach {
                                Some((true, RedactionResizeHandle::BottomRight))
                            } else {
                                None
                            };
                        if let Some((is_end, handle)) = endpoint_hit {
                            self.active_callout_editor_id = None;
                            self.drag_mode = Some(CanvasDragMode::ResizingSegment {
                                id: sel_id,
                                handle,
                                endpoint_target: Some(is_end),
                                initial_start: start,
                                initial_end: end,
                                current_start: start,
                                current_end: end,
                            });
                            return true;
                        }
                        if let Some(handle) =
                            hit_test_redaction_resize_handle(handle_screen_rect, screen_pos, 4.0)
                        {
                            self.active_callout_editor_id = None;
                            self.drag_mode = Some(CanvasDragMode::ResizingSegment {
                                id: sel_id,
                                handle,
                                endpoint_target: None,
                                initial_start: start,
                                initial_end: end,
                                current_start: start,
                                current_end: end,
                            });
                            return true;
                        }
                    }
                    AnnotationKind::PointOfInterest { position, .. }
                    | AnnotationKind::StepSequence { position, .. }
                    | AnnotationKind::StatusStamp { position, .. } => {
                        if let Some(handle) =
                            hit_test_redaction_resize_handle(handle_screen_rect, screen_pos, 4.0)
                        {
                            let pointer_doc =
                                self.viewport.screen_to_doc(screen_pos, viewport_rect);
                            let initial_distance_doc = (pointer_doc - position).length().max(4.0);
                            self.active_callout_editor_id = None;
                            self.drag_mode = Some(CanvasDragMode::ScalingAnnotation {
                                id: sel_id,
                                handle,
                                anchor_doc: position,
                                initial_distance_doc,
                                initial_scale: item.scale,
                                current_scale: item.scale,
                            });
                            return true;
                        }
                    }
                }
            }

            if let Some((layer_id, handle, initial_rect)) =
                self.hit_test_selected_pasted_layer_handle(screen_pos, viewport_rect, 2.0)
            {
                let doc_pos = self.viewport.screen_to_doc(screen_pos, viewport_rect);
                let occluded_by_upper_layer = self
                    .raster
                    .hit_test_topmost_pasted_layer(doc_pos)
                    .is_some_and(|top_id| top_id != layer_id);
                if !occluded_by_upper_layer {
                    self.active_callout_editor_id = None;
                    self.active_layer_edit_start = Some(PastedLayerInteractionStart {
                        bounds: self.canvas_bounds(),
                        id: layer_id,
                        rect: initial_rect,
                    });
                    self.drag_mode = Some(CanvasDragMode::ResizingPastedImageLayer {
                        id: layer_id,
                        handle,
                        initial_rect,
                        current_rect: initial_rect,
                    });
                    return true;
                }
            }
        }

        let doc_pos = self.viewport.screen_to_doc(screen_pos, viewport_rect);

        // Priority 2: Clicking within hit threshold of an existing annotation
        // while an annotation creation tool (or Select) is active selects and allows moving/transforming
        // that annotation rather than dropping duplicate shapes or badges on top. When Shift is held with
        // a review creation tool over an annotation that is already in the active selection/group, skip
        // Priority 2 so the user can Shift-draw or Shift-place a new component starting on the selected group.
        if matches!(
            active_tool,
            CanvasTool::Select
                | CanvasTool::Rectangle
                | CanvasTool::Ellipse
                | CanvasTool::Line
                | CanvasTool::Arrow
                | CanvasTool::PointOfInterest
                | CanvasTool::StepSequence
                | CanvasTool::TextCallout
                | CanvasTool::Redaction
        ) {
            let hit_candidate = self
                .hit_test_topmost(screen_pos, viewport_rect, DEFAULT_SAME_TOOL_HIT_SLOP)
                .filter(|&hit_id| {
                    !(shift_held
                        && is_review_creation_tool
                        && self.scene.is_annotation_selected(hit_id))
                });

            if let Some(hit_id) = hit_candidate {
                self.scene.pending_shift_group_target_id = None;
                if shift_held {
                    self.select_annotation(hit_id, true);
                } else if self.scene.selected_ids.len() > 1
                    && self.scene.selected_ids.contains(&hit_id)
                {
                    self.scene.selected_id = Some(hit_id);
                    self.raster.selected_pasted_layer_id = None;
                    self.selection_rect_doc = None;
                } else {
                    self.select_annotation(hit_id, false);
                }
                if self
                    .scene
                    .annotations
                    .iter()
                    .any(|a| a.id == hit_id && matches!(a.kind, AnnotationKind::TextCallout { .. }))
                {
                    self.active_callout_editor_id = Some(hit_id);
                } else {
                    self.active_callout_editor_id = None;
                }
                self.drag_mode = Some(CanvasDragMode::MovingAnnotation {
                    id: hit_id,
                    start_doc_pos: doc_pos,
                    last_doc_pos: doc_pos,
                });
                return true;
            } else {
                if !shift_held && !is_review_creation_tool {
                    self.scene.selected_id = None;
                    self.scene.selected_ids.clear();
                }
                self.active_callout_editor_id = None;
                if active_tool == CanvasTool::Select {
                    if let Some(layer_id) = self.raster.hit_test_topmost_pasted_layer(doc_pos) {
                        self.raster.selected_pasted_layer_id = Some(layer_id);
                        self.selection_rect_doc = None;
                        self.active_layer_edit_start =
                            self.raster.pasted_layers.iter().find(|l| l.id == layer_id).map(
                                |layer| PastedLayerInteractionStart {
                                    bounds: self.canvas_bounds(),
                                    id: layer_id,
                                    rect: layer.rect,
                                },
                            );
                        self.drag_mode = Some(CanvasDragMode::MovingPastedImageLayer {
                            id: layer_id,
                            start_doc_pos: doc_pos,
                            last_doc_pos: doc_pos,
                        });
                        return true;
                    }
                    self.raster.selected_pasted_layer_id = None;
                    self.selection_rect_doc = None;
                    let doc_screen_rect = self.viewport.doc_rect_in_screen(viewport_rect);
                    if doc_screen_rect.contains(screen_pos) {
                        let clamped_start = Pos2::new(
                            doc_pos.x.clamp(0.0, self.viewport.image_size.x.max(1.0)),
                            doc_pos.y.clamp(0.0, self.viewport.image_size.y.max(1.0)),
                        );
                        self.drag_mode = Some(CanvasDragMode::SelectingRegion {
                            start_doc: clamped_start,
                            current_doc: clamped_start,
                        });
                    } else {
                        self.drag_mode = None;
                    }
                    return true;
                }
            }
        }

        match active_tool {
            CanvasTool::Rectangle => {
                self.active_callout_editor_id = None;
                self.drag_mode = Some(CanvasDragMode::CreatingRectangle {
                    start_doc: doc_pos,
                    current_doc: doc_pos,
                });
                true
            }
            CanvasTool::Ellipse => {
                self.active_callout_editor_id = None;
                self.drag_mode = Some(CanvasDragMode::CreatingEllipse {
                    start_doc: doc_pos,
                    current_doc: doc_pos,
                });
                true
            }
            CanvasTool::Line => {
                self.active_callout_editor_id = None;
                self.drag_mode =
                    Some(CanvasDragMode::CreatingLine { start_doc: doc_pos, current_doc: doc_pos });
                true
            }
            CanvasTool::Arrow => {
                self.active_callout_editor_id = None;
                self.drag_mode = Some(CanvasDragMode::CreatingArrow {
                    start_doc: doc_pos,
                    current_doc: doc_pos,
                });
                true
            }
            CanvasTool::PointOfInterest => {
                self.active_callout_editor_id = None;
                self.drag_mode = Some(CanvasDragMode::PlacingPointOfInterest { doc_pos });
                true
            }
            CanvasTool::StepSequence => {
                self.active_callout_editor_id = None;
                self.drag_mode = Some(CanvasDragMode::PlacingStepSequence { doc_pos });
                true
            }
            CanvasTool::TextCallout => {
                self.drag_mode = Some(CanvasDragMode::CreatingTextCallout {
                    start_doc: doc_pos,
                    current_doc: doc_pos,
                });
                true
            }
            CanvasTool::Redaction => {
                self.active_callout_editor_id = None;
                self.drag_mode = Some(CanvasDragMode::CreatingRedaction {
                    start_doc: doc_pos,
                    current_doc: doc_pos,
                    mode: self.default_redaction_mode,
                });
                true
            }
            CanvasTool::Crop => {
                self.active_callout_editor_id = None;
                match self.active_crop_subtool {
                    CropSubTool::RectangularCrop => {
                        self.drag_mode = Some(CanvasDragMode::CroppingCanvas {
                            start_doc: doc_pos,
                            current_doc: doc_pos,
                        });
                    }
                    CropSubTool::CutVertical => {
                        self.drag_mode = Some(CanvasDragMode::SplicingCutout {
                            orientation: CutoutOrientation::Vertical,
                            start_coord_doc: doc_pos.x,
                            current_coord_doc: doc_pos.x,
                        });
                    }
                    CropSubTool::CutHorizontal => {
                        self.drag_mode = Some(CanvasDragMode::SplicingCutout {
                            orientation: CutoutOrientation::Horizontal,
                            start_coord_doc: doc_pos.y,
                            current_coord_doc: doc_pos.y,
                        });
                    }
                }
                true
            }
            CanvasTool::CutVertical => {
                self.active_callout_editor_id = None;
                self.active_crop_subtool = CropSubTool::CutVertical;
                self.drag_mode = Some(CanvasDragMode::SplicingCutout {
                    orientation: CutoutOrientation::Vertical,
                    start_coord_doc: doc_pos.x,
                    current_coord_doc: doc_pos.x,
                });
                true
            }
            CanvasTool::CutHorizontal => {
                self.active_callout_editor_id = None;
                self.active_crop_subtool = CropSubTool::CutHorizontal;
                self.drag_mode = Some(CanvasDragMode::SplicingCutout {
                    orientation: CutoutOrientation::Horizontal,
                    start_coord_doc: doc_pos.y,
                    current_coord_doc: doc_pos.y,
                });
                true
            }
            CanvasTool::Select => {
                if !shift_held {
                    self.scene.selected_id = None;
                    self.scene.selected_ids.clear();
                }
                self.active_callout_editor_id = None;
                self.drag_mode = None;
                true
            }
            CanvasTool::Pan => {
                self.active_callout_editor_id = None;
                self.drag_mode = Some(CanvasDragMode::Panning { last_screen_pos: screen_pos });
                true
            }
        }
    }

    /// Updates an active pointer drag interaction on the canvas.
    pub fn update_pointer_interaction(&mut self, screen_pos: Pos2, viewport_rect: Rect) -> bool {
        let Some(mode) = self.drag_mode else {
            return false;
        };

        match mode {
            CanvasDragMode::Panning { last_screen_pos } => {
                if screen_pos.x.is_finite() && screen_pos.y.is_finite() {
                    let delta = screen_pos - last_screen_pos;
                    if delta.is_finite() {
                        self.viewport.pan_offset += delta;
                    }
                    self.drag_mode = Some(CanvasDragMode::Panning { last_screen_pos: screen_pos });
                }
                true
            }
            CanvasDragMode::CreatingRectangle { start_doc, .. } => {
                let current_doc = self.viewport.screen_to_doc(screen_pos, viewport_rect);
                self.drag_mode = Some(CanvasDragMode::CreatingRectangle { start_doc, current_doc });
                true
            }
            CanvasDragMode::CreatingEllipse { start_doc, .. } => {
                let current_doc = self.viewport.screen_to_doc(screen_pos, viewport_rect);
                self.drag_mode = Some(CanvasDragMode::CreatingEllipse { start_doc, current_doc });
                true
            }
            CanvasDragMode::CreatingLine { start_doc, .. } => {
                let current_doc = self.viewport.screen_to_doc(screen_pos, viewport_rect);
                self.drag_mode = Some(CanvasDragMode::CreatingLine { start_doc, current_doc });
                true
            }
            CanvasDragMode::CreatingArrow { start_doc, .. } => {
                let current_doc = self.viewport.screen_to_doc(screen_pos, viewport_rect);
                self.drag_mode = Some(CanvasDragMode::CreatingArrow { start_doc, current_doc });
                true
            }
            CanvasDragMode::PlacingPointOfInterest { .. } => {
                let doc_pos = self.viewport.screen_to_doc(screen_pos, viewport_rect);
                self.drag_mode = Some(CanvasDragMode::PlacingPointOfInterest { doc_pos });
                true
            }
            CanvasDragMode::PlacingStepSequence { .. } => {
                let doc_pos = self.viewport.screen_to_doc(screen_pos, viewport_rect);
                self.drag_mode = Some(CanvasDragMode::PlacingStepSequence { doc_pos });
                true
            }
            CanvasDragMode::CreatingTextCallout { start_doc, .. } => {
                let current_doc = self.viewport.screen_to_doc(screen_pos, viewport_rect);
                self.drag_mode =
                    Some(CanvasDragMode::CreatingTextCallout { start_doc, current_doc });
                true
            }
            CanvasDragMode::CreatingRedaction { start_doc, mode, .. } => {
                let current_doc = self.viewport.screen_to_doc(screen_pos, viewport_rect);
                self.drag_mode =
                    Some(CanvasDragMode::CreatingRedaction { start_doc, current_doc, mode });
                true
            }
            CanvasDragMode::ResizingRedaction { id, handle, initial_rect, .. } => {
                let pointer_doc = self.viewport.screen_to_doc(screen_pos, viewport_rect);
                let new_rect = compute_resized_redaction_rect(
                    initial_rect,
                    handle,
                    pointer_doc,
                    self.viewport.image_size,
                );
                if let Some(item) = self.scene.annotations.iter_mut().find(|a| a.id == id)
                    && let AnnotationKind::Redaction { rect, .. }
                    | AnnotationKind::Rectangle { rect }
                    | AnnotationKind::Ellipse { rect }
                    | AnnotationKind::TextCallout { rect, .. } = &mut item.kind
                {
                    *rect = new_rect;
                }
                self.drag_mode = Some(CanvasDragMode::ResizingRedaction {
                    id,
                    handle,
                    initial_rect,
                    current_rect: new_rect,
                });
                true
            }
            CanvasDragMode::ResizingSegment {
                id,
                handle,
                endpoint_target,
                initial_start,
                initial_end,
                ..
            } => {
                let pointer_doc = self.viewport.screen_to_doc(screen_pos, viewport_rect);
                let (new_start, new_end) = compute_resized_segment_endpoints(
                    initial_start,
                    initial_end,
                    handle,
                    endpoint_target,
                    pointer_doc,
                    self.viewport.image_size,
                );
                if let Some(item) = self.scene.annotations.iter_mut().find(|a| a.id == id)
                    && let AnnotationKind::Line { start, end }
                    | AnnotationKind::Arrow { start, end } = &mut item.kind
                {
                    *start = new_start;
                    *end = new_end;
                }
                self.drag_mode = Some(CanvasDragMode::ResizingSegment {
                    id,
                    handle,
                    endpoint_target,
                    initial_start,
                    initial_end,
                    current_start: new_start,
                    current_end: new_end,
                });
                true
            }
            CanvasDragMode::ScalingAnnotation {
                id,
                handle,
                anchor_doc,
                initial_distance_doc,
                initial_scale,
                ..
            } => {
                let pointer_doc = self.viewport.screen_to_doc(screen_pos, viewport_rect);
                let dist = (pointer_doc - anchor_doc).length();
                let ratio = (dist / initial_distance_doc.max(1.0)).clamp(0.1, 10.0);
                let new_scale = (initial_scale * ratio).clamp(0.25, 4.0);
                if let Some(item) = self.scene.annotations.iter_mut().find(|a| a.id == id) {
                    item.scale = new_scale;
                }
                self.drag_mode = Some(CanvasDragMode::ScalingAnnotation {
                    id,
                    handle,
                    anchor_doc,
                    initial_distance_doc,
                    initial_scale,
                    current_scale: new_scale,
                });
                true
            }
            CanvasDragMode::ResizingPastedImageLayer { id, handle, initial_rect, .. } => {
                let pointer_doc = self.viewport.screen_to_doc(screen_pos, viewport_rect);
                let new_rect = compute_resized_pasted_layer_rect(initial_rect, handle, pointer_doc);
                if let Some(layer) = self.raster.pasted_layers.iter_mut().find(|l| l.id == id) {
                    layer.rect = new_rect;
                }
                self.drag_mode = Some(CanvasDragMode::ResizingPastedImageLayer {
                    id,
                    handle,
                    initial_rect,
                    current_rect: new_rect,
                });
                self.sync_auto_canvas_bounds();
                true
            }
            CanvasDragMode::CroppingCanvas { start_doc, .. } => {
                let current_doc = self.viewport.screen_to_doc(screen_pos, viewport_rect);
                self.drag_mode = Some(CanvasDragMode::CroppingCanvas { start_doc, current_doc });
                true
            }
            CanvasDragMode::SplicingCutout { orientation, start_coord_doc, .. } => {
                let current_doc = self.viewport.screen_to_doc(screen_pos, viewport_rect);
                let current_coord_doc = match orientation {
                    CutoutOrientation::Vertical => current_doc.x,
                    CutoutOrientation::Horizontal => current_doc.y,
                };
                self.drag_mode = Some(CanvasDragMode::SplicingCutout {
                    orientation,
                    start_coord_doc,
                    current_coord_doc,
                });
                true
            }
            CanvasDragMode::MovingAnnotation { id, start_doc_pos, last_doc_pos } => {
                let current_doc = self.viewport.screen_to_doc(screen_pos, viewport_rect);
                let delta_doc = current_doc - last_doc_pos;
                if delta_doc.length_sq() > 1e-6
                    && let Some(item) = self.scene.annotations.iter_mut().find(|a| a.id == id)
                {
                    item.translate_in_document(delta_doc);
                }
                self.drag_mode = Some(CanvasDragMode::MovingAnnotation {
                    id,
                    start_doc_pos,
                    last_doc_pos: current_doc,
                });
                true
            }
            CanvasDragMode::MovingPastedImageLayer { id, start_doc_pos, last_doc_pos } => {
                let current_doc = self.viewport.screen_to_doc(screen_pos, viewport_rect);
                let delta_doc = current_doc - last_doc_pos;
                if delta_doc.length_sq() > 1e-6
                    && delta_doc.is_finite()
                    && let Some(layer) = self.raster.pasted_layers.iter_mut().find(|l| l.id == id)
                {
                    layer.rect = layer.rect.translate(delta_doc);
                }
                self.drag_mode = Some(CanvasDragMode::MovingPastedImageLayer {
                    id,
                    start_doc_pos,
                    last_doc_pos: current_doc,
                });
                self.sync_auto_canvas_bounds();
                true
            }
            CanvasDragMode::SelectingRegion { start_doc, .. } => {
                let raw_doc = self.viewport.screen_to_doc(screen_pos, viewport_rect);
                let current_doc = Pos2::new(
                    raw_doc.x.clamp(0.0, self.viewport.image_size.x.max(1.0)),
                    raw_doc.y.clamp(0.0, self.viewport.image_size.y.max(1.0)),
                );
                self.drag_mode = Some(CanvasDragMode::SelectingRegion { start_doc, current_doc });
                true
            }
        }
    }

    /// Completes an active pointer drag interaction, committing procedural shapes or coalesced moves when drag distance exceeds threshold.
    pub fn end_pointer_interaction(
        &mut self,
        screen_pos: Pos2,
        viewport_rect: Rect,
    ) -> Option<AnnotationId> {
        self.end_pointer_interaction_with_modifiers(screen_pos, viewport_rect, false)
    }

    /// Completes an active pointer drag interaction with explicit `Shift` modifier support.
    pub fn end_pointer_interaction_with_modifiers(
        &mut self,
        screen_pos: Pos2,
        viewport_rect: Rect,
        shift_held: bool,
    ) -> Option<AnnotationId> {
        let _ = self.update_pointer_interaction(screen_pos, viewport_rect);
        self.active_drag_button = None;
        let shift_target = self
            .scene
            .pending_shift_group_target_id
            .take()
            .or_else(|| shift_held.then(|| self.scene.active_group_target_id()).flatten());
        let mode = self.drag_mode.take()?;
        let layer_edit_start = self.active_layer_edit_start.take();
        let layer_edit_bounds = layer_edit_start.map(|start| start.bounds);

        if let Some(id) = self.commit_inline_point_click(mode, shift_target) {
            return Some(id);
        }

        let auto_target = shift_target.or(self.active_comment_target_id);
        let auto_group_target = auto_target.filter(|tid| {
            self.scene.annotations.iter().any(|a| {
                (a.id == *tid || a.group_id == Some(*tid)) && a.is_review_margin_annotation()
            })
        });

        match mode {
            CanvasDragMode::CreatingRectangle { start_doc, current_doc } => {
                let size = (current_doc - start_doc).abs();
                if size.x >= MIN_SHAPE_DRAG_DISTANCE && size.y >= MIN_SHAPE_DRAG_DISTANCE {
                    self.scene.pending_shift_group_target_id = shift_target;
                    Some(self.add_rectangle(start_doc, current_doc))
                } else {
                    if !shift_held {
                        self.scene.selected_id = None;
                        self.scene.selected_ids.clear();
                    }
                    None
                }
            }
            CanvasDragMode::CreatingEllipse { start_doc, current_doc } => {
                let size = (current_doc - start_doc).abs();
                if size.x >= MIN_SHAPE_DRAG_DISTANCE && size.y >= MIN_SHAPE_DRAG_DISTANCE {
                    self.scene.pending_shift_group_target_id = shift_target;
                    Some(self.add_ellipse(start_doc, current_doc))
                } else {
                    if !shift_held {
                        self.scene.selected_id = None;
                        self.scene.selected_ids.clear();
                    }
                    None
                }
            }
            CanvasDragMode::CreatingLine { start_doc, current_doc } => {
                if (current_doc - start_doc).length() >= MIN_SHAPE_DRAG_DISTANCE {
                    if let Some(target) = auto_group_target {
                        self.scene.pending_shift_group_target_id = Some(target);
                        Some(self.add_line_inner(start_doc, current_doc, true))
                    } else {
                        let id = self.add_line_inner(start_doc, current_doc, false);
                        self.append_inline_token_to_comment(id, auto_target);
                        Some(id)
                    }
                } else {
                    if !shift_held {
                        self.scene.selected_id = None;
                        self.scene.selected_ids.clear();
                    }
                    None
                }
            }
            CanvasDragMode::CreatingArrow { start_doc, current_doc } => {
                if (current_doc - start_doc).length() >= MIN_SHAPE_DRAG_DISTANCE {
                    if let Some(target) = auto_group_target {
                        self.scene.pending_shift_group_target_id = Some(target);
                        Some(self.add_arrow_inner(start_doc, current_doc, true))
                    } else {
                        let id = self.add_arrow_inner(start_doc, current_doc, false);
                        self.append_inline_token_to_comment(id, auto_target);
                        Some(id)
                    }
                } else {
                    if !shift_held {
                        self.scene.selected_id = None;
                        self.scene.selected_ids.clear();
                    }
                    None
                }
            }
            CanvasDragMode::PlacingPointOfInterest { doc_pos } => {
                if let Some(target) = auto_group_target {
                    self.scene.pending_shift_group_target_id = Some(target);
                    Some(self.add_point_of_interest_inner(doc_pos, true))
                } else {
                    let id = self.add_point_of_interest_inner(doc_pos, false);
                    self.append_inline_token_to_comment(id, auto_target);
                    Some(id)
                }
            }
            CanvasDragMode::PlacingStepSequence { doc_pos } => {
                if let Some(target) = auto_group_target {
                    self.scene.pending_shift_group_target_id = Some(target);
                    Some(self.add_step_sequence_inner(doc_pos, true))
                } else {
                    let id = self.add_step_sequence_inner(doc_pos, false);
                    self.append_inline_token_to_comment(id, auto_target);
                    Some(id)
                }
            }
            CanvasDragMode::CreatingTextCallout { start_doc, current_doc } => {
                self.scene.pending_shift_group_target_id = shift_target;
                if (current_doc - start_doc).length() >= MIN_SHAPE_DRAG_DISTANCE {
                    Some(self.add_text_callout(current_doc, String::new(), Some(start_doc)))
                } else {
                    Some(self.add_text_callout(start_doc, String::new(), None))
                }
            }
            CanvasDragMode::CreatingRedaction { start_doc, current_doc, mode } => {
                let size = (current_doc - start_doc).abs();
                if size.x >= MIN_SHAPE_DRAG_DISTANCE && size.y >= MIN_SHAPE_DRAG_DISTANCE {
                    Some(self.add_redaction_with_mode(
                        start_doc,
                        current_doc,
                        mode,
                        self.default_redaction_block_size,
                    ))
                } else {
                    None
                }
            }
            CanvasDragMode::ResizingRedaction { id, initial_rect, current_rect, .. } => {
                if (current_rect.min - initial_rect.min).length_sq() > 1e-6
                    || (current_rect.max - initial_rect.max).length_sq() > 1e-6
                {
                    self.history.push_executed(CanvasCommand::ResizeAnnotation {
                        id,
                        old_rect: initial_rect,
                        new_rect: current_rect,
                    });
                    self.is_dirty = !self.history.is_at_saved_state();
                    Some(id)
                } else {
                    None
                }
            }
            CanvasDragMode::ResizingSegment {
                id,
                initial_start,
                initial_end,
                current_start,
                current_end,
                ..
            } => {
                if (current_start - initial_start).length_sq() > 1e-6
                    || (current_end - initial_end).length_sq() > 1e-6
                {
                    self.history.push_executed(CanvasCommand::ReshapeSegment {
                        id,
                        old_start: initial_start,
                        old_end: initial_end,
                        new_start: current_start,
                        new_end: current_end,
                    });
                    self.is_dirty = !self.history.is_at_saved_state();
                    Some(id)
                } else {
                    None
                }
            }
            CanvasDragMode::ScalingAnnotation { id, initial_scale, current_scale, .. } => {
                if (current_scale - initial_scale).abs() > 1e-4 {
                    if let Some((color, stroke_width)) = self
                        .scene
                        .annotations
                        .iter()
                        .find(|a| a.id == id)
                        .map(|a| (a.color, a.stroke_width))
                    {
                        self.history.push_executed(CanvasCommand::UpdateStyle {
                            id,
                            old_color: color,
                            new_color: color,
                            old_stroke_width: stroke_width,
                            new_stroke_width: stroke_width,
                            old_scale: initial_scale,
                            new_scale: current_scale,
                        });
                        self.is_dirty = !self.history.is_at_saved_state();
                    }
                    Some(id)
                } else {
                    None
                }
            }
            CanvasDragMode::ResizingPastedImageLayer { id, initial_rect, current_rect, .. } => {
                if (current_rect.min - initial_rect.min).length_sq() > 1e-6
                    || (current_rect.max - initial_rect.max).length_sq() > 1e-6
                {
                    self.raster.texture_handle = None;
                    self.record_pasted_layer_edit(
                        CanvasCommand::ResizePastedImageLayer {
                            id,
                            old_rect: initial_rect,
                            new_rect: current_rect,
                        },
                        layer_edit_bounds.unwrap_or_else(|| self.canvas_bounds()),
                    );
                    Some(id)
                } else {
                    if let Some(start) = layer_edit_start {
                        self.restore_pasted_layer_interaction(start);
                    }
                    None
                }
            }
            CanvasDragMode::CroppingCanvas { start_doc, current_doc } => {
                let size = (current_doc - start_doc).abs();
                if size.x >= MIN_SHAPE_DRAG_DISTANCE && size.y >= MIN_SHAPE_DRAG_DISTANCE {
                    let _ = self.crop_canvas(Rect::from_two_pos(start_doc, current_doc));
                }
                None
            }
            CanvasDragMode::SplicingCutout { orientation, start_coord_doc, current_coord_doc } => {
                if (current_coord_doc - start_coord_doc).abs() >= MIN_SHAPE_DRAG_DISTANCE {
                    let _ = self.splice_cutout(orientation, start_coord_doc, current_coord_doc);
                }
                None
            }
            CanvasDragMode::MovingAnnotation { id, start_doc_pos, last_doc_pos } => {
                let total_delta = last_doc_pos - start_doc_pos;
                if total_delta.length_sq() > 1e-6 && total_delta.is_finite() {
                    self.history.push_executed(CanvasCommand::MoveAnnotation {
                        id,
                        delta_doc: total_delta,
                    });
                    self.is_dirty = !self.history.is_at_saved_state();
                }
                Some(id)
            }
            CanvasDragMode::MovingPastedImageLayer { id, .. } => {
                // Record applied layer motion, not pointer travel: tiny updates
                // can advance the pointer anchor without moving any pixels.
                let total_delta = layer_edit_start
                    .and_then(|start| {
                        let origin_shift =
                            self.raster.base_image_offset - start.bounds.base_image_offset;
                        self.raster
                            .pasted_layers
                            .iter()
                            .find(|l| l.id == id)
                            .map(|layer| layer.rect.min - (start.rect.min + origin_shift))
                    })
                    .unwrap_or(Vec2::ZERO);
                if total_delta.length_sq() > 1e-6 && total_delta.is_finite() {
                    self.raster.texture_handle = None;
                    self.record_pasted_layer_edit(
                        CanvasCommand::MovePastedImageLayer { id, delta_doc: total_delta },
                        layer_edit_bounds.unwrap_or_else(|| self.canvas_bounds()),
                    );
                } else if let Some(start) = layer_edit_start {
                    self.restore_pasted_layer_interaction(start);
                }
                Some(id)
            }
            CanvasDragMode::SelectingRegion { start_doc, current_doc } => {
                let doc_bounds = Rect::from_min_size(Pos2::ZERO, self.viewport.image_size);
                let clamped = Rect::from_two_pos(start_doc, current_doc).intersect(doc_bounds);
                if clamped.width() >= MIN_SHAPE_DRAG_DISTANCE
                    && clamped.height() >= MIN_SHAPE_DRAG_DISTANCE
                {
                    self.selection_rect_doc = Some(clamped);
                } else {
                    self.selection_rect_doc = None;
                }
                None
            }
            CanvasDragMode::Panning { .. } => None,
        }
    }

    /// Processes a single frame of pointer button and cursor state for the canvas workspace,
    /// enforcing strict button ownership (`CanvasDragButton::Primary` vs `CanvasDragButton::Middle`)
    /// so releasing the middle mouse button cleanly ends `Panning` and never jumps `pan_offset`
    /// on subsequent clicks (..003`..002`).
    pub fn handle_pointer_frame_input(
        &mut self,
        input: CanvasPointerFrameInput,
        viewport_rect: Rect,
        active_tool: CanvasTool,
    ) {
        if let Some(owner) = self.active_drag_owner() {
            let (owner_pressed, owner_down, owner_released) = match owner {
                CanvasDragButton::Primary => {
                    (input.primary_pressed, input.primary_down, input.primary_released)
                }
                CanvasDragButton::Middle => {
                    (input.middle_pressed, input.middle_down, input.middle_released)
                }
            };

            if owner_pressed {
                // If a stale drag remained active when the owning button was pressed again,
                // terminate it first without applying a jump delta so the new press starts fresh.
                self.cancel_active_drag();
            } else if owner_released {
                if let Some(pos) = input.pointer_pos {
                    let end_pos = match self.drag_mode {
                        Some(CanvasDragMode::Panning { last_screen_pos })
                            if !viewport_rect.contains(pos) || input.blocked_by_overlay =>
                        {
                            last_screen_pos
                        }
                        _ => pos,
                    };
                    self.end_pointer_interaction_with_modifiers(
                        end_pos,
                        viewport_rect,
                        input.shift_down,
                    );
                } else if let Some(CanvasDragMode::Panning { last_screen_pos }) = self.drag_mode {
                    self.end_pointer_interaction_with_modifiers(
                        last_screen_pos,
                        viewport_rect,
                        input.shift_down,
                    );
                } else {
                    self.cancel_active_drag();
                }
            } else if !owner_down {
                // Owning button is no longer held down (e.g. release occurred while unfocused):
                // clear Panning (preserving pan_offset) or revert uncommitted tool drag.
                self.cancel_active_drag();
            } else {
                // Owning button remains held down: update active drag when pointer is in unblocked viewport.
                if let Some(pos) = input.pointer_pos
                    && viewport_rect.contains(pos)
                    && !input.blocked_by_overlay
                {
                    self.update_pointer_interaction(pos, viewport_rect);
                }
                return;
            }
        }

        if self.drag_mode.is_none()
            && let Some(pos) = input.pointer_pos
            && viewport_rect.contains(pos)
            && !input.blocked_by_overlay
        {
            if input.middle_pressed {
                self.begin_pointer_interaction_with_modifiers(
                    pos,
                    viewport_rect,
                    active_tool,
                    true,
                    input.shift_down,
                    input.blocked_by_overlay,
                );
                if input.middle_released || !input.middle_down {
                    self.end_pointer_interaction_with_modifiers(
                        pos,
                        viewport_rect,
                        input.shift_down,
                    );
                }
            } else if input.primary_pressed {
                self.begin_pointer_interaction_with_modifiers(
                    pos,
                    viewport_rect,
                    active_tool,
                    false,
                    input.shift_down,
                    input.blocked_by_overlay,
                );
                if input.primary_released || !input.primary_down {
                    self.end_pointer_interaction_with_modifiers(
                        pos,
                        viewport_rect,
                        input.shift_down,
                    );
                }
            }
        }
    }
}
