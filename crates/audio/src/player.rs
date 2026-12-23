//! Dedicated real-time playback thread isolating `symphonia` decoding and
//! lock-free ring-buffer streaming from `tokio` and UI threads (PRD §3.4 & §8.3).
//!
//! When compiled with `--features hardware-audio`, PCM samples are drained by
//! `CpalAudioOutput` on the OS audio callback thread. Without that feature
//! (headless Linux / CI), samples are drained cleanly by a paced consumer so
//! position tracking, seeking, and underrun telemetry still run end-to-end.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use rustune_core::error::{CoreError, CoreResult};

use crate::decoder::SymphoniaDecoder;
#[cfg(not(feature = "hardware-audio"))]
use crate::dsp::{flush_denormal, GainSmoother};
use crate::dsp::{replay_gain_linear, HermiteResampler};
use crate::engine::PlaybackState;
use crate::ring::{split_pcm_ring, PcmRingMetrics};

#[cfg(feature = "hardware-audio")]
use crate::output::CpalAudioOutput;

/// Default PCM ring capacity (~3 seconds of 48 kHz stereo `f32` audio).
pub const DEFAULT_RING_CAPACITY_SAMPLES: usize = 48_000 * 2 * 3;
const DECODE_CHUNK_SAMPLES: usize = 2_048;

const STATE_STOPPED: u8 = 0;
const STATE_PLAYING: u8 = 1;
const STATE_PAUSED: u8 = 2;

/// Commands sent from the UI/controller to the dedicated playback thread.
#[derive(Debug, Clone)]
pub enum PlaybackCommand {
    /// Opens `path`, decodes via `symphonia`, and begins streaming immediately.
    LoadAndPlay(PathBuf),
    /// Pauses output without dropping the decoded position.
    Pause,
    /// Resumes paused playback.
    Resume,
    /// Seeks to `position_ms` in the currently open stream.
    SeekMs(u64),
    /// Adjusts linear output gain in `[0.0, 1.0]`.
    SetVolume(f32),
    /// Sets or clears the ReplayGain adjustment in dB (`None` resets to unity `1.0`).
    SetReplayGainDb(Option<f32>),
    /// Sets or clears ReplayGain with optional true-peak anti-clipping headroom.
    SetReplayGain {
        gain_db: Option<f32>,
        peak: Option<f32>,
    },
    /// Stops playback and resets position to 0.
    Stop,
    /// Terminates the worker thread cleanly.
    Shutdown,
}

/// Point-in-time telemetry snapshot published by the playback thread.
#[derive(Debug, Clone, PartialEq)]
pub struct PlaybackSnapshot {
    pub state: PlaybackState,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub volume: f32,
    /// Active linear ReplayGain multiplier (`1.0` when disabled).
    pub replay_gain: f32,
    pub underruns: u64,
    pub finished: bool,
    pub hardware_audio: bool,
    pub source_sample_rate: u32,
    pub output_sample_rate: u32,
    pub channels: u8,
    pub bit_matched: bool,
    /// Monotonic count of naturally completed tracks (EOF reached and drained).
    pub completed_count: u64,
    /// Human-readable error from the most recent load/decode/output failure.
    pub last_error: Option<String>,
}

struct SharedState {
    state: AtomicU8,
    position_ms: AtomicU64,
    duration_ms: AtomicU64,
    volume_bits: AtomicU32,
    replay_gain_bits: AtomicU32,
    source_sample_rate: AtomicU32,
    output_sample_rate: AtomicU32,
    channels: AtomicU8,
    finished: AtomicBool,
    completed_count: AtomicU64,
    hardware_active: AtomicBool,
    last_error: Mutex<Option<String>>,
    ring_metrics: PcmRingMetrics,
}

impl SharedState {
    fn new(ring_metrics: PcmRingMetrics) -> Self {
        Self {
            state: AtomicU8::new(STATE_STOPPED),
            position_ms: AtomicU64::new(0),
            duration_ms: AtomicU64::new(0),
            volume_bits: AtomicU32::new(1.0f32.to_bits()),
            replay_gain_bits: AtomicU32::new(1.0f32.to_bits()),
            source_sample_rate: AtomicU32::new(0),
            output_sample_rate: AtomicU32::new(48_000),
            channels: AtomicU8::new(2),
            finished: AtomicBool::new(false),
            completed_count: AtomicU64::new(0),
            hardware_active: AtomicBool::new(false),
            last_error: Mutex::new(None),
            ring_metrics,
        }
    }

    fn set_state(&self, state: PlaybackState) {
        let code = match state {
            PlaybackState::Stopped => STATE_STOPPED,
            PlaybackState::Playing => STATE_PLAYING,
            PlaybackState::Paused => STATE_PAUSED,
        };
        self.state.store(code, Ordering::Relaxed);
    }

    fn set_error(&self, message: impl Into<String>) {
        let mut slot = self
            .last_error
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *slot = Some(message.into());
    }

    fn clear_error(&self) {
        let mut slot = self
            .last_error
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *slot = None;
    }

    fn error(&self) -> Option<String> {
        self.last_error
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn snapshot(&self) -> PlaybackSnapshot {
        let state = match self.state.load(Ordering::Relaxed) {
            STATE_PLAYING => PlaybackState::Playing,
            STATE_PAUSED => PlaybackState::Paused,
            _ => PlaybackState::Stopped,
        };
        let src_sr = self.source_sample_rate.load(Ordering::Relaxed);
        let out_sr = self.output_sample_rate.load(Ordering::Relaxed);
        // Load the completion counter before `finished`: the worker publishes
        // `finished = true` before incrementing the counter, so observing a new
        // count guarantees the matching `finished` flag is visible too.
        let completed_count = self.completed_count.load(Ordering::Acquire);
        let finished = self.finished.load(Ordering::Acquire);
        PlaybackSnapshot {
            state,
            position_ms: self.position_ms.load(Ordering::Relaxed),
            duration_ms: self.duration_ms.load(Ordering::Relaxed),
            volume: f32::from_bits(self.volume_bits.load(Ordering::Relaxed)),
            replay_gain: f32::from_bits(self.replay_gain_bits.load(Ordering::Relaxed)),
            underruns: self.ring_metrics.underruns(),
            finished,
            hardware_audio: self.hardware_active.load(Ordering::Relaxed),
            source_sample_rate: src_sr,
            output_sample_rate: out_sr,
            channels: self.channels.load(Ordering::Relaxed),
            bit_matched: src_sr > 0 && src_sr == out_sr,
            completed_count,
            last_error: self.error(),
        }
    }
}

/// Handle to the isolated real-time playback thread.
///
/// Dropping this handle signals shutdown and joins the worker thread cleanly.
pub struct PlaybackThread {
    tx: Sender<PlaybackCommand>,
    shared: Arc<SharedState>,
    handle: Option<JoinHandle<()>>,
}

impl Default for PlaybackThread {
    /// Spawns a default playback thread.
    ///
    /// # Panics
    /// Panics if the OS fails to spawn the audio worker thread. Prefer [`Self::spawn`]
    /// when spawn failures must be handled cleanly.
    fn default() -> Self {
        Self::spawn().expect("playback thread should spawn")
    }
}

impl PlaybackThread {
    /// Spawns a new isolated playback thread backed by a lock-free PCM ring buffer.
    pub fn spawn() -> CoreResult<Self> {
        let (tx, rx) = mpsc::channel();
        let (producer, consumer, metrics) = split_pcm_ring(DEFAULT_RING_CAPACITY_SAMPLES);
        let shared = Arc::new(SharedState::new(metrics));
        let worker_shared = Arc::clone(&shared);

        let handle = thread::Builder::new()
            .name("rustune-audio-worker".to_string())
            .spawn(move || worker_loop(rx, producer, consumer, worker_shared))
            .map_err(|e| CoreError::AudioError(format!("failed to spawn audio thread: {e}")))?;

        Ok(Self {
            tx,
            shared,
            handle: Some(handle),
        })
    }

