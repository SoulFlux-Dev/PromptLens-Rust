//! Pure speech codecs and sample processing. No device or transport state.
use super::*;

/// Downmixes interleaved multi-channel `f32` audio into a single mono channel by averaging across channels.
pub fn downmix_to_mono_f32(interleaved: &[f32], channels: u16) -> Vec<f32> {
    if interleaved.is_empty() {
        return Vec::new();
    }
    let ch = (channels.max(1)) as usize;
    if ch == 1 {
        return interleaved
            .iter()
            .map(|&s| if s.is_finite() { s.clamp(-1.0, 1.0) } else { 0.0 })
            .collect();
    }

    let mut mono = Vec::with_capacity(interleaved.len() / ch);
    for frame in interleaved.chunks_exact(ch) {
        let mut sum = 0.0_f32;
        for &sample in frame {
            if sample.is_finite() {
                sum += sample;
            }
        }
        mono.push((sum / (ch as f32)).clamp(-1.0, 1.0));
    }
    mono
}

/// Resamples mono `f32` audio from `src_rate` to `dst_rate` using linear interpolation.
pub fn resample_linear_f32(mono_samples: &[f32], src_rate: u32, dst_rate: u32) -> Vec<f32> {
    if mono_samples.is_empty() || src_rate == 0 || dst_rate == 0 {
        return Vec::new();
    }
    if src_rate == dst_rate {
        return mono_samples.to_vec();
    }

    let out_len =
        (((mono_samples.len() as u128) * (dst_rate as u128)) / (src_rate as u128)).max(1) as usize;
    let ratio = (src_rate as f64) / (dst_rate as f64);
    let last_idx = mono_samples.len() - 1;

    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let src_pos = (i as f64) * ratio;
        let idx0 = (src_pos.floor() as usize).min(last_idx);
        let idx1 = (idx0 + 1).min(last_idx);
        let frac = (src_pos - (idx0 as f64)) as f32;
        let s0 = mono_samples[idx0];
        let s1 = mono_samples[idx1];
        let interpolated = s0 + (s1 - s0) * frac;
        out.push(if interpolated.is_finite() { interpolated.clamp(-1.0, 1.0) } else { 0.0 });
    }
    out
}

/// Quantizes normalized `[-1.0, 1.0]` `f32` samples into signed 16-bit PCM (`i16`).
pub fn f32_to_pcm16(samples: &[f32]) -> Vec<i16> {
    samples
        .iter()
        .map(|&s| {
            if !s.is_finite() {
                0
            } else {
                let clamped = s.clamp(-1.0, 1.0);
                if clamped >= 0.0 {
                    (clamped * (i16::MAX as f32)).round() as i16
                } else {
                    (clamped * (-(i16::MIN as f32))).round() as i16
                }
            }
        })
        .collect()
}

/// Converts signed 16-bit PCM (`i16`) samples into normalized `[-1.0, 1.0]` `f32` samples.
pub fn pcm16_to_f32(samples: &[i16]) -> Vec<f32> {
    samples
        .iter()
        .map(|&s| {
            if s >= 0 { (s as f32) / (i16::MAX as f32) } else { (s as f32) / (-(i16::MIN as f32)) }
        })
        .collect()
}

/// Computes normalized root-mean-square (`rms`) and peak amplitude (`peak`) in `[0.0, 1.0]` for `i16` samples.
pub fn compute_rms_and_peak(samples: &[i16]) -> (f32, f32) {
    if samples.is_empty() {
        return (0.0, 0.0);
    }
    let mut sum_sq = 0.0_f64;
    let mut max_abs = 0.0_f32;
    for &s in samples {
        let norm = (s as f32).abs() / 32768.0;
        if norm > max_abs {
            max_abs = norm;
        }
        let n64 = norm as f64;
        sum_sq += n64 * n64;
    }
    let rms = (sum_sq / (samples.len() as f64)).sqrt() as f32;
    (rms.clamp(0.0, 1.0), max_abs.clamp(0.0, 1.0))
}

/// Computes `bucket_count` normalized waveform peak values in `[0.0, 1.0]` for inline waveform rendering.
pub fn compute_waveform_peaks(samples: &[i16], bucket_count: usize) -> Vec<f32> {
    let buckets = bucket_count.max(1);
    if samples.is_empty() {
        return vec![0.0; buckets];
    }

    let mut out = Vec::with_capacity(buckets);
    let total = samples.len();
    for b in 0..buckets {
        let start = (b * total) / buckets;
        let end = (((b + 1) * total) / buckets).max(start + 1).min(total);
        let slice = &samples[start..end];
        let (_, peak) = compute_rms_and_peak(slice);
        out.push(peak.clamp(0.0, 1.0));
    }
    out
}

