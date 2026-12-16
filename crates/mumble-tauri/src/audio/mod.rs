//! Platform-specific audio capture and playback implementations.
//!
//! Each platform provides types that implement the protocol library's
//! [`AudioCapture`](mumble_protocol::audio::capture::AudioCapture) and
//! [`AudioPlayback`](mumble_protocol::audio::playback::AudioPlayback) traits,
//! allowing the pipeline infrastructure to drive real hardware without
//! knowing which OS audio API is in use.
//!
//! On desktop, two backends are available:
//!
//! * **rodio** (default) - higher-level push-based API with built-in
//!   mixing, sample-rate conversion, and background threading.
//! * **cpal** (legacy) - low-level callback-based API exposed as a
//!   fallback via the advanced settings toggle.
//!
//! The [`AudioDeviceFactory`] trait abstracts over platform-specific
//! device creation. [`PlatformAudioFactory`] dispatches to the
//! currently-selected backend at runtime so callers never need `cfg`
//! gates or backend checks.

use std::sync::atomic::AtomicU32;
#[cfg(not(target_os = "android"))]
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use mumble_protocol::audio::capture::AudioCapture;
use mumble_protocol::audio::mixer::{SpeakerBuffers, SpeakerVolumes};
use mumble_protocol::error::Result;

#[cfg(not(target_os = "android"))]
mod desktop;

#[cfg(not(target_os = "android"))]
mod rodio_desktop;

#[cfg(not(target_os = "android"))]
pub(crate) fn install_aec_reference_channel(
) -> mumble_protocol::audio::filter::aec::AecReferenceConsumer {
    rodio_desktop::install_aec_reference_channel()
}

#[cfg(target_os = "android")]
mod android;

// -- Backend selection (desktop only) --------------------------------

/// When `true`, the rodio backend is used; when `false`, the legacy
/// cpal backend is used. Defaults to `true` (rodio).
#[cfg(not(target_os = "android"))]
static USE_RODIO_BACKEND: AtomicBool = AtomicBool::new(true);

/// Switch the desktop audio backend at runtime.
///
/// `true` selects the rodio backend (default), `false` selects the
/// legacy cpal backend.  The change takes effect on the next
/// `create_capture` / `create_mixing_playback` call (i.e. on the next
/// connect or voice toggle).
#[cfg(not(target_os = "android"))]
pub fn set_use_rodio_backend(use_rodio: bool) {
    USE_RODIO_BACKEND.store(use_rodio, Ordering::Relaxed);
}

/// Returns `true` if the rodio backend is currently selected.
#[cfg(not(target_os = "android"))]
pub fn is_rodio_backend() -> bool {
    USE_RODIO_BACKEND.load(Ordering::Relaxed)
}

/// On Android there is only one backend, so this is a no-op.
#[cfg(target_os = "android")]
pub fn set_use_rodio_backend(_use_rodio: bool) {}

/// On Android there is only one backend; always returns `true`.
#[cfg(target_os = "android")]
pub fn is_rodio_backend() -> bool {
    true
}

// -- Traits ----------------------------------------------------------

/// Abstract factory for creating platform-specific audio devices.
///
/// Each platform module implements this trait on a zero-sized struct.
/// Consumer code uses [`PlatformAudioFactory`] and never touches
/// `cfg` gates directly.
pub trait AudioDeviceFactory {
    /// Create a capture (microphone) device.
    ///
    /// `device_name` selects a specific input device; platforms that do
    /// not support device selection (e.g. Android) ignore it.
    fn create_capture(
        device_name: Option<&str>,
        frame_size: usize,
        volume: Arc<AtomicU32>,
    ) -> std::result::Result<Box<dyn AudioCapture>, String>;

    /// Create a mixing playback device that reads from per-speaker
    /// buffers, sums all active speakers, and outputs to hardware.
    fn create_mixing_playback(
        device_name: Option<&str>,
        volume: Arc<AtomicU32>,
        buffers: SpeakerBuffers,
        speaker_volumes: SpeakerVolumes,
    ) -> std::result::Result<Box<dyn MixingPlayback>, String>;
}

