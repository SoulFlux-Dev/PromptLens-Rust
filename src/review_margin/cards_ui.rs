//! Review margin overview card, quick-export header, consolidated card headers, drag-and-drop, and tethers.

use egui::{
    Align, Button, Color32, CornerRadius, Frame, Id, Label, Layout, Margin, Order, Pos2, Rect,
    RichText, ScrollArea, Sense, Stroke, TextEdit, Ui, vec2,
};

use super::overview_ui::render_overview_references;
use super::{
    DROP_TARGET_HIGHLIGHT_COLOR, MARGIN_2EM, NAME_INPUT_FONT_SIZE, ReviewCardPresentation,
    ReviewMarginAction, ReviewMarginState, compute_card_presentation, compute_connector_tether,
    compute_overview_card_presentation, is_review_margin_annotation,
    synchronize_bidirectional_hover,
};
use crate::canvas::{
    CanvasState, ConsolidatedReviewCardGroup, annotation_screen_bounds, format_component_chip_label,
};
use crate::config::{
    ImageOptimizationPreset, QuickClipMode, SoulSnipConfig, format_composite_button_label,
    format_open_after_capture_button_label, sanitize_filename_input_while_editing,
};
use crate::theme::SoulSnipPalette;

/// Renders the pinned Image Overview comment and its canvas references.
pub fn render_pinned_overview_card(
    ui: &mut Ui,
    palette: &SoulSnipPalette,
    canvas: &mut CanvasState,
    margin: &mut ReviewMarginState,
) {
    let mut queued_actions: Vec<ReviewMarginAction> = Vec::new();
    let pointer_pos =
        ui.ctx().input(|input| input.pointer.hover_pos().or_else(|| input.pointer.interact_pos()));

    let is_expanded = margin.is_overview_expanded();
    let resolved_target = margin.resolved_comment_target(canvas);
    let is_focused = margin.overview_editor_active || resolved_target.is_none();
    let is_hovered = margin.overview_hovered;
    let pres = compute_overview_card_presentation(
        &canvas.overview_notes,
        canvas.viewport.image_size,
        is_expanded,
        is_focused,
        is_hovered,
        palette,
    );

    let card_frame = Frame::NONE
        .fill(pres.card_fill)
        .corner_radius(CornerRadius::same(6))
        .stroke(pres.border_stroke)
        .inner_margin(Margin::symmetric(10, 8));

    let card_resp = card_frame.show(ui, |ui| {
        ui.horizontal(|ui| {
            let badge_btn = ui.add(
                Button::new(
                    RichText::new(pres.badge_tag).size(11.0).strong().color(pres.badge_text_color),
                )
                .fill(pres.badge_fill)
                .corner_radius(CornerRadius::same(4)),
            );
            if badge_btn.on_hover_text("Pinned whole-image Overview section").clicked() {
                queued_actions.push(ReviewMarginAction::ToggleOverviewExpand);
            }

            let trailing_actions_w = 56.0 + MARGIN_2EM;
            let label_w = (ui.available_width() - trailing_actions_w).max(40.0);
            let title_resp = ui.allocate_ui_with_layout(
                vec2(label_w, 20.0),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.add(
                        Label::new(
                            RichText::new(format!(
                                "{} ({})",
                                pres.title_label, pres.dimension_summary
                            ))
                            .size(11.5)
                            .strong()
                            .color(palette.text_primary),
                        )
                        .truncate()
                        .sense(Sense::click()),
                    )
                },
            );
            if title_resp
                .inner
                .on_hover_text(format!(
                    "{} ({}) - Pinned whole-image commentary",
                    pres.title_label, pres.dimension_summary
                ))
                .clicked()
            {
                queued_actions.push(ReviewMarginAction::ToggleOverviewExpand);
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(MARGIN_2EM);

                if pres.has_notes {
                    let clear_btn = ui
                        .add_sized(
                            vec2(22.0, 20.0),
                            Button::new(
                                RichText::new("x").size(11.0).color(palette.text_secondary),
                            )
                            .fill(Color32::TRANSPARENT)
                            .corner_radius(CornerRadius::same(4)),
                        )
                        .on_hover_text("Clear overview notes");
                    if clear_btn.clicked() {
                        queued_actions.push(ReviewMarginAction::ClearOverviewNotes);
                    }
                }

                let chevron = if is_expanded { "v" } else { ">" };
                let toggle_btn = ui
                    .add_sized(
                        vec2(22.0, 20.0),
                        Button::new(
                            RichText::new(chevron).size(11.0).color(palette.text_secondary),
                        )
                        .fill(Color32::TRANSPARENT)
                        .corner_radius(CornerRadius::same(4)),
                    )
                    .on_hover_text(if is_expanded {
                        "Collapse pinned Overview section"
                    } else {
                        "Expand pinned Overview section"
                    });
                if toggle_btn.clicked() {
                    queued_actions.push(ReviewMarginAction::ToggleOverviewExpand);
                }
            });
        });

        if is_expanded {
            ui.add_space(6.0);
            let mut draft = canvas.overview_notes.clone();
            let editor_width = (ui.available_width() - MARGIN_2EM).max(90.0);
            let editor_id = Id::new("soulsnip_overview_notes_editor");
            let _ = margin.prepare_overview_focus(ui.ctx(), &draft);
            let edit_resp = ui.add(
                TextEdit::multiline(&mut draft)
                    .id(editor_id)
                    .hint_text("Write whole-image overview notes...")
                    .desired_rows(2)
                    .desired_width(editor_width),
            );

            if edit_resp.gained_focus() || edit_resp.has_focus() {
                margin.overview_editor_active = true;
                if edit_resp.gained_focus() {
                    margin.last_selected_comment_box = None;
                    margin.active_editor_id = None;
                    canvas.active_callout_editor_id = None;
                    canvas.scene.deselect_all();
                }
            } else if edit_resp.lost_focus() {
                margin.overview_editor_active = false;
            }

            if draft != canvas.overview_notes {
                queued_actions.push(ReviewMarginAction::UpdateOverviewNotes(draft));
            }

            render_overview_references(ui, canvas, &mut queued_actions);
        } else {
            ui.add_space(3.0);
            let preview_w = (ui.available_width() - MARGIN_2EM).max(80.0);
            let preview_resp = ui.allocate_ui_with_layout(
                vec2(preview_w, 18.0),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.add(
                        Label::new(
                            RichText::new(&pres.notes_preview)
                                .size(11.0)
                                .color(palette.text_secondary),
                        )
                        .truncate()
                        .sense(Sense::click()),
                    )
                },
            );
            if preview_resp.inner.clicked() {
                queued_actions.push(ReviewMarginAction::SetOverviewExpanded(true));
            }
        }
    });

    let card_rect = card_resp.response.rect;
    margin.layout.last_overview_card_rect = Some(card_rect);
    let hovered =
        pointer_pos.is_some_and(|p| card_rect.contains(p)) || card_resp.response.hovered();
    queued_actions.push(ReviewMarginAction::HoverOverview(hovered));

    for action in queued_actions {
        margin.apply_action(action, canvas);
    }
}

