//! Image-scoped structured review persistence. Markdown and Smart PNG are derived artifacts.
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::canvas::CanvasState;
use crate::config::{ImageOptimizationPreset, QuickClipMode, SoulSnipConfig};
use crate::smart_png::{self, JsonValue, SmartPngError, SmartPngMetadata};

mod comment_metadata;
mod workspace_lock;
mod workspace_name;
use workspace_lock::WorkspaceLock;
mod deletion;
pub use deletion::PendingWorkspaceDeletion;

const CATALOG: &str = "catalog.json";
const PREVIOUS: &str = "catalog.previous.json";
const MAX_RECORDS: usize = 128;
const MAX_CATALOG_BYTES: usize = smart_png::MAX_TOTAL_TEXT_MEMORY;

fn error(message: impl Into<String>) -> SmartPngError {
    SmartPngError::IoError(message.into())
}
fn io(error: std::io::Error) -> SmartPngError {
    self::error(error.to_string())
}
fn quote(text: &str) -> String {
    let mut out = String::new();
    smart_png::push_json_escaped_str(&mut out, text);
    out
}
fn blob(bytes: &Option<Vec<u8>>) -> String {
    bytes.as_ref().map(|b| quote(&smart_png::encode_base64(b))).unwrap_or_else(|| "null".into())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReviewDocumentAction {
    Create,
    Select(u32),
    Delete(u32),
    Restore(u32),
    UpdateImage,
    PreserveCopy,
    ReloadSaved,
    RecoverPrevious,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Artifact {
    expected: Option<Vec<u8>>,
    pending: Option<Vec<u8>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReviewDocument {
    namespace: String,
    pub id: u32,
    pub title: String,
    pub image_revision: u32,
    pub revision: u32,
    pub tombstone: bool,
    pub exported_revision: Option<u32>,
    last_smart: bool,
    require_image_copy: bool,
    reference_name: Option<String>,
    reference_dimensions: [usize; 2],
    reference_scale: [f32; 2],
    metadata: SmartPngMetadata,
    markdown: Artifact,
    smart_png: Artifact,
}

impl ReviewDocument {
    pub fn markdown_name(&self) -> String {
        format!("review-{}.md", self.id)
    }
    pub fn smart_png_name(&self) -> String {
        format!("{}-review-{}.png", self.namespace, self.id)
    }
}

#[derive(Clone, Debug, PartialEq)]
struct ImageRevision {
    namespace: String,
    id: u32,
    source: Vec<u8>,
    output: Vec<u8>,
    dimensions: [usize; 2],
    source_dimensions: [usize; 2],
    scale: [f32; 2],
    composite: bool,
    optimization: ImageOptimizationPreset,
    owner: Option<u32>,
    presentation: Option<String>,
}

impl ImageRevision {
    fn source_name(&self) -> String {
        format!("{}-image-{}-source.png", self.namespace, self.id)
    }
    fn output_name(&self) -> String {
        format!("{}-image-{}.png", self.namespace, self.id)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReviewWorkspace {
    pub id: String,
    /// User-facing image name, independent of immutable artifact identities.
    pub display_name: Option<String>,
    pub selected: Option<u32>,
    pub generation: u64,
    pub documents: Vec<ReviewDocument>,
    root: Option<PathBuf>,
    images: Vec<ImageRevision>,
    disk_catalog: Option<Vec<u8>>,
    previous_catalog: Option<Vec<u8>>,
}

fn validate_catalog_size(bytes: usize) -> Result<(), SmartPngError> {
    if bytes > MAX_CATALOG_BYTES {
        Err(error("Review catalog exceeds the 64 MiB workspace limit"))
    } else {
        Ok(())
    }
}

fn validate_revision_dimensions(
    source: [usize; 2],
    output: [usize; 2],
) -> Result<(), SmartPngError> {
    smart_png::validate_image_dimensions(source[0], source[1])?;
    smart_png::validate_image_dimensions(output[0], output[1]).map(|_| ())
}

fn aligned(canvas: &CanvasState) -> CanvasState {
    let mut value = canvas.clone();
    value.review_workspace = None;
    value.sync_auto_canvas_bounds();
    value.ensure_document_resolution_image();
    value
}

fn metadata(canvas: &CanvasState, name: &str) -> Result<SmartPngMetadata, SmartPngError> {
    let value = comment_metadata::flattened(canvas, name)?;
    validate_metadata(&value)?;
    Ok(value)
}

fn validate_metadata(value: &SmartPngMetadata) -> Result<(), SmartPngError> {
    // The catalog embeds metadata as JSON text. Its actual reader retains the narrower
    // Smart PNG byte/depth/node limits even when the outer catalog permits 64 MiB.
    SmartPngMetadata::from_json_str(&value.to_json_string())?;
    if value.clean_png_b64.is_some() || !value.pasted_layers.is_empty() {
        return Err(error("Catalog contains unsupported hidden image recovery"));
    }
    let ids: BTreeSet<_> = value.annotations.iter().map(|a| a.id).collect();
    if ids.len() != value.annotations.len()
        || ids.contains(&0)
        || value.annotations.iter().any(|a| a.group_id.is_some_and(|id| !ids.contains(&id)))
    {
        return Err(error("Invalid catalog annotation IDs"));
    }
    // Reuse the Smart PNG authority's geometry/count/audio limits before live-state replacement.
    smart_png::validate_image_dimensions(value.image_width as usize, value.image_height as usize)?;
    let mut probe = CanvasState::new(egui::vec2(1.0, 1.0));
    value.apply_to_canvas(&mut probe)
}

impl ReviewWorkspace {
    fn draft(canvas: &CanvasState) -> Result<Self, SmartPngError> {
        let canvas = aligned(canvas);
        let id = format!("{:x}-{:x}", std::process::id(), crate::config::unique_suffix());
        let first_metadata = metadata(&canvas, &format!("{id}-review-1.png"))?;
        Ok(Self {
            id: id.clone(),
            display_name: None,
            selected: Some(1),
            generation: 0,
            root: None,
            images: Vec::new(),
            disk_catalog: None,
            previous_catalog: None,
            documents: vec![ReviewDocument {
                namespace: id,
                id: 1,
                title: "Review 1".into(),
                image_revision: 0,
                revision: 1,
                tombstone: false,
                exported_revision: None,
                last_smart: false,
                require_image_copy: false,
                reference_name: None,
                reference_dimensions: [1, 1],
                reference_scale: [1.0, 1.0],
                metadata: first_metadata,
                markdown: Artifact::default(),
                smart_png: Artifact::default(),
            }],
        })
    }

    pub fn active(&self) -> Option<&ReviewDocument> {
        self.selected.and_then(|id| self.documents.iter().find(|d| d.id == id && !d.tombstone))
    }
    pub fn directory(&self) -> Option<&Path> {
        self.root.as_deref()
    }

    pub(crate) fn has_saved_image(&self) -> bool {
        self.disk_catalog.is_some() && !self.images.is_empty()
    }

    pub fn restore_export_settings(&self, config: &mut SoulSnipConfig) {
        if let Some(image) = self
            .active()
            .and_then(|doc| self.images.iter().find(|image| image.id == doc.image_revision))
        {
            config.composite_export = image.composite;
            config.image_optimization = image.optimization;
        }
    }
    pub fn catalog_path(&self) -> Result<PathBuf, SmartPngError> {
        self.owned(CATALOG)
    }
    fn assert_current(&self) -> Result<(), SmartPngError> {
        verify_file(&self.owned(CATALOG)?, self.disk_catalog.as_deref(), None)?;
        verify_file(
            &self.owned(PREVIOUS)?,
            self.previous_catalog.as_deref(),
            self.disk_catalog.as_deref(),
        )?;
        Ok(())
    }
    pub fn active_smart_png(&self) -> Result<(PathBuf, Vec<u8>), SmartPngError> {
        let doc = self
            .active()
            .ok_or_else(|| error("No document selected. Use + to create a review."))?;
        let bytes =
            doc.smart_png.expected.clone().ok_or_else(|| error("Review export is pending"))?;
        let path = self.owned(&doc.smart_png_name())?;
        verify_file(&path, Some(&bytes), None)?;
        Ok((path, bytes))
    }
    pub fn prompt_identity(
        &self,
        canvas: &CanvasState,
    ) -> Result<smart_png::ReviewExportIdentity, SmartPngError> {
        let doc = self
            .active()
            .filter(|d| d.reference_name.is_some())
            .ok_or_else(|| error("Copy this review document first, then copy its prompt."))?;
        let image = self.image(doc.image_revision)?;
        let live = aligned(canvas);
        if smart_png::encode_color_image_to_png(&live.bake_redacted_image())? != image.source {
            return Err(error(
                "Image changed. Use Update image for this document, then Copy before copying its prompt.",
            ));
        }
        Ok(smart_png::ReviewExportIdentity {
            image_path: PathBuf::from(doc.reference_name.as_ref().unwrap()),
            dimensions: doc.reference_dimensions,
            source_png: image.source.clone(),
            coordinate_scale: doc.reference_scale,
        })
    }
    fn active_index(&self) -> Result<usize, SmartPngError> {
        let id = self
            .selected
            .ok_or_else(|| error("No document selected. Use + to create a review."))?;
        self.documents
            .iter()
            .position(|d| d.id == id && !d.tombstone)
            .ok_or_else(|| error("Selected review is unavailable"))
    }
    fn image(&self, id: u32) -> Result<&ImageRevision, SmartPngError> {
        self.images
            .iter()
            .find(|r| r.id == id)
            .ok_or_else(|| error("Missing immutable image revision"))
    }
    fn root(&self) -> Result<&Path, SmartPngError> {
        self.root.as_deref().ok_or_else(|| error("Review workspace has not been reserved"))
    }

    fn reserve(&mut self, config: &SoulSnipConfig, base: &str) -> Result<(), SmartPngError> {
        if self.root.is_some() {
            return Ok(());
        }
        fs::create_dir_all(config.destination_directory()).map_err(io)?;
        let safe = crate::config::sanitize_filename_component(base);
        let safe = if safe.is_empty() { "Review" } else { &safe };
        for suffix in 0..10000u32 {
            let name = if suffix == 0 {
                format!("{safe}.soulsnip")
            } else {
                format!("{safe}-{suffix}.soulsnip")
            };
            let root = config.destination_directory().join(name);
            match fs::create_dir(&root) {
                Ok(()) => {
                    let root = root.canonicalize().map_err(io)?;
                    let mut marker = OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(root.join("workspace.id"))
                        .map_err(io)?;
                    marker.write_all(self.id.as_bytes()).map_err(io)?;
                    marker.sync_all().map_err(io)?;
                    self.root = Some(root);
                    return Ok(());
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(io(e)),
            }
        }
        Err(error("Cannot reserve a new review workspace folder"))
    }

    fn owned(&self, name: &str) -> Result<PathBuf, SmartPngError> {
        if name.is_empty()
            || Path::new(name).components().count() != 1
            || name.contains(['/', '\\', ':'])
            || name == "."
            || name == ".."
        {
            return Err(error("Invalid owned review path"));
        }
        let root = self.root()?;
        reject_redirect(root)?;
        reject_redirect(&root.join("workspace.id"))?;
        if fs::read(root.join("workspace.id")).map_err(io)? != self.id.as_bytes() {
            return Err(error("Workspace ownership marker mismatch"));
        }
        let path = root.join(name);
        reject_redirect(&path)?;
        Ok(path)
    }

    fn bind_image(
        &mut self,
        canvas: &CanvasState,
        config: &SoulSnipConfig,
        document: u32,
    ) -> Result<u32, SmartPngError> {
        let source_image = canvas.bake_redacted_image();
        smart_png::validate_image_dimensions(source_image.size[0], source_image.size[1])?;
        let source = smart_png::encode_color_image_to_png(&source_image)?;
        let composite = config.composite_export;
        let composed = crate::review_margin::render_composite_export_image(
            &source_image,
            &canvas.review_annotations(),
            &canvas.overview_notes,
            composite,
        );
        let output_image =
            crate::review_margin::optimize_image_for_export(&composed, config.image_optimization);
        validate_revision_dimensions(source_image.size, output_image.size)?;
        let output = smart_png::encode_color_image_to_png(&output_image)?;
        let owner = composite.then_some(document);
        let presentation = if composite {
            Some(metadata(canvas, "composite.png")?.to_json_string())
        } else {
            None
        };
        if let Some(found) = self.images.iter().find(|r| {
            r.source == source
                && r.output == output
                && r.owner == owner
                && r.presentation == presentation
                && r.composite == composite
                && r.optimization == config.image_optimization
        }) {
            return Ok(found.id);
        }
        if self.images.len() >= MAX_RECORDS {
            return Err(error("Review workspace image revision limit reached"));
        }
        let mut pixels = source_image.pixels.len() + output_image.pixels.len();
        for image in &self.images {
            pixels = pixels
                .checked_add(image.source_dimensions[0] * image.source_dimensions[1])
                .and_then(|n| n.checked_add(image.dimensions[0] * image.dimensions[1]))
                .ok_or_else(|| error("Image budget overflow"))?;
        }
        if pixels > smart_png::MAX_IMAGE_PIXELS * 4 {
            return Err(error("Review workspace image memory limit reached"));
        }
        let id = self
            .images
            .iter()
            .map(|r| r.id)
            .max()
            .unwrap_or(0)
            .checked_add(1)
            .ok_or_else(|| error("Image ID overflow"))?;
        let image = ImageRevision {
            namespace: self.id.clone(),
            id,
            source,
            output,
            dimensions: output_image.size,
            source_dimensions: source_image.size,
            scale: [
                output_image.size[0] as f32 / composed.size[0] as f32,
                output_image.size[1] as f32 / composed.size[1] as f32,
            ],
            composite,
            optimization: config.image_optimization,
            owner,
            presentation,
        };
        immutable(&self.owned(&image.source_name())?, &image.source)?;
        immutable(&self.owned(&image.output_name())?, &image.output)?;
        self.images.push(image);
        Ok(id)
    }

    fn source_matches(
        &self,
        canvas: &CanvasState,
        config: &SoulSnipConfig,
    ) -> Result<bool, SmartPngError> {
        let doc = self.active().ok_or_else(|| error("No review document selected"))?;
        let image = self.image(doc.image_revision)?;
        Ok(image.source == smart_png::encode_color_image_to_png(&canvas.bake_redacted_image())?
            && image.composite == config.composite_export
            && image.optimization == config.image_optimization)
    }

    pub fn image_update_needed(&self, canvas: &CanvasState, config: &SoulSnipConfig) -> bool {
        let result = (|| {
            let live = aligned(canvas);
            if !self.source_matches(&live, config)? {
                return Ok::<_, SmartPngError>(true);
            }
            let image = self.image(self.active().unwrap().image_revision)?;
            if image.composite
                && image.presentation.as_ref()
                    != Some(&metadata(&live, "composite.png")?.to_json_string())
            {
                return Ok(true);
            }
            let composed = crate::review_margin::render_composite_export_image(
                &live.bake_redacted_image(),
                &live.review_annotations(),
                &live.overview_notes,
                image.composite,
            );
            let output =
                crate::review_margin::optimize_image_for_export(&composed, image.optimization);
            Ok(image.output != smart_png::encode_color_image_to_png(&output)?)
        })();
        result.unwrap_or(true)
    }

    fn capture_active(&mut self, canvas: &CanvasState) -> Result<(), SmartPngError> {
        if self.selected.is_none() {
            return Ok(());
        }
        let index = self.active_index()?;
        let next = metadata(canvas, &self.documents[index].smart_png_name())?;
        if self.documents[index].metadata != next {
            self.documents[index].metadata = next;
            self.documents[index].revision = self.documents[index]
                .revision
                .checked_add(1)
                .ok_or_else(|| error("Review revision overflow"))?;
        }
        Ok(())
    }

    fn validate_selection(&self, selected: Option<u32>) -> Result<(), SmartPngError> {
        if selected
            .is_some_and(|id| !self.documents.iter().any(|doc| doc.id == id && !doc.tombstone))
            || (selected.is_none() && self.documents.iter().any(|doc| !doc.tombstone))
        {
            return Err(error("Invalid selected review document"));
        }
        Ok(())
    }

    fn load_document(&self, selected: Option<u32>) -> Result<CanvasState, SmartPngError> {
        self.validate_selection(selected)?;
        let doc =
            selected.and_then(|id| self.documents.iter().find(|d| d.id == id && !d.tombstone));
        let image = if let Some(doc) = doc {
            self.image(doc.image_revision)?
        } else {
            self.images.last().ok_or_else(|| error("Workspace has no image"))?
        };
        verify_file(&self.owned(&image.source_name())?, Some(&image.source), None)?;
        verify_file(&self.owned(&image.output_name())?, Some(&image.output), None)?;
        let mut canvas =
            CanvasState::from_color_image(smart_png::decode_color_image_from_png(&image.source)?);
        if let Some(doc) = doc {
            doc.metadata.apply_to_canvas(&mut canvas)?;
            canvas.document_name = self.image_name().unwrap_or_else(|| doc.smart_png_name());
            let path = self.owned(&doc.smart_png_name())?;
            if path.is_file() {
                canvas.last_saved_path = Some(path);
            }
        }
        canvas.scene.selected_id = None;
        canvas.scene.selected_ids.clear();
        canvas.scene.hovered_id = None;
        canvas.selection_rect_doc = None;
        canvas.active_callout_editor_id = None;
        canvas.drag_mode = None;
        canvas.history.clear();
        canvas.is_dirty = false;
        canvas.review_workspace = Some(self.clone());
        Ok(canvas)
    }

    fn commit(&mut self) -> Result<(), SmartPngError> {
        let catalog = self.owned(CATALOG)?;
        verify_file(&catalog, self.disk_catalog.as_deref(), None)?;
        // A failed earlier main replacement may have already advanced only the backup to the
        // still-current catalog bytes. Accept that exact recoverable state, never arbitrary bytes.
        verify_file(
            &self.owned(PREVIOUS)?,
            self.previous_catalog.as_deref(),
            self.disk_catalog.as_deref(),
        )?;
        let old_generation = self.generation;
        self.generation = self
            .generation
            .checked_add(1)
            .filter(|g| *g <= 1_000_000_000)
            .ok_or_else(|| error("Catalog generation exhausted"))?;
        let bytes = match self.to_json() {
            Ok(text) => text.into_bytes(),
            Err(error) => {
                self.generation = old_generation;
                return Err(error);
            }
        };
        let previous = self.disk_catalog.as_ref().unwrap_or(&bytes).clone();
        if let Err(error) = atomic_replace(&self.owned(PREVIOUS)?, &previous) {
            self.generation = old_generation;
            return Err(error);
        }
        if let Err(err) = atomic_replace(&catalog, &bytes) {
            self.generation = old_generation;
            self.previous_catalog = Some(previous);
            return Err(err);
        }
        self.previous_catalog = Some(previous);
        self.disk_catalog = Some(bytes);
        Ok(())
    }

    fn to_json(&self) -> Result<String, SmartPngError> {
        self.validate_selection(self.selected)?;
        for document in &self.documents {
            validate_metadata(&document.metadata)?;
        }
        for image in &self.images {
            if let Some(presentation) = &image.presentation {
                let parsed = SmartPngMetadata::from_json_str(presentation)?;
                validate_metadata(&parsed)?;
            }
        }
        let documents = self.documents.iter().map(|d| format!(
            "{{\"id\":{},\"title\":{},\"image\":{},\"revision\":{},\"deleted\":{},\"exported\":{},\"last_smart\":{},\"require_image_copy\":{},\"reference\":{},\"rw\":{},\"rh\":{},\"rsx\":{},\"rsy\":{},\"md_name\":{},\"smart_name\":{},\"metadata\":{},\"md\":{},\"md_pending\":{},\"smart\":{},\"smart_pending\":{}}}",
            d.id, quote(&d.title), d.image_revision, d.revision, d.tombstone, d.exported_revision.map(|v| v.to_string()).unwrap_or_else(|| "null".into()), d.last_smart, d.require_image_copy, d.reference_name.as_ref().map(|v| quote(v)).unwrap_or_else(|| "null".into()), d.reference_dimensions[0], d.reference_dimensions[1], d.reference_scale[0], d.reference_scale[1], quote(&d.markdown_name()), quote(&d.smart_png_name()), quote(&d.metadata.to_json_string()), blob(&d.markdown.expected), blob(&d.markdown.pending), blob(&d.smart_png.expected), blob(&d.smart_png.pending)
        )).collect::<Vec<_>>().join(",");
        let images = self.images.iter().map(|r| format!(
            "{{\"id\":{},\"source_name\":{},\"output_name\":{},\"source\":{},\"output\":{},\"width\":{},\"height\":{},\"sx\":{},\"sy\":{},\"composite\":{},\"optimization\":{},\"owner\":{},\"presentation\":{}}}",
            r.id, quote(&r.source_name()), quote(&r.output_name()), quote(&smart_png::encode_base64(&r.source)), quote(&smart_png::encode_base64(&r.output)), r.dimensions[0], r.dimensions[1], r.scale[0], r.scale[1], r.composite, quote(r.optimization.as_ini_str()), r.owner.map(|v| v.to_string()).unwrap_or_else(|| "null".into()), r.presentation.as_ref().map(|value| quote(value)).unwrap_or_else(|| "null".into())
        )).collect::<Vec<_>>().join(",");
        let text = format!(
            "{{\"version\":1,\"workspace\":{},\"display_name\":{},\"generation\":{},\"selected\":{},\"documents\":[{}],\"images\":[{}]}}",
            quote(&self.id),
            self.display_name.as_ref().map(|name| quote(name)).unwrap_or_else(|| "null".into()),
            self.generation,
            self.selected.map(|v| v.to_string()).unwrap_or_else(|| "null".into()),
            documents,
            images
        );
        validate_catalog_size(text.len())?;
        Ok(text)
    }
}

fn commit_for_canvas(
    workspace: &mut ReviewWorkspace,
    canvas: &mut CanvasState,
) -> Result<(), SmartPngError> {
    let result = workspace.commit();
    if result.is_err()
        && let Some(live) = &mut canvas.review_workspace
        && live.id == workspace.id
        && live.disk_catalog.is_none()
    {
        // Retain only reservation/retry knowledge. Never apply staged document selection.
        live.previous_catalog = workspace.previous_catalog.clone();
    }
    result
}

fn reject_redirect(path: &Path) -> Result<(), SmartPngError> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if meta.file_attributes() & 0x400 != 0 {
                    return Err(error("Review path is a redirected filesystem entry"));
                }
            }
            if meta.file_type().is_symlink() {
                return Err(error("Review path is a symbolic link"));
            }
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(io(e)),
    }
}

fn read_optional(path: &Path) -> Result<Option<Vec<u8>>, SmartPngError> {
    reject_redirect(path)?;
    match fs::metadata(path) {
        Ok(meta) if !meta.is_file() || meta.len() > smart_png::MAX_PNG_INPUT_BYTES as u64 => {
            Err(error("Invalid or oversized review file"))
        }
        Ok(_) => fs::read(path).map(Some).map_err(io),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io(e)),
    }
}

fn verify_file(
    path: &Path,
    expected: Option<&[u8]>,
    pending: Option<&[u8]>,
) -> Result<Option<Vec<u8>>, SmartPngError> {
    let actual = read_optional(path)?;
    if actual.as_deref() != expected && !(pending.is_some() && actual.as_deref() == pending) {
        return Err(error(format!(
            "Conflict: {} changed outside Soul Snip. Preserve the external file before retrying.",
            path.display()
        )));
    }
    Ok(actual)
}

fn immutable(path: &Path, bytes: &[u8]) -> Result<(), SmartPngError> {
    reject_redirect(path)?;
    if path.exists() {
        verify_file(path, Some(bytes), None)?;
        return Ok(());
    }
    let mut file = OpenOptions::new().write(true).create_new(true).open(path).map_err(io)?;
    let result = file.write_all(bytes).and_then(|_| file.sync_all());
    drop(file);
    if result.is_err() {
        let _ = fs::remove_file(path);
    }
    result.map_err(io)
}

fn atomic_replace(path: &Path, bytes: &[u8]) -> Result<(), SmartPngError> {
    #[cfg(test)]
    if TEST_WRITE_FAILURE
        .with(|fault| fault.borrow().as_deref() == path.file_name().and_then(|name| name.to_str()))
    {
        TEST_WRITE_FAILURE.with(|fault| *fault.borrow_mut() = None);
        return Err(error("Injected filesystem replacement failure"));
    }
    reject_redirect(path)?;
    let temp = path.with_extension(format!("{}.tmp", crate::config::unique_suffix()));
    let result = (|| {
        let mut file = OpenOptions::new().write(true).create_new(true).open(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStrExt;
            use windows::Win32::Storage::FileSystem::{
                MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
            };
            let from: Vec<_> = temp.as_os_str().encode_wide().chain(Some(0)).collect();
            let to: Vec<_> = path.as_os_str().encode_wide().chain(Some(0)).collect();
            // SAFETY: Both `from` and `to` are NUL-terminated UTF-16 buffers valid for the call.
            unsafe {
                MoveFileExW(
                    windows::core::PCWSTR(from.as_ptr()),
                    windows::core::PCWSTR(to.as_ptr()),
                    MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
                )
            }
            .map_err(std::io::Error::other)?;
        }
        #[cfg(not(windows))]
        fs::rename(&temp, path)?;
        Ok::<_, std::io::Error>(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result.map_err(io)
}

#[cfg(test)]
thread_local! { pub(crate) static TEST_WRITE_FAILURE: std::cell::RefCell<Option<String>> = Default::default(); }

fn object(value: &JsonValue) -> Result<&BTreeMap<String, JsonValue>, SmartPngError> {
    if let JsonValue::Object(v) = value { Ok(v) } else { Err(error("Catalog object expected")) }
}
fn field<'a>(
    value: &'a BTreeMap<String, JsonValue>,
    name: &str,
) -> Result<&'a JsonValue, SmartPngError> {
    value.get(name).ok_or_else(|| error(format!("Missing catalog field {name}")))
}
fn text<'a>(value: &'a BTreeMap<String, JsonValue>, name: &str) -> Result<&'a str, SmartPngError> {
    if let JsonValue::String(v) = field(value, name)? {
        Ok(v)
    } else {
        Err(error("Catalog text expected"))
    }
}
fn number(value: &BTreeMap<String, JsonValue>, name: &str) -> Result<f64, SmartPngError> {
    if let JsonValue::Number(v) = field(value, name)?
        && v.is_finite()
    {
        return Ok(*v);
    }
    Err(error("Finite catalog number expected"))
}
fn integer(value: &BTreeMap<String, JsonValue>, name: &str) -> Result<u32, SmartPngError> {
    let v = number(value, name)?;
    if v < 0.0 || v.fract() != 0.0 || v > u32::MAX as f64 {
        Err(error("Invalid catalog integer"))
    } else {
        Ok(v as u32)
    }
}
fn boolean(value: &BTreeMap<String, JsonValue>, name: &str) -> Result<bool, SmartPngError> {
    if let JsonValue::Bool(v) = field(value, name)? {
        Ok(*v)
    } else {
        Err(error("Catalog boolean expected"))
    }
}
fn optional_id(
    value: &BTreeMap<String, JsonValue>,
    name: &str,
) -> Result<Option<u32>, SmartPngError> {
    if matches!(field(value, name)?, JsonValue::Null) {
        Ok(None)
    } else {
        integer(value, name).map(Some)
    }
}
fn bytes(
    value: &BTreeMap<String, JsonValue>,
    name: &str,
) -> Result<Option<Vec<u8>>, SmartPngError> {
    if matches!(field(value, name)?, JsonValue::Null) {
        Ok(None)
    } else {
        smart_png::decode_base64(text(value, name)?).map(Some)
    }
}
fn list<'a>(
    value: &'a BTreeMap<String, JsonValue>,
    name: &str,
) -> Result<&'a [JsonValue], SmartPngError> {
    if let JsonValue::Array(v) = field(value, name)?
        && v.len() <= MAX_RECORDS
    {
        return Ok(v);
    }
    Err(error("Invalid or excessive catalog records"))
}