/// A playback device that mixes multiple speakers in its audio callback.
///
/// Unlike [`AudioPlayback`], this device does not receive frames via
/// `write_frame` - decoded samples are written into [`SpeakerBuffers`]
/// by the [`AudioMixer`](mumble_protocol::audio::mixer::AudioMixer),
/// and the callback reads + sums them directly.
pub trait MixingPlayback: Send + 'static {
    /// Start the output stream.
    fn start(&mut self) -> Result<()>;
    /// Stop the output stream.
    fn stop(&mut self) -> Result<()>;
}

// -- Platform factory ------------------------------------------------

/// Desktop: dispatches to rodio or cpal based on the runtime toggle.
#[cfg(not(target_os = "android"))]
pub struct PlatformAudioFactory;

#[cfg(not(target_os = "android"))]
impl AudioDeviceFactory for PlatformAudioFactory {
    fn create_capture(
        device_name: Option<&str>,
        frame_size: usize,
        volume: Arc<AtomicU32>,
    ) -> std::result::Result<Box<dyn AudioCapture>, String> {
        if USE_RODIO_BACKEND.load(Ordering::Relaxed) {
            rodio_desktop::RodioAudioFactory::create_capture(device_name, frame_size, volume)
        } else {
            desktop::CpalAudioFactory::create_capture(device_name, frame_size, volume)
        }
    }

    fn create_mixing_playback(
        device_name: Option<&str>,
        volume: Arc<AtomicU32>,
        buffers: SpeakerBuffers,
        speaker_volumes: SpeakerVolumes,
    ) -> std::result::Result<Box<dyn MixingPlayback>, String> {
        if USE_RODIO_BACKEND.load(Ordering::Relaxed) {
            rodio_desktop::RodioAudioFactory::create_mixing_playback(
                device_name, volume, buffers, speaker_volumes,
            )
        } else {
            desktop::CpalAudioFactory::create_mixing_playback(
                device_name, volume, buffers, speaker_volumes,
            )
        }
    }
}

#[cfg(target_os = "android")]
pub use android::OboeAudioFactory as PlatformAudioFactory;

/// Soft-clip a sample to the [-1.0, 1.0] range.
///
/// Samples within [-0.9, 0.9] pass through unchanged.  Beyond that
/// threshold the signal is smoothly compressed using `tanh` so it
/// asymptotically approaches +/-1.0 without ever exceeding it.  This
/// avoids the harsh distortion of hard clipping while preserving
/// dynamics for normal-level audio.
#[cfg(not(target_os = "android"))]
#[inline]
pub(crate) fn soft_clip(sample: f32) -> f32 {
    const KNEE: f32 = 0.9;
    if !sample.is_finite() {
        return if sample.is_nan() { 0.0 } else { sample.signum() };
    }
    if sample.abs() <= KNEE {
        return sample;
    }
    let sign = sample.signum();
    let excess = sample.abs() - KNEE;
    let compressed = KNEE + (1.0 - KNEE) * (excess / (1.0 - KNEE)).tanh();
    sign * compressed
}

#[cfg(not(target_os = "android"))]
pub(super) const MONO_48K_RATE: u32 = 48_000;

#[cfg(not(target_os = "android"))]
fn gcd_u32(mut a: u32, mut b: u32) -> u32 {
    while b != 0 {
        let r = a % b;
        a = b;
        b = r;
    }
    a.max(1)
}

/// Streaming exact-rational Catmull-Rom cubic resampler for mono `f32` audio.
///
/// Uses reduced integer ratio `(from_rate / gcd, to_rate / gcd)` so
/// long-running voice sessions never accumulate floating-point phase drift.
/// Catmull-Rom 4-point cubic interpolation ensures C1 continuous 1st derivatives,
/// eliminating the high-frequency imaging and harsh harmonic distortion of 2-point
/// linear interpolation.
#[cfg(not(target_os = "android"))]
#[derive(Debug)]
pub(super) struct MonoResampler {
    from: u64,
    to: u64,
    pos: u64,
    p0: f32,
    p1: f32,
    p2: f32,
    p3: f32,
    history_count: usize,
}

#[cfg(not(target_os = "android"))]
impl MonoResampler {
    pub(super) fn new(from_rate: u32, to_rate: u32) -> Self {
        let from_safe = from_rate.max(1);
        let to_safe = to_rate.max(1);
        let g = gcd_u32(from_safe, to_safe);
        Self {
            from: u64::from(from_safe / g),
            to: u64::from(to_safe / g),
            pos: 0,
            p0: 0.0,
            p1: 0.0,
            p2: 0.0,
            p3: 0.0,
            history_count: 0,
        }
    }

