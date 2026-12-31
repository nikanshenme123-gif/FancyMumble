//! Adaptive narrowband tonal / squeal suppressor (`TonalSuppressor`).
//!
//! Detects persistent narrowband tonal interference (such as 1 kHz USB power
//! frame-rate harmonics, 3.5 mm ground-loop whine, coil whine, or mild
//! feedback squeal) and cancels up to 8 simultaneous frequencies using
//! cascaded zero-latency RBJ biquad notch filters.
//!
//! Design highlights:
//! - **Pre-notch detection**: spectrum analysis reads the unfiltered input so
//!   notching a tone never tricks the detector into releasing it prematurely.
//! - **High frequency resolution**: 2048-point Hann-windowed real FFT
//!   (23.44 Hz/bin at 48 kHz) updated every 512 samples (10.67 ms), with
//!   log-magnitude parabolic interpolation (< 0.4 Hz frequency error).
//! - **Speech-safe gating**: requires >= 12.5 dB prominence above the local
//!   neighbor median (excluding `+/- 2` sidelobe bins), > -75 `dBFS` level,
//!   frequency >= 250 Hz (above speech fundamental), and continuous stability
//!   within `+/- 0.5` bin for >= 450 ms before locking.
//! - **Click-free zero-latency filtering**: time-domain biquads (`Q = 12`)
//!   with smooth 50 ms depth fade-in/fade-out and slow drift tracking.

use std::f32::consts::TAU;
use std::sync::Arc;

use realfft::num_complex::Complex32;
use realfft::{RealFftPlanner, RealToComplex};

use crate::audio::filter::AudioFilter;
use crate::audio::sample::{AudioFrame, SampleFormat};
use crate::error::Result;

/// FFT window length in samples (42.67 ms at 48 kHz, 23.44 Hz/bin).
const FFT_SIZE: usize = 2048;
/// Analysis hop interval in samples (10.67 ms at 48 kHz).
const HOP_SIZE: usize = 512;
/// Number of real-to-complex FFT output bins (`FFT_SIZE / 2 + 1`).
const NUM_BINS: usize = FFT_SIZE / 2 + 1;
/// Maximum simultaneous cascaded biquad notch filters.
const MAX_NOTCHES: usize = 8;
/// Maximum tracked candidate + locked tonal peaks.
const MAX_CANDIDATES: usize = 24;
/// Maximum peaks extracted from a single FFT hop.
const MAX_PEAKS_PER_HOP: usize = 16;
/// Bins skipped on each side of a peak to ignore Hann window sidelobes.
const NEIGHBOR_SKIP: usize = 2;
/// Neighbor bins sampled on each side for local median noise floor.
const NEIGHBOR_SPAN: usize = 6;
/// Total neighbor bins used for the local median (`2 * NEIGHBOR_SPAN`).
const NEIGHBOR_COUNT: usize = NEIGHBOR_SPAN * 2;
/// Consecutive missed hops tolerated before discarding an unlocked candidate.
const CANDIDATE_MAX_MISS_HOPS: u32 = 6;
/// Number of accumulated hit hops subtracted per missed hop for unlocked candidates.
const CANDIDATE_MISS_DECAY: u32 = 2;
/// Minimum frequency change in Hz before recomputing biquad coefficients.
const FREQ_UPDATE_EPS_HZ: f32 = 0.05;
/// EMA smoothing factor for unlocked candidate frequency refinement.
const CANDIDATE_FREQ_ALPHA: f32 = 0.25;
/// Slow EMA smoothing factor for locked notch frequency drift tracking.
const LOCKED_FREQ_ALPHA: f32 = 0.05;
/// Floor below which biquad output is flushed to zero to avoid denormals.
const DENORMAL_FLOOR: f32 = 1e-24;