fn parse_catalog(root: &Path, raw: &[u8]) -> Result<ReviewWorkspace, SmartPngError> {
    validate_catalog_size(raw.len())?;
    let parsed = smart_png::parse_json_value_with_limit(
        std::str::from_utf8(raw).map_err(|_| error("Catalog is not UTF-8"))?,
        MAX_CATALOG_BYTES,
    )?;
    let value = object(&parsed)?;
    if integer(value, "version")? != 1 {
        return Err(error("Unsupported review catalog version"));
    }
    let id = text(value, "workspace")?.to_owned();
    if id.is_empty() || id.len() > 80 || !id.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
        return Err(error("Invalid workspace ID"));
    }
    let mut workspace = ReviewWorkspace {
        id,
        display_name: match value.get("display_name") {
            None | Some(JsonValue::Null) => None,
            Some(JsonValue::String(name))
                if ReviewWorkspace::normalize_image_name(name)? == *name =>
            {
                Some(name.clone())
            }
            _ => return Err(error("Invalid workspace image name")),
        },
        selected: optional_id(value, "selected")?,
        generation: integer(value, "generation")? as u64,
        documents: Vec::new(),
        images: Vec::new(),
        root: Some(root.canonicalize().map_err(io)?),
        disk_catalog: Some(raw.to_vec()),
        previous_catalog: read_optional(&root.join(PREVIOUS))?,
    };
    let mut pixels = 0usize;
    for raw in list(value, "images")? {
        let r = object(raw)?;
        let mut revision = ImageRevision {
            namespace: workspace.id.clone(),
            id: integer(r, "id")?,
            source: bytes(r, "source")?.ok_or_else(|| error("Missing source image"))?,
            output: bytes(r, "output")?.ok_or_else(|| error("Missing output image"))?,
            dimensions: [integer(r, "width")? as usize, integer(r, "height")? as usize],
            source_dimensions: [0, 0],
            scale: [number(r, "sx")? as f32, number(r, "sy")? as f32],
            composite: boolean(r, "composite")?,
            optimization: ImageOptimizationPreset::from_ini_str(text(r, "optimization")?)
                .map_err(|e| error(e.to_string()))?,
            owner: optional_id(r, "owner")?,
            presentation: if matches!(field(r, "presentation")?, JsonValue::Null) {
                None
            } else {
                Some(text(r, "presentation")?.to_owned())
            },
        };
        if revision.id == 0
            || workspace.images.iter().any(|old| old.id == revision.id)
            || text(r, "source_name")? != revision.source_name()
            || text(r, "output_name")? != revision.output_name()
            || !revision.scale.iter().all(|v| v.is_finite() && *v > 0.0 && *v <= 1.0)
        {
            return Err(error("Invalid image revision or path"));
        }
        let source = smart_png::decode_color_image_from_png(&revision.source)?;
        revision.source_dimensions = source.size;
        if revision.composite != revision.presentation.is_some() {
            return Err(error("Missing composite review identity"));
        }
        if let Some(presentation) = &revision.presentation {
            validate_metadata(&SmartPngMetadata::from_json_str(presentation)?)?;
        }
        let output = smart_png::decode_color_image_from_png(&revision.output)?;
        pixels = pixels
            .checked_add(source.pixels.len())
            .and_then(|v| v.checked_add(output.pixels.len()))
            .ok_or_else(|| error("Image budget overflow"))?;
        if pixels > smart_png::MAX_IMAGE_PIXELS * 4 || output.size != revision.dimensions {
            return Err(error("Invalid workspace image dimensions or budget"));
        }
        let expected_size = if revision.composite {
            [
                source.size[0] + crate::review_margin::COMPOSITE_MARGIN_EXPORT_WIDTH_PX,
                source.size[1].max(120),
            ]
        } else {
            source.size
        };
        if (revision.scale[0] - output.size[0] as f32 / expected_size[0] as f32).abs() > 0.00001
            || (revision.scale[1] - output.size[1] as f32 / expected_size[1] as f32).abs() > 0.00001
        {
            return Err(error("Invalid image coordinate frame"));
        }
        verify_file(&workspace.owned(&revision.source_name())?, Some(&revision.source), None)?;
        verify_file(&workspace.owned(&revision.output_name())?, Some(&revision.output), None)?;
        workspace.images.push(revision);
    }
    for raw in list(value, "documents")? {
        let d = object(raw)?;
        let metadata = SmartPngMetadata::from_json_str(text(d, "metadata")?)?;
        validate_metadata(&metadata)?;
        let doc = ReviewDocument {
            namespace: workspace.id.clone(),
            id: integer(d, "id")?,
            title: text(d, "title")?.to_owned(),
            image_revision: integer(d, "image")?,
            revision: integer(d, "revision")?,
            tombstone: boolean(d, "deleted")?,
            exported_revision: optional_id(d, "exported")?,
            last_smart: boolean(d, "last_smart")?,
            require_image_copy: boolean(d, "require_image_copy")?,
            metadata,
            reference_name: if matches!(field(d, "reference")?, JsonValue::Null) {
                None
            } else {
                Some(text(d, "reference")?.to_owned())
            },
            reference_dimensions: [integer(d, "rw")? as usize, integer(d, "rh")? as usize],
            reference_scale: [number(d, "rsx")? as f32, number(d, "rsy")? as f32],
            markdown: Artifact { expected: bytes(d, "md")?, pending: bytes(d, "md_pending")? },
            smart_png: Artifact {
                expected: bytes(d, "smart")?,
                pending: bytes(d, "smart_pending")?,
            },
        };
        let image = workspace.image(doc.image_revision)?;
        if doc.id == 0
            || doc.revision == 0
            || doc.title.len() > 256
            || workspace.documents.iter().any(|old| old.id == doc.id)
            || text(d, "md_name")? != doc.markdown_name()
            || text(d, "smart_name")? != doc.smart_png_name()
            || doc.metadata.document_name != doc.smart_png_name()
            || [doc.metadata.image_width as usize, doc.metadata.image_height as usize]
                != image.source_dimensions
            || (image.composite && image.owner != Some(doc.id))
            || doc.exported_revision.is_some_and(|r| r > doc.revision)
        {
            return Err(error("Invalid review document identity or binding"));
        }
        smart_png::validate_image_dimensions(
            doc.reference_dimensions[0],
            doc.reference_dimensions[1],
        )?;
        if doc.reference_name.as_ref().is_some_and(|name| {
            name.is_empty()
                || name.contains(['/', '\\', ':'])
                || name.chars().any(|c| c.is_control())
        }) || !doc.reference_scale.iter().all(|v| v.is_finite() && *v > 0.0 && *v <= 1.0)
        {
            return Err(error("Invalid shared image reference"));
        }
        // Validate derived paths before any catalog can become live. Artifact contents are checked at overwrite time.
        workspace.owned(&doc.markdown_name())?;
        workspace.owned(&doc.smart_png_name())?;
        workspace.documents.push(doc);
    }
    if workspace.images.is_empty()
        || workspace
            .selected
            .is_some_and(|id| !workspace.documents.iter().any(|d| d.id == id && !d.tombstone))
        || (workspace.selected.is_none() && workspace.documents.iter().any(|doc| !doc.tombstone))
        || workspace.images.iter().any(|image| {
            image.owner.is_some_and(|id| !workspace.documents.iter().any(|doc| doc.id == id))
        })
    {
        return Err(error("Invalid selected review or image owner"));
    }
    Ok(workspace)
}

