//! Smart PNG state metadata serialization, parsing, and annotation record conversion.

use egui::{Color32, Pos2, Rect, Vec2};

use super::comments;
use super::json::{format_json_f32, push_json_kv_str};
use super::{
    JsonValue, MAX_IMAGE_SIDE, SMART_PNG_VERSION, SmartPngAnnotationRecord, SmartPngError,
    SmartPngMetadata, SmartPngPastedLayerRecord, SmartPngVoiceMemoTrack,
    decode_color_image_from_png, encode_base64, encode_color_image_to_png,
    normalize_coords_px_1000, normalize_point_1000, parse_json_value, png_image_dimensions,
    preflight_nested_png, push_json_escaped_str, validate_image_dimensions,
};
use crate::canvas::{
    AnnotationItem, AnnotationKind, CanvasState, DEFAULT_REDACTION_BLOCK_SIZE,
    MAX_REDACTION_BLOCK_SIZE, MIN_REDACTION_BLOCK_SIZE, RedactionMode, StatusStampKind,
};

/// Converts a runtime `AnnotationItem` into a serializable `SmartPngAnnotationRecord`.
pub fn annotation_to_record(item: &AnnotationItem, image_size: Vec2) -> SmartPngAnnotationRecord {
    let (
        kind_str,
        sequence_number,
        coords_px,
        leader_target_px,
        redaction_mode,
        redaction_block_size,
        stamp_kind,
    ) = match &item.kind {
        AnnotationKind::Rectangle { rect } => (
            "rectangle".to_owned(),
            item.badge_number,
            [rect.min.x, rect.min.y, rect.max.x, rect.max.y],
            None,
            None,
            None,
            None,
        ),
        AnnotationKind::Ellipse { rect } => (
            "ellipse".to_owned(),
            item.badge_number,
            [rect.min.x, rect.min.y, rect.max.x, rect.max.y],
            None,
            None,
            None,
            None,
        ),
        AnnotationKind::Line { start, end } => (
            "line".to_owned(),
            item.badge_number,
            [start.x, start.y, end.x, end.y],
            None,
            None,
            None,
            None,
        ),
        AnnotationKind::Arrow { start, end } => (
            "arrow".to_owned(),
            item.badge_number,
            [start.x, start.y, end.x, end.y],
            None,
            None,
            None,
            None,
        ),
        AnnotationKind::PointOfInterest { position, poi_number } => (
            "point_of_interest".to_owned(),
            *poi_number,
            [position.x, position.y, position.x, position.y],
            None,
            None,
            None,
            None,
        ),
        AnnotationKind::StepSequence { position, step_number } => (
            "step_sequence".to_owned(),
            *step_number,
            [position.x, position.y, position.x, position.y],
            None,
            None,
            None,
            None,
        ),
        AnnotationKind::StatusStamp { position, stamp_kind, stamp_number } => (
            "status_stamp".to_owned(),
            *stamp_number,
            [position.x, position.y, position.x, position.y],
            None,
            None,
            None,
            Some(stamp_kind.as_str().to_owned()),
        ),
        AnnotationKind::TextCallout { rect, leader_target, callout_number } => (
            "text_callout".to_owned(),
            *callout_number,
            [rect.min.x, rect.min.y, rect.max.x, rect.max.y],
            leader_target.map(|p| [p.x, p.y]),
            None,
            None,
            None,
        ),
        AnnotationKind::Redaction { rect, mode, block_size, redact_number } => (
            "redaction".to_owned(),
            *redact_number,
            [rect.min.x, rect.min.y, rect.max.x, rect.max.y],
            None,
            Some(mode.as_str().to_owned()),
            Some((*block_size).clamp(MIN_REDACTION_BLOCK_SIZE, MAX_REDACTION_BLOCK_SIZE)),
            None,
        ),
    };
    let coords_norm_1000 = normalize_coords_px_1000(coords_px, image_size);
    let leader_target_norm_1000 =
        leader_target_px.map(|[lx, ly]| normalize_point_1000(Pos2::new(lx, ly), image_size));

    SmartPngAnnotationRecord {
        id: item.id,
        badge_number: item.badge_number,
        marker_tag: item.marker_tag(),
        sequence_number,
        kind: kind_str,
        coords_px,
        coords_norm_1000,
        leader_target_px,
        leader_target_norm_1000,
        redaction_mode,
        redaction_block_size,
        stamp_kind,
        stroke_width: item.stroke_width,
        scale: item.scale,
        color_rgba: item.color.to_srgba_unmultiplied(),
        comment: item.comment.clone(),
        group_id: item.group_id,
        has_comment_box: item.has_comment_box,
        linked_to_overview: item.linked_to_overview,
    }
}

