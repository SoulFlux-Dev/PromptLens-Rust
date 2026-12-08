#[test]
fn ux023_device_ids_resolve_duplicate_names_and_missing_inputs() {
    let inputs = super::AudioInputDevices {
        devices: vec![
            super::AudioInputDevice { id: "wasapi:a".into(), name: "USB Microphone".into() },
            super::AudioInputDevice { id: "wasapi:b".into(), name: "USB Microphone".into() },
        ],
        default_id: Some("wasapi:a".into()),
        error: None,
    };
    assert_eq!(inputs.resolve(None).unwrap().id, "wasapi:a");
    assert_eq!(inputs.resolve(Some("wasapi:b")).unwrap().id, "wasapi:b");
    assert_ne!(inputs.device_label(&inputs.devices[0]), inputs.device_label(&inputs.devices[1]));
    assert!(inputs.selection_label(None).contains("USB Microphone"));
    assert!(inputs.resolve(Some("wasapi:missing")).unwrap_err().contains("unavailable"));
    assert!(inputs.selection_label(Some("wasapi:missing")).contains("unavailable"));
}

#[test]
fn ux023_recording_keeps_effective_device_and_rejects_unavailable_selection() {
    let mut state = super::VoiceMemoState::with_simulated_backend();
    state.set_test_input_devices(super::AudioInputDevices {
        devices: vec![super::AudioInputDevice { id: "wasapi:a".into(), name: "Mic".into() }],
        default_id: Some("wasapi:a".into()),
        error: None,
    });
    let mut canvas = crate::canvas::CanvasState::default();
    state.sync_input_preference(Some("wasapi:a"), false);
    state.apply_action(super::VoiceMemoAction::StartRecording { annotation_id: None }, &mut canvas);
    state.push_captured_samples_f32(&[0.25; 100], 16_000, 1);
    state.sync_input_preference(Some("wasapi:missing"), true);
    state.refresh_input_devices();
    state.apply_action(
        super::VoiceMemoAction::StartRecording { annotation_id: Some(9) },
        &mut canvas,
    );
    assert_eq!(state.preferred_input_id.as_deref(), Some("wasapi:a"));
    assert!(matches!(
        state.status_recording,
        super::RecordingStatus::Recording { target_annotation_id: None, captured_samples: 100, .. }
    ));
    state.apply_action(super::VoiceMemoAction::CancelRecording, &mut canvas);
    state.sync_input_preference(Some("wasapi:missing"), false);
    state.apply_action(super::VoiceMemoAction::StartRecording { annotation_id: None }, &mut canvas);
    assert_eq!(state.status_recording, super::RecordingStatus::Idle);
    assert!(state.last_error.as_deref().unwrap().contains("unavailable"));
    assert!(canvas.voice_memos.is_empty());
}

#[test]
fn ux023_native_input_errors_never_create_recording_or_fake_audio() {
    let mut state = super::VoiceMemoState::with_simulated_backend();
    let mut canvas = crate::canvas::CanvasState::default();
    state.use_hardware_audio = true;
    state.sync_input_preference(Some("invalid-device-id"), false);
    state.apply_action(super::VoiceMemoAction::StartRecording { annotation_id: None }, &mut canvas);
    assert_eq!(state.status_recording, super::RecordingStatus::Idle);
    assert!(state.last_error.as_deref().unwrap().contains("Invalid saved microphone"));
    state.use_hardware_audio = false;
    state.sync_input_preference(None, false);
    state.apply_action(super::VoiceMemoAction::StartRecording { annotation_id: None }, &mut canvas);
    state.use_hardware_audio = true;
    state.advance_recording(0.5);
    assert!(!state.apply_action(super::VoiceMemoAction::StopRecording, &mut canvas));
    assert!(state.last_error.as_deref().unwrap().contains("captured no audio"));
    assert!(canvas.voice_memos.is_empty());
}
use super::*;

