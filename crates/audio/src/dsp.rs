//! Real-time-safe audio DSP primitives for `rustune-audio`.
//!
//! Zero locks, zero allocations inside per-sample processing loops, and
//! denormal flush-to-zero hygiene for uninterrupted Hi-Fi playback.

/// Threshold below which subnormal floats are flushed to exact zero.
const DENORMAL_FLUSH_THRESHOLD: f32 = 1.0e-20;

/// Minimum ReplayGain adjustment clamped before converting dB to linear gain.
pub const REPLAY_GAIN_MIN_DB: f32 = -48.0;

/// Maximum ReplayGain adjustment clamped before converting dB to linear gain.
pub const REPLAY_GAIN_MAX_DB: f32 = 24.0;

/// Maximum linear ReplayGain scalar returned when no peak headroom limit applies.
pub(crate) const REPLAY_GAIN_MAX_LINEAR: f32 = 16.0;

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

/// Converts a ReplayGain adjustment in dB to a linear amplitude scalar with
/// optional true-peak anti-clipping protection.
///
/// Returns `1.0` when `enabled` is `false` or `gain_db` is non-finite.
/// When `peak` is `Some(p)` with `p > 0.0` and finite, the gain is capped at
/// `1.0 / p` so decoded peaks do not clip past full scale (`1.0`).
#[inline]
#[must_use]
pub fn replay_gain_linear(gain_db: f32, peak: Option<f32>, enabled: bool) -> f32 {
    if !enabled || !gain_db.is_finite() {
        return 1.0;
    }

    let clamped_db = gain_db.clamp(REPLAY_GAIN_MIN_DB, REPLAY_GAIN_MAX_DB);
    let mut linear = 10.0_f32.powf(clamped_db / 20.0);
    if !linear.is_finite() || linear < 0.0 {
        return 1.0;
    }

    if let Some(p) = peak {
        if p.is_finite() && p > 0.0 {
            linear = linear.min(1.0 / p);
        }
    }

    flush_denormal(linear.min(REPLAY_GAIN_MAX_LINEAR))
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
        let clamped_ramp = if ramp_ms.is_finite() {
            ramp_ms.clamp(0.5, 10_000.0)
        } else {
            8.0
        };
        let samples = (sr * (clamped_ramp / 1000.0)).max(1.0);
        let coeff = 1.0 - (-2.0 / samples).exp();
        let initial = if initial_gain.is_finite() {
            initial_gain.max(0.0)
        } else {
            0.0
        };
        Self {
            current: initial,
            coeff,
        }
    }

    /// Advances the smoother one step toward `target` and returns the smoothed gain.
    #[inline]
    pub fn next(&mut self, target: f32) -> f32 {
        let target = if target.is_finite() {
            target.max(0.0)
        } else {
            self.current
        };
        let diff = target - self.current;
        if diff.abs() < 1.0e-5 {
            self.current = target;
        } else {
            let next = self.current + diff * self.coeff;
            self.current = if next.is_finite() {
                flush_denormal(next)
            } else {
                target
            };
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
        let channels = channels.clamp(1, 1024);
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
        let channels = channels.clamp(1, 1024);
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
            output.extend(input.iter().map(|&s| if s.is_finite() { s } else { 0.0 }));
            return;
        }

        let ch = self.channels;
        let in_frames = input.len() / ch;
        if in_frames == 0 {
            return;
        }

        let est_frames = (in_frames as f64 / self.ratio).ceil();
        let estimated = if est_frames.is_finite() && est_frames >= 0.0 {
            (est_frames as usize).saturating_add(8).saturating_mul(ch)
        } else {
            in_frames.saturating_mul(ch)
        };
        output.reserve(estimated);

        // Pre-seed history with 4 frames so we have clean cubic neighbors.
        let mut cursor_frame = 0usize;
        while self.history_frames < 4 && cursor_frame < in_frames {
            let src = cursor_frame * ch;
            let dst = self.history_frames * ch;
            for (d, &s) in self.history[dst..dst + ch]
                .iter_mut()
                .zip(&input[src..src + ch])
            {
                *d = if s.is_finite() { s } else { 0.0 };
            }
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
                    let y = hermite_interp(y0, y1, y2, y3, t);
                    output.push(if y.is_finite() {
                        flush_denormal(y)
                    } else {
                        0.0
                    });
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
                for (d, &s) in self.history[dst..dst + ch]
                    .iter_mut()
                    .zip(&input[src..src + ch])
                {
                    *d = if s.is_finite() { s } else { 0.0 };
                }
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

    #[test]
    fn replay_gain_linear_disabled_returns_unity() {
        assert_eq!(replay_gain_linear(-9.0, Some(0.9), false), 1.0);
        assert_eq!(replay_gain_linear(6.0, None, false), 1.0);
    }

    #[test]
    fn replay_gain_linear_converts_db_and_clamps_to_peak() {
        let unity = replay_gain_linear(0.0, None, true);
        assert!((unity - 1.0).abs() < 1.0e-6);

        let minus_6 = replay_gain_linear(-6.0, None, true);
        assert!((minus_6 - 0.501_187_2).abs() < 1.0e-4);

        // +6 dB is ~1.995x, but peak 0.8 limits safe linear gain to 1.25x.
        let peak_clamped = replay_gain_linear(6.0, Some(0.8), true);
        assert!((peak_clamped - 1.25).abs() < 1.0e-5);

        // Negative gain is unaffected when below peak headroom.
        let negative_with_peak = replay_gain_linear(-6.0, Some(0.8), true);
        assert!((negative_with_peak - minus_6).abs() < 1.0e-6);
    }

    #[test]
    fn replay_gain_linear_handles_non_finite_and_invalid_peak() {
        assert_eq!(replay_gain_linear(f32::NAN, Some(0.5), true), 1.0);
        assert_eq!(replay_gain_linear(f32::INFINITY, None, true), 1.0);
        assert_eq!(replay_gain_linear(0.0, Some(0.0), true), 1.0);
        assert_eq!(replay_gain_linear(0.0, Some(-0.5), true), 1.0);
        assert_eq!(replay_gain_linear(0.0, Some(f32::NAN), true), 1.0);
        assert!(replay_gain_linear(100.0, None, true) <= REPLAY_GAIN_MAX_LINEAR);
    }

    #[test]
    fn gain_smoother_supports_positive_replay_gain_headroom() {
        let mut s = GainSmoother::new(1.5, 48_000, 5.0);
        assert!((s.current() - 1.5).abs() < 1.0e-6);
        for _ in 0..2_000 {
            s.next(2.0);
        }
        assert!((s.current() - 2.0).abs() < 1.0e-3);
    }

    #[test]
    fn gain_smoother_and_resampler_sanitize_non_finite_edge_cases() {
        let mut s = GainSmoother::new(f32::NAN, 0, f32::INFINITY);
        assert_eq!(s.current(), 0.0);
        let stepped = s.next(0.8);
        assert!(stepped.is_finite() && stepped > 0.0);
        assert!(s.next(f32::NAN).is_finite());

        let mut r = HermiteResampler::new(0, 0, 0);
        assert!(r.is_passthrough());
        let mut out = Vec::new();
        r.process(&[0.5, f32::NAN, f32::INFINITY], &mut out);
        assert_eq!(out, vec![0.5, 0.0, 0.0]);

        r.reset(44_100, 48_000, 1);
        r.process(&[0.1, f32::NAN, 0.3, f32::NEG_INFINITY, 0.5, 0.6], &mut out);
        assert!(out.iter().all(|v| v.is_finite()));
    }
}