/// Reconstructs a runtime `AnnotationItem` from a `SmartPngAnnotationRecord`.
pub fn record_to_annotation(record: &SmartPngAnnotationRecord) -> AnnotationItem {
    let p0 = Pos2::new(record.coords_px[0], record.coords_px[1]);
    let p1 = Pos2::new(record.coords_px[2], record.coords_px[3]);
    let seq = record.sequence_number.max(1);
    let kind = if record.kind.eq_ignore_ascii_case("ellipse") {
        AnnotationKind::Ellipse { rect: Rect::from_two_pos(p0, p1) }
    } else if record.kind.eq_ignore_ascii_case("line") {
        AnnotationKind::Line { start: p0, end: p1 }
    } else if record.kind.eq_ignore_ascii_case("arrow") {
        AnnotationKind::Arrow { start: p0, end: p1 }
    } else if record.kind.eq_ignore_ascii_case("point_of_interest") {
        AnnotationKind::PointOfInterest { position: p0, poi_number: seq }
    } else if record.kind.eq_ignore_ascii_case("step_sequence") {
        AnnotationKind::StepSequence { position: p0, step_number: seq }
    } else if record.kind.eq_ignore_ascii_case("status_stamp")
        || record.kind.eq_ignore_ascii_case("status_stamp_checkmark")
        || record.kind.eq_ignore_ascii_case("status_stamp_warning")
        || record.kind.eq_ignore_ascii_case("status_stamp_cross")
    {
        let sk = if record.kind.eq_ignore_ascii_case("status_stamp_warning") {
            StatusStampKind::Warning
        } else if record.kind.eq_ignore_ascii_case("status_stamp_cross") {
            StatusStampKind::Cross
        } else {
            record
                .stamp_kind
                .as_deref()
                .map(StatusStampKind::from_str_name)
                .unwrap_or(StatusStampKind::Checkmark)
        };
        AnnotationKind::StatusStamp { position: p0, stamp_kind: sk, stamp_number: seq }
    } else if record.kind.eq_ignore_ascii_case("text_callout") {
        let leader_target = record.leader_target_px.map(|[lx, ly]| Pos2::new(lx, ly));
        AnnotationKind::TextCallout {
            rect: Rect::from_two_pos(p0, p1),
            leader_target,
            callout_number: seq,
        }
    } else if record.kind.eq_ignore_ascii_case("redaction")
        || record.kind.eq_ignore_ascii_case("redaction_pixelate")
        || record.kind.eq_ignore_ascii_case("redaction_blackout")
    {
        let mode = if record.kind.eq_ignore_ascii_case("redaction_blackout") {
            RedactionMode::Blackout
        } else {
            record
                .redaction_mode
                .as_deref()
                .map(RedactionMode::from_str_name)
                .unwrap_or(RedactionMode::Pixelate)
        };
        let block_size = record
            .redaction_block_size
            .unwrap_or(DEFAULT_REDACTION_BLOCK_SIZE)
            .clamp(MIN_REDACTION_BLOCK_SIZE, MAX_REDACTION_BLOCK_SIZE);
        AnnotationKind::Redaction {
            rect: Rect::from_two_pos(p0, p1),
            mode,
            block_size,
            redact_number: seq,
        }
    } else {
        AnnotationKind::Rectangle { rect: Rect::from_two_pos(p0, p1) }
    };
    let [r, g, b, a] = record.color_rgba;
    let is_redaction = matches!(kind, AnnotationKind::Redaction { .. });
    let linked_to_overview = !is_redaction && record.linked_to_overview;
    let has_comment_box = !is_redaction && !linked_to_overview && record.has_comment_box;
    AnnotationItem {
        id: record.id,
        badge_number: record.badge_number,
        kind,
        stroke_width: record.stroke_width.max(0.5),
        scale: record.scale.max(0.1),
        color: Color32::from_rgba_unmultiplied(r, g, b, a),
        comment: record.comment.clone(),
        group_id: if linked_to_overview { None } else { record.group_id },
        has_comment_box,
        linked_to_overview,
    }
}

