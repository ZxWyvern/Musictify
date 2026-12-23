//! Feature-gated (`hardware-audio`) real-time `cpal` audio output stream.
//!
//! Consumes interleaved `f32` PCM samples from [`PcmRingConsumer`] with:
//! - Zero heap allocations, zero mutex locks, and zero `tokio` interaction.
//! - Per-sample smoothed perceptual volume taper (instant, click-free drag).
//! - Soft fade-in / fade-out envelope on pause and resume (no pops).
//! - Denormal flush-to-zero hygiene.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Stream, StreamConfig};
use rustune_core::error::{CoreError, CoreResult};

use crate::dsp::{flush_denormal, perceptual_gain, GainSmoother};
use crate::ring::PcmRingConsumer;

/// Smoothing time constant (ms) for click-free volume and pause/resume ramps.
const SMOOTH_RAMP_MS: f32 = 8.0;

/// Active OS audio output stream draining a lock-free [`PcmRingConsumer`].
pub struct CpalAudioOutput {
    _stream: Stream,
    paused: Arc<AtomicBool>,
    volume_bits: Arc<AtomicU32>,
    flush_epoch: Arc<std::sync::atomic::AtomicU64>,
    pub sample_rate: u32,
    pub channels: usize,
}

impl CpalAudioOutput {
    /// Opens the default output device and starts streaming from `consumer`.
    pub fn start(mut consumer: PcmRingConsumer, initial_volume: f32) -> CoreResult<Self> {
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or_else(|| CoreError::AudioError("no default audio output device".to_string()))?;

        let supported = device
            .default_output_config()
            .map_err(|e| CoreError::AudioError(format!("failed to query output config: {e}")))?;

        let sample_rate = supported.sample_rate();
        let channels = usize::from(supported.channels()).max(1);
        let config: StreamConfig = supported.into();
        let paused = Arc::new(AtomicBool::new(false));
        let paused_cb = Arc::clone(&paused);

        let flush_epoch = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let flush_cb = Arc::clone(&flush_epoch);
        let mut seen_epoch = 0u64;

        let initial_vol = if initial_volume.is_finite() {
            initial_volume.clamp(0.0, 1.0)
        } else {
            1.0
        };
        let volume_bits = Arc::new(AtomicU32::new(initial_vol.to_bits()));
        let volume_cb = Arc::clone(&volume_bits);

        let mut gain_smoother =
            GainSmoother::new(perceptual_gain(initial_vol), sample_rate, SMOOTH_RAMP_MS);

        let stream = device
            .build_output_stream(
                config,
                move |data: &mut [f32], _| {
                    // Instant lock-free flush when the user seeks or switches tracks.
                    let epoch = flush_cb.load(Ordering::Acquire);
                    if epoch != seen_epoch {
                        seen_epoch = epoch;
                        let _ = consumer.discard_all();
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
                        data.fill(0.0);
                        return;
                    }

                    // Zero-allocation pull; underruns are zero-filled and counted atomically.
                    consumer.pop_slice(data);

                    // Advance gain smoother once per frame so L/R channels stay phase-locked.
                    for frame in data.chunks_mut(channels) {
                        let g = gain_smoother.next(target_gain);
                        for sample in frame.iter_mut() {
                            *sample = flush_denormal(*sample * g);
                        }
                    }
                },
                |err| {
                    tracing::error!(error = %err, "cpal output stream error");
                },
                None,
            )
            .map_err(|e| CoreError::AudioError(format!("failed to build output stream: {e}")))?;

        stream
            .play()
            .map_err(|e| CoreError::AudioError(format!("failed to start output stream: {e}")))?;

        Ok(Self {
            _stream: stream,
            paused,
            volume_bits,
            flush_epoch,
            sample_rate,
            channels,
        })
    }

    /// Signals the OS audio callback to immediately discard stale buffered PCM
    /// on the next callback cycle (lock-free, zero latency).
    pub fn request_flush(&self) {
        self.flush_epoch.fetch_add(1, Ordering::Release);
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
}