#[test]
fn downmix_and_resample_to_16khz_mono_is_deterministic() {
    // 48kHz stereo input for 100ms = 4,800 frames (9,600 interleaved samples)
    let frames_48k = 4_800usize;
    let mut stereo_48k = Vec::with_capacity(frames_48k * 2);
    for i in 0..frames_48k {
        let t = (i as f32) / 48_000.0;
        let left = (std::f32::consts::TAU * 440.0 * t).sin() * 0.8;
        let right = (std::f32::consts::TAU * 440.0 * t).sin() * 0.4;
        stereo_48k.push(left);
        stereo_48k.push(right);
    }

    let mono_48k = downmix_to_mono_f32(&stereo_48k, 2);
    assert_eq!(mono_48k.len(), frames_48k);

    let mono_16k = resample_linear_f32(&mono_48k, 48_000, DEFAULT_VOICE_SAMPLE_RATE);
    assert_eq!(mono_16k.len(), 1_600);

    let pcm16 = f32_to_pcm16(&mono_16k);
    assert_eq!(pcm16.len(), 1_600);
    let (rms, peak) = compute_rms_and_peak(&pcm16);
    assert!(rms > 0.35 && rms < 0.50);
    assert!(peak > 0.55 && peak <= 0.62);
}

#[test]
fn wav_pcm16_roundtrip_and_corruption_rejection() {
    let tone = synthesize_test_tone_pcm16(440.0, 250, DEFAULT_VOICE_SAMPLE_RATE);
    assert_eq!(tone.len(), 4_000);

    let wav = encode_wav_pcm16(&tone, DEFAULT_VOICE_SAMPLE_RATE, DEFAULT_VOICE_CHANNELS)
        .expect("WAV encode should succeed");
    assert_eq!(&wav[0..4], b"RIFF");
    assert_eq!(&wav[8..12], b"WAVE");
    assert_eq!(wav.len(), 44 + tone.len() * 2);

    let (decoded, rate, channels) = decode_wav_pcm16(&wav).expect("WAV decode should round-trip");
    assert_eq!(rate, DEFAULT_VOICE_SAMPLE_RATE);
    assert_eq!(channels, DEFAULT_VOICE_CHANNELS);
    assert_eq!(decoded, tone);

    // Reject bad magic signature
    let mut bad_sig = wav.clone();
    bad_sig[0] = b'X';
    assert_eq!(decode_wav_pcm16(&bad_sig), Err(VoiceMemoError::InvalidWavSignature));

    // Reject truncated header
    assert_eq!(decode_wav_pcm16(&wav[..20]), Err(VoiceMemoError::TruncatedWavHeader));

    // Reject non-PCM format tag
    let mut bad_fmt = wav.clone();
    bad_fmt[20] = 3; // IEEE float tag instead of 1 (PCM)
    assert!(matches!(decode_wav_pcm16(&bad_fmt), Err(VoiceMemoError::UnsupportedWavFormat(_))));

    // Reject out-of-bounds data chunk size
    let mut bad_data_size = wav.clone();
    let huge = 999_999_u32.to_le_bytes();
    bad_data_size[40..44].copy_from_slice(&huge);
    assert_eq!(decode_wav_pcm16(&bad_data_size), Err(VoiceMemoError::InvalidDataChunk));
}

#[test]
fn voice_memo_clip_smart_png_track_roundtrip() {
    let samples = synthesize_test_tone_pcm16(523.25, 400, DEFAULT_VOICE_SAMPLE_RATE);
    let clip = VoiceMemoClip::from_pcm16(
        1,
        "Voice Memo #1 (Note #2)",
        Some(2),
        DEFAULT_VOICE_SAMPLE_RATE,
        DEFAULT_VOICE_CHANNELS,
        samples.clone(),
    )
    .expect("Clip creation should succeed");

    assert_eq!(clip.duration_ms, 400);
    assert_eq!(clip.waveform_peaks.len(), DEFAULT_WAVEFORM_BUCKETS);

    let track = clip.to_smart_png_track().expect("Track serialization should succeed");
    assert_eq!(track.format, "audio/wav");
    assert_eq!(track.sample_rate, DEFAULT_VOICE_SAMPLE_RATE);
    assert_eq!(track.channels, DEFAULT_VOICE_CHANNELS);
    assert_eq!(track.duration_ms, 400);

    let restored = VoiceMemoClip::from_smart_png_track(1, &track)
        .expect("Track deserialization should succeed");
    assert_eq!(restored.annotation_id, Some(2));
    assert_eq!(restored.sample_rate, DEFAULT_VOICE_SAMPLE_RATE);
    assert_eq!(restored.channels, DEFAULT_VOICE_CHANNELS);
    assert_eq!(restored.samples_i16, samples);
}

