//! Bounded undo/redo command stack and geometry snapshots for canvas editing.

use egui::{Color32, Pos2, Rect, Vec2};
use std::sync::Arc;

use crate::canvas::{
    AnnotationId, AnnotationItem, AnnotationKind, AnnotationScene, CanvasRasterSurface,
    MAX_REDACTION_BLOCK_SIZE, MIN_REDACTION_BLOCK_SIZE, RedactionMode, StatusStampKind,
    compute_text_callout_wrapped_rect,
};

/// Default maximum number of reversible vector commands retained in the undo stack.
pub const DEFAULT_MAX_UNDO_HISTORY: usize = 64;

/// A movable pasted image layer on the canvas.
#[derive(Clone)]
pub struct PastedImageLayer {
    pub id: AnnotationId,
    pub rect: Rect,
    pub image: egui::ColorImage,
    pub texture_handle: Option<egui::TextureHandle>,
}

impl PastedImageLayer {
    pub fn new(id: AnnotationId, rect: Rect, image: egui::ColorImage) -> Self {
        Self { id, rect, image, texture_handle: None }
    }
}

impl std::fmt::Debug for PastedImageLayer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PastedImageLayer")
            .field("id", &self.id)
            .field("rect", &self.rect)
            .field("image_size", &self.image.size)
            .field("has_texture", &self.texture_handle.is_some())
            .finish()
    }
}

impl PartialEq for PastedImageLayer {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && self.rect == other.rect && self.image == other.image
    }
}

/// Authoritative state at a crop/cut or image merge boundary.
/// Pixel edits capture bitmaps. Command clones share immutable buffers;
/// restoring copies into the mutable raster surface and never retains GPU resources.
#[derive(Clone, Debug, PartialEq)]
pub struct RemovedPastedLayerSnapshot {
    pub id: AnnotationId,
    pub image: Arc<egui::ColorImage>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CanvasGeometrySnapshot {
    pub image: Arc<egui::ColorImage>,
    pub base_image: Arc<egui::ColorImage>,
    pub base_image_offset: Pos2,
    pub image_size: Vec2,
    pub scene: AnnotationScene,
    // Rectangle order also defines membership and z-order at this boundary.
    pub pasted_layer_rects: Vec<(AnnotationId, Rect)>,
    // Layers consumed by a cut or merge need additional source pixels for undo.
    pub removed_pasted_layers: Vec<RemovedPastedLayerSnapshot>,
    pub selected_pasted_layer_id: Option<AnnotationId>,
    pub selection_rect_doc: Option<Rect>,
}

impl CanvasGeometrySnapshot {
    pub fn capture(
        raster: &CanvasRasterSurface,
        scene: &AnnotationScene,
        image_size: Vec2,
        selection_rect_doc: Option<Rect>,
    ) -> Self {
        let image = Arc::new(raster.image_data.clone());
        let base_image = if raster.base_image_data == raster.image_data {
            Arc::clone(&image)
        } else {
            Arc::new(raster.base_image_data.clone())
        };
        Self {
            image,
            base_image,
            base_image_offset: raster.base_image_offset,
            image_size,
            scene: scene.clone(),
            pasted_layer_rects: raster.pasted_layers.iter().map(|l| (l.id, l.rect)).collect(),
            removed_pasted_layers: Vec::new(),
            selected_pasted_layer_id: raster.selected_pasted_layer_id,
            selection_rect_doc,
        }
    }

    pub fn restore_raster(
        &self,
        raster: &mut CanvasRasterSurface,
        image_size: &mut Vec2,
        selection_rect_doc: &mut Option<Rect>,
    ) {
        raster.image_data = self.image.as_ref().clone();
        raster.base_image_data = self.base_image.as_ref().clone();
        raster.base_image_offset = self.base_image_offset;
        let mut current_layers = std::mem::take(&mut raster.pasted_layers);
        for (id, rect) in &self.pasted_layer_rects {
            if let Some(index) = current_layers.iter().position(|l| l.id == *id) {
                let mut layer = current_layers.remove(index);
                layer.rect = *rect;
                raster.pasted_layers.push(layer);
            } else if let Some(removed) = self.removed_pasted_layers.iter().find(|l| l.id == *id) {
                raster.pasted_layers.push(PastedImageLayer::new(
                    *id,
                    *rect,
                    removed.image.as_ref().clone(),
                ));
            }
        }
        raster.selected_pasted_layer_id = self.selected_pasted_layer_id;
        raster.invalidate_texture();
        *image_size = self.image_size;
        *selection_rect_doc = self.selection_rect_doc;
    }

    fn allocated_bytes(&self) -> usize {
        let pixels = self.image.pixels.capacity()
            + if Arc::ptr_eq(&self.image, &self.base_image) {
                0
            } else {
                self.base_image.pixels.capacity()
            };
        std::mem::size_of::<Self>()
            + pixels * std::mem::size_of::<Color32>()
            + self.pasted_layer_rects.capacity() * std::mem::size_of::<(AnnotationId, Rect)>()
            + self.removed_pasted_layers.capacity()
                * std::mem::size_of::<RemovedPastedLayerSnapshot>()
            + self
                .removed_pasted_layers
                .iter()
                .map(|layer| {
                    std::mem::size_of::<egui::ColorImage>()
                        + layer.image.pixels.capacity() * std::mem::size_of::<Color32>()
                })
                .sum::<usize>()
            + self
                .scene
                .annotations
                .iter()
                .map(|a| std::mem::size_of::<AnnotationItem>() + a.comment.capacity())
                .sum::<usize>()
            + self.scene.selected_ids.len() * std::mem::size_of::<AnnotationId>()
    }
}

/// Exact document frame for reversible pasted-layer edits, with no pixel buffer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CanvasBounds {
    pub image_size: Vec2,
    pub base_image_offset: Pos2,
}

