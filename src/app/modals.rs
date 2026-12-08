//! Modal dialog overlays for Quick Guide, About and Support, and window close confirmation.

use egui::{Color32, Frame, Margin, Pos2, Rect, RichText, Vec2};

use super::SoulSnipApp;

impl SoulSnipApp {
    /// Renders the concise in-app `Quick Guide` modal (`Help > Quick Guide`).
    pub fn render_quick_guide_modal(
        &mut self,
        ctx: &egui::Context,
        palette: &crate::theme::SoulSnipPalette,
    ) {
        if !self.quick_guide_open {
            return;
        }

        let screen_rect = ctx
            .input(|i| i.viewport().inner_rect)
            .unwrap_or_else(|| Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0)));
        let modal_width = 460.0_f32.min((screen_rect.width() - 32.0).max(280.0));
        let modal_min = Pos2::new(
            (screen_rect.center().x - modal_width * 0.5).max(16.0),
            (screen_rect.center().y - 190.0).max(48.0),
        );

        let modal_frame = Frame::NONE
            .fill(palette.panel_bg)
            .corner_radius(egui::CornerRadius::same(8))
            .stroke(egui::Stroke::new(1.5, palette.border_focused_stroke))
            .inner_margin(Margin::symmetric(18, 16));

        let mut trigger_close = false;
        let area_resp = egui::Area::new(egui::Id::new("soulsnip_quick_guide_modal"))
            .fixed_pos(modal_min)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                modal_frame
                    .show(ui, |ui| {
                        ui.set_min_width(modal_width);
                        ui.set_max_width(modal_width);

                        ui.label(
                            RichText::new("Quick Guide")
                                .size(16.0)
                                .strong()
                                .color(palette.text_primary),
                        );
                        ui.add_space(6.0);

                        for step in [
                            "1. Capture or open: press F9 to grab a region, paste with Ctrl+V, or use File > Open Image (Ctrl+O).",
                            "2. Mark it up: draw a shape, arrow, or callout and type your note in the side panel. Press Ctrl+R to record a voice memo.",
                            "3. Crop or slice: press C to crop, or V / H to cut out vertical or horizontal strips (Ctrl+Z undoes cuts too).",
                            "4. Save or share: press Ctrl+S to save an editable Smart PNG, Ctrl+C to copy image + notes, or Ctrl+Shift+M for Markdown.",
                        ] {
                            ui.label(
                                RichText::new(step)
                                    .size(11.5)
                                    .color(palette.text_primary),
                            );
                            ui.add_space(4.0);
                        }

                        ui.add_space(4.0);
                        ui.separator();
                        ui.add_space(4.0);

                        egui::Grid::new("soulsnip_quick_guide_shortcuts")
                            .num_columns(2)
                            .spacing([18.0, 3.0])
                            .show(ui, |ui| {
                                for (keys, action) in [
                                    (&self.config.region_hotkey as &str, "Capture region"),
                                    (&self.config.window_hotkey as &str, "Capture single window"),
                                    (&self.config.scroll_hotkey as &str, "Scrolling window capture"),
                                    ("Space / F", "Select tool / fit to window"),
                                    ("Middle mouse drag", "Pan canvas"),
                                    ("Ctrl+Shift+C", "Copy flat image only"),
                                    ("Ctrl+,", "Settings (folders, mic, shortcuts)"),
                                ] {
                                    ui.label(
                                        RichText::new(keys)
                                            .size(11.0)
                                            .strong()
                                            .color(palette.accent_primary),
                                    );
                                    ui.label(
                                        RichText::new(action)
                                            .size(11.0)
                                            .color(palette.text_secondary),
                                    );
                                    ui.end_row();
                                }
                            });

                        ui.add_space(8.0);
                        ui.label(
                            RichText::new(
                                "Smart PNGs keep your notes and voice memos inside the PNG so you can reopen them later. Use Blackout to hide secrets (pixelation is not secure redaction).",
                            )
                            .size(11.0)
                            .color(palette.text_secondary),
                        );

                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            let close_btn = ui.add(
                                egui::Button::new(
                                    RichText::new("Close")
                                        .size(12.0)
                                        .color(palette.text_primary),
                                )
                                .fill(palette.control_hover_bg)
                                .corner_radius(egui::CornerRadius::same(5)),
                            );
                            let released_on_close = ui.input(|i| {
                                i.pointer.button_released(egui::PointerButton::Primary)
                                    && i.pointer
                                        .interact_pos()
                                        .or_else(|| i.pointer.hover_pos())
                                        .is_some_and(|p| close_btn.rect.contains(p))
                            });
                            if close_btn.clicked() || released_on_close {
                                trigger_close = true;
                            }
                        });
                    })
                    .response
                    .rect
            });

        self.chrome.topbar.interactive_rects.push(area_resp.inner);
        if trigger_close {
            self.close_quick_guide();
        }
    }

    /// Renders the air-gap-safe `About SoulSnip` & `Support & Donate` modal overlay.
    pub fn render_about_support_modal(
        &mut self,
        ctx: &egui::Context,
        palette: &crate::theme::SoulSnipPalette,
    ) {
        if !self.about_dialog_open {
            self.last_about_dialog_rect = None;
            self.last_about_donate_button_rect = None;
            self.last_about_close_button_rect = None;
            return;
        }

        let screen_rect = ctx
            .input(|i| i.viewport().inner_rect)
            .unwrap_or_else(|| Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0)));
        let modal_size = Vec2::new(420.0, 230.0);
        let modal_min = Pos2::new(
            (screen_rect.center().x - modal_size.x * 0.5).max(16.0),
            (screen_rect.center().y - modal_size.y * 0.5).max(48.0),
        );

        let modal_frame = Frame::NONE
            .fill(palette.panel_bg)
            .corner_radius(egui::CornerRadius::same(8))
            .stroke(egui::Stroke::new(1.5, palette.border_focused_stroke))
            .inner_margin(Margin::symmetric(16, 14));

        let is_air_gapped = self.security_guard.is_air_gapped();
        let support_url = self.config.support_donate_url().to_owned();
        let mut trigger_donate = false;
        let mut trigger_close = false;
        let mut recorded_donate_rect = None;
        let mut recorded_close_rect = None;

        let area_resp = egui::Area::new(egui::Id::new("soulsnip_about_support_modal"))
            .fixed_pos(modal_min)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                modal_frame
                    .show(ui, |ui| {
                        ui.set_min_size(modal_size);
                        ui.set_max_width(modal_size.x);

                        ui.label(
                            RichText::new(format!(
                                "{} v{}",
                                crate::installer::APP_NAME,
                                crate::installer::APP_VERSION
                            ))
                            .size(16.0)
                            .strong()
                            .color(palette.text_primary),
                        );
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(
                                "Visual Specification, Screen Capture & AI Prompt-Bundling Studio",
                            )
                            .size(12.0)
                            .color(palette.text_secondary),
                        );
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new(format!(
                                "License: {} ({}, {})",
                                crate::config::DUAL_LICENSE_SPDX,
                                crate::config::LICENSE_MIT_FILE_NAME,
                                crate::config::LICENSE_APACHE_FILE_NAME
                            ))
                            .size(11.5)
                            .color(palette.text_primary),
                        );
                        let security_mode_label = if is_air_gapped {
                            "Security Mode: Air-Gapped (External URLs Blocked)"
                        } else {
                            "Security Mode: Standard (Zero Unsolicited Network Activity)"
                        };
                        ui.label(
                            RichText::new(security_mode_label)
                                .size(11.5)
                                .color(palette.text_secondary),
                        );
                        ui.label(
                            RichText::new(format!("Support & Donate: {support_url}"))
                                .size(11.0)
                                .color(palette.text_secondary),
                        );

                        if let Some(res) = &self.last_support_url_result {
                            ui.add_space(4.0);
                            match res {
                                Ok(receipt) => {
                                    ui.label(
                                        RichText::new(format!(
                                            "Support link verified: {}",
                                            receipt.url
                                        ))
                                        .size(11.0)
                                        .color(palette.accent_primary),
                                    );
                                }
                                Err(err) => {
                                    ui.label(
                                        RichText::new(err.to_string())
                                            .size(11.0)
                                            .color(Color32::from_rgb(235, 110, 110)),
                                    );
                                }
                            }
                        }

                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            let donate_btn = ui.add(
                                egui::Button::new(
                                    RichText::new("Support & Donate on Itch.io")
                                        .size(12.0)
                                        .color(palette.contrast_text(palette.accent_primary)),
                                )
                                .fill(palette.accent_primary)
                                .corner_radius(egui::CornerRadius::same(5)),
                            );
                            recorded_donate_rect = Some(donate_btn.rect);
                            let released_on_donate = ui.input(|i| {
                                i.pointer.button_released(egui::PointerButton::Primary)
                                    && i.pointer
                                        .interact_pos()
                                        .or_else(|| i.pointer.hover_pos())
                                        .is_some_and(|p| donate_btn.rect.contains(p))
                            });
                            if donate_btn.clicked() || released_on_donate {
                                trigger_donate = true;
                            }

                            ui.add_space(8.0);
                            let close_btn = ui.add(
                                egui::Button::new(
                                    RichText::new("Close").size(12.0).color(palette.text_primary),
                                )
                                .fill(palette.control_hover_bg)
                                .corner_radius(egui::CornerRadius::same(5)),
                            );
                            recorded_close_rect = Some(close_btn.rect);
                            let released_on_close = ui.input(|i| {
                                i.pointer.button_released(egui::PointerButton::Primary)
                                    && i.pointer
                                        .interact_pos()
                                        .or_else(|| i.pointer.hover_pos())
                                        .is_some_and(|p| close_btn.rect.contains(p))
                            });
                            if close_btn.clicked() || released_on_close {
                                trigger_close = true;
                            }
                        });
                    })
                    .response
                    .rect
            });

        let dialog_rect = area_resp.inner;
        self.last_about_dialog_rect = Some(dialog_rect);
        self.last_about_donate_button_rect = recorded_donate_rect;
        self.last_about_close_button_rect = recorded_close_rect;
        self.chrome.topbar.interactive_rects.push(dialog_rect);

        if trigger_donate {
            let _ = self.open_support_and_donate_link();
        }
        if trigger_close {
            self.close_about_dialog();
        }
    }

    /// Renders the in-app Window Close / Keep Running confirmation modal.
    pub fn render_close_confirmation_modal(
        &mut self,
        ctx: &egui::Context,
        palette: &crate::theme::SoulSnipPalette,
    ) {
        if !self.close_prompt_open {
            self.clear_close_prompt_rects();
            return;
        }

        let screen_rect = ctx
            .input(|i| i.viewport().inner_rect)
            .unwrap_or_else(|| Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0)));
        let modal_size = Vec2::new(460.0, 215.0);
        let modal_min = Pos2::new(
            (screen_rect.center().x - modal_size.x * 0.5).max(16.0),
            (screen_rect.center().y - modal_size.y * 0.5).max(48.0),
        );

        let modal_frame = Frame::NONE
            .fill(palette.panel_bg)
            .corner_radius(egui::CornerRadius::same(8))
            .stroke(egui::Stroke::new(1.5, palette.border_focused_stroke))
            .inner_margin(Margin::symmetric(16, 14));

        let runtime = self.active_runtime_config();
        let region_hk = runtime.region_hotkey;
        let window_hk = runtime.window_hotkey;
        let scroll_hk = runtime.scroll_hotkey;

        let mut trigger_keep_running = false;
        let mut trigger_quit = false;
        let mut trigger_cancel = false;
        let mut recorded_keep_running_rect = None;
        let mut recorded_quit_rect = None;
        let mut recorded_cancel_rect = None;
        let mut recorded_remember_rect = None;

        let area_resp = egui::Area::new(egui::Id::new("soulsnip_close_confirmation_modal"))
            .fixed_pos(modal_min)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                modal_frame
                    .show(ui, |ui| {
                        ui.set_min_size(modal_size);
                        ui.set_max_width(modal_size.x);

                        ui.label(
                            RichText::new("Keep SoulSnip Running in Background?")
                                .size(15.5)
                                .strong()
                                .color(palette.text_primary),
                        );
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(format!(
                                "Keep SoulSnip running in the system tray so global capture hotkeys ({region_hk}, {window_hk}, {scroll_hk}) and single-click tray capture stay ready."
                            ))
                            .size(12.0)
                            .color(palette.text_secondary),
                        );
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(
                                "Or quit SoulSnip completely to stop the background hotkey and system tray daemon.",
                            )
                            .size(11.5)
                            .color(palette.text_secondary),
                        );

                        ui.add_space(10.0);
                        let remember_resp = ui.checkbox(
                            &mut self.close_prompt_remember_choice,
                            RichText::new(
                                "Remember my choice (change anytime in File or System Tray menu)",
                            )
                            .size(11.5)
                            .color(palette.text_primary),
                        );
                        recorded_remember_rect = Some(remember_resp.rect);
                        let released_on_remember = ui.input(|i| {
                            i.pointer.button_released(egui::PointerButton::Primary)
                                && i.pointer
                                    .interact_pos()
                                    .or_else(|| i.pointer.hover_pos())
                                    .is_some_and(|p| remember_resp.rect.contains(p))
                        });
                        if released_on_remember && !remember_resp.changed() {
                            self.close_prompt_remember_choice = !self.close_prompt_remember_choice;
                        }

                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            let keep_btn = ui.add(
                                egui::Button::new(
                                    RichText::new("Keep Running in System Tray")
                                        .size(12.0)
                                        .color(palette.contrast_text(palette.accent_primary)),
                                )
                                .fill(palette.accent_primary)
                                .corner_radius(egui::CornerRadius::same(5)),
                            );
                            recorded_keep_running_rect = Some(keep_btn.rect);
                            let released_on_keep = ui.input(|i| {
                                i.pointer.button_released(egui::PointerButton::Primary)
                                    && i.pointer
                                        .interact_pos()
                                        .or_else(|| i.pointer.hover_pos())
                                        .is_some_and(|p| keep_btn.rect.contains(p))
                            });
                            if keep_btn.clicked() || released_on_keep {
                                trigger_keep_running = true;
                            }

                            ui.add_space(8.0);
                            let quit_btn = ui.add(
                                egui::Button::new(
                                    RichText::new("Quit SoulSnip")
                                        .size(12.0)
                                        .color(palette.text_primary),
                                )
                                .fill(palette.close_hover_bg)
                                .corner_radius(egui::CornerRadius::same(5)),
                            );
                            recorded_quit_rect = Some(quit_btn.rect);
                            let released_on_quit = ui.input(|i| {
                                i.pointer.button_released(egui::PointerButton::Primary)
                                    && i.pointer
                                        .interact_pos()
                                        .or_else(|| i.pointer.hover_pos())
                                        .is_some_and(|p| quit_btn.rect.contains(p))
                            });
                            if quit_btn.clicked() || released_on_quit {
                                trigger_quit = true;
                            }

                            ui.add_space(8.0);
                            let cancel_btn = ui.add(
                                egui::Button::new(
                                    RichText::new("Cancel")
                                        .size(12.0)
                                        .color(palette.text_primary),
                                )
                                .fill(palette.control_hover_bg)
                                .corner_radius(egui::CornerRadius::same(5)),
                            );
                            recorded_cancel_rect = Some(cancel_btn.rect);
                            let released_on_cancel = ui.input(|i| {
                                i.pointer.button_released(egui::PointerButton::Primary)
                                    && i.pointer
                                        .interact_pos()
                                        .or_else(|| i.pointer.hover_pos())
                                        .is_some_and(|p| cancel_btn.rect.contains(p))
                            });
                            if cancel_btn.clicked() || released_on_cancel {
                                trigger_cancel = true;
                            }
                        });
                    })
                    .response
                    .rect
            });

        let dialog_rect = area_resp.inner;
        self.last_close_prompt_dialog_rect = Some(dialog_rect);
        self.last_close_keep_running_button_rect = recorded_keep_running_rect;
        self.last_close_quit_button_rect = recorded_quit_rect;
        self.last_close_cancel_button_rect = recorded_cancel_rect;
        self.last_close_remember_checkbox_rect = recorded_remember_rect;
        self.chrome.topbar.interactive_rects.push(dialog_rect);

        if trigger_keep_running {
            let remember = self.close_prompt_remember_choice;
            self.confirm_keep_running_in_tray(ctx, remember);
        } else if trigger_quit {
            let remember = self.close_prompt_remember_choice;
            self.confirm_quit_application(ctx, remember);
        } else if trigger_cancel {
            self.close_window_close_prompt();
        }
    }
}