#[test]
fn voice_memo_state_record_play_pause_seek_volume_and_delete_lifecycle() {
    let mut canvas = CanvasState::new(egui::vec2(32.0, 32.0));
    let mut state = VoiceMemoState::with_simulated_backend();

    // Start recording attached to annotation #1
    state.apply_action(VoiceMemoAction::StartRecording { annotation_id: Some(1) }, &mut canvas);
    assert!(matches!(
        state.status_recording,
        RecordingStatus::Recording { target_annotation_id: Some(1), .. }
    ));

    // Feed 500ms of 48kHz stereo samples
    let stereo_48k = vec![0.5_f32; 48_000]; // 24,000 stereo frames = 500ms
    state.push_captured_samples_f32(&stereo_48k, 48_000, 2);
    if let RecordingStatus::Recording { elapsed_ms, captured_samples, live_peak, .. } =
        state.status_recording
    {
        assert_eq!(captured_samples, 8_000);
        assert_eq!(elapsed_ms, 500);
        assert!(live_peak > 0.45);
    } else {
        panic!("Expected Recording status");
    }

    // Stop recording and commit clip to canvas
    assert!(state.apply_action(VoiceMemoAction::StopRecording, &mut canvas));
    assert_eq!(state.status_recording, RecordingStatus::Idle);
    assert_eq!(canvas.voice_memos.len(), 1);
    let memo_id = canvas.voice_memos[0].id;
    assert_eq!(memo_id, 1);
    assert_eq!(canvas.voice_memos[0].annotation_id, Some(1));
    assert_eq!(canvas.voice_memos[0].duration_ms, 500);

    // Start inline playback
    state.apply_action(VoiceMemoAction::PlayMemo(memo_id), &mut canvas);
    assert_eq!(
        state.status_playback,
        PlaybackStatus::Playing { memo_id, position_ms: 0, duration_ms: 500 }
    );

    // Advance playback by 200ms
    state.advance_playback(0.20, &canvas.voice_memos);
    assert_eq!(
        state.status_playback,
        PlaybackStatus::Playing { memo_id, position_ms: 200, duration_ms: 500 }
    );

    // Pause and seek to 350ms
    state.apply_action(VoiceMemoAction::PausePlayback, &mut canvas);
    assert_eq!(
        state.status_playback,
        PlaybackStatus::Paused { memo_id, position_ms: 200, duration_ms: 500 }
    );

    state.apply_action(VoiceMemoAction::SeekPlayback { memo_id, position_ms: 350 }, &mut canvas);
    assert_eq!(
        state.status_playback,
        PlaybackStatus::Paused { memo_id, position_ms: 350, duration_ms: 500 }
    );

    // Resume and update volume immediately (`bvy-aud-002`)
    state.apply_action(VoiceMemoAction::SetVolume(0.65), &mut canvas);
    assert!((state.volume - 0.65).abs() < 1e-6);
    state.apply_action(VoiceMemoAction::ResumePlayback(memo_id), &mut canvas);
    assert_eq!(
        state.status_playback,
        PlaybackStatus::Playing { memo_id, position_ms: 350, duration_ms: 500 }
    );

    // Delete active memo and verify immediate playback teardown
    assert!(state.apply_action(VoiceMemoAction::DeleteMemo(memo_id), &mut canvas));
    assert!(canvas.voice_memos.is_empty());
    assert_eq!(state.status_playback, PlaybackStatus::Stopped);
}

