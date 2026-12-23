//! Feature-gated (`hardware-audio`) real-time `cpal` audio output stream.
//!
//! Consumes interleaved `f32` PCM samples from [`PcmRingConsumer`] with zero
//! heap allocations, zero mutex locks, and zero `tokio` interaction inside the
//! OS audio callback.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Stream, StreamConfig};
use rustune_core::error::{CoreError, CoreResult};

use crate::ring::PcmRingConsumer;

/// Active OS audio output stream draining a lock-free [`PcmRingConsumer`].
pub struct CpalAudioOutput {
    _stream: Stream,
    paused: Arc<AtomicBool>,
    pub sample_rate: u32,
    pub channels: usize,
}

impl CpalAudioOutput {
    /// Opens the default output device and starts streaming from `consumer`.
    pub fn start(mut consumer: PcmRingConsumer) -> CoreResult<Self> {
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or_else(|| CoreError::AudioError("no default audio output device".to_string()))?;

        let supported = device
            .default_output_config()
            .map_err(|e| CoreError::AudioError(format!("failed to query output config: {e}")))?;

        let sample_rate = supported.sample_rate().0;
        let channels = usize::from(supported.channels());
        let config: StreamConfig = supported.into();
        let paused = Arc::new(AtomicBool::new(false));
        let paused_cb = Arc::clone(&paused);

        let stream = device
            .build_output_stream(
                &config,
                move |data: &mut [f32], _| {
                    if paused_cb.load(Ordering::Relaxed) {
                        data.fill(0.0);
                        return;
                    }
                    // Zero-allocation pull; underruns are zero-filled and counted atomically.
                    consumer.pop_slice(data);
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
            sample_rate,
            channels,
        })
    }

    /// Pauses or resumes audio output without closing the OS stream.
    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Relaxed);
    }
}