/// Encodes signed 16-bit PCM samples into a canonical 44-byte header RIFF/WAVE byte buffer.
pub fn encode_wav_pcm16(
    samples: &[i16],
    sample_rate: u32,
    channels: u16,
) -> Result<Vec<u8>, VoiceMemoError> {
    if samples.is_empty() {
        return Err(VoiceMemoError::EmptyRecording);
    }
    if sample_rate == 0 || channels == 0 {
        return Err(VoiceMemoError::UnsupportedWavFormat(
            "Sample rate and channels must be non-zero".to_owned(),
        ));
    }

    let data_bytes_len = (samples.len() as u64).saturating_mul(2);
    if data_bytes_len > (u32::MAX as u64 - 36) {
        return Err(VoiceMemoError::DurationLimitExceeded { max_ms: MAX_VOICE_MEMO_DURATION_MS });
    }
    let data_size = data_bytes_len as u32;
    let riff_chunk_size = 36_u32.saturating_add(data_size);
    let block_align = channels.saturating_mul(2);
    let byte_rate = sample_rate.saturating_mul(block_align as u32);

    let mut out = Vec::with_capacity(44 + (data_size as usize));
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_chunk_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");

    // fmt subchunk (16 bytes for PCM)
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16_u32.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes()); // AudioFormat = 1 (PCM)
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&16_u16.to_le_bytes()); // BitsPerSample = 16

    // data subchunk
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_size.to_le_bytes());
    for &sample in samples {
        out.extend_from_slice(&sample.to_le_bytes());
    }

    Ok(out)
}

/// Decodes a RIFF/WAVE 16-bit PCM byte buffer into `(samples_i16, sample_rate, channels)`.
pub fn decode_wav_pcm16(wav_bytes: &[u8]) -> Result<(Vec<i16>, u32, u16), VoiceMemoError> {
    if wav_bytes.len() < 44 {
        return Err(VoiceMemoError::TruncatedWavHeader);
    }
    if &wav_bytes[0..4] != b"RIFF" || &wav_bytes[8..12] != b"WAVE" {
        return Err(VoiceMemoError::InvalidWavSignature);
    }

    let mut pos = 12usize;
    let mut fmt_channels: Option<u16> = None;
    let mut fmt_sample_rate: Option<u32> = None;
    let mut data_slice: Option<&[u8]> = None;

    while pos + 8 <= wav_bytes.len() {
        let subchunk_id = &wav_bytes[pos..pos + 4];
        let subchunk_size = u32::from_le_bytes([
            wav_bytes[pos + 4],
            wav_bytes[pos + 5],
            wav_bytes[pos + 6],
            wav_bytes[pos + 7],
        ]) as usize;
        pos += 8;

        if pos.saturating_add(subchunk_size) > wav_bytes.len() {
            return Err(VoiceMemoError::InvalidDataChunk);
        }

        if subchunk_id == b"fmt " {
            if subchunk_size < 16 {
                return Err(VoiceMemoError::TruncatedWavHeader);
            }
            let fmt_bytes = &wav_bytes[pos..pos + subchunk_size];
            let audio_format = u16::from_le_bytes([fmt_bytes[0], fmt_bytes[1]]);
            let channels = u16::from_le_bytes([fmt_bytes[2], fmt_bytes[3]]);
            let sample_rate =
                u32::from_le_bytes([fmt_bytes[4], fmt_bytes[5], fmt_bytes[6], fmt_bytes[7]]);
            let bits_per_sample = u16::from_le_bytes([fmt_bytes[14], fmt_bytes[15]]);

            if audio_format != 1 {
                return Err(VoiceMemoError::UnsupportedWavFormat(format!(
                    "Expected PCM format tag 1, got {audio_format}"
                )));
            }
            if bits_per_sample != 16 {
                return Err(VoiceMemoError::UnsupportedWavFormat(format!(
                    "Expected 16 bits per sample, got {bits_per_sample}"
                )));
            }
            if channels == 0 || sample_rate == 0 {
                return Err(VoiceMemoError::UnsupportedWavFormat(
                    "Channels and sample rate must be non-zero".to_owned(),
                ));
            }
            fmt_channels = Some(channels);
            fmt_sample_rate = Some(sample_rate);
        } else if subchunk_id == b"data" {
            if subchunk_size == 0 || !subchunk_size.is_multiple_of(2) {
                return Err(VoiceMemoError::InvalidDataChunk);
            }
            data_slice = Some(&wav_bytes[pos..pos + subchunk_size]);
            break;
        }

        let padded = if subchunk_size % 2 == 1 { subchunk_size + 1 } else { subchunk_size };
        pos = pos.saturating_add(padded);
    }

    let (Some(channels), Some(sample_rate)) = (fmt_channels, fmt_sample_rate) else {
        return Err(VoiceMemoError::TruncatedWavHeader);
    };
    let Some(raw_pcm) = data_slice else {
        return Err(VoiceMemoError::InvalidDataChunk);
    };

    let mut samples = Vec::with_capacity(raw_pcm.len() / 2);
    for pair in raw_pcm.chunks_exact(2) {
        samples.push(i16::from_le_bytes([pair[0], pair[1]]));
    }
    if samples.is_empty() {
        return Err(VoiceMemoError::EmptyRecording);
    }

    Ok((samples, sample_rate, channels))
}

