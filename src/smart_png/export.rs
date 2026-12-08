//! High-level export coordination for Smart PNG, flat PNG, Markdown manifests, and quick copy.

use std::path::Path;

use super::{
    SmartPngContainerReceipt, SmartPngError, decode_color_image_from_png,
    encode_color_image_to_png, ensure_standard_png_filename, inspect_smart_png_container,
    validate_standard_png_filename,
};
use crate::canvas::CanvasState;

/// Renders Markdown links for clean and annotated exports, collapsing them to one Smart PNG link
/// when both resolve to the same target file path.
pub fn render_markdown_manifest_links(final_clean: &str, final_annotated: &str) -> Vec<String> {
    let norm_clean = normalize_path_for_comparison(final_clean);
    let norm_annotated = normalize_path_for_comparison(final_annotated);
    let annotated_name =
        Path::new(final_annotated).file_name().and_then(|n| n.to_str()).unwrap_or(final_annotated);
    let annotated_name = crate::manifest::safe_markdown_title(annotated_name);
    let annotated_destination = crate::manifest::encode_markdown_link_destination(final_annotated);

    if norm_clean == norm_annotated {
        vec![format!("- **Smart PNG**: [{annotated_name}]({annotated_destination})")]
    } else {
        let clean_name =
            Path::new(final_clean).file_name().and_then(|n| n.to_str()).unwrap_or(final_clean);
        let clean_name = crate::manifest::safe_markdown_title(clean_name);
        let clean_destination = crate::manifest::encode_markdown_link_destination(final_clean);
        vec![
            format!("- **Clean Screenshot**: [{clean_name}]({clean_destination})"),
            format!("- **Annotated View**: [{annotated_name}]({annotated_destination})"),
        ]
    }
}

fn normalize_path_for_comparison(p: &str) -> String {
    #[cfg(windows)]
    {
        p.trim().replace('\\', "/").to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        p.to_owned()
    }
}

/// Helper to build a structured AI Markdown manifest for a `CanvasState` and target file path.
pub fn build_smart_png_manifest(canvas: &CanvasState, target_png_path: &str) -> String {
    let config = crate::manifest::ManifestExportConfig::for_target_png(target_png_path);
    crate::manifest::build_structured_markdown_manifest(canvas, &config).markdown
}

/// Verification receipt emitted when executing the 1-click Quick Copy / Export action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuickCopyExportReceipt {
    pub export_base_name: String,
    pub saved_png_path: std::path::PathBuf,
    pub saved_md_path: Option<std::path::PathBuf>,
    pub clip_mode: crate::config::QuickClipMode,
    pub composite_export: bool,
    pub image_optimization: crate::config::ImageOptimizationPreset,
    pub exported_dimensions: [usize; 2],
    pub clipboard_receipt: Option<crate::clipboard::ClipboardReceipt>,
}

/// Per-tab successful image identity used by notes-only followups. Notes are deliberately excluded.
#[derive(Clone, Debug, PartialEq)]
pub struct ReviewExportIdentity {
    pub image_path: std::path::PathBuf,
    pub dimensions: [usize; 2],
    pub source_png: Vec<u8>,
    pub coordinate_scale: [f32; 2],
}

pub(crate) fn manifest_canvas_for_image(
    canvas: &CanvasState,
    dimensions: [usize; 2],
    scale: [f32; 2],
) -> CanvasState {
    use crate::canvas::AnnotationKind;
    let mut view = canvas.clone();
    let point = |p: egui::Pos2| egui::pos2(p.x * scale[0], p.y * scale[1]);
    let rect = |r: egui::Rect| egui::Rect::from_min_max(point(r.min), point(r.max));
    for item in &mut view.scene.annotations {
        match &mut item.kind {
            AnnotationKind::Rectangle { rect: r }
            | AnnotationKind::Ellipse { rect: r }
            | AnnotationKind::Redaction { rect: r, .. } => *r = rect(*r),
            AnnotationKind::TextCallout { rect: r, leader_target, .. } => {
                *r = rect(*r);
                *leader_target = leader_target.map(point);
            }
            AnnotationKind::Line { start, end } | AnnotationKind::Arrow { start, end } => {
                *start = point(*start);
                *end = point(*end);
            }
            AnnotationKind::PointOfInterest { position, .. }
            | AnnotationKind::StepSequence { position, .. }
            | AnnotationKind::StatusStamp { position, .. } => *position = point(*position),
        }
    }
    for layer in &mut view.raster.pasted_layers {
        layer.rect = rect(layer.rect);
    }
    for target in &mut view.scene.flattened_image_targets {
        target.rect = rect(target.rect);
    }
    view.viewport.image_size = egui::vec2(dimensions[0] as f32, dimensions[1] as f32);
    view
}