/// Renders the Autonaming `Name:` field + destination folder selector button, the Notations / Review Comments
/// header row, the Quick Export Settings toggles (`Clip`, `Comp`, `Opt`), and the 1-Click `Copy` button.
pub fn render_quick_export_header_bar(
    ui: &mut Ui,
    palette: &SoulSnipPalette,
    canvas: &CanvasState,
    config: &SoulSnipConfig,
    margin: &mut ReviewMarginState,
    queued_actions: &mut Vec<ReviewMarginAction>,
    copy_bundle_requested: &mut bool,
) {
    ui.horizontal(|ui| {
        ui.label(RichText::new("Markdown documents").strong());
        if ui.small_button("+").on_hover_text("Create a blank review for this image").clicked() {
            margin
                .review_document_actions
                .push(crate::review_documents::ReviewDocumentAction::Create);
        }
    });
    if let Some(error) = &margin.review_document_error {
        ui.colored_label(palette.accent_primary, error);
        if canvas.review_workspace.is_some() || margin.review_recovery_path.is_some() {
            ui.menu_button("Resolve save conflict", |ui| {
                if canvas.review_workspace.is_some() {
                    ui.label("Preserve current edits or explicitly discard them.");
                    if ui.button("Preserve edits as a new workspace").on_hover_text("Creates an independent workspace from this image and current review. Leaves the conflicted workspace untouched.").clicked() {
                        margin.review_document_actions.push(crate::review_documents::ReviewDocumentAction::PreserveCopy); ui.close();
                    }
                    ui.menu_button("Reload saved reviews...", |ui| {
                        ui.label("Discard current unsaved edits and reload the catalog?");
                        if ui.button("Discard edits and reload").clicked() { margin.review_document_actions.push(crate::review_documents::ReviewDocumentAction::ReloadSaved); ui.close(); }
                    });
                }
                ui.menu_button("Recover previous generation...", |ui| {
                    ui.label("Discard current edits and restore the validated previous catalog? Damaged catalog bytes are preserved.");
                    if ui.button("Discard edits and recover previous").clicked() { margin.review_document_actions.push(crate::review_documents::ReviewDocumentAction::RecoverPrevious); ui.close(); }
                });
            });
        }
    }
    if let Some(workspace) = &canvas.review_workspace {
        ScrollArea::vertical().id_salt("review_documents_list").max_height(126.0).show(ui, |ui| {
            for document in workspace.documents.iter().filter(|doc| !doc.tombstone) {
                let row = ui
                    .selectable_label(
                        workspace.selected == Some(document.id),
                        format!("{}  {}", document.title, document.markdown_name()),
                    )
                    .on_hover_text("Click to edit this review. Right-click for Delete document.");
                if row.clicked() {
                    margin
                        .review_document_actions
                        .push(crate::review_documents::ReviewDocumentAction::Select(document.id));
                }
                row.context_menu(|ui| {
                    if ui.button("Delete document").clicked() {
                        margin.review_document_actions.push(
                            crate::review_documents::ReviewDocumentAction::Delete(document.id),
                        );
                        ui.close();
                    }
                });
            }
        });
        if workspace.active().is_none() {
            ui.label("No documents. Use + to start a review.");
        }
        if let Some(document) = workspace.documents.iter().rev().find(|doc| doc.tombstone)
            && ui.small_button(format!("Restore {}", document.title)).clicked()
        {
            margin
                .review_document_actions
                .push(crate::review_documents::ReviewDocumentAction::Restore(document.id));
        }
        if let Some(document) = workspace.active() {
            ui.label(
                RichText::new(format!(
                    "{}  |  {}",
                    document.markdown_name(),
                    if canvas.is_dirty {
                        "Edited"
                    } else if margin.review_image_update_required {
                        "Image update pending"
                    } else if document.exported_revision == Some(document.revision) {
                        "Saved"
                    } else {
                        "Export pending"
                    }
                ))
                .small(),
            );
        }
    } else {
        ui.label("Review 1  (draft)");
    }
    if margin.review_image_update_required {
        ui.label("Image or composite output changed for this review.");
        if ui.button("Update image for this document").clicked() {
            margin
                .review_document_actions
                .push(crate::review_documents::ReviewDocumentAction::UpdateImage);
        }
    }
    ui.label(RichText::new("Copy updates this document and its files").small());
    ui.add_space(4.0);
    // Row 1: Editable Autonaming Base Name (`Name:`) + Destination Folder Browse Button
    if let Some(directory) =
        canvas.review_workspace.as_ref().and_then(|workspace| workspace.directory())
    {
        let label = format!("Workspace: {}", directory.display());
        ui.add(egui::Label::new(RichText::new(&label).small()).truncate()).on_hover_text(label);
    }
    ui.horizontal(|ui| {
        ui.label(RichText::new("Name:").size(11.0).strong().color(palette.text_secondary));

        let browse_btn_w = 26.0;
        let spacing_x = ui.spacing().item_spacing.x;
        let text_w = (ui.available_width() - browse_btn_w - spacing_x).max(1.0);
        let mut draft_name = margin.export_base_name.clone();
        let name_id = Id::new("soulsnip_export_base_name_editor");
        let name_resp = ui.add(
            TextEdit::singleline(&mut draft_name)
                .id(name_id)
                .font(egui::FontId::proportional(NAME_INPUT_FONT_SIZE))
                .clip_text(true)
                .desired_width(text_w)
                .hint_text("SoulSnip_YYYY-MM-DD_HH-mm"),
        );
        margin.layout.last_name_input_rect = Some(name_resp.rect);

        let has_focus = name_resp.gained_focus() || name_resp.has_focus();
        let lost_focus = name_resp.lost_focus();
        if has_focus {
            margin.name_editor_active = true;
        } else if lost_focus {
            margin.name_editor_active = false;
        }
        if draft_name != margin.export_base_name {
            if has_focus {
                margin.export_base_name = sanitize_filename_input_while_editing(&draft_name);
            } else {
                queued_actions.push(ReviewMarginAction::UpdateExportBaseName(draft_name));
            }
        } else if lost_focus {
            queued_actions
                .push(ReviewMarginAction::UpdateExportBaseName(margin.export_base_name.clone()));
        }

        let browse_btn = ui
            .add_enabled_ui(canvas.review_workspace.is_none(), |ui| {
                ui.add_sized(
                    vec2(browse_btn_w, 20.0),
                    Button::new(RichText::new("📁").size(11.0).color(palette.text_primary))
                        .fill(palette.panel_bg)
                        .corner_radius(CornerRadius::same(4)),
                )
                .on_hover_text(format!(
                    "Select destination folder (current: {})",
                    config.destination_directory().display()
                ))
            })
            .inner;
        margin.layout.last_browse_folder_button_rect = Some(browse_btn.rect);
        if browse_btn.clicked() {
            queued_actions.push(ReviewMarginAction::BrowseDestinationFolder);
        }
    });

    ui.add_space(4.0);

    // Row 2: Notations / Review Comments Header + Expand / Collapse Controls
    let review_comment_count = canvas.review_comment_count();
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new(format!("Review Comments ({review_comment_count})"))
                .size(12.0)
                .strong()
                .color(palette.text_primary),
        );

        if ui
            .add_enabled(
                review_comment_count > 0,
                Button::new(RichText::new("Collapse").size(10.5).color(palette.text_secondary))
                    .corner_radius(CornerRadius::same(4)),
            )
            .on_hover_text("Collapse all review comment cards")
            .clicked()
        {
            queued_actions.push(ReviewMarginAction::CollapseAll);
        }

        if ui
            .add_enabled(
                review_comment_count > 0,
                Button::new(RichText::new("Expand").size(10.5).color(palette.text_secondary))
                    .corner_radius(CornerRadius::same(4)),
            )
            .on_hover_text("Expand all review comment cards")
            .clicked()
        {
            queued_actions.push(ReviewMarginAction::ExpandAll);
        }

        if canvas.scene.selected_ids.len() >= 2
            && ui
                .add(
                    Button::new(
                        RichText::new("Group")
                            .size(10.5)
                            .strong()
                            .color(palette.contrast_text(palette.accent_primary)),
                    )
                    .fill(palette.accent_primary)
                    .corner_radius(CornerRadius::same(4)),
                )
                .on_hover_text(
                    "Group selected annotations into a single shared comment card (Ctrl+G)",
                )
                .clicked()
        {
            queued_actions.push(ReviewMarginAction::GroupSelected);
        }
    });

    ui.add_space(4.0);

    // Row 3: Quick Export Settings Bar (`Clip`, `Comp`, `Opt`) + 1-Click `Copy` Button
    ui.horizontal_wrapped(|ui| {
        let clip_label = config.quick_clip_mode().button_label();
        let transforms_enabled = config.quick_clip_mode() != QuickClipMode::SmartPng;
        let clip_btn = ui
            .add(
                Button::new(
                    RichText::new(clip_label)
                        .size(10.5)
                        .strong()
                        .color(palette.text_primary),
                )
                .fill(palette.panel_bg)
                .corner_radius(CornerRadius::same(4)),
            )
            .on_hover_text(
                "Cycle clipboard handoff: SmartPNG, Files, Path",
            );
        margin.layout.last_clip_toggle_rect = Some(clip_btn.rect);
        if clip_btn.clicked() {
            queued_actions.push(ReviewMarginAction::ToggleClipMode);
        }

        let comp_label = format_composite_button_label(transforms_enabled && config.composite_export);
        let comp_fill = if transforms_enabled && config.composite_export {
            palette.control_hover_bg
        } else {
            palette.panel_bg
        };
        let comp_btn = ui
            .add_enabled(transforms_enabled,
                Button::new(
                    RichText::new(comp_label)
                        .size(10.5)
                        .strong()
                        .color(palette.text_primary),
                )
                .fill(comp_fill)
                .corner_radius(CornerRadius::same(4)),
            )
            .on_hover_text(
                "Toggle Composite Margin: Comp: On (side-by-side canvas + review margin) vs Comp: Off (canvas image only)",
            );
        let comp_btn = comp_btn.on_disabled_hover_text("SmartPNG preserves original resolution and editable coordinates. Composite and optimization apply to Files or Path.");
        margin.layout.last_comp_toggle_rect = Some(comp_btn.rect);
        if comp_btn.clicked() {
            queued_actions.push(ReviewMarginAction::ToggleCompositeExport);
        }

        let opt_label = if transforms_enabled { config.image_optimization } else { ImageOptimizationPreset::Original }.button_label();
        let opt_btn = ui
            .add_enabled(transforms_enabled,
                Button::new(
                    RichText::new(opt_label)
                        .size(10.5)
                        .strong()
                        .color(palette.text_primary),
                )
                .fill(palette.panel_bg)
                .corner_radius(CornerRadius::same(4)),
            )
            .on_hover_text(
                "Cycle Image Optimization: Opt: 1600 (max 1600px) -> Opt: 1280 (max 1280px) -> Opt: Orig (original resolution)",
            );
        let opt_btn = opt_btn.on_disabled_hover_text("SmartPNG preserves original resolution and editable coordinates. Composite and optimization apply to Files or Path.");
        margin.layout.last_opt_toggle_rect = Some(opt_btn.rect);
        if opt_btn.clicked() {
            queued_actions.push(ReviewMarginAction::CycleImageOptimization);
        }

        let open_label = format_open_after_capture_button_label(config.open_window_after_capture);
        let open_fill = if config.open_window_after_capture {
            palette.control_hover_bg
        } else {
            palette.panel_bg
        };
        let open_btn = ui
            .add(
                Button::new(
                    RichText::new(open_label)
                        .size(10.5)
                        .strong()
                        .color(palette.text_primary),
                )
                .fill(open_fill)
                .corner_radius(CornerRadius::same(4)),
            )
            .on_hover_text(
                "Toggle Open Window After Capture: Open: Off (stay in background and auto-copy) vs Open: On (open Soul Snip window after snip finishes)",
            );
        margin.layout.last_open_toggle_rect = Some(open_btn.rect);
        if open_btn.clicked() {
            queued_actions.push(ReviewMarginAction::ToggleOpenWindowAfterCapture);
        }

    });

    ui.add_space(4.0);
    let copy_fill = palette.accent_primary;
    let copy_ink = palette.contrast_text(copy_fill);
    let mode = config.quick_clip_mode();
    let copy_enabled = canvas
        .review_workspace
        .as_ref()
        .map(|workspace| workspace.active().is_some())
        .unwrap_or(true);
    let main_copy = ui
        .add_enabled_ui(copy_enabled, |ui| {
            ui.add_sized(
                [ui.available_width(), 28.0],
                Button::new(RichText::new(mode.action_label()).size(11.0).color(copy_ink))
                    .fill(copy_fill)
                    .corner_radius(CornerRadius::same(4)),
            )
        })
        .inner
        .on_hover_text(mode.action_tooltip());
    margin.layout.last_quick_copy_button_rect = Some(main_copy.rect);
    if main_copy.clicked() {
        queued_actions.push(ReviewMarginAction::TriggerQuickCopy);
        *copy_bundle_requested = true;
    }
    if ui.add_enabled_ui(copy_enabled, |ui| ui.add_sized([ui.available_width(), 24.0], Button::new("Copy Prompt Only"))).inner
        .on_hover_text("Copy updated comments, dictations, and coordinates as text for this tab's last exported image. The image must remain unchanged.")
        .clicked() {
        queued_actions.push(ReviewMarginAction::TriggerPromptCopy);
        *copy_bundle_requested = true;
    }
}
/// Processes pointer press, drag threshold evaluation, drop-target card highlight, floating drag indicator
/// tooltip, and drop release for review margin comment cards and grouped component pills.
pub fn process_review_margin_drag_and_drop(
    ui: &Ui,
    palette: &SoulSnipPalette,
    canvas: &CanvasState,
    margin: &mut ReviewMarginState,
    non_drag_control_rects: &[Rect],
    queued_actions: &mut Vec<ReviewMarginAction>,
) -> bool {
    let (primary_pressed, primary_down, primary_released, pointer_pos, press_origin) =
        ui.ctx().input(|i| {
            (
                i.pointer.primary_pressed(),
                i.pointer.primary_down(),
                i.pointer.primary_released(),
                i.pointer.interact_pos().or_else(|| i.pointer.hover_pos()),
                i.pointer.press_origin(),
            )
        });

    // 1. Initiate drag candidate on pointer press over a grouped component pill or comment card
    if margin.active_drag.is_none()
        && (primary_pressed || primary_down)
        && let Some(start_pos) = press_origin.or(pointer_pos)
        && !non_drag_control_rects.iter().any(|r| r.contains(start_pos))
    {
        if let Some(comp_id) = margin.layout.component_pill_at_pos(start_pos) {
            let members = canvas.scene.group_members(comp_id);
            if members.len() >= 2 {
                let primary_id = members[0];
                margin.begin_component_pill_drag(comp_id, primary_id, start_pos, canvas);
            } else if let Some(card_id) = margin.layout.card_id_at_pos(start_pos) {
                margin.begin_card_drag(card_id, start_pos, canvas);
            }
        } else if let Some(card_id) = margin.layout.card_id_at_pos(start_pos) {
            margin.begin_card_drag(card_id, start_pos, canvas);
        }
    }

    // 2. Update active drag position, threshold check, and drop target evaluation
    if margin.active_drag.is_some()
        && let Some(pos) = pointer_pos
    {
        margin.update_drag(pos, canvas);
    }

    // 3. Paint drop-target card highlight border (2.0px cyan) and floating drag indicator tooltip
    if let Some(drag) = margin.active_drag.as_ref().filter(|d| d.is_active) {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        let fg = ui.ctx().layer_painter(egui::LayerId::new(
            Order::Foreground,
            Id::new("soulsnip_review_margin_drag_overlay"),
        ));
        if let Some(target_id) = drag.drop_target_card_id
            && let Some(&target_rect) = margin.layout.consolidated_card_rects.get(&target_id)
        {
            fg.rect_stroke(
                target_rect,
                CornerRadius::same(6),
                Stroke::new(2.0, DROP_TARGET_HIGHLIGHT_COLOR),
                egui::StrokeKind::Inside,
            );
        }
        if !drag.indicator_text.is_empty() {
            let font_id = egui::FontId::proportional(11.0);
            let galley =
                fg.layout_no_wrap(drag.indicator_text.clone(), font_id, palette.text_primary);
            let tip_pos = Pos2::new(drag.current_pos.x + 12.0, drag.current_pos.y + 12.0);
            let tip_rect = Rect::from_min_size(tip_pos, galley.size() + vec2(12.0, 8.0));
            fg.rect_filled(tip_rect, CornerRadius::same(4), palette.panel_bg);
            fg.rect_stroke(
                tip_rect,
                CornerRadius::same(4),
                Stroke::new(1.25, DROP_TARGET_HIGHLIGHT_COLOR),
                egui::StrokeKind::Inside,
            );
            fg.galley(tip_rect.min + vec2(6.0, 4.0), galley, palette.text_primary);
        }
    }

    // 4. Complete drag on primary release
    if margin.active_drag.is_some() && (primary_released || !primary_down) {
        let was_active = margin.is_dragging();
        if let Some(drag_action) = margin.finish_drag(pointer_pos, canvas) {
            queued_actions.retain(|a| {
                !matches!(
                    a,
                    ReviewMarginAction::SelectCard(_) | ReviewMarginAction::ToggleSelectCard(_)
                )
            });
            queued_actions.push(drag_action);
        }
        return was_active;
    }

    margin.is_dragging()
}

