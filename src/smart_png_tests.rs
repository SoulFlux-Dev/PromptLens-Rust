use super::*;
use egui::vec2;

fn header_only_png(width: u32, height: u32) -> Vec<u8> {
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    encode_png_chunks(&[PngChunk::new(*b"IHDR", ihdr), PngChunk::new(*b"IEND", vec![])])
}

#[test]
fn hostile_json_depth_nodes_and_input_bytes_are_bounded() {
    let accepted = format!("{}0{}", "[".repeat(MAX_JSON_DEPTH - 1), "]".repeat(MAX_JSON_DEPTH - 1));
    assert!(parse_json_value(&accepted).is_ok());
    let deep = format!("{}0{}", "[".repeat(10_000), "]".repeat(10_000));
    assert!(matches!(parse_json_value(&deep), Err(SmartPngError::ImportLimitExceeded(_))));
    let wide = format!("[{}null]", "null,".repeat(MAX_JSON_NODES));
    assert!(matches!(parse_json_value(&wide), Err(SmartPngError::ImportLimitExceeded(_))));
    assert!(matches!(
        parse_json_value(&" ".repeat(MAX_STATE_DECOMPRESSED_BYTES + 1)),
        Err(SmartPngError::ImportLimitExceeded(_))
    ));
    let text = "abc\u{1f50e}\u{00e9}".repeat(50_000);
    assert_eq!(parse_json_value(&format!("\"{text}\"")).unwrap(), JsonValue::String(text));
}

#[test]
fn hostile_png_dimensions_and_chunk_counts_are_rejected_before_decode() {
    for (w, h) in [(u32::MAX, 1), (MAX_IMAGE_SIDE as u32 + 1, 1), (8192, 8192), (0, 1)] {
        assert!(matches!(
            decode_color_image_from_png(&header_only_png(w, h)),
            Err(SmartPngError::ImportLimitExceeded(_))
        ));
    }
    let mut bytes = PNG_SIGNATURE.to_vec();
    let chunk = encode_png_chunks(&[PngChunk::new(*b"tEXt", vec![])]);
    for _ in 0..MAX_PNG_CHUNKS {
        bytes.extend_from_slice(&chunk[8..]);
    }
    bytes.extend_from_slice(&encode_png_chunks(&[PngChunk::new(*b"IEND", vec![])])[8..]);
    assert!(matches!(
        iter_png_chunks_crc_verified(&bytes),
        Err(SmartPngError::ImportLimitExceeded(_))
    ));
    assert!(validate_png_input_size(MAX_PNG_INPUT_BYTES).is_ok());
    assert!(validate_png_input_size(MAX_PNG_INPUT_BYTES + 1).is_err());
    assert_eq!(validate_image_dimensions(1024, 32768).unwrap(), MAX_IMAGE_PIXELS);
}

#[test]
fn png_sixteen_bit_samples_are_normalized_to_rgba8() {
    for (color, raw, expected) in [
        (
            png::ColorType::Rgba,
            vec![0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc, 0xff, 0xff],
            Color32::from_rgb(0x12, 0x56, 0x9a),
        ),
        (png::ColorType::Grayscale, vec![0x56, 0x78], Color32::from_gray(0x56)),
    ] {
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut bytes, 1, 1);
            encoder.set_color(color);
            encoder.set_depth(png::BitDepth::Sixteen);
            encoder.write_header().unwrap().write_image_data(&raw).unwrap();
        }
        let image = decode_color_image_from_png(&bytes).unwrap();
        assert_eq!(image.size, [1, 1]);
        assert_eq!(image.pixels, vec![expected]);
    }
}

#[test]
fn metadata_rejects_invalid_geometry_and_aggregate_nested_rasters_atomically() {
    let mut canvas = CanvasState::new(vec2(16.0, 16.0));
    canvas.add_rectangle(Pos2::new(1.0, 1.0), Pos2::new(4.0, 4.0));
    let original = SmartPngMetadata::from_canvas(&canvas, &canvas.document_name, true).unwrap();
    let original_pixels = canvas.raster.image_data.clone();
    for rect in [
        [0.0, 0.0, 1e30, 1e30],
        [-10.0, 0.0, 5.0, 5.0],
        [0.0, 0.0, 17.0, 5.0],
        [5.0, 5.0, 4.0, 4.0],
        [0.0, 0.0, f32::NAN, 2.0],
    ] {
        let mut invalid = original.clone();
        invalid.pasted_layers.push(SmartPngPastedLayerRecord {
            id: 50,
            rect_px: rect,
            image_png_b64: String::new(),
        });
        assert!(invalid.apply_to_canvas(&mut canvas).is_err());
        assert_eq!(canvas.raster.image_data, original_pixels);
        assert_eq!(
            SmartPngMetadata::from_canvas(&canvas, &canvas.document_name, true).unwrap(),
            original
        );
    }
    let mut invalid = original.clone();
    invalid.image_width = u32::MAX;
    assert!(invalid.apply_to_canvas(&mut canvas).is_err());
    invalid = original.clone();
    invalid.annotations[0].coords_px[0] = f32::INFINITY;
    assert!(invalid.apply_to_canvas(&mut canvas).is_err());
    invalid = original.clone();
    let huge_header = encode_base64(&header_only_png(32768, 1024));
    // Use distinct nonzero IDs so identity validation reaches the raster budget.
    invalid.pasted_layers = (50..52)
        .map(|id| SmartPngPastedLayerRecord {
            id,
            rect_px: [0.0, 0.0, 1.0, 1.0],
            image_png_b64: huge_header.clone(),
        })
        .collect();
    // Both headers are individually valid. Reject their sum before trying either image stream.
    let err = invalid.apply_to_canvas(&mut canvas).unwrap_err();
    assert_eq!(
        err,
        SmartPngError::ImportLimitExceeded("Aggregate decoded raster pixels".to_owned())
    );
    assert_eq!(canvas.raster.image_data, original_pixels);
    assert_eq!(
        SmartPngMetadata::from_canvas(&canvas, &canvas.document_name, true).unwrap(),
        original
    );
    assert!(
        SmartPngMetadata::from_json_str("{\"image_width\":4294967297,\"image_height\":1}").is_err()
    );
}

