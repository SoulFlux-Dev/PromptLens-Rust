//! Export image optimization and composite review-margin rendering.

use egui::{Color32, ColorImage};

use super::COMPOSITE_MARGIN_EXPORT_WIDTH_PX;
use crate::canvas::{AnnotationItem, AnnotationScene};
use crate::config::ImageOptimizationPreset;

/// Scales `image` proportionally according to `preset` (`Opt: 1600`, `Opt: 1280`, or `Opt: Orig`).
///
/// Preserves the original resolution when `preset` is `ImageOptimizationPreset::Original` or when the longest
/// dimension of `image` is already less than or equal to the preset's maximum dimension.
pub fn optimize_image_for_export(
    image: &ColorImage,
    preset: ImageOptimizationPreset,
) -> ColorImage {
    let src_w = image.width().max(1);
    let src_h = image.height().max(1);
    let Some(max_dim_u32) = preset.max_dimension_px() else {
        return image.clone();
    };
    let max_dim = (max_dim_u32 as usize).max(1);
    let longest = src_w.max(src_h);
    if longest <= max_dim {
        return image.clone();
    }

    let scale = (max_dim as f64) / (longest as f64);
    let dst_w = ((src_w as f64 * scale).round() as usize).clamp(1, max_dim);
    let dst_h = ((src_h as f64 * scale).round() as usize).clamp(1, max_dim);

    let mut pixels = vec![Color32::BLACK; dst_w * dst_h];
    for dy in 0..dst_h {
        let sy = ((dy * src_h) / dst_h).min(src_h - 1);
        for dx in 0..dst_w {
            let sx = ((dx * src_w) / dst_w).min(src_w - 1);
            pixels[dy * dst_w + dx] = image.pixels[sy * src_w + sx];
        }
    }

    ColorImage {
        size: [dst_w, dst_h],
        source_size: egui::Vec2::new(dst_w as f32, dst_h as f32),
        pixels,
    }
}

/// Renders the exported image for `Comp: Off` vs `Comp: On`.
///
/// - When `composite_enabled == false` (`Comp: Off`), returns `canvas_image.clone()`.
/// - When `composite_enabled == true` (`Comp: On`), appends a `COMPOSITE_MARGIN_EXPORT_WIDTH_PX`-wide
///   side-by-side review margin column displaying the overview indicator and color-coded annotation cards.
pub fn render_composite_export_image(
    canvas_image: &ColorImage,
    annotations: &[AnnotationItem],
    overview_notes: &str,
    composite_enabled: bool,
) -> ColorImage {
    if !composite_enabled {
        return canvas_image.clone();
    }

    let src_w = canvas_image.width().max(1);
    let src_h = canvas_image.height().max(1);
    let dst_w = src_w + COMPOSITE_MARGIN_EXPORT_WIDTH_PX;
    let dst_h = src_h.max(120);

    let panel_bg = Color32::from_rgb(24, 28, 36);
    let sep_color = Color32::from_rgb(58, 66, 82);
    let header_bg = Color32::from_rgb(32, 38, 49);
    let card_bg = Color32::from_rgb(35, 41, 53);

    let mut pixels = vec![panel_bg; dst_w * dst_h];

    // Copy canvas image into left column
    for y in 0..src_h {
        let src_row = &canvas_image.pixels[y * src_w..(y + 1) * src_w];
        let dst_row = &mut pixels[y * dst_w..y * dst_w + src_w];
        dst_row.copy_from_slice(src_row);
    }

    // Paint vertical separator rule at x == src_w
    for y in 0..dst_h {
        pixels[y * dst_w + src_w] = sep_color;
    }

    // Paint top header strip inside margin column
    let header_h = 28.min(dst_h);
    for y in 0..header_h {
        for x in (src_w + 1)..dst_w {
            pixels[y * dst_w + x] = header_bg;
        }
    }

    let mut cursor_y = header_h + 10;
    let card_left = src_w + 12;
    let card_right = dst_w.saturating_sub(12).max(card_left + 1);

    let has_overview = !overview_notes.trim().is_empty()
        || annotations.iter().any(AnnotationItem::is_overview_reference);
    if has_overview && cursor_y + 24 < dst_h {
        let accent = Color32::from_rgb(76, 154, 255);
        for y in cursor_y..(cursor_y + 24).min(dst_h) {
            for x in card_left..card_right {
                pixels[y * dst_w + x] = if x < card_left + 6 { accent } else { card_bg };
            }
        }
        cursor_y += 32;
    }

    // Paint a color-coded card block for each consolidated review card group
    for group in AnnotationScene::build_consolidated_review_groups(annotations) {
        if cursor_y + 24 >= dst_h {
            break;
        }
        let primary_color = group.primary_item().color;
        for y in cursor_y..(cursor_y + 24).min(dst_h) {
            for x in card_left..card_right {
                pixels[y * dst_w + x] = if x < card_left + 6 { primary_color } else { card_bg };
            }
        }
        cursor_y += 30;
    }

    ColorImage {
        size: [dst_w, dst_h],
        source_size: egui::Vec2::new(dst_w as f32, dst_h as f32),
        pixels,
    }
}