fn reject_unsupported_main(raw: Option<&[u8]>) -> Result<(), SmartPngError> {
    if let Some(raw) = raw
        && let Ok(text) = std::str::from_utf8(raw)
        && let Ok(parsed) = smart_png::parse_json_value_with_limit(text, MAX_CATALOG_BYTES)
        && let Ok(value) = object(&parsed)
        && integer(value, "version").is_ok_and(|version| version != 1)
    {
        return Err(error("Unsupported review catalog version; recovery cannot downgrade it"));
    }
    Ok(())
}

/// An explicit recovery candidate only. Never used as an automatic import fallback.
pub fn previous_recovery_available(path: &Path) -> bool {
    let Some(root) = path.parent() else {
        return false;
    };
    (|| {
        reject_redirect(root)?;
        let current = read_optional(&root.join(CATALOG))?;
        reject_unsupported_main(current.as_deref())?;
        let raw = read_optional(&root.join(PREVIOUS))?
            .ok_or_else(|| error("No previous review generation"))?;
        let workspace = parse_catalog(root, &raw)?;
        workspace.load_document(workspace.selected)?;
        Ok::<_, SmartPngError>(())
    })()
    .is_ok()
}

/// Replaces a damaged/missing main catalog only after the user chooses recovery.
/// Preserves the previous generation and any damaged main under separate owned evidence names.
pub fn recover_previous(path: &Path) -> Result<CanvasState, SmartPngError> {
    let root = path.parent().ok_or_else(|| error("Invalid recovery path"))?;
    reject_redirect(root)?;
    let current = read_optional(&root.join(CATALOG))?;
    reject_unsupported_main(current.as_deref())?;
    let previous = read_optional(&root.join(PREVIOUS))?
        .ok_or_else(|| error("No previous review generation"))?;
    let mut workspace = parse_catalog(root, &previous)?;
    let _lock = WorkspaceLock::acquire(&workspace)?;
    verify_file(&workspace.owned(CATALOG)?, current.as_deref(), None)?;
    verify_file(&workspace.owned(PREVIOUS)?, Some(&previous), None)?;
    let mut restored = workspace.load_document(workspace.selected)?;
    if let Some(bytes) = current {
        immutable(
            &workspace
                .owned(&format!("catalog.damaged-{}.json", crate::config::unique_suffix()))?,
            &bytes,
        )?;
    }
    atomic_replace(&workspace.owned(CATALOG)?, &previous)?;
    workspace.disk_catalog = Some(previous.clone());
    workspace.previous_catalog = Some(previous);
    restored.review_workspace = Some(workspace);
    Ok(restored)
}