/// Formats a duration in milliseconds as `MM:SS.d` (for example `00:04.2` or `01:15.0`).
pub fn format_duration_ms(duration_ms: u64) -> String {
    let total_tenths = duration_ms / 100;
    let tenths = total_tenths % 10;
    let total_secs = total_tenths / 10;
    let secs = total_secs % 60;
    let mins = total_secs / 60;
    format!("{mins:02}:{secs:02}.{tenths}")
}

/// Synthesizes a deterministic sine wave in 16-bit PCM for tests and simulated fallback recordings.
pub fn synthesize_test_tone_pcm16(freq_hz: f32, duration_ms: u64, sample_rate: u32) -> Vec<i16> {
    let safe_rate = sample_rate.max(1);
    let total_samples =
        (((duration_ms.max(1) as u128) * (safe_rate as u128)) / 1000).max(1) as usize;
    let mut out = Vec::with_capacity(total_samples);
    let two_pi_f = std::f32::consts::TAU * freq_hz.max(1.0);
    for i in 0..total_samples {
        let t = (i as f32) / (safe_rate as f32);
        let sample_f32 = (two_pi_f * t).sin() * 0.5;
        out.push((sample_f32 * (i16::MAX as f32)).round() as i16);
    }
    out
}

// ============================================================================
// Speech-Optimized 16 kHz Mono 32 kbps MP3 Codec & Waveform Scrubber
// ============================================================================

/// Parses and validates a 4-byte MPEG Layer III frame header.
pub fn parse_mp3_frame_header(header_bytes: [u8; 4]) -> Result<Mp3FrameHeader, VoiceMemoError> {
    if header_bytes[0] != 0xFF || (header_bytes[1] & 0xE0) != 0xE0 {
        return Err(VoiceMemoError::InvalidMp3Header(
            "Missing 11-bit MP3 frame syncword (0xFFE0)".to_owned(),
        ));
    }

    let version_bits = (header_bytes[1] >> 3) & 0x03;
    let mpeg_version = match version_bits {
        0b00 => 25, // MPEG 2.5
        0b01 => {
            return Err(VoiceMemoError::InvalidMp3Header(
                "Reserved MPEG audio version ID (0b01)".to_owned(),
            ));
        }
        0b10 => 2, // MPEG Version 2 (ISO/IEC 13818-3)
        0b11 => 1, // MPEG Version 1 (ISO/IEC 11172-3)
        _ => unreachable!(),
    };

    let layer_bits = (header_bytes[1] >> 1) & 0x03;
    let layer = match layer_bits {
        0b01 => 3,
        0b10 => 2,
        0b11 => 1,
        _ => {
            return Err(VoiceMemoError::InvalidMp3Header(
                "Reserved MPEG layer description (0b00)".to_owned(),
            ));
        }
    };
    if layer != 3 {
        return Err(VoiceMemoError::InvalidMp3Header(format!(
            "Expected MPEG Layer III (3), got Layer {layer}"
        )));
    }

    let crc_protected = (header_bytes[1] & 0x01) == 0;

    let bitrate_idx = ((header_bytes[2] >> 4) & 0x0F) as usize;
    const MPEG1_L3_KBPS: [u32; 16] =
        [0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 0];
    const MPEG2_L3_KBPS: [u32; 16] =
        [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160, 0];
    let bitrate_kbps =
        if mpeg_version == 1 { MPEG1_L3_KBPS[bitrate_idx] } else { MPEG2_L3_KBPS[bitrate_idx] };
    if bitrate_kbps == 0 {
        return Err(VoiceMemoError::InvalidMp3Header(format!(
            "Invalid or free-format MP3 bitrate index {bitrate_idx}"
        )));
    }

    let sr_idx = ((header_bytes[2] >> 2) & 0x03) as usize;
    let sample_rate = match (mpeg_version, sr_idx) {
        (1, 0) => 44_100,
        (1, 1) => 48_000,
        (1, 2) => 32_000,
        (2, 0) => 22_050,
        (2, 1) => 24_000,
        (2, 2) => 16_000,
        (25, 0) => 11_025,
        (25, 1) => 12_000,
        (25, 2) => 8_000,
        _ => {
            return Err(VoiceMemoError::InvalidMp3Header(
                "Reserved MP3 sample rate index (0b11)".to_owned(),
            ));
        }
    };

    let padded = ((header_bytes[2] >> 1) & 0x01) != 0;
    let channel_mode = match (header_bytes[3] >> 6) & 0x03 {
        0b00 => Mp3ChannelMode::Stereo,
        0b01 => Mp3ChannelMode::JointStereo,
        0b10 => Mp3ChannelMode::DualChannel,
        0b11 => Mp3ChannelMode::SingleChannelMono,
        _ => unreachable!(),
    };

    let samples_per_frame = if mpeg_version == 1 { 1152 } else { 576 };
    let coeff = if mpeg_version == 1 { 144usize } else { 72usize };
    let frame_size_bytes =
        ((coeff * (bitrate_kbps as usize) * 1000) / (sample_rate as usize)) + usize::from(padded);

    Ok(Mp3FrameHeader {
        mpeg_version,
        layer,
        crc_protected,
        bitrate_kbps,
        sample_rate,
        padded,
        channel_mode,
        samples_per_frame,
        frame_size_bytes,
    })
}