#[test]
fn metadata_decode_failures_leave_canvas_unchanged() {
    let mut canvas = CanvasState::new(vec2(16.0, 16.0));
    canvas.add_rectangle(Pos2::new(1.0, 1.0), Pos2::new(4.0, 4.0));
    canvas.is_dirty = true;
    let before = SmartPngMetadata::from_canvas(&canvas, &canvas.document_name, true).unwrap();
    let mut invalid = before.clone();
    invalid.document_name = "changed.png".to_owned();
    invalid.overview_notes = "must not apply".to_owned();
    invalid.clean_png_b64 = Some(encode_base64(
        &encode_color_image_to_png(&ColorImage::filled([16, 16], Color32::GREEN)).unwrap(),
    ));
    invalid.voice_memos.push(SmartPngVoiceMemoTrack {
        track_id: "memo-1".to_owned(),
        format: "wav".to_owned(),
        sample_rate: 16000,
        channels: 1,
        duration_ms: 1,
        data_b64: "!!!!".to_owned(),
    });
    assert!(invalid.apply_to_canvas(&mut canvas).is_err());
    assert_eq!(
        SmartPngMetadata::from_canvas(&canvas, &canvas.document_name, true).unwrap(),
        before
    );
    assert!(canvas.is_dirty);
    assert!(canvas.undo());
}

#[test]
fn metadata_preserves_bounded_preview_scaling_and_rejects_cross_axis_expansion() {
    let mut source = CanvasState::new(vec2(320.0, 240.0));
    source.raster.image_data = ColorImage::filled([2, 3], Color32::GREEN);
    for include_clean in [true, false] {
        let metadata =
            SmartPngMetadata::from_canvas(&source, "preview.png", include_clean).unwrap();
        let mut restored = CanvasState::new(vec2(320.0, 240.0));
        restored.raster.image_data = source.raster.image_data.clone();
        metadata.apply_to_canvas(&mut restored).unwrap();
        assert_eq!(restored.viewport.image_size, vec2(320.0, 240.0));
        assert_eq!(restored.raster.image_data.size, [2, 3]);
        assert_eq!(restored.raster.base_image_data.source_size, vec2(320.0, 240.0));
    }

    let mut target = CanvasState::new(vec2(1.0, 1.0));
    target.raster.image_data = ColorImage::filled([MAX_IMAGE_SIDE, 1], Color32::RED);
    let mut invalid = SmartPngMetadata::from_canvas(&target, "cross-axis.png", false).unwrap();
    invalid.image_width = 1;
    invalid.image_height = MAX_IMAGE_SIDE as u32;
    let before = target.raster.image_data.clone();
    assert!(matches!(
        invalid.apply_to_canvas(&mut target),
        Err(SmartPngError::ImportLimitExceeded(_))
    ));
    assert_eq!(target.raster.image_data, before);
}

#[test]
fn redacted_metadata_recovery_cannot_restore_hidden_base_or_layer_pixels() {
    let mut canvas = CanvasState::new_blank_sketchpad_with_size(16, 16, Color32::RED);
    canvas.add_pasted_image_layer(
        &ColorImage::filled([4, 4], Color32::GREEN),
        Some(Pos2::new(4.0, 4.0)),
    );
    canvas.add_redaction_with_mode(Pos2::ZERO, Pos2::new(16.0, 16.0), RedactionMode::Blackout, 8);
    let baked = canvas.bake_redacted_image();
    for include_clean in [true, false] {
        let metadata =
            SmartPngMetadata::from_canvas(&canvas, "redacted.png", include_clean).unwrap();
        assert!(metadata.pasted_layers.is_empty());
        let bytes = serialize_smart_png(&baked, &metadata, "", false).unwrap();
        let mut restored = CanvasState::new(vec2(1.0, 1.0));
        restored.import_smart_png(&bytes).unwrap();
        restored.scene.annotations.clear();
        assert!(restored.raster.pasted_layers.is_empty());
        assert_eq!(restored.bake_redacted_image(), baked);
    }
    assert_eq!(canvas.raster.pasted_layers.len(), 1);
    assert_eq!(canvas.raster.pasted_layers[0].image.pixels[0], Color32::GREEN);
}

#[test]
fn configured_save_names_cannot_escape_destination_directory() {
    for name in
        ["../outside.png", "..\\outside.png", "C:\\temp\\outside.png", "/tmp/outside.png", "..", ""]
    {
        let filename = configured_save_filename(name);
        assert_eq!(Path::new(&filename).components().count(), 1, "{filename}");
        assert!(!filename.contains(['/', '\\', ':']));
        assert!(filename.ends_with(".png"));
    }
}

