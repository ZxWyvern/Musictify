//! Lock-free SPSC PCM sample ring buffer wrapper over `ringbuf::HeapRb<f32>`.
//!
//! Designed for strict audio-thread isolation: push/pop paths perform zero heap
//! allocations and never block or acquire mutexes. Underrun and overrun counts
//! are tracked via relaxed atomics so the UI or telemetry layer can verify
//! `stutter = 0` without contending with the audio callback.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use ringbuf::traits::{Consumer, Observer, Producer, Split};
use ringbuf::{HeapCons, HeapProd, HeapRb};

/// Snapshot of PCM ring buffer throughput and glitch counters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PcmRingStats {
    pub capacity: usize,
    pub pushed_samples: u64,
    pub popped_samples: u64,
    pub overruns: u64,
    pub underruns: u64,
}

impl PcmRingStats {
    /// Returns `true` when zero underruns have been observed.
    pub fn is_glitch_free(&self) -> bool {
        self.underruns == 0
    }
}

/// Shared, lock-free metrics handle readable from any thread.
#[derive(Debug, Clone)]
pub struct PcmRingMetrics {
    capacity: usize,
    pushed: Arc<AtomicU64>,
    popped: Arc<AtomicU64>,
    overruns: Arc<AtomicU64>,
    underruns: Arc<AtomicU64>,
}

impl PcmRingMetrics {
    fn new(capacity: usize) -> Self {
        Self {
            capacity,
            pushed: Arc::new(AtomicU64::new(0)),
            popped: Arc::new(AtomicU64::new(0)),
            overruns: Arc::new(AtomicU64::new(0)),
            underruns: Arc::new(AtomicU64::new(0)),
        }
    }

    /// Reads a point-in-time snapshot of buffer metrics.
    pub fn snapshot(&self) -> PcmRingStats {
        PcmRingStats {
            capacity: self.capacity,
            pushed_samples: self.pushed.load(Ordering::Relaxed),
            popped_samples: self.popped.load(Ordering::Relaxed),
            overruns: self.overruns.load(Ordering::Relaxed),
            underruns: self.underruns.load(Ordering::Relaxed),
        }
    }

    /// Current underrun count (used for stutter=0 tracking).
    pub fn underruns(&self) -> u64 {
        self.underruns.load(Ordering::Relaxed)
    }

    /// Current overrun count.
    pub fn overruns(&self) -> u64 {
        self.overruns.load(Ordering::Relaxed)
    }

    /// Resets all atomic counters to zero.
    pub fn reset(&self) {
        self.pushed.store(0, Ordering::Relaxed);
        self.popped.store(0, Ordering::Relaxed);
        self.overruns.store(0, Ordering::Relaxed);
        self.underruns.store(0, Ordering::Relaxed);
    }
}

/// Producer half of the lock-free SPSC PCM ring buffer (decoder thread).
pub struct PcmRingProducer {
    inner: HeapProd<f32>,
    metrics: PcmRingMetrics,
}

impl PcmRingProducer {
    /// Pushes as many samples from `samples` as fit without blocking.
    ///
    /// Returns the number of samples actually written. If fewer than
    /// `samples.len()` fit, the overrun counter is incremented.
    pub fn push_slice(&mut self, samples: &[f32]) -> usize {
        let written = self.inner.push_slice(samples);
        self.metrics
            .pushed
            .fetch_add(written as u64, Ordering::Relaxed);
        if written < samples.len() {
            self.metrics.overruns.fetch_add(1, Ordering::Relaxed);
        }
        written
    }

    /// Attempts to push a single PCM sample.
    ///
    /// Returns `Err(sample)` and increments the overrun counter when full.
    pub fn try_push(&mut self, sample: f32) -> Result<(), f32> {
        match self.inner.try_push(sample) {
            Ok(()) => {
                self.metrics.pushed.fetch_add(1, Ordering::Relaxed);
                Ok(())
            }
            Err(rejected) => {
                self.metrics.overruns.fetch_add(1, Ordering::Relaxed);
                Err(rejected)
            }
        }
    }

    /// Number of samples currently queued in the buffer.
    pub fn occupied_len(&self) -> usize {
        self.inner.occupied_len()
    }

    /// Number of free sample slots available for writing.
    pub fn vacant_len(&self) -> usize {
        self.inner.vacant_len()
    }

    /// Returns a clone of the shared metrics handle.
    pub fn metrics(&self) -> PcmRingMetrics {
        self.metrics.clone()
    }
}

/// Consumer half of the lock-free SPSC PCM ring buffer (audio callback thread).
pub struct PcmRingConsumer {
    inner: HeapCons<f32>,
    metrics: PcmRingMetrics,
}

