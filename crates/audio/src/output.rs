//! Feature-gated (`hardware-audio`) real-time `cpal` audio output stream.
//!
//! Consumes interleaved `f32` PCM samples from [`PcmRingConsumer`] with:
//! - Zero heap allocations and zero mutex locks on the audio data callback path,
//!   and zero `tokio` interaction.
//! - Sample-format dispatch matching the device's actual default/output format
//!   (F32, F64, signed/unsigned integer PCM) instead of assuming `f32`.
//! - Per-sample smoothed perceptual volume taper (instant, click-free drag).
//! - Soft fade-in / fade-out envelope on pause and resume (no pops).
//! - Denormal flush-to-zero hygiene.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{
    Device, FromSample, SampleFormat, SizedSample, Stream, StreamConfig, SupportedStreamConfig,
    I24, U24,
};
use rustune_core::error::{CoreError, CoreResult};

use crate::dsp::{flush_denormal, perceptual_gain, GainSmoother, REPLAY_GAIN_MAX_LINEAR};
use crate::ring::PcmRingConsumer;

/// Smoothing time constant (ms) for click-free volume and pause/resume ramps.
const SMOOTH_RAMP_MS: f32 = 8.0;

/// Stack scratch buffer size for converting `f32` PCM to the device format.
/// Callbacks process data in frame-aligned chunks that fit in this buffer,
/// keeping the real-time path allocation-free.
const SCRATCH_SAMPLES: usize = 1024;

/// Active OS audio output stream draining a lock-free [`PcmRingConsumer`].
pub struct CpalAudioOutput {
    _stream: Stream,
    paused: Arc<AtomicBool>,
    volume_bits: Arc<AtomicU32>,
    replay_gain_bits: Arc<AtomicU32>,
    flush_epoch: Arc<AtomicU64>,
    flush_ack: Arc<AtomicU64>,
    stream_error: Arc<Mutex<Option<String>>>,
    pub sample_rate: u32,
    pub channels: usize,
}

impl CpalAudioOutput {
    /// Opens the default output device and starts streaming from `consumer`.
    pub fn start(consumer: PcmRingConsumer, initial_volume: f32) -> CoreResult<Self> {
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or_else(|| CoreError::AudioError("no default audio output device".to_string()))?;

        let supported = select_output_config(&device)?;

        let sample_rate = supported.sample_rate().max(1);
        let channels = usize::from(supported.channels()).max(1);
        let sample_format = supported.sample_format();
        let config: StreamConfig = supported.into();

        if channels > SCRATCH_SAMPLES {
            return Err(CoreError::AudioError(format!(
                "output device reports {channels} channels, which exceeds the {SCRATCH_SAMPLES}-sample callback scratch buffer"
            )));
        }

        let paused = Arc::new(AtomicBool::new(false));
        let flush_epoch = Arc::new(AtomicU64::new(0));
        let flush_ack = Arc::new(AtomicU64::new(0));
        let initial_vol = if initial_volume.is_finite() {
            initial_volume.clamp(0.0, 1.0)
        } else {
            1.0
        };
        let volume_bits = Arc::new(AtomicU32::new(initial_vol.to_bits()));
        let replay_gain_bits = Arc::new(AtomicU32::new(1.0f32.to_bits()));
        let stream_error = Arc::new(Mutex::new(None));

        let shared = StreamShared {
            paused: &paused,
            volume_bits: &volume_bits,
            replay_gain_bits: &replay_gain_bits,
            flush_epoch: &flush_epoch,
            flush_ack: &flush_ack,
            stream_error: &stream_error,
            initial_volume: initial_vol,
        };

        let stream = match sample_format {
            SampleFormat::F32 => build_typed_stream::<f32>(&device, &config, consumer, shared)?,
            SampleFormat::F64 => build_typed_stream::<f64>(&device, &config, consumer, shared)?,
            SampleFormat::I8 => build_typed_stream::<i8>(&device, &config, consumer, shared)?,
            SampleFormat::I16 => build_typed_stream::<i16>(&device, &config, consumer, shared)?,
            SampleFormat::I24 => build_typed_stream::<I24>(&device, &config, consumer, shared)?,
            SampleFormat::I32 => build_typed_stream::<i32>(&device, &config, consumer, shared)?,
            SampleFormat::I64 => build_typed_stream::<i64>(&device, &config, consumer, shared)?,
            SampleFormat::U8 => build_typed_stream::<u8>(&device, &config, consumer, shared)?,
            SampleFormat::U16 => build_typed_stream::<u16>(&device, &config, consumer, shared)?,
            SampleFormat::U24 => build_typed_stream::<U24>(&device, &config, consumer, shared)?,
            SampleFormat::U32 => build_typed_stream::<u32>(&device, &config, consumer, shared)?,
            SampleFormat::U64 => build_typed_stream::<u64>(&device, &config, consumer, shared)?,
            other => {
                return Err(CoreError::AudioError(format!(
                    "unsupported output sample format: {other}"
                )));
            }
        };

        stream
            .play()
            .map_err(|e| CoreError::AudioError(format!("failed to start output stream: {e}")))?;

        Ok(Self {
            _stream: stream,
            paused,
            volume_bits,
            replay_gain_bits,
            flush_epoch,
            flush_ack,
            stream_error,
            sample_rate,
            channels,
        })
    }