pub fn open_managed(path: &Path) -> Result<Option<CanvasState>, SmartPngError> {
    let Some(parent) = path.parent() else {
        return Ok(None);
    };
    if !parent.join("workspace.id").exists()
        && parent.extension().and_then(|s| s.to_str()) != Some("soulsnip")
    {
        return Ok(None);
    }
    reject_redirect(parent)?;
    let raw = read_optional(&parent.join(CATALOG))?.ok_or_else(|| {
        error("Managed review catalog is missing. Use explicit previous-generation recovery.")
    })?;
    let mut workspace = parse_catalog(parent, &raw).map_err(|err| {
        error(format!(
            "{err}. If supported, use explicit previous-generation recovery; no files were changed."
        ))
    })?;
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| error("Invalid managed filename"))?;
    if let Some(doc) = workspace
        .documents
        .iter()
        .find(|d| !d.tombstone && (d.markdown_name() == name || d.smart_png_name() == name))
    {
        let artifact = if doc.markdown_name() == name { &doc.markdown } else { &doc.smart_png };
        verify_file(
            &workspace.owned(name)?,
            artifact.expected.as_deref(),
            artifact.pending.as_deref(),
        )?;
        workspace.selected = Some(doc.id);
    } else if let Some(image) =
        workspace.images.iter().find(|r| r.source_name() == name || r.output_name() == name)
    {
        if workspace.active().is_none_or(|doc| doc.image_revision != image.id) {
            workspace.selected = Some(workspace
                .documents
                .iter()
                .find(|d| !d.tombstone && d.image_revision == image.id)
                .map(|d| d.id)
                .ok_or_else(|| error("This historical image revision is no longer referenced by a live review. Open its catalog or an active review document instead."))?);
        }
    } else if name != CATALOG {
        return Err(error("File is not a managed review artifact"));
    }
    workspace.load_document(workspace.selected).map(Some)
}