impl PcmRingConsumer {
    /// Discards all buffered samples without allocating or blocking (used on seek/track switch).
    #[inline]
    pub fn discard_all(&mut self) -> usize {
        self.inner.clear()
    }

    /// Pops samples into `out` without allocating or blocking.
    ///
    /// Returns the number of samples actually read. If the buffer cannot fill
    /// `out`, the remaining slots are zero-filled (silence) and the underrun
    /// counter is incremented once for this callback.
    pub fn pop_slice(&mut self, out: &mut [f32]) -> usize {
        let read = self.inner.pop_slice(out);
        self.metrics
            .popped
            .fetch_add(read as u64, Ordering::Relaxed);
        if read < out.len() {
            out[read..].fill(0.0);
            self.metrics.underruns.fetch_add(1, Ordering::Relaxed);
        }
        read
    }

    /// Attempts to pop a single PCM sample.
    ///
    /// Returns `None` and increments the underrun counter when empty.
    pub fn try_pop(&mut self) -> Option<f32> {
        match self.inner.try_pop() {
            Some(sample) => {
                self.metrics.popped.fetch_add(1, Ordering::Relaxed);
                Some(sample)
            }
            None => {
                self.metrics.underruns.fetch_add(1, Ordering::Relaxed);
                None
            }
        }
    }

    /// Number of samples currently available for reading.
    pub fn occupied_len(&self) -> usize {
        self.inner.occupied_len()
    }

    /// Returns a clone of the shared metrics handle.
    pub fn metrics(&self) -> PcmRingMetrics {
        self.metrics.clone()
    }
}

/// Creates a new lock-free SPSC PCM ring buffer split into producer, consumer,
/// and shared metrics handles.
///
/// # Panics
/// Panics if `capacity` is `0`.
pub fn split_pcm_ring(capacity: usize) -> (PcmRingProducer, PcmRingConsumer, PcmRingMetrics) {
    assert!(capacity > 0, "PCM ring buffer capacity must be > 0");
    let rb = HeapRb::<f32>::new(capacity);
    let (prod, cons) = rb.split();
    let metrics = PcmRingMetrics::new(capacity);
    (
        PcmRingProducer {
            inner: prod,
            metrics: metrics.clone(),
        },
        PcmRingConsumer {
            inner: cons,
            metrics: metrics.clone(),
        },
        metrics,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_pop_roundtrip_and_zero_underruns() {
        let (mut prod, mut cons, metrics) = split_pcm_ring(8);
        let input = [0.25_f32, -0.5, 0.75, 1.0];
        assert_eq!(prod.push_slice(&input), 4);
        assert_eq!(prod.occupied_len(), 4);
        assert_eq!(prod.vacant_len(), 4);

        let mut output = [0.0_f32; 4];
        assert_eq!(cons.pop_slice(&mut output), 4);
        assert_eq!(output, input);

        let stats = metrics.snapshot();
        assert_eq!(stats.capacity, 8);
        assert_eq!(stats.pushed_samples, 4);
        assert_eq!(stats.popped_samples, 4);
        assert_eq!(stats.overruns, 0);
        assert_eq!(stats.underruns, 0);
        assert!(stats.is_glitch_free());
    }

    #[test]
    fn tracks_underruns_and_zero_fills_silence() {
        let (mut prod, mut cons, metrics) = split_pcm_ring(4);
        assert_eq!(prod.push_slice(&[0.5, -0.5]), 2);

        let mut out = [9.0_f32; 4];
        assert_eq!(cons.pop_slice(&mut out), 2);
        assert_eq!(out, [0.5, -0.5, 0.0, 0.0]);
        assert_eq!(metrics.underruns(), 1);
        assert!(!metrics.snapshot().is_glitch_free());

        assert_eq!(cons.try_pop(), None);
        assert_eq!(metrics.underruns(), 2);
    }

    #[test]
    fn tracks_overruns_without_blocking() {
        let (mut prod, mut cons, metrics) = split_pcm_ring(4);
        let input = [0.1, 0.2, 0.3, 0.4, 0.5, 0.6];
        assert_eq!(prod.push_slice(&input), 4);
        assert_eq!(metrics.overruns(), 1);
        assert!(prod.try_push(0.7).is_err());
        assert_eq!(metrics.overruns(), 2);

        let mut out = [0.0_f32; 4];
        assert_eq!(cons.pop_slice(&mut out), 4);
        assert_eq!(out, [0.1, 0.2, 0.3, 0.4]);

        metrics.reset();
        let stats = metrics.snapshot();
        assert_eq!(stats.pushed_samples, 0);
        assert_eq!(stats.popped_samples, 0);
        assert_eq!(stats.overruns, 0);
        assert_eq!(stats.underruns, 0);
    }
}