#[test]
fn cpal_device_probe_executes_without_panicking() {
    let status = probe_cpal_audio_devices();
    match status.backend {
        AudioBackendKind::CpalHardware => {
            assert!(status.input_available || status.output_available);
        }
        AudioBackendKind::SimulatedFallback => {
            assert!(!status.input_available && !status.output_available);
        }
    }
}

#[test]
fn speech_optimized_mp3_16khz_mono_32kbps_encoding_header_and_500kb_budget_verification() {
    // 1. Parse canonical 4-byte MPEG-2 Layer III 16kHz 32kbps Mono header
    let hdr = parse_mp3_frame_header(MP3_SPEECH_FRAME_HEADER)
        .expect("Canonical MP3 speech frame header must parse");
    assert_eq!(hdr.mpeg_version, 2);
    assert_eq!(hdr.layer, 3);
    assert!(!hdr.crc_protected);
    assert_eq!(hdr.bitrate_kbps, DEFAULT_MP3_BITRATE_KBPS);
    assert_eq!(hdr.sample_rate, DEFAULT_VOICE_SAMPLE_RATE);
    assert!(!hdr.padded);
    assert_eq!(hdr.channel_mode, Mp3ChannelMode::SingleChannelMono);
    assert_eq!(hdr.channel_mode.channels(), 1);
    assert_eq!(hdr.samples_per_frame, MP3_SAMPLES_PER_FRAME);
    assert_eq!(hdr.frame_size_bytes, MP3_FRAME_SIZE_BYTES);

    // 2. Encode a full 60-second (60_000 ms) 16kHz mono speech recording and verify < 500KB/min budget
    let one_minute_samples = synthesize_test_tone_pcm16(320.0, 60_000, DEFAULT_VOICE_SAMPLE_RATE);
    assert_eq!(one_minute_samples.len(), 960_000);

    let mp3_bytes = encode_mp3_speech_16k_mono_32kbps(
        &one_minute_samples,
        DEFAULT_VOICE_SAMPLE_RATE,
        DEFAULT_VOICE_CHANNELS,
    )
    .expect("60-second MP3 encoding must succeed");

    // 960_000 / 576 = 1667 frames * 144 bytes = 240_048 bytes (~234.4 KiB < 500_000 bytes)
    assert!(
        mp3_bytes.len() < MAX_MP3_BYTES_PER_MINUTE,
        "60-second MP3 payload ({} bytes) must be strictly under 500KB/min ({} bytes)",
        mp3_bytes.len(),
        MAX_MP3_BYTES_PER_MINUTE
    );
    assert_eq!(&mp3_bytes[0..4], &MP3_SPEECH_FRAME_HEADER);

    let receipt = verify_mp3_speech_bitstream(&mp3_bytes)
        .expect("Bitstream verification must pass for 16kHz mono 32kbps MP3");
    assert!(receipt.valid);
    assert_eq!(receipt.sample_rate, 16_000);
    assert_eq!(receipt.channels, 1);
    assert_eq!(receipt.bitrate_kbps, 32);
    assert_eq!(receipt.estimated_duration_ms, 60_000);
    assert_eq!(receipt.bytes_per_minute, 240_000);
    assert!(receipt.within_500kb_per_min_budget);

    // 3. Round-trip decode MP3 bitstream and verify sample count, rate, channels, and SmartPngVoiceMemoTrack ("audio/mpeg")
    let (decoded_pcm, dec_rate, dec_channels) =
        decode_mp3_speech_16k_mono_32kbps(&mp3_bytes).expect("MP3 decode must succeed");
    assert_eq!(dec_rate, 16_000);
    assert_eq!(dec_channels, 1);
    assert_eq!(decoded_pcm.len(), one_minute_samples.len());

    let clip = VoiceMemoClip::from_pcm16(
        7,
        "Voice Memo #7 (Note #3)",
        Some(3),
        DEFAULT_VOICE_SAMPLE_RATE,
        DEFAULT_VOICE_CHANNELS,
        synthesize_test_tone_pcm16(440.0, 1_000, DEFAULT_VOICE_SAMPLE_RATE),
    )
    .expect("VoiceMemoClip creation must succeed");
    assert!(clip.mp3_size_bytes() > 0);
    assert!(clip.mp3_bytes_per_minute() < MAX_MP3_BYTES_PER_MINUTE);
    assert!(clip.verify_mp3_bitstream().expect("Clip MP3 bitstream").valid);

    let mp3_track =
        clip.to_mp3_smart_png_track().expect("MP3 Smart PNG track conversion must succeed");
    assert_eq!(mp3_track.format, DEFAULT_MP3_MIME_FORMAT);
    assert_eq!(mp3_track.sample_rate, 16_000);
    assert_eq!(mp3_track.channels, 1);
    assert_eq!(mp3_track.duration_ms, 1_000);

    let restored_from_mp3 = VoiceMemoClip::from_smart_png_track(7, &mp3_track)
        .expect("Restoring VoiceMemoClip from audio/mpeg Smart PNG track must succeed");
    assert_eq!(restored_from_mp3.annotation_id, Some(3));
    assert_eq!(restored_from_mp3.sample_rate, 16_000);
    assert_eq!(restored_from_mp3.channels, 1);
    assert_eq!(restored_from_mp3.duration_ms, 1_000);
    assert_eq!(restored_from_mp3.mp3_bytes, clip.mp3_bytes);

    // 4. Negative checks: reject corrupted syncword, stereo header, or truncated frame
    let mut bad_sync = clip.mp3_bytes.clone();
    bad_sync[0] = 0x00;
    assert!(matches!(
        verify_mp3_speech_bitstream(&bad_sync),
        Err(VoiceMemoError::InvalidMp3Header(_))
    ));

    let mut bad_stereo = clip.mp3_bytes.clone();
    bad_stereo[3] = 0x04; // Channel mode 00 = Stereo instead of 11 = SingleChannelMono
    assert!(matches!(
        verify_mp3_speech_bitstream(&bad_stereo),
        Err(VoiceMemoError::InvalidMp3Header(_))
    ));

    assert_eq!(
        verify_mp3_speech_bitstream(&clip.mp3_bytes[..50]),
        Err(VoiceMemoError::TruncatedMp3Frame)
    );
}

