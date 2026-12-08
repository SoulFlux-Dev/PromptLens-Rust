//! Shared titlebar and canvas menu row presentation.
use super::{DropdownRowLayout, MIN_MENU_SHORTCUT_GAP_PX, MenuEntrySpec};
use crate::theme::SoulSnipPalette;
use egui::{Align, Button, Color32, CornerRadius, Layout, RichText, Ui};

impl MenuEntrySpec {
    /// Shared label, tooltip and shortcut layout for titlebar and canvas menus.
    pub(crate) fn render_row(
        &self,
        ui: &mut Ui,
        palette: &SoulSnipPalette,
        width: f32,
        item_fill: Color32,
    ) -> (egui::Response, DropdownRowLayout) {
        let text = RichText::new(&self.label).size(12.0).color(if self.enabled {
            palette.text_primary
        } else {
            palette.text_secondary
        });
        let row = ui.horizontal(|ui| {
            ui.set_min_width(width);
            let mut item_btn = ui.add_enabled(
                self.enabled,
                Button::new(text)
                    .fill(item_fill)
                    .corner_radius(CornerRadius::same(4))
                    .wrap_mode(egui::TextWrapMode::Extend),
            );
            if let Some(tooltip) = &self.tooltip {
                item_btn = item_btn.on_hover_text(tooltip);
            }
            let label_rect = item_btn.rect;
            let mut shortcut_rect = None;
            if let Some(shortcut) = self.shortcut.clone() {
                ui.add_space(MIN_MENU_SHORTCUT_GAP_PX);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let sc_resp = ui.add(
                        egui::Label::new(
                            RichText::new(shortcut).size(10.0).color(palette.text_secondary),
                        )
                        .wrap_mode(egui::TextWrapMode::Extend),
                    );
                    shortcut_rect = Some(sc_resp.rect);
                });
            }
            (item_btn, label_rect, shortcut_rect)
        });

        let (response, label_rect, shortcut_rect) = row.inner;
        (
            response,
            DropdownRowLayout {
                label: self.label.clone(),
                shortcut: self.shortcut.clone(),
                row_rect: row.response.rect,
                label_rect,
                shortcut_rect,
            },
        )
    }
}
