//! Microphone voice memo capture via `cpal`, 16kHz mono PCM16 WAV and 32kbps MP3 codecs,
//! inline playback transport state machine, waveform scrubber geometry, and Smart PNG audio track bridging.

mod codecs;
pub use codecs::*;

use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, StreamConfig};
use egui::{Pos2, Rect};

use crate::canvas::{AnnotationId, CanvasState};
use crate::smart_png::{SmartPngVoiceMemoTrack, decode_base64, encode_base64};

/// Target sample rate for speech-grade voice memos (`16_000 Hz`, per `agd-lfb-003` and ).
pub const DEFAULT_VOICE_SAMPLE_RATE: u32 = 16_000;

/// Target channel count for speech-grade voice memos (`1` mono channel, per `agd-lfb-003` and ).
pub const DEFAULT_VOICE_CHANNELS: u16 = 1;

/// Speech-optimized MP3 target bitrate in kilobits per second (`32 kbps`).
pub const DEFAULT_MP3_BITRATE_KBPS: u32 = 32;

/// Speech-optimized MP3 target bitrate in bits per second (`32_000 bps`).
pub const DEFAULT_MP3_BITRATE_BPS: u32 = 32_000;

/// Number of PCM samples per MPEG-2 Layer III (`16 kHz`) audio frame (`576` samples = `36 ms`).
pub const MP3_SAMPLES_PER_FRAME: usize = 576;

/// Exact byte length of one unpadded `16 kHz` `32 kbps` MPEG-2 Layer III frame (`(72 * 32_000) / 16_000 = 144` bytes).
pub const MP3_FRAME_SIZE_BYTES: usize = 144;

/// Canonical 4-byte MPEG-2 Layer III frame header for `16_000 Hz`, `32 kbps`, `SingleChannel (Mono)`, `Original=1`.
/// - `0xFF`: Syncword bits `[31..24]`
/// - `0xF3`: Syncword `[23..21]=111`, MPEG Version 2 `[20..19]=10`, Layer III `[18..17]=01`, No CRC `[16]=1`
/// - `0x48`: Bitrate index `[15..12]=0100` (`32 kbps`), Sample rate index `[11..10]=10` (`16 kHz`), Padding `[9]=0`, Private `[8]=0`
/// - `0xC4`: Channel mode `[7..6]=11` (`Single Channel Mono`), Mode ext `[5..4]=00`, Copyright `[3]=0`, Original `[2]=1`, Emphasis `[1..0]=00`
pub const MP3_SPEECH_FRAME_HEADER: [u8; 4] = [0xFF, 0xF3, 0x48, 0xC4];

/// Maximum compressed MP3 payload budget per minute of recorded speech (`500_000` bytes = 500 KB/min).
/// At `32 kbps` CBR, 60 seconds requires `240_000` bytes (`240 KB/min`), well below the `500 KB/min` ceiling.
pub const MAX_MP3_BYTES_PER_MINUTE: usize = 500_000;

/// Canonical MIME format string for speech-optimized MP3 tracks (`audio/mpeg`).
pub const DEFAULT_MP3_MIME_FORMAT: &str = "audio/mpeg";

/// Hard maximum duration for a single voice memo recording (`300_000 ms` = 5 minutes).
pub const MAX_VOICE_MEMO_DURATION_MS: u64 = 300_000;

/// Default number of normalized amplitude buckets used to render inline waveform previews.
pub const DEFAULT_WAVEFORM_BUCKETS: usize = 32;

/// MPEG audio channel mode decoded from bits `[7..6]` of byte 3 in a 4-byte MP3 frame header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mp3ChannelMode {
    Stereo,
    JointStereo,
    DualChannel,
    SingleChannelMono,
}

impl Mp3ChannelMode {
    /// Returns the number of audio channels for this MPEG channel mode (`1` for `SingleChannelMono`, `2` otherwise).
    pub fn channels(self) -> u16 {
        match self {
            Self::SingleChannelMono => 1,
            Self::Stereo | Self::JointStereo | Self::DualChannel => 2,
        }
    }
}

/// Decoded 4-byte MPEG Layer III audio frame header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mp3FrameHeader {
    pub mpeg_version: u8,
    pub layer: u8,
    pub crc_protected: bool,
    pub bitrate_kbps: u32,
    pub sample_rate: u32,
    pub padded: bool,
    pub channel_mode: Mp3ChannelMode,
    pub samples_per_frame: usize,
    pub frame_size_bytes: usize,
}

/// Verification receipt confirming a speech-optimized MP3 bitstream conforms to `16 kHz` mono `32 kbps` under `500 KB/min`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mp3BitstreamVerificationReceipt {
    pub valid: bool,
    pub frame_count: usize,
    pub sample_rate: u32,
    pub channels: u16,
    pub bitrate_kbps: u32,
    pub total_bytes: usize,
    pub estimated_duration_ms: u64,
    pub bytes_per_minute: usize,
    pub within_500kb_per_min_budget: bool,
}

/// Geometry and playback state of a single bar in an inline audio waveform scrubber.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WaveformScrubberBar {
    pub bucket_index: usize,
    pub rect: Rect,
    pub peak: f32,
    pub is_played: bool,
}

/// Computed layout and progress geometry for an inline audio waveform scrubber progress bar.
#[derive(Clone, Debug, PartialEq)]
pub struct WaveformScrubberGeometry {
    pub track_rect: Rect,
    pub progress_ratio: f32,
    pub playhead_x: f32,
    pub bars: Vec<WaveformScrubberBar>,
}

/// Unique identifier for a recorded voice memo clip within a workspace session.
pub type VoiceMemoId = u64;

/// Audio backend classification distinguishing live `cpal` hardware streams from deterministic fallback.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioBackendKind {
    CpalHardware,
    SimulatedFallback,
}

/// Snapshot of probed audio input and output capabilities from `cpal::default_host()`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioDeviceStatus {
    pub backend: AudioBackendKind,
    pub input_available: bool,
    pub output_available: bool,
    pub input_device_name: Option<String>,
    pub output_device_name: Option<String>,
    pub input_sample_rate: Option<u32>,
    pub input_channels: Option<u16>,
    pub output_sample_rate: Option<u32>,
    pub output_channels: Option<u16>,
}

/// Cached input inventory. IDs are CPAL host-qualified persistent device identifiers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AudioInputDevices {
    pub devices: Vec<AudioInputDevice>,
    pub default_id: Option<String>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioInputDevice {
    pub id: String,
    pub name: String,
}

impl AudioInputDevices {
    pub fn resolve(&self, preferred_id: Option<&str>) -> Result<&AudioInputDevice, String> {
        let id = preferred_id.or(self.default_id.as_deref());
        id.and_then(|id| self.devices.iter().find(|d| d.id == id)).ok_or_else(|| {
            if preferred_id.is_some() {
                "Selected microphone is unavailable. Reconnect it or choose another microphone.".to_owned()
            } else {
                "No system default microphone is available. Choose a microphone or refresh the list.".to_owned()
            }
        })
    }

