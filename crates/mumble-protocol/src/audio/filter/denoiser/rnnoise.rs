//! `RNNoise` GRU-based denoiser backend.

#[cfg(feature = "rnnoise-denoiser")]
use super::params::{algorithm_param_specs, read_param, DenoiserParams};
#[cfg(feature = "rnnoise-denoiser")]
use super::{DenoiserBackend, NoiseSuppressionAlgorithm};

#[cfg(feature = "rnnoise-denoiser")]
use std::f32::consts::PI;

#[cfg(feature = "rnnoise-denoiser")]
use nnnoiseless::DenoiseState;

/// Second-order RBJ high-shelf biquad @ 3.5 kHz (48 kHz sample rate) used
/// to restore high-frequency vocal crispness attenuated by `RNNoise`.
#[cfg(feature = "rnnoise-denoiser")]
struct HighShelfFilter {
    enabled: bool,
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    x1: f32,
    x2: f32,
    y1: f32,
    y2: f32,
}

#[cfg(feature = "rnnoise-denoiser")]
impl HighShelfFilter {
    fn new(gain_db: f32) -> Self {
        if gain_db <= 0.01 {
            return Self {
                enabled: false,
                b0: 1.0,
                b1: 0.0,
                b2: 0.0,
                a1: 0.0,
                a2: 0.0,
                x1: 0.0,
                x2: 0.0,
                y1: 0.0,
                y2: 0.0,
            };
        }
        const CUTOFF_HZ: f32 = 3_500.0;
        const SAMPLE_RATE: f32 = 48_000.0;
        const SLOPE: f32 = 0.75;

        let a = 10.0_f32.powf(gain_db / 40.0);
        let w0 = 2.0 * PI * CUTOFF_HZ / SAMPLE_RATE;
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let alpha = (sin_w0 / 2.0) * ((a + 1.0 / a) * (1.0 / SLOPE - 1.0) + 2.0).sqrt();
        let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;

        let a0 = (a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha;
        let inv_a0 = 1.0 / a0;
        Self {
            enabled: true,
            b0: a * ((a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha) * inv_a0,
            b1: -2.0 * a * ((a - 1.0) + (a + 1.0) * cos_w0) * inv_a0,
            b2: a * ((a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha) * inv_a0,
            a1: 2.0 * ((a - 1.0) - (a + 1.0) * cos_w0) * inv_a0,
            a2: ((a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha) * inv_a0,
            x1: 0.0,
            x2: 0.0,
            y1: 0.0,
            y2: 0.0,
        }
    }

    #[inline]
    fn tick(&mut self, x: f32) -> f32 {
        if !self.enabled {
            return x;
        }
        let y = self.b0 * x + self.b1 * self.x1 + self.b2 * self.x2
            - self.a1 * self.y1
            - self.a2 * self.y2;
        self.x2 = self.x1;
        self.x1 = x;
        self.y2 = self.y1;
        self.y1 = y;
        y
    }

    fn reset(&mut self) {
        self.x1 = 0.0;
        self.x2 = 0.0;
        self.y1 = 0.0;
        self.y2 = 0.0;
    }
}

#[cfg(feature = "rnnoise-denoiser")]
pub(super) struct RnnoiseBackend {
    state: Box<DenoiseState<'static>>,
    /// True until the very first 480-sample chunk has been processed:
    /// `RNNoise`'s first output contains fade-in artefacts that we
    /// suppress by carrying the dry signal instead.
    warming_up: bool,
    vad_threshold: f32,
    vad_grace_frames: u32,
    grace_remaining: u32,
    onset_streak: u8,
    gate_gain: f32,
    wet_mix: f32,
    presence_shelf: HighShelfFilter,
}

#[cfg(feature = "rnnoise-denoiser")]
impl RnnoiseBackend {
    pub(super) fn new(params: &DenoiserParams) -> Self {
        let specs = algorithm_param_specs(NoiseSuppressionAlgorithm::Rnnoise);
        let lookup = |id: &str, fallback: f32| {
            specs
                .iter()
                .find(|s| s.id == id)
                .map_or(fallback, |s| read_param(params, s))
        };
        let vad_threshold = lookup("vad_threshold", 0.55);
        let vad_grace_ms = lookup("vad_grace_ms", 200.0);
        let vad_grace_frames = (vad_grace_ms / 10.0).round().max(0.0) as u32;
        let wet_mix = lookup("wet_mix", 0.85);
        let presence_boost_db = lookup("presence_boost_db", 2.5);
        let initial_gain = if vad_threshold <= 0.0 { 1.0 } else { 0.0 };
        Self {
            state: DenoiseState::new(),
            warming_up: true,
            vad_threshold,
            vad_grace_frames,
            grace_remaining: 0,
            onset_streak: 0,
            gate_gain: initial_gain,
            wet_mix,
            presence_shelf: HighShelfFilter::new(presence_boost_db),
        }
    }

    /// Update the neural VAD gate state from `RNNoise`'s per-frame speech
    /// probability (`0.0..=1.0`), rejecting brief non-speech impulses such
    /// as keyboard/mouse clicks while holding smoothly across speech pauses.
    fn update_vad_gate(&mut self, vad_prob: f32) -> f32 {
        if self.vad_threshold <= 0.0 {
            return 1.0;
        }
        let strong_thresh = (self.vad_threshold + 0.25).min(0.95);
        if self.grace_remaining > 0 {
            if vad_prob >= self.vad_threshold * 0.75 {
                self.grace_remaining = self.vad_grace_frames;
            } else {
                self.grace_remaining -= 1;
            }
            return 1.0;
        }

        if vad_prob >= strong_thresh {
            self.onset_streak = 0;
            self.grace_remaining = self.vad_grace_frames;
            return 1.0;
        }
        if vad_prob >= self.vad_threshold {
            self.onset_streak = self.onset_streak.saturating_add(1);
            if self.onset_streak >= 2 {
                self.onset_streak = 0;
                self.grace_remaining = self.vad_grace_frames;
                return 1.0;
            }
            return 0.0;
        }
        self.onset_streak = 0;
        0.0
    }
}

#[cfg(feature = "rnnoise-denoiser")]
impl DenoiserBackend for RnnoiseBackend {
    /// Apply `RNNoise` to `samples` in place, blending the result with
    /// the original signal according to `attenuation` and gating non-speech
    /// transients using `RNNoise`'s neural voice-activity detector.
    ///
    /// Processes all complete 480-sample chunks; any trailing partial
    /// chunk is left untouched (this never happens with our standard
    /// 10/20/40/60 ms frame sizes).
    fn process(&mut self, samples: &mut [f32], attenuation: f32) {
        const FRAME: usize = DenoiseState::FRAME_SIZE;
        // RNNoise expects f32 in the i16 range, NOT [-1.0, 1.0].
        const SCALE_UP: f32 = i16::MAX as f32;
        const SCALE_DOWN: f32 = 1.0 / SCALE_UP;
        // Smooth per-sample envelope (~3 ms attack, ~30 ms release @ 48 kHz)
        // prevents clicks when the neural VAD gate opens or closes.
        const ATTACK_STEP: f32 = 1.0 / 144.0;
        const RELEASE_STEP: f32 = 1.0 / 1_440.0;

        let mut in_buf = [0.0_f32; FRAME];
        let mut out_buf = [0.0_f32; FRAME];

        for chunk in samples.as_chunks_mut::<FRAME>().0 {
            for (dst, &src) in in_buf.iter_mut().zip(chunk.iter()) {
                *dst = src * SCALE_UP;
            }
            let vad_prob = self.state.process_frame(&mut out_buf, &in_buf);
            let target_gain = self.update_vad_gate(vad_prob);

            if self.warming_up {
                self.warming_up = false;
                if self.vad_threshold > 0.0 {
                    chunk.fill(0.0);
                }
                continue;
            }

            let effective_wet = (attenuation * self.wet_mix).clamp(0.0, 1.0);
            for (dst, (&dry, &wet)) in chunk
                .iter_mut()
                .zip(in_buf.iter().zip(out_buf.iter()))
            {
                if target_gain > self.gate_gain {
                    self.gate_gain = (self.gate_gain + ATTACK_STEP).min(target_gain);
                } else if target_gain < self.gate_gain {
                    self.gate_gain = (self.gate_gain - RELEASE_STEP).max(target_gain);
                }
                let dry_norm = dry * SCALE_DOWN;
                let wet_norm = wet * SCALE_DOWN;
                let gated =
                    ((1.0 - effective_wet) * dry_norm + effective_wet * wet_norm) * self.gate_gain;
                *dst = self.presence_shelf.tick(gated);
            }
        }
    }

    fn reset(&mut self) {
        self.state = DenoiseState::new();
        self.warming_up = true;
        self.grace_remaining = 0;
        self.onset_streak = 0;
        self.gate_gain = if self.vad_threshold <= 0.0 { 1.0 } else { 0.0 };
        self.presence_shelf.reset();
    }
}

#[cfg(all(test, feature = "rnnoise-denoiser"))]
mod tests {
    use super::*;

    fn rms(samples: &[f32]) -> f32 {
        let sum_sq: f32 = samples.iter().map(|s| s * s).sum();
        (sum_sq / samples.len() as f32).sqrt()
    }

    /// Pseudo-random noise should be at least somewhat attenuated.
    #[test]
    fn rnnoise_attenuates_white_noise() {
        let mut params = DenoiserParams::new();
        let _ = params.insert("vad_threshold".into(), 0.0);
        let mut backend = RnnoiseBackend::new(&params);

        let mut seed: u32 = 0x1234_5678;
        let mut next_noise = |n: usize| -> Vec<f32> {
            (0..n)
                .map(|_| {
                    seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                    (((seed >> 16) & 0x7FFF) as f32 / 32_768.0 - 0.5) * 0.1
                })
                .collect()
        };

        let mut last_in_rms = 0.0;
        let mut last_out_rms = 0.0;
        for _ in 0..50 {
            let mut samples = next_noise(960);
            last_in_rms = rms(&samples);
            backend.process(&mut samples, 1.0);
            last_out_rms = rms(&samples);
        }

        assert!(
            last_out_rms < last_in_rms * 0.85,
            "RNNoise should attenuate pseudo-random noise; in={last_in_rms:.5}, out={last_out_rms:.5}"
        );
    }

    #[test]
    fn rnnoise_vad_gate_rejects_single_frame_spike_and_holds_speech() {
        let mut params = DenoiserParams::new();
        let _ = params.insert("vad_threshold".into(), 0.55);
        let _ = params.insert("vad_grace_ms".into(), 20.0); // 2 frames
        let mut backend = RnnoiseBackend::new(&params);

        // Single borderline 10ms impulse does not open the gate.
        assert!((backend.update_vad_gate(0.60) - 0.0).abs() < f32::EPSILON);
        // Dropping back resets onset streak.
        assert!((backend.update_vad_gate(0.10) - 0.0).abs() < f32::EPSILON);

        // Two consecutive above-threshold frames open the gate cleanly.
        assert!((backend.update_vad_gate(0.60) - 0.0).abs() < f32::EPSILON);
        assert!((backend.update_vad_gate(0.60) - 1.0).abs() < f32::EPSILON);

        // Mid-word hysteresis keeps grace refreshed above 0.75 * 0.55 = 0.4125.
        assert!((backend.update_vad_gate(0.45) - 1.0).abs() < f32::EPSILON);

        // Dropping low consumes 2 grace frames before closing.
        assert!((backend.update_vad_gate(0.05) - 1.0).abs() < f32::EPSILON);
        assert!((backend.update_vad_gate(0.05) - 1.0).abs() < f32::EPSILON);
        assert!((backend.update_vad_gate(0.05) - 0.0).abs() < f32::EPSILON);

        // Very high-confidence voice opens immediately on first frame.
        assert!((backend.update_vad_gate(0.90) - 1.0).abs() < f32::EPSILON);

        // Setting vad_threshold to 0 disables the gate entirely.
        let mut off_params = DenoiserParams::new();
        let _ = off_params.insert("vad_threshold".into(), 0.0);
        let mut off_backend = RnnoiseBackend::new(&off_params);
        assert!((off_backend.update_vad_gate(0.0) - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn rnnoise_vad_gate_suppresses_keyboard_click_impulses() {
        let mut backend = RnnoiseBackend::new(&DenoiserParams::new());

        // Feed warm-up frame plus synthetic sharp 4ms keystroke impulses separated by silence.
        let mut in_sq_sum = 0.0_f32;
        let mut out_sq_sum = 0.0_f32;
        let mut total_samples = 0_usize;

        for frame_idx in 0..40 {
            let mut frame = vec![0.0_f32; 960];
            if frame_idx > 1 && frame_idx % 5 == 0 {
                // 4ms (~192 samples) sharp mechanical click burst.
                for (i, sample) in frame.iter_mut().take(192).enumerate() {
                    let decay = (-((i as f32) / 48.0)).exp();
                    let osc = ((i as f32) * 1.3).sin();
                    *sample = 0.35 * decay * osc;
                }
            }
            if frame_idx > 0 {
                in_sq_sum += frame.iter().map(|s| s * s).sum::<f32>();
                total_samples += frame.len();
            }
            backend.process(&mut frame, 1.0);
            if frame_idx > 0 {
                out_sq_sum += frame.iter().map(|s| s * s).sum::<f32>();
            }
        }

        let in_rms = (in_sq_sum / total_samples as f32).sqrt();
        let out_rms = (out_sq_sum / total_samples as f32).sqrt();
        assert!(
            out_rms < in_rms * 0.1,
            "RNNoise VAD gate should strongly suppress keystroke clicks; in={in_rms:.5}, out={out_rms:.5}"
        );
    }

    #[test]
    fn presence_shelf_boosts_highs_and_keeps_midband_flat() {
        let sine_ratio = |boost_db: f32, freq_hz: f32| -> f32 {
            let mut shelf = HighShelfFilter::new(boost_db);
            let input: Vec<f32> = (0..1920)
                .map(|i| (2.0 * PI * freq_hz * i as f32 / 48_000.0).sin() * 0.25)
                .collect();
            let out: Vec<f32> = input.iter().map(|&x| shelf.tick(x)).collect();
            rms(&out[960..]) / rms(&input[960..])
        };

        assert!((sine_ratio(0.0, 8_000.0) - 1.0).abs() < 1e-6);
        let mid_ratio = sine_ratio(2.5, 1_000.0);
        assert!(
            (mid_ratio - 1.0).abs() < 0.05,
            "1 kHz midband should stay near unity; got {mid_ratio:.4}"
        );
        let high_ratio = sine_ratio(2.5, 8_000.0);
        assert!(
            high_ratio > 1.25,
            "8 kHz should be boosted by > 1.25x; got {high_ratio:.4}"
        );
    }
}
