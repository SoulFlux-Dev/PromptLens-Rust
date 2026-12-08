//! Voice memo recording, playback, microphone selection, and per-card audio controls.

use std::collections::BTreeMap;

use egui::{
    Align, Button, Color32, CornerRadius, Frame, Label, Layout, Margin, Pos2, Rect, RichText,
    Sense, Stroke, Ui, vec2,
};

use super::MARGIN_2EM;
use crate::audio::{
    DEFAULT_MP3_BITRATE_KBPS, PlaybackStatus, RecordingStatus, VoiceMemoAction, VoiceMemoClip,
    VoiceMemoId, VoiceMemoState, compute_waveform_scrubber_geometry, format_duration_ms,
    scrubber_pointer_to_seek_ms,
};
use crate::canvas::{AnnotationId, CanvasState};
use crate::config::SoulSnipConfig;
use crate::theme::SoulSnipPalette;

/// Uses the application config as the only writable microphone preference.
pub fn render_microphone_selector(
    ui: &mut Ui,
    palette: &SoulSnipPalette,
    config: &mut SoulSnipConfig,
    voice_memo: &mut VoiceMemoState,
) -> egui::InnerResponse<Option<Rect>> {
    let locked = voice_memo.input_selection_locked();
    let inventory = voice_memo.input_devices();
    let label = inventory.selection_label(config.preferred_audio_input_id.as_deref());
    let mut refresh = false;
    let response = ui
        .horizontal(|ui| {
            ui.label(RichText::new("Microphone").size(10.5).color(palette.text_secondary));
            let combo = ui
                .add_enabled_ui(!locked, |ui| {
                    ui.set_max_width((ui.available_width() - 58.0).clamp(80.0, 220.0));
                    egui::ComboBox::from_id_salt("voice_memo_microphone")
                        .width(ui.available_width())
                        .truncate()
                        .selected_text(RichText::new(label).size(10.5))
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut config.preferred_audio_input_id,
                                None,
                                inventory.selection_label(None),
                            );
                            for device in &inventory.devices {
                                ui.selectable_value(
                                    &mut config.preferred_audio_input_id,
                                    Some(device.id.clone()),
                                    inventory.device_label(device),
                                )
                                .on_hover_text(&device.id);
                            }
                            ui.min_rect()
                        })
                })
                .inner;
            if ui
                .add_enabled(!locked, Button::new(RichText::new("Refresh").size(10.5)))
                .on_hover_text("Refresh microphones after connecting or disconnecting a device")
                .clicked()
            {
                refresh = true;
            }
            combo
        })
        .inner;
    if refresh {
        voice_memo.refresh_input_devices();
    }
    voice_memo.sync_input_preference(config.preferred_audio_input_id.as_deref(), locked);
    if let Some(error) = &voice_memo.input_devices().error {
        ui.label(RichText::new(error).size(10.5).color(palette.text_secondary));
    }
    if (voice_memo.use_hardware_audio || config.preferred_audio_input_id.is_some())
        && let Err(error) =
            voice_memo.input_devices().resolve(config.preferred_audio_input_id.as_deref())
    {
        ui.label(RichText::new(error).size(10.5).color(Color32::from_rgb(240, 120, 110)));
    }
    egui::InnerResponse {
        response: response.response.on_hover_text(if locked {
            "Stop recording before changing microphones"
        } else {
            "Choose the microphone used for voice memos"
        }),
        inner: response.inner,
    }
}