    /// Sends a command to the playback thread without blocking on decoding or I/O.
    pub fn send(&self, cmd: PlaybackCommand) -> CoreResult<()> {
        self.tx
            .send(cmd)
            .map_err(|_| CoreError::AudioError("audio worker thread stopped".to_string()))
    }

    /// Loads and starts playing a local audio file on the worker thread.
    pub fn play_file(&self, path: impl Into<PathBuf>) -> CoreResult<()> {
        self.send(PlaybackCommand::LoadAndPlay(path.into()))
    }

    /// Clears any previously published playback error before a new attempt.
    pub fn clear_error(&self) {
        self.shared.clear_error();
    }

    /// Returns a point-in-time snapshot of playback state and telemetry.
    pub fn snapshot(&self) -> PlaybackSnapshot {
        self.shared.snapshot()
    }

    /// Convenience getter for the current playback state.
    pub fn state(&self) -> PlaybackState {
        self.snapshot().state
    }
}

impl Drop for PlaybackThread {
    fn drop(&mut self) {
        let _ = self.tx.send(PlaybackCommand::Shutdown);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// Returns the sample rate and interleaved channel count used by the playback
/// pipeline. Hardware playback always matches the output device; headless
/// playback mirrors the source stream for a faithful end-to-end test path.
fn playback_target(
    output_sample_rate: u32,
    output_channels: usize,
    source_sample_rate: u32,
    source_channels: usize,
) -> (u32, usize) {
    if cfg!(feature = "hardware-audio") {
        (output_sample_rate.max(1), output_channels.max(1))
    } else {
        (source_sample_rate.max(1), source_channels.max(1))
    }
}

/// Standard ITU-R BS.775 center channel downmix coefficient (`-3 dB`, `1/sqrt(2)`).
const CENTER_DOWNMIX_GAIN: f32 = std::f32::consts::FRAC_1_SQRT_2;

/// Surround channel attenuation (`-6 dB`) for speaker-aware stereo downmix and expansion.
const SURROUND_DOWNMIX_GAIN: f32 = 0.5;

/// LFE (subwoofer) attenuation (`-12 dB`) when folding into full-range stereo.
const LFE_DOWNMIX_GAIN: f32 = 0.25;

/// Attenuation for auxiliary channels beyond standard 7.1 layout.
const EXTRA_CHANNEL_DOWNMIX_GAIN: f32 = 0.25;

#[inline]
fn sanitize_sample(sample: f32) -> f32 {
    if sample.is_finite() {
        sample
    } else {
        0.0
    }
}

/// Speaker-layout-aware downmix of a single interleaved frame into stereo `[L, R]`
/// using clipping-safe weight-sum normalization and overflow clamping.
///
/// Assumes standard SMPTE/WAV/Symphonia channel order:
/// - 1: `[M]`
/// - 2: `[FL, FR]`
/// - 3: `[FL, FR, FC]`
/// - 4: `[FL, FR, BL, BR]` (Quad)
/// - 5: `[FL, FR, FC, BL, BR]` (5.0)
/// - 6: `[FL, FR, FC, LFE, BL, BR]` (5.1)
/// - 7: `[FL, FR, FC, LFE, BC, SL, SR]` (6.1)
/// - 8: `[FL, FR, FC, LFE, BL, BR, SL, SR]` (7.1)
#[inline]
fn downmix_frame_to_stereo(frame: &[f32]) -> [f32; 2] {
    match frame.len() {
        0 => [0.0, 0.0],
        1 => {
            let m = sanitize_sample(frame[0]).clamp(-1.0, 1.0);
            [m, m]
        }
        2 => [
            sanitize_sample(frame[0]).clamp(-1.0, 1.0),
            sanitize_sample(frame[1]).clamp(-1.0, 1.0),
        ],
        3 => {
            let fl = sanitize_sample(frame[0]);
            let fr = sanitize_sample(frame[1]);
            let fc = sanitize_sample(frame[2]);
            let weight = 1.0 + CENTER_DOWNMIX_GAIN;
            let l = ((fl + fc * CENTER_DOWNMIX_GAIN) / weight).clamp(-1.0, 1.0);
            let r = ((fr + fc * CENTER_DOWNMIX_GAIN) / weight).clamp(-1.0, 1.0);
            [l, r]
        }
        4 => {
            let fl = sanitize_sample(frame[0]);
            let fr = sanitize_sample(frame[1]);
            let bl = sanitize_sample(frame[2]);
            let br = sanitize_sample(frame[3]);
            let weight = 1.0 + SURROUND_DOWNMIX_GAIN;
            let l = ((fl + bl * SURROUND_DOWNMIX_GAIN) / weight).clamp(-1.0, 1.0);
            let r = ((fr + br * SURROUND_DOWNMIX_GAIN) / weight).clamp(-1.0, 1.0);
            [l, r]
        }
        5 => {
            let fl = sanitize_sample(frame[0]);
            let fr = sanitize_sample(frame[1]);
            let fc = sanitize_sample(frame[2]);
            let bl = sanitize_sample(frame[3]);
            let br = sanitize_sample(frame[4]);
            let weight = 1.0 + CENTER_DOWNMIX_GAIN + SURROUND_DOWNMIX_GAIN;
            let l = ((fl + fc * CENTER_DOWNMIX_GAIN + bl * SURROUND_DOWNMIX_GAIN) / weight)
                .clamp(-1.0, 1.0);
            let r = ((fr + fc * CENTER_DOWNMIX_GAIN + br * SURROUND_DOWNMIX_GAIN) / weight)
                .clamp(-1.0, 1.0);
            [l, r]
        }
        6 => {
            let fl = sanitize_sample(frame[0]);
            let fr = sanitize_sample(frame[1]);
            let fc = sanitize_sample(frame[2]);
            let lfe = sanitize_sample(frame[3]);
            let bl = sanitize_sample(frame[4]);
            let br = sanitize_sample(frame[5]);
            let weight = 1.0 + CENTER_DOWNMIX_GAIN + LFE_DOWNMIX_GAIN + SURROUND_DOWNMIX_GAIN;
            let common = fc * CENTER_DOWNMIX_GAIN + lfe * LFE_DOWNMIX_GAIN;
            let l = ((fl + common + bl * SURROUND_DOWNMIX_GAIN) / weight).clamp(-1.0, 1.0);
            let r = ((fr + common + br * SURROUND_DOWNMIX_GAIN) / weight).clamp(-1.0, 1.0);
            [l, r]
        }
        7 => {
            let fl = sanitize_sample(frame[0]);
            let fr = sanitize_sample(frame[1]);
            let fc = sanitize_sample(frame[2]);
            let lfe = sanitize_sample(frame[3]);
            let bc = sanitize_sample(frame[4]);
            let sl = sanitize_sample(frame[5]);
            let sr = sanitize_sample(frame[6]);
            let bc_gain = SURROUND_DOWNMIX_GAIN * CENTER_DOWNMIX_GAIN;
            let weight =
                1.0 + CENTER_DOWNMIX_GAIN + LFE_DOWNMIX_GAIN + bc_gain + SURROUND_DOWNMIX_GAIN;
            let common = fc * CENTER_DOWNMIX_GAIN + lfe * LFE_DOWNMIX_GAIN + bc * bc_gain;
            let l = ((fl + common + sl * SURROUND_DOWNMIX_GAIN) / weight).clamp(-1.0, 1.0);
            let r = ((fr + common + sr * SURROUND_DOWNMIX_GAIN) / weight).clamp(-1.0, 1.0);
            [l, r]
        }
        _ => {
            let fl = sanitize_sample(frame[0]);
            let fr = sanitize_sample(frame[1]);
            let fc = sanitize_sample(frame[2]);
            let lfe = sanitize_sample(frame[3]);
            let bl = sanitize_sample(frame[4]);
            let br = sanitize_sample(frame[5]);
            let sl = sanitize_sample(frame[6]);
            let sr = sanitize_sample(frame[7]);
            let mut common = fc * CENTER_DOWNMIX_GAIN + lfe * LFE_DOWNMIX_GAIN;
            let mut weight =
                1.0 + CENTER_DOWNMIX_GAIN + LFE_DOWNMIX_GAIN + 2.0 * SURROUND_DOWNMIX_GAIN;
            for &extra in &frame[8..] {
                common += sanitize_sample(extra) * EXTRA_CHANNEL_DOWNMIX_GAIN;
                weight += EXTRA_CHANNEL_DOWNMIX_GAIN;
            }
            let l = ((fl + common + (bl + sl) * SURROUND_DOWNMIX_GAIN) / weight).clamp(-1.0, 1.0);
            let r = ((fr + common + (br + sr) * SURROUND_DOWNMIX_GAIN) / weight).clamp(-1.0, 1.0);
            [l, r]
        }
    }
}

/// Expands a stereo `[L, R]` frame to `target_channels` using speaker-layout-aware
/// placement (silent LFE, derived center, attenuated surrounds).
#[inline]
fn expand_stereo_frame(left: f32, right: f32, target_channels: usize, output: &mut Vec<f32>) {
    let l = sanitize_sample(left).clamp(-1.0, 1.0);
    let r = sanitize_sample(right).clamp(-1.0, 1.0);
    let center = (0.5 * (l + r) * CENTER_DOWNMIX_GAIN).clamp(-1.0, 1.0);
    let ls = (l * SURROUND_DOWNMIX_GAIN).clamp(-1.0, 1.0);
    let rs = (r * SURROUND_DOWNMIX_GAIN).clamp(-1.0, 1.0);
    let bc = (0.5 * (l + r) * SURROUND_DOWNMIX_GAIN).clamp(-1.0, 1.0);

    match target_channels {
        0 | 1 => output.push((0.5 * (l + r)).clamp(-1.0, 1.0)),
        2 => output.extend_from_slice(&[l, r]),
        3 => output.extend_from_slice(&[l, r, center]),
        4 => output.extend_from_slice(&[l, r, ls, rs]),
        5 => output.extend_from_slice(&[l, r, center, ls, rs]),
        6 => output.extend_from_slice(&[l, r, center, 0.0, ls, rs]),
        7 => output.extend_from_slice(&[l, r, center, 0.0, bc, ls, rs]),
        8 => output.extend_from_slice(&[l, r, center, 0.0, ls, rs, ls, rs]),
        n => {
            output.extend_from_slice(&[l, r, center, 0.0, ls, rs, ls, rs]);
            output.resize(output.len() + (n - 8), 0.0);
        }
    }
}

/// Converts frame-aligned interleaved PCM between channel layouts.
///
/// Uses speaker-layout-aware stereo downmix (standard `0.7071` center weight,
/// attenuated surround/LFE, clipping-safe normalization, and overflow clamping)
/// and speaker-aware stereo-to-multichannel expansion. Incomplete trailing frames
/// are dropped.
fn convert_channels(
    input: &[f32],
    source_channels: usize,
    target_channels: usize,
    output: &mut Vec<f32>,
) {
    output.clear();
    let src = source_channels.max(1);
    let dst = target_channels.max(1);
    let frames = input.len() / src;
    if frames == 0 {
        return;
    }
    let frame_samples = &input[..frames * src];
    output.reserve(frames.saturating_mul(dst));

    if src == dst {
        output.extend(frame_samples.iter().map(|&s| sanitize_sample(s)));
        return;
    }

    for frame in frame_samples.chunks_exact(src) {
        if dst == 1 {
            let [l, r] = downmix_frame_to_stereo(frame);
            output.push((0.5 * (l + r)).clamp(-1.0, 1.0));
        } else if dst == 2 {
            let stereo = downmix_frame_to_stereo(frame);
            output.extend_from_slice(&stereo);
        } else if src == 1 {
            let m = sanitize_sample(frame[0]).clamp(-1.0, 1.0);
            expand_stereo_frame(m, m, dst, output);
        } else if src == 2 {
            expand_stereo_frame(frame[0], frame[1], dst, output);
        } else {
            let [l, r] = downmix_frame_to_stereo(frame);
            expand_stereo_frame(l, r, dst, output);
        }
    }
}

#[cfg(feature = "hardware-audio")]
const FLUSH_WAIT_TIMEOUT: Duration = Duration::from_millis(200);

/// Requests a lock-free consumer flush and optionally waits for acknowledgement
/// so fresh PCM is not discarded together with stale pre-flush samples.
#[cfg(feature = "hardware-audio")]
fn flush_output(out: &CpalAudioOutput, wait: bool) {
    let epoch = out.request_flush();
    if wait && !out.wait_for_flush(epoch, FLUSH_WAIT_TIMEOUT) {
        tracing::warn!(
            epoch,
            "audio output did not acknowledge flush before timeout"
        );
    }
}

fn worker_loop(
    rx: Receiver<PlaybackCommand>,
    mut producer: crate::ring::PcmRingProducer,
    #[cfg_attr(feature = "hardware-audio", allow(unused_mut))]
    mut consumer: crate::ring::PcmRingConsumer,
    shared: Arc<SharedState>,
) {
    #[cfg(feature = "hardware-audio")]
    let mut output: Option<CpalAudioOutput> = match CpalAudioOutput::start(
        consumer,
        f32::from_bits(shared.volume_bits.load(Ordering::Relaxed)),
    ) {
        Ok(out) => {
            shared.hardware_active.store(true, Ordering::Relaxed);
            out.set_replay_gain(f32::from_bits(
                shared.replay_gain_bits.load(Ordering::Relaxed),
            ));
            Some(out)
        }
        Err(err) => {
            tracing::error!(error = %err, "hardware audio unavailable");
            shared.set_error(format!("Hardware audio unavailable: {err}"));
            None
        }
    };

    #[cfg(feature = "hardware-audio")]
    let mut hardware_error: Option<String> = if output.is_none() {
        shared.error()
    } else {
        None
    };

    #[cfg(feature = "hardware-audio")]
    let (output_sample_rate, output_channels) = output
        .as_ref()
        .map(|o| (o.sample_rate.max(1), o.channels.max(1)))
        .unwrap_or((48_000, 2));
    #[cfg(not(feature = "hardware-audio"))]
    let (output_sample_rate, output_channels) = (48_000u32, 2usize);

    shared
        .output_sample_rate
        .store(output_sample_rate, Ordering::Relaxed);

    let mut decoder: Option<SymphoniaDecoder> = None;
    let mut decoder_eof = false;
    let mut decode_buf = vec![0.0f32; DECODE_CHUNK_SAMPLES];
    let mut channel_buf = Vec::<f32>::with_capacity(DECODE_CHUNK_SAMPLES * 2);
    let mut resampled_buf = Vec::<f32>::with_capacity(DECODE_CHUNK_SAMPLES * 2);
    let mut resampler =
        HermiteResampler::new(output_sample_rate, output_sample_rate, output_channels);
    let mut pending_start = 0usize;
    let mut pending_len = 0usize;
    let mut samples_pushed_since_seek = 0u64;
    let mut base_position_ms = 0u64;
    let mut sample_rate = output_sample_rate;
    let mut source_channels = output_channels;
    let mut playback_channels = output_channels;

    #[cfg(not(feature = "hardware-audio"))]
    let mut drain_buf = vec![0.0f32; DECODE_CHUNK_SAMPLES];
    #[cfg(not(feature = "hardware-audio"))]
    let mut rg_smoother = GainSmoother::new(
        f32::from_bits(shared.replay_gain_bits.load(Ordering::Relaxed)),
        output_sample_rate,
        8.0,
    );
    let mut pending_cmd: Option<PlaybackCommand> = None;

    loop {
        #[cfg(feature = "hardware-audio")]
        if let Some(err) = output.as_ref().and_then(CpalAudioOutput::take_stream_error) {
            tracing::error!(error = %err, "cpal output stream failed");
            let message = format!("Audio output error: {err}");
            hardware_error = Some(message.clone());
            shared.hardware_active.store(false, Ordering::Relaxed);
            shared.set_error(message);
            decoder = None;
            decoder_eof = false;
            pending_start = 0;
            pending_len = 0;
            shared.finished.store(false, Ordering::Relaxed);
            shared.set_state(PlaybackState::Stopped);
            output = None;
        }

        let is_playing = shared.state.load(Ordering::Relaxed) == STATE_PLAYING;
        let active = decoder.is_some() || decoder_eof;
        let cmd_opt = if let Some(queued) = pending_cmd.take() {
            Some(queued)
        } else if is_playing && active {
            match rx.try_recv() {
                Ok(cmd) => Some(cmd),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => break,
            }
        } else {
            match rx.recv() {
                Ok(cmd) => Some(cmd),
                Err(_) => break,
            }
        };

        if let Some(mut cmd) = cmd_opt {
            // Coalesce queued SeekMs / LoadAndPlay commands so rapid scrubbing
            // jumps straight to the user's latest choice without dropping
            // subsequent volume, ReplayGain, pause, or stop commands.
            if matches!(
                cmd,
                PlaybackCommand::SeekMs(_) | PlaybackCommand::LoadAndPlay(_)
            ) {
                while let Ok(newer) = rx.try_recv() {
                    match newer {
                        PlaybackCommand::SeekMs(_) if matches!(cmd, PlaybackCommand::SeekMs(_)) => {
                            cmd = newer;
                        }
                        PlaybackCommand::LoadAndPlay(_) => {
                            cmd = newer;
                        }
                        PlaybackCommand::Shutdown => {
                            cmd = PlaybackCommand::Shutdown;
                            pending_cmd = None;
                            break;
                        }
                        other => {
                            pending_cmd = Some(other);
                            break;
                        }
                    }
                }
            }

            match cmd {
                PlaybackCommand::LoadAndPlay(path) => {
                    shared.clear_error();
                    #[cfg(feature = "hardware-audio")]
                    if output.is_none() {
                        let message = hardware_error
                            .clone()
                            .unwrap_or_else(|| "Hardware audio output is unavailable.".to_string());
                        shared.set_error(message);
                        decoder = None;
                        decoder_eof = false;
                        pending_start = 0;
                        pending_len = 0;
                        samples_pushed_since_seek = 0;
                        base_position_ms = 0;
                        shared.duration_ms.store(0, Ordering::Relaxed);
                        shared.source_sample_rate.store(0, Ordering::Relaxed);
                        shared.position_ms.store(0, Ordering::Relaxed);
                        shared.finished.store(false, Ordering::Relaxed);
                        shared.set_state(PlaybackState::Stopped);
                        continue;
                    }

                    match SymphoniaDecoder::open(&path) {
                        Ok(dec) => {
                            let info = dec.info();
                            sample_rate = info.sample_rate.max(1);
                            source_channels = info.channels.max(1);
                            let (target_rate, target_channels) = playback_target(
                                output_sample_rate,
                                output_channels,
                                sample_rate,
                                source_channels,
                            );
                            playback_channels = target_channels;
                            resampler.reset(sample_rate, target_rate, playback_channels);
                            // Keep decode chunks frame-aligned for arbitrary channel counts.
                            let aligned_len =
                                (DECODE_CHUNK_SAMPLES / source_channels).max(1) * source_channels;
                            decode_buf.resize(aligned_len, 0.0);
                            shared
                                .source_sample_rate
                                .store(sample_rate, Ordering::Relaxed);
                            shared.channels.store(
                                source_channels.min(u8::MAX as usize) as u8,
                                Ordering::Relaxed,
                            );
                            shared
                                .duration_ms
                                .store(info.duration_ms.unwrap_or(0), Ordering::Relaxed);
                            shared.position_ms.store(0, Ordering::Relaxed);
                            shared.finished.store(false, Ordering::Relaxed);
                            shared.ring_metrics.reset();
                            pending_start = 0;
                            pending_len = 0;
                            samples_pushed_since_seek = 0;
                            base_position_ms = 0;
                            decoder = Some(dec);
                            decoder_eof = false;
                            shared.set_state(PlaybackState::Playing);
                            #[cfg(feature = "hardware-audio")]
                            if let Some(out) = &mut output {
                                flush_output(out, true);
                                out.set_paused(false);
                            }
                            #[cfg(not(feature = "hardware-audio"))]
                            {
                                let _ = consumer.discard_all();
                                rg_smoother = GainSmoother::new(0.0, target_rate, 8.0);
                            }
                        }
                        Err(err) => {
                            tracing::error!(error = %err, path = %path.display(), "failed to open audio track");
                            shared.set_error(format!("Could not play track: {err}"));
                            decoder = None;
                            decoder_eof = false;
                            pending_start = 0;
                            pending_len = 0;
                            samples_pushed_since_seek = 0;
                            base_position_ms = 0;
                            shared.duration_ms.store(0, Ordering::Relaxed);
                            shared.source_sample_rate.store(0, Ordering::Relaxed);
                            shared.position_ms.store(0, Ordering::Relaxed);
                            shared.finished.store(false, Ordering::Relaxed);
                            shared.set_state(PlaybackState::Stopped);
                            #[cfg(feature = "hardware-audio")]
                            if let Some(out) = &mut output {
                                out.set_paused(true);
                                flush_output(out, false);
                            }
                            #[cfg(not(feature = "hardware-audio"))]
                            {
                                let _ = consumer.discard_all();
                            }
                        }
                    }
                }
                PlaybackCommand::Pause => {
                    if shared.state.load(Ordering::Relaxed) == STATE_PLAYING {
                        shared.set_state(PlaybackState::Paused);
                        #[cfg(feature = "hardware-audio")]
                        if let Some(out) = &mut output {
                            out.set_paused(true);
                        }
                    }
                }
                PlaybackCommand::Resume => {
                    if decoder.is_some() || decoder_eof {
                        shared.finished.store(false, Ordering::Relaxed);
                        shared.set_state(PlaybackState::Playing);
                        #[cfg(feature = "hardware-audio")]
                        if let Some(out) = &mut output {
                            out.set_paused(false);
                        }
                    }
                }
                PlaybackCommand::SeekMs(pos_ms) => {
                    if let Some(dec) = &mut decoder {
                        if let Err(err) = dec.seek_ms(pos_ms) {
                            tracing::warn!(error = %err, pos_ms, "seek failed");
                        } else {
                            let (target_rate, _) = playback_target(
                                output_sample_rate,
                                output_channels,
                                sample_rate,
                                source_channels,
                            );
                            resampler.reset(sample_rate, target_rate, playback_channels);
                            pending_start = 0;
                            pending_len = 0;
                            samples_pushed_since_seek = 0;
                            base_position_ms = pos_ms;
                            decoder_eof = false;
                            shared.position_ms.store(pos_ms, Ordering::Relaxed);
                            shared.finished.store(false, Ordering::Relaxed);
                            #[cfg(feature = "hardware-audio")]
                            if let Some(out) = &mut output {
                                flush_output(out, true);
                            }
                            #[cfg(not(feature = "hardware-audio"))]
                            {
                                let _ = consumer.discard_all();
                            }
                        }
                    }
                }
                PlaybackCommand::SetVolume(vol) => {
                    let clamped = if vol.is_finite() {
                        vol.clamp(0.0, 1.0)
                    } else {
                        1.0
                    };
                    shared
                        .volume_bits
                        .store(clamped.to_bits(), Ordering::Relaxed);
                    #[cfg(feature = "hardware-audio")]
                    if let Some(out) = &mut output {
                        out.set_volume(clamped);
                    }
                }
                PlaybackCommand::SetReplayGainDb(gain_db) => {
                    let linear = match gain_db {
                        Some(db) => replay_gain_linear(db, None, true),
                        None => 1.0,
                    };
                    shared
                        .replay_gain_bits
                        .store(linear.to_bits(), Ordering::Relaxed);
                    #[cfg(feature = "hardware-audio")]
                    if let Some(out) = &mut output {
                        out.set_replay_gain(linear);
                    }
                }
                PlaybackCommand::SetReplayGain { gain_db, peak } => {
                    let linear = match gain_db {
                        Some(db) => replay_gain_linear(db, peak, true),
                        None => 1.0,
                    };
                    shared
                        .replay_gain_bits
                        .store(linear.to_bits(), Ordering::Relaxed);
                    #[cfg(feature = "hardware-audio")]
                    if let Some(out) = &mut output {
                        out.set_replay_gain(linear);
                    }
                }
                PlaybackCommand::Stop => {
                    decoder = None;
                    decoder_eof = false;
                    pending_start = 0;
                    pending_len = 0;
                    samples_pushed_since_seek = 0;
                    base_position_ms = 0;
                    shared.position_ms.store(0, Ordering::Relaxed);
                    shared.finished.store(false, Ordering::Relaxed);
                    shared.set_state(PlaybackState::Stopped);
                    #[cfg(feature = "hardware-audio")]
                    if let Some(out) = &mut output {
                        out.set_paused(true);
                        flush_output(out, false);
                    }
                    #[cfg(not(feature = "hardware-audio"))]
                    {
                        let _ = consumer.discard_all();
                    }
                }
                PlaybackCommand::Shutdown => break,
            }
            continue;
        }

        // Decode, convert channels, resample (if needed), and push PCM into the ring.
        if decoder_eof {
            // Let the output callback consume the buffered tail before ending.
            if producer.occupied_len() == 0 {
                let duration = shared.duration_ms.load(Ordering::Relaxed);
                if duration > 0 {
                    shared.position_ms.store(duration, Ordering::Relaxed);
                }
                shared.finished.store(true, Ordering::Release);
                shared.completed_count.fetch_add(1, Ordering::Release);
                shared.set_state(PlaybackState::Stopped);
                decoder = None;
                decoder_eof = false;
                pending_start = 0;
                pending_len = 0;
                #[cfg(feature = "hardware-audio")]
                if let Some(out) = &output {
                    out.set_paused(true);
                }
                continue;
            }
            #[cfg(not(feature = "hardware-audio"))]
            {
                let _ = consumer.pop_slice(&mut drain_buf);
                thread::sleep(Duration::from_millis(5));
            }
            #[cfg(feature = "hardware-audio")]
            {
                thread::sleep(Duration::from_millis(4));
            }
            continue;
        }

        if pending_start < pending_len {
            if producer.vacant_len() > 0 {
                let written = producer.push_slice(&resampled_buf[pending_start..pending_len]);
                pending_start += written;
                samples_pushed_since_seek =
                    samples_pushed_since_seek.saturating_add(written as u64);
            }
        } else if let Some(dec) = &mut decoder {
            match dec.read_samples(&mut decode_buf) {
                Ok(0) => {
                    decoder_eof = true;
                }
                Ok(n) => {
                    let aligned = n - (n % source_channels.max(1));
                    if aligned > 0 {
                        convert_channels(
                            &decode_buf[..aligned],
                            source_channels,
                            playback_channels,
                            &mut channel_buf,
                        );
                        resampler.process(&channel_buf, &mut resampled_buf);
                        #[cfg(not(feature = "hardware-audio"))]
                        {
                            let target_rg =
                                f32::from_bits(shared.replay_gain_bits.load(Ordering::Relaxed));
                            let ch = playback_channels.max(1);
                            for frame in resampled_buf.chunks_mut(ch) {
                                let g = rg_smoother.next(target_rg);
                                for sample in frame.iter_mut() {
                                    *sample = flush_denormal((*sample * g).clamp(-1.0, 1.0));
                                }
                            }
                        }
                        pending_start = 0;
                        pending_len = resampled_buf.len();
                        if producer.vacant_len() > 0 {
                            let written = producer.push_slice(&resampled_buf[..pending_len]);
                            pending_start += written;
                            samples_pushed_since_seek =
                                samples_pushed_since_seek.saturating_add(written as u64);
                        }
                    }
                }
                Err(err) => {
                    tracing::error!(error = %err, "audio decode error");
                    shared.set_error(format!("Audio decode failed: {err}"));
                    shared.finished.store(false, Ordering::Relaxed);
                    shared.set_state(PlaybackState::Stopped);
                    decoder = None;
                    decoder_eof = false;
                    pending_start = 0;
                    pending_len = 0;
                    #[cfg(feature = "hardware-audio")]
                    if let Some(out) = &mut output {
                        out.set_paused(true);
                        flush_output(out, false);
                    }
                    #[cfg(not(feature = "hardware-audio"))]
                    {
                        let _ = consumer.discard_all();
                    }
                    continue;
                }
            }
        }

        let active_rate = if cfg!(feature = "hardware-audio") {
            output_sample_rate
        } else {
            sample_rate
        };
        let frames = samples_pushed_since_seek / playback_channels.max(1) as u64;
        let elapsed_ms = frames.saturating_mul(1000) / u64::from(active_rate.max(1));
        shared.position_ms.store(
            base_position_ms.saturating_add(elapsed_ms),
            Ordering::Relaxed,
        );

        #[cfg(not(feature = "hardware-audio"))]
        {
            // Headless sink: drain buffered samples without counting artificial underruns.
            let _ = consumer.pop_slice(&mut drain_buf);
            thread::sleep(Duration::from_millis(5));
        }

        #[cfg(feature = "hardware-audio")]
        {
            if pending_start < pending_len {
                thread::sleep(Duration::from_millis(4));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs::File;
    use std::io::Write;
    use std::path::Path;

    use super::*;

    fn write_test_wav(path: &Path, sample_rate: u32, num_samples: usize) {
        let channels: u16 = 1;
        let bits_per_sample: u16 = 16;
        let byte_rate = sample_rate * u32::from(channels) * u32::from(bits_per_sample) / 8;
        let block_align = channels * bits_per_sample / 8;
        let data_size = (num_samples * 2) as u32;
        let riff_size = 36 + data_size;

        let mut f = File::create(path).expect("create temp wav");
        f.write_all(b"RIFF").unwrap();
        f.write_all(&riff_size.to_le_bytes()).unwrap();
        f.write_all(b"WAVE").unwrap();
        f.write_all(b"fmt ").unwrap();
        f.write_all(&16u32.to_le_bytes()).unwrap();
        f.write_all(&1u16.to_le_bytes()).unwrap();
        f.write_all(&channels.to_le_bytes()).unwrap();
        f.write_all(&sample_rate.to_le_bytes()).unwrap();
        f.write_all(&byte_rate.to_le_bytes()).unwrap();
        f.write_all(&block_align.to_le_bytes()).unwrap();
        f.write_all(&bits_per_sample.to_le_bytes()).unwrap();
        f.write_all(b"data").unwrap();
        f.write_all(&data_size.to_le_bytes()).unwrap();
        for i in 0..num_samples {
            let phase = 2.0 * std::f32::consts::PI * 440.0 * (i as f32 / sample_rate as f32);
            let sample = (phase.sin() * 16_000.0) as i16;
            f.write_all(&sample.to_le_bytes()).unwrap();
        }
    }

    #[test]
    fn channel_conversion_handles_mono_stereo_and_identity() {
        let mut out = Vec::new();

        // Identity (2->2, 1->1, 6->6)
        convert_channels(&[0.25, -0.5, 0.75, 1.0], 2, 2, &mut out);
        assert_eq!(out, vec![0.25, -0.5, 0.75, 1.0]);

        convert_channels(&[0.125, -0.25], 1, 1, &mut out);
        assert_eq!(out, vec![0.125, -0.25]);

        let six = [0.1, 0.2, 0.3, 0.4, 0.5, 0.6];
        convert_channels(&six, 6, 6, &mut out);
        assert_eq!(out, six);

        // Identity with non-finite samples sanitizes NaN/Inf to 0.0
        convert_channels(&[0.25, f32::NAN, f32::INFINITY, -0.5], 2, 2, &mut out);
        assert_eq!(out, vec![0.25, 0.0, 0.0, -0.5]);

        // Mono -> stereo and stereo -> mono
        convert_channels(&[0.5, -0.5], 1, 2, &mut out);
        assert_eq!(out, vec![0.5, 0.5, -0.5, -0.5]);

        convert_channels(&[1.0, -1.0, 0.5, 0.25], 2, 1, &mut out);
        assert_eq!(out, vec![0.0, 0.375]);

        // Quad -> stereo blends FL/BL into L and FR/BR into R (no blind truncation)
        convert_channels(&[0.1, 0.2, 0.3, 0.4], 4, 2, &mut out);
        let quad_w = 1.0 + SURROUND_DOWNMIX_GAIN;
        assert!((out[0] - (0.1 + 0.3 * SURROUND_DOWNMIX_GAIN) / quad_w).abs() < 1.0e-6);
        assert!((out[1] - (0.2 + 0.4 * SURROUND_DOWNMIX_GAIN) / quad_w).abs() < 1.0e-6);
    }

    #[test]
    fn channel_conversion_5_1_to_stereo_is_speaker_aware() {
        let mut out = Vec::new();
        let w = 1.0 + CENTER_DOWNMIX_GAIN + LFE_DOWNMIX_GAIN + SURROUND_DOWNMIX_GAIN;

        // Center only [0, 0, 1.0, 0, 0, 0] mixes equally at 0.7071 weight.
        convert_channels(&[0.0, 0.0, 1.0, 0.0, 0.0, 0.0], 6, 2, &mut out);
        let expected_c = CENTER_DOWNMIX_GAIN / w;
        assert!((out[0] - expected_c).abs() < 1.0e-6);
        assert!((out[1] - expected_c).abs() < 1.0e-6);

        // Surround isolation: BL only affects L; BR only affects R.
        convert_channels(&[0.0, 0.0, 0.0, 0.0, 0.8, 0.0], 6, 2, &mut out);
        assert!((out[0] - (0.8 * SURROUND_DOWNMIX_GAIN) / w).abs() < 1.0e-6);
        assert_eq!(out[1], 0.0);

        // LFE attenuated compared to front left.
        convert_channels(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0], 6, 2, &mut out);
        let lfe_contrib = out[0];
        convert_channels(&[1.0, 0.0, 0.0, 0.0, 0.0, 0.0], 6, 2, &mut out);
        let fl_contrib = out[0];
        assert!(lfe_contrib > 0.0 && lfe_contrib < fl_contrib * 0.5);
    }

    #[test]
    fn channel_conversion_7_1_to_stereo_is_speaker_aware() {
        let mut out = Vec::new();
        let w = 1.0 + CENTER_DOWNMIX_GAIN + LFE_DOWNMIX_GAIN + 2.0 * SURROUND_DOWNMIX_GAIN;

        // [FL, FR, FC, LFE, BL, BR, SL, SR]
        convert_channels(&[0.6, -0.4, 0.5, 0.8, 0.4, -0.2, 0.2, -0.6], 8, 2, &mut out);
        let common = 0.5 * CENTER_DOWNMIX_GAIN + 0.8 * LFE_DOWNMIX_GAIN;
        let expected_l = (0.6 + common + (0.4 + 0.2) * SURROUND_DOWNMIX_GAIN) / w;
        let expected_r = (-0.4 + common + (-0.2 - 0.6) * SURROUND_DOWNMIX_GAIN) / w;
        assert!((out[0] - expected_l).abs() < 1.0e-6);
        assert!((out[1] - expected_r).abs() < 1.0e-6);

        // Side/back right channels do not leak into Left.
        convert_channels(&[0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0], 8, 2, &mut out);
        assert_eq!(out[0], 0.0);
        assert!((out[1] - (2.0 * SURROUND_DOWNMIX_GAIN) / w).abs() < 1.0e-6);
    }

    #[test]
    fn channel_conversion_stereo_to_multichannel_expansion() {
        let mut out = Vec::new();
        convert_channels(&[0.8, -0.4], 2, 6, &mut out);
        assert_eq!(out.len(), 6);
        assert_eq!(out[0], 0.8); // FL
        assert_eq!(out[1], -0.4); // FR
        assert!((out[2] - 0.5 * (0.8 - 0.4) * CENTER_DOWNMIX_GAIN).abs() < 1.0e-6); // FC
        assert_eq!(out[3], 0.0); // LFE kept silent on stereo expansion
        assert!((out[4] - 0.8 * SURROUND_DOWNMIX_GAIN).abs() < 1.0e-6); // BL
        assert!((out[5] - (-0.4 * SURROUND_DOWNMIX_GAIN)).abs() < 1.0e-6); // BR

        convert_channels(&[0.6, 0.2], 2, 8, &mut out);
        assert_eq!(out.len(), 8);
        assert_eq!(out[3], 0.0); // LFE silent
        assert_eq!(out[4], out[6]); // BL == SL
        assert_eq!(out[5], out[7]); // BR == SR
    }

    #[test]
    fn channel_conversion_overflow_guard_prevents_clipping() {
        let mut out = Vec::new();

        // Worst-case full-scale correlated 5.1 & 7.1 inputs must not clip > 1.0.
        convert_channels(&[1.0; 6], 6, 2, &mut out);
        assert!(out
            .iter()
            .all(|&s| s.is_finite() && (-1.0..=1.0).contains(&s)));
        assert!((out[0] - 1.0).abs() < 1.0e-6);

        convert_channels(&[-1.0; 8], 8, 2, &mut out);
        assert!(out
            .iter()
            .all(|&s| s.is_finite() && (-1.0..=1.0).contains(&s)));
        assert!((out[0] + 1.0).abs() < 1.0e-6);

        // Hot overshoot and non-finite inputs are sanitized and clamped.
        convert_channels(
            &[3.5, -4.0, f32::NAN, f32::INFINITY, 2.0, -2.0],
            6,
            2,
            &mut out,
        );
        assert_eq!(out.len(), 2);
        assert!(out
            .iter()
            .all(|&s| s.is_finite() && (-1.0..=1.0).contains(&s)));
    }

    fn wait_for_snapshot(
        player: &PlaybackThread,
        timeout: Duration,
        predicate: impl Fn(&PlaybackSnapshot) -> bool,
    ) -> PlaybackSnapshot {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            let snap = player.snapshot();
            if predicate(&snap) || std::time::Instant::now() >= deadline {
                return snap;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn playback_thread_streams_seeks_pauses_and_stops() {
        let tmp = std::env::temp_dir().join("rustune_player_thread_test.wav");
        write_test_wav(&tmp, 44_100, 44_100); // 1 second

        let player = PlaybackThread::spawn().expect("spawn player thread");
        assert_eq!(player.state(), PlaybackState::Stopped);

        player.send(PlaybackCommand::SetVolume(0.5)).unwrap();
        player.play_file(&tmp).unwrap();

        let snap = wait_for_snapshot(&player, Duration::from_secs(3), |s| {
            s.state == PlaybackState::Playing && s.position_ms > 0
        });
        assert_eq!(snap.state, PlaybackState::Playing);
        assert!(snap.position_ms > 0);
        assert_eq!(snap.volume, 0.5);

        player.send(PlaybackCommand::Pause).unwrap();
        let snap = wait_for_snapshot(&player, Duration::from_secs(2), |s| {
            s.state == PlaybackState::Paused
        });
        assert_eq!(snap.state, PlaybackState::Paused);

        player.send(PlaybackCommand::SeekMs(250)).unwrap();
        let snap = wait_for_snapshot(&player, Duration::from_secs(2), |s| s.position_ms == 250);
        assert_eq!(snap.position_ms, 250);

        player.send(PlaybackCommand::Stop).unwrap();
        let snap = wait_for_snapshot(&player, Duration::from_secs(2), |s| {
            s.state == PlaybackState::Stopped && s.position_ms == 0
        });
        assert_eq!(snap.state, PlaybackState::Stopped);
        assert_eq!(snap.position_ms, 0);

        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn playback_finishes_after_draining_tail() {
        let tmp = std::env::temp_dir().join("rustune_player_eof_test.wav");
        write_test_wav(&tmp, 8_000, 640); // 80ms

        let player = PlaybackThread::spawn().expect("spawn player thread");
        player.play_file(&tmp).unwrap();

        let mut finished = false;
        for _ in 0..200 {
            thread::sleep(Duration::from_millis(10));
            let snap = player.snapshot();
            if snap.finished {
                assert_eq!(snap.state, PlaybackState::Stopped);
                assert!(snap.position_ms >= 80);
                finished = true;
                break;
            }
        }
        assert!(
            finished,
            "playback should finish after draining buffered tail"
        );

        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn missing_file_surfaces_error_in_snapshot() {
        let player = PlaybackThread::spawn().expect("spawn player thread");
        player
            .play_file(std::env::temp_dir().join("rustune_missing_audio_file.flac"))
            .unwrap();

        let mut last_error = None;
        for _ in 0..200 {
            thread::sleep(Duration::from_millis(10));
            let snap = player.snapshot();
            if let Some(err) = snap.last_error {
                assert_eq!(snap.state, PlaybackState::Stopped);
                last_error = Some(err);
                break;
            }
        }
        let err = last_error.expect("missing file should publish an error");
        assert!(
            err.contains("Hardware audio") || err.contains("Could not play track"),
            "unexpected error: {err}"
        );
        assert!(!player.snapshot().finished);
    }

    #[test]
    fn playback_thread_applies_replay_gain_commands() {
        let tmp = std::env::temp_dir().join("rustune_player_replay_gain_test.wav");
        write_test_wav(&tmp, 48_000, 48_000);

        let player = PlaybackThread::spawn().expect("spawn player thread");
        assert_eq!(player.snapshot().replay_gain, 1.0);

        player
            .send(PlaybackCommand::SetReplayGainDb(Some(-6.0)))
            .unwrap();
        player.play_file(&tmp).unwrap();

        let expected_minus_6 = replay_gain_linear(-6.0, None, true);
        let snap = wait_for_snapshot(&player, Duration::from_secs(3), |s| {
            (s.replay_gain - expected_minus_6).abs() < 1.0e-5
        });
        assert!((snap.replay_gain - expected_minus_6).abs() < 1.0e-5);

        player
            .send(PlaybackCommand::SetReplayGain {
                gain_db: Some(6.0),
                peak: Some(0.8),
            })
            .unwrap();
        let clamped_snap = wait_for_snapshot(&player, Duration::from_secs(3), |s| {
            (s.replay_gain - 1.25).abs() < 1.0e-5
        });
        assert!((clamped_snap.replay_gain - 1.25).abs() < 1.0e-5);

        player.send(PlaybackCommand::SetReplayGainDb(None)).unwrap();
        let reset_snap = wait_for_snapshot(&player, Duration::from_secs(3), |s| {
            (s.replay_gain - 1.0).abs() < 1.0e-6
        });
        assert_eq!(reset_snap.replay_gain, 1.0);

        drop(player);
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn stress_rapid_track_switching() {
        let dir = std::env::temp_dir();
        let track_a = dir.join("rustune_stress_switch_a.wav");
        let track_b = dir.join("rustune_stress_switch_b.wav");
        let track_c = dir.join("rustune_stress_switch_c.wav");
        write_test_wav(&track_a, 22_050, 22_050);
        write_test_wav(&track_b, 44_100, 44_100);
        write_test_wav(&track_c, 48_000, 48_000);

        let player = PlaybackThread::spawn().expect("spawn player thread");
        let tracks = [&track_a, &track_b, &track_c];

        // Rapidly switch tracks back-to-back while interleaving volume & ReplayGain updates.
        for i in 0..30 {
            let path = tracks[i % tracks.len()];
            player.play_file(path).unwrap();
            player
                .send(PlaybackCommand::SetVolume(((i % 10) as f32) / 10.0))
                .unwrap();
            player
                .send(PlaybackCommand::SetReplayGainDb(Some(
                    -3.0 + (i % 5) as f32,
                )))
                .unwrap();
        }
        // Final track is track_c (48 kHz) at 0.8 volume.
        player.play_file(&track_c).unwrap();
        player.send(PlaybackCommand::SetVolume(0.8)).unwrap();

        let snap = wait_for_snapshot(&player, Duration::from_secs(3), |s| {
            (s.volume - 0.8).abs() < 1.0e-6
                && (s.last_error.is_some() || s.source_sample_rate == 48_000)
        });
        assert!((snap.volume - 0.8).abs() < 1.0e-6);
        if snap.last_error.is_none() {
            assert_eq!(snap.source_sample_rate, 48_000);
            assert!(matches!(
                snap.state,
                PlaybackState::Playing | PlaybackState::Stopped
            ));
        }

        drop(player);
        for p in [&track_a, &track_b, &track_c] {
            let _ = std::fs::remove_file(p);
        }
    }

    #[test]
    fn stress_rapid_repeated_seeks() {
        let tmp = std::env::temp_dir().join("rustune_stress_seek.wav");
        write_test_wav(&tmp, 44_100, 88_200); // 2 seconds

        let player = PlaybackThread::spawn().expect("spawn player thread");
        player.play_file(&tmp).unwrap();
        let started = wait_for_snapshot(&player, Duration::from_secs(3), |s| {
            s.state == PlaybackState::Playing || s.last_error.is_some()
        });

        for step in 0..40u64 {
            let pos = (step * 43) % 1_600;
            player.send(PlaybackCommand::SeekMs(pos)).unwrap();
        }
        player.send(PlaybackCommand::SeekMs(750)).unwrap();
        player.send(PlaybackCommand::SetVolume(0.65)).unwrap();

        let snap = wait_for_snapshot(&player, Duration::from_secs(3), |s| {
            (s.volume - 0.65).abs() < 1.0e-6
                && (started.last_error.is_some() || s.last_error.is_some() || s.position_ms >= 750)
        });
        assert!((snap.volume - 0.65).abs() < 1.0e-6);
        if snap.last_error.is_none() {
            assert_eq!(snap.state, PlaybackState::Playing);
            assert!(snap.position_ms >= 750);
        }

        drop(player);
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn stress_sample_rate_conversion_changes() {
        // 1. Direct resampler transitions across common sample rates.
        let mut resampler = HermiteResampler::new(48_000, 48_000, 2);
        let mut out = Vec::new();
        for &src_rate in &[22_050u32, 44_100, 48_000, 96_000, 8_000, 48_000] {
            resampler.reset(src_rate, 48_000, 2);
            let frames = (src_rate as usize / 20).max(16);
            let mut input = Vec::with_capacity(frames * 2);
            for i in 0..frames {
                let s =
                    (2.0 * std::f32::consts::PI * 440.0 * i as f32 / src_rate as f32).sin() * 0.75;
                input.push(s);
                input.push(-s);
            }
            resampler.process(&input, &mut out);
            assert!(!out.is_empty());
            assert_eq!(out.len() % 2, 0);
            assert!(out.iter().all(|v| v.is_finite() && v.abs() <= 1.0));
        }

        // 2. PlaybackThread sample-rate switching across 22.05k, 44.1k, 96k, 48k WAVs.
        let dir = std::env::temp_dir();
        let rates = [22_050u32, 44_100, 96_000, 48_000];
        let paths: Vec<PathBuf> = rates
            .iter()
            .map(|r| dir.join(format!("rustune_stress_sr_{r}.wav")))
            .collect();
        for (&rate, path) in rates.iter().zip(&paths) {
            write_test_wav(path, rate, (rate as usize) / 2);
        }

        let player = PlaybackThread::spawn().expect("spawn player thread");
        for (&rate, path) in rates.iter().zip(&paths) {
            player.play_file(path).unwrap();
            let snap = wait_for_snapshot(&player, Duration::from_secs(3), |s| {
                s.last_error.is_some() || s.source_sample_rate == rate
            });
            if snap.last_error.is_none() {
                assert_eq!(snap.source_sample_rate, rate);
                assert_eq!(
                    snap.bit_matched,
                    snap.source_sample_rate == snap.output_sample_rate
                );
            }
        }

        drop(player);
        for path in &paths {
            let _ = std::fs::remove_file(path);
        }
    }

    #[test]
    fn stress_drop_shutdown_under_load_never_deadlocks() {
        let dir = std::env::temp_dir();
        let wav_a = dir.join("rustune_stress_drop_a.wav");
        let wav_b = dir.join("rustune_stress_drop_b.wav");
        write_test_wav(&wav_a, 44_100, 44_100);
        write_test_wav(&wav_b, 48_000, 48_000);

        for cycle in 0..6 {
            let player = PlaybackThread::spawn().expect("spawn player thread");
            for step in 0..25 {
                let path = if step % 2 == 0 { &wav_a } else { &wav_b };
                let _ = player.play_file(path);
                let _ = player.send(PlaybackCommand::SeekMs((step as u64) * 20));
                let _ = player.send(PlaybackCommand::SetVolume(0.5));
                let _ = player.send(PlaybackCommand::SetReplayGainDb(Some(-4.0)));
                if step % 5 == 0 {
                    let _ = player.send(PlaybackCommand::Pause);
                    let _ = player.send(PlaybackCommand::Resume);
                }
            }

            // Drop mid-stream on a helper thread and enforce a strict join deadline
            // so any shutdown deadlock fails immediately.
            let (done_tx, done_rx) = mpsc::channel();
            thread::spawn(move || {
                drop(player);
                let _ = done_tx.send(());
            });
            done_rx
                .recv_timeout(Duration::from_secs(5))
                .unwrap_or_else(|err| {
                    panic!("PlaybackThread::drop() deadlocked or timed out on cycle {cycle}: {err}")
                });
        }

        let _ = std::fs::remove_file(&wav_a);
        let _ = std::fs::remove_file(&wav_b);
    }
}