#[test]
fn waveform_scrubber_geometry_and_inline_playback_play_pause_seek_transitions() {
    let samples = synthesize_test_tone_pcm16(440.0, 2_000, DEFAULT_VOICE_SAMPLE_RATE);
    let peaks = compute_waveform_peaks(&samples, DEFAULT_WAVEFORM_BUCKETS);
    let track_rect = Rect::from_min_max(Pos2::new(100.0, 50.0), Pos2::new(300.0, 66.0));

    // 1. At 50% progress (1_000 ms of 2_000 ms), playhead_x is at the midpoint (200.0) and first half of bars are marked played
    let geom_half = compute_waveform_scrubber_geometry(track_rect, &peaks, 1_000, 2_000);
    assert!((geom_half.progress_ratio - 0.5).abs() < 1e-5);
    assert!((geom_half.playhead_x - 200.0).abs() < 1e-4);
    assert_eq!(geom_half.bars.len(), DEFAULT_WAVEFORM_BUCKETS);
    assert!(geom_half.bars[0].is_played);
    assert!(geom_half.bars[16].is_played);
    assert!(!geom_half.bars[DEFAULT_WAVEFORM_BUCKETS - 1].is_played);

    // 2. Pointer scrub coordinate mapping clamps to [0, duration_ms] and resolves exact fractional timestamps
    assert_eq!(scrubber_pointer_to_seek_ms(track_rect, 50.0, 2_000), 0);
    assert_eq!(scrubber_pointer_to_seek_ms(track_rect, 150.0, 2_000), 500);
    assert_eq!(scrubber_pointer_to_seek_ms(track_rect, 250.0, 2_000), 1_500);
    assert_eq!(scrubber_pointer_to_seek_ms(track_rect, 350.0, 2_000), 2_000);
}