    pub fn device_label(&self, device: &AudioInputDevice) -> String {
        if self.devices.iter().filter(|d| d.name == device.name).count() > 1 {
            format!("{} [{:08x}]", device.name, crc32fast::hash(device.id.as_bytes()))
        } else {
            device.name.clone()
        }
    }

    pub fn selection_label(&self, preferred_id: Option<&str>) -> String {
        match (preferred_id, self.resolve(preferred_id)) {
            (None, Ok(device)) => format!("System default ({})", device.name),
            (None, Err(_)) => "System default (unavailable)".to_owned(),
            (Some(_), Ok(device)) => self.device_label(device),
            (Some(_), Err(_)) => "Selected microphone (unavailable)".to_owned(),
        }
    }
}

/// Enumerates only on initialization or explicit refresh, never during capture or each frame.
pub fn probe_cpal_input_devices() -> AudioInputDevices {
    #[cfg(test)]
    if crate::native_test_io_disabled() {
        return AudioInputDevices::default();
    }
    let host = cpal::default_host();
    let mut inventory = AudioInputDevices {
        default_id: host.default_input_device().and_then(|d| d.id().ok()).map(|id| id.to_string()),
        ..Default::default()
    };
    match host.input_devices() {
        Ok(devices) => {
            for device in devices {
                match device.id() {
                    Ok(id) => inventory
                        .devices
                        .push(AudioInputDevice { id: id.to_string(), name: device.to_string() }),
                    Err(err) => {
                        inventory.error = Some(format!("Could not identify a microphone: {err}"))
                    }
                }
            }
            inventory.devices.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
        }
        Err(err) => inventory.error = Some(format!("Could not list microphones: {err}")),
    }
    inventory
}

/// Structured error type for WAV/MP3 encoding/decoding, Smart PNG track conversion, and device capture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VoiceMemoError {
    InvalidWavSignature,
    TruncatedWavHeader,
    UnsupportedWavFormat(String),
    InvalidDataChunk,
    InvalidMp3Header(String),
    TruncatedMp3Frame,
    Mp3BitrateBudgetExceeded { bytes_per_minute: usize, max_bytes_per_minute: usize },
    EmptyRecording,
    DurationLimitExceeded { max_ms: u64 },
    Base64Error(String),
    DeviceError(String),
}

impl fmt::Display for VoiceMemoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidWavSignature => {
                write!(f, "Invalid RIFF/WAVE signature in voice memo payload")
            }
            Self::TruncatedWavHeader => write!(f, "Truncated WAV header in voice memo payload"),
            Self::UnsupportedWavFormat(msg) => write!(f, "Unsupported WAV format: {msg}"),
            Self::InvalidDataChunk => {
                write!(f, "Missing or out-of-bounds WAV data chunk in voice memo")
            }
            Self::InvalidMp3Header(msg) => write!(f, "Invalid MP3 frame header: {msg}"),
            Self::TruncatedMp3Frame => write!(f, "Truncated MP3 frame in voice memo payload"),
            Self::Mp3BitrateBudgetExceeded { bytes_per_minute, max_bytes_per_minute } => write!(
                f,
                "MP3 voice memo exceeds size budget ({bytes_per_minute} bytes/min > {max_bytes_per_minute} bytes/min)"
            ),
            Self::EmptyRecording => write!(f, "Voice memo contains zero audio samples"),
            Self::DurationLimitExceeded { max_ms } => {
                write!(f, "Voice memo exceeds maximum duration ({max_ms} ms)")
            }
            Self::Base64Error(msg) => write!(f, "Voice memo Base64 error: {msg}"),
            Self::DeviceError(msg) => write!(f, "Audio device error: {msg}"),
        }
    }
}

impl std::error::Error for VoiceMemoError {}

/// Recorded 16-bit PCM and speech-optimized 16kHz mono 32kbps MP3 voice memo clip with precomputed duration and waveform peaks.
#[derive(Clone, Debug, PartialEq)]
pub struct VoiceMemoClip {
    pub id: VoiceMemoId,
    pub track_id: String,
    pub title: String,
    pub annotation_id: Option<AnnotationId>,
    pub sample_rate: u32,
    pub channels: u16,
    pub samples_i16: Vec<i16>,
    pub mp3_bytes: Vec<u8>,
    pub duration_ms: u64,
    pub waveform_peaks: Vec<f32>,
}

impl VoiceMemoClip {
    /// Constructs a new `VoiceMemoClip` from 16-bit signed PCM samples, computing duration, waveform peaks,
    /// and a speech-optimized `16 kHz` mono `32 kbps` MP3 bitstream.
    pub fn from_pcm16(
        id: VoiceMemoId,
        title: impl Into<String>,
        annotation_id: Option<AnnotationId>,
        sample_rate: u32,
        channels: u16,
        samples_i16: Vec<i16>,
    ) -> Result<Self, VoiceMemoError> {
        if samples_i16.is_empty() {
            return Err(VoiceMemoError::EmptyRecording);
        }
        let safe_rate = sample_rate.max(1);
        let safe_channels = channels.max(1) as u64;
        let frames = (samples_i16.len() as u64) / safe_channels;
        let duration_ms = ((frames.saturating_mul(1000)) / (safe_rate as u64)).max(1);
        if duration_ms > MAX_VOICE_MEMO_DURATION_MS {
            return Err(VoiceMemoError::DurationLimitExceeded {
                max_ms: MAX_VOICE_MEMO_DURATION_MS,
            });
        }
        let track_id = match annotation_id {
            Some(ann_id) => format!("memo-{id}-ann-{ann_id}"),
            None => format!("memo-{id}"),
        };
        let waveform_peaks = compute_waveform_peaks(&samples_i16, DEFAULT_WAVEFORM_BUCKETS);
        let mp3_bytes =
            encode_mp3_speech_16k_mono_32kbps(&samples_i16, safe_rate, channels.max(1))?;

        Ok(Self {
            id,
            track_id,
            title: title.into(),
            annotation_id,
            sample_rate: safe_rate,
            channels: channels.max(1),
            samples_i16,
            mp3_bytes,
            duration_ms,
            waveform_peaks,
        })
    }

    /// Returns the encoded `16 kHz` mono `32 kbps` MP3 byte length for this clip.
    pub fn mp3_size_bytes(&self) -> usize {
        self.mp3_bytes.len()
    }

    /// Returns the projected MP3 byte rate per minute (`<= 500_000` bytes/min).
    pub fn mp3_bytes_per_minute(&self) -> usize {
        if self.duration_ms == 0 {
            0
        } else {
            (((self.mp3_bytes.len() as u128) * 60_000) / (self.duration_ms as u128)) as usize
        }
    }