    /// Signals the OS audio callback to immediately discard stale buffered PCM
    /// on the next callback cycle (lock-free, zero latency).
    ///
    /// Returns the new flush epoch, which can be passed to [`Self::wait_for_flush`]
    /// before the decoder starts pushing fresh samples.
    pub fn request_flush(&self) -> u64 {
        self.flush_epoch.fetch_add(1, Ordering::AcqRel) + 1
    }

    /// Waits until the audio callback has acknowledged `epoch`.
    ///
    /// Waiting before decoding a new track or seek target prevents the callback
    /// from discarding freshly pushed PCM along with stale pre-flush samples.
    /// Returns `false` if the callback did not acknowledge within `timeout`.
    pub fn wait_for_flush(&self, epoch: u64, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while self.flush_ack.load(Ordering::Acquire) < epoch {
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        true
    }

    /// Pauses or resumes audio output with a click-free fade ramp.
    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Relaxed);
    }

    /// Updates the target UI volume `[0.0, 1.0]` applied with per-sample smoothing
    /// directly inside the real-time audio callback (zero ring-buffer lag).
    pub fn set_volume(&self, volume: f32) {
        let clamped = if volume.is_finite() {
            volume.clamp(0.0, 1.0)
        } else {
            1.0
        };
        self.volume_bits.store(clamped.to_bits(), Ordering::Relaxed);
    }

    /// Updates the target linear ReplayGain scalar applied lock-free and
    /// smoothed inside the real-time audio callback.
    pub fn set_replay_gain(&self, linear_gain: f32) {
        let sanitized = if linear_gain.is_finite() && linear_gain >= 0.0 {
            linear_gain.min(REPLAY_GAIN_MAX_LINEAR)
        } else {
            1.0
        };
        self.replay_gain_bits
            .store(sanitized.to_bits(), Ordering::Relaxed);
    }

    /// Takes the most recent runtime stream error reported by `cpal`, if any.
    pub fn take_stream_error(&self) -> Option<String> {
        let mut slot = self
            .stream_error
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        slot.take()
    }
}

/// Chooses the device's default PCM output configuration, falling back to the
/// best supported non-DSD format when the backend cannot report a default.
fn select_output_config(device: &Device) -> CoreResult<SupportedStreamConfig> {
    if let Ok(config) = device.default_output_config() {
        if !config.sample_format().is_dsd() {
            return Ok(config);
        }
    }

    let best = device
        .supported_output_configs()
        .map_err(|e| CoreError::AudioError(format!("failed to query output configs: {e}")))?
        .filter(|range| !range.sample_format().is_dsd())
        .max_by(|a, b| a.cmp_default_heuristics(b))
        .ok_or_else(|| {
            CoreError::AudioError("no supported PCM output configuration found".to_string())
        })?;

    Ok(best
        .try_with_standard_sample_rate()
        .unwrap_or_else(|| best.with_max_sample_rate()))
}

#[derive(Clone, Copy)]
struct StreamShared<'a> {
    paused: &'a Arc<AtomicBool>,
    volume_bits: &'a Arc<AtomicU32>,
    replay_gain_bits: &'a Arc<AtomicU32>,
    flush_epoch: &'a Arc<AtomicU64>,
    flush_ack: &'a Arc<AtomicU64>,
    stream_error: &'a Arc<Mutex<Option<String>>>,
    initial_volume: f32,
}

/// Processes a single frame-aligned audio callback chunk without allocating.
#[inline]
fn process_callback_chunk<T: SizedSample + FromSample<f32>>(
    consumer: &mut PcmRingConsumer,
    gain_smoother: &mut GainSmoother,
    target_gain: f32,
    channels: usize,
    scratch: &mut [f32; SCRATCH_SAMPLES],
    chunk: &mut [T],
) {
    let pcm = &mut scratch[..chunk.len()];
    consumer.pop_slice(pcm);

    for frame in pcm.chunks_mut(channels.max(1)) {
        let g = gain_smoother.next(target_gain);
        for sample in frame.iter_mut() {
            *sample = flush_denormal((*sample * g).clamp(-1.0, 1.0));
        }
    }

    for (dst, src) in chunk.iter_mut().zip(pcm.iter()) {
        *dst = T::from_sample(*src);
    }
}