/// Reversible document command. Vector edits retain only lightweight metadata;
/// pixel edits retain their affected pixels, without cached GPU handles.
#[derive(Clone, Debug, PartialEq)]
pub enum CanvasCommand {
    WithRetiredComments {
        command: Box<CanvasCommand>,
        notes: Vec<(usize, crate::canvas::AttachedComment)>,
        restore: bool,
    },
    AttachedComment {
        id: AnnotationId,
        index: usize,
        before: Option<crate::canvas::AttachedComment>,
        after: Option<crate::canvas::AttachedComment>,
    },
    /// Exact bounds around a pasted-layer edit. Recomputing its union on undo can
    /// expand a cropped document that deliberately clips an outlying layer.
    WithCanvasBounds {
        command: Box<CanvasCommand>,
        before: CanvasBounds,
        after: CanvasBounds,
    },
    /// One creation command and all shared-card mutations it caused, undone atomically.
    WithAnnotationGrouping {
        command: Box<CanvasCommand>,
        changes: Vec<AnnotationGroupChange>,
    },
    ResizeCanvas {
        before: Arc<CanvasGeometrySnapshot>,
        after: Arc<CanvasGeometrySnapshot>,
    },
    AddAnnotation {
        item: AnnotationItem,
        index: usize,
        previous_selected_id: Option<AnnotationId>,
    },
    DeleteAnnotation {
        item: AnnotationItem,
        index: usize,
        previous_selected_id: Option<AnnotationId>,
    },
    MoveAnnotation {
        id: AnnotationId,
        delta_doc: Vec2,
    },
    ResizeAnnotation {
        id: AnnotationId,
        old_rect: Rect,
        new_rect: Rect,
    },
    UpdateRedactionMode {
        id: AnnotationId,
        old_mode: RedactionMode,
        new_mode: RedactionMode,
        old_block_size: u32,
        new_block_size: u32,
    },
    UpdateStatusStampKind {
        id: AnnotationId,
        old_kind: StatusStampKind,
        new_kind: StatusStampKind,
        old_color: Color32,
        new_color: Color32,
    },
    EditComment {
        id: AnnotationId,
        old_comment: String,
        new_comment: String,
    },
    EditOverviewNotes {
        old_notes: String,
        new_notes: String,
    },
    UpdateOverviewLinks {
        changes: Vec<AnnotationGroupChange>,
        notes: Option<(String, String)>,
    },
    UpdateStyle {
        id: AnnotationId,
        old_color: Color32,
        new_color: Color32,
        old_stroke_width: f32,
        new_stroke_width: f32,
        old_scale: f32,
        new_scale: f32,
    },
    ClearAnnotations {
        removed_items: Vec<AnnotationItem>,
        previous_selected_id: Option<AnnotationId>,
    },
    /// Reversible pixel patch for region Cut (`Ctrl+X`) and Paste (`Ctrl+V`) operations.
    PatchImageRegion {
        x: usize,
        y: usize,
        width: usize,
        height: usize,
        old_pixels: Vec<Color32>,
        new_pixels: Vec<Color32>,
        old_image_size: [usize; 2],
        new_image_size: [usize; 2],
        old_selection_rect_doc: Option<Rect>,
        new_selection_rect_doc: Option<Rect>,
    },
    /// Reversible addition of a movable pasted image layer.
    AddPastedImageLayer {
        layer: PastedImageLayer,
        index: usize,
        previous_selected_layer_id: Option<AnnotationId>,
    },
    /// Reversible deletion or Cut (`Ctrl+X`) of a movable pasted image layer.
    DeletePastedImageLayer {
        layer: PastedImageLayer,
        index: usize,
        previous_selected_layer_id: Option<AnnotationId>,
    },
    /// Reversible translation of a movable pasted image layer.
    MovePastedImageLayer {
        id: AnnotationId,
        delta_doc: Vec2,
    },
    /// Reversible resize/scale of a movable pasted image layer.
    ResizePastedImageLayer {
        id: AnnotationId,
        old_rect: Rect,
        new_rect: Rect,
    },
    /// Reversible endpoint/bounding-box reshape of a `Line` or `Arrow` segment.
    ReshapeSegment {
        id: AnnotationId,
        old_start: Pos2,
        old_end: Pos2,
        new_start: Pos2,
        new_end: Pos2,
    },
    /// Reversible z-order reordering of an annotation or movable pasted image layer.
    ReorderAnnotation {
        id: AnnotationId,
        from_index: usize,
        to_index: usize,
    },
    /// Reversible grouping or ungrouping of multiple canvas annotations into a shared comment card.
    UpdateAnnotationGrouping {
        changes: Vec<AnnotationGroupChange>,
        previous_selected_id: Option<AnnotationId>,
        new_selected_id: Option<AnnotationId>,
    },
}

#[path = "history_annotation_grouping.rs"]
mod annotation_grouping;
pub use annotation_grouping::AnnotationGroupChange;