/// Renders the pre-Rust two-tier group card header (`[Group N]` badge + right-aligned actions on Row 1,
/// followed by the wrappable component chip bar on Row 2) or the single-row standalone card header
/// showing only the bracketed component ID badge (`[#1]`, `[B1]`, `[P1]`, `[S1]`, `[T1]`) and right-aligned
/// card actions without redundant component type names, coordinates, or pixel dimensions.
#[allow(clippy::too_many_arguments)]
pub fn render_consolidated_card_header_and_chip_bar(
    ui: &mut Ui,
    palette: &SoulSnipPalette,
    group_idx: usize,
    group: &ConsolidatedReviewCardGroup,
    pres: &ReviewCardPresentation,
    is_expanded: bool,
    is_selected: bool,
    is_hovered: bool,
    shift_held: bool,
    grouping_supported: bool,
    margin: &mut ReviewMarginState,
    non_drag_control_rects: &mut Vec<Rect>,
    queued_actions: &mut Vec<ReviewMarginAction>,
) {
    let item = group.primary_item();
    let shift_held = shift_held && grouping_supported;

    // Row 1: Card Header Row (`[Group N]` badge for grouped cards or single bracketed ID badge for standalone cards)
    ui.horizontal(|ui| {
        if group.is_grouped() {
            let group_badge_btn = ui
                .add(
                    Button::new(
                        RichText::new(&group.header_badge_label)
                            .size(11.0)
                            .strong()
                            .color(pres.badge_text_color),
                    )
                    .fill(pres.badge_fill)
                    .corner_radius(CornerRadius::same(4)),
                )
                .on_hover_text(format!(
                    "{} ({} linked components)",
                    group.header_badge_label,
                    group.members.len()
                ));
            margin.layout.group_header_badge_rects.insert(item.id, group_badge_btn.rect);
            if group_badge_btn.clicked() {
                if shift_held {
                    queued_actions.push(ReviewMarginAction::ToggleSelectCard(item.id));
                } else {
                    queued_actions.push(ReviewMarginAction::SelectCard(item.id));
                }
            }
        } else {
            let badge_btn = ui.add(
                Button::new(
                    RichText::new(&group.header_badge_label)
                        .size(11.0)
                        .strong()
                        .color(pres.badge_text_color),
                )
                .fill(pres.badge_fill)
                .corner_radius(CornerRadius::same(4)),
            );
            margin.layout.component_pill_rects.insert(item.id, badge_btn.rect);
            if badge_btn.clicked() {
                if shift_held {
                    queued_actions.push(ReviewMarginAction::ToggleSelectCard(item.id));
                } else {
                    queued_actions.push(ReviewMarginAction::SelectCard(item.id));
                }
            }
        }

        let extra_actions_w = if group.is_grouped() {
            48.0
        } else if group_idx > 0 {
            26.0
        } else {
            0.0
        };
        let trailing_actions_w = 56.0 + extra_actions_w + MARGIN_2EM;
        let header_spacer_w = (ui.available_width() - trailing_actions_w).max(8.0);
        let (_, header_click_resp) =
            ui.allocate_exact_size(vec2(header_spacer_w, 20.0), Sense::click());
        if header_click_resp.clicked() {
            if shift_held {
                queued_actions.push(ReviewMarginAction::ToggleSelectCard(item.id));
            } else {
                queued_actions.push(ReviewMarginAction::SelectCard(item.id));
            }
        }

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(MARGIN_2EM);

            let del_btn = ui
                .add_sized(
                    vec2(22.0, 20.0),
                    Button::new(RichText::new("x").size(11.0).color(palette.text_secondary))
                        .fill(Color32::TRANSPARENT)
                        .corner_radius(CornerRadius::same(4)),
                )
                .on_hover_text("Delete annotation");
            non_drag_control_rects.push(del_btn.rect);
            if del_btn.clicked() {
                queued_actions.push(ReviewMarginAction::DeleteAnnotation(item.id));
            }

            let chevron = if is_expanded { "v" } else { ">" };
            let toggle_btn = ui
                .add_sized(
                    vec2(22.0, 20.0),
                    Button::new(RichText::new(chevron).size(11.0).color(palette.text_secondary))
                        .fill(Color32::TRANSPARENT)
                        .corner_radius(CornerRadius::same(4)),
                )
                .on_hover_text(if is_expanded {
                    "Collapse comment card"
                } else {
                    "Expand comment card"
                });
            non_drag_control_rects.push(toggle_btn.rect);
            if toggle_btn.clicked() {
                queued_actions.push(ReviewMarginAction::ToggleExpand(item.id));
            }

            if group.is_grouped() {
                let ungroup_btn = ui
                    .add_sized(
                        vec2(44.0, 20.0),
                        Button::new(
                            RichText::new("Ungroup").size(10.0).color(palette.text_secondary),
                        )
                        .fill(Color32::TRANSPARENT)
                        .corner_radius(CornerRadius::same(4)),
                    )
                    .on_hover_text("Ungroup into individual comment cards (Ctrl+Shift+G)");
                non_drag_control_rects.push(ungroup_btn.rect);
                if ungroup_btn.clicked() {
                    queued_actions.push(ReviewMarginAction::UngroupCard(item.id));
                }
            } else if group_idx > 0 && grouping_supported {
                let merge_btn = ui
                    .add_sized(
                        vec2(22.0, 20.0),
                        Button::new(RichText::new("+").size(11.0).color(palette.text_secondary))
                            .fill(Color32::TRANSPARENT)
                            .corner_radius(CornerRadius::same(4)),
                    )
                    .on_hover_text("Group with previous comment card into a shared comment box");
                non_drag_control_rects.push(merge_btn.rect);
                if merge_btn.clicked() {
                    queued_actions.push(ReviewMarginAction::MergeWithPrevious(item.id));
                }
            }
        });
    });

    // Row 2: Wrappable Component Chip Bar for grouped cards
    if group.is_grouped() {
        ui.add_space(4.0);
        let chip_bar_width = (ui.available_width() - MARGIN_2EM).max(80.0);
        let chip_bar_resp = ui.allocate_ui_with_layout(
            vec2(chip_bar_width, 0.0),
            Layout::left_to_right(Align::Center).with_main_wrap(true),
            |ui| {
                ui.set_max_width(chip_bar_width);
                ui.spacing_mut().item_spacing = vec2(4.0, 4.0);

                let mut row_used_w = 0.0_f32;
                for member in &group.members {
                    let member_pres = compute_card_presentation(
                        member,
                        is_expanded,
                        is_selected,
                        is_hovered,
                        palette,
                    );
                    let badge_label = format_component_chip_label(member);
                    let est_pill_w = (badge_label.chars().count() as f32 * 6.5 + 14.0).max(24.0);
                    let est_chip_w = est_pill_w + 16.0 + 8.0;
                    if row_used_w > 0.0 && row_used_w + est_chip_w > chip_bar_width {
                        ui.end_row();
                        row_used_w = 0.0;
                    }

                    let badge_btn = ui
                        .add(
                            Button::new(
                                RichText::new(&badge_label)
                                    .size(11.0)
                                    .strong()
                                    .color(member_pres.badge_text_color),
                            )
                            .fill(member_pres.badge_fill)
                            .corner_radius(CornerRadius::same(4)),
                        )
                        .on_hover_text(format!(
                            "{badge_label} (drag out to ungroup or onto another card)"
                        ));
                    margin.layout.component_pill_rects.insert(member.id, badge_btn.rect);
                    if badge_btn.clicked() {
                        if shift_held {
                            queued_actions.push(ReviewMarginAction::ToggleSelectCard(member.id));
                        } else {
                            queued_actions.push(ReviewMarginAction::SelectCard(item.id));
                        }
                    }

                    let remove_btn = ui
                        .add_sized(
                            vec2(16.0, 18.0),
                            Button::new(
                                RichText::new("x").size(10.0).color(palette.text_secondary),
                            )
                            .fill(Color32::TRANSPARENT)
                            .corner_radius(CornerRadius::same(3)),
                        )
                        .on_hover_text(format!("Remove {badge_label} from group"));
                    margin.layout.component_chip_remove_rects.insert(member.id, remove_btn.rect);
                    non_drag_control_rects.push(remove_btn.rect);
                    if remove_btn.clicked() {
                        queued_actions
                            .push(ReviewMarginAction::RemoveComponentFromGroup(member.id));
                    }

                    row_used_w += badge_btn.rect.width() + remove_btn.rect.width() + 8.0;
                }
            },
        );
        margin.layout.component_chip_bar_rects.insert(item.id, chip_bar_resp.response.rect);
    }
}