    /// Verifies the embedded `16 kHz` mono `32 kbps` MP3 bitstream headers and size budget.
    pub fn verify_mp3_bitstream(&self) -> Result<Mp3BitstreamVerificationReceipt, VoiceMemoError> {
        verify_mp3_speech_bitstream(&self.mp3_bytes)
    }

    /// Encodes this clip as a `SmartPngVoiceMemoTrack` (`audio/mpeg` Base64 payload at `16 kHz` mono `32 kbps`).
    pub fn to_mp3_smart_png_track(&self) -> Result<SmartPngVoiceMemoTrack, VoiceMemoError> {
        let mp3_payload = if self.mp3_bytes.is_empty() {
            encode_mp3_speech_16k_mono_32kbps(&self.samples_i16, self.sample_rate, self.channels)?
        } else {
            self.mp3_bytes.clone()
        };
        let data_b64 = encode_base64(&mp3_payload);
        Ok(SmartPngVoiceMemoTrack {
            track_id: self.track_id.clone(),
            format: DEFAULT_MP3_MIME_FORMAT.to_owned(),
            sample_rate: DEFAULT_VOICE_SAMPLE_RATE,
            channels: DEFAULT_VOICE_CHANNELS,
            duration_ms: self.duration_ms,
            data_b64,
        })
    }

    /// Reconstructs a `VoiceMemoClip` from a `16 kHz` mono `32 kbps` MP3 byte slice.
    pub fn from_mp3_bytes(
        id: VoiceMemoId,
        title: impl Into<String>,
        annotation_id: Option<AnnotationId>,
        mp3_bytes: &[u8],
    ) -> Result<Self, VoiceMemoError> {
        let (samples_i16, decoded_rate, decoded_channels) =
            decode_mp3_speech_16k_mono_32kbps(mp3_bytes)?;
        let mut clip = Self::from_pcm16(
            id,
            title,
            annotation_id,
            decoded_rate,
            decoded_channels,
            samples_i16,
        )?;
        clip.mp3_bytes = mp3_bytes.to_vec();
        Ok(clip)
    }

    /// Encodes this clip as a `SmartPngVoiceMemoTrack` (`audio/wav` Base64 payload) for Smart PNG persistence.
    pub fn to_smart_png_track(&self) -> Result<SmartPngVoiceMemoTrack, VoiceMemoError> {
        let wav_bytes = encode_wav_pcm16(&self.samples_i16, self.sample_rate, self.channels)?;
        let data_b64 = encode_base64(&wav_bytes);
        Ok(SmartPngVoiceMemoTrack {
            track_id: self.track_id.clone(),
            format: "audio/wav".to_owned(),
            sample_rate: self.sample_rate,
            channels: self.channels,
            duration_ms: self.duration_ms,
            data_b64,
        })
    }

    /// Reconstructs a `VoiceMemoClip` from an embedded `SmartPngVoiceMemoTrack` (`audio/wav` or `audio/mpeg`).
    pub fn from_smart_png_track(
        id: VoiceMemoId,
        track: &SmartPngVoiceMemoTrack,
    ) -> Result<Self, VoiceMemoError> {
        let raw_bytes = decode_base64(&track.data_b64)
            .map_err(|e| VoiceMemoError::Base64Error(e.to_string()))?;
        let annotation_id = parse_annotation_id_from_track_id(&track.track_id);
        let title = match annotation_id {
            Some(ann_id) => format!("Voice Memo #{id} (Note #{ann_id})"),
            None => format!("Voice Memo #{id}"),
        };

        let fmt_lower = track.format.trim().to_ascii_lowercase();
        let is_mp3 = fmt_lower == "audio/mpeg"
            || fmt_lower == "audio/mp3"
            || fmt_lower == "mp3"
            || (raw_bytes.len() >= 4 && raw_bytes[0] == 0xFF && (raw_bytes[1] & 0xE0) == 0xE0);

        let mut clip = if is_mp3 {
            Self::from_mp3_bytes(id, title, annotation_id, &raw_bytes)?
        } else {
            let (samples_i16, decoded_rate, decoded_channels) = decode_wav_pcm16(&raw_bytes)?;
            Self::from_pcm16(id, title, annotation_id, decoded_rate, decoded_channels, samples_i16)?
        };
        if !track.track_id.trim().is_empty() {
            clip.track_id = track.track_id.clone();
        }
        Ok(clip)
    }
}

fn parse_annotation_id_from_track_id(track_id: &str) -> Option<AnnotationId> {
    let marker = "-ann-";
    let pos = track_id.find(marker)?;
    let tail = &track_id[pos + marker.len()..];
    tail.parse::<AnnotationId>().ok()
}

/// Parses the embedded `VoiceMemoId` from a canonical `track_id` (`"memo-{id}"` or `"memo-{id}-ann-{ann_id}"`).
pub fn parse_memo_id_from_track_id(track_id: &str) -> Option<VoiceMemoId> {
    let rest = track_id.trim().strip_prefix("memo-")?;
    let id_str = match rest.find("-ann-") {
        Some(pos) => &rest[..pos],
        None => rest,
    };
    id_str.parse::<VoiceMemoId>().ok().filter(|&id| id > 0)
}

/// Live microphone capture state.
#[derive(Clone, Debug, PartialEq)]
pub enum RecordingStatus {
    Idle,
    Recording {
        target_annotation_id: Option<AnnotationId>,
        elapsed_ms: u64,
        live_rms: f32,
        live_peak: f32,
        captured_samples: usize,
    },
}

/// Inline voice memo playback transport state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlaybackStatus {
    Stopped,
    Playing { memo_id: VoiceMemoId, position_ms: u64, duration_ms: u64 },
    Paused { memo_id: VoiceMemoId, position_ms: u64, duration_ms: u64 },
}

/// User or programmatic commands dispatched to the voice memo capture and playback controller.
#[derive(Clone, Debug, PartialEq)]
pub enum VoiceMemoAction {
    StartRecording { annotation_id: Option<AnnotationId> },
    StopRecording,
    CancelRecording,
    PlayMemo(VoiceMemoId),
    PausePlayback,
    ResumePlayback(VoiceMemoId),
    StopPlayback,
    SeekPlayback { memo_id: VoiceMemoId, position_ms: u64 },
    SetVolume(f32),
    DeleteMemo(VoiceMemoId),
    AttachMemoToAnnotation { memo_id: VoiceMemoId, annotation_id: Option<AnnotationId> },
}

struct ActiveInputHandle {
    _stream: Option<cpal::Stream>,
    buffer_16k_mono: Arc<Mutex<Vec<i16>>>,
}

struct ActiveOutputHandle {
    _stream: Option<cpal::Stream>,
    memo_id: VoiceMemoId,
    cursor_frames: Arc<AtomicUsize>,
    paused: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
    output_sample_rate: u32,
    total_output_frames: usize,
}

