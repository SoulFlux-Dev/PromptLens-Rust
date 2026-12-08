//! Real-time cursor magnifier loupe sampling and RGB/Hex color inspection.

use egui::{Align2, Color32, CornerRadius, FontId, Pos2, Rect, Stroke, StrokeKind, vec2};

use super::{FrozenDesktopSnapshot, LOUPE_MAGNIFICATION_8X, LOUPE_MAGNIFICATION_10X};
use crate::theme::SoulSnipPalette;

/// Real-time 8x/10x pixel grid and center-pixel RGB/Hex inspector sample extracted from the native
/// `FrozenDesktopSnapshot::image` centered on the cursor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoupeSample {
    /// Clamped pixel coordinate `[px, py]` in `snapshot.image` at the exact center of the loupe.
    pub center_pixel: [u32; 2],
    /// Physical virtual desktop coordinate `[phys_x, phys_y]` corresponding to `center_pixel`.
    pub physical_coords: [i32; 2],
    /// Unmultiplied RGBA color of the center pixel under the cursor.
    pub center_color: Color32,
    /// `[R, G, B]` byte channels of the center pixel.
    pub rgb: [u8; 3],
    /// Uppercase 6-digit hexadecimal color code formatted as `"#RRGGBB"`.
    pub hex_color: String,
    /// Active magnification factor (`8` for 8x or `10` for 10x; defaults to `10`).
    pub magnification: u32,
    /// Odd pixel grid dimension `(2 * sample_radius + 1)` (e.g., `15` for a 15x15 pixel grid).
    pub grid_dimension: usize,
    /// Row-major `grid_dimension * grid_dimension` native pixels sampled around `center_pixel`.
    pub grid_pixels: Vec<Color32>,
}

/// Single authority for interactive snip magnifier loupe RGB/Hex formatting, magnification normalization,
/// pixel neighborhood sampling, corner-flipping panel rect placement, and HUD rendering.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MagnifierLoupe;

impl MagnifierLoupe {
    /// Formats a `Color32` into an uppercase `#RRGGBB` hex string.
    pub fn format_rgb_hex(color: Color32) -> String {
        format!("#{:02X}{:02X}{:02X}", color.r(), color.g(), color.b())
    }

    /// Formats a `Color32` into a human-readable `RGB(r, g, b)` inspector label.
    pub fn format_rgb_tuple_label(color: Color32) -> String {
        format!("RGB({}, {}, {})", color.r(), color.g(), color.b())
    }

    /// Normalizes a requested loupe magnification factor to one of the supported 8x (`LOUPE_MAGNIFICATION_8X`)
    /// or 10x (`LOUPE_MAGNIFICATION_10X`) zoom levels.
    pub fn normalize_loupe_magnification(magnification: u32) -> u32 {
        if magnification == LOUPE_MAGNIFICATION_8X {
            LOUPE_MAGNIFICATION_8X
        } else {
            LOUPE_MAGNIFICATION_10X
        }
    }

    /// Samples a `(2 * sample_radius + 1) x (2 * sample_radius + 1)` pixel grid directly from the full-resolution
    /// `snapshot.image` centered on `center_px` at 8x/10x magnification.
    pub fn sample_magnifier_loupe(
        snapshot: &FrozenDesktopSnapshot,
        center_px: [u32; 2],
        magnification: u32,
        sample_radius: u32,
    ) -> LoupeSample {
        let snap_w = snapshot.image.size[0].max(1);
        let snap_h = snapshot.image.size[1].max(1);
        let cx = (center_px[0] as usize).min(snap_w - 1);
        let cy = (center_px[1] as usize).min(snap_h - 1);

        let radius = sample_radius.clamp(1, 15) as isize;
        let grid_dimension = (radius as usize) * 2 + 1;
        let mut grid_pixels = Vec::with_capacity(grid_dimension * grid_dimension);

        for dy in -radius..=radius {
            let sy = (cy as isize + dy).clamp(0, (snap_h - 1) as isize) as usize;
            let row_offset = sy * snap_w;
            for dx in -radius..=radius {
                let sx = (cx as isize + dx).clamp(0, (snap_w - 1) as isize) as usize;
                let color =
                    snapshot.image.pixels.get(row_offset + sx).copied().unwrap_or(Color32::BLACK);
                grid_pixels.push(color);
            }
        }

        let center_color =
            snapshot.image.pixels.get(cy * snap_w + cx).copied().unwrap_or(Color32::BLACK);
        let rgb = [center_color.r(), center_color.g(), center_color.b()];
        let hex_color = MagnifierLoupe::format_rgb_hex(center_color);
        let mag = MagnifierLoupe::normalize_loupe_magnification(magnification);

        let norm_x = cx as f32 / snap_w as f32;
        let norm_y = cy as f32 / snap_h as f32;
        let phys_x = snapshot
            .virtual_bounds
            .min_x
            .saturating_add((norm_x * snapshot.virtual_bounds.width() as f32).round() as i32);
        let phys_y = snapshot
            .virtual_bounds
            .min_y
            .saturating_add((norm_y * snapshot.virtual_bounds.height() as f32).round() as i32);

        LoupeSample {
            center_pixel: [cx as u32, cy as u32],
            physical_coords: [phys_x, phys_y],
            center_color,
            rgb,
            hex_color,
            magnification: mag,
            grid_dimension,
            grid_pixels,
        }
    }