/// Renders the inline microphone recording bar, live level meter, and recorded voice memo playback cards.
pub fn render_voice_memo_section(
    ui: &mut Ui,
    palette: &SoulSnipPalette,
    canvas: &mut CanvasState,
    voice_memo: &mut VoiceMemoState,
) {
    let mut queued_audio_actions: Vec<VoiceMemoAction> = Vec::new();
    let is_recording = matches!(voice_memo.status_recording, RecordingStatus::Recording { .. });

    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!("Voice Memos ({})", canvas.voice_memos.len()))
                .size(11.5)
                .strong()
                .color(palette.text_primary),
        );

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(MARGIN_2EM);
            if is_recording {
                let stop_fill = Color32::from_rgb(224, 68, 62);
                let stop_ink = palette.contrast_text(stop_fill);
                if ui
                    .add(
                        Button::new(RichText::new("Stop Rec").size(10.5).strong().color(stop_ink))
                            .fill(stop_fill)
                            .corner_radius(CornerRadius::same(4)),
                    )
                    .on_hover_text("Stop recording and save voice memo (Ctrl+R)")
                    .clicked()
                {
                    queued_audio_actions.push(VoiceMemoAction::StopRecording);
                }

                if ui
                    .add(
                        Button::new(
                            RichText::new("Cancel").size(10.5).color(palette.text_secondary),
                        )
                        .corner_radius(CornerRadius::same(4)),
                    )
                    .on_hover_text("Cancel recording without saving")
                    .clicked()
                {
                    queued_audio_actions.push(VoiceMemoAction::CancelRecording);
                }
            } else {
                let rec_fill = Color32::from_rgb(214, 62, 58);
                let rec_ink = palette.contrast_text(rec_fill);
                let rec_label = match canvas.scene.selected_id {
                    Some(_) => "Rec Note Memo",
                    None => "Record Memo",
                };
                if ui
                    .add(
                        Button::new(RichText::new(rec_label).size(10.5).strong().color(rec_ink))
                            .fill(rec_fill)
                            .corner_radius(CornerRadius::same(4)),
                    )
                    .on_hover_text("Record microphone voice memo (Ctrl+R)")
                    .clicked()
                {
                    queued_audio_actions.push(VoiceMemoAction::StartRecording {
                        annotation_id: canvas.scene.selected_id,
                    });
                }
            }
        });
    });

    if let RecordingStatus::Recording { elapsed_ms, live_rms, live_peak, .. } =
        voice_memo.status_recording
    {
        ui.add_space(4.0);
        let rec_frame = Frame::NONE
            .fill(palette.panel_bg)
            .corner_radius(CornerRadius::same(5))
            .stroke(Stroke::new(1.2, Color32::from_rgb(224, 68, 62)))
            .inner_margin(Margin::symmetric(8, 6));
        rec_frame.show(ui, |ui| {
            ui.set_width((ui.available_width() - MARGIN_2EM).max(100.0));
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("REC {}", format_duration_ms(elapsed_ms)))
                        .size(11.0)
                        .strong()
                        .color(Color32::from_rgb(255, 102, 96)),
                );
                let meter_w = (ui.available_width() - 8.0).max(40.0);
                let (meter_rect, _) = ui.allocate_exact_size(vec2(meter_w, 8.0), Sense::hover());
                ui.painter().rect_filled(meter_rect, CornerRadius::same(3), palette.titlebar_bg);
                let fill_w = (meter_rect.width() * live_peak.clamp(0.05, 1.0)).max(2.0);
                let active_rect =
                    Rect::from_min_size(meter_rect.min, vec2(fill_w, meter_rect.height()));
                let meter_color = if live_rms > 0.75 {
                    Color32::from_rgb(255, 92, 87)
                } else {
                    Color32::from_rgb(72, 209, 132)
                };
                ui.painter().rect_filled(active_rect, CornerRadius::same(3), meter_color);
            });
        });
    }

    if !canvas.voice_memos.is_empty() {
        ui.add_space(4.0);
        for memo in &canvas.voice_memos {
            let (is_playing, is_paused, pos_ms) = match voice_memo.status_playback {
                PlaybackStatus::Playing { memo_id, position_ms, .. } if memo_id == memo.id => {
                    (true, false, position_ms)
                }
                PlaybackStatus::Paused { memo_id, position_ms, .. } if memo_id == memo.id => {
                    (false, true, position_ms)
                }
                _ => (false, false, 0),
            };

            let memo_border = if is_playing {
                Stroke::new(1.5, palette.accent_primary)
            } else {
                Stroke::new(1.0, palette.border_stroke)
            };

            let memo_frame = Frame::NONE
                .fill(palette.panel_bg)
                .corner_radius(CornerRadius::same(5))
                .stroke(memo_border)
                .inner_margin(Margin::symmetric(8, 6));

            memo_frame.show(ui, |ui| {
                ui.set_width((ui.available_width() - MARGIN_2EM).max(110.0));
                ui.horizontal(|ui| {
                    let transport_label = if is_playing { "Pause" } else { "Play" };
                    let transport_fill =
                        if is_playing { palette.accent_primary } else { palette.control_hover_bg };
                    let transport_ink = if is_playing {
                        palette.contrast_text(transport_fill)
                    } else {
                        palette.text_primary
                    };

                    if ui
                        .add(
                            Button::new(
                                RichText::new(transport_label)
                                    .size(10.5)
                                    .strong()
                                    .color(transport_ink),
                            )
                            .fill(transport_fill)
                            .corner_radius(CornerRadius::same(4)),
                        )
                        .clicked()
                    {
                        if is_playing {
                            queued_audio_actions.push(VoiceMemoAction::PausePlayback);
                        } else if is_paused {
                            queued_audio_actions.push(VoiceMemoAction::ResumePlayback(memo.id));
                        } else {
                            queued_audio_actions.push(VoiceMemoAction::PlayMemo(memo.id));
                        }
                    }

                    if (is_playing || is_paused)
                        && ui
                            .add(
                                Button::new(
                                    RichText::new("Stop").size(10.0).color(palette.text_secondary),
                                )
                                .corner_radius(CornerRadius::same(4)),
                            )
                            .clicked()
                    {
                        queued_audio_actions.push(VoiceMemoAction::StopPlayback);
                    }

                    ui.add(
                        Label::new(
                            RichText::new(format!(
                                "{} ({}/{})",
                                memo.title,
                                format_duration_ms(pos_ms),
                                format_duration_ms(memo.duration_ms)
                            ))
                            .size(10.5)
                            .color(palette.text_primary),
                        )
                        .truncate(),
                    );

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add_sized(
                                vec2(20.0, 18.0),
                                Button::new(
                                    RichText::new("x").size(10.5).color(palette.text_secondary),
                                )
                                .fill(Color32::TRANSPARENT)
                                .corner_radius(CornerRadius::same(4)),
                            )
                            .on_hover_text("Delete voice memo")
                            .clicked()
                        {
                            queued_audio_actions.push(VoiceMemoAction::DeleteMemo(memo.id));
                        }
                    });
                });

                // Inline interactive waveform scrubber bar (click or drag to seek)
                ui.add_space(3.0);
                let wave_w = (ui.available_width() - 4.0).max(60.0);
                let (wave_rect, wave_resp) =
                    ui.allocate_exact_size(vec2(wave_w, 16.0), Sense::click_and_drag());
                ui.painter().rect_filled(wave_rect, CornerRadius::same(3), palette.titlebar_bg);

                let scrubber_geom = compute_waveform_scrubber_geometry(
                    wave_rect,
                    &memo.waveform_peaks,
                    pos_ms,
                    memo.duration_ms,
                );
                for bar in &scrubber_geom.bars {
                    let bar_color =
                        if bar.is_played { palette.accent_primary } else { palette.text_secondary };
                    ui.painter().rect_filled(bar.rect, CornerRadius::same(1), bar_color);
                }
                if is_playing || is_paused {
                    ui.painter().line_segment(
                        [
                            Pos2::new(scrubber_geom.playhead_x, wave_rect.min.y + 1.0),
                            Pos2::new(scrubber_geom.playhead_x, wave_rect.max.y - 1.0),
                        ],
                        Stroke::new(1.5, palette.text_primary),
                    );
                }

                if (wave_resp.clicked() || wave_resp.dragged())
                    && let Some(pointer_pos) = wave_resp.interact_pointer_pos()
                {
                    let seek_ms =
                        scrubber_pointer_to_seek_ms(wave_rect, pointer_pos.x, memo.duration_ms);
                    queued_audio_actions.push(VoiceMemoAction::SeekPlayback {
                        memo_id: memo.id,
                        position_ms: seek_ms,
                    });
                }
            });
            ui.add_space(4.0);
        }
    }

    for action in queued_audio_actions {
        voice_memo.apply_action(action, canvas);
    }
    if let Some(error) = &voice_memo.last_error {
        ui.label(RichText::new(error).size(10.5).color(Color32::from_rgb(240, 120, 110)));
    }
}