fn build_typed_stream<T>(
    device: &Device,
    config: &StreamConfig,
    mut consumer: PcmRingConsumer,
    shared: StreamShared<'_>,
) -> CoreResult<Stream>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = usize::from(config.channels).max(1);
    let sample_rate = config.sample_rate.max(1);
    let frames_per_chunk = (SCRATCH_SAMPLES / channels).max(1);
    let chunk_samples = frames_per_chunk * channels;

    let paused_cb = Arc::clone(shared.paused);
    let volume_cb = Arc::clone(shared.volume_bits);
    let replay_gain_cb = Arc::clone(shared.replay_gain_bits);
    let flush_cb = Arc::clone(shared.flush_epoch);
    let flush_ack_cb = Arc::clone(shared.flush_ack);
    let stream_error_cb = Arc::clone(shared.stream_error);
    let mut seen_epoch = 0u64;
    let mut gain_smoother = GainSmoother::new(
        perceptual_gain(shared.initial_volume),
        sample_rate,
        SMOOTH_RAMP_MS,
    );
    let mut scratch = [0.0f32; SCRATCH_SAMPLES];

    device
        .build_output_stream::<T, _, _>(
            *config,
            move |data: &mut [T], _| {
                // Instant lock-free flush when the user seeks or switches tracks.
                let epoch = flush_cb.load(Ordering::Acquire);
                if epoch != seen_epoch {
                    seen_epoch = epoch;
                    let _ = consumer.discard_all();
                    flush_ack_cb.store(epoch, Ordering::Release);
                    // Reset smoother to 0 for a tiny click-free fade-in on the new position.
                    gain_smoother = GainSmoother::new(0.0, sample_rate, SMOOTH_RAMP_MS);
                }

                let is_paused = paused_cb.load(Ordering::Relaxed);
                let target_vol = f32::from_bits(volume_cb.load(Ordering::Relaxed));
                let target_rg = f32::from_bits(replay_gain_cb.load(Ordering::Relaxed));
                let target_gain = if is_paused {
                    0.0
                } else {
                    perceptual_gain(target_vol) * target_rg
                };

                if is_paused && gain_smoother.current() < 1.0e-5 {
                    for sample in data.iter_mut() {
                        *sample = T::from_sample(0.0f32);
                    }
                    return;
                }

                // Process in frame-aligned chunks so channel mapping and ramp
                // advancement stay phase-locked without heap allocation.
                for chunk in data.chunks_mut(chunk_samples) {
                    process_callback_chunk(
                        &mut consumer,
                        &mut gain_smoother,
                        target_gain,
                        channels,
                        &mut scratch,
                        chunk,
                    );
                }
            },
            move |err| {
                tracing::error!(error = %err, "cpal output stream error");
                let mut slot = stream_error_cb
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                *slot = Some(err.to_string());
            },
            None,
        )
        .map_err(|e| CoreError::AudioError(format!("failed to build output stream: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::replay_gain_linear;
    use crate::ring::split_pcm_ring;

    #[test]
    fn callback_chunk_applies_smoothed_replay_gain_and_clamps_overflow() {
        let (mut prod, mut cons, _metrics) = split_pcm_ring(64);
        let input = [0.8_f32, -0.8, 0.9, -0.9, 1.0, -1.0, 0.5, -0.5];
        assert_eq!(prod.push_slice(&input), input.len());

        let mut smoother = GainSmoother::new(1.0, 48_000, SMOOTH_RAMP_MS);
        let target_gain = perceptual_gain(1.0) * replay_gain_linear(6.0, None, true);
        let mut scratch = [0.0_f32; SCRATCH_SAMPLES];
        let mut out = [0.0_f32; 8];

        process_callback_chunk(
            &mut cons,
            &mut smoother,
            target_gain,
            2,
            &mut scratch,
            &mut out,
        );

        // Gain ramps upward smoothly without exceeding [-1.0, 1.0].
        assert!(out[0] > 0.8);
        assert!(out
            .iter()
            .all(|s| s.is_finite() && (-1.0..=1.0).contains(s)));
        assert_eq!(out[4], 1.0);
        assert_eq!(out[5], -1.0);
    }
}