    /// Computes the screen-space `(panel_rect, grid_rect)` for the interactive magnifier loupe card near `cursor_pos`,
    /// automatically flipping across the cursor when approaching the right or bottom edges of `overlay_rect`.
    pub fn compute_loupe_panel_rect(
        cursor_pos: Pos2,
        overlay_rect: Rect,
        grid_dimension: usize,
        magnification: u32,
    ) -> (Rect, Rect) {
        let mag = MagnifierLoupe::normalize_loupe_magnification(magnification) as f32;
        let dim = grid_dimension.max(3) as f32;
        let grid_side = dim * mag;
        let padding = 8.0;
        let footer_height = 54.0;
        let panel_w = (grid_side + padding * 2.0).max(156.0);
        let panel_h = grid_side + padding * 2.0 + footer_height;
        let cursor_offset = 24.0;

        let mut x = cursor_pos.x + cursor_offset;
        let mut y = cursor_pos.y + cursor_offset;

        if x + panel_w > overlay_rect.max.x - 8.0 {
            x = (cursor_pos.x - cursor_offset - panel_w).max(overlay_rect.min.x + 8.0);
        }
        if y + panel_h > overlay_rect.max.y - 8.0 {
            y = (cursor_pos.y - cursor_offset - panel_h).max(overlay_rect.min.y + 8.0);
        }

        let panel_rect = Rect::from_min_size(Pos2::new(x, y), vec2(panel_w, panel_h));
        let grid_x = panel_rect.center().x - grid_side * 0.5;
        let grid_y = panel_rect.min.y + padding;
        let grid_rect = Rect::from_min_size(Pos2::new(grid_x, grid_y), vec2(grid_side, grid_side));
        (panel_rect, grid_rect)
    }

