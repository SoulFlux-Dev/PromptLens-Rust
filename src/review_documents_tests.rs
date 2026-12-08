use super::*;
use crate::clipboard::{ClipboardBackendKind, ClipboardPipeline};
use crate::review_margin::ReviewMarginState;
use egui::{Color32, ColorImage, Pos2};

#[test]
fn ux030_workspace_lock_excludes_writers_and_releases_after_failure() {
    let (mut canvas, mut margin, config, mut clipboard, root) = fixture();
    copy_document(&mut canvas, &mut margin, &config, &mut clipboard).unwrap();
    let mut workspace = canvas.review_workspace.clone().unwrap();
    let lock = WorkspaceLock::acquire(&workspace).unwrap();
    assert!(WorkspaceLock::acquire(&workspace).is_err());
    let mut concurrent = workspace.clone();
    std::thread::spawn(move || assert!(concurrent.rename("Blocked").is_err())).join().unwrap();
    drop(lock);
    TEST_WRITE_FAILURE.with(|fault| *fault.borrow_mut() = Some(CATALOG.into()));
    assert!(workspace.rename("Retry").is_err());
    workspace.rename("Retry").unwrap();
    assert_eq!(workspace.display_name.as_deref(), Some("Retry"));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn ux030_moved_lock_release_preserves_replacement_workspace_lock() {
    let (mut canvas, mut margin, config, mut clipboard, root) = fixture();
    copy_document(&mut canvas, &mut margin, &config, &mut clipboard).unwrap();
    let workspace = canvas.review_workspace.as_ref().unwrap();
    let folder = workspace.directory().unwrap().to_path_buf();
    let moved = folder.with_extension("moved");
    let lock = WorkspaceLock::acquire(workspace).unwrap();
    fs::rename(&folder, &moved).unwrap();
    let mut moved_workspace = workspace.clone();
    moved_workspace.root = Some(moved.clone());
    assert!(WorkspaceLock::acquire(&moved_workspace).is_err());
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("workspace.id"), workspace.id.as_bytes()).unwrap();
    let replacement = WorkspaceLock::acquire(workspace).unwrap();
    drop(lock);
    #[cfg(unix)]
    assert!(folder.join("workspace.lock").is_file());
    assert!(WorkspaceLock::acquire(workspace).is_err());
    drop(replacement);
    drop(WorkspaceLock::acquire(workspace).unwrap());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn ux030_suffix_normalization_is_idempotent_and_saved_names_reopen() {
    let (mut canvas, mut margin, config, mut clipboard, root) = fixture();
    for raw in ["Photo_.png", "Photo .PNG", "Photo.png_.png", "Photo.PNG.png"] {
        let name = ReviewWorkspace::normalize_image_name(raw).unwrap();
        assert_eq!(name, "Photo");
        assert_eq!(ReviewWorkspace::normalize_image_name(&name).unwrap(), name);
        margin.export_base_name = raw.into();
        save_document(&mut canvas, &mut margin, &config, &mut clipboard).unwrap();
        let path = canvas.review_workspace.as_ref().unwrap().catalog_path().unwrap();
        let reopened = open_managed(&path).unwrap().unwrap();
        assert_eq!(reopened.document_name, "Photo.png");
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn ux030_names_persist_across_save_all_export_modes_and_reopen_without_moving_links() {
    let (mut canvas, mut margin, mut config, mut clipboard, root) = fixture();
    margin.export_base_name = "First image".into();
    save_document(&mut canvas, &mut margin, &config, &mut clipboard).unwrap();
    let first = canvas.review_workspace.clone().unwrap();
    let smart_path = first.active_smart_png().unwrap().0;
    let image_path = first.owned(&first.images[0].output_name()).unwrap();
    let source = fs::read(&image_path).unwrap();
    for mode in [QuickClipMode::Path, QuickClipMode::SmartPng, QuickClipMode::Files] {
        margin.export_base_name = format!("Named {mode:?}");
        config.set_quick_clip_mode(mode);
        let receipt = copy_document(&mut canvas, &mut margin, &config, &mut clipboard).unwrap();
        let name = ReviewWorkspace::normalize_image_name(&margin.export_base_name).unwrap();
        let workspace = canvas.review_workspace.as_ref().unwrap();
        assert_eq!(workspace.display_name.as_deref(), Some(name.as_str()));
        assert_eq!(workspace.id, first.id);
        assert_eq!(workspace.directory(), first.directory());
        assert_eq!(workspace.documents[0].smart_png_name(), first.documents[0].smart_png_name());
        assert!(receipt.saved_png_path.is_file());
        let reopened = open_managed(&workspace.catalog_path().unwrap()).unwrap().unwrap();
        assert_eq!(reopened.document_name, format!("{name}.png"));
        let mut standalone = CanvasState::default();
        standalone.import_smart_png(&fs::read(&smart_path).unwrap()).unwrap();
        assert_eq!(standalone.document_name, format!("{name}.png"));
        let embedded =
            smart_png::extract_smart_png_manifest(&fs::read(&smart_path).unwrap(), false)
                .unwrap()
                .unwrap();
        assert!(embedded.contains(&first.documents[0].smart_png_name()));
        let md =
            fs::read_to_string(workspace.owned(&workspace.documents[0].markdown_name()).unwrap())
                .unwrap();
        assert!(md.contains(&format!("{name}.png")));
        assert!(md.contains(&image_path.file_name().unwrap().to_string_lossy().to_string()));
        assert_eq!(fs::read(&image_path).unwrap(), source);
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn ux030_rename_is_transactional_preserves_references_and_reads_legacy_catalogs() {
    let (mut canvas, mut margin, config, mut clipboard, root) = fixture();
    copy(&mut canvas, &mut margin, &config, &mut clipboard);
    let mut workspace = canvas.review_workspace.clone().unwrap();
    let docs = workspace.documents.clone();
    let mut stale = workspace.clone();
    workspace.rename("A custom name.PNG").unwrap();
    assert_eq!(workspace.display_name.as_deref(), Some("A_custom_name"));
    assert_eq!(workspace.documents, docs);
    assert!(stale.rename("Stale rename").is_err());
    assert!(workspace.rename("/ :").is_err());
    assert!(workspace.rename(&"x".repeat(121)).is_err());
    let restored = open_managed(&workspace.catalog_path().unwrap()).unwrap().unwrap();
    assert_eq!(restored.document_name, "A_custom_name.png");
    let text = workspace.to_json().unwrap().replace("\"display_name\":\"A_custom_name\",", "");
    let legacy = parse_catalog(workspace.root().unwrap(), text.as_bytes()).unwrap();
    assert_eq!(legacy.display_name, None);
    assert_eq!(legacy.documents, docs);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn ux030_delete_checks_ownership_extension_and_stale_catalog_before_removing_context() {
    let (mut canvas, mut margin, config, mut clipboard, root) = fixture();
    copy(&mut canvas, &mut margin, &config, &mut clipboard);
    let mut workspace = canvas.review_workspace.clone().unwrap();
    let folder = workspace.root().unwrap().to_path_buf();
    let source = root.join("source.png");
    fs::write(&source, b"original source").unwrap();
    fs::create_dir(folder.join("context")).unwrap();
    fs::write(folder.join("context/notes.txt"), b"context").unwrap();
    let stale = workspace.clone();
    workspace.rename("Renamed").unwrap();
    assert!(stale.delete_directory().is_err());
    fs::write(folder.join("workspace.id"), b"wrong-owner").unwrap();
    assert!(workspace.delete_directory().is_err());
    assert!(folder.join("context/notes.txt").is_file());
    fs::write(folder.join("workspace.id"), workspace.id.as_bytes()).unwrap();
    let mut outside = workspace.clone();
    outside.root = Some(root.clone());
    assert!(outside.delete_directory().is_err());
    workspace.delete_directory().unwrap();
    assert!(!folder.exists());
    assert_eq!(fs::read(source).unwrap(), b"original source");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn ux030_delete_rejects_redirected_descendants_before_any_removal() {
    #[cfg(windows)]
    use std::os::windows::process::CommandExt;
    let (mut canvas, mut margin, config, mut clipboard, root) = fixture();
    copy(&mut canvas, &mut margin, &config, &mut clipboard);
    let workspace = canvas.review_workspace.as_ref().unwrap();
    let folder = workspace.root().unwrap();
    let outside = root.join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("keep.txt"), b"keep").unwrap();
    let redirect = folder.join("redirect");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, &redirect).unwrap();
    #[cfg(windows)]
    assert!(
        std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&redirect)
            .arg(&outside)
            .creation_flags(0x08000000)
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(workspace.delete_directory().is_err());
    assert!(workspace.catalog_path().unwrap().is_file());
    assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"keep");
    #[cfg(windows)]
    fs::remove_dir(&redirect).unwrap();
    #[cfg(unix)]
    fs::remove_file(&redirect).unwrap();
    fs::remove_dir_all(root).unwrap();
}

pub(super) fn fixture()
-> (CanvasState, ReviewMarginState, SoulSnipConfig, ClipboardPipeline, PathBuf) {
    let root = std::env::temp_dir().join(format!(
        "soulsnip_feat011_{}_{}",
        std::process::id(),
        crate::config::unique_suffix()
    ));
    fs::create_dir_all(&root).unwrap();
    let mut canvas = CanvasState::from_color_image(ColorImage::filled([40, 30], Color32::BLUE));
    canvas.update_overview_notes("First review");
    let margin =
        ReviewMarginState { export_base_name: "Review image".into(), ..Default::default() };
    let mut config = SoulSnipConfig::default();
    config.set_destination_directory(root.join("exports"), None);
    config.set_quick_clip_mode(QuickClipMode::Files);
    config.image_optimization = ImageOptimizationPreset::Original;
    (canvas, margin, config, ClipboardPipeline::new_simulated(), root)
}

fn count_files(workspace: &ReviewWorkspace) -> usize {
    fs::read_dir(workspace.root().unwrap()).unwrap().count()
}
fn copy(
    canvas: &mut CanvasState,
    margin: &mut ReviewMarginState,
    config: &SoulSnipConfig,
    clipboard: &mut ClipboardPipeline,
) -> smart_png::QuickCopyExportReceipt {
    copy_document(canvas, margin, config, clipboard).unwrap()
}

#[test]
fn feat011_repeated_copy_overwrites_owned_documents_and_preserves_imported_source() {
    let (mut canvas, mut margin, config, mut clipboard, root) = fixture();
    let source = root.join("original.png");
    let original = canvas.export_smart_png("original.png", false).unwrap();
    fs::write(&source, &original).unwrap();
    canvas.last_saved_path = Some(source.clone());
    let first = copy(&mut canvas, &mut margin, &config, &mut clipboard);
    let file_count = count_files(canvas.review_workspace.as_ref().unwrap());
    let image_bytes = fs::read(&first.saved_png_path).unwrap();
    canvas.update_overview_notes("Updated notes on the same image");
    let second = copy(&mut canvas, &mut margin, &config, &mut clipboard);
    assert_eq!(first.saved_png_path, second.saved_png_path);
    assert_eq!(first.saved_md_path, second.saved_md_path);
    assert_eq!(count_files(canvas.review_workspace.as_ref().unwrap()), file_count);
    assert_eq!(canvas.review_workspace.as_ref().unwrap().documents.len(), 1);
    assert!(
        fs::read_to_string(second.saved_md_path.unwrap())
            .unwrap()
            .contains("Updated notes on the same image")
    );
    assert_eq!(fs::read(&first.saved_png_path).unwrap(), image_bytes);
    assert_eq!(fs::read(source).unwrap(), original);
    clipboard.latest_snapshot().verify_file_drop(2).unwrap();
}

#[test]
fn feat011_create_switch_restores_unsaved_annotations_notes_and_audio_without_cross_doc_undo() {
    let (mut canvas, mut margin, mut config, mut clipboard, _) = fixture();
    let first_ann = canvas.add_rectangle(Pos2::new(2.0, 3.0), Pos2::new(12.0, 16.0));
    canvas.voice_memos.push(
        crate::audio::VoiceMemoClip::from_pcm16(
            1,
            "Voice Memo 1",
            Some(first_ann),
            16000,
            1,
            vec![100; 1600],
        )
        .unwrap(),
    );
    let audio = canvas.voice_memos[0].mp3_bytes.clone();
    copy(&mut canvas, &mut margin, &config, &mut clipboard);
    canvas.update_overview_notes("Unsaved review one changes");
    transition(&mut canvas, &mut config, &margin.export_base_name, ReviewDocumentAction::Create)
        .unwrap();
    assert!(
        canvas.scene.annotations.is_empty()
            && canvas.overview_notes.is_empty()
            && canvas.voice_memos.is_empty()
    );
    assert!(!canvas.undo());
    canvas.add_arrow(Pos2::new(5.0, 5.0), Pos2::new(20.0, 20.0));
    canvas.update_overview_notes("Second review");
    transition(&mut canvas, &mut config, &margin.export_base_name, ReviewDocumentAction::Select(1))
        .unwrap();
    assert_eq!(canvas.overview_notes, "Unsaved review one changes");
    assert_eq!(canvas.scene.annotations.len(), 1);
    assert_eq!(canvas.scene.annotations[0].id, first_ann);
    assert_eq!(canvas.voice_memos[0].mp3_bytes, audio);
    assert_eq!(canvas.voice_memos[0].annotation_id, Some(first_ann));
    assert!(!canvas.undo());
    assert!(canvas.scene.selected_id.is_none() && canvas.active_callout_editor_id.is_none());
    transition(&mut canvas, &mut config, &margin.export_base_name, ReviewDocumentAction::Select(2))
        .unwrap();
    assert_eq!(canvas.overview_notes, "Second review");
    assert!(canvas.voice_memos.is_empty());
    assert!(matches!(
        canvas.scene.annotations[0].kind,
        crate::canvas::AnnotationKind::Arrow { .. }
    ));
}

#[test]
fn feat011_delete_restore_last_empty_and_copy_restoration_reuse_names() {
    let (mut canvas, mut margin, mut config, mut clipboard, _) = fixture();
    let first = copy(&mut canvas, &mut margin, &config, &mut clipboard);
    let image_bytes = fs::read(&first.saved_png_path).unwrap();
    let smart = canvas.review_workspace.as_ref().unwrap().active_smart_png().unwrap().0;
    transition(&mut canvas, &mut config, &margin.export_base_name, ReviewDocumentAction::Delete(1))
        .unwrap();
    assert!(canvas.review_workspace.as_ref().unwrap().active().is_none());
    assert!(!first.saved_md_path.as_ref().unwrap().exists() && !smart.exists());
    assert_eq!(fs::read(&first.saved_png_path).unwrap(), image_bytes);
    assert!(copy_document(&mut canvas, &mut margin, &config, &mut clipboard).is_err());
    assert_eq!(canvas.review_workspace.as_ref().unwrap().documents.len(), 1);
    let path = canvas.review_workspace.as_ref().unwrap().catalog_path().unwrap();
    let reopened = open_managed(&path).unwrap().unwrap();
    assert!(reopened.review_workspace.as_ref().unwrap().active().is_none());
    transition(
        &mut canvas,
        &mut config,
        &margin.export_base_name,
        ReviewDocumentAction::Restore(1),
    )
    .unwrap();
    assert_eq!(canvas.overview_notes, "First review");
    let restored = copy(&mut canvas, &mut margin, &config, &mut clipboard);
    assert_eq!(restored.saved_md_path, first.saved_md_path);
    assert_eq!(restored.saved_png_path, first.saved_png_path);
    assert!(smart.is_file());
}

#[test]
fn feat011_managed_md_image_smart_reopen_collection_and_standalone_contains_only_active_review() {
    let (mut canvas, mut margin, mut config, mut clipboard, root) = fixture();
    copy(&mut canvas, &mut margin, &config, &mut clipboard);
    transition(&mut canvas, &mut config, &margin.export_base_name, ReviewDocumentAction::Create)
        .unwrap();
    canvas.update_overview_notes("Private second review");
    let second = copy(&mut canvas, &mut margin, &config, &mut clipboard);
    let smart = canvas.review_workspace.as_ref().unwrap().active_smart_png().unwrap().0;
    for path in [second.saved_md_path.unwrap(), second.saved_png_path, smart.clone()] {
        let loaded = open_managed(&path).unwrap().unwrap();
        assert_eq!(loaded.review_workspace.as_ref().unwrap().documents.len(), 2);
        assert_eq!(loaded.overview_notes, "Private second review");
        let mut via_canvas = CanvasState::default();
        via_canvas.import_smart_png_from_file(&path).unwrap();
        assert_eq!(via_canvas.overview_notes, "Private second review");
    }
    let outside = root.join("standalone.png");
    fs::copy(smart, &outside).unwrap();
    let mut loaded = CanvasState::default();
    loaded.import_smart_png_from_file(&outside).unwrap();
    assert!(loaded.review_workspace.is_none());
    assert_eq!(loaded.overview_notes, "Private second review");
    let document = smart_png::parse_smart_png(&fs::read(outside).unwrap()).unwrap();
    assert!(!document.manifest_md.unwrap().contains("First review"));
}

#[test]
fn feat011_stale_generation_external_edits_and_lock_conflicts_preserve_active_work() {
    let (mut canvas, mut margin, mut config, mut clipboard, _) = fixture();
    let initial = copy(&mut canvas, &mut margin, &config, &mut clipboard);
    let mut stale = canvas.clone();
    canvas.update_overview_notes("Fresh writer");
    copy(&mut canvas, &mut margin, &config, &mut clipboard);
    stale.update_overview_notes("Stale writer");
    assert!(copy_document(&mut stale, &mut margin, &config, &mut clipboard).is_err());
    assert_eq!(stale.overview_notes, "Stale writer");
    assert!(
        fs::read_to_string(initial.saved_md_path.as_ref().unwrap())
            .unwrap()
            .contains("Fresh writer")
    );
    let ws = canvas.review_workspace.clone().unwrap();
    let lock = WorkspaceLock::acquire(&ws).unwrap();
    assert!(
        transition(
            &mut canvas,
            &mut config,
            &margin.export_base_name,
            ReviewDocumentAction::Create
        )
        .is_err()
    );
    drop(lock);
    fs::write(initial.saved_md_path.as_ref().unwrap(), b"External user's Markdown").unwrap();
    assert!(copy_document(&mut canvas, &mut margin, &config, &mut clipboard).is_err());
    assert_eq!(fs::read(initial.saved_md_path.unwrap()).unwrap(), b"External user's Markdown");
}

#[test]
fn feat011_catalog_corruption_path_escape_and_hostile_geometry_reject_without_live_mutation() {
    let (mut canvas, mut margin, config, mut clipboard, _) = fixture();
    copy(&mut canvas, &mut margin, &config, &mut clipboard);
    let ws = canvas.review_workspace.as_ref().unwrap();
    let root = ws.root().unwrap();
    let raw = ws.to_json().unwrap();
    assert!(
        parse_catalog(root, raw.replace("\"version\":1", "\"version\":99").as_bytes()).is_err()
    );
    assert!(
        parse_catalog(
            root,
            raw.replace("\"md_name\":\"review-1.md\"", "\"md_name\":\"../escape.md\"").as_bytes()
        )
        .is_err()
    );
    let mut hostile = ws.documents[0].metadata.clone();
    hostile.image_width = u32::MAX;
    assert!(validate_metadata(&hostile).is_err());
    let path = ws.catalog_path().unwrap();
    fs::write(&path, b"{broken").unwrap();
    let before = canvas.overview_notes.clone();
    let selected = ws.selected;
    assert!(canvas.import_smart_png_from_file(&path).is_err());
    assert_eq!(canvas.overview_notes, before);
    assert_eq!(canvas.review_workspace.as_ref().unwrap().selected, selected);
}

#[test]
fn feat011_failed_catalog_replacement_and_failed_switch_keep_edits_and_retry_backup() {
    let (mut canvas, mut margin, mut config, mut clipboard, _) = fixture();
    copy(&mut canvas, &mut margin, &config, &mut clipboard);
    canvas.update_overview_notes("Keep this unsaved edit");
    let generation = canvas.review_workspace.as_ref().unwrap().generation;
    TEST_WRITE_FAILURE.with(|fault| *fault.borrow_mut() = Some(CATALOG.into()));
    assert!(
        transition(
            &mut canvas,
            &mut config,
            &margin.export_base_name,
            ReviewDocumentAction::Create
        )
        .is_err()
    );
    assert_eq!(canvas.overview_notes, "Keep this unsaved edit");
    assert_eq!(canvas.review_workspace.as_ref().unwrap().generation, generation);
    assert_eq!(canvas.review_workspace.as_ref().unwrap().selected, Some(1));
    let retried = copy(&mut canvas, &mut margin, &config, &mut clipboard);
    assert!(
        fs::read_to_string(retried.saved_md_path.unwrap())
            .unwrap()
            .contains("Keep this unsaved edit")
    );
}

#[test]
fn feat011_artifact_failure_reports_saved_state_and_repairs_same_files_before_clipboard() {
    let (mut canvas, mut margin, config, mut clipboard, _) = fixture();
    let first = copy(&mut canvas, &mut margin, &config, &mut clipboard);
    let snapshot = clipboard.latest_snapshot();
    let count = count_files(canvas.review_workspace.as_ref().unwrap());
    canvas.update_overview_notes("Pending export retry");
    TEST_WRITE_FAILURE.with(|fault| *fault.borrow_mut() = Some("review-1.md".into()));
    let error = copy_document(&mut canvas, &mut margin, &config, &mut clipboard).unwrap_err();
    assert!(error.to_string().contains("Document saved; export failed"));
    assert_eq!(clipboard.latest_snapshot(), snapshot);
    let doc = canvas.review_workspace.as_ref().unwrap().active().unwrap();
    assert_eq!(doc.metadata.overview_notes, "Pending export retry");
    let retry = copy(&mut canvas, &mut margin, &config, &mut clipboard);
    assert_eq!(retry.saved_md_path, first.saved_md_path);
    assert_eq!(retry.saved_png_path, first.saved_png_path);
    assert_eq!(count_files(canvas.review_workspace.as_ref().unwrap()), count);
}

#[test]
fn feat011_same_size_pixel_change_requires_explicit_revision_and_preserves_other_reviews_image() {
    let (mut canvas, mut margin, mut config, mut clipboard, _) = fixture();
    let first = copy(&mut canvas, &mut margin, &config, &mut clipboard);
    let bytes = fs::read(&first.saved_png_path).unwrap();
    transition(&mut canvas, &mut config, &margin.export_base_name, ReviewDocumentAction::Create)
        .unwrap();
    canvas.paste_replace_canvas_image(ColorImage::filled([40, 30], Color32::GREEN), None);
    let count = count_files(canvas.review_workspace.as_ref().unwrap());
    assert!(copy_document(&mut canvas, &mut margin, &config, &mut clipboard).is_err());
    assert_eq!(count_files(canvas.review_workspace.as_ref().unwrap()), count);
    assert!(
        transition(
            &mut canvas,
            &mut config,
            &margin.export_base_name,
            ReviewDocumentAction::Select(1)
        )
        .is_err()
    );
    assert_eq!(canvas.review_workspace.as_ref().unwrap().selected, Some(2));
    transition(
        &mut canvas,
        &mut config,
        &margin.export_base_name,
        ReviewDocumentAction::UpdateImage,
    )
    .unwrap();
    let newer = copy(&mut canvas, &mut margin, &config, &mut clipboard);
    assert_ne!(newer.saved_png_path, first.saved_png_path);
    transition(&mut canvas, &mut config, &margin.export_base_name, ReviewDocumentAction::Select(1))
        .unwrap();
    assert_eq!(canvas.bake_redacted_image().pixels[0], Color32::BLUE);
    assert_eq!(fs::read(first.saved_png_path).unwrap(), bytes);
}

#[test]
fn feat011_redacted_catalog_and_smart_recovery_never_restore_hidden_source_pixels() {
    let (mut canvas, mut margin, mut config, mut clipboard, _) = fixture();
    canvas.add_redaction_with_mode(
        Pos2::ZERO,
        Pos2::new(10.0, 10.0),
        crate::canvas::RedactionMode::Blackout,
        8,
    );
    config.set_quick_clip_mode(QuickClipMode::SmartPng);
    let receipt = copy(&mut canvas, &mut margin, &config, &mut clipboard);
    let mut reopened = open_managed(&receipt.saved_png_path).unwrap().unwrap();
    let ids: Vec<_> = reopened.scene.annotations.iter().map(|a| a.id).collect();
    for id in ids {
        reopened.delete_annotation_by_id(id);
    }
    assert_eq!(reopened.bake_redacted_image().pixels[0], Color32::BLACK);
    let doc = smart_png::parse_smart_png(&fs::read(receipt.saved_png_path).unwrap()).unwrap();
    let recovery = smart_png::decode_color_image_from_png(
        &smart_png::decode_base64(doc.metadata.clean_png_b64.as_ref().unwrap()).unwrap(),
    )
    .unwrap();
    assert_eq!(recovery.pixels[0], Color32::BLACK);
    assert!(
        canvas.review_workspace.as_ref().unwrap().documents.iter().all(|d| d
            .metadata
            .clean_png_b64
            .is_none()
            && d.metadata.pasted_layers.is_empty())
    );
}

#[test]
fn feat011_clipboard_failure_after_disk_commit_retries_without_new_names_or_documents() {
    let (mut canvas, mut margin, config, _, _) = fixture();
    let mut clipboard = ClipboardPipeline::with_backend(ClipboardBackendKind::SimulatedFailure);
    let error = copy_document(&mut canvas, &mut margin, &config, &mut clipboard).unwrap_err();
    assert!(error.to_string().contains("Document saved; clipboard copy failed"));
    let ws = canvas.review_workspace.as_ref().unwrap();
    let smart = ws.active_smart_png().unwrap().0;
    let count = count_files(ws);
    let md = ws.owned("review-1.md").unwrap();
    assert!(md.is_file());
    let mut clipboard = ClipboardPipeline::new_simulated();
    let retry = copy(&mut canvas, &mut margin, &config, &mut clipboard);
    assert_eq!(retry.saved_md_path.unwrap(), md);
    assert_eq!(canvas.review_workspace.as_ref().unwrap().active_smart_png().unwrap().0, smart);
    assert_eq!(count_files(canvas.review_workspace.as_ref().unwrap()), count);
    assert_eq!(canvas.review_workspace.as_ref().unwrap().documents.len(), 1);
}

#[test]
fn feat011_composite_notes_remain_pending_across_switch_and_new_doc_has_its_own_output() {
    let (mut canvas, mut margin, mut config, mut clipboard, _) = fixture();
    config.composite_export = true;
    let first = copy(&mut canvas, &mut margin, &config, &mut clipboard);
    transition(&mut canvas, &mut config, &margin.export_base_name, ReviewDocumentAction::Create)
        .unwrap();
    canvas.update_overview_notes("Second composite notes");
    assert!(canvas.review_workspace.as_ref().unwrap().image_update_needed(&canvas, &config));
    transition(&mut canvas, &mut config, &margin.export_base_name, ReviewDocumentAction::Select(1))
        .unwrap();
    transition(&mut canvas, &mut config, &margin.export_base_name, ReviewDocumentAction::Select(2))
        .unwrap();
    assert_eq!(canvas.overview_notes, "Second composite notes");
    assert!(copy_document(&mut canvas, &mut margin, &config, &mut clipboard).is_err());
    transition(
        &mut canvas,
        &mut config,
        &margin.export_base_name,
        ReviewDocumentAction::UpdateImage,
    )
    .unwrap();
    let second = copy(&mut canvas, &mut margin, &config, &mut clipboard);
    assert_ne!(first.saved_png_path, second.saved_png_path);
}

#[test]
fn feat011_prompt_only_persists_same_markdown_and_unique_prior_image_frame_after_mode_switch() {
    let (mut canvas, mut margin, mut config, mut clipboard, _) = fixture();
    let first = copy(&mut canvas, &mut margin, &config, &mut clipboard);
    let reference = canvas.review_workspace.as_ref().unwrap().prompt_identity(&canvas).unwrap();
    let image_bytes = fs::read(&first.saved_png_path).unwrap();
    let count = count_files(canvas.review_workspace.as_ref().unwrap());
    config.set_quick_clip_mode(QuickClipMode::SmartPng);
    canvas.update_overview_notes("Notes-only durable change");
    smart_png::ExportCoordinator::copy_prompt_only(
        &mut canvas,
        &mut margin,
        &mut clipboard,
        &config,
    )
    .unwrap();
    let text = clipboard.read_plain_text().unwrap();
    assert!(text.contains(reference.image_path.file_name().unwrap().to_str().unwrap()));
    assert!(
        fs::read_to_string(first.saved_md_path.unwrap())
            .unwrap()
            .contains("Notes-only durable change")
    );
    assert_eq!(fs::read(&first.saved_png_path).unwrap(), image_bytes);
    assert_eq!(count_files(canvas.review_workspace.as_ref().unwrap()), count);
    clipboard
        .latest_snapshot()
        .verify_for_mode(crate::config::QuickSnipClipboardMode::Path)
        .unwrap();
    let (mut other, mut other_margin, other_config, mut other_clipboard, _) = fixture();
    let different = copy(&mut other, &mut other_margin, &other_config, &mut other_clipboard);
    assert_ne!(first.saved_png_path.file_name(), different.saved_png_path.file_name());
}
#[test]
fn feat011_catalog_writer_reader_share_byte_limit_and_revision_dimensions() {
    let (mut canvas, mut margin, config, mut clipboard, _) = fixture();
    copy(&mut canvas, &mut margin, &config, &mut clipboard);
    let mut workspace = canvas.review_workspace.clone().unwrap();
    workspace.documents[0].markdown.pending = Some(vec![b'x'; 10 * 1024 * 1024]);
    let accepted = workspace.to_json().unwrap();
    let parsed = parse_catalog(workspace.root().unwrap(), accepted.as_bytes()).unwrap();
    assert_eq!(parsed.documents[0].markdown.pending.as_ref().unwrap().len(), 10 * 1024 * 1024);
    workspace.documents[0].markdown.pending = Some(vec![b'x'; 13 * 1024 * 1024]);
    let above_smart_limit = workspace.to_json().unwrap();
    assert!(above_smart_limit.len() > smart_png::MAX_STATE_DECOMPRESSED_BYTES);
    assert!(smart_png::parse_json_value(&above_smart_limit).is_err());
    assert!(parse_catalog(workspace.root().unwrap(), above_smart_limit.as_bytes()).is_ok());
    assert!(validate_catalog_size(MAX_CATALOG_BYTES).is_ok());
    assert!(validate_catalog_size(MAX_CATALOG_BYTES + 1).is_err());
    assert!(validate_revision_dimensions([1024, 32768], [1024, 32768]).is_ok());
    assert!(validate_revision_dimensions([1024, 32768], [1304, 32768]).is_err());
    assert!(validate_revision_dimensions([32769, 1], [1600, 1]).is_err());
}

#[test]
fn feat011_explicit_image_update_rejects_old_prompt_identity_until_new_image_copy() {
    let (mut canvas, mut margin, mut config, mut clipboard, _) = fixture();
    copy(&mut canvas, &mut margin, &config, &mut clipboard);
    let old_reference = canvas.review_workspace.as_ref().unwrap().prompt_identity(&canvas).unwrap();
    canvas.paste_replace_canvas_image(ColorImage::filled([20, 15], Color32::GREEN), None);
    transition(
        &mut canvas,
        &mut config,
        &margin.export_base_name,
        ReviewDocumentAction::UpdateImage,
    )
    .unwrap();
    assert!(canvas.review_workspace.as_ref().unwrap().prompt_identity(&canvas).is_err());
    save_document(&mut canvas, &mut margin, &config, &mut clipboard).unwrap();
    assert!(
        smart_png::ExportCoordinator::copy_prompt_only(
            &mut canvas,
            &mut margin,
            &mut clipboard,
            &config
        )
        .is_err()
    );
    let uploaded = copy(&mut canvas, &mut margin, &config, &mut clipboard);
    let reference = canvas.review_workspace.as_ref().unwrap().prompt_identity(&canvas).unwrap();
    assert_ne!(reference.image_path, old_reference.image_path);
    assert_eq!(reference.image_path.file_name(), uploaded.saved_png_path.file_name());
    assert_eq!(reference.dimensions, [20, 15]);
}

#[test]
fn feat011_stale_workspace_has_explicit_preserve_and_discard_reload_paths() {
    let (mut canvas, mut margin, mut config, mut clipboard, _) = fixture();
    copy(&mut canvas, &mut margin, &config, &mut clipboard);
    let mut stale = canvas.clone();
    canvas.update_overview_notes("Other writer's saved notes");
    copy(&mut canvas, &mut margin, &config, &mut clipboard);
    stale.update_overview_notes("My unsaved conflict notes");
    let original = stale.review_workspace.as_ref().unwrap().catalog_path().unwrap();
    let original_bytes = fs::read(&original).unwrap();
    let mut discard = stale.clone();
    transition(
        &mut stale,
        &mut config,
        &margin.export_base_name,
        ReviewDocumentAction::PreserveCopy,
    )
    .unwrap();
    assert_ne!(stale.review_workspace.as_ref().unwrap().catalog_path().unwrap(), original);
    assert_eq!(stale.overview_notes, "My unsaved conflict notes");
    assert_eq!(fs::read(&original).unwrap(), original_bytes);
    transition(
        &mut discard,
        &mut config,
        &margin.export_base_name,
        ReviewDocumentAction::ReloadSaved,
    )
    .unwrap();
    assert_eq!(discard.overview_notes, "Other writer's saved notes");
    assert!(!discard.undo());
}

#[test]
fn feat011_previous_catalog_recovery_is_explicit_preserves_damage_and_rejects_new_versions() {
    let (mut canvas, mut margin, config, mut clipboard, _) = fixture();
    copy(&mut canvas, &mut margin, &config, &mut clipboard);
    let workspace = canvas.review_workspace.as_ref().unwrap();
    let catalog = workspace.catalog_path().unwrap();
    let valid = fs::read(&catalog).unwrap();
    fs::write(&catalog, b"{damaged").unwrap();
    assert!(open_managed(&catalog).is_err());
    assert_eq!(fs::read(&catalog).unwrap(), b"{damaged");
    assert!(previous_recovery_available(&catalog));
    let recovered = recover_previous(&catalog).unwrap();
    assert_eq!(recovered.overview_notes, "First review");
    assert!(
        fs::read_dir(workspace.root().unwrap())
            .unwrap()
            .filter_map(Result::ok)
            .any(|entry| entry.file_name().to_string_lossy().starts_with("catalog.damaged-"))
    );
    fs::remove_file(&catalog).unwrap();
    assert!(previous_recovery_available(&catalog));
    recover_previous(&catalog).unwrap();
    let newer = String::from_utf8(valid).unwrap().replace("\"version\":1", "\"version\":2");
    fs::write(&catalog, newer.as_bytes()).unwrap();
    assert!(!previous_recovery_available(&catalog));
    assert!(recover_previous(&catalog).is_err());
    assert_eq!(fs::read(&catalog).unwrap(), newer.as_bytes());
}

#[test]
fn feat011_failed_initial_catalog_write_retries_reserved_folder_and_cached_image_geometry() {
    let (mut canvas, mut margin, config, mut clipboard, _) = fixture();
    TEST_WRITE_FAILURE.with(|fault| *fault.borrow_mut() = Some(CATALOG.into()));
    assert!(copy_document(&mut canvas, &mut margin, &config, &mut clipboard).is_err());
    let workspace = canvas.review_workspace.as_ref().unwrap();
    let path = workspace.catalog_path().unwrap();
    let id = workspace.id.clone();
    let root = workspace.root().unwrap().to_path_buf();
    copy(&mut canvas, &mut margin, &config, &mut clipboard);
    let workspace = canvas.review_workspace.as_ref().unwrap();
    assert_eq!(workspace.catalog_path().unwrap(), path);
    assert_eq!(workspace.id, id);
    assert_eq!(fs::read_dir(root.parent().unwrap()).unwrap().count(), 1);
    let mut parsed = parse_catalog(&root, &fs::read(&path).unwrap()).unwrap();
    for id in 2..=128 {
        let mut doc = parsed.documents[0].clone();
        doc.id = id;
        doc.title = format!("Review {id}");
        doc.metadata.document_name = doc.smart_png_name();
        parsed.documents.push(doc);
    }
    let loaded = parse_catalog(&root, parsed.to_json().unwrap().as_bytes()).unwrap();
    assert_eq!(loaded.documents.len(), 128);
    assert_eq!(loaded.images.len(), 1);
    assert_eq!(loaded.images[0].source_dimensions, [40, 30]);
}
#[test]
fn feat011_inner_metadata_reader_limits_reject_save_without_advancing_catalog() {
    let (mut canvas, mut margin, mut config, mut clipboard, _) = fixture();
    copy(&mut canvas, &mut margin, &config, &mut clipboard);
    let workspace = canvas.review_workspace.as_ref().unwrap();
    let path = workspace.catalog_path().unwrap();
    let previous = workspace.owned(PREVIOUS).unwrap();
    let catalog_bytes = fs::read(&path).unwrap();
    let backup_bytes = fs::read(&previous).unwrap();
    let generation = workspace.generation;
    canvas.update_overview_notes("x".repeat(smart_png::MAX_STATE_DECOMPRESSED_BYTES + 1));
    let history = canvas.history.clone();
    assert!(persist_edits(&mut canvas, &config).is_err());
    assert!(
        transition(
            &mut canvas,
            &mut config,
            &margin.export_base_name,
            ReviewDocumentAction::Create
        )
        .is_err()
    );
    assert_eq!(canvas.overview_notes.len(), smart_png::MAX_STATE_DECOMPRESSED_BYTES + 1);
    assert_eq!(canvas.history, history);
    assert_eq!(canvas.review_workspace.as_ref().unwrap().selected, Some(1));
    assert_eq!(canvas.review_workspace.as_ref().unwrap().generation, generation);
    assert_eq!(fs::read(&path).unwrap(), catalog_bytes);
    assert_eq!(fs::read(previous).unwrap(), backup_bytes);
    assert_eq!(open_managed(&path).unwrap().unwrap().overview_notes, "First review");

    let mut forged = canvas.review_workspace.clone().unwrap();
    forged.images[0].presentation = Some(format!(
        "{{\"overview_notes\":\"{}\"}}",
        "x".repeat(smart_png::MAX_STATE_DECOMPRESSED_BYTES + 1)
    ));
    assert!(forged.commit().is_err());
    // Reader node limits apply to nested presentation JSON too, even below its byte limit.
    let valid = forged.documents[0].metadata.to_json_string();
    forged.images[0].presentation = Some(format!(
        "{},\"extra\":[{}null]}}",
        valid.trim_end_matches('}'),
        "null,".repeat(100_000)
    ));
    assert!(forged.commit().is_err());
    assert_eq!(fs::read(path).unwrap(), catalog_bytes);
}

#[test]
fn feat011_obsolete_or_deleted_image_revision_open_rejects_without_live_mutation() {
    let (mut canvas, mut margin, mut config, mut clipboard, _) = fixture();
    let original = copy(&mut canvas, &mut margin, &config, &mut clipboard);
    let old_source = {
        let workspace = canvas.review_workspace.as_ref().unwrap();
        workspace.owned(&workspace.images[0].source_name()).unwrap()
    };
    canvas.paste_replace_canvas_image(ColorImage::filled([40, 30], Color32::GREEN), None);
    transition(
        &mut canvas,
        &mut config,
        &margin.export_base_name,
        ReviewDocumentAction::UpdateImage,
    )
    .unwrap();
    let current = copy(&mut canvas, &mut margin, &config, &mut clipboard);
    let before = canvas.clone();
    let path = canvas.review_workspace.as_ref().unwrap().catalog_path().unwrap();
    let catalog_bytes = fs::read(&path).unwrap();
    for obsolete in [&original.saved_png_path, &old_source] {
        assert!(canvas.import_smart_png_from_file(obsolete).is_err());
        assert_eq!(canvas.review_workspace, before.review_workspace);
        assert_eq!(canvas.bake_redacted_image(), before.bake_redacted_image());
        assert_eq!(canvas.history, before.history);
    }
    let mut invalid = canvas.review_workspace.clone().unwrap();
    invalid.selected = None;
    assert!(invalid.commit().is_err());
    assert_eq!(fs::read(&path).unwrap(), catalog_bytes);
    assert_eq!(
        open_managed(&path).unwrap().unwrap().review_workspace.as_ref().unwrap().selected,
        Some(1)
    );
    transition(&mut canvas, &mut config, &margin.export_base_name, ReviewDocumentAction::Delete(1))
        .unwrap();
    assert!(open_managed(&current.saved_png_path).is_err());
    assert!(
        open_managed(&path).unwrap().unwrap().review_workspace.as_ref().unwrap().active().is_none()
    );
}

#[test]
fn feat011_failed_publication_keeps_new_image_prompt_blocked_until_successful_copy() {
    let (mut canvas, mut margin, mut config, mut clipboard, _) = fixture();
    copy(&mut canvas, &mut margin, &config, &mut clipboard);
    let old_reference = margin.last_export_identity.clone().unwrap();
    canvas.paste_replace_canvas_image(ColorImage::filled([20, 15], Color32::GREEN), None);
    transition(
        &mut canvas,
        &mut config,
        &margin.export_base_name,
        ReviewDocumentAction::UpdateImage,
    )
    .unwrap();
    let expected_documents = canvas.review_workspace.as_ref().unwrap().documents.len();
    let mut failing = ClipboardPipeline::with_backend(ClipboardBackendKind::SimulatedFailure);
    let error = copy_document(&mut canvas, &mut margin, &config, &mut failing).unwrap_err();
    assert!(error.to_string().contains("Document saved; clipboard copy failed"));
    assert!(canvas.review_workspace.as_ref().unwrap().active().unwrap().require_image_copy);
    assert!(canvas.review_workspace.as_ref().unwrap().active_smart_png().unwrap().0.is_file());
    assert!(margin.last_export_identity.is_none());
    assert!(
        smart_png::ExportCoordinator::copy_prompt_only(
            &mut canvas,
            &mut margin,
            &mut clipboard,
            &config
        )
        .is_err()
    );
    let path = canvas.review_workspace.as_ref().unwrap().catalog_path().unwrap();
    let mut reopened = open_managed(&path).unwrap().unwrap();
    assert!(
        smart_png::ExportCoordinator::copy_prompt_only(
            &mut reopened,
            &mut margin,
            &mut clipboard,
            &config
        )
        .is_err()
    );
    let files = count_files(canvas.review_workspace.as_ref().unwrap());
    let successful = copy(&mut canvas, &mut margin, &config, &mut clipboard);
    assert_eq!(count_files(canvas.review_workspace.as_ref().unwrap()), files);
    assert_eq!(canvas.review_workspace.as_ref().unwrap().documents.len(), expected_documents);
    assert!(!canvas.review_workspace.as_ref().unwrap().active().unwrap().require_image_copy);
    let reference = margin.last_export_identity.as_ref().unwrap();
    assert_ne!(reference.image_path, old_reference.image_path);
    assert_eq!(reference.image_path.file_name(), successful.saved_png_path.file_name());
    smart_png::ExportCoordinator::copy_prompt_only(
        &mut canvas,
        &mut margin,
        &mut clipboard,
        &config,
    )
    .unwrap();
    assert!(
        clipboard
            .read_plain_text()
            .unwrap()
            .contains(successful.saved_png_path.file_name().unwrap().to_str().unwrap())
    );
}
#[test]
fn ux027_select_round_trips_retain_inspection_view_and_reset_transients() {
    let (mut canvas, mut margin, mut config, mut clipboard, _) = fixture();
    canvas.add_rectangle(Pos2::new(2.0, 2.0), Pos2::new(12.0, 12.0));
    copy(&mut canvas, &mut margin, &config, &mut clipboard);
    transition(&mut canvas, &mut config, &margin.export_base_name, ReviewDocumentAction::Create)
        .unwrap();
    canvas.add_arrow(Pos2::new(3.0, 3.0), Pos2::new(15.0, 15.0));
    canvas.update_overview_notes("Second review");
    for (target, zoom, pan) in [
        (1, 2.75, egui::vec2(84.0, -37.0)),
        (2, 0.65, egui::vec2(-19.0, 46.0)),
        (1, 1.85, egui::vec2(21.0, 33.0)),
    ] {
        let rect = egui::Rect::from_min_size(Pos2::new(80.0, 50.0), egui::vec2(900.0, 640.0));
        canvas.viewport.zoom = zoom;
        canvas.viewport.pan_offset = pan;
        canvas.viewport.last_viewport_rect = Some(rect);
        canvas.viewport.last_cursor_doc_pos = Some(Pos2::new(7.0, 8.0));
        let id = canvas.scene.annotations[0].id;
        canvas.scene.selected_id = Some(id);
        canvas.scene.selected_ids.insert(id);
        canvas.scene.hovered_id = Some(id);
        canvas.selection_rect_doc =
            Some(egui::Rect::from_min_max(Pos2::ZERO, Pos2::new(10.0, 10.0)));
        canvas.active_callout_editor_id = Some(id);
        transition(
            &mut canvas,
            &mut config,
            &margin.export_base_name,
            ReviewDocumentAction::Select(target),
        )
        .unwrap();
        assert_eq!(canvas.viewport.zoom, zoom);
        assert_eq!(canvas.viewport.pan_offset, pan);
        assert_eq!(canvas.viewport.last_viewport_rect, Some(rect));
        assert_eq!(canvas.viewport.last_cursor_doc_pos, None);
        assert!(
            canvas.scene.selected_id.is_none()
                && canvas.scene.selected_ids.is_empty()
                && canvas.scene.hovered_id.is_none()
        );
        assert!(
            canvas.selection_rect_doc.is_none()
                && canvas.active_callout_editor_id.is_none()
                && canvas.drag_mode.is_none()
        );
        assert_eq!(canvas.history.undo_count(), 0);
        assert_eq!(canvas.history.redo_count(), 0);
        assert_eq!(
            canvas.overview_notes,
            if target == 1 { "First review" } else { "Second review" }
        );
    }
}

#[test]
fn ux027_select_different_image_dimensions_preserves_only_inspection_fields() {
    let (mut canvas, mut margin, mut config, mut clipboard, _) = fixture();
    copy(&mut canvas, &mut margin, &config, &mut clipboard);
    transition(&mut canvas, &mut config, &margin.export_base_name, ReviewDocumentAction::Create)
        .unwrap();
    canvas.paste_replace_canvas_image(ColorImage::filled([120, 90], Color32::GREEN), None);
    transition(
        &mut canvas,
        &mut config,
        &margin.export_base_name,
        ReviewDocumentAction::UpdateImage,
    )
    .unwrap();
    canvas.viewport.zoom = 3.25;
    canvas.viewport.pan_offset = egui::vec2(-55.0, 72.0);
    canvas.viewport.last_viewport_rect = None;
    for (target, size) in [(1, [40, 30]), (2, [120, 90])] {
        transition(
            &mut canvas,
            &mut config,
            &margin.export_base_name,
            ReviewDocumentAction::Select(target),
        )
        .unwrap();
        assert_eq!(canvas.viewport.zoom, 3.25);
        assert_eq!(canvas.viewport.pan_offset, egui::vec2(-55.0, 72.0));
        assert_eq!(canvas.viewport.last_viewport_rect, None);
        assert_eq!(canvas.viewport.image_size, egui::vec2(size[0] as f32, size[1] as f32));
        assert_eq!(canvas.bake_redacted_image().size, size);
    }
}

#[test]
fn ux027_failed_select_keeps_live_view_and_unsaved_review_unchanged() {
    let (mut canvas, mut margin, mut config, mut clipboard, _) = fixture();
    copy(&mut canvas, &mut margin, &config, &mut clipboard);
    transition(&mut canvas, &mut config, &margin.export_base_name, ReviewDocumentAction::Create)
        .unwrap();
    canvas.update_overview_notes("Keep unsaved review two");
    canvas.viewport.zoom = 2.35;
    canvas.viewport.pan_offset = egui::vec2(67.0, -29.0);
    canvas.viewport.last_viewport_rect =
        Some(egui::Rect::from_min_size(Pos2::new(20.0, 30.0), egui::vec2(700.0, 500.0)));
    canvas.viewport.last_cursor_doc_pos = Some(Pos2::new(4.0, 6.0));
    let viewport = canvas.viewport.clone();
    let history = canvas.history.clone();
    assert!(
        transition(
            &mut canvas,
            &mut config,
            &margin.export_base_name,
            ReviewDocumentAction::Select(99)
        )
        .is_err()
    );
    assert_eq!(canvas.viewport, viewport);
    TEST_WRITE_FAILURE.with(|fault| *fault.borrow_mut() = Some(CATALOG.into()));
    assert!(
        transition(
            &mut canvas,
            &mut config,
            &margin.export_base_name,
            ReviewDocumentAction::Select(1)
        )
        .is_err()
    );
    assert_eq!(canvas.viewport, viewport);
    assert_eq!(canvas.history, history);
    assert_eq!(canvas.overview_notes, "Keep unsaved review two");
    assert_eq!(canvas.review_workspace.as_ref().unwrap().selected, Some(2));
}

#[test]
fn ux027_retained_view_is_transient_and_managed_reopen_defaults_stay_normalized() {
    let (mut canvas, mut margin, mut config, mut clipboard, _) = fixture();
    copy(&mut canvas, &mut margin, &config, &mut clipboard);
    transition(&mut canvas, &mut config, &margin.export_base_name, ReviewDocumentAction::Create)
        .unwrap();
    canvas.viewport.zoom = 4.25;
    canvas.viewport.pan_offset = egui::vec2(92.0, -63.0);
    canvas.viewport.last_viewport_rect =
        Some(egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0)));
    transition(&mut canvas, &mut config, &margin.export_base_name, ReviewDocumentAction::Select(1))
        .unwrap();
    assert_eq!(canvas.viewport.zoom, 4.25);
    let workspace = canvas.review_workspace.as_ref().unwrap();
    for document in &workspace.documents {
        assert_eq!(document.metadata.zoom, 1.0);
        assert_eq!(document.metadata.pan_offset, [0.0, 0.0]);
    }
    let reopened = open_managed(&workspace.catalog_path().unwrap()).unwrap().unwrap();
    assert_eq!(reopened.viewport.zoom, 1.0);
    assert_eq!(reopened.viewport.pan_offset, egui::Vec2::ZERO);
    assert_eq!(reopened.viewport.last_viewport_rect, None);
}
#[test]
fn ux027_create_retains_inspection_view_blanks_review_and_preserves_prior_edits_on_failure() {
    let (mut canvas, mut margin, mut config, mut clipboard, _) = fixture();
    let annotation = canvas.add_rectangle(Pos2::new(2.0, 2.0), Pos2::new(12.0, 12.0));
    copy(&mut canvas, &mut margin, &config, &mut clipboard);
    canvas.update_overview_notes("Keep these prior review notes");
    canvas.update_annotation_comment(annotation, "Keep this prior comment");
    canvas.viewport.zoom = 2.65;
    canvas.viewport.pan_offset = egui::vec2(81.0, -42.0);
    canvas.viewport.last_viewport_rect =
        Some(egui::Rect::from_min_size(Pos2::new(40.0, 30.0), egui::vec2(900.0, 650.0)));
    canvas.viewport.last_cursor_doc_pos = Some(Pos2::new(7.0, 9.0));
    canvas.scene.selected_id = Some(annotation);
    canvas.scene.selected_ids.insert(annotation);
    canvas.selection_rect_doc = Some(egui::Rect::from_min_max(Pos2::ZERO, Pos2::new(15.0, 15.0)));
    let viewport = canvas.viewport.clone();
    let history = canvas.history.clone();
    let image = canvas.bake_redacted_image();
    TEST_WRITE_FAILURE.with(|fault| *fault.borrow_mut() = Some(CATALOG.into()));
    assert!(
        transition(
            &mut canvas,
            &mut config,
            &margin.export_base_name,
            ReviewDocumentAction::Create
        )
        .is_err()
    );
    assert_eq!(canvas.viewport, viewport);
    assert_eq!(canvas.history, history);
    assert_eq!(canvas.scene.selected_id, Some(annotation));
    assert_eq!(canvas.review_workspace.as_ref().unwrap().selected, Some(1));
    assert_eq!(canvas.overview_notes, "Keep these prior review notes");

    transition(&mut canvas, &mut config, &margin.export_base_name, ReviewDocumentAction::Create)
        .unwrap();
    assert_eq!(canvas.viewport.zoom, viewport.zoom);
    assert_eq!(canvas.viewport.pan_offset, viewport.pan_offset);
    assert_eq!(canvas.viewport.last_viewport_rect, viewport.last_viewport_rect);
    assert_eq!(canvas.viewport.image_size, egui::vec2(image.size[0] as f32, image.size[1] as f32));
    assert_eq!(canvas.bake_redacted_image(), image);
    assert!(
        canvas.scene.annotations.is_empty()
            && canvas.overview_notes.is_empty()
            && canvas.voice_memos.is_empty()
    );
    assert!(canvas.scene.selected_id.is_none() && canvas.scene.selected_ids.is_empty());
    assert!(
        canvas.viewport.last_cursor_doc_pos.is_none()
            && canvas.selection_rect_doc.is_none()
            && canvas.drag_mode.is_none()
    );
    assert_eq!(canvas.history.undo_count(), 0);
    assert_eq!(canvas.history.redo_count(), 0);
    let workspace = canvas.review_workspace.as_ref().unwrap();
    assert_eq!(workspace.selected, Some(2));
    assert_eq!(workspace.documents.len(), 2);
    assert!(
        workspace
            .documents
            .iter()
            .all(|doc| doc.metadata.zoom == 1.0 && doc.metadata.pan_offset == [0.0, 0.0])
    );
    let mut reopened = open_managed(&workspace.catalog_path().unwrap()).unwrap().unwrap();
    transition(
        &mut reopened,
        &mut config,
        &margin.export_base_name,
        ReviewDocumentAction::Select(1),
    )
    .unwrap();
    assert_eq!(reopened.overview_notes, "Keep these prior review notes");
    assert_eq!(reopened.scene.annotations[0].comment, "Keep this prior comment");
    assert_eq!(reopened.bake_redacted_image(), image);
}
