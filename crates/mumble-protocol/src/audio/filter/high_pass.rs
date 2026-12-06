//! Second-order Butterworth high-pass filter (biquad).
//!
//! Attenuates sub-audible and low-frequency rumble (DC bias, 50/60 Hz
//! AC power hum, table thumps, breathing pops) below ~85 Hz while
//! leaving the human speech band (85 Hz - 20 kHz) transparent and uncolored.

use std::f32::consts::PI;

use crate::audio::filter::AudioFilter;
use crate::audio::sample::AudioFrame;
use crate::error::Result;

/// Configuration for the biquad high-pass filter.
#[derive(Debug, Clone)]
pub struct HighPassConfig {
    /// Cutoff frequency in Hz. Default: 85.0 Hz.
    pub cutoff_hz: f32,
    /// Sample rate in Hz. Default: 48000.0 Hz.
    pub sample_rate: f32,
    /// Quality factor (0.7071 = Butterworth, maximally flat passband).
    pub q: f32,
}

impl Default for HighPassConfig {
    fn default() -> Self {
        Self {
            cutoff_hz: 85.0,
            sample_rate: 48000.0,
            q: std::f32::consts::FRAC_1_SQRT_2, // 0.7071 = Butterworth
        }
    }
}

/// Biquad coefficients (normalised by a0).
#[derive(Debug, Clone)]
struct BiquadCoeffs {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
}

/// Second-order IIR high-pass filter implementing [`AudioFilter`].
#[derive(Debug)]
pub struct HighPassFilter {
    coeffs: BiquadCoeffs,
    // Filter state (two previous samples).
    x1: f32,
    x2: f32,
    y1: f32,
    y2: f32,
    enabled: bool,
}

impl HighPassFilter {
    /// Create a new high-pass filter from the given configuration.
    pub fn new(config: &HighPassConfig) -> Self {
        let coeffs = Self::compute_coefficients(config);
        Self {
            coeffs,
            x1: 0.0,
            x2: 0.0,
            y1: 0.0,
            y2: 0.0,
            enabled: true,
        }
    }

    /// Compute biquad coefficients for a second-order Butterworth HPF.
    fn compute_coefficients(config: &HighPassConfig) -> BiquadCoeffs {
        let omega = 2.0 * PI * config.cutoff_hz / config.sample_rate;
        let sin_w = omega.sin();
        let cos_w = omega.cos();
        let alpha = sin_w / (2.0 * config.q);

        let a0 = 1.0 + alpha;
        let inv_a0 = 1.0 / a0;

        BiquadCoeffs {
            b0: ((1.0 + cos_w) / 2.0) * inv_a0,
            b1: (-(1.0 + cos_w)) * inv_a0,
            b2: ((1.0 + cos_w) / 2.0) * inv_a0,
            a1: (-2.0 * cos_w) * inv_a0,
            a2: (1.0 - alpha) * inv_a0,
        }
    }

    /// Process a single sample through the biquad.
    #[inline]
    fn tick(&mut self, x: f32) -> f32 {
        let y = self.coeffs.b0 * x
            + self.coeffs.b1 * self.x1
            + self.coeffs.b2 * self.x2
            - self.coeffs.a1 * self.y1
            - self.coeffs.a2 * self.y2;

        self.x2 = self.x1;
        self.x1 = x;
        self.y2 = self.y1;
        self.y1 = y;

        y
    }
}

impl AudioFilter for HighPassFilter {
    fn name(&self) -> &str {
        "HighPass"
    }

    fn process(&mut self, frame: &mut AudioFrame) -> Result<()> {
        let samples = frame.as_f32_samples_mut();
        for s in samples.iter_mut() {
            *s = self.tick(*s);
        }
        Ok(())
    }

    fn reset(&mut self) {
        self.x1 = 0.0;
        self.x2 = 0.0;
        self.y1 = 0.0;
        self.y2 = 0.0;
    }

    fn is_enabled(&self) -> bool {
        self.enabled
    }

    fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::sample::{AudioFormat, SampleFormat};

    fn make_frame(samples: &[f32]) -> AudioFrame {
        let mut data = Vec::with_capacity(samples.len() * 4);
        for &s in samples {
            data.extend_from_slice(&s.to_le_bytes());
        }
        AudioFrame {
            data,
            format: AudioFormat {
                sample_rate: 48_000,
                channels: 1,
                sample_format: SampleFormat::F32,
            },
            sequence: 0,
            is_silent: false,
        }
    }

    fn rms(samples: &[f32]) -> f32 {
        let sum: f32 = samples.iter().map(|s| s * s).sum();
        (sum / samples.len() as f32).sqrt()
    }

    #[test]
    fn dc_bias_is_eliminated() -> Result<()> {
        let mut filter = HighPassFilter::new(&HighPassConfig::default());
        let dc = vec![1.0_f32; 960];
        let mut frame = make_frame(&dc);
        // Feed several frames to let the DC step decay
        for _ in 0..10 {
            frame = make_frame(&dc);
            filter.process(&mut frame)?;
        }
        let out_rms = rms(frame.as_f32_samples());
        assert!(
            out_rms < 0.005,
            "DC bias should be heavily attenuated; got RMS={out_rms}"
        );
        Ok(())
    }

    #[test]
    fn speech_band_1khz_passes_unattenuated() -> Result<()> {
        let mut filter = HighPassFilter::new(&HighPassConfig::default());
        let rate = 48000.0_f32;
        let tone: Vec<f32> = (0..960)
            .map(|i| (2.0 * PI * 1000.0 * (i as f32) / rate).sin() * 0.5)
            .collect();
        let in_rms = rms(&tone);

        let mut frame = make_frame(&tone);
        for _ in 0..5 {
            frame = make_frame(&tone);
            filter.process(&mut frame)?;
        }
        let out_rms = rms(frame.as_f32_samples());
        let ratio = out_rms / in_rms;
        assert!(
            (ratio - 1.0).abs() < 0.02,
            "1 kHz tone should pass with unity gain; got ratio={ratio:.4}"
        );
        Ok(())
    }

    #[test]
    fn power_hum_50hz_is_attenuated() -> Result<()> {
        let mut filter = HighPassFilter::new(&HighPassConfig::default());
        let rate = 48000.0_f32;
        let hum: Vec<f32> = (0..960)
            .map(|i| (2.0 * PI * 50.0 * (i as f32) / rate).sin() * 0.5)
            .collect();
        let in_rms = rms(&hum);

        let mut frame = make_frame(&hum);
        for _ in 0..15 {
            frame = make_frame(&hum);
            filter.process(&mut frame)?;
        }
        let out_rms = rms(frame.as_f32_samples());
        let ratio = out_rms / in_rms;
        // 50 Hz with 85 Hz 2nd order Butterworth should attenuate by > 7 dB (ratio < 0.45)
        assert!(
            ratio < 0.5,
            "50 Hz hum should be attenuated below 0.5; got ratio={ratio:.4}"
        );
        Ok(())
    }
}