/// Configuration for [`TonalSuppressor`].
#[derive(Debug, Clone)]
pub struct TonalSuppressorConfig {
    /// Audio sample rate in Hz. Default: `48_000.0`.
    pub sample_rate: f32,
    /// Minimum frequency in Hz monitored for tonal interference.
    /// Default: `250.0` (stays above the main human voice fundamental band).
    pub min_freq_hz: f32,
    /// Maximum frequency in Hz monitored for tonal interference.
    /// Default: `20_000.0`.
    pub max_freq_hz: f32,
    /// Required peak prominence above local median neighborhood in dB.
    /// Default: `12.5`.
    pub prominence_db: f32,
    /// Minimum peak level in `dBFS` (relative to full-scale sine wave).
    /// Default: `-75.0`.
    pub min_level_dbfs: f32,
    /// Continuous presence duration in ms required before locking a notch.
    /// Default: `450.0`.
    pub lock_time_ms: f32,
    /// Hold duration in ms after a tone disappears before releasing its notch.
    /// Default: `2_500.0`.
    pub release_time_ms: f32,
    /// Quality factor `Q` of each second-order RBJ biquad notch filter.
    /// Default: `12.0`.
    pub notch_q: f32,
    /// Smooth depth fade-in / fade-out duration in ms.
    /// Default: `50.0`.
    pub fade_time_ms: f32,
}

impl Default for TonalSuppressorConfig {
    fn default() -> Self {
        Self {
            sample_rate: 48_000.0,
            min_freq_hz: 250.0,
            max_freq_hz: 20_000.0,
            prominence_db: 12.5,
            min_level_dbfs: -75.0,
            lock_time_ms: 450.0,
            release_time_ms: 2_500.0,
            notch_q: 12.0,
            fade_time_ms: 50.0,
        }
    }
}

/// Normalized second-order biquad coefficients.
#[derive(Debug, Clone, Copy)]
struct NotchCoeffs {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
}

impl NotchCoeffs {
    const IDENTITY: Self = Self {
        b0: 1.0,
        b1: 0.0,
        b2: 0.0,
        a1: 0.0,
        a2: 0.0,
    };

    /// Compute second-order RBJ biquad notch coefficients for `freq_hz` and `q`.
    fn for_notch(freq_hz: f32, sample_rate: f32, q: f32) -> Self {
        let clamped_freq = freq_hz.clamp(20.0, sample_rate * 0.49);
        let safe_q = q.max(0.5);
        let omega = TAU * clamped_freq / sample_rate;
        let sin_w = omega.sin();
        let cos_w = omega.cos();
        let alpha = sin_w / (2.0 * safe_q);
        let inv_a0 = 1.0 / (1.0 + alpha);

        Self {
            b0: inv_a0,
            b1: (-2.0 * cos_w) * inv_a0,
            b2: inv_a0,
            a1: (-2.0 * cos_w) * inv_a0,
            a2: (1.0 - alpha) * inv_a0,
        }
    }
}

/// Single cascaded biquad notch slot with click-free depth envelope.
#[derive(Debug, Clone, Copy)]
struct NotchSlot {
    track_id: u64,
    freq_hz: f32,
    coeffs: NotchCoeffs,
    x1: f32,
    x2: f32,
    y1: f32,
    y2: f32,
    depth: f32,
    target_depth: f32,
}

impl NotchSlot {
    const INACTIVE: Self = Self {
        track_id: 0,
        freq_hz: 0.0,
        coeffs: NotchCoeffs::IDENTITY,
        x1: 0.0,
        x2: 0.0,
        y1: 0.0,
        y2: 0.0,
        depth: 0.0,
        target_depth: 0.0,
    };

    fn is_free(&self) -> bool {
        self.track_id == 0 && self.depth == 0.0 && self.target_depth == 0.0
    }

    fn assign(&mut self, track_id: u64, freq_hz: f32, sample_rate: f32, q: f32) {
        self.track_id = track_id;
        self.freq_hz = freq_hz;
        self.coeffs = NotchCoeffs::for_notch(freq_hz, sample_rate, q);
        self.x1 = 0.0;
        self.x2 = 0.0;
        self.y1 = 0.0;
        self.y2 = 0.0;
        self.depth = 0.0;
        self.target_depth = 1.0;
    }

    fn retune(&mut self, freq_hz: f32, sample_rate: f32, q: f32) {
        if (freq_hz - self.freq_hz).abs() > FREQ_UPDATE_EPS_HZ {
            self.freq_hz = freq_hz;
            self.coeffs = NotchCoeffs::for_notch(freq_hz, sample_rate, q);
        }
    }