    pub(super) fn push(&mut self, sample: f32, mut emit: impl FnMut(f32)) {
        if self.from == self.to {
            emit(sample);
            return;
        }

        match self.history_count {
            0 => {
                self.p0 = sample;
                self.p1 = sample;
                self.p2 = sample;
                self.p3 = sample;
                self.history_count = 1;
                return;
            }
            1 => {
                self.p2 = sample;
                self.p3 = sample;
                self.history_count = 2;
                return;
            }
            2 => {
                self.p3 = sample;
                self.history_count = 3;
            }
            _ => {
                self.p0 = self.p1;
                self.p1 = self.p2;
                self.p2 = self.p3;
                self.p3 = sample;
            }
        }

        // Interpolate the interval [p1, p2] with left neighbor p0 and lookahead p3.
        let p0 = self.p0;
        let p1 = self.p1;
        let p2 = self.p2;
        let p3 = self.p3;

        let c0 = p1;
        let c1 = 0.5 * (p2 - p0);
        let c2 = p0 - 2.5 * p1 + 2.0 * p2 - 0.5 * p3;
        let c3 = 0.5 * (p3 - p0) + 1.5 * (p1 - p2);

        while self.pos < self.to {
            let t = self.pos as f32 / self.to as f32;
            let val = ((c3 * t + c2) * t + c1) * t + c0;
            emit(val);
            self.pos += self.from;
        }
        self.pos -= self.to;
    }
}

#[cfg(not(target_os = "android"))]
pub(super) fn device_id_of(device: &cpal::Device) -> Option<cpal::DeviceId> {
    use cpal::traits::DeviceTrait;
    device.id().ok()
}

#[cfg(not(target_os = "android"))]
pub(super) fn default_input_device_id() -> Option<cpal::DeviceId> {
    use cpal::traits::HostTrait;
    cpal::default_host()
        .default_input_device()
        .and_then(|d| device_id_of(&d))
}

#[cfg(not(target_os = "android"))]
pub(super) fn default_output_device_id() -> Option<cpal::DeviceId> {
    use cpal::traits::HostTrait;
    cpal::default_host()
        .default_output_device()
        .and_then(|d| device_id_of(&d))
}

#[cfg(not(target_os = "android"))]
pub(super) fn find_input_device_by_name(name: &str) -> Option<cpal::Device> {
    use cpal::traits::{DeviceTrait, HostTrait};
    cpal::default_host().input_devices().ok()?.find(|d| {
        d.description()
            .ok()
            .map(|desc| desc.name().to_string())
            .as_deref()
            == Some(name)
    })
}

#[cfg(not(target_os = "android"))]
pub(super) fn find_output_device_by_name(name: &str) -> Option<cpal::Device> {
    use cpal::traits::{DeviceTrait, HostTrait};
    cpal::default_host().output_devices().ok()?.find(|d| {
        d.description()
            .ok()
            .map(|desc| desc.name().to_string())
            .as_deref()
            == Some(name)
    })
}

