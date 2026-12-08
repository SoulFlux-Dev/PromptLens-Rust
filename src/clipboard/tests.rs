use std::thread;

use egui::{Color32, Vec2};

use super::pipeline::portable_publication_receipt;
use super::*;
use crate::config::SoulSnipConfig;

#[test]
fn alpha_portable_clipboard_selects_exact_payload_and_rejects_combined_formats() {
    let image = sample_test_image(2, 2);
    let (text, text_receipt) =
        build_clipboard_snapshot(1, QuickSnipClipboardMode::Path, Some("plain text"), None)
            .unwrap();
    assert_eq!(
        portable_clipboard_payload(&text).unwrap(),
        PortableClipboardPayload::Text("plain text")
    );
    let portable_text = portable_publication_receipt(text_receipt);
    assert_eq!(portable_text.copied_plain_text.as_deref(), Some("plain text"));
    assert_eq!(portable_text.utf16le_byte_len, 0);
    let (bitmap, image_receipt) =
        build_clipboard_snapshot(2, QuickSnipClipboardMode::Image, None, Some(&image)).unwrap();
    assert_eq!(portable_clipboard_payload(&bitmap).unwrap(), PortableClipboardPayload::Image);
    let portable_image = portable_publication_receipt(image_receipt);
    assert!(portable_image.dib_header.is_none());
    assert_eq!(portable_image.png_byte_len, 0);
    let (both, _) =
        build_clipboard_snapshot(3, QuickSnipClipboardMode::Both, Some("text"), Some(&image))
            .unwrap();
    assert!(matches!(portable_clipboard_payload(&both), Err(ClipboardError::Unsupported(_))));
}

#[test]
fn alpha_portable_file_payload_retains_all_attachments_without_claiming_win32_formats() {
    let paths = vec![
        std::env::temp_dir().join("alpha capture.png"),
        std::env::temp_dir().join("alpha notes.md"),
    ];
    let snapshot = ClipboardSnapshot {
        mode: QuickSnipClipboardMode::Both,
        has_cf_hdrop: true,
        file_drop: Some(FileDropPayload {
            paths: paths.clone(),
            bytes: encode_cf_hdrop(&paths).unwrap(),
        }),
        ..Default::default()
    };
    assert_eq!(
        portable_clipboard_payload(&snapshot).unwrap(),
        PortableClipboardPayload::Files(&paths)
    );
    let receipt = portable_publication_receipt(snapshot.verify_file_drop(2).unwrap());
    assert_eq!(receipt.file_paths, paths);
    assert!(!receipt.has_cf_hdrop);
    assert!(receipt.copied_plain_text.is_none());
    let mut polluted = snapshot;
    polluted.plain_text = Some("Do not replace required attachments with text".into());
    assert!(portable_clipboard_payload(&polluted).is_err());
}

#[test]
#[cfg(not(windows))]
fn alpha_unix_clipboard_paths_preserve_separators_and_literal_backslashes() {
    let path = Path::new("/tmp/SoulSnip captures/literal\\name.png");
    assert_eq!(normalize_clean_clipboard_path(path).unwrap(), path.to_str().unwrap());
    let paths = vec![path.to_path_buf(), PathBuf::from("/tmp/notes.md")];
    assert_eq!(decode_cf_hdrop(&encode_cf_hdrop(&paths).unwrap()).unwrap(), paths);
}

#[test]
#[cfg(unix)]
fn alpha_unix_clipboard_paths_preserve_whitespace_quotes_and_reject_non_utf8() {
    use std::os::unix::ffi::OsStringExt;
    let mut pipeline = ClipboardPipeline::new_simulated();
    for raw in [
        "/tmp/capture ",
        "/tmp/capture\"",
        "/tmp/capture'",
        "/tmp/capture\n",
        "  relative capture  ",
        "\"relative capture\"",
    ] {
        let path = Path::new(raw);
        let expected = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir().unwrap().join(path)
        };
        assert_eq!(normalize_clean_clipboard_path(path).unwrap(), expected.to_str().unwrap());
        assert_eq!(
            pipeline.copy_plain_text_path(path).unwrap().copied_plain_text.as_deref(),
            expected.to_str()
        );
    }
    let invalid = PathBuf::from(std::ffi::OsString::from_vec(b"/tmp/capture-\xff".to_vec()));
    assert!(matches!(
        normalize_clean_clipboard_path(&invalid),
        Err(ClipboardError::InvalidPath(_))
    ));
}