    fn reset(&mut self) {
        *self = Self::INACTIVE;
    }

    #[inline]
    fn tick(&mut self, x: f32, fade_step: f32) -> f32 {
        if self.depth == 0.0 && self.target_depth == 0.0 {
            if self.track_id != 0 {
                self.reset();
            }
            return x;
        }

        // Advance smooth linear depth envelope.
        if self.depth < self.target_depth {
            self.depth = (self.depth + fade_step).min(self.target_depth);
        } else if self.depth > self.target_depth {
            self.depth = (self.depth - fade_step).max(self.target_depth);
        }

        let raw_y = self.coeffs.b0 * x
            + self.coeffs.b1 * self.x1
            + self.coeffs.b2 * self.x2
            - self.coeffs.a1 * self.y1
            - self.coeffs.a2 * self.y2;
        let y = if !raw_y.is_finite() || raw_y.abs() < DENORMAL_FLOOR {
            0.0
        } else {
            raw_y
        };

        self.x2 = self.x1;
        self.x1 = x;
        self.y2 = self.y1;
        self.y1 = y;

        let out = x + self.depth * (y - x);

        if self.depth == 0.0 && self.target_depth == 0.0 {
            self.track_id = 0;
            self.x1 = 0.0;
            self.x2 = 0.0;
            self.y1 = 0.0;
            self.y2 = 0.0;
        }

        out
    }
}

/// Persistent narrowband candidate or locked tonal track.
#[derive(Debug, Clone, Copy)]
struct ToneTrack {
    active: bool,
    id: u64,
    freq_hz: f32,
    power: f32,
    hit_hops: u32,
    miss_hops: u32,
    locked: bool,
    matched_this_hop: bool,
}

impl ToneTrack {
    const EMPTY: Self = Self {
        active: false,
        id: 0,
        freq_hz: 0.0,
        power: 0.0,
        hit_hops: 0,
        miss_hops: 0,
        locked: false,
        matched_this_hop: false,
    };
}

/// Zero-latency adaptive narrowband tonal suppressor implementing
/// [`AudioFilter`].
pub struct TonalSuppressor {
    config: TonalSuppressorConfig,
    sample_rate: f32,
    lock_hops: u32,
    release_hops: u32,
    fade_step: f32,
    fft: Arc<dyn RealToComplex<f32>>,
    window: Vec<f32>,
    ring_buf: Vec<f32>,
    ring_pos: usize,
    filled: usize,
    hop_counter: usize,
    fft_input: Vec<f32>,
    fft_output: Vec<Complex32>,
    fft_scratch: Vec<Complex32>,
    power_spectrum: Vec<f32>,
    tracks: [ToneTrack; MAX_CANDIDATES],
    next_track_id: u64,
    notches: [NotchSlot; MAX_NOTCHES],
    enabled: bool,
}

impl std::fmt::Debug for TonalSuppressor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TonalSuppressor")
            .field("sample_rate", &self.sample_rate)
            .field("active_notches", &self.active_notch_count())
            .field("enabled", &self.enabled)
            .finish_non_exhaustive()
    }
}

impl TonalSuppressor {
    /// Create a new adaptive tonal suppressor from `config`.
    pub fn new(config: &TonalSuppressorConfig) -> Self {
        let mut planner = RealFftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(FFT_SIZE);
        let scratch_len = fft.get_scratch_len();

        let window: Vec<f32> = (0..FFT_SIZE)
            .map(|i| 0.5 - 0.5 * (TAU * i as f32 / FFT_SIZE as f32).cos())
            .collect();

        let sample_rate = config.sample_rate.max(8_000.0);
        let (lock_hops, release_hops, fade_step) = compute_timing(config, sample_rate);

        Self {
            config: config.clone(),
            sample_rate,
            lock_hops,
            release_hops,
            fade_step,
            fft,
            window,
            ring_buf: vec![0.0; FFT_SIZE],
            ring_pos: 0,
            filled: 0,
            hop_counter: 0,
            fft_input: vec![0.0; FFT_SIZE],
            fft_output: vec![Complex32::new(0.0, 0.0); NUM_BINS],
            fft_scratch: vec![Complex32::new(0.0, 0.0); scratch_len],
            power_spectrum: vec![0.0; NUM_BINS],
            tracks: [ToneTrack::EMPTY; MAX_CANDIDATES],
            next_track_id: 1,
            notches: [NotchSlot::INACTIVE; MAX_NOTCHES],
            enabled: true,
        }
    }