#[test]
fn oversized_disk_import_is_rejected_without_changing_canvas() {
    let path = std::env::temp_dir().join(format!(
        "soulsnip_oversized_import_{}_{}.png",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos(),
    ));
    let file = std::fs::File::create(&path).unwrap();
    file.set_len(MAX_PNG_INPUT_BYTES as u64 + 1).unwrap();
    drop(file);
    let mut canvas = CanvasState::new(vec2(4.0, 4.0));
    let before = canvas.raster.image_data.clone();
    let result = import_smart_png_from_path(&mut canvas, &path);
    std::fs::remove_file(&path).unwrap();
    assert!(matches!(result, Err(SmartPngError::ImportLimitExceeded(_))));
    assert_eq!(canvas.raster.image_data, before);
}

#[test]
fn smart_png_roundtrip_itxt_precedence_and_ztxt_fallback() {
    let mut canvas = CanvasState::new(vec2(320.0, 200.0));
    let rect_id = canvas.add_rectangle(Pos2::new(40.0, 20.0), Pos2::new(160.0, 100.0));
    let arrow_id = canvas.add_arrow(Pos2::new(180.0, 50.0), Pos2::new(280.0, 150.0));
    canvas.update_annotation_comment(rect_id, "Primary button alignment check");
    canvas.update_annotation_comment(arrow_id, "Point to icon baseline");

    let mut metadata = SmartPngMetadata::from_canvas(&canvas, "sprint3_review.png", true).unwrap();
    metadata.overview_notes = "Sprint 3 Smart PNG round-trip verification".to_owned();
    metadata.voice_memos.push(SmartPngVoiceMemoTrack {
        track_id: "memo-1".to_owned(),
        format: "wav".to_owned(),
        sample_rate: 16000,
        channels: 1,
        duration_ms: 1250,
        data_b64: encode_base64(b"RIFF_MOCK_AUDIO"),
    });

    let manifest_md = build_smart_png_manifest(&canvas, "sprint3_review.png");
    let smart_png_bytes =
        serialize_smart_png(&canvas.raster.image_data, &metadata, &manifest_md, false).unwrap();

    // 1. Parse full document via primary iTXt path
    let doc = parse_smart_png(&smart_png_bytes).unwrap();
    assert_eq!(doc.version, "1.0");
    assert_eq!(doc.manifest_md.as_deref(), Some(manifest_md.as_str()));
    assert_eq!(doc.metadata.document_name, "sprint3_review.png");
    assert_eq!(doc.metadata.annotations.len(), 2);
    assert_eq!(doc.metadata.annotations[0].comment, "Primary button alignment check");
    assert_eq!(doc.metadata.annotations[0].coords_norm_1000, [125, 100, 500, 500]);
    assert_eq!(doc.metadata.voice_memos.len(), 1);
    assert_eq!(doc.image.size, canvas.raster.image_data.size);
    assert_eq!(doc.image.pixels, canvas.raster.image_data.pixels);

    // 2. Verify zTXt fallback path produces identical metadata
    let fallback_meta = extract_smart_png_metadata(&smart_png_bytes, true).unwrap();
    assert_eq!(fallback_meta, doc.metadata);

    // 3. Verify iTXt precedence over zTXt when both chunks are present
    let mut chunks = iter_png_chunks_crc_verified(&smart_png_bytes).unwrap();
    let mut modified_meta = metadata.clone();
    modified_meta.overview_notes = "From iTXt Primary".to_owned();
    let itxt_override =
        build_itxt_chunk(CHUNK_STATE_ITXT, &modified_meta.to_json_string(), true).unwrap();
    for c in &mut chunks {
        if &c.chunk_type == b"iTXt" && c.data.starts_with(CHUNK_STATE_ITXT.as_bytes()) {
            *c = itxt_override.clone();
        }
    }
    let dual_bytes = encode_png_chunks(&chunks);
    let primary_extracted = extract_smart_png_metadata(&dual_bytes, false).unwrap();
    let ztxt_extracted = extract_smart_png_metadata(&dual_bytes, true).unwrap();
    assert_eq!(primary_extracted.overview_notes, "From iTXt Primary");
    assert_eq!(ztxt_extracted.overview_notes, "Sprint 3 Smart PNG round-trip verification");
}

#[test]
fn sanitized_export_strips_all_smart_capture_recovery_chunks() {
    let mut canvas = CanvasState::new(vec2(240.0, 160.0));
    canvas.add_rectangle(Pos2::new(10.0, 10.0), Pos2::new(100.0, 80.0));
    let metadata = SmartPngMetadata::from_canvas(&canvas, "sanitized.png", true).unwrap();

    let sanitized_bytes =
        serialize_smart_png(&canvas.raster.image_data, &metadata, "# Secret Manifest", true)
            .unwrap();
    let err = extract_smart_png_metadata(&sanitized_bytes, false).unwrap_err();
    assert_eq!(err, SmartPngError::MissingStateChunk);

    let decoded_img = decode_color_image_from_png(&sanitized_bytes).unwrap();
    assert_eq!(decoded_img.size, canvas.raster.image_data.size);
}