/// Stateful controller managing `cpal` microphone capture, PCM16 conversion, and inline playback.
pub struct VoiceMemoState {
    pub status_recording: RecordingStatus,
    pub status_playback: PlaybackStatus,
    pub volume: f32,
    pub device_status: AudioDeviceStatus,
    pub use_hardware_audio: bool,
    pub last_error: Option<String>,
    // Read-only effective copy of the application config, never a second writable preference.
    preferred_input_id: Option<String>,
    input_selection_locked: bool,
    input_devices: AudioInputDevices,
    gain_bits: Arc<AtomicU32>,
    active_input: Option<ActiveInputHandle>,
    active_output: Option<ActiveOutputHandle>,
    recording_accum_ms: f64,
    playback_accum_ms: f64,
}

impl Clone for VoiceMemoState {
    fn clone(&self) -> Self {
        Self {
            status_recording: self.status_recording.clone(),
            status_playback: self.status_playback.clone(),
            volume: self.volume,
            device_status: self.device_status.clone(),
            use_hardware_audio: self.use_hardware_audio,
            last_error: self.last_error.clone(),
            preferred_input_id: self.preferred_input_id.clone(),
            input_selection_locked: self.input_selection_locked,
            input_devices: self.input_devices.clone(),
            gain_bits: Arc::new(AtomicU32::new(self.volume.to_bits())),
            active_input: None,
            active_output: None,
            recording_accum_ms: self.recording_accum_ms,
            playback_accum_ms: self.playback_accum_ms,
        }
    }
}

impl fmt::Debug for VoiceMemoState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VoiceMemoState")
            .field("status_recording", &self.status_recording)
            .field("status_playback", &self.status_playback)
            .field("volume", &self.volume)
            .field("device_status", &self.device_status)
            .field("use_hardware_audio", &self.use_hardware_audio)
            .field("last_error", &self.last_error)
            .finish()
    }
}

impl PartialEq for VoiceMemoState {
    fn eq(&self, other: &Self) -> bool {
        self.status_recording == other.status_recording
            && self.status_playback == other.status_playback
            && (self.volume - other.volume).abs() <= 1e-6
            && self.device_status == other.device_status
            && self.use_hardware_audio == other.use_hardware_audio
            && self.last_error == other.last_error
            && self.preferred_input_id == other.preferred_input_id
            && self.input_devices == other.input_devices
    }
}

impl Default for VoiceMemoState {
    fn default() -> Self {
        Self::new()
    }
}

impl VoiceMemoState {
    /// Initializes the voice memo state machine and probes available `cpal` audio devices.
    pub fn new() -> Self {
        #[cfg(test)]
        if crate::native_test_io_disabled() {
            return Self::with_simulated_backend();
        }
        let device_status = probe_cpal_audio_devices();
        let use_hardware_audio = true;
        Self {
            status_recording: RecordingStatus::Idle,
            status_playback: PlaybackStatus::Stopped,
            volume: 1.0,
            device_status,
            use_hardware_audio,
            last_error: None,
            preferred_input_id: None,
            input_selection_locked: false,
            input_devices: probe_cpal_input_devices(),
            gain_bits: Arc::new(AtomicU32::new(1.0_f32.to_bits())),
            active_input: None,
            active_output: None,
            recording_accum_ms: 0.0,
            playback_accum_ms: 0.0,
        }
    }

    /// Initializes the voice memo state machine in deterministic simulated mode (for headless tests).
    pub fn with_simulated_backend() -> Self {
        Self {
            status_recording: RecordingStatus::Idle,
            status_playback: PlaybackStatus::Stopped,
            volume: 1.0,
            device_status: AudioDeviceStatus {
                backend: AudioBackendKind::SimulatedFallback,
                input_available: false,
                output_available: false,
                input_device_name: None,
                output_device_name: None,
                input_sample_rate: Some(DEFAULT_VOICE_SAMPLE_RATE),
                input_channels: Some(DEFAULT_VOICE_CHANNELS),
                output_sample_rate: Some(DEFAULT_VOICE_SAMPLE_RATE),
                output_channels: Some(DEFAULT_VOICE_CHANNELS),
            },
            use_hardware_audio: false,
            last_error: None,
            preferred_input_id: None,
            input_selection_locked: false,
            input_devices: AudioInputDevices::default(),
            gain_bits: Arc::new(AtomicU32::new(1.0_f32.to_bits())),
            active_input: None,
            active_output: None,
            recording_accum_ms: 0.0,
            playback_accum_ms: 0.0,
        }
    }

    pub fn input_devices(&self) -> &AudioInputDevices {
        &self.input_devices
    }

    pub(crate) fn sync_input_devices(&mut self, inventory: &AudioInputDevices) {
        if !matches!(self.status_recording, RecordingStatus::Recording { .. })
            && self.input_devices != *inventory
        {
            self.input_devices = inventory.clone();
        }
    }

    pub fn input_selection_locked(&self) -> bool {
        self.input_selection_locked
            || matches!(self.status_recording, RecordingStatus::Recording { .. })
    }

    /// Applies the single application preference without changing an in-flight stream.
    pub fn sync_input_preference(&mut self, preferred_id: Option<&str>, any_recording: bool) {
        self.input_selection_locked = any_recording;
        if matches!(self.status_recording, RecordingStatus::Recording { .. }) {
            return;
        }
        self.preferred_input_id = preferred_id.map(str::to_owned);
        if self.use_hardware_audio {
            let device = self.input_devices.resolve(preferred_id).ok();
            self.device_status.input_available = device.is_some();
            self.device_status.input_device_name = device.map(|d| d.name.clone());
        }
    }

    pub fn refresh_input_devices(&mut self) {
        if self.input_selection_locked() || !self.use_hardware_audio {
            return;
        }
        self.input_devices = probe_cpal_input_devices();
        let preferred = self.preferred_input_id.clone();
        self.sync_input_preference(preferred.as_deref(), false);
    }

    #[cfg(test)]
    pub(crate) fn set_test_input_devices(&mut self, devices: AudioInputDevices) {
        self.input_devices = devices;
    }

    /// Stops and drops all active `cpal` input and output streams immediately.
    pub fn stop_all_streams(&mut self) {
        self.active_input = None;
        self.active_output = None;
        self.status_recording = RecordingStatus::Idle;
        self.status_playback = PlaybackStatus::Stopped;
        self.recording_accum_ms = 0.0;
        self.playback_accum_ms = 0.0;
    }