    /// Number of notch slots currently engaged (`target_depth > 0`).
    pub fn active_notch_count(&self) -> usize {
        self.notches
            .iter()
            .filter(|slot| slot.target_depth > 0.0)
            .count()
    }

    fn update_sample_rate(&mut self, new_rate: f32) {
        let clamped = new_rate.max(8_000.0);
        if (clamped - self.sample_rate).abs() <= 1.0 {
            return;
        }
        self.sample_rate = clamped;
        let (lock_hops, release_hops, fade_step) = compute_timing(&self.config, clamped);
        self.lock_hops = lock_hops;
        self.release_hops = release_hops;
        self.fade_step = fade_step;
        for slot in &mut self.notches {
            if slot.track_id != 0 {
                slot.coeffs = NotchCoeffs::for_notch(slot.freq_hz, clamped, self.config.notch_q);
            }
        }
    }

    /// Run a 2048-point Hann FFT on the pre-notch ring buffer, extract
    /// prominent narrowband peaks, update tracks, and sync notch slots.
    fn analyze_ring_buffer(&mut self) {
        let (newer, older) = self.ring_buf.split_at(self.ring_pos);
        let (fft_first, fft_second) = self.fft_input.split_at_mut(older.len());
        let (win_first, win_second) = self.window.split_at(older.len());
        for ((dst, &src), &w) in fft_first.iter_mut().zip(older.iter()).zip(win_first.iter()) {
            *dst = src * w;
        }
        for ((dst, &src), &w) in fft_second
            .iter_mut()
            .zip(newer.iter())
            .zip(win_second.iter())
        {
            *dst = src * w;
        }

        if self
            .fft
            .process_with_scratch(
                &mut self.fft_input,
                &mut self.fft_output,
                &mut self.fft_scratch,
            )
            .is_err()
        {
            return;
        }

        // Normalize so a full-scale sine wave (amplitude 1.0) has power ~1.0 (0 dBFS).
        let amp_scale = 4.0 / FFT_SIZE as f32;
        let power_scale = amp_scale * amp_scale;
        for (dst, c) in self.power_spectrum.iter_mut().zip(self.fft_output.iter()) {
            *dst = (c.re * c.re + c.im * c.im) * power_scale;
        }

        let (peaks, peak_count) = self.detect_peaks();
        self.update_tracks(&peaks[..peak_count]);
        self.sync_notches();
    }

    fn detect_peaks(&self) -> ([(f32, f32); MAX_PEAKS_PER_HOP], usize) {
        let bin_hz = self.sample_rate / FFT_SIZE as f32;
        let margin = NEIGHBOR_SKIP + NEIGHBOR_SPAN;
        let min_bin = ((self.config.min_freq_hz / bin_hz).ceil() as usize).max(margin);
        let max_freq = self.config.max_freq_hz.min(self.sample_rate * 0.48);
        let max_bin = ((max_freq / bin_hz).floor() as usize).min(NUM_BINS - 1 - margin);

        let mut peaks = [(0.0_f32, 0.0_f32); MAX_PEAKS_PER_HOP];
        let mut count = 0_usize;
        if min_bin > max_bin {
            return (peaks, 0);
        }

        let min_power = 10.0_f32.powf(self.config.min_level_dbfs / 10.0);
        let prom_ratio = 10.0_f32.powf(self.config.prominence_db / 10.0);

        for k in min_bin..=max_bin {
            let p = self.power_spectrum[k];
            if p < min_power || p <= self.power_spectrum[k - 1] || p < self.power_spectrum[k + 1] {
                continue;
            }
            let local_med = local_neighbor_median(&self.power_spectrum, k).max(1e-12);
            if p / local_med < prom_ratio {
                continue;
            }
            let freq_hz = parabolic_peak_freq(&self.power_spectrum, k, bin_hz);
            insert_peak(&mut peaks, &mut count, freq_hz, p);
        }

        (peaks, count)
    }

