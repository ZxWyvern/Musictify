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
use std::sync::Arc;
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

/// Lock-free telemetry snapshot published by the playback thread.
#[derive(Debug, Clone, Copy, PartialEq)]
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

    fn snapshot(&self) -> PlaybackSnapshot {
        let state = match self.state.load(Ordering::Relaxed) {
            STATE_PLAYING => PlaybackState::Playing,
            STATE_PAUSED => PlaybackState::Paused,
            _ => PlaybackState::Stopped,
        };
        let src_sr = self.source_sample_rate.load(Ordering::Relaxed);
        let out_sr = self.output_sample_rate.load(Ordering::Relaxed);
        PlaybackSnapshot {
            state,
            position_ms: self.position_ms.load(Ordering::Relaxed),
            duration_ms: self.duration_ms.load(Ordering::Relaxed),
            volume: f32::from_bits(self.volume_bits.load(Ordering::Relaxed)),
            underruns: self.ring_metrics.underruns(),
            finished: self.finished.load(Ordering::Relaxed),
            hardware_audio: cfg!(feature = "hardware-audio"),
            source_sample_rate: src_sr,
            output_sample_rate: out_sr,
            channels: self.channels.load(Ordering::Relaxed),
            bit_matched: src_sr > 0 && src_sr == out_sr,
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

    /// Returns a lock-free point-in-time snapshot of playback state and telemetry.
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
        Ok(out) => Some(out),
        Err(err) => {
            tracing::warn!(error = %err, "hardware audio unavailable; falling back to stopped");
            None
        }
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
    let mut decode_buf = vec![0.0f32; DECODE_CHUNK_SAMPLES];
    let mut resampled_buf = Vec::<f32>::with_capacity(DECODE_CHUNK_SAMPLES * 2);
    let mut resampler =
        HermiteResampler::new(output_sample_rate, output_sample_rate, output_channels);
    let mut pending_start = 0usize;
    let mut pending_len = 0usize;
    let mut samples_pushed_since_seek = 0u64;
    let mut base_position_ms = 0u64;
    let mut sample_rate = output_sample_rate;
    let mut channels = output_channels;

    #[cfg(not(feature = "hardware-audio"))]
    let mut drain_buf = vec![0.0f32; DECODE_CHUNK_SAMPLES];

    loop {
        let is_playing = shared.state.load(Ordering::Relaxed) == STATE_PLAYING;
        let cmd_opt = if is_playing && decoder.is_some() {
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
                PlaybackCommand::LoadAndPlay(path) => match SymphoniaDecoder::open(&path) {
                    Ok(dec) => {
                        let info = dec.info();
                        sample_rate = info.sample_rate.max(1);
                        channels = info.channels.max(1);
                        let target_sr = if cfg!(feature = "hardware-audio") {
                            output_sample_rate
                        } else {
                            sample_rate
                        };
                        resampler.reset(sample_rate, target_sr, channels);
                        shared
                            .source_sample_rate
                            .store(sample_rate, Ordering::Relaxed);
                        shared
                            .channels
                            .store(channels.min(u8::MAX as usize) as u8, Ordering::Relaxed);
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
                        shared.set_state(PlaybackState::Playing);
                        #[cfg(feature = "hardware-audio")]
                        if let Some(out) = &mut output {
                            out.request_flush();
                            out.set_paused(false);
                        }
                        #[cfg(not(feature = "hardware-audio"))]
                        {
                            let _ = consumer.discard_all();
                        }
                    }
                    Err(err) => {
                        tracing::error!(error = %err, path = %path.display(), "failed to open audio track");
                        decoder = None;
                        shared.set_state(PlaybackState::Stopped);
                    }
                },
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
                    if decoder.is_some() {
                        shared.finished.store(false, Ordering::Relaxed);
                        shared.set_state(PlaybackState::Playing);
                        #[cfg(feature = "hardware-audio")]
                        if let Some(out) = &mut output {
                            out.request_flush();
                            out.set_paused(false);
                        }
                        #[cfg(not(feature = "hardware-audio"))]
                        {
                            let _ = consumer.discard_all();
                        }
                    }
                }
                PlaybackCommand::SeekMs(pos_ms) => {
                    if let Some(dec) = &mut decoder {
                        if let Err(err) = dec.seek_ms(pos_ms) {
                            tracing::warn!(error = %err, pos_ms, "seek failed");
                        } else {
                            let target_sr = if cfg!(feature = "hardware-audio") {
                                output_sample_rate
                            } else {
                                sample_rate
                            };
                            resampler.reset(sample_rate, target_sr, channels);
                            pending_start = 0;
                            pending_len = 0;
                            samples_pushed_since_seek = 0;
                            base_position_ms = pos_ms;
                            shared.position_ms.store(pos_ms, Ordering::Relaxed);
                            shared.finished.store(false, Ordering::Relaxed);
                            #[cfg(feature = "hardware-audio")]
                            if let Some(out) = &mut output {
                                out.request_flush();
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
                        out.request_flush();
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

        // Decode, resample (if needed), and push PCM into the lock-free ring buffer.
        if pending_start < pending_len {
            let written = producer.push_slice(&resampled_buf[pending_start..pending_len]);
            pending_start += written;
            samples_pushed_since_seek += written as u64;
        } else if let Some(dec) = &mut decoder {
            match dec.read_samples(&mut decode_buf) {
                Ok(0) => {
                    shared.finished.store(true, Ordering::Relaxed);
                    shared.set_state(PlaybackState::Stopped);
                    decoder = None;
                    #[cfg(feature = "hardware-audio")]
                    if let Some(out) = &mut output {
                        out.set_paused(true);
                        out.request_flush();
                    }
                    #[cfg(not(feature = "hardware-audio"))]
                    {
                        let _ = consumer.discard_all();
                    }
                    continue;
                }
                Ok(n) => {
                    // Resample via 4-point cubic Hermite when track rate != DAC rate.
                    // Volume smoothing & click-free fades run inside CpalAudioOutput callback.
                    resampler.process(&decode_buf[..n], &mut resampled_buf);
                    pending_start = 0;
                    pending_len = resampled_buf.len();
                    let written = producer.push_slice(&resampled_buf[..pending_len]);
                    pending_start += written;
                    samples_pushed_since_seek += written as u64;
                }
                Err(err) => {
                    tracing::error!(error = %err, "audio decode error");
                    shared.set_state(PlaybackState::Stopped);
                    decoder = None;
                    continue;
                }
            }
        }

        let active_rate = if cfg!(feature = "hardware-audio") {
            output_sample_rate
        } else {
            sample_rate
        };
        let frames = samples_pushed_since_seek / channels as u64;
        let elapsed_ms = frames.saturating_mul(1000) / u64::from(active_rate);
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
}