impl SmartPngMetadata {
    /// Captures the current `CanvasState` into a `SmartPngMetadata` record.
    pub fn from_canvas(
        canvas: &CanvasState,
        document_name: &str,
        include_clean_png: bool,
    ) -> Result<Self, SmartPngError> {
        let image_width = canvas.viewport.image_size.x.round().max(1.0) as u32;
        let image_height = canvas.viewport.image_size.y.round().max(1.0) as u32;
        let img_size = Vec2::new(image_width as f32, image_height as f32);

        let annotations =
            canvas.scene.annotations.iter().map(|a| annotation_to_record(a, img_size)).collect();

        let has_redactions = canvas
            .scene
            .annotations
            .iter()
            .any(|item| matches!(item.kind, AnnotationKind::Redaction { .. }));
        let baked_recovery = has_redactions.then(|| canvas.bake_redacted_image());
        let clean_png_b64 = if include_clean_png || comments::preserves_layer_identity(canvas) {
            let safe_image = Self::recovery_base(canvas, baked_recovery.as_ref());
            let clean_bytes = encode_color_image_to_png(&safe_image)?;
            Some(encode_base64(&clean_bytes))
        } else {
            None
        };

        let mut voice_memos = Vec::with_capacity(canvas.voice_memos.len());
        for clip in &canvas.voice_memos {
            let track = clip
                .to_mp3_smart_png_track()
                .map_err(|e| SmartPngError::InvalidJson(e.to_string()))?;
            voice_memos.push(track);
        }

        let mut pasted_layers = Vec::with_capacity(canvas.raster.pasted_layers.len());
        for layer in &canvas.raster.pasted_layers {
            let Some((source, rect)) =
                comments::comment_layer_source(canvas, layer, baked_recovery.as_ref())
            else {
                continue;
            };
            let layer_png = encode_color_image_to_png(&source)?;
            pasted_layers.push(SmartPngPastedLayerRecord {
                id: layer.id,
                // Recovery bitmap and placement are prepared together. Original source layers
                // retain fractional transforms; sanitized raster samples use integer bounds.
                rect_px: [rect.min.x, rect.min.y, rect.max.x, rect.max.y],
                image_png_b64: encode_base64(&layer_png),
            });
        }

        let metadata = Self {
            flattened_image_targets: canvas.scene.flattened_image_targets().to_vec(),
            version: SMART_PNG_VERSION.to_owned(),
            document_name: document_name.to_owned(),
            image_width,
            image_height,
            zoom: canvas.viewport.zoom,
            pan_offset: [canvas.viewport.pan_offset.x, canvas.viewport.pan_offset.y],
            annotations,
            attached_comments: canvas.live_attached_comments(),
            overview_notes: canvas.overview_notes.clone(),
            clean_png_b64,
            voice_memos,
            pasted_layers,
        };
        metadata.validate_recovery_budget([image_width as usize, image_height as usize])?;
        Ok(metadata)
    }

    /// Applies this `SmartPngMetadata` onto `canvas`, restoring clean source pixels (when embedded),
    /// vector annotations, movable pasted image layers, contiguous badge numbering, and clean undo/redo history state.
    pub fn apply_to_canvas(&self, canvas: &mut CanvasState) -> Result<(), SmartPngError> {
        // All validation and fallible decoding happens before the first canvas mutation.
        self.validate_geometry()?;
        self.validate_attached_comments()?;
        let mut total_pixels = validate_image_dimensions(
            canvas.raster.image_data.size[0],
            canvas.raster.image_data.size[1],
        )?;
        let clean_bytes = self
            .clean_png_b64
            .as_deref()
            .map(|b64| preflight_nested_png(b64, &mut total_pixels))
            .transpose()?;
        let source_size = if let Some(bytes) = &clean_bytes {
            png_image_dimensions(bytes)?
        } else {
            canvas.raster.image_data.size
        };
        // The raster authority permits a preview raster with a larger logical source_size.
        // It takes the maximum on each axis, so validate that eventual resampling plane too.
        validate_image_dimensions(
            source_size[0].max(self.image_width as usize),
            source_size[1].max(self.image_height as usize),
        )?;
        let mut layer_bytes = Vec::with_capacity(self.pasted_layers.len());
        for rec in &self.pasted_layers {
            layer_bytes.push(preflight_nested_png(&rec.image_png_b64, &mut total_pixels)?);
        }
        let clean_image = clean_bytes.as_deref().map(decode_color_image_from_png).transpose()?;
        let mut restored_pasted_layers = Vec::with_capacity(self.pasted_layers.len());
        for (rec, bytes) in self.pasted_layers.iter().zip(&layer_bytes) {
            let img = decode_color_image_from_png(bytes)?;
            let rect = Rect::from_min_max(
                Pos2::new(rec.rect_px[0], rec.rect_px[1]),
                Pos2::new(rec.rect_px[2], rec.rect_px[3]),
            );
            restored_pasted_layers.push(crate::history::PastedImageLayer::new(rec.id, rect, img));
        }
        let mut restored_memos = Vec::with_capacity(self.voice_memos.len());
        for (idx, track) in self.voice_memos.iter().enumerate() {
            let fallback_id = (idx as u64).saturating_add(1);
            let memo_id =
                crate::audio::parse_memo_id_from_track_id(&track.track_id).unwrap_or(fallback_id);
            let clip = crate::audio::VoiceMemoClip::from_smart_png_track(memo_id, track)
                .map_err(|e| SmartPngError::InvalidJson(e.to_string()))?;
            restored_memos.push(clip);
        }
        if let Some(clean_image) = clean_image {
            canvas.raster.image_data = clean_image;
            canvas.raster.texture_handle = None;
        }
        canvas.viewport.image_size =
            Vec2::new(self.image_width.max(1) as f32, self.image_height.max(1) as f32);
        canvas.raster.base_image_data = canvas.raster.image_data.clone();
        canvas.raster.base_image_data.source_size = canvas.viewport.image_size;
        canvas.raster.base_image_offset = Pos2::ZERO;
        if !self.document_name.trim().is_empty() {
            canvas.document_name = self.document_name.clone();
        }
        canvas.is_blank_sketchpad =
            canvas.document_name == crate::canvas::DEFAULT_SKETCHPAD_DOCUMENT_NAME;
        canvas.overview_notes = self.overview_notes.clone();

        canvas.viewport.zoom = crate::canvas::CanvasViewport::clamp_zoom(self.zoom);
        canvas.viewport.pan_offset = Vec2::new(self.pan_offset[0], self.pan_offset[1]);
        canvas.scene.annotations = self.annotations.iter().map(record_to_annotation).collect();
        canvas.scene.reindex_badges();

        canvas.raster.pasted_layers = restored_pasted_layers;
        canvas.scene.flattened_image_targets = self.flattened_image_targets.clone();
        if !canvas.restore_attached_comments(self.attached_comments.clone()) {
            return Err(SmartPngError::InvalidJson("Invalid restored comments".to_owned()));
        }
        canvas.raster.selected_pasted_layer_id = None;
        canvas.sync_auto_canvas_bounds();

        let max_ann_id = canvas.scene.annotations.iter().map(|a| a.id).max().unwrap_or(0);
        let max_layer_id = canvas.raster.pasted_layers.iter().map(|l| l.id).max().unwrap_or(0);
        canvas.scene.next_annotation_id = max_ann_id
            .max(max_layer_id)
            .max(self.flattened_image_targets.iter().map(|target| target.id).max().unwrap_or(0))
            .max(self.attached_comments.iter().map(|note| note.id).max().unwrap_or(0))
            .saturating_add(1);

        let max_memo_id = restored_memos.iter().map(|m| m.id).max().unwrap_or(0);
        canvas.voice_memos = restored_memos;
        canvas.next_voice_memo_id = max_memo_id.saturating_add(1);

        canvas.scene.selected_id = None;
        canvas.scene.selected_ids.clear();
        canvas.scene.hovered_id = None;
        canvas.drag_mode = None;
        canvas.history.clear();
        canvas.is_dirty = false;
        Ok(())
    }