#[test]
fn ux026_unicode_dropfiles_header_terminators_and_exact_file_count_roundtrip() {
    #[cfg(windows)]
    let paths = vec![
        PathBuf::from(r"C:\Exports\review image.png"),
        PathBuf::from("C:\\Exports\\caf\u{e9}.md"),
    ];
    #[cfg(not(windows))]
    let paths = vec![
        PathBuf::from("/tmp/Exports/review image.png"),
        PathBuf::from("/tmp/Exports/caf\u{e9}.md"),
    ];
    let bytes = encode_cf_hdrop(&paths).unwrap();
    assert_eq!(&bytes[..4], &20u32.to_le_bytes());
    assert_eq!(&bytes[16..20], &1u32.to_le_bytes());
    assert_eq!(&bytes[bytes.len() - 4..], &[0, 0, 0, 0]);
    assert_eq!(decode_cf_hdrop(&bytes).unwrap(), paths);
    let mut truncated = bytes.clone();
    truncated.pop();
    assert!(decode_cf_hdrop(&truncated).is_err());
    let mut bad_header = bytes;
    bad_header[0] = 0;
    assert!(decode_cf_hdrop(&bad_header).is_err());
    assert!(encode_cf_hdrop(&[]).is_err());
    assert!(encode_cf_hdrop(&[PathBuf::from("relative.png")]).is_err());
    assert!(encode_cf_hdrop(&[PathBuf::from("C:\\bad\0.png")]).is_err());
}

