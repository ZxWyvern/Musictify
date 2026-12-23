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
use crate::dsp::HermiteResampler;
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

/// Converts frame-aligned interleaved PCM between channel layouts.
///
/// Mono is duplicated to all output channels, stereo downmixed from mono by
/// averaging, multi-channel streams are truncated or repeated cyclically to
/// match the device layout, and incomplete trailing frames are dropped.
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
    output.reserve(frames * dst);

    if src == dst {
        output.extend_from_slice(frame_samples);
        return;
    }

    for frame in frame_samples.chunks_exact(src) {
        if dst == 1 {
            let sum: f32 = frame.iter().sum();
            output.push(sum / src as f32);
        } else if src == 1 {
            for _ in 0..dst {
                output.push(frame[0]);
            }
        } else {
            for channel in 0..dst {
                output.push(frame[channel % src]);
            }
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
        let cmd_opt = if is_playing && active {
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
            // jumps straight to the user's latest choice with zero stacked lag.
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
                            break;
                        }
                        other => {
                            cmd = other;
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
                samples_pushed_since_seek += written as u64;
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
                        pending_start = 0;
                        pending_len = resampled_buf.len();
                        if producer.vacant_len() > 0 {
                            let written = producer.push_slice(&resampled_buf[..pending_len]);
                            pending_start += written;
                            samples_pushed_since_seek += written as u64;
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

        convert_channels(&[0.25, -0.5, 0.75, 1.0], 2, 2, &mut out);
        assert_eq!(out, vec![0.25, -0.5, 0.75, 1.0]);

        convert_channels(&[0.5, -0.5], 1, 2, &mut out);
        assert_eq!(out, vec![0.5, 0.5, -0.5, -0.5]);

        convert_channels(&[1.0, -1.0, 0.5, 0.25], 2, 1, &mut out);
        assert_eq!(out, vec![0.0, 0.375]);

        convert_channels(&[0.1, 0.2, 0.3, 0.4], 4, 2, &mut out);
        assert_eq!(out, vec![0.1, 0.2]);
    }

    #[test]
    fn playback_thread_streams_seeks_pauses_and_stops() {
        let tmp = std::env::temp_dir().join("rustune_player_thread_test.wav");
        write_test_wav(&tmp, 44_100, 44_100); // 1 second

        let player = PlaybackThread::spawn().expect("spawn player thread");
        assert_eq!(player.state(), PlaybackState::Stopped);

        player.send(PlaybackCommand::SetVolume(0.5)).unwrap();
        player.play_file(&tmp).unwrap();

        thread::sleep(Duration::from_millis(60));
        let snap = player.snapshot();
        assert_eq!(snap.state, PlaybackState::Playing);
        assert!(snap.position_ms > 0);
        assert_eq!(snap.volume, 0.5);

        player.send(PlaybackCommand::Pause).unwrap();
        thread::sleep(Duration::from_millis(30));
        assert_eq!(player.state(), PlaybackState::Paused);

        player.send(PlaybackCommand::SeekMs(250)).unwrap();
        thread::sleep(Duration::from_millis(30));
        assert_eq!(player.snapshot().position_ms, 250);

        player.send(PlaybackCommand::Stop).unwrap();
        thread::sleep(Duration::from_millis(30));
        assert_eq!(player.state(), PlaybackState::Stopped);
        assert_eq!(player.snapshot().position_ms, 0);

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
}