    /// Renders the 8x/10x magnified pixel grid loupe, sub-pixel center reticle, RGB/Hex color inspector swatch,
    /// and live coordinate badge onto `painter`.
    pub fn render_magnifier_loupe(
        painter: &egui::Painter,
        palette: &SoulSnipPalette,
        overlay_rect: Rect,
        cursor_pos: Pos2,
        sample: &LoupeSample,
    ) -> Rect {
        let (panel_rect, grid_rect) = MagnifierLoupe::compute_loupe_panel_rect(
            cursor_pos,
            overlay_rect,
            sample.grid_dimension,
            sample.magnification,
        );

        // Outer elevated loupe card
        painter.rect(
            panel_rect,
            CornerRadius::same(6),
            palette.panel_bg,
            Stroke::new(1.5, palette.border_focused_stroke),
            StrokeKind::Inside,
        );

        let dim = sample.grid_dimension.max(1);
        let cell_size = sample.magnification as f32;
        let grid_line_stroke = Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 24));

        // Paint magnified source pixels
        for gy in 0..dim {
            for gx in 0..dim {
                let color =
                    sample.grid_pixels.get(gy * dim + gx).copied().unwrap_or(Color32::BLACK);
                let cell_min = Pos2::new(
                    grid_rect.min.x + gx as f32 * cell_size,
                    grid_rect.min.y + gy as f32 * cell_size,
                );
                let cell_rect = Rect::from_min_size(cell_min, vec2(cell_size, cell_size));
                painter.rect_filled(cell_rect, CornerRadius::ZERO, color);
            }
        }

        // Paint pixel grid lines across the magnified viewport
        for i in 0..=dim {
            let offset = i as f32 * cell_size;
            let vx = grid_rect.min.x + offset;
            let hy = grid_rect.min.y + offset;
            painter.line_segment(
                [Pos2::new(vx, grid_rect.min.y), Pos2::new(vx, grid_rect.max.y)],
                grid_line_stroke,
            );
            painter.line_segment(
                [Pos2::new(grid_rect.min.x, hy), Pos2::new(grid_rect.max.x, hy)],
                grid_line_stroke,
            );
        }

        // Outer border around the pixel grid
        painter.rect_stroke(
            grid_rect,
            CornerRadius::ZERO,
            Stroke::new(1.0, palette.border_stroke),
            StrokeKind::Outside,
        );

        // Highlight the center pixel reticle (cursor sub-pixel target)
        let center_idx = dim / 2;
        let center_cell = Rect::from_min_size(
            Pos2::new(
                grid_rect.min.x + center_idx as f32 * cell_size,
                grid_rect.min.y + center_idx as f32 * cell_size,
            ),
            vec2(cell_size, cell_size),
        );
        painter.rect_stroke(
            center_cell.expand(1.0),
            CornerRadius::ZERO,
            Stroke::new(1.5, Color32::WHITE),
            StrokeKind::Outside,
        );
        painter.rect_stroke(
            center_cell,
            CornerRadius::ZERO,
            Stroke::new(1.5, palette.accent_primary),
            StrokeKind::Inside,
        );

        // Footer color swatch + Hex/RGB inspector + coordinates
        let swatch_rect = Rect::from_min_size(
            Pos2::new(panel_rect.min.x + 8.0, grid_rect.max.y + 7.0),
            vec2(22.0, 22.0),
        );
        painter.rect(
            swatch_rect,
            CornerRadius::same(4),
            sample.center_color,
            Stroke::new(1.0, Color32::WHITE),
            StrokeKind::Inside,
        );

        let hex_and_zoom = format!("{}  ({}x)", sample.hex_color, sample.magnification);
        painter.text(
            Pos2::new(swatch_rect.max.x + 7.0, swatch_rect.min.y + 1.0),
            Align2::LEFT_TOP,
            hex_and_zoom,
            FontId::monospace(11.0),
            palette.text_primary,
        );

        let rgb_label = MagnifierLoupe::format_rgb_tuple_label(sample.center_color);
        painter.text(
            Pos2::new(swatch_rect.max.x + 7.0, swatch_rect.min.y + 13.0),
            Align2::LEFT_TOP,
            rgb_label,
            FontId::monospace(9.5),
            palette.text_secondary,
        );

        let coord_label =
            format!("X: {}  Y: {} px", sample.physical_coords[0], sample.physical_coords[1]);
        painter.text(
            Pos2::new(panel_rect.min.x + 8.0, swatch_rect.max.y + 6.0),
            Align2::LEFT_TOP,
            coord_label,
            FontId::monospace(10.0),
            palette.accent_primary,
        );

        panel_rect
    }

    /// Normalizes a requested magnification factor to `8` or `10`.
    pub fn normalize_magnification(magnification: u32) -> u32 {
        Self::normalize_loupe_magnification(magnification)
    }

    /// Samples a square pixel neighborhood from `snapshot` around `center_px`.
    pub fn sample(
        snapshot: &FrozenDesktopSnapshot,
        center_px: [u32; 2],
        magnification: u32,
        sample_radius: u32,
    ) -> LoupeSample {
        Self::sample_magnifier_loupe(snapshot, center_px, magnification, sample_radius)
    }

    /// Computes the non-overlapping HUD panel rect and pixel grid rect for the magnifier loupe.
    pub fn compute_panel_rect(
        cursor_pos: Pos2,
        overlay_rect: Rect,
        grid_dimension: usize,
        magnification: u32,
    ) -> (Rect, Rect) {
        Self::compute_loupe_panel_rect(cursor_pos, overlay_rect, grid_dimension, magnification)
    }

    /// Renders the interactive magnifier loupe HUD panel.
    pub fn render(
        painter: &egui::Painter,
        palette: &SoulSnipPalette,
        overlay_rect: Rect,
        cursor_pos: Pos2,
        sample: &LoupeSample,
    ) -> Rect {
        Self::render_magnifier_loupe(painter, palette, overlay_rect, cursor_pos, sample)
    }
}