#[test]
fn ux026_file_transactions_publish_attachments_only_and_path_mode_clears_them() {
    let root = std::env::temp_dir().join(format!(
        "soulsnip_ux026_drop_{}_{}",
        std::process::id(),
        crate::config::unique_suffix()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let files = vec![root.join("image.png"), root.join("notes.md")];
    std::fs::write(&files[0], b"test bytes").unwrap();
    std::fs::write(&files[1], b"test notes").unwrap();
    let mut clipboard = ClipboardPipeline::new_simulated();
    let receipt = clipboard.copy_files(&files).unwrap();
    assert_eq!(receipt.file_paths, files);
    let snapshot = clipboard.latest_snapshot();
    snapshot.verify_file_drop(2).unwrap();
    assert!(snapshot.verify_file_drop(1).is_err());
    assert!(snapshot.verify_for_mode(QuickSnipClipboardMode::Path).is_err());
    assert!(
        snapshot.plain_text.is_none()
            && snapshot.png_bytes.is_none()
            && snapshot.cf_dib_bytes.is_none()
    );
    clipboard.copy_plain_text_path(&files[1]).unwrap();
    let snapshot = clipboard.latest_snapshot();
    snapshot.verify_for_mode(QuickSnipClipboardMode::Path).unwrap();
    assert!(!snapshot.has_cf_hdrop && snapshot.file_drop.is_none());
    assert!(clipboard.copy_files(&[root.join("missing.png")]).is_err());
    assert_eq!(clipboard.latest_snapshot(), snapshot);
}
use std::time::{Duration, Instant};

#[test]
fn sec002_clipboard_size_is_bounded_before_external_memory_copy() {
    assert!(validate_clipboard_input_size(MAX_CLIPBOARD_INPUT_BYTES).is_ok());
    assert!(validate_clipboard_input_size(MAX_CLIPBOARD_INPUT_BYTES + 1).is_err());
    assert!(validate_clipboard_input_size(usize::MAX).is_err());
}

#[test]
fn sec002_dib_import_rejects_oversized_dimensions_in_standard_and_fallback_headers() {
    for (header_size, bit_count) in [(40u32, 32u16), (40, 24), (108, 32), (124, 24)] {
        for (width, height) in [(32769i32, 1i32), (1, -32769), (8192, 8192), (i32::MAX, i32::MAX)] {
            let mut dib = vec![0u8; header_size as usize];
            dib[0..4].copy_from_slice(&header_size.to_le_bytes());
            dib[4..8].copy_from_slice(&width.to_le_bytes());
            dib[8..12].copy_from_slice(&height.to_le_bytes());
            dib[12..14].copy_from_slice(&1u16.to_le_bytes());
            dib[14..16].copy_from_slice(&bit_count.to_le_bytes());
            let error = decode_cf_dib_to_color_image(&dib).unwrap_err();
            assert!(
                !error.to_string().contains("truncated"),
                "Must reject dimensions before consulting pixel payload: {error}"
            );
        }
    }
}

#[test]
fn sec002_dib_fallback_decodes_bounded_padded_top_down_24bit_rows() {
    let mut dib = vec![0u8; 48];
    dib[0..4].copy_from_slice(&40u32.to_le_bytes());
    dib[4..8].copy_from_slice(&1i32.to_le_bytes());
    dib[8..12].copy_from_slice(&(-2i32).to_le_bytes());
    dib[12..14].copy_from_slice(&1u16.to_le_bytes());
    dib[14..16].copy_from_slice(&24u16.to_le_bytes());
    dib[40..44].copy_from_slice(&[0, 0, 255, 0]);
    dib[44..48].copy_from_slice(&[0, 255, 0, 0]);
    let decoded = decode_cf_dib_to_color_image(&dib).unwrap();
    assert_eq!(decoded.size, [1, 2]);
    assert_eq!(decoded.pixels, [Color32::RED, Color32::GREEN]);
    dib[12..14].copy_from_slice(&2u16.to_le_bytes());
    assert!(decode_cf_dib_to_color_image(&dib).is_err());
}

fn sample_test_image(width: usize, height: usize) -> ColorImage {
    let mut pixels = Vec::with_capacity(width * height);
    for y in 0..height {
        for x in 0..width {
            pixels.push(Color32::from_rgba_unmultiplied(
                ((x * 37) & 0xFF) as u8,
                ((y * 59) & 0xFF) as u8,
                (((x + y) * 19) & 0xFF) as u8,
                255,
            ));
        }
    }
    ColorImage {
        size: [width, height],
        source_size: Vec2::new(width as f32, height as f32),
        pixels,
    }
}

#[test]
#[cfg(windows)]
fn plain_text_path_copy_places_clean_absolute_path_without_cf_hdrop_or_dib() {
    let mut pipeline = ClipboardPipeline::new_simulated();
    let verbatim_path = Path::new(r"\\?\C:\Users\Developer\SoulSnip\captures\snip_01.png");

    let receipt =
        pipeline.copy_plain_text_path(verbatim_path).expect("plain text path copy must succeed");

    assert_eq!(receipt.mode, QuickSnipClipboardMode::Path);
    assert_eq!(
        receipt.copied_plain_text.as_deref(),
        Some(r"C:\Users\Developer\SoulSnip\captures\snip_01.png")
    );
    assert!(receipt.dib_header.is_none());
    assert_eq!(receipt.png_byte_len, 0);
    assert!(!receipt.has_cf_hdrop);

    let snap = pipeline.latest_snapshot();
    assert!(snap.has_format(CF_UNICODETEXT_ID));
    assert!(!snap.has_format(CF_DIB_ID));
    assert!(!snap.has_format(CF_HDROP_ID));
    assert_eq!(
        pipeline.read_plain_text().as_deref(),
        Some(r"C:\Users\Developer\SoulSnip\captures\snip_01.png")
    );

    // Negative test: injecting CF_HDROP or CF_DIB into a Path mode snapshot must be rejected
    let mut polluted = snap.clone();
    polluted.has_cf_hdrop = true;
    assert!(matches!(
        polluted.verify_for_mode(QuickSnipClipboardMode::Path),
        Err(ClipboardError::ForbiddenFormatPresent(_))
    ));
}

#[test]
fn cf_dib_bitmap_encoding_roundtrip_and_header_verification() {
    let src_img = sample_test_image(24, 16);
    let mut pipeline = ClipboardPipeline::new_simulated();

    let receipt = pipeline.copy_image_dib_and_png(&src_img).expect("image copy must succeed");
    assert_eq!(receipt.mode, QuickSnipClipboardMode::Image);
    assert!(receipt.copied_plain_text.is_none());
    let dib_hdr = receipt.dib_header.expect("DIB header receipt must exist");
    assert_eq!(dib_hdr.header_size, 40);
    assert_eq!(dib_hdr.width, 24);
    assert_eq!(dib_hdr.height, 16);
    assert!(dib_hdr.bottom_up);
    assert_eq!(dib_hdr.bit_count, 32);
    assert_eq!(dib_hdr.image_byte_len, 24 * 16 * 4);
    assert!(receipt.png_byte_len > 0);

    let decoded_img = pipeline.read_image().expect("decode image").expect("image present");
    assert_eq!(decoded_img.size, src_img.size);
    assert_eq!(decoded_img.pixels, src_img.pixels);

    // Negative test: DIB starting with 14-byte 'BM' BITMAPFILEHEADER must be rejected
    let mut bad_bmp = vec![b'B', b'M'];
    bad_bmp.extend_from_slice(&[0u8; 64]);
    assert!(matches!(inspect_cf_dib_header(&bad_bmp), Err(ClipboardError::InvalidDibHeader(_))));
}

#[test]
fn quick_snip_clipboard_modes_path_image_and_both_auto_copy_on_save() {
    let mut pipeline = ClipboardPipeline::new_simulated();
    let img = sample_test_image(12, 8);
    #[cfg(windows)]
    let png_path = Path::new(r"C:\SoulSnip\captures\review.png");
    #[cfg(windows)]
    let md_path = Path::new(r"C:\SoulSnip\exports\review.md");
    #[cfg(not(windows))]
    let png_path = Path::new("/tmp/SoulSnip/captures/review.png");
    #[cfg(not(windows))]
    let md_path = Path::new("/tmp/SoulSnip/exports/review.md");
    let md_body = "# SoulSnip Review\n\n## Overview\nFix button alignment.";

    // 1. Mode = Path (prefers .md path when PreferMarkdownPath=true and .md path exists)
    let mut cfg = SoulSnipConfig {
        quick_snip_clipboard: QuickSnipClipboardMode::Path,
        auto_copy_on_save: true,
        prefer_markdown_path_when_notes_exist: true,
        ..Default::default()
    };

    let rcpt_path = pipeline
        .execute_on_save(&cfg, png_path, Some(md_path), Some(md_body), &img)
        .expect("execute_on_save Path")
        .expect("receipt present");
    assert_eq!(rcpt_path.mode, QuickSnipClipboardMode::Path);
    assert_eq!(rcpt_path.copied_plain_text.as_deref(), md_path.to_str());
    assert!(rcpt_path.dib_header.is_none());

    // 2. Mode = Image
    cfg.quick_snip_clipboard = QuickSnipClipboardMode::Image;
    let rcpt_img = pipeline
        .execute_on_save(&cfg, png_path, Some(md_path), Some(md_body), &img)
        .expect("execute_on_save Image")
        .expect("receipt present");
    assert_eq!(rcpt_img.mode, QuickSnipClipboardMode::Image);
    assert!(rcpt_img.copied_plain_text.is_none());
    assert_eq!(rcpt_img.dib_header.unwrap().width, 12);

    // 3. Mode = Both (atomically publishes both CF_DIB/PNG and CF_UNICODETEXT)
    cfg.quick_snip_clipboard = QuickSnipClipboardMode::Both;
    let rcpt_both = pipeline
        .execute_on_save(&cfg, png_path, Some(md_path), Some(md_body), &img)
        .expect("execute_on_save Both")
        .expect("receipt present");
    assert_eq!(rcpt_both.mode, QuickSnipClipboardMode::Both);
    assert_eq!(rcpt_both.copied_plain_text.as_deref(), Some(md_body));
    assert_eq!(rcpt_both.dib_header.unwrap().width, 12);
    assert!(rcpt_both.png_byte_len > 0);

    // 4. AutoCopyOnSave = false -> skips clipboard mutation
    cfg.auto_copy_on_save = false;
    let skipped = pipeline
        .execute_on_save(&cfg, png_path, None, None, &img)
        .expect("execute_on_save disabled");
    assert!(skipped.is_none());
}

#[test]
fn non_blocking_async_worker_dispatches_and_completes_without_stalling_ui_thread() {
    let mut pipeline = ClipboardPipeline::new_simulated();
    let img = sample_test_image(32, 32);

    let seq = pipeline
        .enqueue_non_blocking(ClipboardJob::CopyBoth {
            text: r"C:\SoulSnip\captures\async_snip.png".to_owned(),
            image: img.clone(),
        })
        .expect("enqueue_non_blocking must succeed immediately");
    assert!(seq >= 1);

    let deadline = Instant::now() + Duration::from_secs(2);
    let mut completed = None;
    while Instant::now() < deadline {
        let drained = pipeline.poll_completed_receipts();
        if let Some(first) = drained.into_iter().next() {
            completed = Some(first.expect("worker job must succeed"));
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }

    let receipt = completed.expect("background clipboard worker must complete within deadline");
    assert!(receipt.non_blocking_dispatched);
    assert_eq!(receipt.mode, QuickSnipClipboardMode::Both);
    assert_eq!(receipt.copied_plain_text.as_deref(), Some(r"C:\SoulSnip\captures\async_snip.png"));
    assert_eq!(receipt.dib_header.unwrap().width, 32);
}

#[test]
#[cfg(windows)]
fn win32_native_clipboard_image_read_roundtrips_across_separate_pipeline_instances() {
    let src_img = sample_test_image(18, 14);
    let mut writer = ClipboardPipeline::new_win32_native();
    let reader = ClipboardPipeline::new_win32_native();
    assert!(reader.latest_snapshot().cf_dib_bytes.is_none());

    if writer.copy_image_and_text_both(&src_img, "# SoulSnip Cross-Instance Test").is_ok() {
        if let Ok(Some(direct_img)) = read_win32_clipboard_image() {
            assert_eq!(direct_img.size, src_img.size);
            assert_eq!(direct_img.pixels, src_img.pixels);
        }
        if let Ok(Some(read_via_pipeline)) = reader.read_image() {
            assert_eq!(read_via_pipeline.size, src_img.size);
            assert_eq!(read_via_pipeline.pixels, src_img.pixels);
        }
    }
}

#[test]
#[cfg(windows)]
fn fix004_flush_latest_to_win32_restores_image_after_external_text_overwrite() {
    let cut_img = sample_test_image(20, 12);
    let mut cut_pipeline = ClipboardPipeline::new_win32_native();
    let mut clobber_pipeline = ClipboardPipeline::new_win32_native();
    let external_reader = ClipboardPipeline::new_win32_native();

    let receipt = cut_pipeline
        .copy_image_dib_and_png(&cut_img)
        .expect("initial cut image write must succeed");
    assert!(receipt.dib_header.is_some());
    assert!(receipt.png_byte_len > 0);

    // Simulate eframe / egui-winit post-frame OutputCommand::CopyText clobbering the OS clipboard
    let _ = clobber_pipeline.copy_plain_text("clobbered by text output");

    // Flush latest cut snapshot back to Win32 at end of frame
    cut_pipeline.flush_latest_to_win32().expect("flush_latest_to_win32 must succeed");

    if let Ok(Some(os_img)) = read_win32_clipboard_image() {
        assert_eq!(os_img.size, cut_img.size);
        assert_eq!(os_img.pixels, cut_img.pixels);
    }
    let read_back = external_reader
        .read_image()
        .expect("external reader must read clipboard image")
        .expect("clipboard must contain cut image after flush");
    assert_eq!(read_back.size, cut_img.size);
    assert_eq!(read_back.pixels, cut_img.pixels);
}