    fn update_tracks(&mut self, peaks: &[(f32, f32)]) {
        let bin_hz = self.sample_rate / FFT_SIZE as f32;
        let match_tol_hz = 0.5 * bin_hz;
        let dedup_tol_hz = 0.8 * bin_hz;

        for track in &mut self.tracks {
            track.matched_this_hop = false;
        }

        for &(peak_freq, peak_power) in peaks {
            if let Some(idx) = self.find_matching_track(peak_freq, match_tol_hz) {
                let track = &mut self.tracks[idx];
                track.matched_this_hop = true;
                track.miss_hops = 0;
                track.hit_hops = track.hit_hops.saturating_add(1);
                track.power = peak_power;
                let alpha = if track.locked {
                    LOCKED_FREQ_ALPHA
                } else {
                    CANDIDATE_FREQ_ALPHA
                };
                track.freq_hz += alpha * (peak_freq - track.freq_hz);
                if !track.locked && track.hit_hops >= self.lock_hops {
                    track.locked = true;
                }
            } else if !self.has_nearby_track(peak_freq, dedup_tol_hz) {
                self.spawn_candidate(peak_freq, peak_power);
            }
        }

        self.age_unmatched_tracks();
    }

    fn find_matching_track(&self, freq_hz: f32, tol_hz: f32) -> Option<usize> {
        let mut best_idx = None;
        let mut best_dist = tol_hz;
        for (i, track) in self.tracks.iter().enumerate() {
            if !track.active || track.matched_this_hop {
                continue;
            }
            let dist = (track.freq_hz - freq_hz).abs();
            if dist <= best_dist {
                best_dist = dist;
                best_idx = Some(i);
            }
        }
        best_idx
    }

    fn has_nearby_track(&self, freq_hz: f32, tol_hz: f32) -> bool {
        self.tracks
            .iter()
            .any(|t| t.active && (t.freq_hz - freq_hz).abs() <= tol_hz)
    }

    fn spawn_candidate(&mut self, freq_hz: f32, power: f32) {
        let target_idx = self
            .tracks
            .iter()
            .position(|t| !t.active)
            .or_else(|| self.find_weakest_unlocked_track(power));

        let Some(idx) = target_idx else {
            return;
        };

        let id = self.next_track_id;
        self.next_track_id = self.next_track_id.wrapping_add(1).max(1);
        self.tracks[idx] = ToneTrack {
            active: true,
            id,
            freq_hz,
            power,
            hit_hops: 1,
            miss_hops: 0,
            locked: false,
            matched_this_hop: true,
        };
    }

    fn find_weakest_unlocked_track(&self, incoming_power: f32) -> Option<usize> {
        let mut weakest_idx = None;
        let mut weakest_power = incoming_power;
        for (i, track) in self.tracks.iter().enumerate() {
            if track.active && !track.locked && track.power < weakest_power {
                weakest_power = track.power;
                weakest_idx = Some(i);
            }
        }
        weakest_idx
    }

    fn age_unmatched_tracks(&mut self) {
        for track in &mut self.tracks {
            if !track.active || track.matched_this_hop {
                continue;
            }
            track.miss_hops = track.miss_hops.saturating_add(1);
            if track.locked {
                if track.miss_hops >= self.release_hops {
                    *track = ToneTrack::EMPTY;
                }
            } else if track.miss_hops > CANDIDATE_MAX_MISS_HOPS
                || track.hit_hops <= CANDIDATE_MISS_DECAY
            {
                *track = ToneTrack::EMPTY;
            } else {
                track.hit_hops = track.hit_hops.saturating_sub(CANDIDATE_MISS_DECAY);
            }
        }
    }

    fn sync_notches(&mut self) {
        let (selected, selected_count) = self.select_top_locked_tracks();
        let top = &selected[..selected_count];

        // Update existing slots or begin smooth fade-out if no longer selected.
        for slot in &mut self.notches {
            if slot.track_id == 0 {
                continue;
            }
            if let Some(&(_, freq_hz)) = top.iter().find(|&&(id, _)| id == slot.track_id) {
                slot.target_depth = 1.0;
                slot.retune(freq_hz, self.sample_rate, self.config.notch_q);
            } else if slot.depth == 0.0 {
                slot.reset();
            } else {
                slot.target_depth = 0.0;
            }
        }

        // Assign newly locked tracks to any free notch slots.
        for &(track_id, freq_hz) in top {
            let already_assigned = self.notches.iter().any(|s| s.track_id == track_id);
            if already_assigned {
                continue;
            }
            if let Some(slot) = self.notches.iter_mut().find(|s| s.is_free()) {
                slot.assign(track_id, freq_hz, self.sample_rate, self.config.notch_q);
            }
        }
    }