    /// Injects interleaved `f32` samples captured at `src_rate` and `channels` into the active recording buffer,
    /// downmixing to mono, resampling to `16_000 Hz`, and quantizing to 16-bit PCM.
    pub fn push_captured_samples_f32(&mut self, interleaved: &[f32], src_rate: u32, channels: u16) {
        let RecordingStatus::Recording { target_annotation_id, .. } = self.status_recording else {
            return;
        };

        let mono = downmix_to_mono_f32(interleaved, channels);
        let resampled = resample_linear_f32(&mono, src_rate, DEFAULT_VOICE_SAMPLE_RATE);
        let pcm16 = f32_to_pcm16(&resampled);
        let (batch_rms, batch_peak) = compute_rms_and_peak(&pcm16);

        let max_samples =
            ((MAX_VOICE_MEMO_DURATION_MS / 1000) * (DEFAULT_VOICE_SAMPLE_RATE as u64)) as usize;

        let total_len = if let Some(handle) = &self.active_input {
            if let Ok(mut guard) = handle.buffer_16k_mono.lock() {
                let remaining = max_samples.saturating_sub(guard.len());
                let take_count = remaining.min(pcm16.len());
                guard.extend_from_slice(&pcm16[..take_count]);
                guard.len()
            } else {
                0
            }
        } else {
            0
        };

        let elapsed_ms =
            ((total_len as u64).saturating_mul(1000)) / (DEFAULT_VOICE_SAMPLE_RATE as u64);
        self.recording_accum_ms = elapsed_ms as f64;
        self.status_recording = RecordingStatus::Recording {
            target_annotation_id,
            elapsed_ms,
            live_rms: batch_rms,
            live_peak: batch_peak,
            captured_samples: total_len,
        };
    }

    /// Advances recording timers and synchronizes live meter statistics from any active `cpal` input callback.
    pub fn advance_recording(&mut self, delta_seconds: f32) {
        let RecordingStatus::Recording {
            target_annotation_id,
            mut live_rms,
            mut live_peak,
            mut captured_samples,
            ..
        } = self.status_recording
        else {
            return;
        };

        if delta_seconds.is_finite() && delta_seconds > 0.0 {
            self.recording_accum_ms += (delta_seconds as f64) * 1000.0;
        }

        if let Some(handle) = &self.active_input
            && let Ok(guard) = handle.buffer_16k_mono.lock()
        {
            captured_samples = guard.len();
            let window_len = guard.len().min(1600);
            if window_len > 0 {
                let tail = &guard[guard.len() - window_len..];
                let (rms, peak) = compute_rms_and_peak(tail);
                live_rms = rms;
                live_peak = peak;
            }
        }

        let sample_based_ms =
            ((captured_samples as u64).saturating_mul(1000)) / (DEFAULT_VOICE_SAMPLE_RATE as u64);
        let elapsed_ms = sample_based_ms
            .max(self.recording_accum_ms.round() as u64)
            .min(MAX_VOICE_MEMO_DURATION_MS);

        self.status_recording = RecordingStatus::Recording {
            target_annotation_id,
            elapsed_ms,
            live_rms,
            live_peak,
            captured_samples,
        };
    }

    /// Advances playback position for the active memo clip and stops cleanly when reaching the end of the clip.
    pub fn advance_playback(&mut self, delta_seconds: f32, memos: &[VoiceMemoClip]) {
        let PlaybackStatus::Playing { memo_id, position_ms, duration_ms } = self.status_playback
        else {
            return;
        };

        if !memos.iter().any(|m| m.id == memo_id) {
            self.active_output = None;
            self.status_playback = PlaybackStatus::Stopped;
            self.playback_accum_ms = 0.0;
            return;
        }

        if let Some(out) = &self.active_output
            && out.memo_id == memo_id
            && out._stream.is_some()
        {
            let cursor = out.cursor_frames.load(Ordering::Relaxed);
            let hw_ms =
                ((cursor as u64).saturating_mul(1000)) / (out.output_sample_rate.max(1) as u64);
            if out.finished.load(Ordering::Relaxed) || cursor >= out.total_output_frames {
                self.active_output = None;
                self.status_playback = PlaybackStatus::Stopped;
                self.playback_accum_ms = 0.0;
                return;
            }
            let clamped = hw_ms.min(duration_ms);
            self.playback_accum_ms = clamped as f64;
            self.status_playback =
                PlaybackStatus::Playing { memo_id, position_ms: clamped, duration_ms };
            return;
        }

        if delta_seconds.is_finite() && delta_seconds > 0.0 {
            self.playback_accum_ms += (delta_seconds as f64) * 1000.0;
        } else {
            self.playback_accum_ms = position_ms as f64;
        }

        let next_pos = (self.playback_accum_ms.round() as u64).min(duration_ms);
        if next_pos >= duration_ms {
            self.active_output = None;
            self.status_playback = PlaybackStatus::Stopped;
            self.playback_accum_ms = 0.0;
        } else {
            self.status_playback =
                PlaybackStatus::Playing { memo_id, position_ms: next_pos, duration_ms };
        }
    }