pub fn transition(
    canvas: &mut CanvasState,
    config: &mut SoulSnipConfig,
    base: &str,
    action: ReviewDocumentAction,
) -> Result<(), SmartPngError> {
    if canvas.drag_mode.is_some() {
        return Err(error(
            "Finish the current canvas interaction before changing review documents.",
        ));
    }
    if matches!(action, ReviewDocumentAction::ReloadSaved | ReviewDocumentAction::RecoverPrevious) {
        let path = canvas
            .review_workspace
            .as_ref()
            .ok_or_else(|| error("No managed workspace to reload"))?
            .catalog_path()?;
        let restored = if action == ReviewDocumentAction::RecoverPrevious {
            recover_previous(&path)?
        } else {
            open_managed(&path)?.ok_or_else(|| error("Managed workspace is unavailable"))?
        };
        if let Some(workspace) = &restored.review_workspace {
            workspace.restore_export_settings(config);
        }
        *canvas = restored;
        return Ok(());
    }
    if action == ReviewDocumentAction::PreserveCopy {
        let mut preserved = aligned(canvas);
        let mut workspace = ReviewWorkspace::draft(&preserved)?;
        workspace.reserve(config, base)?;
        let _lock = WorkspaceLock::acquire(&workspace)?;
        let image = workspace.bind_image(&preserved, config, 1)?;
        workspace.documents[0].image_revision = image;
        commit_for_canvas(&mut workspace, canvas)?;
        preserved.review_workspace = Some(workspace);
        preserved.history.clear();
        preserved.is_dirty = true;
        *canvas = preserved;
        return Ok(());
    }
    let live = aligned(canvas);
    let mut workspace =
        canvas.review_workspace.clone().map(Ok).unwrap_or_else(|| ReviewWorkspace::draft(&live))?;
    workspace.reserve(config, base)?;
    if canvas.review_workspace.is_none() {
        canvas.review_workspace = Some(workspace.clone());
    }
    let _lock = WorkspaceLock::acquire(&workspace)?;
    workspace.assert_current()?;
    if workspace.images.is_empty() {
        let binding = workspace.bind_image(&live, config, 1)?;
        workspace.documents[0].image_revision = binding;
        if canvas.review_workspace.as_ref().is_some_and(|ws| ws.generation == 0) {
            canvas.review_workspace = Some(workspace.clone());
        }
    }
    if action != ReviewDocumentAction::UpdateImage
        && workspace.selected.is_some()
        && !workspace.source_matches(&live, config)?
    {
        return Err(error(
            "Source image or output geometry changed. Use Update image for this document before switching or creating a review.",
        ));
    }
    workspace.capture_active(&live)?;
    let mut cleanup = None;
    match action {
        ReviewDocumentAction::PreserveCopy
        | ReviewDocumentAction::ReloadSaved
        | ReviewDocumentAction::RecoverPrevious => unreachable!(),
        ReviewDocumentAction::Create => {
            if workspace.documents.len() >= MAX_RECORDS {
                return Err(error("Review document limit reached"));
            }
            let id = workspace
                .documents
                .iter()
                .map(|d| d.id)
                .max()
                .unwrap_or(0)
                .checked_add(1)
                .ok_or_else(|| error("Document ID overflow"))?;
            let mut blank = CanvasState::from_color_image(live.bake_redacted_image());
            blank.overview_notes.clear();
            let image = workspace.bind_image(&blank, config, id)?;
            workspace.documents.push(ReviewDocument {
                namespace: workspace.id.clone(),
                id,
                title: format!("Review {id}"),
                image_revision: image,
                revision: 1,
                tombstone: false,
                exported_revision: None,
                last_smart: false,
                require_image_copy: false,
                reference_name: None,
                reference_dimensions: [1, 1],
                reference_scale: [1.0, 1.0],
                metadata: metadata(&blank, &format!("{}-review-{id}.png", workspace.id))?,
                markdown: Artifact::default(),
                smart_png: Artifact::default(),
            });
            workspace.selected = Some(id);
        }
        ReviewDocumentAction::Select(id) | ReviewDocumentAction::Restore(id) => {
            let index = workspace
                .documents
                .iter()
                .position(|d| d.id == id)
                .ok_or_else(|| error("Review document does not exist"))?;
            if workspace.documents[index].tombstone {
                let doc = &workspace.documents[index];
                let md = read_optional(&workspace.owned(&doc.markdown_name())?)?;
                let smart = read_optional(&workspace.owned(&doc.smart_png_name())?)?;
                if md.is_some() {
                    verify_file(
                        &workspace.owned(&doc.markdown_name())?,
                        doc.markdown.expected.as_deref(),
                        doc.markdown.pending.as_deref(),
                    )?;
                }
                if smart.is_some() {
                    verify_file(
                        &workspace.owned(&doc.smart_png_name())?,
                        doc.smart_png.expected.as_deref(),
                        doc.smart_png.pending.as_deref(),
                    )?;
                }
                workspace.documents[index].markdown = Artifact { expected: md, pending: None };
                workspace.documents[index].smart_png = Artifact { expected: smart, pending: None };
                workspace.documents[index].exported_revision = None;
            }
            let doc = &mut workspace.documents[index];
            if matches!(action, ReviewDocumentAction::Select(_)) && doc.tombstone {
                return Err(error("Review document is deleted"));
            }
            doc.tombstone = false;
            workspace.selected = Some(id);
        }
        ReviewDocumentAction::Delete(id) => {
            let index = workspace
                .documents
                .iter()
                .position(|d| d.id == id && !d.tombstone)
                .ok_or_else(|| error("Review document does not exist"))?;
            let doc = &workspace.documents[index];
            verify_file(
                &workspace.owned(&doc.markdown_name())?,
                doc.markdown.expected.as_deref(),
                doc.markdown.pending.as_deref(),
            )?;
            verify_file(
                &workspace.owned(&doc.smart_png_name())?,
                doc.smart_png.expected.as_deref(),
                doc.smart_png.pending.as_deref(),
            )?;
            cleanup = Some((doc.markdown_name(), doc.smart_png_name()));
            workspace.documents[index].tombstone = true;
            if workspace.selected == Some(id) {
                workspace.selected =
                    workspace.documents.iter().find(|d| !d.tombstone).map(|d| d.id);
            }
        }
        ReviewDocumentAction::UpdateImage => {
            let index = workspace.active_index()?;
            let image = workspace.bind_image(&live, config, workspace.documents[index].id)?;
            workspace.documents[index].image_revision = image;
            workspace.documents[index].reference_name = None;
            workspace.documents[index].require_image_copy = true;
            workspace.documents[index].reference_dimensions = [1, 1];
            workspace.documents[index].reference_scale = [1.0, 1.0];
            workspace.documents[index].revision = workspace.documents[index]
                .revision
                .checked_add(1)
                .ok_or_else(|| error("Document revision overflow"))?;
            workspace.documents[index].exported_revision = None;
        }
    }
    // Validate the complete target before committing or replacing the live canvas.
    let mut restored = workspace.load_document(workspace.selected)?;
    commit_for_canvas(&mut workspace, canvas)?;
    restored.review_workspace = Some(workspace.clone());
    if let Some(doc) = workspace.active() {
        let image = workspace.image(doc.image_revision)?;
        config.composite_export = image.composite;
        config.image_optimization = image.optimization;
    }
    if matches!(action, ReviewDocumentAction::Select(_) | ReviewDocumentAction::Create) {
        restored.viewport.zoom = canvas.viewport.zoom;
        restored.viewport.pan_offset = canvas.viewport.pan_offset;
        restored.viewport.last_viewport_rect = canvas.viewport.last_viewport_rect;
    }
    *canvas = restored;
    if let Some((md, smart)) = cleanup {
        for name in [md, smart] {
            let path = workspace.owned(&name)?;
            #[cfg(test)]
            if TEST_WRITE_FAILURE.with(|fault| fault.borrow().as_deref() == Some(name.as_str())) {
                TEST_WRITE_FAILURE.with(|fault| *fault.borrow_mut() = None);
                return Err(error("Document saved; injected deleted artifact cleanup failure"));
            }
            if path.exists() {
                fs::remove_file(path).map_err(|e| {
                    error(format!("Document saved; deleted artifact cleanup failed: {e}"))
                })?;
            }
        }
    }
    Ok(())
}