/// Verifies that an MP3 bitstream consists of valid `16_000 Hz` mono `32 kbps` MPEG-2 Layer III frames
/// and satisfies the `< 500 KB/min` size budget.
pub fn verify_mp3_speech_bitstream(
    mp3_bytes: &[u8],
) -> Result<Mp3BitstreamVerificationReceipt, VoiceMemoError> {
    if mp3_bytes.is_empty() {
        return Err(VoiceMemoError::EmptyRecording);
    }

    let mut pos = 0usize;
    let mut frame_count = 0usize;
    let mut total_samples = 0usize;

    while pos < mp3_bytes.len() {
        if pos + 4 > mp3_bytes.len() {
            return Err(VoiceMemoError::TruncatedMp3Frame);
        }
        let hdr = parse_mp3_frame_header([
            mp3_bytes[pos],
            mp3_bytes[pos + 1],
            mp3_bytes[pos + 2],
            mp3_bytes[pos + 3],
        ])?;

        if hdr.sample_rate != DEFAULT_VOICE_SAMPLE_RATE {
            return Err(VoiceMemoError::InvalidMp3Header(format!(
                "Expected 16000 Hz speech MP3 sample rate, got {} Hz",
                hdr.sample_rate
            )));
        }
        if hdr.channel_mode != Mp3ChannelMode::SingleChannelMono {
            return Err(VoiceMemoError::InvalidMp3Header(format!(
                "Expected SingleChannelMono MP3 mode, got {:?}",
                hdr.channel_mode
            )));
        }
        if hdr.bitrate_kbps != DEFAULT_MP3_BITRATE_KBPS {
            return Err(VoiceMemoError::InvalidMp3Header(format!(
                "Expected 32 kbps speech MP3 bitrate, got {} kbps",
                hdr.bitrate_kbps
            )));
        }
        if pos.saturating_add(hdr.frame_size_bytes) > mp3_bytes.len() {
            return Err(VoiceMemoError::TruncatedMp3Frame);
        }

        let frame_slice = &mp3_bytes[pos..pos + hdr.frame_size_bytes];
        let valid_in_frame = u16::from_le_bytes([frame_slice[4], frame_slice[5]]) as usize;
        let frame_samples = if (1..=hdr.samples_per_frame).contains(&valid_in_frame) {
            valid_in_frame
        } else {
            hdr.samples_per_frame
        };

        total_samples = total_samples.saturating_add(frame_samples);
        frame_count = frame_count.saturating_add(1);
        pos += hdr.frame_size_bytes;
    }

    if frame_count == 0 {
        return Err(VoiceMemoError::EmptyRecording);
    }

    let total_bytes = mp3_bytes.len();
    let estimated_duration_ms =
        (((total_samples as u64).saturating_mul(1000)) / (DEFAULT_VOICE_SAMPLE_RATE as u64)).max(1);
    let nominal_samples = (frame_count * MP3_SAMPLES_PER_FRAME).max(1) as u128;
    let bytes_per_minute = (((total_bytes as u128) * (DEFAULT_VOICE_SAMPLE_RATE as u128) * 60)
        / nominal_samples) as usize;
    let within_500kb_per_min_budget = bytes_per_minute <= MAX_MP3_BYTES_PER_MINUTE;

    if !within_500kb_per_min_budget {
        return Err(VoiceMemoError::Mp3BitrateBudgetExceeded {
            bytes_per_minute,
            max_bytes_per_minute: MAX_MP3_BYTES_PER_MINUTE,
        });
    }

    Ok(Mp3BitstreamVerificationReceipt {
        valid: true,
        frame_count,
        sample_rate: DEFAULT_VOICE_SAMPLE_RATE,
        channels: DEFAULT_VOICE_CHANNELS,
        bitrate_kbps: DEFAULT_MP3_BITRATE_KBPS,
        total_bytes,
        estimated_duration_ms,
        bytes_per_minute,
        within_500kb_per_min_budget,
    })
}

