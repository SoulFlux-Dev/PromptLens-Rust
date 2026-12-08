//! SoulSnip color palette, egui dark theme configuration, and font fallback setup.

use egui::{Color32, Context, CornerRadius, FontDefinitions, FontFamily, Stroke, Visuals};

/// Authoritative color palette for SoulSnip dark studio chrome and canvas UI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SoulSnipPalette {
    pub window_bg: Color32,
    pub titlebar_bg: Color32,
    pub canvas_well_bg: Color32,
    pub panel_bg: Color32,
    pub border_stroke: Color32,
    pub border_focused_stroke: Color32,
    pub text_primary: Color32,
    pub text_secondary: Color32,
    pub accent_primary: Color32,
    pub control_hover_bg: Color32,
    pub close_hover_bg: Color32,
}

impl Default for SoulSnipPalette {
    fn default() -> Self {
        Self {
            window_bg: Color32::from_rgb(22, 24, 29),
            titlebar_bg: Color32::from_rgb(28, 31, 38),
            canvas_well_bg: Color32::from_rgb(16, 18, 22),
            panel_bg: Color32::from_rgb(25, 28, 34),
            border_stroke: Color32::from_rgb(54, 60, 74),
            border_focused_stroke: Color32::from_rgb(88, 166, 255),
            text_primary: Color32::from_rgb(235, 239, 245),
            text_secondary: Color32::from_rgb(154, 164, 178),
            accent_primary: Color32::from_rgb(56, 139, 253),
            control_hover_bg: Color32::from_rgb(48, 54, 66),
            close_hover_bg: Color32::from_rgb(218, 54, 51),
        }
    }
}

impl SoulSnipPalette {
    /// Returns high-contrast text color (per bvy-ui-009).
    pub fn contrast_text(&self, background: Color32) -> Color32 {
        let r = background.r() as f32;
        let g = background.g() as f32;
        let b = background.b() as f32;
        let luminance = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        if luminance > 145.0 {
            Color32::from_rgb(16, 18, 22)
        } else {
            Color32::from_rgb(245, 247, 250)
        }
    }
}

/// Chains the embedded `"Hack"` monospace font into `FontFamily::Proportional` (per `bvy-ui-008`)
/// so geometric symbols, arrows, and window chrome icons render without missing-glyph tofu boxes.
pub fn configure_font_fallbacks(fonts: &mut FontDefinitions) {
    let has_hack = fonts.font_data.contains_key("Hack");
    if has_hack {
        let proportional = fonts.families.entry(FontFamily::Proportional).or_default();
        if !proportional.iter().any(|name| name == "Hack") {
            proportional.push("Hack".to_owned());
        }
    }
}

/// Applies the SoulSnip studio dark theme and font fallback chain to the given `egui::Context`.
pub fn apply_soulsnip_theme(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    configure_font_fallbacks(&mut fonts);
    ctx.set_fonts(fonts);

    let palette = SoulSnipPalette::default();
    let mut visuals = Visuals::dark();
    visuals.panel_fill = palette.window_bg;
    visuals.window_fill = palette.window_bg;
    visuals.extreme_bg_color = palette.canvas_well_bg;
    visuals.override_text_color = Some(palette.text_primary);
    visuals.window_corner_radius = CornerRadius::same(8);
    visuals.window_stroke = Stroke::new(1.0, palette.border_stroke);
    visuals.selection.bg_fill = palette.accent_primary.gamma_multiply(0.35);
    visuals.selection.stroke = Stroke::new(1.5, palette.border_focused_stroke);

    visuals.widgets.noninteractive.bg_fill = palette.panel_bg;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, palette.border_stroke);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, palette.text_primary);

    visuals.widgets.inactive.bg_fill = Color32::from_rgb(36, 40, 49);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, palette.text_primary);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(5);

    visuals.widgets.hovered.bg_fill = palette.control_hover_bg;
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, Color32::WHITE);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(5);

    visuals.widgets.active.bg_fill = palette.accent_primary;
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, Color32::WHITE);
    visuals.widgets.active.corner_radius = CornerRadius::same(5);

    ctx.set_visuals(visuals);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contrast_text_ensures_readable_ink() {
        let palette = SoulSnipPalette::default();
        let accent = palette.accent_primary;
        let text = palette.contrast_text(accent);
        assert_ne!(text, accent);
    }

    #[test]
    fn font_fallback_chains_hack_into_proportional_once() {
        let mut fonts = FontDefinitions::default();
        configure_font_fallbacks(&mut fonts);
        configure_font_fallbacks(&mut fonts);

        let prop =
            fonts.families.get(&FontFamily::Proportional).expect("Proportional family must exist");
        let hack_count = prop.iter().filter(|name| name.as_str() == "Hack").count();
        assert_eq!(hack_count, 1, "Hack must be chained exactly once into Proportional");
    }
}