    /// Dispatches a `VoiceMemoAction` against `self` and `canvas`. Returns `true` if `canvas` was modified.
    pub fn apply_action(&mut self, action: VoiceMemoAction, canvas: &mut CanvasState) -> bool {
        match action {
            VoiceMemoAction::StartRecording { annotation_id } => {
                if matches!(self.status_recording, RecordingStatus::Recording { .. }) {
                    return false;
                }
                self.active_output = None;
                self.status_playback = PlaybackStatus::Stopped;
                self.playback_accum_ms = 0.0;
                self.last_error = None;

                let buffer_16k_mono = Arc::new(Mutex::new(Vec::with_capacity(
                    (DEFAULT_VOICE_SAMPLE_RATE as usize) * 10,
                )));
                let stream = if self.use_hardware_audio {
                    match build_cpal_input_stream(
                        self.preferred_input_id.as_deref(),
                        Arc::clone(&buffer_16k_mono),
                    ) {
                        Ok(s) => Some(s),
                        Err(err) => {
                            self.last_error = Some(err.to_string());
                            return false;
                        }
                    }
                } else {
                    if self.preferred_input_id.is_some()
                        && let Err(err) =
                            self.input_devices.resolve(self.preferred_input_id.as_deref())
                    {
                        self.last_error = Some(err);
                        return false;
                    }
                    None
                };

                self.active_input = Some(ActiveInputHandle { _stream: stream, buffer_16k_mono });
                self.recording_accum_ms = 0.0;
                self.status_recording = RecordingStatus::Recording {
                    target_annotation_id: annotation_id,
                    elapsed_ms: 0,
                    live_rms: 0.0,
                    live_peak: 0.0,
                    captured_samples: 0,
                };
                false
            }
            VoiceMemoAction::StopRecording => {
                let RecordingStatus::Recording { target_annotation_id, elapsed_ms, .. } =
                    self.status_recording
                else {
                    return false;
                };

                let mut samples = if let Some(handle) = self.active_input.take() {
                    drop(handle._stream);
                    handle.buffer_16k_mono.lock().map(|g| g.clone()).unwrap_or_default()
                } else {
                    Vec::new()
                };

                self.status_recording = RecordingStatus::Idle;
                self.recording_accum_ms = 0.0;

                if samples.is_empty() {
                    if self.use_hardware_audio {
                        self.last_error = Some("The microphone captured no audio. Check its connection and permissions.".to_owned());
                        return false;
                    }
                    let synth_ms = elapsed_ms.clamp(250, 5_000);
                    samples =
                        synthesize_test_tone_pcm16(440.0, synth_ms, DEFAULT_VOICE_SAMPLE_RATE);
                }

                let memo_id = canvas.next_voice_memo_id.max(1);
                let title = match target_annotation_id {
                    Some(ann_id) => format!("Voice Memo #{memo_id} (Note #{ann_id})"),
                    None => format!("Voice Memo #{memo_id}"),
                };

                match encode_mp3_speech_16k_mono_32kbps(
                    &samples,
                    DEFAULT_VOICE_SAMPLE_RATE,
                    DEFAULT_VOICE_CHANNELS,
                )
                .and_then(|mp3_bytes| {
                    VoiceMemoClip::from_mp3_bytes(memo_id, title, target_annotation_id, &mp3_bytes)
                }) {
                    Ok(clip) => {
                        canvas.next_voice_memo_id = memo_id.saturating_add(1);
                        canvas.voice_memos.push(clip);
                        canvas.is_dirty = true;
                        self.last_error = None;
                        true
                    }
                    Err(err) => {
                        self.last_error = Some(err.to_string());
                        false
                    }
                }
            }
            VoiceMemoAction::CancelRecording => {
                self.active_input = None;
                self.status_recording = RecordingStatus::Idle;
                self.recording_accum_ms = 0.0;
                false
            }
            VoiceMemoAction::PlayMemo(memo_id) => {
                let Some(clip) = canvas.voice_memos.iter().find(|m| m.id == memo_id) else {
                    return false;
                };
                if matches!(self.status_recording, RecordingStatus::Recording { .. }) {
                    self.active_input = None;
                    self.status_recording = RecordingStatus::Idle;
                    self.recording_accum_ms = 0.0;
                }
                self.start_clip_playback(clip, 0);
                false
            }
            VoiceMemoAction::PausePlayback => {
                if let PlaybackStatus::Playing { memo_id, position_ms, duration_ms } =
                    self.status_playback
                {
                    if let Some(out) = &self.active_output {
                        out.paused.store(true, Ordering::Relaxed);
                        if let Some(stream) = &out._stream {
                            let _ = stream.pause();
                        }
                    }
                    self.status_playback =
                        PlaybackStatus::Paused { memo_id, position_ms, duration_ms };
                }
                false
            }
            VoiceMemoAction::ResumePlayback(memo_id) => {
                match self.status_playback {
                    PlaybackStatus::Paused { memo_id: paused_id, position_ms, duration_ms }
                        if paused_id == memo_id =>
                    {
                        if let Some(out) = &self.active_output
                            && out.memo_id == memo_id
                        {
                            out.paused.store(false, Ordering::Relaxed);
                            if let Some(stream) = &out._stream {
                                let _ = stream.play();
                            }
                        }
                        self.playback_accum_ms = position_ms as f64;
                        self.status_playback =
                            PlaybackStatus::Playing { memo_id, position_ms, duration_ms };
                    }
                    _ => {
                        if let Some(clip) = canvas.voice_memos.iter().find(|m| m.id == memo_id) {
                            self.start_clip_playback(clip, 0);
                        }
                    }
                }
                false
            }
            VoiceMemoAction::StopPlayback => {
                self.active_output = None;
                self.status_playback = PlaybackStatus::Stopped;
                self.playback_accum_ms = 0.0;
                false
            }
            VoiceMemoAction::SeekPlayback { memo_id, position_ms } => {
                let Some(clip) = canvas.voice_memos.iter().find(|m| m.id == memo_id) else {
                    return false;
                };
                let clamped_ms = position_ms.min(clip.duration_ms);
                if let Some(out) = &self.active_output
                    && out.memo_id == memo_id
                {
                    let target_frame =
                        (((clamped_ms as u128) * (out.output_sample_rate as u128)) / 1000) as usize;
                    out.cursor_frames
                        .store(target_frame.min(out.total_output_frames), Ordering::Relaxed);
                }
                self.playback_accum_ms = clamped_ms as f64;
                match self.status_playback {
                    PlaybackStatus::Playing { memo_id: active_id, .. } if active_id == memo_id => {
                        self.status_playback = PlaybackStatus::Playing {
                            memo_id,
                            position_ms: clamped_ms,
                            duration_ms: clip.duration_ms,
                        };
                    }
                    PlaybackStatus::Paused { memo_id: active_id, .. } if active_id == memo_id => {
                        self.status_playback = PlaybackStatus::Paused {
                            memo_id,
                            position_ms: clamped_ms,
                            duration_ms: clip.duration_ms,
                        };
                    }
                    _ => {
                        self.status_playback = PlaybackStatus::Paused {
                            memo_id,
                            position_ms: clamped_ms,
                            duration_ms: clip.duration_ms,
                        };
                    }
                }
                false
            }
            VoiceMemoAction::SetVolume(vol) => {
                let clamped = if vol.is_finite() { vol.clamp(0.0, 1.0) } else { 1.0 };
                self.volume = clamped;
                self.gain_bits.store(clamped.to_bits(), Ordering::Relaxed);
                false
            }
            VoiceMemoAction::DeleteMemo(memo_id) => {
                let touches_active = match self.status_playback {
                    PlaybackStatus::Playing { memo_id: active_id, .. }
                    | PlaybackStatus::Paused { memo_id: active_id, .. } => active_id == memo_id,
                    PlaybackStatus::Stopped => false,
                };
                if touches_active {
                    self.active_output = None;
                    self.status_playback = PlaybackStatus::Stopped;
                    self.playback_accum_ms = 0.0;
                }
                let before = canvas.voice_memos.len();
                canvas.voice_memos.retain(|m| m.id != memo_id);
                let deleted = canvas.voice_memos.len() != before;
                if deleted {
                    canvas.is_dirty = true;
                }
                deleted
            }
            VoiceMemoAction::AttachMemoToAnnotation { memo_id, annotation_id } => {
                if let Some(memo) = canvas.voice_memos.iter_mut().find(|m| m.id == memo_id) {
                    memo.annotation_id = annotation_id;
                    memo.track_id = match annotation_id {
                        Some(ann_id) => format!("memo-{memo_id}-ann-{ann_id}"),
                        None => format!("memo-{memo_id}"),
                    };
                    memo.title = match annotation_id {
                        Some(ann_id) => format!("Voice Memo #{memo_id} (Note #{ann_id})"),
                        None => format!("Voice Memo #{memo_id}"),
                    };
                    canvas.is_dirty = true;
                    true
                } else {
                    false
                }
            }
        }
    }

