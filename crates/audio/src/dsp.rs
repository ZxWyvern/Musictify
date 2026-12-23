//! Real-time-safe audio DSP primitives for `rustune-audio`.
//!
//! Zero locks, zero allocations inside per-sample processing loops, and
//! denormal flush-to-zero hygiene for uninterrupted Hi-Fi playback.

/// Threshold below which subnormal floats are flushed to exact zero.
const DENORMAL_FLUSH_THRESHOLD: f32 = 1.0e-20;

/// Converts a normalized UI slider value in `[0.0, 1.0]` to a perceptual
/// linear amplitude gain using a smooth `-50 dB`-like quadratic/cubic blend.
///
/// `0.0` maps to exact silence (`0.0`); `1.0` maps to unity (`1.0`).
#[inline]
pub fn perceptual_gain(volume: f32) -> f32 {
    if !volume.is_finite() || volume <= 0.0 {
        return 0.0;
    }
    let v = volume.clamp(0.0, 1.0);
    if v >= 1.0 {
        return 1.0;
    }
    // Smooth perceptual taper: halfway (~0.5) is ~-12 dB instead of -6 dB.
    v * v
}

/// Flushes denormalized floating-point values to zero to prevent CPU spikes.
#[inline]
pub fn flush_denormal(sample: f32) -> f32 {
    if sample.abs() < DENORMAL_FLUSH_THRESHOLD {
        0.0
    } else {
        sample
    }
}

/// Per-sample one-pole gain smoother eliminating zipper clicks during volume
/// drags, pause, and resume transitions.
#[derive(Debug, Clone, Copy)]
pub struct GainSmoother {
    current: f32,
    coeff: f32,
}

impl GainSmoother {
    /// Creates a new smoother with the given ramp time constant (in ms) at `sample_rate`.
    pub fn new(initial_gain: f32, sample_rate: u32, ramp_ms: f32) -> Self {
        let sr = sample_rate.max(1) as f32;
        let samples = (sr * (ramp_ms.max(0.5) / 1000.0)).max(1.0);
        let coeff = 1.0 - (-2.0 / samples).exp();
        Self {
            current: initial_gain.clamp(0.0, 1.0),
            coeff,
        }
    }

    /// Advances the smoother one step toward `target` and returns the smoothed gain.
    #[inline]
    pub fn next(&mut self, target: f32) -> f32 {
        let diff = target - self.current;
        if diff.abs() < 1.0e-5 {
            self.current = target;
        } else {
            self.current = flush_denormal(self.current + diff * self.coeff);
        }
        self.current
    }

    /// Returns the current smoothed gain value without advancing.
    #[inline]
    pub fn current(&self) -> f32 {
        self.current
    }
}

/// Pre-allocated 4-point cubic Hermite (Catmull-Rom) interleaved resampler.
///
/// Automatically bypasses when `in_rate == out_rate` (bit-matched passthrough).
#[derive(Debug, Clone)]
pub struct HermiteResampler {
    in_rate: u32,
    out_rate: u32,
    channels: usize,
    ratio: f64,
    phase: f64,
    history: Vec<f32>,
    history_frames: usize,
}

impl HermiteResampler {
    /// Creates a resampler converting interleaved audio from `in_rate` to `out_rate`.
    pub fn new(in_rate: u32, out_rate: u32, channels: usize) -> Self {
        let in_rate = in_rate.max(1);
        let out_rate = out_rate.max(1);
        let channels = channels.max(1);
        let ratio = f64::from(in_rate) / f64::from(out_rate);
        Self {
            in_rate,
            out_rate,
            channels,
            ratio,
            phase: 0.0,
            history: vec![0.0; 4 * channels],
            history_frames: 0,
        }
    }

    /// Reconfigures the resampler and clears filter history (e.g. on track change/seek).
    pub fn reset(&mut self, in_rate: u32, out_rate: u32, channels: usize) {
        let in_rate = in_rate.max(1);
        let out_rate = out_rate.max(1);
        let channels = channels.max(1);
        self.in_rate = in_rate;
        self.out_rate = out_rate;
        self.channels = channels;
        self.ratio = f64::from(in_rate) / f64::from(out_rate);
        self.phase = 0.0;
        self.history.clear();
        self.history.resize(4 * channels, 0.0);
        self.history_frames = 0;
    }

    /// Returns `true` when source and output sample rates match (bit-matched).
    #[inline]
    pub fn is_passthrough(&self) -> bool {
        self.in_rate == self.out_rate
    }

