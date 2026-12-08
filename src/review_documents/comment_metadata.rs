//! Comment metadata serialization and normalization for review document revisions.

use super::*;

/// Catalog revisions already own the flattened, masked raster. Retain only
/// target identity and geometry here, never hidden image recovery pixels.
pub(super) fn flattened(
    canvas: &CanvasState,
    name: &str,
) -> Result<SmartPngMetadata, SmartPngError> {
    let mut source = canvas.clone();
    source.review_workspace = None;
    source.scene.flattened_image_targets.extend(
        source
            .raster
            .pasted_layers
            .iter()
            .map(|layer| crate::canvas::FlattenedImageTarget { id: layer.id, rect: layer.rect }),
    );
    source.raster.pasted_layers.clear();
    let mut metadata = SmartPngMetadata::from_canvas(&source, name, false)?;
    metadata.clean_png_b64 = None;
    metadata.zoom = 1.0;
    metadata.pan_offset = [0.0, 0.0];
    Ok(metadata)
}
