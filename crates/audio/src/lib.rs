//! `musictify-audio` — lock-free PCM ring buffer, queue manager, and
//! headless-safe audio engine.
//!
//! Strictly isolated from `tokio` and `musictify-ui`.

pub mod engine;
pub mod queue;
pub mod ring;

pub use engine::{AudioCommand, AudioEngine, AudioFormat, PlaybackState};
pub use queue::QueueManager;
pub use ring::{split_pcm_ring, PcmRingConsumer, PcmRingMetrics, PcmRingProducer, PcmRingStats};
