//! `rustune-audio` — lock-free PCM ring buffer, `symphonia` decoder,
//! dedicated playback thread, queue manager, and headless-safe engine.
//!
//! Strictly isolated from `tokio` and `rustune-ui`.

pub mod decoder;
pub mod dsp;
pub mod engine;
#[cfg(feature = "hardware-audio")]
pub mod output;
pub mod player;
pub mod queue;
pub mod ring;

pub use decoder::{DecodedTrackInfo, SymphoniaDecoder};
pub use dsp::{
    flush_denormal, perceptual_gain, replay_gain_linear, GainSmoother, HermiteResampler,
    REPLAY_GAIN_MAX_DB, REPLAY_GAIN_MIN_DB,
};
pub use engine::{AudioCommand, AudioEngine, AudioFormat, PlaybackState};
#[cfg(feature = "hardware-audio")]
pub use output::CpalAudioOutput;
pub use player::{
    PlaybackCommand, PlaybackSnapshot, PlaybackThread, DEFAULT_RING_CAPACITY_SAMPLES,
};
pub use queue::QueueManager;
pub use ring::{split_pcm_ring, PcmRingConsumer, PcmRingMetrics, PcmRingProducer, PcmRingStats};