#[test]
fn safe_decompress_zlib_rejects_oversized_truncated_and_trailing_garbage_streams() {
    let payload = b"SoulSnip Smart PNG Zlib Payload";
    let valid_z = compress_zlib(payload).unwrap();
    assert_eq!(safe_decompress_zlib(&valid_z, 1024).unwrap(), payload);

    // 1. Oversized output (> max_bytes)
    let err_oversized = safe_decompress_zlib(&valid_z, 8).unwrap_err();
    assert_eq!(err_oversized, SmartPngError::DecompressedLimitExceeded { max_bytes: 8 });

    // 2. Truncated stream (!StreamEnd)
    let truncated = &valid_z[..valid_z.len() - 2];
    assert!(matches!(
        safe_decompress_zlib(truncated, 1024),
        Err(SmartPngError::InvalidZlibStream(_))
    ));

    // 3. Trailing unconsumed garbage after valid zlib stream
    let mut with_garbage = valid_z.clone();
    with_garbage.extend_from_slice(b"TRAILING_GARBAGE");
    assert!(matches!(
        safe_decompress_zlib(&with_garbage, 1024),
        Err(SmartPngError::InvalidZlibStream(_))
    ));
}

#[test]
fn crc32_verification_rejects_corrupted_chunk_payload() {
    let canvas = CanvasState::new(vec2(128.0, 96.0));
    let metadata = SmartPngMetadata::from_canvas(&canvas, "crc_test.png", false).unwrap();
    let mut png_bytes =
        serialize_smart_png(&canvas.raster.image_data, &metadata, "", false).unwrap();

    // Flip a bit inside the last ancillary chunk before IEND
    let corrupt_idx = png_bytes.len() - 20;
    png_bytes[corrupt_idx] ^= 0xFF;

    let err = parse_smart_png(&png_bytes).unwrap_err();
    assert!(matches!(err, SmartPngError::CrcMismatch { .. }));
}

#[test]
fn render_markdown_manifest_links_deduplicates_single_smart_png_path() {
    #[cfg(windows)]
    let single = render_markdown_manifest_links("exports/capture.png", "exports\\capture.png");
    #[cfg(not(windows))]
    let single = render_markdown_manifest_links("exports/capture.png", "exports/capture.png");
    assert_eq!(single.len(), 1);
    assert!(single[0].starts_with("- **Smart PNG**: [capture.png]"));

    let separate = render_markdown_manifest_links("exports/clean.png", "exports/annotated.png");
    assert_eq!(separate.len(), 2);
    assert!(separate[0].starts_with("- **Clean Screenshot**:"));
    assert!(separate[1].starts_with("- **Annotated View**:"));
}

#[test]
#[cfg(unix)]
fn alpha_unix_manifest_links_keep_distinct_case_backslashes_and_whitespace() {
    for (clean, annotated, clean_destination, annotated_destination) in [
        (
            "exports/capture.png",
            "exports\\capture.png",
            "exports/capture.png",
            "exports%5Ccapture.png",
        ),
        (
            "exports/Capture.png",
            "exports/capture.png",
            "exports/Capture.png",
            "exports/capture.png",
        ),
        (
            "exports/capture.png",
            "exports/capture.png ",
            "exports/capture.png",
            "exports/capture.png%20",
        ),
        (" capture.png", "capture.png", "%20capture.png", "capture.png"),
    ] {
        let links = render_markdown_manifest_links(clean, annotated);
        assert_eq!(links.len(), 2, "distinct Unix paths must retain both links");
        assert!(links[0].ends_with(&format!("]({clean_destination})")));
        assert!(links[1].ends_with(&format!("]({annotated_destination})")));
    }
    let literal = render_markdown_manifest_links("exports\\capture.png", "exports\\capture.png");
    assert_eq!(literal.len(), 1);
    assert!(literal[0].starts_with("- **Smart PNG**: [exports\\\\capture.png]"));
    assert!(literal[0].ends_with("](exports%5Ccapture.png)"));
}

#[test]
fn in_memory_manifest_filename_cannot_inject_remote_markdown_images() {
    let mut canvas = CanvasState::new(vec2(4.0, 4.0));
    canvas.document_name = "capture.png)\n![remote](https://example.invalid/pixel)\n(".to_owned();
    canvas.overview_notes = "Keep this review".to_owned();
    let outcome = canvas.export_markdown_manifest();
    let markdown = outcome.markdown().unwrap();
    assert!(!markdown.contains("\n![remote]"));
    let links: Vec<_> =
        markdown.lines().filter(|line| line.starts_with("- **Smart PNG**:")).collect();
    assert_eq!(links.len(), 1);
    let destination = links[0].rsplit_once("](").unwrap().1.strip_suffix(')').unwrap();
    assert_eq!(
        destination,
        crate::manifest::encode_markdown_link_destination(&canvas.document_name)
    );
    assert!(destination.contains("%29%0A%21%5Bremote%5D%28"));
    assert!(!destination.contains(['(', ')', '\n', '[', ']', '!']));

    let filename = "evil[!tag](x).png";
    let link = render_markdown_manifest_links(filename, filename).pop().unwrap();
    assert!(link.contains(&format!("[{}]", crate::manifest::safe_markdown_title(filename))));
}

#[test]
fn manifest_link_destinations_preserve_local_paths_with_reserved_characters() {
    for (raw, expected) in [
        (
            "../capture images/Review #1 (final) 100%20.png",
            "../capture%20images/Review%20%231%20%28final%29%20100%2520.png",
        ),
        #[cfg(windows)]
        ("C:\\capture images\\Review #1.png", "C:/capture%20images/Review%20%231.png"),
        #[cfg(not(windows))]
        ("C:\\capture images\\Review #1.png", "C:%5Ccapture%20images%5CReview%20%231.png"),
        #[cfg(windows)]
        ("..\\capture images\\Review.png", "../capture%20images/Review.png"),
        #[cfg(not(windows))]
        ("..\\capture images\\Review.png", "..%5Ccapture%20images%5CReview.png"),
        ("review \"<`draft`>\".png", "review%20%22%3C%60draft%60%3E%22.png"),
    ] {
        let link = render_markdown_manifest_links(raw, raw).pop().unwrap();
        let destination = link.rsplit_once("](").unwrap().1.strip_suffix(')').unwrap();
        assert_eq!(destination, expected);
    }
}

