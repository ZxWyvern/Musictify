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

use crate::dsp::{flush_denormal, perceptual_gain, GainSmoother};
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
        let stream_error = Arc::new(Mutex::new(None));

        let stream = match sample_format {
            SampleFormat::F32 => build_typed_stream::<f32>(
                &device,
                &config,
                consumer,
                &paused,
                &volume_bits,
                &flush_epoch,
                &flush_ack,
                &stream_error,
                initial_vol,
            )?,
            SampleFormat::F64 => build_typed_stream::<f64>(
                &device,
                &config,
                consumer,
                &paused,
                &volume_bits,
                &flush_epoch,
                &flush_ack,
                &stream_error,
                initial_vol,
            )?,
            SampleFormat::I8 => build_typed_stream::<i8>(
                &device,
                &config,
                consumer,
                &paused,
                &volume_bits,
                &flush_epoch,
                &flush_ack,
                &stream_error,
                initial_vol,
            )?,
            SampleFormat::I16 => build_typed_stream::<i16>(
                &device,
                &config,
                consumer,
                &paused,
                &volume_bits,
                &flush_epoch,
                &flush_ack,
                &stream_error,
                initial_vol,
            )?,
            SampleFormat::I24 => build_typed_stream::<I24>(
                &device,
                &config,
                consumer,
                &paused,
                &volume_bits,
                &flush_epoch,
                &flush_ack,
                &stream_error,
                initial_vol,
            )?,
            SampleFormat::I32 => build_typed_stream::<i32>(
                &device,
                &config,
                consumer,
                &paused,
                &volume_bits,
                &flush_epoch,
                &flush_ack,
                &stream_error,
                initial_vol,
            )?,
            SampleFormat::I64 => build_typed_stream::<i64>(
                &device,
                &config,
                consumer,
                &paused,
                &volume_bits,
                &flush_epoch,
                &flush_ack,
                &stream_error,
                initial_vol,
            )?,
            SampleFormat::U8 => build_typed_stream::<u8>(
                &device,
                &config,
                consumer,
                &paused,
                &volume_bits,
                &flush_epoch,
                &flush_ack,
                &stream_error,
                initial_vol,
            )?,
            SampleFormat::U16 => build_typed_stream::<u16>(
                &device,
                &config,
                consumer,
                &paused,
                &volume_bits,
                &flush_epoch,
                &flush_ack,
                &stream_error,
                initial_vol,
            )?,
            SampleFormat::U24 => build_typed_stream::<U24>(
                &device,
                &config,
                consumer,
                &paused,
                &volume_bits,
                &flush_epoch,
                &flush_ack,
                &stream_error,
                initial_vol,
            )?,
            SampleFormat::U32 => build_typed_stream::<u32>(
                &device,
                &config,
                consumer,
                &paused,
                &volume_bits,
                &flush_epoch,
                &flush_ack,
                &stream_error,
                initial_vol,
            )?,
            SampleFormat::U64 => build_typed_stream::<u64>(
                &device,
                &config,
                consumer,
                &paused,
                &volume_bits,
                &flush_epoch,
                &flush_ack,
                &stream_error,
                initial_vol,
            )?,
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

#[allow(clippy::too_many_arguments)]
fn build_typed_stream<T>(
    device: &Device,
    config: &StreamConfig,
    mut consumer: PcmRingConsumer,
    paused: &Arc<AtomicBool>,
    volume_bits: &Arc<AtomicU32>,
    flush_epoch: &Arc<AtomicU64>,
    flush_ack: &Arc<AtomicU64>,
    stream_error: &Arc<Mutex<Option<String>>>,
    initial_volume: f32,
) -> CoreResult<Stream>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = usize::from(config.channels).max(1);
    let sample_rate = config.sample_rate.max(1);
    let frames_per_chunk = (SCRATCH_SAMPLES / channels).max(1);
    let chunk_samples = frames_per_chunk * channels;

    let paused_cb = Arc::clone(paused);
    let volume_cb = Arc::clone(volume_bits);
    let flush_cb = Arc::clone(flush_epoch);
    let flush_ack_cb = Arc::clone(flush_ack);
    let stream_error_cb = Arc::clone(stream_error);
    let mut seen_epoch = 0u64;
    let mut gain_smoother =
        GainSmoother::new(perceptual_gain(initial_volume), sample_rate, SMOOTH_RAMP_MS);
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
                let target_gain = if is_paused {
                    0.0
                } else {
                    perceptual_gain(target_vol)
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
                    let pcm = &mut scratch[..chunk.len()];
                    consumer.pop_slice(pcm);

                    for frame in pcm.chunks_mut(channels) {
                        let g = gain_smoother.next(target_gain);
                        for sample in frame.iter_mut() {
                            *sample = flush_denormal(*sample * g);
                        }
                    }

                    for (dst, src) in chunk.iter_mut().zip(pcm.iter()) {
                        *dst = T::from_sample(*src);
                    }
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