    fn select_top_locked_tracks(&self) -> ([(u64, f32); MAX_NOTCHES], usize) {
        let mut selected = [(0_u64, 0.0_f32); MAX_NOTCHES];
        let mut powers = [0.0_f32; MAX_NOTCHES];
        let mut count = 0_usize;

        for track in &self.tracks {
            if !track.active || !track.locked {
                continue;
            }
            if count < MAX_NOTCHES {
                selected[count] = (track.id, track.freq_hz);
                powers[count] = track.power;
                count += 1;
            } else if let Some((min_idx, &min_pow)) = powers
                .iter()
                .enumerate()
                .min_by(|a, b| a.1.total_cmp(b.1))
            {
                if track.power > min_pow {
                    selected[min_idx] = (track.id, track.freq_hz);
                    powers[min_idx] = track.power;
                }
            }
        }

        (selected, count)
    }
}

impl AudioFilter for TonalSuppressor {
    fn name(&self) -> &str {
        "TonalSuppressor"
    }

    fn process(&mut self, frame: &mut AudioFrame) -> Result<()> {
        if frame.format.sample_format != SampleFormat::F32
            || frame.format.channels != 1
            || frame.format.sample_rate == 0
        {
            return Ok(());
        }

        self.update_sample_rate(frame.format.sample_rate as f32);

        let samples = frame.as_f32_samples_mut();
        for sample in samples.iter_mut() {
            let dry = if sample.is_finite() { *sample } else { 0.0 };

            // 1. Feed pre-notch dry sample into the analysis ring buffer.
            self.ring_buf[self.ring_pos] = dry;
            self.ring_pos = (self.ring_pos + 1) % FFT_SIZE;
            if self.filled < FFT_SIZE {
                self.filled += 1;
            }
            self.hop_counter += 1;
            if self.filled >= FFT_SIZE && self.hop_counter >= HOP_SIZE {
                self.hop_counter = 0;
                self.analyze_ring_buffer();
            }

            // 2. Run cascaded zero-latency biquad notch filters.
            let mut y = dry;
            for slot in &mut self.notches {
                y = slot.tick(y, self.fade_step);
            }
            *sample = y;
        }

        Ok(())
    }

    fn reset(&mut self) {
        self.ring_buf.fill(0.0);
        self.ring_pos = 0;
        self.filled = 0;
        self.hop_counter = 0;
        self.tracks = [ToneTrack::EMPTY; MAX_CANDIDATES];
        for slot in &mut self.notches {
            slot.reset();
        }
    }

    fn is_enabled(&self) -> bool {
        self.enabled
    }

    fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }
}

fn compute_timing(config: &TonalSuppressorConfig, sample_rate: f32) -> (u32, u32, f32) {
    let hop_ms = (HOP_SIZE as f32 / sample_rate) * 1000.0;
    let lock_hops = ((config.lock_time_ms / hop_ms).round() as u32).max(1);
    let release_hops = ((config.release_time_ms / hop_ms).round() as u32).max(1);
    let fade_samples = (config.fade_time_ms * 0.001 * sample_rate).max(1.0);
    let fade_step = 1.0 / fade_samples;
    (lock_hops, release_hops, fade_step)
}

fn local_neighbor_median(power: &[f32], k: usize) -> f32 {
    let mut buf = [0.0_f32; NEIGHBOR_COUNT];
    let left_start = k - NEIGHBOR_SKIP - NEIGHBOR_SPAN;
    let left_end = k - NEIGHBOR_SKIP;
    let right_start = k + NEIGHBOR_SKIP + 1;
    let right_end = right_start + NEIGHBOR_SPAN;
    buf[..NEIGHBOR_SPAN].copy_from_slice(&power[left_start..left_end]);
    buf[NEIGHBOR_SPAN..].copy_from_slice(&power[right_start..right_end]);
    buf.sort_unstable_by(f32::total_cmp);
    0.5 * (buf[NEIGHBOR_SPAN - 1] + buf[NEIGHBOR_SPAN])
}