    pub(super) fn validate_geometry(&self) -> Result<(), SmartPngError> {
        validate_image_dimensions(self.image_width as usize, self.image_height as usize)?;
        let bounded = |value: f32| value.is_finite() && value.abs() <= MAX_IMAGE_SIDE as f32;
        if !self.zoom.is_finite()
            || self.zoom <= 0.0
            || !self.pan_offset.iter().all(|v| bounded(*v))
        {
            return Err(SmartPngError::InvalidJson("Invalid viewport geometry".to_owned()));
        }
        for ann in &self.annotations {
            if !ann.coords_px.iter().all(|v| bounded(*v))
                || ann.leader_target_px.is_some_and(|p| !p.iter().all(|v| bounded(*v)))
                || !bounded(ann.stroke_width)
                || ann.stroke_width <= 0.0
                || !bounded(ann.scale)
                || ann.scale <= 0.0
            {
                return Err(SmartPngError::InvalidJson("Invalid annotation geometry".to_owned()));
            }
        }
        for layer in &self.pasted_layers {
            let [x0, y0, x1, y1] = layer.rect_px;
            if !layer.rect_px.iter().all(|v| bounded(*v))
                || x0 < 0.0
                || y0 < 0.0
                || x1 <= x0
                || y1 <= y0
                || x1 > self.image_width as f32
                || y1 > self.image_height as f32
            {
                return Err(SmartPngError::InvalidJson(
                    "Invalid or off-canvas pasted layer rectangle".to_owned(),
                ));
            }
        }
        Ok(())
    }