#[test]
fn written_manifest_encodes_literal_percent_sequences_exactly_once() {
    let root = std::env::temp_dir()
        .join(format!("soulsnip-percent-link-{}", crate::config::unique_suffix()));
    let markdown_path = root.join("review.md");
    let image_path = root.join("100%20.png");
    assert_eq!(
        crate::manifest::markdown_asset_destination(&markdown_path, &image_path).unwrap(),
        "100%2520.png"
    );
    let mut canvas = CanvasState::new(vec2(4.0, 4.0));
    canvas.overview_notes = "Literal percent filename".to_owned();
    let config =
        crate::manifest::ManifestExportConfig::for_target_png(&image_path.to_string_lossy());
    let outcome =
        crate::manifest::export_markdown_manifest_to_path(&canvas, &markdown_path, &config)
            .unwrap();
    let markdown = std::fs::read_to_string(&markdown_path).unwrap();
    std::fs::remove_file(&markdown_path).unwrap();
    std::fs::remove_dir(&root).unwrap();
    assert_eq!(markdown, outcome.markdown().unwrap());
    assert!(markdown.contains("[100%20.png](100%2520.png)"));
    assert!(!markdown.contains("100%252520.png"));
}

#[test]
#[cfg(unix)]
fn alpha_unix_manifest_export_facade_rejects_non_utf8_before_writing() {
    use std::os::unix::ffi::OsStringExt;
    let root = std::env::temp_dir()
        .join(format!("soulsnip-invalid-manifest-path-{}", crate::config::unique_suffix()));
    let mut canvas = CanvasState::new(vec2(4.0, 4.0));
    canvas.overview_notes = "Keep the previous manifest".into();
    ExportCoordinator::export_markdown_manifest(&mut canvas, false);
    let previous = canvas.last_exported_manifest.clone();
    canvas.last_saved_path =
        Some(root.join(std::ffi::OsString::from_vec(b"capture-\xff.png".to_vec())));
    let error = ExportCoordinator::export_markdown_manifest_to_file(
        &mut canvas,
        &root.join("review.md"),
        false,
    )
    .unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
    assert_eq!(canvas.last_exported_manifest, previous);
    assert!(!root.exists());
}

#[test]
fn smart_png_roundtrip_preserves_point_step_and_text_callout_coordinates_and_leaders() {
    let mut canvas = CanvasState::new(vec2(1000.0, 500.0));
    let poi_id = canvas.add_point_of_interest(Pos2::new(250.0, 125.0));
    let s1_id = canvas.add_step_sequence(Pos2::new(400.0, 200.0));
    let s2_id = canvas.add_step_sequence(Pos2::new(600.0, 350.0));
    let callout_id = canvas.add_text_callout(
        Pos2::new(100.0, 50.0),
        "Multi-line callout\nwith pointer leader",
        Some(Pos2::new(500.0, 250.0)),
    );
    canvas.update_annotation_comment(poi_id, "Check alignment at [P1]");
    canvas.update_annotation_comment(s1_id, "First click target");
    canvas.update_annotation_comment(s2_id, "Second click target");

    let metadata = SmartPngMetadata::from_canvas(&canvas, "plrust011.png", true).unwrap();
    assert_eq!(metadata.annotations.len(), 4);
    assert_eq!(metadata.annotations[0].marker_tag, "[P1]");
    assert_eq!(metadata.annotations[0].kind, "point_of_interest");
    assert_eq!(metadata.annotations[0].coords_norm_1000, [250, 250, 250, 250]);

    assert_eq!(metadata.annotations[1].marker_tag, "[S1]");
    assert_eq!(metadata.annotations[1].sequence_number, 1);
    assert_eq!(metadata.annotations[1].coords_norm_1000, [400, 400, 400, 400]);

    assert_eq!(metadata.annotations[2].marker_tag, "[S2]");
    assert_eq!(metadata.annotations[2].sequence_number, 2);
    assert_eq!(metadata.annotations[2].coords_norm_1000, [600, 700, 600, 700]);

    assert_eq!(metadata.annotations[3].marker_tag, "[T1]");
    assert_eq!(metadata.annotations[3].kind, "text_callout");
    assert_eq!(metadata.annotations[3].leader_target_px, Some([500.0, 250.0]));
    assert_eq!(metadata.annotations[3].leader_target_norm_1000, Some([500, 500]));

    let manifest_md = build_smart_png_manifest(&canvas, "plrust011.png");
    assert!(manifest_md.contains("[P1] Point of Interest"));
    assert!(manifest_md.contains("[S1] Step Sequence"));
    assert!(manifest_md.contains("[S2] Step Sequence"));
    assert!(manifest_md.contains("[T1] Text Callout"));

    let png_bytes =
        serialize_smart_png(&canvas.raster.image_data, &metadata, &manifest_md, false).unwrap();

    let mut restored = CanvasState::new(vec2(320.0, 240.0));
    let doc = restored.import_smart_png(&png_bytes).unwrap();
    assert_eq!(doc.metadata.annotations.len(), 4);
    assert_eq!(restored.scene.annotations.len(), 4);
    assert_eq!(restored.scene.annotations[0].marker_tag(), "[P1]");
    assert_eq!(restored.scene.annotations[1].marker_tag(), "[S1]");
    assert_eq!(restored.scene.annotations[2].marker_tag(), "[S2]");
    assert_eq!(restored.scene.annotations[3].marker_tag(), "[T1]");
    assert_eq!(restored.scene.annotations[3].id, callout_id);
    match restored.scene.annotations[3].kind {
        AnnotationKind::TextCallout { rect, leader_target, callout_number } => {
            assert_eq!(callout_number, 1);
            assert!((rect.min.x - 100.0).abs() < 1e-3);
            assert!((rect.min.y - 50.0).abs() < 1e-3);
            assert_eq!(leader_target, Some(Pos2::new(500.0, 250.0)));
        }
        _ => panic!("Expected TextCallout after Smart PNG round-trip"),
    }
}