/// Single cohesive Rule Authority for document export, Markdown manifest generation, and 1-Click Quick Copy.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExportCoordinator;

pub(super) fn configured_save_filename(file_name: &str) -> String {
    let basename = crate::config::sanitize_filename_component(file_name);
    ensure_standard_png_filename(if basename.is_empty() { "capture" } else { &basename })
}

impl ExportCoordinator {
    pub fn save_review_document(
        canvas: &mut CanvasState,
        margin: &mut crate::review_margin::ReviewMarginState,
        config: &crate::config::SoulSnipConfig,
        clipboard: &mut crate::clipboard::ClipboardPipeline,
    ) -> Result<QuickCopyExportReceipt, SmartPngError> {
        crate::review_documents::save_document(canvas, margin, config, clipboard)
    }
    pub fn copy_prompt_only(
        canvas: &mut CanvasState,
        review_margin: &mut crate::review_margin::ReviewMarginState,
        clipboard: &mut crate::clipboard::ClipboardPipeline,
        config: &crate::config::SoulSnipConfig,
    ) -> Result<crate::clipboard::ClipboardReceipt, SmartPngError> {
        let mut aligned = canvas.clone();
        aligned.sync_auto_canvas_bounds();
        aligned.ensure_document_resolution_image();
        let source = aligned.bake_redacted_image();
        let source_png = encode_color_image_to_png(&source)?;
        let identity = if let Some(workspace) = &canvas.review_workspace {
            workspace.prompt_identity(canvas)?
        } else if let Some(identity) = &review_margin.last_export_identity {
            identity.clone()
        } else if let Some(path) = &canvas.last_saved_path {
            let bytes = std::fs::read(path).map_err(|_| {
                SmartPngError::IoError(
                    "Export this tab's image first, then copy the prompt.".into(),
                )
            })?;
            if decode_color_image_from_png(&bytes)? != source {
                return Err(SmartPngError::IoError("The image changed since it was saved. Export the current image before copying its prompt.".into()));
            }
            ReviewExportIdentity {
                image_path: path.clone(),
                dimensions: source.size,
                source_png: source_png.clone(),
                coordinate_scale: [1.0, 1.0],
            }
        } else {
            return Err(SmartPngError::IoError(
                "Export this tab's image first, then copy the prompt.".into(),
            ));
        };
        if identity.source_png != source_png {
            return Err(SmartPngError::IoError("The image changed since its last export. Export the current image before copying its prompt.".into()));
        }
        let mut view =
            manifest_canvas_for_image(&aligned, identity.dimensions, identity.coordinate_scale);
        let filename = identity.image_path.file_name().unwrap_or_default().to_string_lossy();
        view.document_name = filename.to_string();
        let manifest_config = crate::manifest::ManifestExportConfig::for_target_png(&filename);
        let manifest = crate::manifest::build_structured_markdown_manifest(&view, &manifest_config);
        let text = format!(
            "Refer to image {} ({}x{} px) for the following.\n\n{}",
            crate::manifest::safe_markdown_title(&filename),
            identity.dimensions[0],
            identity.dimensions[1],
            manifest.markdown
        );
        crate::review_documents::persist_prompt_notes(
            canvas,
            config,
            &review_margin.export_base_name,
            &identity,
            &text,
        )?;
        let receipt = clipboard.copy_plain_text(&text).map_err(|error| {
            SmartPngError::IoError(format!("Document saved; clipboard copy failed: {error}"))
        })?;
        review_margin.last_copied_prompt_bundle = Some(text);
        Ok(receipt)
    }
    /// Exports `canvas` to a self-contained `.png` file on disk,
    /// updating `last_saved_smart_png`, `last_saved_path`, `history.mark_saved()`, and `is_dirty = false`.
    pub fn export_smart_png_to_file(
        canvas: &mut CanvasState,
        png_path: &Path,
        sanitize_for_sharing: bool,
    ) -> Result<SmartPngContainerReceipt, SmartPngError> {
        validate_standard_png_filename(png_path)?;
        canvas.sync_auto_canvas_bounds();
        let doc_name = png_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&canvas.document_name)
            .to_owned();
        let bytes = canvas.export_smart_png(&doc_name, sanitize_for_sharing)?;
        let receipt = inspect_smart_png_container(&bytes)?;
        if let Some(parent) = png_path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).map_err(|e| SmartPngError::IoError(e.to_string()))?;
        }
        std::fs::write(png_path, &bytes).map_err(|e| SmartPngError::IoError(e.to_string()))?;
        canvas.document_name = ensure_standard_png_filename(&doc_name);
        canvas.last_saved_smart_png = Some(bytes);
        canvas.last_saved_path = Some(crate::config::strip_verbatim_prefix(png_path));
        canvas.history.mark_saved();
        canvas.is_dirty = false;
        Ok(receipt)
    }

    /// Exports the structured AI Markdown manifest in memory, honoring `bypass_empty_notes`,
    /// and stores the outcome in `canvas.last_exported_manifest`.
    pub fn export_markdown_manifest(
        canvas: &mut CanvasState,
        bypass_empty_notes: bool,
    ) -> crate::manifest::ManifestExportOutcome {
        let mut config =
            crate::manifest::ManifestExportConfig::for_target_png(&canvas.document_name);
        config.bypass_when_notes_empty = bypass_empty_notes;
        let outcome = crate::manifest::export_markdown_manifest(canvas, &config);
        canvas.last_exported_manifest = Some(outcome.clone());
        outcome
    }

    /// Exports the structured AI Markdown manifest to `md_path` on disk, bypassing file creation
    /// when `bypass_empty_notes` is `true` and all notes are empty.
    pub fn export_markdown_manifest_to_file(
        canvas: &mut CanvasState,
        md_path: &Path,
        bypass_empty_notes: bool,
    ) -> std::io::Result<crate::manifest::ManifestExportOutcome> {
        let image_path = canvas
            .last_saved_path
            .clone()
            .unwrap_or_else(|| std::path::PathBuf::from(&canvas.document_name));
        #[cfg(windows)]
        let image_path_text = image_path.to_string_lossy();
        #[cfg(not(windows))]
        let image_path_text = image_path.to_str().ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "The manifest asset path is not valid UTF-8",
            )
        })?;
        let mut config = crate::manifest::ManifestExportConfig::for_target_png(&image_path_text);
        config.bypass_when_notes_empty = bypass_empty_notes;
        let outcome = crate::manifest::export_markdown_manifest_to_path(canvas, md_path, &config)?;
        canvas.last_exported_manifest = Some(outcome.clone());
        Ok(outcome)
    }

    /// Exports `canvas` to `png_path` on disk (and optionally writes the structured AI Markdown manifest
    /// to `md_path`), then runs the configured `QuickSnipClipboard=path|image|both` auto-copy-on-save pipeline.
    pub fn export_smart_png_with_auto_copy(
        canvas: &mut CanvasState,
        png_path: &Path,
        md_path: Option<&Path>,
        config: &crate::config::SoulSnipConfig,
        clipboard: &mut crate::clipboard::ClipboardPipeline,
        sanitize_for_sharing: bool,
    ) -> Result<(SmartPngContainerReceipt, Option<crate::clipboard::ClipboardReceipt>), SmartPngError>
    {
        let mut staged = canvas.clone();
        let result = {
            let canvas = &mut staged;
            (|| {
                let png_receipt =
                    Self::export_smart_png_to_file(canvas, png_path, sanitize_for_sharing)?;
                canvas.bypass_empty_manifest_notes = config.bypass_empty_manifest_notes;

                let (written_md_path, markdown_text) = if let Some(target_md) = md_path {
                    let outcome = Self::export_markdown_manifest_to_file(
                        canvas,
                        target_md,
                        config.bypass_empty_manifest_notes,
                    )
                    .map_err(|e| {
                        SmartPngError::IoError(format!(
                            "PNG saved, but Markdown export failed: {e}"
                        ))
                    })?;
                    let written = match &outcome {
                        crate::manifest::ManifestExportOutcome::Generated {
                            written_path, ..
                        } => written_path.clone(),
                        crate::manifest::ManifestExportOutcome::BypassedEmptyNotes { .. } => None,
                    };
                    let md_str = outcome.markdown().map(str::to_owned);
                    (written, md_str)
                } else {
                    let outcome =
                        Self::export_markdown_manifest(canvas, config.bypass_empty_manifest_notes);
                    (None, outcome.markdown().map(str::to_owned))
                };

                let baked_image = canvas.bake_redacted_image();
                let clip_receipt = clipboard
                    .execute_on_save(
                        config,
                        png_path,
                        written_md_path.as_deref(),
                        markdown_text.as_deref(),
                        &baked_image,
                    )
                    .map_err(|e| {
                        SmartPngError::IoError(format!(
                            "Files saved, but clipboard copy failed: {e}"
                        ))
                    })?;

                Ok((png_receipt, clip_receipt))
            })()
        };
        if result.is_ok() {
            // Commit geometry and its rebased history together after every required operation succeeds.
            *canvas = staged;
        }
        result
    }

    /// Saves `canvas` to `config.save_directory / file_name` (and exports its Markdown manifest to
    /// `config.export_directory`), executing the configured auto-copy-on-save pipeline.
    pub fn save_document_to_configured_dir(
        canvas: &mut CanvasState,
        review_margin: &mut crate::review_margin::ReviewMarginState,
        config: &crate::config::SoulSnipConfig,
        clipboard: &mut crate::clipboard::ClipboardPipeline,
        file_name: &str,
    ) -> Result<
        (std::path::PathBuf, SmartPngContainerReceipt, Option<crate::clipboard::ClipboardReceipt>),
        SmartPngError,
    > {
        let normalized_name = configured_save_filename(file_name);
        let png_path = config.destination_directory().join(&normalized_name);
        let md_stem =
            Path::new(&normalized_name).file_stem().and_then(|s| s.to_str()).unwrap_or("capture");
        let md_path = config.export_directory.join(format!("{md_stem}.md"));

        let (png_receipt, clip_receipt) = Self::export_smart_png_with_auto_copy(
            canvas,
            &png_path,
            Some(&md_path),
            config,
            clipboard,
            false,
        )?;
        review_margin.last_exported_manifest = canvas.last_exported_manifest.clone();
        review_margin.last_export_identity = None;
        Ok((png_path, png_receipt, clip_receipt))
    }

    /// Executes the 1-Click Quick Copy / Export workflow using `SoulSnipConfig` as the single State Authority
    /// for `quick_clip_mode`, `composite_export`, `image_optimization`, and `destination_directory`.
    pub fn execute_quick_copy_export(
        canvas: &mut CanvasState,
        review_margin: &mut crate::review_margin::ReviewMarginState,
        config: &mut crate::config::SoulSnipConfig,
        path_router: &crate::config::PortablePathRouter,
        clipboard: &mut crate::clipboard::ClipboardPipeline,
    ) -> Result<QuickCopyExportReceipt, SmartPngError> {
        let config_mutated = review_margin.drain_pending_config_actions(config);
        config.apply_router_bounds(path_router);
        if config_mutated && path_router.config_file_path.is_file() {
            let _ = crate::config::save_config_to_path(config, &path_router.config_file_path);
        }
        crate::review_documents::copy_document(canvas, review_margin, config, clipboard)
    }
}

// ============================================================================
// Pure Rust RFC 8259 JSON Formatter & Parser
// ============================================================================