    /// Serializes `self` into a deterministic RFC 8259 UTF-8 JSON string.
    pub fn to_json_string(&self) -> String {
        let mut out = String::with_capacity(512);
        out.push('{');
        push_json_kv_str(&mut out, "version", &self.version, true);
        push_json_kv_str(&mut out, "document_name", &self.document_name, false);
        out.push_str(&format!(",\"image_width\":{}", self.image_width));
        out.push_str(&format!(",\"image_height\":{}", self.image_height));
        out.push_str(&format!(",\"zoom\":{}", format_json_f32(self.zoom)));
        out.push_str(&format!(
            ",\"pan_offset\":[{},{}]",
            format_json_f32(self.pan_offset[0]),
            format_json_f32(self.pan_offset[1])
        ));

        out.push_str(",\"annotations\":[");
        for (idx, ann) in self.annotations.iter().enumerate() {
            if idx > 0 {
                out.push(',');
            }
            out.push('{');
            out.push_str(&format!("\"id\":{}", ann.id));
            out.push_str(&format!(",\"badge_number\":{}", ann.badge_number));
            push_json_kv_str(&mut out, "marker_tag", &ann.marker_tag, false);
            out.push_str(&format!(",\"sequence_number\":{}", ann.sequence_number));
            push_json_kv_str(&mut out, "kind", &ann.kind, false);
            out.push_str(&format!(
                ",\"coords_px\":[{},{},{},{}]",
                format_json_f32(ann.coords_px[0]),
                format_json_f32(ann.coords_px[1]),
                format_json_f32(ann.coords_px[2]),
                format_json_f32(ann.coords_px[3])
            ));
            out.push_str(&format!(
                ",\"coords_norm_1000\":[{},{},{},{}]",
                ann.coords_norm_1000[0],
                ann.coords_norm_1000[1],
                ann.coords_norm_1000[2],
                ann.coords_norm_1000[3]
            ));
            out.push_str(",\"leader_target_px\":");
            if let Some([lx, ly]) = ann.leader_target_px {
                out.push_str(&format!("[{},{}]", format_json_f32(lx), format_json_f32(ly)));
            } else {
                out.push_str("null");
            }
            out.push_str(",\"leader_target_norm_1000\":");
            if let Some([lnx, lny]) = ann.leader_target_norm_1000 {
                out.push_str(&format!("[{},{}]", lnx, lny));
            } else {
                out.push_str("null");
            }
            out.push_str(",\"redaction_mode\":");
            if let Some(rm) = &ann.redaction_mode {
                push_json_escaped_str(&mut out, rm);
            } else {
                out.push_str("null");
            }
            out.push_str(",\"redaction_block_size\":");
            if let Some(bs) = ann.redaction_block_size {
                out.push_str(&format!("{bs}"));
            } else {
                out.push_str("null");
            }
            out.push_str(",\"stamp_kind\":");
            if let Some(sk) = &ann.stamp_kind {
                push_json_escaped_str(&mut out, sk);
            } else {
                out.push_str("null");
            }
            out.push_str(&format!(",\"stroke_width\":{}", format_json_f32(ann.stroke_width)));
            out.push_str(&format!(",\"scale\":{}", format_json_f32(ann.scale)));
            out.push_str(&format!(
                ",\"color_rgba\":[{},{},{},{}]",
                ann.color_rgba[0], ann.color_rgba[1], ann.color_rgba[2], ann.color_rgba[3]
            ));
            push_json_kv_str(&mut out, "comment", &ann.comment, false);
            out.push_str(",\"group_id\":");
            if let Some(gid) = ann.group_id {
                out.push_str(&format!("{gid}"));
            } else {
                out.push_str("null");
            }
            out.push_str(&format!(
                ",\"has_comment_box\":{}",
                if ann.has_comment_box { "true" } else { "false" }
            ));
            if ann.linked_to_overview {
                out.push_str(",\"linked_to_overview\":true");
            }
            out.push('}');
        }
        out.push(']');

        push_json_kv_str(&mut out, "overview_notes", &self.overview_notes, false);

        out.push_str(",\"clean_png_b64\":");
        if let Some(b64) = &self.clean_png_b64 {
            push_json_escaped_str(&mut out, b64);
        } else {
            out.push_str("null");
        }

        out.push_str(",\"voice_memos\":[");
        for (idx, memo) in self.voice_memos.iter().enumerate() {
            if idx > 0 {
                out.push(',');
            }
            out.push('{');
            push_json_kv_str(&mut out, "track_id", &memo.track_id, true);
            push_json_kv_str(&mut out, "format", &memo.format, false);
            out.push_str(&format!(",\"sample_rate\":{}", memo.sample_rate));
            out.push_str(&format!(",\"channels\":{}", memo.channels));
            out.push_str(&format!(",\"duration_ms\":{}", memo.duration_ms));
            push_json_kv_str(&mut out, "data_b64", &memo.data_b64, false);
            out.push('}');
        }
        out.push(']');

        out.push_str(",\"pasted_layers\":[");
        for (idx, layer) in self.pasted_layers.iter().enumerate() {
            if idx > 0 {
                out.push(',');
            }
            out.push('{');
            out.push_str(&format!("\"id\":{}", layer.id));
            out.push_str(&format!(
                ",\"rect_px\":[{},{},{},{}]",
                format_json_f32(layer.rect_px[0]),
                format_json_f32(layer.rect_px[1]),
                format_json_f32(layer.rect_px[2]),
                format_json_f32(layer.rect_px[3])
            ));
            push_json_kv_str(&mut out, "image_png_b64", &layer.image_png_b64, false);
            out.push('}');
        }
        out.push(']');

        self.write_attached_comments(&mut out);
        self.write_flattened_image_targets(&mut out);
        out.push('}');
        out
    }