#[test]
fn complete_smart_png_container_scene_roundtrip_vector_manifest_and_mp3_audio_identity() {
    let mut canvas = CanvasState::new(vec2(800.0, 600.0));
    canvas.document_name = ensure_standard_png_filename("plrust020_bundle.smartpng");
    assert_eq!(canvas.document_name, "plrust020_bundle.png");
    canvas.overview_notes =
            "Complete Smart PNG container round-trip with vector JSON, Markdown manifest, and 16kHz MP3 voice audio"
                .to_owned();

    let rect_id = canvas.add_rectangle(Pos2::new(80.0, 60.0), Pos2::new(320.0, 240.0));
    let arrow_id = canvas.add_arrow(Pos2::new(340.0, 120.0), Pos2::new(560.0, 300.0));
    let poi_id = canvas.add_point_of_interest(Pos2::new(400.0, 150.0));
    let step_id = canvas.add_step_sequence(Pos2::new(500.0, 450.0));
    let callout_id = canvas.add_text_callout(
        Pos2::new(120.0, 360.0),
        "Inspect contrast ratio",
        Some(Pos2::new(200.0, 180.0)),
    );
    let redact_id = canvas.add_redaction_with_mode(
        Pos2::new(600.0, 40.0),
        Pos2::new(760.0, 120.0),
        RedactionMode::Pixelate,
        16,
    );

    canvas.update_annotation_comment(rect_id, "Hero card bounding box");
    canvas.update_annotation_comment(arrow_id, "Align CTA arrow");
    canvas.update_annotation_comment(poi_id, "Check icon optical center");
    canvas.update_annotation_comment(step_id, "Click confirm button");
    canvas.update_annotation_comment(redact_id, "Mask API token");

    let memo_samples_1: Vec<i16> = (0..3200).map(|_| 10922i16).collect();
    let memo_samples_2: Vec<i16> = (0..1600).map(|_| -10922i16).collect();
    let memo1_id = canvas.add_voice_memo_pcm16(Some(rect_id), memo_samples_1).unwrap();
    let memo2_id = canvas.add_voice_memo_pcm16(None, memo_samples_2).unwrap();
    assert_eq!(memo1_id, 1);
    assert_eq!(memo2_id, 2);

    let doc_name = canvas.document_name.clone();
    let png_bytes = canvas.export_smart_png(&doc_name, false).unwrap();
    let receipt = inspect_smart_png_container(&png_bytes).unwrap();
    assert!(receipt.valid_png_signature);
    assert!(receipt.standard_viewer_compatible);
    assert_eq!(receipt.width, 800);
    assert_eq!(receipt.height, 600);
    assert!(receipt.has_version_chunk);
    assert!(receipt.has_manifest_itxt);
    assert!(receipt.has_manifest_ztxt);
    assert!(receipt.has_state_itxt);
    assert!(receipt.has_state_ztxt);
    assert!(receipt.has_audio_itxt);
    assert!(receipt.has_audio_ztxt);
    assert_eq!(receipt.annotation_count, 6);
    assert_eq!(receipt.voice_memo_count, 2);

    // Verify MP3 audio tracks are embedded in both SmartCapture:State and SmartCapture:Audio / AudioZ
    let audio_tracks_itxt = extract_smart_png_audio_tracks(&png_bytes, false).unwrap();
    let audio_tracks_ztxt = extract_smart_png_audio_tracks(&png_bytes, true).unwrap();
    assert_eq!(audio_tracks_itxt.len(), 2);
    assert_eq!(audio_tracks_itxt, audio_tracks_ztxt);
    assert_eq!(audio_tracks_itxt[0].format, crate::audio::DEFAULT_MP3_MIME_FORMAT);
    assert_eq!(audio_tracks_itxt[0].sample_rate, 16_000);
    assert_eq!(audio_tracks_itxt[0].channels, 1);

    let manifest_itxt = extract_smart_png_manifest(&png_bytes, false).unwrap().unwrap();
    let manifest_ztxt = extract_smart_png_manifest(&png_bytes, true).unwrap().unwrap();
    assert_eq!(manifest_itxt, manifest_ztxt);
    assert!(
        manifest_itxt.contains("- **Smart PNG**: [plrust020_bundle.png](plrust020_bundle.png)")
    );

    // Verify 100% scene state + audio + clean backdrop restoration on re-import
    let mut restored = CanvasState::new(vec2(320.0, 240.0));
    let doc = restored.import_smart_png(&png_bytes).unwrap();
    assert_eq!(doc.manifest_md.as_deref(), Some(manifest_itxt.as_str()));
    assert_eq!(restored.document_name, canvas.document_name);
    assert_eq!(restored.viewport.image_size, canvas.viewport.image_size);
    assert_eq!(restored.raster.image_data.size, canvas.raster.image_data.size);
    assert_eq!(restored.raster.image_data.pixels, canvas.bake_redacted_image().pixels);
    assert_eq!(restored.overview_notes, canvas.overview_notes);
    assert_eq!(restored.scene.annotations, canvas.scene.annotations);
    assert_eq!(restored.voice_memos, canvas.voice_memos);
    assert_eq!(restored.scene.next_annotation_id, canvas.scene.next_annotation_id);
    assert_eq!(restored.next_voice_memo_id, canvas.next_voice_memo_id);
    assert_eq!(restored.scene.annotations[4].id, callout_id);
}