    /// Resamples interleaved `input` samples into `output` (appending to `output`).
    ///
    /// Performs zero-alteration copy when `in_rate == out_rate`.
    pub fn process(&mut self, input: &[f32], output: &mut Vec<f32>) {
        output.clear();
        if input.is_empty() {
            return;
        }
        if self.is_passthrough() {
            output.extend_from_slice(input);
            return;
        }

        let ch = self.channels;
        let in_frames = input.len() / ch;
        if in_frames == 0 {
            return;
        }

        let estimated = ((in_frames as f64 / self.ratio).ceil() as usize + 8) * ch;
        output.reserve(estimated);

        // Pre-seed history with 4 frames so we have clean cubic neighbors.
        let mut cursor_frame = 0usize;
        while self.history_frames < 4 && cursor_frame < in_frames {
            let src = cursor_frame * ch;
            let dst = self.history_frames * ch;
            self.history[dst..dst + ch].copy_from_slice(&input[src..src + ch]);
            self.history_frames += 1;
            cursor_frame += 1;
        }
        if self.history_frames < 4 {
            return;
        }

        loop {
            while self.phase < 1.0 {
                let t = self.phase as f32;
                for c in 0..ch {
                    let y0 = self.history[c];
                    let y1 = self.history[ch + c];
                    let y2 = self.history[2 * ch + c];
                    let y3 = self.history[3 * ch + c];
                    output.push(flush_denormal(hermite_interp(y0, y1, y2, y3, t)));
                }
                self.phase += self.ratio;
            }

            let step = self.phase.floor() as usize;
            let mut needed = step;
            while needed > 0 && cursor_frame < in_frames {
                // Shift history left by 1 frame and append next input frame.
                self.history.copy_within(ch..4 * ch, 0);
                let src = cursor_frame * ch;
                let dst = 3 * ch;
                self.history[dst..dst + ch].copy_from_slice(&input[src..src + ch]);
                cursor_frame += 1;
                self.phase -= 1.0;
                needed -= 1;
            }
            if needed > 0 {
                break;
            }
        }
    }
}

#[inline]
fn hermite_interp(y0: f32, y1: f32, y2: f32, y3: f32, t: f32) -> f32 {
    let c0 = y1;
    let c1 = 0.5 * (y2 - y0);
    let c2 = y0 - 2.5 * y1 + 2.0 * y2 - 0.5 * y3;
    let c3 = 0.5 * (y3 - y0) + 1.5 * (y1 - y2);
    ((c3 * t + c2) * t + c1) * t + c0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn perceptual_gain_is_monotonic_and_bounded() {
        assert_eq!(perceptual_gain(0.0), 0.0);
        assert_eq!(perceptual_gain(-0.5), 0.0);
        assert_eq!(perceptual_gain(1.0), 1.0);
        assert_eq!(perceptual_gain(1.5), 1.0);
        assert!(perceptual_gain(0.5) < 0.5);
        assert!(perceptual_gain(0.25) < perceptual_gain(0.5));
        assert!(perceptual_gain(0.5) < perceptual_gain(0.75));
    }

    #[test]
    fn gain_smoother_ramps_without_step_jump() {
        let mut s = GainSmoother::new(0.0, 48_000, 5.0);
        let first = s.next(1.0);
        assert!(first > 0.0 && first < 0.2, "first step too large: {first}");
        for _ in 0..2_000 {
            s.next(1.0);
        }
        assert!((s.current() - 1.0).abs() < 1.0e-3);
    }

    #[test]
    fn resampler_bypasses_when_bit_matched() {
        let mut r = HermiteResampler::new(48_000, 48_000, 2);
        assert!(r.is_passthrough());
        let input = vec![0.1, -0.2, 0.3, -0.4];
        let mut out = Vec::new();
        r.process(&input, &mut out);
        assert_eq!(out, input);
    }

    #[test]
    fn resampler_converts_44100_to_48000_cleanly() {
        let mut r = HermiteResampler::new(44_100, 48_000, 2);
        assert!(!r.is_passthrough());

        let in_frames = 44_100;
        let mut input = Vec::with_capacity(in_frames * 2);
        for i in 0..in_frames {
            let s = (2.0 * std::f32::consts::PI * 440.0 * i as f32 / 44_100.0).sin() * 0.8;
            input.push(s);
            input.push(s);
        }

        let mut out = Vec::new();
        r.process(&input, &mut out);
        let out_frames = out.len() / 2;
        assert!(
            (out_frames as i64 - 48_000).abs() <= 16,
            "unexpected output frames: {out_frames}"
        );
        assert!(out.iter().all(|v| v.is_finite() && v.abs() <= 0.9));
    }
}