/// Renders per-card voice memo recording (`16kHz mono 32kbps MP3`) and inline audio player with
/// interactive waveform scrubber progress bar inside an expanded review margin card.
pub fn render_card_voice_memo_controls(
    ui: &mut Ui,
    palette: &SoulSnipPalette,
    annotation_id: AnnotationId,
    memos_for_card: &[VoiceMemoClip],
    voice_memo: &VoiceMemoState,
    memo_scrubber_rects: &mut BTreeMap<VoiceMemoId, Rect>,
    queued_audio_actions: &mut Vec<VoiceMemoAction>,
) {
    let is_recording_any = matches!(voice_memo.status_recording, RecordingStatus::Recording { .. });
    let is_recording_this_card = matches!(
        voice_memo.status_recording,
        RecordingStatus::Recording {
            target_annotation_id: Some(target_id),
            ..
        } if target_id == annotation_id
    );

    ui.add_space(5.0);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!(
                "Voice Notes ({}) - {}kbps MP3",
                memos_for_card.len(),
                DEFAULT_MP3_BITRATE_KBPS
            ))
            .size(10.5)
            .color(palette.text_secondary),
        );

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(MARGIN_2EM);
            if is_recording_this_card {
                let stop_fill = Color32::from_rgb(224, 68, 62);
                let stop_ink = palette.contrast_text(stop_fill);
                if ui
                    .add(
                        Button::new(RichText::new("Stop Rec").size(10.0).strong().color(stop_ink))
                            .fill(stop_fill)
                            .corner_radius(CornerRadius::same(4)),
                    )
                    .on_hover_text("Stop recording and encode 16kHz mono 32kbps MP3 clip")
                    .clicked()
                {
                    queued_audio_actions.push(VoiceMemoAction::StopRecording);
                }
            } else {
                let rec_fill = Color32::from_rgb(214, 62, 58);
                let rec_ink = palette.contrast_text(rec_fill);
                if ui
                    .add_enabled(
                        !is_recording_any,
                        Button::new(RichText::new("Rec Voice").size(10.0).strong().color(rec_ink))
                            .fill(rec_fill)
                            .corner_radius(CornerRadius::same(4)),
                    )
                    .on_hover_text("Record 16kHz mono 32kbps MP3 voice memo for this card")
                    .clicked()
                {
                    queued_audio_actions.push(VoiceMemoAction::StartRecording {
                        annotation_id: Some(annotation_id),
                    });
                }
            }
        });
    });

    for memo in memos_for_card {
        ui.add_space(4.0);
        let (is_playing, is_paused, pos_ms) = match voice_memo.status_playback {
            PlaybackStatus::Playing { memo_id, position_ms, .. } if memo_id == memo.id => {
                (true, false, position_ms)
            }
            PlaybackStatus::Paused { memo_id, position_ms, .. } if memo_id == memo.id => {
                (false, true, position_ms)
            }
            _ => (false, false, 0),
        };

        let memo_border = if is_playing {
            Stroke::new(1.5, palette.accent_primary)
        } else {
            Stroke::new(1.0, palette.border_stroke)
        };

        let memo_frame = Frame::NONE
            .fill(palette.titlebar_bg)
            .corner_radius(CornerRadius::same(5))
            .stroke(memo_border)
            .inner_margin(Margin::symmetric(6, 5));

        memo_frame.show(ui, |ui| {
            ui.set_width((ui.available_width() - MARGIN_2EM).max(90.0));
            ui.horizontal(|ui| {
                let transport_label = if is_playing { "Pause" } else { "Play" };
                let transport_fill =
                    if is_playing { palette.accent_primary } else { palette.control_hover_bg };
                let transport_ink = if is_playing {
                    palette.contrast_text(transport_fill)
                } else {
                    palette.text_primary
                };

                if ui
                    .add(
                        Button::new(
                            RichText::new(transport_label).size(10.0).strong().color(transport_ink),
                        )
                        .fill(transport_fill)
                        .corner_radius(CornerRadius::same(4)),
                    )
                    .clicked()
                {
                    if is_playing {
                        queued_audio_actions.push(VoiceMemoAction::PausePlayback);
                    } else if is_paused {
                        queued_audio_actions.push(VoiceMemoAction::ResumePlayback(memo.id));
                    } else {
                        queued_audio_actions.push(VoiceMemoAction::PlayMemo(memo.id));
                    }
                }

                if (is_playing || is_paused)
                    && ui
                        .add(
                            Button::new(
                                RichText::new("Stop").size(9.5).color(palette.text_secondary),
                            )
                            .corner_radius(CornerRadius::same(4)),
                        )
                        .clicked()
                {
                    queued_audio_actions.push(VoiceMemoAction::StopPlayback);
                }

                let kb_size = (memo.mp3_size_bytes() as f32) / 1000.0;
                ui.add(
                    Label::new(
                        RichText::new(format!(
                            "{}/{} ({:.1} KB MP3)",
                            format_duration_ms(pos_ms),
                            format_duration_ms(memo.duration_ms),
                            kb_size
                        ))
                        .size(10.0)
                        .color(palette.text_primary),
                    )
                    .truncate(),
                );

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add_sized(
                            vec2(18.0, 16.0),
                            Button::new(
                                RichText::new("x").size(10.0).color(palette.text_secondary),
                            )
                            .fill(Color32::TRANSPARENT)
                            .corner_radius(CornerRadius::same(4)),
                        )
                        .on_hover_text("Delete card voice memo")
                        .clicked()
                    {
                        queued_audio_actions.push(VoiceMemoAction::DeleteMemo(memo.id));
                    }
                });
            });

            ui.add_space(3.0);
            let wave_w = (ui.available_width() - 4.0).max(56.0);
            let (wave_rect, wave_resp) =
                ui.allocate_exact_size(vec2(wave_w, 16.0), Sense::click_and_drag());
            memo_scrubber_rects.insert(memo.id, wave_rect);

            ui.painter().rect_filled(wave_rect, CornerRadius::same(3), palette.panel_bg);

            let scrubber_geom = compute_waveform_scrubber_geometry(
                wave_rect,
                &memo.waveform_peaks,
                pos_ms,
                memo.duration_ms,
            );
            for bar in &scrubber_geom.bars {
                let bar_color =
                    if bar.is_played { palette.accent_primary } else { palette.text_secondary };
                ui.painter().rect_filled(bar.rect, CornerRadius::same(1), bar_color);
            }
            if is_playing || is_paused {
                ui.painter().line_segment(
                    [
                        Pos2::new(scrubber_geom.playhead_x, wave_rect.min.y + 1.0),
                        Pos2::new(scrubber_geom.playhead_x, wave_rect.max.y - 1.0),
                    ],
                    Stroke::new(1.5, palette.text_primary),
                );
            }

            if (wave_resp.clicked() || wave_resp.dragged())
                && let Some(pointer_pos) = wave_resp.interact_pointer_pos()
            {
                let seek_ms =
                    scrubber_pointer_to_seek_ms(wave_rect, pointer_pos.x, memo.duration_ms);
                queued_audio_actions
                    .push(VoiceMemoAction::SeekPlayback { memo_id: memo.id, position_ms: seek_ms });
            }
        });
    }
}