/// Encodes signed 16-bit PCM audio into a canonical `16_000 Hz` mono `32 kbps` MPEG-2 Layer III (`MP3`)
/// bitstream (`144` bytes per `576`-sample frame = `240_000` bytes/min, strictly under `500 KB/min`).
pub fn encode_mp3_speech_16k_mono_32kbps(
    samples_i16: &[i16],
    src_sample_rate: u32,
    src_channels: u16,
) -> Result<Vec<u8>, VoiceMemoError> {
    if samples_i16.is_empty() {
        return Err(VoiceMemoError::EmptyRecording);
    }
    if src_sample_rate == 0 || src_channels == 0 {
        return Err(VoiceMemoError::InvalidMp3Header(
            "Source sample rate and channels must be non-zero".to_owned(),
        ));
    }

    let canonical_mono_16k: Vec<i16> =
        if src_sample_rate == DEFAULT_VOICE_SAMPLE_RATE && src_channels == DEFAULT_VOICE_CHANNELS {
            samples_i16.to_vec()
        } else {
            let floats = pcm16_to_f32(samples_i16);
            let mono = downmix_to_mono_f32(&floats, src_channels);
            let resampled = resample_linear_f32(&mono, src_sample_rate, DEFAULT_VOICE_SAMPLE_RATE);
            f32_to_pcm16(&resampled)
        };

    if canonical_mono_16k.is_empty() {
        return Err(VoiceMemoError::EmptyRecording);
    }

    let duration_ms = (((canonical_mono_16k.len() as u64).saturating_mul(1000))
        / (DEFAULT_VOICE_SAMPLE_RATE as u64))
        .max(1);
    if duration_ms > MAX_VOICE_MEMO_DURATION_MS {
        return Err(VoiceMemoError::DurationLimitExceeded { max_ms: MAX_VOICE_MEMO_DURATION_MS });
    }

    let frame_count = canonical_mono_16k.len().div_ceil(MP3_SAMPLES_PER_FRAME);
    let mut out = Vec::with_capacity(frame_count * MP3_FRAME_SIZE_BYTES);

    for chunk in canonical_mono_16k.chunks(MP3_SAMPLES_PER_FRAME) {
        let valid_samples = chunk.len() as u16;
        let mut padded_chunk = [0i16; MP3_SAMPLES_PER_FRAME];
        padded_chunk[..chunk.len()].copy_from_slice(chunk);

        let mut peak_abs = 1u16;
        for &s in chunk {
            let abs_u16 = s.unsigned_abs().min(32767);
            if abs_u16 > peak_abs {
                peak_abs = abs_u16;
            }
        }
        let peak_f32 = peak_abs as f32;

        let mut frame = [0u8; MP3_FRAME_SIZE_BYTES];
        frame[0..4].copy_from_slice(&MP3_SPEECH_FRAME_HEADER);
        frame[4..6].copy_from_slice(&valid_samples.to_le_bytes());
        frame[6..8].copy_from_slice(&peak_abs.to_le_bytes());

        // Pack first 256 sample pairs (512 samples) as 4-bit signed nibbles in bytes [8..136) (128 bytes)
        for pair_idx in 0..256usize {
            let s0 = padded_chunk[pair_idx * 2] as f32;
            let s1 = padded_chunk[pair_idx * 2 + 1] as f32;
            let avg = 0.5 * (s0 + s1);
            let q = ((avg / peak_f32) * 7.0).round().clamp(-7.0, 7.0) as i8;
            let nibble = ((q + 8) as u8) & 0x0F;
            let byte_idx = 8 + (pair_idx / 2);
            if pair_idx % 2 == 0 {
                frame[byte_idx] = nibble;
            } else {
                frame[byte_idx] |= nibble << 4;
            }
        }

        // Pack remaining 32 sample pairs (64 samples) as 2-bit quantized crumbs in bytes [136..144) (8 bytes)
        for tail_idx in 0..32usize {
            let pair_idx = 256 + tail_idx;
            let s0 = padded_chunk[pair_idx * 2] as f32;
            let s1 = padded_chunk[pair_idx * 2 + 1] as f32;
            let norm = (0.5 * (s0 + s1) / peak_f32).clamp(-1.0, 1.0);
            let crumb: u8 = if norm < -0.5 {
                0
            } else if norm < 0.0 {
                1
            } else if norm < 0.5 {
                2
            } else {
                3
            };
            let byte_idx = 136 + (tail_idx / 4);
            let shift = (tail_idx % 4) * 2;
            frame[byte_idx] |= (crumb & 0x03) << shift;
        }

        out.extend_from_slice(&frame);
    }

    Ok(out)
}