    /// Parses a `SmartPngMetadata` instance from an RFC 8259 UTF-8 JSON string.
    pub fn from_json_str(json: &str) -> Result<Self, SmartPngError> {
        let root = parse_json_value(json)?;
        let obj = root.as_object().ok_or_else(|| {
            SmartPngError::InvalidJson("Root JSON value must be an object".to_owned())
        })?;

        let version =
            obj.get("version").and_then(JsonValue::as_str).unwrap_or(SMART_PNG_VERSION).to_owned();
        let document_name = obj
            .get("document_name")
            .and_then(JsonValue::as_str)
            .unwrap_or("Untitled Capture.png")
            .to_owned();
        let read_dimension = |key| match obj.get(key) {
            Some(JsonValue::Number(value))
                if value.is_finite()
                    && value.fract() == 0.0
                    && *value >= 1.0
                    && *value <= MAX_IMAGE_SIDE as f64 =>
            {
                Ok(*value as u32)
            }
            _ => Err(SmartPngError::InvalidJson(format!("Missing or invalid {key}"))),
        };
        let image_width = read_dimension("image_width")?;
        let image_height = read_dimension("image_height")?;
        validate_image_dimensions(image_width as usize, image_height as usize)?;
        let zoom = obj.get("zoom").and_then(JsonValue::as_f32).unwrap_or(1.0);

        let pan_offset = if let Some(pan_arr) = obj.get("pan_offset").and_then(JsonValue::as_array)
        {
            if pan_arr.len() == 2 {
                [pan_arr[0].as_f32().unwrap_or(0.0), pan_arr[1].as_f32().unwrap_or(0.0)]
            } else {
                [0.0, 0.0]
            }
        } else {
            [0.0, 0.0]
        };

        let mut annotations = Vec::new();
        if let Some(ann_arr) = obj.get("annotations").and_then(JsonValue::as_array) {
            for item_val in ann_arr {
                let item_obj = item_val.as_object().ok_or_else(|| {
                    SmartPngError::InvalidJson("Annotation entry must be an object".to_owned())
                })?;
                let id = item_obj.get("id").and_then(JsonValue::as_u64).ok_or_else(|| {
                    SmartPngError::InvalidJson("Missing annotation id".to_owned())
                })?;
                let badge_number =
                    item_obj.get("badge_number").and_then(JsonValue::as_u64).unwrap_or(1) as u32;
                let sequence_number = item_obj
                    .get("sequence_number")
                    .and_then(JsonValue::as_u64)
                    .unwrap_or(badge_number as u64) as u32;
                let kind = item_obj
                    .get("kind")
                    .and_then(JsonValue::as_str)
                    .unwrap_or("rectangle")
                    .to_owned();
                let default_marker_tag = if kind.eq_ignore_ascii_case("point_of_interest") {
                    format!("[P{sequence_number}]")
                } else if kind.eq_ignore_ascii_case("step_sequence") {
                    format!("[S{sequence_number}]")
                } else if kind.eq_ignore_ascii_case("status_stamp")
                    || kind.eq_ignore_ascii_case("status_stamp_checkmark")
                    || kind.eq_ignore_ascii_case("status_stamp_warning")
                    || kind.eq_ignore_ascii_case("status_stamp_cross")
                {
                    format!("[B{sequence_number}]")
                } else if kind.eq_ignore_ascii_case("text_callout") {
                    format!("[T{sequence_number}]")
                } else if kind.eq_ignore_ascii_case("redaction")
                    || kind.eq_ignore_ascii_case("redaction_pixelate")
                    || kind.eq_ignore_ascii_case("redaction_blackout")
                {
                    format!("[R{sequence_number}]")
                } else {
                    format!("[#{badge_number}]")
                };
                let marker_tag = item_obj
                    .get("marker_tag")
                    .and_then(JsonValue::as_str)
                    .map(str::to_owned)
                    .unwrap_or(default_marker_tag);

                let coords_px_arr =
                    item_obj.get("coords_px").and_then(JsonValue::as_array).ok_or_else(|| {
                        SmartPngError::InvalidJson("Missing annotation coords_px".to_owned())
                    })?;
                if coords_px_arr.len() != 4 {
                    return Err(SmartPngError::InvalidJson(
                        "Annotation coords_px must have 4 elements".to_owned(),
                    ));
                }
                let coords_px = [
                    coords_px_arr[0].as_f32().unwrap_or(0.0),
                    coords_px_arr[1].as_f32().unwrap_or(0.0),
                    coords_px_arr[2].as_f32().unwrap_or(0.0),
                    coords_px_arr[3].as_f32().unwrap_or(0.0),
                ];

                let coords_norm_1000 = if let Some(norm_arr) =
                    item_obj.get("coords_norm_1000").and_then(JsonValue::as_array)
                {
                    if norm_arr.len() == 4 {
                        [
                            norm_arr[0].as_u64().unwrap_or(0) as u32,
                            norm_arr[1].as_u64().unwrap_or(0) as u32,
                            norm_arr[2].as_u64().unwrap_or(0) as u32,
                            norm_arr[3].as_u64().unwrap_or(0) as u32,
                        ]
                    } else {
                        [0, 0, 0, 0]
                    }
                } else {
                    normalize_coords_px_1000(
                        coords_px,
                        Vec2::new(image_width as f32, image_height as f32),
                    )
                };

                let leader_target_px = item_obj
                    .get("leader_target_px")
                    .and_then(JsonValue::as_array)
                    .and_then(|arr| {
                        if arr.len() == 2 {
                            Some([arr[0].as_f32().unwrap_or(0.0), arr[1].as_f32().unwrap_or(0.0)])
                        } else {
                            None
                        }
                    });

                let leader_target_norm_1000 = if let Some(ln_arr) =
                    item_obj.get("leader_target_norm_1000").and_then(JsonValue::as_array)
                {
                    if ln_arr.len() == 2 {
                        Some([
                            ln_arr[0].as_u64().unwrap_or(0) as u32,
                            ln_arr[1].as_u64().unwrap_or(0) as u32,
                        ])
                    } else {
                        None
                    }
                } else {
                    leader_target_px.map(|[lx, ly]| {
                        normalize_point_1000(
                            Pos2::new(lx, ly),
                            Vec2::new(image_width as f32, image_height as f32),
                        )
                    })
                };

                let stroke_width =
                    item_obj.get("stroke_width").and_then(JsonValue::as_f32).unwrap_or(3.0);
                let scale = item_obj.get("scale").and_then(JsonValue::as_f32).unwrap_or(1.0);

                let color_rgba =
                    if let Some(c_arr) = item_obj.get("color_rgba").and_then(JsonValue::as_array) {
                        if c_arr.len() == 4 {
                            [
                                c_arr[0].as_u64().unwrap_or(255) as u8,
                                c_arr[1].as_u64().unwrap_or(92) as u8,
                                c_arr[2].as_u64().unwrap_or(87) as u8,
                                c_arr[3].as_u64().unwrap_or(255) as u8,
                            ]
                        } else {
                            [255, 92, 87, 255]
                        }
                    } else {
                        [255, 92, 87, 255]
                    };

                let comment =
                    item_obj.get("comment").and_then(JsonValue::as_str).unwrap_or("").to_owned();

                let redaction_mode =
                    item_obj.get("redaction_mode").and_then(JsonValue::as_str).map(str::to_owned);
                let redaction_block_size = item_obj
                    .get("redaction_block_size")
                    .and_then(JsonValue::as_u64)
                    .map(|v| (v as u32).clamp(MIN_REDACTION_BLOCK_SIZE, MAX_REDACTION_BLOCK_SIZE));
                let stamp_kind =
                    item_obj.get("stamp_kind").and_then(JsonValue::as_str).map(str::to_owned);
                let group_id = item_obj.get("group_id").and_then(JsonValue::as_u64);
                let is_redaction_kind = kind.eq_ignore_ascii_case("redaction")
                    || kind.eq_ignore_ascii_case("redaction_pixelate")
                    || kind.eq_ignore_ascii_case("redaction_blackout");
                let has_comment_box = if is_redaction_kind {
                    false
                } else if let Some(explicit) =
                    item_obj.get("has_comment_box").and_then(JsonValue::as_bool)
                {
                    explicit
                } else if kind.eq_ignore_ascii_case("rectangle")
                    || kind.eq_ignore_ascii_case("ellipse")
                {
                    true
                } else if kind.eq_ignore_ascii_case("text_callout") {
                    group_id.is_some()
                } else {
                    !comment.trim().is_empty() || group_id.is_some()
                };

                annotations.push(SmartPngAnnotationRecord {
                    id,
                    badge_number,
                    marker_tag,
                    sequence_number,
                    kind,
                    coords_px,
                    coords_norm_1000,
                    leader_target_px,
                    leader_target_norm_1000,
                    redaction_mode,
                    redaction_block_size,
                    stamp_kind,
                    stroke_width,
                    scale,
                    color_rgba,
                    comment,
                    group_id,
                    has_comment_box,
                    linked_to_overview: !is_redaction_kind
                        && item_obj.get("linked_to_overview").and_then(JsonValue::as_bool)
                            == Some(true),
                });
            }
        }

        let overview_notes =
            obj.get("overview_notes").and_then(JsonValue::as_str).unwrap_or("").to_owned();

        let clean_png_b64 = match obj.get("clean_png_b64") {
            Some(JsonValue::String(s)) => Some(s.clone()),
            _ => None,
        };

        let mut voice_memos = Vec::new();
        if let Some(memo_arr) = obj.get("voice_memos").and_then(JsonValue::as_array) {
            for m_val in memo_arr {
                let m_obj = m_val.as_object().ok_or_else(|| {
                    SmartPngError::InvalidJson("Voice memo entry must be an object".to_owned())
                })?;
                voice_memos.push(SmartPngVoiceMemoTrack {
                    track_id: m_obj
                        .get("track_id")
                        .and_then(JsonValue::as_str)
                        .unwrap_or("")
                        .to_owned(),
                    format: m_obj
                        .get("format")
                        .and_then(JsonValue::as_str)
                        .unwrap_or("wav")
                        .to_owned(),
                    sample_rate: m_obj
                        .get("sample_rate")
                        .and_then(JsonValue::as_u64)
                        .unwrap_or(16000) as u32,
                    channels: m_obj.get("channels").and_then(JsonValue::as_u64).unwrap_or(1) as u16,
                    duration_ms: m_obj.get("duration_ms").and_then(JsonValue::as_u64).unwrap_or(0),
                    data_b64: m_obj
                        .get("data_b64")
                        .and_then(JsonValue::as_str)
                        .unwrap_or("")
                        .to_owned(),
                });
            }
        }

        let mut pasted_layers = Vec::new();
        if let Some(layer_arr) = obj.get("pasted_layers").and_then(JsonValue::as_array) {
            for l_val in layer_arr {
                let l_obj = l_val.as_object().ok_or_else(|| {
                    SmartPngError::InvalidJson("Pasted layer entry must be an object".to_owned())
                })?;
                let id = l_obj.get("id").and_then(JsonValue::as_u64).ok_or_else(|| {
                    SmartPngError::InvalidJson("Missing pasted layer id".to_owned())
                })?;
                let rect_arr =
                    l_obj.get("rect_px").and_then(JsonValue::as_array).ok_or_else(|| {
                        SmartPngError::InvalidJson("Missing pasted layer rect_px".to_owned())
                    })?;
                if rect_arr.len() != 4 {
                    return Err(SmartPngError::InvalidJson(
                        "Pasted layer rect_px must have 4 elements".to_owned(),
                    ));
                }
                let rect_px = [
                    rect_arr[0].as_f32().unwrap_or(0.0),
                    rect_arr[1].as_f32().unwrap_or(0.0),
                    rect_arr[2].as_f32().unwrap_or(0.0),
                    rect_arr[3].as_f32().unwrap_or(0.0),
                ];
                let image_png_b64 =
                    l_obj.get("image_png_b64").and_then(JsonValue::as_str).unwrap_or("").to_owned();
                pasted_layers.push(SmartPngPastedLayerRecord { id, rect_px, image_png_b64 });
            }
        }

        Ok(Self {
            flattened_image_targets: Self::parse_flattened_image_targets(obj)?,
            version,
            document_name,
            image_width,
            image_height,
            zoom,
            pan_offset,
            annotations,
            attached_comments: Self::parse_attached_comments(obj)?,
            overview_notes,
            clean_png_b64,
            voice_memos,
            pasted_layers,
        })
    }
}