/// Saves structured edits without regenerating exports, for image-tab switches and safe replacement.
pub fn persist_edits(
    canvas: &mut CanvasState,
    config: &SoulSnipConfig,
) -> Result<(), SmartPngError> {
    let Some(mut workspace) = canvas.review_workspace.clone() else {
        return Ok(());
    };
    if canvas.drag_mode.is_some() {
        return Err(error("Finish the current interaction before leaving this image."));
    }
    let live = aligned(canvas);
    if workspace.selected.is_some() && !workspace.source_matches(&live, config)? {
        return Err(error(
            "Update image for this document before leaving this image; source or output geometry changed.",
        ));
    }
    let _lock = WorkspaceLock::acquire(&workspace)?;
    workspace.assert_current()?;
    workspace.capture_active(&live)?;
    commit_for_canvas(&mut workspace, canvas)?;
    canvas.review_workspace = Some(workspace);
    Ok(())
}

pub(crate) fn persist_prompt_notes(
    canvas: &mut CanvasState,
    config: &SoulSnipConfig,
    base: &str,
    reference: &smart_png::ReviewExportIdentity,
    text: &str,
) -> Result<(), SmartPngError> {
    if canvas.drag_mode.is_some() {
        return Err(error("Finish the current interaction before saving prompt notes."));
    }
    let live = aligned(canvas);
    if smart_png::encode_color_image_to_png(&live.bake_redacted_image())? != reference.source_png {
        return Err(error("Image changed; export the current image before copying prompt notes."));
    }
    let mut workspace =
        canvas.review_workspace.clone().map(Ok).unwrap_or_else(|| ReviewWorkspace::draft(&live))?;
    workspace.reserve(config, base)?;
    if canvas.review_workspace.is_none() {
        canvas.review_workspace = Some(workspace.clone());
    }
    let _lock = WorkspaceLock::acquire(&workspace)?;
    workspace.assert_current()?;
    let index = workspace.active_index()?;
    if workspace.images.is_empty() {
        let image = workspace.bind_image(&live, config, workspace.documents[index].id)?;
        workspace.documents[index].image_revision = image;
        canvas.review_workspace = Some(workspace.clone());
    }
    if workspace.image(workspace.documents[index].image_revision)?.source != reference.source_png {
        return Err(error("Image reference belongs to a different review source"));
    }
    workspace.capture_active(&live)?;
    let name = reference
        .image_path
        .file_name()
        .and_then(|value| value.to_str())
        .ok_or_else(|| error("Image reference has no filename"))?;
    if name.is_empty() || name.contains(['/', '\\', ':']) || name.chars().any(|c| c.is_control()) {
        return Err(error("Invalid image reference filename"));
    }
    let doc = workspace.documents[index].clone();
    let path = workspace.owned(&doc.markdown_name())?;
    let previous =
        verify_file(&path, doc.markdown.expected.as_deref(), doc.markdown.pending.as_deref())?;
    let desired = text.as_bytes().to_vec();
    workspace.documents[index].markdown =
        Artifact { expected: previous, pending: Some(desired.clone()) };
    workspace.documents[index].reference_name = Some(name.to_owned());
    workspace.documents[index].reference_dimensions = reference.dimensions;
    workspace.documents[index].reference_scale = reference.coordinate_scale;
    workspace.documents[index].exported_revision = None;
    commit_for_canvas(&mut workspace, canvas)?;
    canvas.review_workspace = Some(workspace.clone());
    let result = (|| {
        verify_file(
            &path,
            workspace.documents[index].markdown.expected.as_deref(),
            Some(&desired),
        )?;
        atomic_replace(&path, &desired)?;
        workspace.documents[index].markdown = Artifact { expected: Some(desired), pending: None };
        workspace.commit()
    })();
    if let Err(error) = result {
        return Err(self::error(format!("Document saved; Markdown export failed: {error}")));
    }
    canvas.review_workspace = Some(workspace);
    Ok(())
}