    fn start_clip_playback(&mut self, clip: &VoiceMemoClip, start_ms: u64) {
        self.active_output = None;
        let clamped_start = start_ms.min(clip.duration_ms);
        self.playback_accum_ms = clamped_start as f64;

        let cursor_frames = Arc::new(AtomicUsize::new(0));
        let paused = Arc::new(AtomicBool::new(false));
        let finished = Arc::new(AtomicBool::new(false));

        let mut output_sample_rate = clip.sample_rate.max(1);
        let mut total_output_frames = (clip.samples_i16.len()) / (clip.channels.max(1) as usize);

        let stream = if self.use_hardware_audio && self.device_status.output_available {
            match build_cpal_output_stream(
                clip,
                clamped_start,
                Arc::clone(&self.gain_bits),
                Arc::clone(&cursor_frames),
                Arc::clone(&paused),
                Arc::clone(&finished),
            ) {
                Ok((s, hw_rate, hw_frames)) => {
                    output_sample_rate = hw_rate;
                    total_output_frames = hw_frames;
                    Some(s)
                }
                Err(err) => {
                    self.last_error = Some(err.to_string());
                    None
                }
            }
        } else {
            let start_frame =
                (((clamped_start as u128) * (output_sample_rate as u128)) / 1000) as usize;
            cursor_frames.store(start_frame.min(total_output_frames), Ordering::Relaxed);
            None
        };

        self.active_output = Some(ActiveOutputHandle {
            _stream: stream,
            memo_id: clip.id,
            cursor_frames,
            paused,
            finished,
            output_sample_rate,
            total_output_frames,
        });
        self.status_playback = PlaybackStatus::Playing {
            memo_id: clip.id,
            position_ms: clamped_start,
            duration_ms: clip.duration_ms,
        };
    }
}

/// Queries `cpal::default_host()` for default input and output devices without panicking on headless systems.
pub fn probe_cpal_audio_devices() -> AudioDeviceStatus {
    #[cfg(test)]
    if crate::native_test_io_disabled() {
        return VoiceMemoState::with_simulated_backend().device_status;
    }
    let host = cpal::default_host();

    let mut input_available = false;
    let mut input_device_name = None;
    let mut input_sample_rate = None;
    let mut input_channels = None;

    if let Some(in_dev) = host.default_input_device() {
        input_device_name = Some(in_dev.to_string());
        if let Ok(cfg) = in_dev.default_input_config() {
            input_available = true;
            input_sample_rate = Some(cfg.sample_rate());
            input_channels = Some(cfg.channels());
        }
    }

    let mut output_available = false;
    let mut output_device_name = None;
    let mut output_sample_rate = None;
    let mut output_channels = None;

    if let Some(out_dev) = host.default_output_device() {
        output_device_name = Some(out_dev.to_string());
        if let Ok(cfg) = out_dev.default_output_config() {
            output_available = true;
            output_sample_rate = Some(cfg.sample_rate());
            output_channels = Some(cfg.channels());
        }
    }

    let backend = if input_available || output_available {
        AudioBackendKind::CpalHardware
    } else {
        AudioBackendKind::SimulatedFallback
    };

    AudioDeviceStatus {
        backend,
        input_available,
        output_available,
        input_device_name,
        output_device_name,
        input_sample_rate,
        input_channels,
        output_sample_rate,
        output_channels,
    }
}

fn build_cpal_input_stream(
    preferred_id: Option<&str>,
    buffer_16k_mono: Arc<Mutex<Vec<i16>>>,
) -> Result<cpal::Stream, VoiceMemoError> {
    #[cfg(test)]
    if crate::native_test_io_disabled() {
        return Err(VoiceMemoError::DeviceError(
            "Native audio is disabled by the restricted test runner".into(),
        ));
    }
    let host = cpal::default_host();
    let device = if let Some(raw_id) = preferred_id {
        let id: cpal::DeviceId = raw_id.parse().map_err(|e| {
            VoiceMemoError::DeviceError(format!("Invalid saved microphone ID: {e}"))
        })?;
        host.device_by_id(&id).ok_or_else(|| {
            VoiceMemoError::DeviceError(
                "Selected microphone is unavailable. Reconnect it or choose another microphone."
                    .to_owned(),
            )
        })?
    } else {
        host.default_input_device().ok_or_else(|| {
            VoiceMemoError::DeviceError("No system default microphone is available".to_owned())
        })?
    };
    let supported_cfg =
        device.default_input_config().map_err(|e| VoiceMemoError::DeviceError(e.to_string()))?;
    let sample_format = supported_cfg.sample_format();
    let config: StreamConfig = supported_cfg.into();
    let src_rate = config.sample_rate;
    let channels = config.channels;

    let stream = match sample_format {
        SampleFormat::F32 => {
            build_typed_input_stream::<f32>(&device, config, src_rate, channels, buffer_16k_mono)?
        }
        SampleFormat::I16 => {
            build_typed_input_stream::<i16>(&device, config, src_rate, channels, buffer_16k_mono)?
        }
        SampleFormat::U16 => {
            build_typed_input_stream::<u16>(&device, config, src_rate, channels, buffer_16k_mono)?
        }
        SampleFormat::I32 => {
            build_typed_input_stream::<i32>(&device, config, src_rate, channels, buffer_16k_mono)?
        }
        other => {
            return Err(VoiceMemoError::DeviceError(format!(
                "Unsupported input sample format: {other:?}"
            )));
        }
    };

    stream.play().map_err(|e| VoiceMemoError::DeviceError(e.to_string()))?;
    Ok(stream)
}

fn build_typed_input_stream<T>(
    device: &cpal::Device,
    config: StreamConfig,
    src_rate: u32,
    channels: u16,
    buffer_16k_mono: Arc<Mutex<Vec<i16>>>,
) -> Result<cpal::Stream, VoiceMemoError>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let max_samples =
        ((MAX_VOICE_MEMO_DURATION_MS / 1000) * (DEFAULT_VOICE_SAMPLE_RATE as u64)) as usize;
    device
        .build_input_stream(
            config,
            move |data: &[T], _: &cpal::InputCallbackInfo| {
                let floats: Vec<f32> = data.iter().map(|&s| s.to_sample::<f32>()).collect();
                let mono = downmix_to_mono_f32(&floats, channels);
                let resampled = resample_linear_f32(&mono, src_rate, DEFAULT_VOICE_SAMPLE_RATE);
                let pcm16 = f32_to_pcm16(&resampled);
                if let Ok(mut guard) = buffer_16k_mono.lock() {
                    let remaining = max_samples.saturating_sub(guard.len());
                    let take = remaining.min(pcm16.len());
                    if take > 0 {
                        guard.extend_from_slice(&pcm16[..take]);
                    }
                }
            },
            |_err| {},
            None,
        )
        .map_err(|e| VoiceMemoError::DeviceError(e.to_string()))
}