/// Returns `true` when the active desktop audio stream should reopen on a new
/// device (either the OS default device changed while following default, or a
/// previously missing preferred device reappeared).
#[cfg(not(target_os = "android"))]
pub(super) fn should_switch_device(
    selected_name: Option<&str>,
    current_id: Option<&cpal::DeviceId>,
    using_fallback: bool,
    is_input: bool,
) -> bool {
    if let Some(name) = selected_name {
        if !using_fallback {
            return false;
        }
        let reappeared = if is_input {
            find_input_device_by_name(name).is_some()
        } else {
            find_output_device_by_name(name).is_some()
        };
        if reappeared {
            return true;
        }
    }
    let latest_default = if is_input {
        default_input_device_id()
    } else {
        default_output_device_id()
    };
    latest_default.is_some() && latest_default.as_ref() != current_id
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "unwrap is acceptable in test code")]
    use super::*;

    #[test]
    fn soft_clip_passes_through_below_knee() {
        for &v in &[0.0, 0.5, -0.5, 0.89, -0.89] {
            assert_eq!(soft_clip(v), v, "below knee should pass through unchanged");
        }
    }

    #[test]
    fn soft_clip_compresses_above_knee() {
        let out = soft_clip(1.2);
        assert!(out > 0.9, "should be above knee: {out}");
        assert!(out < 1.0, "should be below 1.0: {out}");
    }

    #[test]
    fn soft_clip_never_exceeds_one() {
        for i in 1..100 {
            let v = i as f32;
            assert!(soft_clip(v).abs() <= 1.0, "soft_clip({v}) exceeded 1.0");
            assert!(soft_clip(-v).abs() <= 1.0, "soft_clip({}) exceeded 1.0", -v);
        }
    }

    #[test]
    fn soft_clip_is_symmetric() {
        for &v in &[0.95, 1.0, 1.5, 3.0] {
            let pos = soft_clip(v);
            let neg = soft_clip(-v);
            assert!(
                (pos + neg).abs() < 1e-6,
                "asymmetric: soft_clip({v})={pos}, soft_clip({})={neg}", -v
            );
        }
    }

    #[test]
    fn soft_clip_handles_non_finite_safely() {
        assert_eq!(soft_clip(f32::NAN), 0.0);
        assert_eq!(soft_clip(f32::INFINITY), 1.0);
        assert_eq!(soft_clip(f32::NEG_INFINITY), -1.0);
    }

    #[cfg(not(target_os = "android"))]
    #[test]
    fn mono_resampler_passthrough_at_matching_rate() {
        let mut resampler = MonoResampler::new(48_000, 48_000);
        let input = [0.1_f32, -0.2, 0.35, 0.8];
        let mut out = Vec::new();
        for s in input {
            resampler.push(s, |y| out.push(y));
        }
        assert_eq!(out, input);
    }

    #[cfg(not(target_os = "android"))]
    #[test]
    fn mono_resampler_upsamples_16k_to_48k() {
        let mut resampler = MonoResampler::new(16_000, 48_000);
        let mut out = Vec::new();
        // 162 samples (160 intervals + 2 samples lookahead) -> 480 samples at 48 kHz.
        for i in 0..162 {
            resampler.push(i as f32 * 0.01, |y| out.push(y));
        }
        assert_eq!(out.len(), 480);
        assert!((out[0] - 0.0).abs() < 1e-6);
        assert!((out[3] - 0.01).abs() < 1e-6);
    }

    #[cfg(not(target_os = "android"))]
    #[test]
    fn mono_resampler_converts_44100_and_downsamples_96k() {
        let mut up = MonoResampler::new(44_100, 48_000);
        let mut out_up = Vec::new();
        // 44_100 intervals + 2 lookahead samples -> 48_000 samples exact.
        for i in 0..44_102 {
            up.push((i % 100) as f32 * 0.005, |y| out_up.push(y));
        }
        assert_eq!(out_up.len(), 48_000);

        let mut down = MonoResampler::new(96_000, 48_000);
        let mut out_down = Vec::new();
        for i in 0..962 {
            down.push(i as f32, |y| out_down.push(y));
        }
        assert_eq!(out_down.len(), 480);
        assert!((out_down[1] - 2.0).abs() < 1e-6);
    }

    #[cfg(not(target_os = "android"))]
    #[test]
    fn mono_resampler_four_point_catmull_rom_accuracy() {
        // Verify true 4-point Catmull-Rom interpolation on a smooth 1 kHz sine wave
        // upsampled from 16 kHz to 48 kHz.
        let mut resampler = MonoResampler::new(16_000, 48_000);
        let mut out = Vec::new();
        let freq = 1000.0_f32;
        for i in 0..202 {
            let x = (2.0 * std::f32::consts::PI * freq * (i as f32 / 16_000.0)).sin();
            resampler.push(x, |y| out.push(y));
        }
        // Skip first 6 samples (startup transient), verify steady-state RMS error < 0.01.
        let mut max_err = 0.0_f32;
        for (idx, &y) in out.iter().enumerate().skip(6).take(300) {
            let expected = (2.0 * std::f32::consts::PI * freq * (idx as f32 / 48_000.0)).sin();
            max_err = max_err.max((y - expected).abs());
        }
        assert!(max_err < 0.01, "expected smooth cubic sine interpolation, got max_err={max_err}");
    }
}