impl CanvasCommand {
    /// Human-readable command label for status displays and telemetry.
    pub fn label(&self) -> &'static str {
        match self {
            Self::AttachedComment { .. } => "Edit Comment Box",
            Self::WithCanvasBounds { command, .. }
            | Self::WithAnnotationGrouping { command, .. }
            | Self::WithRetiredComments { command, .. } => command.label(),
            Self::ResizeCanvas { .. } => "Crop or Cut Canvas",
            Self::AddAnnotation { .. } => "Add Annotation",
            Self::DeleteAnnotation { .. } => "Delete Annotation",
            Self::MoveAnnotation { .. } => "Move Annotation",
            Self::ResizeAnnotation { .. } => "Resize Annotation",
            Self::ReshapeSegment { .. } => "Resize Segment",
            Self::UpdateRedactionMode { .. } => "Update Redaction Mode",
            Self::UpdateStatusStampKind { .. } => "Update Status Stamp Kind",
            Self::EditComment { .. } => "Edit Comment",
            Self::EditOverviewNotes { .. } => "Edit Overview Notes",
            Self::UpdateOverviewLinks { .. } => "Update Overview Links",
            Self::UpdateStyle { .. } => "Update Style",
            Self::ClearAnnotations { .. } => "Clear Annotations",
            Self::PatchImageRegion { .. } => "Patch Image Region",
            Self::AddPastedImageLayer { .. } => "Add Pasted Image Layer",
            Self::DeletePastedImageLayer { .. } => "Delete Pasted Image Layer",
            Self::MovePastedImageLayer { .. } => "Move Pasted Image Layer",
            Self::ResizePastedImageLayer { .. } => "Resize Pasted Image Layer",
            Self::ReorderAnnotation { .. } => "Reorder Layer",
            Self::UpdateAnnotationGrouping { .. } => "Update Annotation Grouping",
        }
    }

    /// Returns the algebraic inverse command for this operation.
    pub fn inverse(&self) -> Self {
        match self {
            Self::WithRetiredComments { command, notes, restore } => Self::WithRetiredComments {
                command: Box::new(command.inverse()),
                notes: notes.clone(),
                restore: !restore,
            },
            Self::AttachedComment { id, index, before, after } => Self::AttachedComment {
                id: *id,
                index: *index,
                before: after.clone(),
                after: before.clone(),
            },
            Self::WithCanvasBounds { command, before, after } => Self::WithCanvasBounds {
                command: Box::new(command.inverse()),
                before: *after,
                after: *before,
            },
            Self::WithAnnotationGrouping { command, changes } => Self::WithAnnotationGrouping {
                command: Box::new(command.inverse()),
                changes: changes.iter().map(AnnotationGroupChange::inverse).collect(),
            },
            Self::ResizeCanvas { before, after } => {
                Self::ResizeCanvas { before: Arc::clone(after), after: Arc::clone(before) }
            }
            Self::AddAnnotation { item, index, previous_selected_id } => Self::DeleteAnnotation {
                item: item.clone(),
                index: *index,
                previous_selected_id: *previous_selected_id,
            },
            Self::DeleteAnnotation { item, index, previous_selected_id } => Self::AddAnnotation {
                item: item.clone(),
                index: *index,
                previous_selected_id: *previous_selected_id,
            },
            Self::MoveAnnotation { id, delta_doc } => {
                Self::MoveAnnotation { id: *id, delta_doc: -*delta_doc }
            }
            Self::ResizeAnnotation { id, old_rect, new_rect } => {
                Self::ResizeAnnotation { id: *id, old_rect: *new_rect, new_rect: *old_rect }
            }
            Self::UpdateRedactionMode {
                id,
                old_mode,
                new_mode,
                old_block_size,
                new_block_size,
            } => Self::UpdateRedactionMode {
                id: *id,
                old_mode: *new_mode,
                new_mode: *old_mode,
                old_block_size: *new_block_size,
                new_block_size: *old_block_size,
            },
            Self::UpdateStatusStampKind { id, old_kind, new_kind, old_color, new_color } => {
                Self::UpdateStatusStampKind {
                    id: *id,
                    old_kind: *new_kind,
                    new_kind: *old_kind,
                    old_color: *new_color,
                    new_color: *old_color,
                }
            }
            Self::EditComment { id, old_comment, new_comment } => Self::EditComment {
                id: *id,
                old_comment: new_comment.clone(),
                new_comment: old_comment.clone(),
            },
            Self::EditOverviewNotes { old_notes, new_notes } => Self::EditOverviewNotes {
                old_notes: new_notes.clone(),
                new_notes: old_notes.clone(),
            },
            Self::UpdateOverviewLinks { changes, notes } => Self::UpdateOverviewLinks {
                changes: changes.iter().map(AnnotationGroupChange::inverse).collect(),
                notes: notes.as_ref().map(|(before, after)| (after.clone(), before.clone())),
            },
            Self::UpdateStyle {
                id,
                old_color,
                new_color,
                old_stroke_width,
                new_stroke_width,
                old_scale,
                new_scale,
            } => Self::UpdateStyle {
                id: *id,
                old_color: *new_color,
                new_color: *old_color,
                old_stroke_width: *new_stroke_width,
                new_stroke_width: *old_stroke_width,
                old_scale: *new_scale,
                new_scale: *old_scale,
            },
            Self::ClearAnnotations { removed_items, previous_selected_id } => {
                Self::ClearAnnotations {
                    removed_items: removed_items.clone(),
                    previous_selected_id: *previous_selected_id,
                }
            }
            Self::PatchImageRegion {
                x,
                y,
                width,
                height,
                old_pixels,
                new_pixels,
                old_image_size,
                new_image_size,
                old_selection_rect_doc,
                new_selection_rect_doc,
            } => Self::PatchImageRegion {
                x: *x,
                y: *y,
                width: *width,
                height: *height,
                old_pixels: new_pixels.clone(),
                new_pixels: old_pixels.clone(),
                old_image_size: *new_image_size,
                new_image_size: *old_image_size,
                old_selection_rect_doc: *new_selection_rect_doc,
                new_selection_rect_doc: *old_selection_rect_doc,
            },
            Self::AddPastedImageLayer { layer, index, previous_selected_layer_id } => {
                Self::DeletePastedImageLayer {
                    layer: layer.clone(),
                    index: *index,
                    previous_selected_layer_id: *previous_selected_layer_id,
                }
            }
            Self::DeletePastedImageLayer { layer, index, previous_selected_layer_id } => {
                Self::AddPastedImageLayer {
                    layer: layer.clone(),
                    index: *index,
                    previous_selected_layer_id: *previous_selected_layer_id,
                }
            }
            Self::MovePastedImageLayer { id, delta_doc } => {
                Self::MovePastedImageLayer { id: *id, delta_doc: -*delta_doc }
            }
            Self::ResizePastedImageLayer { id, old_rect, new_rect } => {
                Self::ResizePastedImageLayer { id: *id, old_rect: *new_rect, new_rect: *old_rect }
            }
            Self::ReshapeSegment { id, old_start, old_end, new_start, new_end } => {
                Self::ReshapeSegment {
                    id: *id,
                    old_start: *new_start,
                    old_end: *new_end,
                    new_start: *old_start,
                    new_end: *old_end,
                }
            }
            Self::ReorderAnnotation { id, from_index, to_index } => {
                Self::ReorderAnnotation { id: *id, from_index: *to_index, to_index: *from_index }
            }
            Self::UpdateAnnotationGrouping { changes, previous_selected_id, new_selected_id } => {
                Self::UpdateAnnotationGrouping {
                    changes: changes.iter().map(AnnotationGroupChange::inverse).collect(),
                    previous_selected_id: *new_selected_id,
                    new_selected_id: *previous_selected_id,
                }
            }
        }
    }

    /// Estimates command memory, including retained pixels for raster edits.
    pub fn allocated_vector_bytes(&self) -> usize {
        let base = std::mem::size_of::<Self>();
        let extra = match self {
            Self::WithRetiredComments { command, notes, .. } => {
                command.allocated_vector_bytes()
                    + notes.capacity()
                        * std::mem::size_of::<(usize, crate::canvas::AttachedComment)>()
                    + notes.iter().map(|(_, note)| note.text.capacity()).sum::<usize>()
            }
            Self::AttachedComment { before, after, .. } => before
                .iter()
                .chain(after.iter())
                .map(|note| std::mem::size_of_val(note) + note.text.capacity())
                .sum(),
            Self::WithCanvasBounds { command, .. } => command.allocated_vector_bytes(),
            Self::WithAnnotationGrouping { command, changes } => {
                command.allocated_vector_bytes()
                    + changes.iter().map(AnnotationGroupChange::allocated_bytes).sum::<usize>()
            }
            Self::ResizeCanvas { before, after } => {
                before.allocated_bytes() + after.allocated_bytes()
            }
            Self::AddAnnotation { item, .. } | Self::DeleteAnnotation { item, .. } => {
                item.comment.capacity()
            }
            Self::MoveAnnotation { .. }
            | Self::ResizeAnnotation { .. }
            | Self::ReshapeSegment { .. }
            | Self::UpdateRedactionMode { .. }
            | Self::UpdateStatusStampKind { .. }
            | Self::UpdateStyle { .. }
            | Self::MovePastedImageLayer { .. }
            | Self::ResizePastedImageLayer { .. }
            | Self::ReorderAnnotation { .. } => 0,
            Self::UpdateAnnotationGrouping { changes, .. } => {
                changes.iter().map(AnnotationGroupChange::allocated_bytes).sum()
            }
            Self::EditComment { old_comment, new_comment, .. } => {
                old_comment.capacity() + new_comment.capacity()
            }
            Self::EditOverviewNotes { old_notes, new_notes } => {
                old_notes.capacity() + new_notes.capacity()
            }
            Self::UpdateOverviewLinks { changes, notes } => {
                changes.iter().map(AnnotationGroupChange::allocated_bytes).sum::<usize>()
                    + notes
                        .as_ref()
                        .map_or(0, |(before, after)| before.capacity() + after.capacity())
            }
            Self::ClearAnnotations { removed_items, .. } => removed_items
                .iter()
                .map(|a| std::mem::size_of::<AnnotationItem>() + a.comment.capacity())
                .sum(),
            Self::PatchImageRegion { old_pixels, new_pixels, .. } => {
                (old_pixels.capacity() + new_pixels.capacity()) * std::mem::size_of::<Color32>()
            }
            Self::AddPastedImageLayer { layer, .. }
            | Self::DeletePastedImageLayer { layer, .. } => {
                layer.image.pixels.capacity() * std::mem::size_of::<Color32>()
            }
        };
        base + extra
    }

    /// Applies the forward effect of this command to the vector annotation state.
    /// Applies the forward effect of this command to `scene`.
    pub fn apply(&self, scene: &mut AnnotationScene) -> bool {
        match self {
            Self::WithRetiredComments { command, notes, restore } => {
                let changed = command.apply(scene);
                scene.replay_retired_comments(notes, *restore);
                changed || !notes.is_empty()
            }
            Self::AttachedComment { id, index, after, .. } => {
                scene.replay_attached_comment(*id, *index, after)
            }
            Self::WithCanvasBounds { command, .. } => command.apply(scene),
            Self::WithAnnotationGrouping { command, changes } => {
                let changed = command.apply(scene);
                AnnotationGroupChange::replay(changes, scene, true);
                scene.reconcile_selection();
                changed
            }
            Self::ResizeCanvas { after, .. } => {
                *scene = after.scene.clone();
                true
            }
            Self::AddAnnotation { item, index, .. } => {
                if !scene.annotations.iter().any(|a| a.id == item.id) {
                    let references = scene.point_reference_snapshot();
                    let insert_idx = (*index).min(scene.annotations.len());
                    scene.annotations.insert(insert_idx, item.clone());
                    if let Some(gid) = item.group_id {
                        for existing in scene.annotations.iter_mut() {
                            if (existing.id == gid || existing.group_id == Some(gid))
                                && !matches!(existing.kind, AnnotationKind::Redaction { .. })
                            {
                                AnnotationGroupChange::transition(
                                    Some(gid),
                                    item.comment.clone(),
                                    existing.has_comment_box,
                                    existing,
                                );
                            }
                        }
                    }
                    let _ = scene.reindex_badges_after_edit(&references);
                }
                scene.set_primary_selection(Some(item.id));
                scene.advance_id_past(item.id);
                true
            }
            Self::DeleteAnnotation { item, .. } => {
                scene.remove_review_annotation(item.id).is_some()
            }
            Self::MoveAnnotation { id, delta_doc } => {
                if let Some(target) = scene.annotations.iter_mut().find(|a| a.id == *id) {
                    target.translate_in_document(*delta_doc);
                    true
                } else {
                    false
                }
            }
            Self::ResizeAnnotation { id, new_rect, .. } => {
                if let Some(target) = scene.annotations.iter_mut().find(|a| a.id == *id) {
                    match &mut target.kind {
                        AnnotationKind::Redaction { rect, .. }
                        | AnnotationKind::Rectangle { rect }
                        | AnnotationKind::Ellipse { rect }
                        | AnnotationKind::TextCallout { rect, .. } => {
                            *rect = *new_rect;
                            true
                        }
                        _ => false,
                    }
                } else {
                    false
                }
            }
            Self::ReshapeSegment { id, new_start, new_end, .. } => {
                if let Some(target) = scene.annotations.iter_mut().find(|a| a.id == *id) {
                    match &mut target.kind {
                        AnnotationKind::Line { start, end }
                        | AnnotationKind::Arrow { start, end } => {
                            *start = *new_start;
                            *end = *new_end;
                            true
                        }
                        _ => false,
                    }
                } else {
                    false
                }
            }
            Self::UpdateRedactionMode { id, new_mode, new_block_size, .. } => {
                if let Some(target) = scene.annotations.iter_mut().find(|a| a.id == *id) {
                    if let AnnotationKind::Redaction { mode, block_size, .. } = &mut target.kind {
                        *mode = *new_mode;
                        *block_size = (*new_block_size)
                            .clamp(MIN_REDACTION_BLOCK_SIZE, MAX_REDACTION_BLOCK_SIZE);
                        true
                    } else {
                        false
                    }
                } else {
                    false
                }
            }
            Self::UpdateStatusStampKind { id, new_kind, new_color, .. } => {
                if let Some(target) = scene.annotations.iter_mut().find(|a| a.id == *id) {
                    if let AnnotationKind::StatusStamp { stamp_kind, .. } = &mut target.kind {
                        *stamp_kind = *new_kind;
                        target.color = *new_color;
                        true
                    } else {
                        false
                    }
                } else {
                    false
                }
            }
            Self::EditComment { id, new_comment, .. } => {
                let target_group =
                    scene.annotations.iter().find(|a| a.id == *id).and_then(|a| a.group_id);
                let mut updated = false;
                for target in scene.annotations.iter_mut() {
                    if target.id == *id
                        || (target_group.is_some() && target.group_id == target_group)
                    {
                        target.comment = new_comment.clone();
                        if let AnnotationKind::TextCallout { rect, .. } = &mut target.kind {
                            *rect = compute_text_callout_wrapped_rect(
                                rect.min,
                                rect.size(),
                                &target.comment,
                                target.scale,
                            );
                        }
                        updated = true;
                    }
                }
                updated
            }
            Self::EditOverviewNotes { .. } => true,
            Self::UpdateOverviewLinks { changes, .. } => {
                let updated = AnnotationGroupChange::replay(changes, scene, true);
                scene.reconcile_selection();
                updated
            }
            Self::UpdateStyle { id, new_color, new_stroke_width, new_scale, .. } => {
                if let Some(target) = scene.annotations.iter_mut().find(|a| a.id == *id) {
                    target.color = *new_color;
                    target.stroke_width = (*new_stroke_width).max(0.5);
                    target.scale = (*new_scale).max(0.1);
                    if let AnnotationKind::TextCallout { rect, .. } = &mut target.kind {
                        *rect = compute_text_callout_wrapped_rect(
                            rect.min,
                            rect.size(),
                            &target.comment,
                            target.scale,
                        );
                    }
                    true
                } else {
                    false
                }
            }
            Self::ClearAnnotations { .. } => {
                if scene.annotations.is_empty() {
                    false
                } else {
                    scene.annotations.clear();
                    scene.deselect_all();
                    scene.pending_shift_group_target_id = None;
                    scene.hovered_id = None;
                    true
                }
            }
            Self::ReorderAnnotation { id, to_index, .. } => {
                if let Some(cur_idx) = scene.annotations.iter().position(|a| a.id == *id) {
                    let item = scene.annotations.remove(cur_idx);
                    let target_idx = (*to_index).min(scene.annotations.len());
                    scene.annotations.insert(target_idx, item);
                    scene.reindex_badges();
                }
                true
            }
            Self::UpdateAnnotationGrouping { changes, new_selected_id, .. } => {
                let updated = AnnotationGroupChange::replay(changes, scene, true);
                if updated {
                    let valid_sel = (*new_selected_id)
                        .filter(|sel| scene.annotations.iter().any(|a| a.id == *sel));
                    scene.set_primary_selection(valid_sel);
                }
                updated
            }
            Self::PatchImageRegion { .. }
            | Self::AddPastedImageLayer { .. }
            | Self::DeletePastedImageLayer { .. }
            | Self::MovePastedImageLayer { .. }
            | Self::ResizePastedImageLayer { .. } => true,
        }
    }

    /// Reverses the effect of this command on `scene`.
    pub fn unapply(&self, scene: &mut AnnotationScene) -> bool {
        match self {
            Self::WithRetiredComments { command, notes, restore } => {
                let changed = command.unapply(scene);
                scene.replay_retired_comments(notes, !restore);
                changed || !notes.is_empty()
            }
            Self::AttachedComment { id, index, before, .. } => {
                scene.replay_attached_comment(*id, *index, before)
            }
            Self::WithCanvasBounds { command, .. } => command.unapply(scene),
            Self::WithAnnotationGrouping { command, changes } => {
                let changed = command.unapply(scene);
                AnnotationGroupChange::replay(changes, scene, false);
                scene.reconcile_selection();
                changed
            }
            Self::ResizeCanvas { before, .. } => {
                *scene = before.scene.clone();
                true
            }
            Self::AddAnnotation { item, previous_selected_id, .. } => {
                if scene.remove_review_annotation(item.id).is_some() {
                    let valid_prev = (*previous_selected_id)
                        .filter(|prev| scene.annotations.iter().any(|a| a.id == *prev));
                    scene.set_primary_selection(valid_prev);
                    true
                } else {
                    false
                }
            }
            Self::DeleteAnnotation { item, index, previous_selected_id } => {
                if !scene.annotations.iter().any(|a| a.id == item.id) {
                    let references = scene.point_reference_snapshot();
                    let insert_idx = (*index).min(scene.annotations.len());
                    scene.annotations.insert(insert_idx, item.clone());
                    if let Some(gid) = item.group_id {
                        for existing in scene.annotations.iter_mut() {
                            if (existing.id == gid || existing.group_id == Some(gid))
                                && !matches!(existing.kind, AnnotationKind::Redaction { .. })
                            {
                                existing.group_id = Some(gid);
                            }
                        }
                    }
                    let _ = scene.reindex_badges_after_edit(&references);
                }
                let restored_sel = (*previous_selected_id)
                    .filter(|prev| scene.annotations.iter().any(|a| a.id == *prev))
                    .or(Some(item.id));
                scene.set_primary_selection(restored_sel);
                scene.advance_id_past(item.id);
                true
            }
            Self::MoveAnnotation { id, delta_doc } => {
                if let Some(target) = scene.annotations.iter_mut().find(|a| a.id == *id) {
                    target.translate_in_document(-*delta_doc);
                    true
                } else {
                    false
                }
            }
            Self::ResizeAnnotation { id, old_rect, .. } => {
                if let Some(target) = scene.annotations.iter_mut().find(|a| a.id == *id) {
                    match &mut target.kind {
                        AnnotationKind::Redaction { rect, .. }
                        | AnnotationKind::Rectangle { rect }
                        | AnnotationKind::Ellipse { rect }
                        | AnnotationKind::TextCallout { rect, .. } => {
                            *rect = *old_rect;
                            true
                        }
                        _ => false,
                    }
                } else {
                    false
                }
            }
            Self::ReshapeSegment { id, old_start, old_end, .. } => {
                if let Some(target) = scene.annotations.iter_mut().find(|a| a.id == *id) {
                    match &mut target.kind {
                        AnnotationKind::Line { start, end }
                        | AnnotationKind::Arrow { start, end } => {
                            *start = *old_start;
                            *end = *old_end;
                            true
                        }
                        _ => false,
                    }
                } else {
                    false
                }
            }
            Self::UpdateRedactionMode { id, old_mode, old_block_size, .. } => {
                if let Some(target) = scene.annotations.iter_mut().find(|a| a.id == *id) {
                    if let AnnotationKind::Redaction { mode, block_size, .. } = &mut target.kind {
                        *mode = *old_mode;
                        *block_size = (*old_block_size)
                            .clamp(MIN_REDACTION_BLOCK_SIZE, MAX_REDACTION_BLOCK_SIZE);
                        true
                    } else {
                        false
                    }
                } else {
                    false
                }
            }
            Self::UpdateStatusStampKind { id, old_kind, old_color, .. } => {
                if let Some(target) = scene.annotations.iter_mut().find(|a| a.id == *id) {
                    if let AnnotationKind::StatusStamp { stamp_kind, .. } = &mut target.kind {
                        *stamp_kind = *old_kind;
                        target.color = *old_color;
                        true
                    } else {
                        false
                    }
                } else {
                    false
                }
            }
            Self::EditComment { id, old_comment, .. } => {
                let target_group =
                    scene.annotations.iter().find(|a| a.id == *id).and_then(|a| a.group_id);
                let mut updated = false;
                for target in scene.annotations.iter_mut() {
                    if target.id == *id
                        || (target_group.is_some() && target.group_id == target_group)
                    {
                        target.comment = old_comment.clone();
                        if let AnnotationKind::TextCallout { rect, .. } = &mut target.kind {
                            *rect = compute_text_callout_wrapped_rect(
                                rect.min,
                                rect.size(),
                                &target.comment,
                                target.scale,
                            );
                        }
                        updated = true;
                    }
                }
                updated
            }
            Self::EditOverviewNotes { .. } => true,
            Self::UpdateOverviewLinks { changes, .. } => {
                let updated = AnnotationGroupChange::replay(changes, scene, false);
                scene.reconcile_selection();
                updated
            }
            Self::UpdateStyle { id, old_color, old_stroke_width, old_scale, .. } => {
                if let Some(target) = scene.annotations.iter_mut().find(|a| a.id == *id) {
                    target.color = *old_color;
                    target.stroke_width = (*old_stroke_width).max(0.5);
                    target.scale = (*old_scale).max(0.1);
                    if let AnnotationKind::TextCallout { rect, .. } = &mut target.kind {
                        *rect = compute_text_callout_wrapped_rect(
                            rect.min,
                            rect.size(),
                            &target.comment,
                            target.scale,
                        );
                    }
                    true
                } else {
                    false
                }
            }
            Self::ClearAnnotations { removed_items, previous_selected_id } => {
                scene.annotations = removed_items.clone();
                scene.reindex_badges();
                if let Some(max_id) = scene.annotations.iter().map(|item| item.id).max() {
                    scene.advance_id_past(max_id);
                }
                let valid_prev = (*previous_selected_id)
                    .filter(|prev| scene.annotations.iter().any(|a| a.id == *prev));
                scene.set_primary_selection(valid_prev);
                true
            }
            Self::ReorderAnnotation { id, from_index, .. } => {
                if let Some(cur_idx) = scene.annotations.iter().position(|a| a.id == *id) {
                    let item = scene.annotations.remove(cur_idx);
                    let target_idx = (*from_index).min(scene.annotations.len());
                    scene.annotations.insert(target_idx, item);
                    scene.reindex_badges();
                }
                true
            }
            Self::UpdateAnnotationGrouping { changes, previous_selected_id, .. } => {
                let updated = AnnotationGroupChange::replay(changes, scene, false);
                if updated {
                    let valid_prev = (*previous_selected_id)
                        .filter(|prev| scene.annotations.iter().any(|a| a.id == *prev));
                    scene.set_primary_selection(valid_prev);
                }
                updated
            }
            Self::PatchImageRegion { .. }
            | Self::AddPastedImageLayer { .. }
            | Self::DeletePastedImageLayer { .. }
            | Self::MovePastedImageLayer { .. }
            | Self::ResizePastedImageLayer { .. } => true,
        }
    }

    /// Applies the forward effect of a movable pasted image layer command.
    pub fn apply_pasted_layer(
        &self,
        raster: &mut CanvasRasterSurface,
        next_annotation_id: &mut AnnotationId,
    ) -> bool {
        let changed = match self {
            Self::WithCanvasBounds { command, .. }
            | Self::WithAnnotationGrouping { command, .. }
            | Self::WithRetiredComments { command, .. } => {
                command.apply_pasted_layer(raster, next_annotation_id)
            }
            Self::AddPastedImageLayer { layer, index, .. } => {
                if !raster.pasted_layers.iter().any(|l| l.id == layer.id) {
                    let insert_idx = (*index).min(raster.pasted_layers.len());
                    raster.pasted_layers.insert(insert_idx, layer.clone());
                }
                raster.selected_pasted_layer_id = Some(layer.id);
                *next_annotation_id = (*next_annotation_id).max(layer.id.saturating_add(1));
                true
            }
            Self::DeletePastedImageLayer { layer, .. } => {
                let before_len = raster.pasted_layers.len();
                raster.pasted_layers.retain(|l| l.id != layer.id);
                if raster.selected_pasted_layer_id == Some(layer.id) {
                    raster.selected_pasted_layer_id = None;
                }
                raster.pasted_layers.len() != before_len
            }
            Self::MovePastedImageLayer { id, delta_doc } => {
                if let Some(target) = raster.pasted_layers.iter_mut().find(|l| l.id == *id) {
                    target.rect = target.rect.translate(*delta_doc);
                    true
                } else {
                    false
                }
            }
            Self::ResizePastedImageLayer { id, new_rect, .. } => {
                if let Some(target) = raster.pasted_layers.iter_mut().find(|l| l.id == *id) {
                    target.rect = *new_rect;
                    true
                } else {
                    false
                }
            }
            Self::ReorderAnnotation { id, to_index, .. } => {
                if let Some(cur_idx) = raster.pasted_layers.iter().position(|l| l.id == *id) {
                    let layer = raster.pasted_layers.remove(cur_idx);
                    let target_idx = (*to_index).min(raster.pasted_layers.len());
                    raster.pasted_layers.insert(target_idx, layer);
                    true
                } else {
                    false
                }
            }
            _ => false,
        };
        if changed {
            raster.invalidate_texture();
        }
        changed
    }

    /// Reverses the effect of a movable pasted image layer command.
    pub fn unapply_pasted_layer(
        &self,
        raster: &mut CanvasRasterSurface,
        next_annotation_id: &mut AnnotationId,
    ) -> bool {
        let changed = match self {
            Self::WithCanvasBounds { command, .. }
            | Self::WithAnnotationGrouping { command, .. }
            | Self::WithRetiredComments { command, .. } => {
                command.unapply_pasted_layer(raster, next_annotation_id)
            }
            Self::AddPastedImageLayer { layer, previous_selected_layer_id, .. } => {
                let before_len = raster.pasted_layers.len();
                raster.pasted_layers.retain(|l| l.id != layer.id);
                raster.selected_pasted_layer_id = (*previous_selected_layer_id)
                    .filter(|prev| raster.pasted_layers.iter().any(|l| l.id == *prev));
                raster.pasted_layers.len() != before_len
            }
            Self::DeletePastedImageLayer { layer, index, previous_selected_layer_id } => {
                if !raster.pasted_layers.iter().any(|l| l.id == layer.id) {
                    let insert_idx = (*index).min(raster.pasted_layers.len());
                    raster.pasted_layers.insert(insert_idx, layer.clone());
                }
                raster.selected_pasted_layer_id = (*previous_selected_layer_id)
                    .filter(|prev| raster.pasted_layers.iter().any(|l| l.id == *prev))
                    .or(Some(layer.id));
                *next_annotation_id = (*next_annotation_id).max(layer.id.saturating_add(1));
                true
            }
            Self::MovePastedImageLayer { id, delta_doc } => {
                if let Some(target) = raster.pasted_layers.iter_mut().find(|l| l.id == *id) {
                    target.rect = target.rect.translate(-*delta_doc);
                    true
                } else {
                    false
                }
            }
            Self::ResizePastedImageLayer { id, old_rect, .. } => {
                if let Some(target) = raster.pasted_layers.iter_mut().find(|l| l.id == *id) {
                    target.rect = *old_rect;
                    true
                } else {
                    false
                }
            }
            Self::ReorderAnnotation { id, from_index, .. } => {
                if let Some(cur_idx) = raster.pasted_layers.iter().position(|l| l.id == *id) {
                    let layer = raster.pasted_layers.remove(cur_idx);
                    let target_idx = (*from_index).min(raster.pasted_layers.len());
                    raster.pasted_layers.insert(target_idx, layer);
                    true
                } else {
                    false
                }
            }
            _ => false,
        };
        if changed {
            raster.invalidate_texture();
        }
        changed
    }

    /// Applies the forward pixel-region mutation of a `PatchImageRegion` command onto `raster`,
    /// `image_size`, and `selection_rect_doc`.
    pub fn apply_image_patch(
        &self,
        raster: &mut CanvasRasterSurface,
        image_size: &mut Vec2,
        selection_rect_doc: &mut Option<Rect>,
        bg_fill: Color32,
    ) -> bool {
        let Self::PatchImageRegion {
            x,
            y,
            width,
            height,
            old_pixels,
            new_pixels,
            old_image_size,
            new_image_size,
            new_selection_rect_doc,
            ..
        } = self
        else {
            return false;
        };

        // Full-canvas replacement path (when old_pixels and new_pixels store full images of different sizes)
        if *x == 0
            && *y == 0
            && new_pixels.len() == new_image_size[0] * new_image_size[1]
            && old_pixels.len() == old_image_size[0] * old_image_size[1]
            && (*width != new_image_size[0]
                || *height != new_image_size[1]
                || old_pixels.len() != new_pixels.len())
        {
            raster.image_data = egui::ColorImage {
                size: *new_image_size,
                source_size: Vec2::new(new_image_size[0] as f32, new_image_size[1] as f32),
                pixels: new_pixels.clone(),
            };
            *image_size = Vec2::new(new_image_size[0] as f32, new_image_size[1] as f32);
            *selection_rect_doc = *new_selection_rect_doc;
            raster.sync_base_image_from_patch_command(self, *image_size);
            raster.invalidate_texture();
            return true;
        }

        // Expand canvas first if new_image_size is larger than current raster.image_data.size
        if new_image_size[0] > raster.image_data.size[0]
            || new_image_size[1] > raster.image_data.size[1]
        {
            let cur_w = raster.image_data.size[0];
            let cur_h = raster.image_data.size[1];
            let target_w = new_image_size[0].max(cur_w);
            let target_h = new_image_size[1].max(cur_h);
            let mut expanded = vec![bg_fill; target_w * target_h];
            for ry in 0..cur_h {
                let src_row = ry * cur_w;
                let dst_row = ry * target_w;
                for rx in 0..cur_w {
                    if let Some(&px) = raster.image_data.pixels.get(src_row + rx) {
                        expanded[dst_row + rx] = px;
                    }
                }
            }
            raster.image_data = egui::ColorImage {
                size: [target_w, target_h],
                source_size: Vec2::new(target_w as f32, target_h as f32),
                pixels: expanded,
            };
            *image_size = Vec2::new(target_w as f32, target_h as f32);
        }

        // Write new_pixels into [x .. x + width, y .. y + height] in-place
        let canvas_w = raster.image_data.size[0];
        let canvas_h = raster.image_data.size[1];
        for ry in 0..*height {
            let dst_y = *y + ry;
            if dst_y >= canvas_h {
                break;
            }
            let src_row = ry * *width;
            let dst_row = dst_y * canvas_w;
            for rx in 0..*width {
                let dst_x = *x + rx;
                if dst_x >= canvas_w {
                    break;
                }
                if let Some(&px) = new_pixels.get(src_row + rx)
                    && let Some(slot) = raster.image_data.pixels.get_mut(dst_row + dst_x)
                {
                    *slot = px;
                }
            }
        }

        // Shrink canvas if new_image_size is smaller than current raster.image_data.size (e.g., undoing an expanding paste)
        if raster.image_data.size != *new_image_size {
            let cur_w = raster.image_data.size[0];
            let cur_h = raster.image_data.size[1];
            let target_w = new_image_size[0];
            let target_h = new_image_size[1];
            let mut resized = vec![bg_fill; target_w * target_h];
            for ry in 0..cur_h.min(target_h) {
                let src_row = ry * cur_w;
                let dst_row = ry * target_w;
                for rx in 0..cur_w.min(target_w) {
                    if let Some(&px) = raster.image_data.pixels.get(src_row + rx) {
                        resized[dst_row + rx] = px;
                    }
                }
            }
            raster.image_data = egui::ColorImage {
                size: [target_w, target_h],
                source_size: Vec2::new(target_w as f32, target_h as f32),
                pixels: resized,
            };
            *image_size = Vec2::new(target_w as f32, target_h as f32);
        }

        *selection_rect_doc = *new_selection_rect_doc;
        raster.sync_base_image_from_patch_command(self, *image_size);
        raster.invalidate_texture();
        true
    }

    /// Reverses the pixel-region mutation of a `PatchImageRegion` command onto `raster`,
    /// `image_size`, and `selection_rect_doc`.
    pub fn unapply_image_patch(
        &self,
        raster: &mut CanvasRasterSurface,
        image_size: &mut Vec2,
        selection_rect_doc: &mut Option<Rect>,
        bg_fill: Color32,
    ) -> bool {
        if matches!(self, Self::PatchImageRegion { .. }) {
            self.inverse().apply_image_patch(raster, image_size, selection_rect_doc, bg_fill)
        } else {
            false
        }
    }

    /// Applies the forward effect of this command to both `scene` and whole-image `overview_notes`.
    pub fn apply_with_overview(
        &self,
        scene: &mut AnnotationScene,
        overview_notes: &mut String,
    ) -> bool {
        match self {
            Self::EditOverviewNotes { new_notes, .. }
            | Self::UpdateOverviewLinks { notes: Some((_, new_notes)), .. } => {
                overview_notes.clone_from(new_notes);
            }
            _ => {}
        }
        self.apply(scene)
    }

    /// Reverses the effect of this command on both `scene` and whole-image `overview_notes`.
    pub fn unapply_with_overview(
        &self,
        scene: &mut AnnotationScene,
        overview_notes: &mut String,
    ) -> bool {
        match self {
            Self::EditOverviewNotes { old_notes, .. }
            | Self::UpdateOverviewLinks { notes: Some((old_notes, _)), .. } => {
                overview_notes.clone_from(old_notes);
            }
            _ => {}
        }
        self.unapply(scene)
    }

    /// Translates all absolute document-space coordinates stored in this command by `delta_doc`
    /// when `sync_auto_canvas_bounds` shifts the canvas origin.
    pub fn translate_document_coords(&mut self, delta_doc: Vec2) {
        if delta_doc.length_sq() <= 1e-6 || !delta_doc.is_finite() {
            return;
        }
        match self {
            Self::WithRetiredComments { command, .. } => {
                command.translate_document_coords(delta_doc)
            }
            // Bounds identify the exact frame at execution time. Only the inner
            // command follows live origin shifts, which undo reverses before use.
            Self::WithCanvasBounds { command, .. } => command.translate_document_coords(delta_doc),
            Self::WithAnnotationGrouping { command, changes } => {
                command.translate_document_coords(delta_doc);
                for change in changes {
                    change.translate(delta_doc);
                }
            }
            Self::UpdateAnnotationGrouping { changes, .. }
            | Self::UpdateOverviewLinks { changes, .. } => {
                for change in changes {
                    change.translate(delta_doc);
                }
            }
            // Earlier coordinates belong to a different document size and origin.
            // History traversal stops at this boundary rather than rebasing snapshots.
            Self::ResizeCanvas { .. } => {}
            Self::AddAnnotation { item, .. } | Self::DeleteAnnotation { item, .. } => {
                item.translate_in_document(delta_doc);
            }
            Self::ResizeAnnotation { old_rect, new_rect, .. } => {
                *old_rect = old_rect.translate(delta_doc);
                *new_rect = new_rect.translate(delta_doc);
            }
            Self::ReshapeSegment { old_start, old_end, new_start, new_end, .. } => {
                *old_start += delta_doc;
                *old_end += delta_doc;
                *new_start += delta_doc;
                *new_end += delta_doc;
            }
            Self::ClearAnnotations { removed_items, .. } => {
                for item in removed_items {
                    item.translate_in_document(delta_doc);
                }
            }
            Self::PatchImageRegion {
                x,
                y,
                width,
                height,
                old_pixels,
                new_pixels,
                old_image_size,
                new_image_size,
                old_selection_rect_doc,
                new_selection_rect_doc,
            } => {
                let is_full_replace = *x == 0
                    && *y == 0
                    && new_pixels.len() == new_image_size[0] * new_image_size[1]
                    && old_pixels.len() == old_image_size[0] * old_image_size[1]
                    && (*width != new_image_size[0]
                        || *height != new_image_size[1]
                        || old_pixels.len() != new_pixels.len());
                if !is_full_replace {
                    *x = (*x as isize + delta_doc.x.round() as isize).max(0) as usize;
                    *y = (*y as isize + delta_doc.y.round() as isize).max(0) as usize;
                }
                if let Some(sel) = old_selection_rect_doc {
                    *sel = sel.translate(delta_doc);
                }
                if let Some(sel) = new_selection_rect_doc {
                    *sel = sel.translate(delta_doc);
                }
            }
            Self::AddPastedImageLayer { layer, .. }
            | Self::DeletePastedImageLayer { layer, .. } => {
                layer.rect = layer.rect.translate(delta_doc);
            }
            Self::ResizePastedImageLayer { old_rect, new_rect, .. } => {
                *old_rect = old_rect.translate(delta_doc);
                *new_rect = new_rect.translate(delta_doc);
            }
            Self::MoveAnnotation { .. }
            | Self::MovePastedImageLayer { .. }
            | Self::UpdateRedactionMode { .. }
            | Self::UpdateStatusStampKind { .. }
            | Self::EditComment { .. }
            | Self::EditOverviewNotes { .. }
            | Self::AttachedComment { .. }
            | Self::UpdateStyle { .. }
            | Self::ReorderAnnotation { .. } => {}
        }
    }
}