#[test]
fn smart_png_single_file_disk_export_and_non_standard_extension_rejection() {
    let mut canvas = CanvasState::new(vec2(256.0, 192.0));
    let rect_id = canvas.add_rectangle(Pos2::new(20.0, 20.0), Pos2::new(140.0, 100.0));
    canvas.update_annotation_comment(rect_id, "Single-file Smart PNG disk check");
    let memo_samples: Vec<i16> = (0..1600).map(|_| 10922i16).collect();
    canvas.add_voice_memo_pcm16(Some(rect_id), memo_samples).unwrap();

    let temp_dir =
        std::env::temp_dir().join(format!("soulsnip_plrust020_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&temp_dir);
    std::fs::create_dir_all(&temp_dir).unwrap();

    // Reject non-standard extension (.smartpng, .json)
    let bad_path = temp_dir.join("bundle.smartpng");
    let bad_err = export_smart_png_to_path(&canvas, &bad_path, false).unwrap_err();
    assert!(matches!(bad_err, SmartPngError::InvalidFileExtension(_)));
    assert!(!bad_path.exists());

    // Export single standard .png file and verify zero sidecars exist in temp_dir
    let valid_path = temp_dir.join("bundle.png");
    let receipt = export_smart_png_to_path(&canvas, &valid_path, false).unwrap();
    assert!(receipt.standard_viewer_compatible);
    assert_eq!(receipt.annotation_count, 1);
    assert_eq!(receipt.voice_memo_count, 1);

    let entries: Vec<_> = std::fs::read_dir(&temp_dir).unwrap().filter_map(Result::ok).collect();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].path(), valid_path);

    let mut restored = CanvasState::new(vec2(100.0, 100.0));
    let doc = import_smart_png_from_path(&mut restored, &valid_path).unwrap();
    assert_eq!(doc.metadata.annotations.len(), 1);
    assert_eq!(restored.scene.annotations, canvas.scene.annotations);
    assert_eq!(restored.voice_memos, canvas.voice_memos);

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[test]
fn ux029_legacy_status_stamp_and_has_comment_box_roundtrip_smart_png() {
    // 1. Legacy Smart PNG JSON without `has_comment_box` preserves StatusStamp, Note shapes, and non-Note comment semantics
    let legacy_json = r#"{
            "version":"1.0",
            "document_name":"legacy_stamps.png",
            "image_width":640,
            "image_height":480,
            "zoom":1.0,
            "pan_offset":[0.0,0.0],
            "annotations":[
                {"id":1,"badge_number":1,"marker_tag":"[#1]","sequence_number":1,"kind":"rectangle","coords_px":[20.0,20.0,120.0,90.0],"coords_norm_1000":[31,42,188,188],"leader_target_px":null,"leader_target_norm_1000":null,"redaction_mode":null,"redaction_block_size":null,"stamp_kind":null,"stroke_width":3.0,"scale":1.0,"color_rgba":[255,92,87,255],"comment":"","group_id":null},
                {"id":2,"badge_number":2,"marker_tag":"[B1]","sequence_number":1,"kind":"status_stamp","coords_px":[200.0,140.0,200.0,140.0],"coords_norm_1000":[313,292,313,292],"leader_target_px":null,"leader_target_norm_1000":null,"redaction_mode":null,"redaction_block_size":null,"stamp_kind":"warning","stroke_width":3.0,"scale":1.0,"color_rgba":[245,166,35,255],"comment":"Legacy stamp note","group_id":null},
                {"id":3,"badge_number":3,"marker_tag":"[B2]","sequence_number":2,"kind":"status_stamp","coords_px":[280.0,140.0,280.0,140.0],"coords_norm_1000":[438,292,438,292],"leader_target_px":null,"leader_target_norm_1000":null,"redaction_mode":null,"redaction_block_size":null,"stamp_kind":"checkmark","stroke_width":3.0,"scale":1.0,"color_rgba":[46,204,113,255],"comment":"","group_id":null},
                {"id":4,"badge_number":4,"marker_tag":"[T1]","sequence_number":1,"kind":"text_callout","coords_px":[340.0,80.0,500.0,130.0],"coords_norm_1000":[531,167,781,271],"leader_target_px":[320.0,110.0],"leader_target_norm_1000":[500,229],"redaction_mode":null,"redaction_block_size":null,"stamp_kind":null,"stroke_width":3.0,"scale":1.0,"color_rgba":[255,92,87,255],"comment":"On-canvas label","group_id":null}
            ],
            "overview_notes":"Legacy check",
            "clean_png_b64":null,
            "voice_memos":[],
            "pasted_layers":[]
        }"#;
    let legacy_meta = SmartPngMetadata::from_json_str(legacy_json)
        .expect("Legacy Smart PNG JSON without has_comment_box must parse");
    let mut legacy_canvas = CanvasState::new(vec2(640.0, 480.0));
    legacy_meta
        .apply_to_canvas(&mut legacy_canvas)
        .expect("Legacy metadata must apply to CanvasState");
    assert_eq!(legacy_canvas.scene.annotations.len(), 4);
    assert!(legacy_canvas.scene.annotations[0].has_comment_box);
    assert!(
        legacy_canvas.scene.annotations[1].has_comment_box,
        "Legacy StatusStamp with user comment must preserve its comment box"
    );
    assert!(
        !legacy_canvas.scene.annotations[2].has_comment_box,
        "Uncommented legacy StatusStamp must not fabricate an empty comment box"
    );
    assert!(
        !legacy_canvas.scene.annotations[3].has_comment_box,
        "Ungrouped TextCallout on-canvas text must not fabricate a review margin comment box"
    );
    assert!(matches!(
        legacy_canvas.scene.annotations[1].kind,
        AnnotationKind::StatusStamp { stamp_kind: StatusStampKind::Warning, stamp_number: 1, .. }
    ));

    for (kind, expected) in [
        ("status_stamp", StatusStampKind::Checkmark),
        ("status_stamp_checkmark", StatusStampKind::Checkmark),
        ("status_stamp_warning", StatusStampKind::Warning),
        ("status_stamp_cross", StatusStampKind::Cross),
    ] {
        let mut record = legacy_meta.annotations[2].clone();
        record.kind = kind.into();
        let item = record_to_annotation(&record);
        assert!(
            matches!(item.kind, AnnotationKind::StatusStamp { stamp_kind, .. } if stamp_kind == expected)
        );
        let glyph = crate::canvas::compute_status_stamp_glyph_geometry(
            expected,
            Pos2::ZERO,
            16.0,
            expected.default_color(),
            3.0,
            &crate::theme::SoulSnipPalette::default(),
        );
        assert!(!glyph.segments.is_empty());
    }
    let viewport = Rect::from_min_size(Pos2::ZERO, vec2(640.0, 480.0));
    let stamp = legacy_canvas.scene.annotations[1].clone();
    let position = legacy_canvas.viewport.doc_to_screen(Pos2::new(200.0, 140.0), viewport);
    assert_eq!(legacy_canvas.hit_test_topmost(position, viewport, 4.0), Some(stamp.id));
    assert!(legacy_canvas.select_annotation(stamp.id, false));
    assert!(legacy_canvas.translate_annotation(stamp.id, vec2(10.0, 20.0)));
    assert!(legacy_canvas.update_annotation_style(stamp.id, stamp.color, stamp.stroke_width, 1.5));
    assert!(legacy_canvas.undo());
    assert!(legacy_canvas.undo());
    assert_eq!(legacy_canvas.scene.annotations[1], stamp);
    assert!(legacy_canvas.delete_selected());
    assert!(legacy_canvas.undo());
    assert_eq!(legacy_canvas.scene.annotations[1], stamp);
    let legacy_bytes = legacy_canvas.export_smart_png("legacy_roundtrip.png", false).unwrap();
    let mut legacy_restored = CanvasState::new(vec2(640.0, 480.0));
    legacy_restored.import_smart_png(&legacy_bytes).unwrap();
    assert_eq!(legacy_restored.scene.annotations, legacy_canvas.scene.annotations);

    // 2. Round-trip new Smart PNG preserves explicit has_comment_box booleans across all tool types
    let mut canvas = CanvasState::new(vec2(640.0, 480.0));
    let rect_id = canvas.add_rectangle(Pos2::new(30.0, 30.0), Pos2::new(150.0, 110.0));
    let arrow_id = canvas.add_arrow(Pos2::new(180.0, 60.0), Pos2::new(300.0, 140.0));
    let poi_id = canvas.add_point_of_interest(Pos2::new(340.0, 120.0));
    let callout_id = canvas.add_text_callout(Pos2::new(380.0, 80.0), "Canvas callout text", None);
    let stamp_id = canvas.add_status_stamp(Pos2::new(500.0, 200.0), StatusStampKind::Cross);
    canvas.update_annotation_comment(rect_id, "Shape note");

    let png_bytes = canvas.export_smart_png("ux029_roundtrip.png", false).unwrap();
    let mut restored = CanvasState::new(vec2(640.0, 480.0));
    restored.import_smart_png(&png_bytes).unwrap();
    assert_eq!(restored.scene.annotations, canvas.scene.annotations);
    assert!(restored.scene.annotations.iter().find(|a| a.id == rect_id).unwrap().has_comment_box);
    for non_note_id in [arrow_id, poi_id, callout_id, stamp_id] {
        assert!(
            !restored
                .scene
                .annotations
                .iter()
                .find(|a| a.id == non_note_id)
                .unwrap()
                .has_comment_box
        );
    }
    assert!(canvas.attach_comment_box(poi_id));
    let bytes = canvas.export_smart_png("attached_roundtrip.png", false).unwrap();
    restored.import_smart_png(&bytes).unwrap();
    assert_eq!(restored.scene.annotations, canvas.scene.annotations);
}