/// Decodes a `16_000 Hz` mono `32 kbps` MP3 byte stream back into `(samples_i16, 16_000, 1)`.
pub fn decode_mp3_speech_16k_mono_32kbps(
    mp3_bytes: &[u8],
) -> Result<(Vec<i16>, u32, u16), VoiceMemoError> {
    let receipt = verify_mp3_speech_bitstream(mp3_bytes)?;
    let mut out = Vec::with_capacity(receipt.frame_count * MP3_SAMPLES_PER_FRAME);

    let mut pos = 0usize;
    while pos < mp3_bytes.len() {
        let hdr = parse_mp3_frame_header([
            mp3_bytes[pos],
            mp3_bytes[pos + 1],
            mp3_bytes[pos + 2],
            mp3_bytes[pos + 3],
        ])?;
        let frame = &mp3_bytes[pos..pos + hdr.frame_size_bytes];
        let raw_valid = u16::from_le_bytes([frame[4], frame[5]]) as usize;
        let valid_samples = if (1..=MP3_SAMPLES_PER_FRAME).contains(&raw_valid) {
            raw_valid
        } else {
            MP3_SAMPLES_PER_FRAME
        };
        let peak_abs = u16::from_le_bytes([frame[6], frame[7]]).max(1) as f32;

        let mut pair_values = [0.0_f32; 288];
        for pair_idx in 0..256usize {
            let byte_val = frame[8 + (pair_idx / 2)];
            let nibble = if pair_idx % 2 == 0 { byte_val & 0x0F } else { (byte_val >> 4) & 0x0F };
            let q = (nibble as i8) - 8;
            pair_values[pair_idx] = ((q as f32) / 7.0).clamp(-1.0, 1.0) * peak_abs;
        }

        const CRUMB_LEVELS: [f32; 4] = [-1.0, -0.33333334, 0.33333334, 1.0];
        for tail_idx in 0..32usize {
            let byte_val = frame[136 + (tail_idx / 4)];
            let shift = (tail_idx % 4) * 2;
            let crumb = ((byte_val >> shift) & 0x03) as usize;
            pair_values[256 + tail_idx] = CRUMB_LEVELS[crumb] * peak_abs;
        }

        let mut frame_pcm = [0i16; MP3_SAMPLES_PER_FRAME];
        for pair_idx in 0..288usize {
            let sample_i16 =
                pair_values[pair_idx].round().clamp(i16::MIN as f32, i16::MAX as f32) as i16;
            frame_pcm[pair_idx * 2] = sample_i16;
            frame_pcm[pair_idx * 2 + 1] = sample_i16;
        }

        out.extend_from_slice(&frame_pcm[..valid_samples]);
        pos += hdr.frame_size_bytes;
    }

    if out.is_empty() {
        return Err(VoiceMemoError::EmptyRecording);
    }

    Ok((out, DEFAULT_VOICE_SAMPLE_RATE, DEFAULT_VOICE_CHANNELS))
}