pub(crate) fn copy_document(
    canvas: &mut CanvasState,
    margin: &mut crate::review_margin::ReviewMarginState,
    config: &SoulSnipConfig,
    clipboard: &mut crate::clipboard::ClipboardPipeline,
) -> Result<smart_png::QuickCopyExportReceipt, SmartPngError> {
    write_document(canvas, margin, config, clipboard, true)
}

pub(crate) fn save_document(
    canvas: &mut CanvasState,
    margin: &mut crate::review_margin::ReviewMarginState,
    config: &SoulSnipConfig,
    clipboard: &mut crate::clipboard::ClipboardPipeline,
) -> Result<smart_png::QuickCopyExportReceipt, SmartPngError> {
    write_document(canvas, margin, config, clipboard, false)
}

fn write_document(
    canvas: &mut CanvasState,
    margin: &mut crate::review_margin::ReviewMarginState,
    config: &SoulSnipConfig,
    clipboard: &mut crate::clipboard::ClipboardPipeline,
    publish: bool,
) -> Result<smart_png::QuickCopyExportReceipt, SmartPngError> {
    if canvas.drag_mode.is_some() {
        return Err(error("Finish the canvas interaction before copying a review."));
    }
    let name = ReviewWorkspace::normalize_image_name(&margin.export_base_name)?;
    let live = aligned(canvas);
    let mut workspace =
        canvas.review_workspace.clone().map(Ok).unwrap_or_else(|| ReviewWorkspace::draft(&live))?;
    workspace.reserve(config, &margin.export_base_name)?;
    if canvas.review_workspace.is_none() {
        canvas.review_workspace = Some(workspace.clone());
    }
    let _lock = WorkspaceLock::acquire(&workspace)?;
    workspace.assert_current()?;
    let index = workspace.active_index()?;
    workspace.display_name = Some(name.clone());
    if workspace.images.is_empty() {
        let image = workspace.bind_image(&live, config, workspace.documents[index].id)?;
        workspace.documents[index].image_revision = image;
        canvas.review_workspace = Some(workspace.clone());
    }
    if !workspace.source_matches(&live, config)?
        || (publish
            && config.quick_clip_mode() != QuickClipMode::SmartPng
            && workspace.image_update_needed(&live, config))
    {
        return Err(error(
            "Image changed. Use Update image for this document before copying. Existing documents and images are unchanged.",
        ));
    }
    workspace.capture_active(&live)?;
    let doc = workspace.documents[index].clone();
    let image = workspace.image(doc.image_revision)?.clone();
    verify_file(&workspace.owned(&image.source_name())?, Some(&image.source), None)?;
    verify_file(&workspace.owned(&image.output_name())?, Some(&image.output), None)?;
    let md_path = workspace.owned(&doc.markdown_name())?;
    let smart_path = workspace.owned(&doc.smart_png_name())?;
    let image_path = workspace.owned(&image.output_name())?;
    let md_previous =
        verify_file(&md_path, doc.markdown.expected.as_deref(), doc.markdown.pending.as_deref())?;
    let smart_previous = verify_file(
        &smart_path,
        doc.smart_png.expected.as_deref(),
        doc.smart_png.pending.as_deref(),
    )?;
    let mut view = smart_png::manifest_canvas_for_image(&live, image.dimensions, image.scale);
    view.document_name = workspace.image_name().unwrap_or_else(|| image.output_name());
    let manifest_config =
        crate::manifest::ManifestExportConfig::for_target_png(&image.output_name());
    let manifest = crate::manifest::build_structured_markdown_manifest(&view, &manifest_config);
    let markdown = manifest.markdown.as_bytes().to_vec();
    let smart = live.export_smart_png_for_target(
        &workspace.image_name().unwrap_or_else(|| doc.smart_png_name()),
        &doc.smart_png_name(),
        false,
    )?;
    workspace.documents[index].markdown =
        Artifact { expected: md_previous, pending: Some(markdown.clone()) };
    workspace.documents[index].smart_png =
        Artifact { expected: smart_previous, pending: Some(smart.clone()) };
    // Structured edits become durable before either derived document is changed.
    commit_for_canvas(&mut workspace, canvas)?;
    canvas.review_workspace = Some(workspace.clone());
    let export_result = (|| {
        verify_file(
            &md_path,
            workspace.documents[index].markdown.expected.as_deref(),
            Some(&markdown),
        )?;
        atomic_replace(&md_path, &markdown)?;
        verify_file(
            &smart_path,
            workspace.documents[index].smart_png.expected.as_deref(),
            Some(&smart),
        )?;
        atomic_replace(&smart_path, &smart)?;
        workspace.documents[index].markdown = Artifact { expected: Some(markdown), pending: None };
        workspace.documents[index].smart_png = Artifact { expected: Some(smart), pending: None };
        workspace.documents[index].exported_revision = Some(workspace.documents[index].revision);
        workspace.documents[index].last_smart = config.quick_clip_mode() == QuickClipMode::SmartPng;
        if !publish
            && workspace.documents[index].reference_name.is_none()
            && !workspace.documents[index].require_image_copy
        {
            let smart_reference = !publish || config.quick_clip_mode() == QuickClipMode::SmartPng;
            workspace.documents[index].require_image_copy = false;
            workspace.documents[index].reference_name =
                Some(if smart_reference { doc.smart_png_name() } else { image.output_name() });
            workspace.documents[index].reference_dimensions = if smart_reference {
                [doc.metadata.image_width as usize, doc.metadata.image_height as usize]
            } else {
                image.dimensions
            };
            workspace.documents[index].reference_scale =
                if smart_reference { [1.0, 1.0] } else { image.scale };
        }
        workspace.commit()
    })();
    if let Err(e) = export_result {
        return Err(error(format!("Document saved; export failed: {e}")));
    }
    canvas.review_workspace = Some(workspace.clone());
    margin.last_exported_manifest = Some(crate::manifest::ManifestExportOutcome::Generated {
        manifest: manifest.clone(),
        written_path: Some(md_path.clone()),
    });
    margin.export_base_name = name;
    canvas.document_name = workspace.image_name().unwrap();
    let mode = config.quick_clip_mode();
    let smart_mode = mode == QuickClipMode::SmartPng;
    let saved_png_path = if smart_mode { smart_path.clone() } else { image_path.clone() };
    if workspace.documents[index].require_image_copy {
        margin.last_export_identity = None;
    }
    let clipboard_receipt = if publish {
        Some(
            match mode {
                QuickClipMode::SmartPng => clipboard.copy_files(&[smart_path]),
                QuickClipMode::Files => clipboard.copy_files(&[image_path, md_path.clone()]),
                QuickClipMode::Path => clipboard.copy_plain_text_path(if manifest.has_user_notes {
                    &md_path
                } else {
                    &image_path
                }),
            }
            .map_err(|e| error(format!("Document saved; clipboard copy failed: {e}")))?,
        )
    } else {
        None
    };
    if publish {
        let published = &mut workspace.documents[index];
        published.reference_name =
            Some(if smart_mode { doc.smart_png_name() } else { image.output_name() });
        published.reference_dimensions = if smart_mode {
            [doc.metadata.image_width as usize, doc.metadata.image_height as usize]
        } else {
            image.dimensions
        };
        published.reference_scale = if smart_mode { [1.0, 1.0] } else { image.scale };
        published.require_image_copy = false;
        workspace.commit().map_err(|err| error(format!("Document saved; clipboard copied, but image reference could not be saved: {err}. Copy again before Prompt Only.")))?;
        canvas.review_workspace = Some(workspace.clone());
    }
    margin.last_export_identity = workspace.prompt_identity(canvas).ok();
    let receipt = smart_png::QuickCopyExportReceipt {
        export_base_name: doc.title,
        saved_png_path,
        saved_md_path: if mode == QuickClipMode::Files
            || (mode == QuickClipMode::Path && manifest.has_user_notes)
        {
            Some(md_path)
        } else {
            None
        },
        clip_mode: mode,
        composite_export: !smart_mode && image.composite,
        image_optimization: if smart_mode {
            ImageOptimizationPreset::Original
        } else {
            image.optimization
        },
        exported_dimensions: if smart_mode {
            [live.viewport.image_size.x as usize, live.viewport.image_size.y as usize]
        } else {
            image.dimensions
        },
        clipboard_receipt,
    };
    margin.last_quick_copy_receipt = Some(receipt.clone());
    Ok(receipt)
}

#[cfg(test)]
#[path = "review_documents_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "review_documents_comment_tests.rs"]
mod comment_tests;