/// Paints Word-style elbow connector tethers linking selected or hovered canvas annotations
/// to their corresponding comment cards in the review margin panel.
pub fn paint_review_margin_tethers(
    ui: &Ui,
    palette: &SoulSnipPalette,
    canvas: &CanvasState,
    margin: &ReviewMarginState,
) -> usize {
    if !margin.show_tether_lines || margin.layout.last_panel_rect.is_none() {
        return 0;
    }
    let Some(viewport_rect) = canvas.viewport.last_viewport_rect else {
        return 0;
    };

    let effective_hover_id =
        synchronize_bidirectional_hover(canvas.scene.hovered_id, margin.hovered_card_id);
    let painter = ui.ctx().layer_painter(egui::LayerId::new(
        Order::Foreground,
        Id::new("soulsnip_review_margin_tethers"),
    ));

    let mut painted_count = 0;
    for item in &canvas.review_annotations() {
        let is_overview_reference = item.is_overview_reference();
        if !is_overview_reference && !is_review_margin_annotation(item) {
            continue;
        }
        let is_selected = canvas.is_comment_target_selected(item.id);
        let is_hovered = canvas.scene.is_annotation_in_hovered_group(item.id, effective_hover_id);
        if !is_selected && !is_hovered {
            continue;
        }
        let card_rect = if is_overview_reference {
            margin.layout.last_overview_card_rect
        } else {
            margin.layout.card_screen_rects.get(&item.id).copied()
        };
        let Some(card_rect) = card_rect else {
            continue;
        };

        let ann_bounds = annotation_screen_bounds(item, &canvas.viewport, viewport_rect);
        let tether = compute_connector_tether(
            item.id,
            ann_bounds,
            card_rect,
            item.color,
            is_selected,
            is_hovered,
        );

        let stroke = Stroke::new(tether.stroke_width, tether.color);
        painter.line_segment([tether.canvas_anchor_screen, tether.elbow_screen], stroke);
        painter.line_segment([tether.elbow_screen, tether.card_anchor_screen], stroke);
        painter.circle(
            tether.canvas_anchor_screen,
            2.0,
            tether.color,
            Stroke::new(0.75, palette.window_bg),
        );
        painter.circle(
            tether.card_anchor_screen,
            2.0,
            tether.color,
            Stroke::new(0.75, palette.window_bg),
        );
        painted_count += 1;
    }

    painted_count
}