/// Bounded command-pattern vector undo/redo stack with clean/dirty state tracking.
#[derive(Clone, Debug)]
pub struct UndoHistoryStack {
    change_revision: u64,
    pub undo_stack: Vec<CanvasCommand>,
    pub redo_stack: Vec<CanvasCommand>,
    pub max_entries: usize,
    pub saved_undo_depth: Option<usize>,
}

impl PartialEq for UndoHistoryStack {
    fn eq(&self, other: &Self) -> bool {
        self.undo_stack == other.undo_stack
            && self.redo_stack == other.redo_stack
            && self.max_entries == other.max_entries
            && self.saved_undo_depth == other.saved_undo_depth
    }
}

impl Default for UndoHistoryStack {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_UNDO_HISTORY)
    }
}

fn is_single_non_whitespace_char_step(prev: &str, next: &str) -> bool {
    let prev_chars: Vec<char> = prev.chars().collect();
    let next_chars: Vec<char> = next.chars().collect();
    if prev_chars.len().abs_diff(next_chars.len()) != 1 {
        return false;
    }
    let (shorter, longer) = if prev_chars.len() < next_chars.len() {
        (&prev_chars, &next_chars)
    } else {
        (&next_chars, &prev_chars)
    };
    let prefix = shorter.iter().zip(longer.iter()).take_while(|(a, b)| a == b).count();
    let suffix = shorter[prefix..]
        .iter()
        .rev()
        .zip(longer[prefix + 1..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    prefix + suffix == shorter.len() && !longer[prefix].is_whitespace()
}

impl UndoHistoryStack {
    /// Creates an empty undo/redo history stack with bounded capacity `max_entries.max(1)`.
    pub fn new(max_entries: usize) -> Self {
        Self {
            change_revision: 0,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            max_entries: max_entries.max(1),
            saved_undo_depth: Some(0),
        }
    }

    /// Returns `true` if at least one command can be undone.
    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    /// Returns `true` if at least one command can be redone.
    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    /// Returns the number of commands currently on the undo stack.
    pub fn undo_count(&self) -> usize {
        self.undo_stack.len()
    }
    pub fn change_revision(&self) -> u64 {
        self.change_revision
    }

    /// Returns the number of commands currently on the redo stack.
    pub fn redo_count(&self) -> usize {
        self.redo_stack.len()
    }

    /// Returns `true` when the current undo depth matches the last saved/clean state.
    pub fn is_at_saved_state(&self) -> bool {
        self.saved_undo_depth == Some(self.undo_stack.len())
    }

    /// Marks the current undo stack depth as the clean saved state.
    pub fn mark_saved(&mut self) {
        self.saved_undo_depth = Some(self.undo_stack.len());
    }

    /// Resets both undo and redo stacks and marks the current state as clean (`saved_undo_depth = Some(0)`).
    pub fn clear(&mut self) {
        self.change_revision = self.change_revision.saturating_add(1);
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.saved_undo_depth = Some(0);
    }

    /// Estimates the total vector command memory footprint in bytes across undo and redo stacks.
    pub fn estimated_memory_bytes(&self) -> usize {
        let undo_bytes: usize =
            self.undo_stack.iter().map(CanvasCommand::allocated_vector_bytes).sum();
        let redo_bytes: usize =
            self.redo_stack.iter().map(CanvasCommand::allocated_vector_bytes).sum();
        std::mem::size_of::<Self>() + undo_bytes + redo_bytes
    }

    /// Records a newly executed forward command, clearing the redo stack,
    /// coalescing consecutive single-character intra-word text typing edits, and evicting
    /// the oldest entry if `max_entries` is exceeded.
    pub fn push_executed(&mut self, command: CanvasCommand) {
        self.change_revision = self.change_revision.saturating_add(1);
        let at_saved_boundary = self.is_at_saved_state();
        if let Some(saved_depth) = self.saved_undo_depth
            && saved_depth > self.undo_stack.len()
        {
            // Branching after undoing past the saved state invalidates that saved depth
            self.saved_undo_depth = None;
        }
        self.redo_stack.clear();

        if !at_saved_boundary {
            match (self.undo_stack.last_mut(), &command) {
                (
                    Some(CanvasCommand::EditComment { id: prev_id, new_comment: prev_new, .. }),
                    CanvasCommand::EditComment {
                        id: next_id,
                        old_comment: next_old,
                        new_comment: next_new,
                    },
                ) if prev_id == next_id
                    && prev_new == next_old
                    && is_single_non_whitespace_char_step(prev_new, next_new) =>
                {
                    *prev_new = next_new.clone();
                    return;
                }
                (
                    Some(CanvasCommand::EditOverviewNotes { new_notes: prev_new, .. }),
                    CanvasCommand::EditOverviewNotes { old_notes: next_old, new_notes: next_new },
                ) if prev_new == next_old
                    && is_single_non_whitespace_char_step(prev_new, next_new) =>
                {
                    *prev_new = next_new.clone();
                    return;
                }
                _ => {}
            }
        }

        self.undo_stack.push(command);

        while self.undo_stack.len() > self.max_entries {
            self.undo_stack.remove(0);
            self.saved_undo_depth = match self.saved_undo_depth {
                Some(0) | None => None,
                Some(d) => Some(d - 1),
            };
        }
    }

    /// Pops the most recent command from `undo_stack`, reverses it on `scene`, and pushes it to `redo_stack`.
    pub fn undo(&mut self, scene: &mut AnnotationScene) -> Option<CanvasCommand> {
        let cmd = self.undo_stack.pop()?;
        self.change_revision = self.change_revision.saturating_add(1);
        cmd.unapply(scene);
        self.redo_stack.push(cmd.clone());
        Some(cmd)
    }

    /// Pops the most recent undone command from `redo_stack`, re-applies it to `scene`, and pushes it to `undo_stack`.
    pub fn redo(&mut self, scene: &mut AnnotationScene) -> Option<CanvasCommand> {
        let cmd = self.redo_stack.pop()?;
        self.change_revision = self.change_revision.saturating_add(1);
        cmd.apply(scene);
        self.undo_stack.push(cmd.clone());
        Some(cmd)
    }

    /// Pops the most recent command from `undo_stack`, reverses it on `scene` and `overview_notes`, and pushes it to `redo_stack`.
    pub fn undo_with_overview(
        &mut self,
        scene: &mut AnnotationScene,
        overview_notes: &mut String,
    ) -> Option<CanvasCommand> {
        let cmd = self.undo_stack.pop()?;
        self.change_revision = self.change_revision.saturating_add(1);
        cmd.unapply_with_overview(scene, overview_notes);
        self.redo_stack.push(cmd.clone());
        Some(cmd)
    }

    /// Pops the most recent undone command from `redo_stack`, re-applies it to `scene` and `overview_notes`, and pushes it to `undo_stack`.
    pub fn redo_with_overview(
        &mut self,
        scene: &mut AnnotationScene,
        overview_notes: &mut String,
    ) -> Option<CanvasCommand> {
        let cmd = self.redo_stack.pop()?;
        self.change_revision = self.change_revision.saturating_add(1);
        cmd.apply_with_overview(scene, overview_notes);
        self.undo_stack.push(cmd.clone());
        Some(cmd)
    }

    /// Translates the current coordinate era on both stacks when auto bounds shift
    /// the origin. Crop/cut snapshots form boundaries: commands beyond them are
    /// evaluated only after restoring their own raster and coordinate origin.
    pub fn translate_document_coords(&mut self, delta_doc: Vec2) {
        if delta_doc.length_sq() <= 1e-6 || !delta_doc.is_finite() {
            return;
        }
        self.change_revision = self.change_revision.saturating_add(1);
        for cmd in self.undo_stack.iter_mut().rev() {
            if matches!(cmd, CanvasCommand::ResizeCanvas { .. }) {
                break;
            }
            cmd.translate_document_coords(delta_doc);
        }
        for cmd in self.redo_stack.iter_mut().rev() {
            if matches!(cmd, CanvasCommand::ResizeCanvas { .. }) {
                break;
            }
            cmd.translate_document_coords(delta_doc);
        }
    }
}

#[cfg(test)]
#[path = "history_tests.rs"]
mod tests;