fn build_cpal_output_stream(
    clip: &VoiceMemoClip,
    start_ms: u64,
    gain_bits: Arc<AtomicU32>,
    cursor_frames: Arc<AtomicUsize>,
    paused: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
) -> Result<(cpal::Stream, u32, usize), VoiceMemoError> {
    #[cfg(test)]
    if crate::native_test_io_disabled() {
        return Err(VoiceMemoError::DeviceError(
            "Native audio is disabled by the restricted test runner".into(),
        ));
    }
    let host = cpal::default_host();
    let device = host
        .default_output_device()
        .ok_or_else(|| VoiceMemoError::DeviceError("No default output device found".to_owned()))?;
    let supported_cfg =
        device.default_output_config().map_err(|e| VoiceMemoError::DeviceError(e.to_string()))?;
    let sample_format = supported_cfg.sample_format();
    let config: StreamConfig = supported_cfg.into();
    let dst_rate = config.sample_rate.max(1);
    let dst_channels = config.channels.max(1) as usize;

    let clip_f32 = pcm16_to_f32(&clip.samples_i16);
    let mono_f32 = downmix_to_mono_f32(&clip_f32, clip.channels);
    let resampled_mono = Arc::new(resample_linear_f32(&mono_f32, clip.sample_rate, dst_rate));
    let total_frames = resampled_mono.len();
    let initial_frame = (((start_ms as u128) * (dst_rate as u128)) / 1000) as usize;
    cursor_frames.store(initial_frame.min(total_frames), Ordering::Relaxed);

    let stream = match sample_format {
        SampleFormat::F32 => build_typed_output_stream::<f32>(
            &device,
            config,
            dst_channels,
            resampled_mono,
            gain_bits,
            cursor_frames,
            paused,
            finished,
        )?,
        SampleFormat::I16 => build_typed_output_stream::<i16>(
            &device,
            config,
            dst_channels,
            resampled_mono,
            gain_bits,
            cursor_frames,
            paused,
            finished,
        )?,
        SampleFormat::U16 => build_typed_output_stream::<u16>(
            &device,
            config,
            dst_channels,
            resampled_mono,
            gain_bits,
            cursor_frames,
            paused,
            finished,
        )?,
        other => {
            return Err(VoiceMemoError::DeviceError(format!(
                "Unsupported output sample format: {other:?}"
            )));
        }
    };

    stream.play().map_err(|e| VoiceMemoError::DeviceError(e.to_string()))?;
    Ok((stream, dst_rate, total_frames))
}

#[allow(clippy::too_many_arguments)]
fn build_typed_output_stream<T>(
    device: &cpal::Device,
    config: StreamConfig,
    dst_channels: usize,
    resampled_mono: Arc<Vec<f32>>,
    gain_bits: Arc<AtomicU32>,
    cursor_frames: Arc<AtomicUsize>,
    paused: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
) -> Result<cpal::Stream, VoiceMemoError>
where
    T: SizedSample + FromSample<f32>,
{
    let total_frames = resampled_mono.len();
    device
        .build_output_stream(
            config,
            move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
                if paused.load(Ordering::Relaxed) {
                    for sample in data.iter_mut() {
                        *sample = T::EQUILIBRIUM;
                    }
                    return;
                }
                let gain = f32::from_bits(gain_bits.load(Ordering::Relaxed)).clamp(0.0, 1.0);
                let mut pos = cursor_frames.load(Ordering::Relaxed);
                for frame in data.chunks_mut(dst_channels.max(1)) {
                    if pos < total_frames {
                        let val = (resampled_mono[pos] * gain).clamp(-1.0, 1.0);
                        let converted = T::from_sample(val);
                        for ch in frame.iter_mut() {
                            *ch = converted;
                        }
                        pos += 1;
                    } else {
                        for ch in frame.iter_mut() {
                            *ch = T::EQUILIBRIUM;
                        }
                    }
                }
                cursor_frames.store(pos, Ordering::Relaxed);
                if pos >= total_frames {
                    finished.store(true, Ordering::Relaxed);
                }
            },
            |_err| {},
            None,
        )
        .map_err(|e| VoiceMemoError::DeviceError(e.to_string()))
}

// ============================================================================
// Pure DSP, Resampling, Waveform & WAV Codec Functions
// ============================================================================

/// Computes bar rectangles, playhead cursor X coordinate, and played/unplayed bucket flags
/// for an inline audio waveform scrubber progress bar.
pub fn compute_waveform_scrubber_geometry(
    track_rect: Rect,
    waveform_peaks: &[f32],
    position_ms: u64,
    duration_ms: u64,
) -> WaveformScrubberGeometry {
    let progress_ratio = if duration_ms > 0 {
        (position_ms as f32 / duration_ms as f32).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let width = track_rect.width().max(1.0);
    let height = track_rect.height().max(4.0);
    let playhead_x =
        (track_rect.min.x + width * progress_ratio).clamp(track_rect.min.x, track_rect.max.x);

    let buckets = waveform_peaks.len().max(1);
    let bar_step = width / (buckets as f32);
    let cy = track_rect.center().y;
    let mut bars = Vec::with_capacity(buckets);

    if waveform_peaks.is_empty() {
        let bar_rect = Rect::from_min_max(
            Pos2::new(track_rect.min.x, cy - 1.0),
            Pos2::new(track_rect.max.x, cy + 1.0),
        );
        bars.push(WaveformScrubberBar {
            bucket_index: 0,
            rect: bar_rect,
            peak: 0.0,
            is_played: progress_ratio > 0.0,
        });
    } else {
        for (b_idx, &raw_peak) in waveform_peaks.iter().enumerate() {
            let peak = if raw_peak.is_finite() { raw_peak.clamp(0.0, 1.0) } else { 0.0 };
            let frac = (b_idx as f32) / (buckets as f32);
            let bar_h = (peak.clamp(0.12, 1.0) * (height - 4.0).max(2.0)).max(2.0);
            let x0 = track_rect.min.x + (b_idx as f32) * bar_step + 0.5;
            let x1 = (x0 + (bar_step - 1.0).max(1.0)).min(track_rect.max.x);
            let rect = Rect::from_min_max(
                Pos2::new(x0, cy - bar_h * 0.5),
                Pos2::new(x1, cy + bar_h * 0.5),
            );
            bars.push(WaveformScrubberBar {
                bucket_index: b_idx,
                rect,
                peak,
                is_played: frac <= progress_ratio && progress_ratio > 0.0,
            });
        }
    }

    WaveformScrubberGeometry { track_rect, progress_ratio, playhead_x, bars }
}

/// Maps a pointer X coordinate within `track_rect` to a clamped target playback timestamp in `[0, duration_ms]`.
pub fn scrubber_pointer_to_seek_ms(track_rect: Rect, pointer_x: f32, duration_ms: u64) -> u64 {
    if duration_ms == 0 || !pointer_x.is_finite() {
        return 0;
    }
    let width = track_rect.width().max(1.0);
    let rel = ((pointer_x - track_rect.min.x) / width).clamp(0.0, 1.0);
    (((duration_ms as f64) * (rel as f64)).round() as u64).min(duration_ms)
}

#[cfg(test)]
#[path = "audio_tests.rs"]
mod tests;