fn parabolic_peak_freq(power: &[f32], k: usize, bin_hz: f32) -> f32 {
    let y_prev = power[k - 1].max(1e-20).ln();
    let y_curr = power[k].max(1e-20).ln();
    let y_next = power[k + 1].max(1e-20).ln();
    let denom = y_prev - 2.0 * y_curr + y_next;
    let delta = if denom.abs() > 1e-12 {
        (0.5 * (y_prev - y_next) / denom).clamp(-0.5, 0.5)
    } else {
        0.0
    };
    (k as f32 + delta) * bin_hz
}

fn insert_peak(
    peaks: &mut [(f32, f32); MAX_PEAKS_PER_HOP],
    count: &mut usize,
    freq_hz: f32,
    power: f32,
) {
    if *count < MAX_PEAKS_PER_HOP {
        peaks[*count] = (freq_hz, power);
        *count += 1;
        return;
    }
    if let Some((min_idx, &(_, min_pow))) = peaks
        .iter()
        .enumerate()
        .min_by(|a, b| a.1 .1.total_cmp(&b.1 .1))
    {
        if power > min_pow {
            peaks[min_idx] = (freq_hz, power);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::sample::AudioFormat;

    const SAMPLE_RATE: f32 = 48_000.0;
    const FRAME_LEN: usize = 960; // 20 ms at 48 kHz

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
        let sum: f32 = samples.iter().map(|&s| s * s).sum();
        (sum / samples.len() as f32).sqrt()
    }

    fn attenuation_db(in_rms: f32, out_rms: f32) -> f32 {
        20.0 * (in_rms / out_rms.max(1e-12)).log10()
    }

    fn run_sine_attenuation_db(freqs: &[f32], amp_per_tone: f32) -> Result<f32> {
        let mut filter = TonalSuppressor::new(&TonalSuppressorConfig::default());
        let total_frames = 60; // 1.2 s (enough for 450 ms lock + 50 ms fade + settle)
        let mut sample_idx = 0_usize;
        let mut last_in_rms = 0.0_f32;
        let mut last_out_rms = 0.0_f32;

        for frame_i in 0..total_frames {
            let mut buf = vec![0.0_f32; FRAME_LEN];
            for s in &mut buf {
                let t = sample_idx as f32 / SAMPLE_RATE;
                let mut val = 0.0_f32;
                for &f in freqs {
                    val += (TAU * f * t).sin() * amp_per_tone;
                }
                *s = val;
                sample_idx += 1;
            }
            let in_r = rms(&buf);
            let mut frame = make_frame(&buf);
            filter.process(&mut frame)?;
            if frame_i >= total_frames - 5 {
                last_in_rms = in_r;
                last_out_rms = rms(frame.as_f32_samples());
            }
        }

        Ok(attenuation_db(last_in_rms, last_out_rms))
    }

    #[test]
    fn suppresses_single_tones_by_at_least_30db() -> Result<()> {
        for &freq in &[1_000.0_f32, 3_450.0, 8_000.0] {
            let db = run_sine_attenuation_db(&[freq], 0.25)?;
            assert!(
                db >= 30.0,
                "Expected >= 30 dB attenuation at {freq} Hz, got {db:.1} dB"
            );
        }
        Ok(())
    }

    #[test]
    fn suppresses_usb_harmonic_comb_by_at_least_30db() -> Result<()> {
        let db = run_sine_attenuation_db(&[1_000.0, 2_000.0, 4_000.0, 8_000.0], 0.12)?;
        assert!(
            db >= 30.0,
            "Expected >= 30 dB attenuation on 1+2+4+8 kHz comb, got {db:.1} dB"
        );
        Ok(())
    }

    #[test]
    fn preserves_natural_modulated_speech() -> Result<()> {
        let mut filter = TonalSuppressor::new(&TonalSuppressorConfig::default());
        let total_frames = 150; // 3.0 s of speech
        let mut phase = 0.0_f32;
        let mut total_in_sq = 0.0_f64;
        let mut total_out_sq = 0.0_f64;
        let mut sample_idx = 0_usize;

        for _ in 0..total_frames {
            let mut buf = vec![0.0_f32; FRAME_LEN];
            for s in &mut buf {
                let t = sample_idx as f32 / SAMPLE_RATE;
                // Natural intonation sweep between 150 Hz and 230 Hz + syllable pauses.
                let f0 = 190.0 + 40.0 * (TAU * 0.8 * t).sin() + 8.0 * (TAU * 4.5 * t).sin();
                phase += TAU * f0 / SAMPLE_RATE;
                if phase > TAU * 1024.0 {
                    phase -= TAU * 1024.0;
                }
                let syllable_env = (0.5 + 0.5 * (TAU * 3.2 * t).sin()).powf(1.5);
                // Rich harmonic speech spectrum (harmonics 1..=8 with formant roll-off).
                let mut voice = 0.0_f32;
                for h in 1..=8_u32 {
                    let hf = h as f32;
                    let gain = 1.0 / (hf * hf.sqrt());
                    voice += (phase * hf).sin() * gain;
                }
                let val = voice * syllable_env * 0.15;
                *s = val;
                total_in_sq += f64::from(val * val);
                sample_idx += 1;
            }
            let mut frame = make_frame(&buf);
            filter.process(&mut frame)?;
            for &out in frame.as_f32_samples() {
                total_out_sq += f64::from(out * out);
            }
        }

        let in_rms = (total_in_sq / (total_frames * FRAME_LEN) as f64).sqrt() as f32;
        let out_rms = (total_out_sq / (total_frames * FRAME_LEN) as f64).sqrt() as f32;
        let loss_db = attenuation_db(in_rms, out_rms);

        assert_eq!(
            filter.active_notch_count(),
            0,
            "Natural speech must not trigger false notch locks"
        );
        assert!(
            loss_db.abs() < 1.5,
            "Natural speech RMS attenuation must stay < 1.5 dB, got {loss_db:.2} dB"
        );
        Ok(())
    }

    #[test]
    fn releases_smoothly_and_resets_without_clicks() -> Result<()> {
        let mut filter = TonalSuppressor::new(&TonalSuppressorConfig::default());
        let mut sample_idx = 0_usize;
        let mut max_step_during_lock = 0.0_f32;
        let mut prev_sample = 0.0_f32;

        // 1. Feed 1 kHz tone for 1.0 s (locks and fades in).
        for _ in 0..50 {
            let mut buf = vec![0.0_f32; FRAME_LEN];
            for s in &mut buf {
                let t = sample_idx as f32 / SAMPLE_RATE;
                *s = (TAU * 1_000.0 * t).sin() * 0.25;
                sample_idx += 1;
            }
            let mut frame = make_frame(&buf);
            filter.process(&mut frame)?;
            for &out in frame.as_f32_samples() {
                max_step_during_lock = max_step_during_lock.max((out - prev_sample).abs());
                prev_sample = out;
            }
        }
        assert_eq!(filter.active_notch_count(), 1);
        assert!(
            max_step_during_lock < 0.08,
            "Lock-in should not produce large click spikes; max step={max_step_during_lock:.4}"
        );

        // 2. Feed 3.2 s of silence -> notch must release cleanly.
        let silence = vec![0.0_f32; FRAME_LEN];
        let mut max_step_during_release = 0.0_f32;
        for _ in 0..160 {
            let mut frame = make_frame(&silence);
            filter.process(&mut frame)?;
            for &out in frame.as_f32_samples() {
                max_step_during_release = max_step_during_release.max((out - prev_sample).abs());
                prev_sample = out;
            }
        }
        assert_eq!(
            filter.active_notch_count(),
            0,
            "Notch should release after tone disappears for > 2.5 s"
        );
        assert!(
            max_step_during_release < 0.05,
            "Release should not pop; max step={max_step_during_release:.4}"
        );

        // 3. Reset leaves filter clean and produces zero on silence.
        filter.reset();
        let mut frame = make_frame(&silence);
        filter.process(&mut frame)?;
        assert!(rms(frame.as_f32_samples()) < 1e-6);
        Ok(())
    }
}
