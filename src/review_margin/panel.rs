//! Shared review panel lifecycle, focus, grouping and hover dispatch.
use super::*;

/// Renders the docked review margin panel with bounded child containment,
/// resizable edge support, and persistent width synchronization.
fn show_bounded_review_margin<R>(
    ui: &mut Ui,
    palette: &SoulSnipPalette,
    preferred_width: f32,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> (egui::InnerResponse<R>, Option<f32>) {
    let panel_id = Id::new("soulsnip_review_margin");
    let preferred_width = clamp_margin_width(preferred_width);
    let available = ui.available_rect_before_wrap();

    let max_width = MAX_REVIEW_MARGIN_WIDTH.min(available.width().max(0.0));
    let min_width = MIN_REVIEW_MARGIN_WIDTH.min(max_width);

    let user_resizing = ui
        .read_response(panel_id.with("__resize"))
        .is_some_and(|response| response.dragged() || response.drag_stopped());

    if !user_resizing {
        ui.ctx().data_mut(|data| {
            data.insert_persisted(
                panel_id,
                egui::containers::panel::PanelState {
                    outer_rect: Rect::from_min_size(
                        available.min,
                        vec2(preferred_width, available.height()),
                    ),
                },
            );
        });
    }

    let response = egui::Panel::right(panel_id)
        .default_size(preferred_width)
        .size_range(min_width..=max_width)
        .resizable(true)
        .frame(Frame::NONE.fill(palette.titlebar_bg).inner_margin(Margin::symmetric(10, 8)))
        .show_separator_line(true)
        .show(ui, |slot| {
            let content_rect = slot.available_rect_before_wrap();

            // Reserve exactly the selected panel content area.
            slot.allocate_rect(content_rect, Sense::hover());

            let mut content_ui = slot.new_child(
                UiBuilder::new()
                    .id_salt("bounded_content")
                    .max_rect(content_rect)
                    .layout(Layout::top_down(Align::Min)),
            );

            content_ui.set_clip_rect(content_ui.clip_rect().intersect(content_rect));

            add_contents(&mut content_ui)
        });

    let actual_width = response.response.rect.width();
    let resized_width = if user_resizing && actual_width >= MIN_REVIEW_MARGIN_WIDTH {
        Some(clamp_margin_width(actual_width))
    } else {
        None
    };

    (response, resized_width)
}

// Rule authority for both public panel variants. State stays in the supplied owners.
#[allow(clippy::too_many_arguments)] // One lifecycle receives the existing state owners.
pub(super) fn render_review_margin_panel_impl(
    ui: &mut Ui,
    palette: &SoulSnipPalette,
    canvas: &mut CanvasState,
    topbar: &mut TopBarState,
    margin: &mut ReviewMarginState,
    config: &mut SoulSnipConfig,
    mut voice_memo: Option<&mut VoiceMemoState>,
    microphone_config_save_error: Option<&str>,
) -> Option<Rect> {
    margin.drain_pending_config_actions(config);

    if !topbar.review_margin_open {
        margin.cancel_pending_comment_focus();
        margin.layout.clear_all();
        margin.overview_hovered = false;
        margin.hovered_card_id = None;
        margin.cancel_drag();
        margin.card_voice_memo_counts.clear();
        return None;
    }

    let review_items = canvas.review_annotations();
    margin.prune_stale_cards(&review_items);
    margin.layout.clear_frame_maps();
    margin.card_voice_memo_counts.clear();

    if canvas.scene.selected_id != margin.last_observed_selected_id {
        if let Some(sel_id) = canvas.scene.selected_id
            && canvas.is_comment_card(sel_id)
        {
            margin.last_selected_comment_box = Some(sel_id);
            for member_id in canvas.scene.group_members(sel_id) {
                margin.set_card_expanded(member_id, true);
            }
        }
        margin.last_observed_selected_id =
            canvas.scene.selected_id.filter(|id| canvas.is_comment_card(*id));
    }

    let clamped_width = clamp_margin_width(margin.width);
    margin.width = clamped_width;

    let pointer_pos =
        ui.ctx().input(|input| input.pointer.hover_pos().or_else(|| input.pointer.interact_pos()));

    let mut queued_actions: Vec<ReviewMarginAction> = Vec::new();
    let mut queued_card_audio_actions: Vec<VoiceMemoAction> = Vec::new();
    let mut non_drag_control_rects: Vec<Rect> = Vec::new();
    let mut detected_hovered_card: Option<AnnotationId> = None;
    let mut copy_bundle_requested = false;

    let (panel_resp, resized_width) = show_bounded_review_margin(
        ui,
        palette,
        clamped_width,
        |ui| {
            // 1. Autonaming Input + Destination Folder + Quick Export Settings Bar + 1-Click Copy
            render_quick_export_header_bar(
                ui,
                palette,
                canvas,
                config,
                margin,
                &mut queued_actions,
                &mut copy_bundle_requested,
            );

            let flatten = ui
                .add_enabled(
                    canvas.can_flatten_pasted_images(),
                    Button::new("Flatten image"),
                )
                .on_hover_text("Merge all pasted images into the base PNG. Annotations stay editable. Undo restores the images.");
            margin.layout.last_flatten_image_button_rect = Some(flatten.rect);
            non_drag_control_rects.push(flatten.rect);
            if flatten.clicked() {
                queued_actions.push(ReviewMarginAction::FlattenImage);
            }

            ui.add_space(6.0);
            ui.separator();
            if let Some(voice_memo) = voice_memo.as_deref_mut() {
                ui.add_space(4.0);
                let selector = render_microphone_selector(ui, palette, config, voice_memo);
                if let Some(popup_rect) = selector.inner {
                    topbar.interactive_rects.push(popup_rect);
                }
                if let Some(error) = microphone_config_save_error {
                    ui.label(
                        RichText::new(error).size(10.5).color(Color32::from_rgb(240, 120, 110)),
                    );
                }
                ui.add_space(4.0);
                render_voice_memo_section(ui, palette, canvas, voice_memo);
                ui.add_space(4.0);
                ui.separator();
            }
            ui.add_space(6.0);

            // 4. Pinned Collapsible Image Overview Section
            render_pinned_overview_card(ui, palette, canvas, margin);

            ui.add_space(if voice_memo.is_some() { 4.0 } else { 6.0 });
            ui.separator();
            ui.add_space(6.0);

            // 5. Scoped ScrollArea for Expandable Comment Cards (bvy-ui-015)
            let scroll_height = (ui.available_height() - 8.0).max(60.0);
            ScrollArea::vertical()
                .animated(margin.pending_comment_focus_id.is_none())
                .id_salt("soulsnip_review_margin_cards")
                .max_height(scroll_height)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let card_groups = AnnotationScene::build_consolidated_review_groups(&review_items);
                    if card_groups.is_empty() {
                        let empty_frame = Frame::NONE
                            .fill(palette.panel_bg)
                            .corner_radius(CornerRadius::same(6))
                            .stroke(Stroke::new(1.0, palette.border_stroke))
                            .inner_margin(Margin::symmetric(12, 12));

                        empty_frame.show(ui, |ui| {
                            ui.set_width((ui.available_width() - MARGIN_2EM).max(120.0));
                            ui.label(
                                RichText::new("No regional comments yet")
                                    .size(12.0)
                                    .strong()
                                    .color(palette.text_primary),
                            );
                            ui.add_space(4.0);
                            ui.add(
                                Label::new(
                                    RichText::new(
                                        "Select Note: Rect (R) or Ellipse (E) and drag on the canvas to attach numbered Word-style review cards.",
                                    )
                                    .size(11.0)
                                    .color(palette.text_secondary),
                                )
                                .wrap(),
                            );
                        });
                        return;
                    }

                    let effective_hover_before = synchronize_bidirectional_hover(
                        canvas.scene.hovered_id,
                        margin.hovered_card_id,
                    );

                    let shift_held = ui.ctx().input(|i| i.modifiers.shift);
                    let resolved_target = margin.resolved_comment_target(canvas);

                    for (group_idx, group) in card_groups.iter().enumerate() {
                        let item = group.primary_item();
                        let shift_held = shift_held && canvas.can_group_comment_card(item.id);
                        let is_expanded = group
                            .members
                            .iter()
                            .any(|m| margin.is_card_expanded(m.id));
                        let is_selected = resolved_target
                            .is_some_and(|tid| group.contains_id(tid))
                            || (resolved_target.is_some()
                                && group
                                    .members
                                    .iter()
                                    .any(|m| canvas.is_comment_target_selected(m.id)));
                        let is_hovered = group.members.iter().any(|m| {
                            canvas.scene.is_annotation_in_hovered_group(m.id, effective_hover_before)
                        });
                        let pres = compute_card_presentation(
                            item,
                            is_expanded,
                            is_selected,
                            is_hovered,
                            palette,
                        );

                        let card_frame = Frame::NONE
                            .fill(pres.card_fill)
                            .corner_radius(CornerRadius::same(6))
                            .stroke(pres.border_stroke)
                            .inner_margin(Margin::symmetric(10, 8));

                        let card_resp = card_frame.show(ui, |ui| {
                            render_consolidated_card_header_and_chip_bar(
                                ui,
                                palette,
                                group_idx,
                                group,
                                &pres,
                                is_expanded,
                                is_selected,
                                is_hovered,
                                shift_held,
                                canvas.can_group_comment_card(item.id),
                                margin,
                                &mut non_drag_control_rects,
                                &mut queued_actions,
                            );

                            if is_expanded {
                                ui.add_space(6.0);
                                let mut draft = group.comment.clone();
                                let editor_width =
                                    (ui.available_width() - MARGIN_2EM).max(90.0);
                                let editor_id =
                                    Id::new(("soulsnip_card_comment_editor", item.id));
                                let reveal_comment = margin.prepare_comment_focus(ui.ctx(), item.id, &draft);
                                let edit_resp = ui.add(
                                    TextEdit::multiline(&mut draft)
                                        .id(editor_id)
                                        .hint_text("Write review comment...")
                                        .desired_rows(2)
                                        .desired_width(editor_width),
                                );
                                non_drag_control_rects.push(edit_resp.rect);
                                if reveal_comment {
                                    edit_resp.scroll_to_me(Some(Align::Center));
                                }

                                if edit_resp.gained_focus() || edit_resp.has_focus() {
                                    margin.active_editor_id = Some(item.id);
                                    if edit_resp.gained_focus() {
                                        margin.last_selected_comment_box = Some(item.id);
                                        margin.overview_editor_active = false;
                                        margin.pending_overview_focus = false;
                                        canvas.active_callout_editor_id = None;
                                    }
                                } else if edit_resp.lost_focus()
                                    && margin.active_editor_id == Some(item.id)
                                {
                                    margin.active_editor_id = None;
                                }

                                if edit_resp.gained_focus() && !is_selected {
                                    queued_actions.push(ReviewMarginAction::SelectCard(item.id));
                                }

                                if draft != group.comment {
                                    queued_actions.push(ReviewMarginAction::UpdateComment {
                                        id: item.id,
                                        comment: draft,
                                    });
                                }

                                if let Some(voice_memo) = voice_memo.as_deref_mut() {
                                    let memos_for_card: Vec<VoiceMemoClip> = canvas
                                        .voice_memos
                                        .iter()
                                        .filter(|m| {
                                            m.annotation_id.is_some_and(|aid| group.contains_id(aid))
                                        })
                                        .cloned()
                                        .collect();
                                    margin
                                        .card_voice_memo_counts
                                        .insert(item.id, memos_for_card.len());
                                    render_card_voice_memo_controls(
                                        ui,
                                        palette,
                                        item.id,
                                        &memos_for_card,
                                        voice_memo,
                                        &mut margin.layout.memo_scrubber_rects,
                                        &mut queued_card_audio_actions,
                                    );
                                }
                            } else {
                                ui.add_space(3.0);
                                let preview_w =
                                    (ui.available_width() - MARGIN_2EM).max(80.0);
                                let preview_resp = ui.allocate_ui_with_layout(
                                    vec2(preview_w, 18.0),
                                    Layout::left_to_right(Align::Center),
                                    |ui| {
                                        ui.add(
                                            Label::new(
                                                RichText::new(&pres.comment_preview)
                                                    .size(11.0)
                                                    .color(palette.text_secondary),
                                            )
                                            .truncate()
                                            .sense(Sense::click()),
                                        )
                                    },
                                );
                                if preview_resp.inner.clicked() {
                                    if shift_held {
                                        queued_actions
                                            .push(ReviewMarginAction::ToggleSelectCard(item.id));
                                    } else {
                                        queued_actions
                                            .push(ReviewMarginAction::SelectCard(item.id));
                                    }
                                }
                            }
                        });

                        let card_rect = card_resp.response.rect;
                        margin.layout.consolidated_card_rects.insert(item.id, card_rect);
                        for member in &group.members {
                            margin.layout.card_screen_rects.insert(member.id, card_rect);
                        }

                        if pointer_pos.is_some_and(|p| card_rect.contains(p))
                            || card_resp.response.hovered()
                        {
                            detected_hovered_card = Some(item.id);
                            if !is_selected && !is_hovered {
                                ui.painter().rect_stroke(
                                    card_rect,
                                    CornerRadius::same(6),
                                    Stroke::new(1.5, item.color),
                                    egui::StrokeKind::Inside,
                                );
                            }
                        }

                        ui.add_space(6.0);
                    }

                    ui.add_space(MARGIN_2EM);
                });
        },
    );

    if let Some(width) = resized_width {
        margin.width = width;
    }

    let panel_rect = panel_resp.response.rect;
    margin.layout.last_panel_rect = Some(panel_rect);

    for scrubber_rect in margin.layout.memo_scrubber_rects.values() {
        non_drag_control_rects.push(*scrubber_rect);
    }
    let was_active_drag = process_review_margin_drag_and_drop(
        ui,
        palette,
        canvas,
        margin,
        &non_drag_control_rects,
        &mut queued_actions,
    );

    let primary_clicked =
        ui.ctx().input(|i| i.pointer.primary_clicked() || i.pointer.primary_pressed());
    if primary_clicked
        && !was_active_drag
        && margin.active_drag.is_none()
        && let Some(pos) = pointer_pos
        && panel_rect.contains(pos)
        && !margin.layout.card_screen_rects.values().any(|r| r.contains(pos))
        && !margin.layout.last_overview_card_rect.is_some_and(|rect| rect.contains(pos))
        && !queued_actions.iter().any(|a| {
            matches!(
                a,
                ReviewMarginAction::SelectCard(_)
                    | ReviewMarginAction::ToggleSelectCard(_)
                    | ReviewMarginAction::ShiftAddToGroup(_)
                    | ReviewMarginAction::GroupSelected
                    | ReviewMarginAction::GroupAnnotations(_)
                    | ReviewMarginAction::MergeWithPrevious(_)
                    | ReviewMarginAction::UngroupCard(_)
                    | ReviewMarginAction::DragMergeCards { .. }
                    | ReviewMarginAction::UngroupComponentPill(_)
                    | ReviewMarginAction::RemoveComponentFromGroup(_)
                    | ReviewMarginAction::MoveComponentToCard { .. }
            )
        })
    {
        queued_actions.push(ReviewMarginAction::DeselectAll);
    }

    for action in queued_actions {
        margin.apply_action_with_config(action, canvas, config);
    }
    if let Some(voice_memo) = voice_memo {
        for audio_action in queued_card_audio_actions {
            voice_memo.apply_action(audio_action, canvas);
        }
    }

    if copy_bundle_requested {
        let bundle = format_prompt_bundle_markdown_with_overview(
            &canvas.overview_notes,
            &canvas.review_annotations(),
            &canvas.voice_memos,
        );
        margin.last_copied_prompt_bundle = Some(bundle);
    }

    if let Some(pos) = pointer_pos {
        if panel_rect.contains(pos) {
            margin.hovered_card_id = detected_hovered_card;
            canvas.scene.hovered_id = synchronize_bidirectional_hover(None, margin.hovered_card_id);
        } else {
            margin.hovered_card_id = None;
            canvas.scene.hovered_id =
                synchronize_bidirectional_hover(canvas.scene.hovered_id, None);
        }
    } else {
        let synced =
            synchronize_bidirectional_hover(canvas.scene.hovered_id, margin.hovered_card_id);
        canvas.scene.hovered_id = synced;
        margin.hovered_card_id = synced.filter(|id| canvas.is_comment_card(*id));
    }

    topbar.is_dirty = canvas.is_dirty;
    topbar.can_undo = canvas.can_undo();
    topbar.can_redo = canvas.can_redo();

    Some(panel_rect)
}