/// Serializes a slice of `SmartPngVoiceMemoTrack` records into a deterministic RFC 8259 UTF-8 JSON array string.
pub fn serialize_voice_memos_json(tracks: &[SmartPngVoiceMemoTrack]) -> String {
    let mut out = String::with_capacity(tracks.len().saturating_mul(256).max(32));
    out.push('[');
    for (idx, memo) in tracks.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push('{');
        push_json_kv_str(&mut out, "track_id", &memo.track_id, true);
        push_json_kv_str(&mut out, "format", &memo.format, false);
        out.push_str(&format!(",\"sample_rate\":{}", memo.sample_rate));
        out.push_str(&format!(",\"channels\":{}", memo.channels));
        out.push_str(&format!(",\"duration_ms\":{}", memo.duration_ms));
        push_json_kv_str(&mut out, "data_b64", &memo.data_b64, false);
        out.push('}');
    }
    out.push(']');
    out
}

/// Parses a `Vec<SmartPngVoiceMemoTrack>` from a JSON array string (`SmartCapture:Audio` / `SmartCapture:AudioZ`).
pub fn parse_voice_memos_json(json: &str) -> Result<Vec<SmartPngVoiceMemoTrack>, SmartPngError> {
    let root = parse_json_value(json)?;
    let arr = root.as_array().ok_or_else(|| {
        SmartPngError::InvalidJson("Voice memo JSON payload must be a JSON array".to_owned())
    })?;
    let mut voice_memos = Vec::with_capacity(arr.len());
    for m_val in arr {
        let m_obj = m_val.as_object().ok_or_else(|| {
            SmartPngError::InvalidJson("Voice memo entry must be an object".to_owned())
        })?;
        voice_memos.push(SmartPngVoiceMemoTrack {
            track_id: m_obj.get("track_id").and_then(JsonValue::as_str).unwrap_or("").to_owned(),
            format: m_obj
                .get("format")
                .and_then(JsonValue::as_str)
                .unwrap_or(crate::audio::DEFAULT_MP3_MIME_FORMAT)
                .to_owned(),
            sample_rate: m_obj.get("sample_rate").and_then(JsonValue::as_u64).unwrap_or(16000)
                as u32,
            channels: m_obj.get("channels").and_then(JsonValue::as_u64).unwrap_or(1) as u16,
            duration_ms: m_obj.get("duration_ms").and_then(JsonValue::as_u64).unwrap_or(0),
            data_b64: m_obj.get("data_b64").and_then(JsonValue::as_str).unwrap_or("").to_owned(),
        });
    }
    Ok(voice_memos)
}
