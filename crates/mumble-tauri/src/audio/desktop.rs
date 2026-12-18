//! Cpal-based audio capture and mixing playback implementations.
//!
//! Bridges the OS audio subsystem (via `cpal`) to the protocol
//! library's [`AudioCapture`] trait and the [`MixingPlayback`] trait
//! so that real hardware can be driven by the mixer infrastructure.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use tracing::{debug, error, warn};

use mumble_protocol::audio::capture::AudioCapture;
use mumble_protocol::audio::sample::{AudioFormat, AudioFrame};
use mumble_protocol::error::{Error, Result};

use super::{
    device_id_of, find_input_device_by_name, find_output_device_by_name, should_switch_device,
    MonoResampler, MONO_48K_RATE,
};

const DEVICE_CHECK_INTERVAL: Duration = Duration::from_millis(2_000);
const RECONNECT_MIN_BACKOFF: Duration = Duration::from_millis(250);
const RECONNECT_MAX_BACKOFF: Duration = Duration::from_millis(2_000);

// -- Capture --------------------------------------------------------

/// Captures microphone input via cpal and makes it available as
/// [`AudioFrame`]s through the [`AudioCapture`] trait.
///
/// Internally a cpal input stream pushes samples into a lock-based
/// ring buffer. [`read_frame`](AudioCapture::read_frame) drains
/// exactly one frame's worth of samples (960 @ 48 kHz = 20 ms).
pub struct CpalCapture {
    format: AudioFormat,
    /// Samples per channel per frame (e.g. 960 for 20 ms @ 48 kHz).
    frame_size: usize,
    sequence: u64,
    buffer: Arc<Mutex<VecDeque<f32>>>,
    _monitor_thread: Option<thread::JoinHandle<()>>,
    running: Arc<AtomicBool>,
    wake: Arc<(Mutex<()>, Condvar)>,
    device_name: Option<String>,
    /// Live input volume multiplier (`f32` bits in `AtomicU32`).
    volume: Arc<AtomicU32>,
    /// Suppresses repeated overflow warnings from the cpal callback.
    /// Set to `true` on first overflow, cleared when the consumer
    /// catches up in `read_frame`.
    overflow_warned: Arc<AtomicBool>,
}

impl Drop for CpalCapture {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

impl CpalCapture {
    /// Create a new capture source.
    ///
    /// * `device_name` - choose a specific device, or `None` for default.
    /// * `frame_size` - samples per channel per frame (480 for Mumble).
    /// * `volume` - shared atomic volume multiplier (f32 bits as u32).
    pub fn new(device_name: Option<&str>, frame_size: usize, volume: Arc<AtomicU32>) -> Result<Self> {
        let host = cpal::default_host();

        let device = if let Some(name) = device_name {
            find_input_device_by_name(name)
                .ok_or_else(|| Error::InvalidState(format!("Input device '{name}' not found")))?
        } else {
            host.default_input_device()
                .ok_or_else(|| Error::InvalidState("No default input device".into()))?
        };

        // Verify the device exposes a valid default config before starting.
        let _ = device
            .default_input_config()
            .map_err(|e| Error::InvalidState(e.to_string()))?;

        Ok(Self {
            format: AudioFormat::MONO_48KHZ_F32,
            frame_size,
            sequence: 0,
            buffer: Arc::new(Mutex::new(VecDeque::with_capacity(9_600))),
            _monitor_thread: None,
            running: Arc::new(AtomicBool::new(false)),
            wake: Arc::new((Mutex::new(()), Condvar::new())),
            device_name: device_name.map(str::to_owned),
            volume,
            overflow_warned: Arc::new(AtomicBool::new(false)),
        })
    }
}

fn handle_cpal_input(
    buffer: &Arc<Mutex<VecDeque<f32>>>,
    data: &[f32],
    hw_channels: u16,
    resampler: &mut MonoResampler,
    overflow_warned: &Arc<AtomicBool>,
) {
    let Ok(mut buf) = buffer.lock() else { return };
    if hw_channels == 1 {
        for &s in data {
            resampler.push(s, |out| buf.push_back(out));
        }
    } else {
        for chunk in data.chunks(hw_channels as usize) {
            let sum: f32 = chunk.iter().sum();
            resampler.push(sum / hw_channels as f32, |out| buf.push_back(out));
        }
    }
    const MAX_SAMPLES: usize = 9_600;
    if buf.len() > MAX_SAMPLES {
        if !overflow_warned.swap(true, Ordering::Relaxed) {
            warn!("cpal capture buffer overflow, discarding oldest samples");
        }
        let excess = buf.len() - MAX_SAMPLES;
        let _ = buf.drain(..excess);
    }
}

impl AudioCapture for CpalCapture {
    fn format(&self) -> AudioFormat {
        self.format
    }

    fn read_frame(&mut self) -> Result<AudioFrame> {
        let mut buf = self
            .buffer
            .lock()
            .map_err(|e| Error::InvalidState(e.to_string()))?;

        if buf.len() < self.frame_size {
            return Err(Error::NotEnoughSamples);
        }

        // If the buffer has accumulated significantly more than one
        // frame, the encoding loop fell behind.  Skip old audio to
        // avoid sending stale voice packets.
        let max_queued = self.frame_size * 5; // ~100 ms at 48 kHz
        if buf.len() > max_queued {
            let excess = buf.len() - self.frame_size;
            warn!(
                "capture buffer overflow: {} samples ({:.0} ms), dropping {} stale samples",
                buf.len(),
                buf.len() as f32 / 48.0,
                excess,
            );
            let _ = buf.drain(..excess);
        }

        self.overflow_warned.store(false, Ordering::Relaxed);

        let vol = f32::from_bits(self.volume.load(Ordering::Relaxed));
        let mut data = Vec::with_capacity(self.frame_size * 4);
        for s in buf.drain(..self.frame_size) {
            data.extend_from_slice(&(s * vol).to_ne_bytes());
        }

        self.sequence += 1;
        Ok(AudioFrame {
            data,
            format: self.format,
            sequence: self.sequence,
            is_silent: false,
        })
    }

    fn discard_pending(&mut self) {
        if let Ok(mut buf) = self.buffer.lock() {
            buf.clear();
        }
        self.overflow_warned.store(false, Ordering::Relaxed);
    }

    fn start(&mut self) -> Result<()> {
        let _ = self.stop();
        if let Ok(mut buf) = self.buffer.lock() {
            buf.clear();
        }
        self.running.store(true, Ordering::Release);

        let (init_tx, init_rx) = mpsc::sync_channel::<Result<()>>(1);
        let device_name = self.device_name.clone();
        let buffer = self.buffer.clone();
        let overflow_warned = self.overflow_warned.clone();
        let running = self.running.clone();
        let wake = self.wake.clone();

        let handle = thread::Builder::new()
            .name("cpal-capture-monitor".into())
            .spawn(move || {
                cpal_capture_supervisor(device_name, buffer, overflow_warned, running, wake, init_tx)
            })
            .map_err(|e| Error::InvalidState(format!("Spawn cpal capture monitor: {e}")))?;

        match init_rx.recv() {
            Ok(Ok(())) => {
                self._monitor_thread = Some(handle);
                Ok(())
            }
            Ok(Err(e)) => {
                self.running.store(false, Ordering::Release);
                self.wake.1.notify_all();
                let _ = handle.join();
                Err(e)
            }
            Err(_) => {
                self.running.store(false, Ordering::Release);
                self.wake.1.notify_all();
                let _ = handle.join();
                Err(Error::InvalidState(
                    "cpal capture monitor exited during init".into(),
                ))
            }
        }
    }

    fn stop(&mut self) -> Result<()> {
        self.running.store(false, Ordering::Release);
        self.wake.1.notify_all();
        if let Some(handle) = self._monitor_thread.take() {
            let _ = handle.join();
        }
        if let Ok(mut buf) = self.buffer.lock() {
            buf.clear();
        }
        Ok(())
    }
}

fn resolve_input_device(device_name: Option<&str>) -> Result<(cpal::Device, bool)> {
    let host = cpal::default_host();
    if let Some(name) = device_name {
        if let Some(device) = find_input_device_by_name(name) {
            return Ok((device, false));
        }
        warn!("cpal capture: selected input '{name}' missing, falling back to default");
        let default = host
            .default_input_device()
            .ok_or_else(|| Error::InvalidState("No default input device".into()))?;
        return Ok((default, true));
    }
    let default = host
        .default_input_device()
        .ok_or_else(|| Error::InvalidState("No default input device".into()))?;
    Ok((default, false))
}

fn open_cpal_input_stream(
    device_name: Option<&str>,
    buffer: &Arc<Mutex<VecDeque<f32>>>,
    overflow_warned: &Arc<AtomicBool>,
    stream_error: &Arc<AtomicBool>,
    wake: &Arc<(Mutex<()>, Condvar)>,
) -> Result<(cpal::Stream, Option<cpal::DeviceId>, bool)> {
    let (device, using_fallback) = resolve_input_device(device_name)?;
    let device_id = device_id_of(&device);
    let default_cfg = device
        .default_input_config()
        .map_err(|e| Error::InvalidState(e.to_string()))?;
    let hw_channels = default_cfg.channels();
    let hw_rate = default_cfg.sample_rate();
    debug!("cpal input opened: rate={hw_rate} Hz, channels={hw_channels}");

    let stream_config = cpal::StreamConfig {
        channels: hw_channels,
        sample_rate: hw_rate,
        buffer_size: cpal::BufferSize::Default,
    };

    let buffer = buffer.clone();
    let overflow_warned = overflow_warned.clone();
    let mut resampler = MonoResampler::new(hw_rate, MONO_48K_RATE);
    let err_flag = stream_error.clone();
    let wake_cb = wake.clone();

    let stream = device
        .build_input_stream(
            &stream_config,
            move |data: &[f32], _: &cpal::InputCallbackInfo| {
                handle_cpal_input(&buffer, data, hw_channels, &mut resampler, &overflow_warned);
            },
            move |err| {
                error!("cpal input error: {err}");
                err_flag.store(true, Ordering::Release);
                wake_cb.1.notify_all();
            },
            None,
        )
        .map_err(|e| Error::InvalidState(e.to_string()))?;

    stream
        .play()
        .map_err(|e| Error::InvalidState(e.to_string()))?;

    Ok((stream, device_id, using_fallback))
}

fn cpal_capture_supervisor(
    device_name: Option<String>,
    buffer: Arc<Mutex<VecDeque<f32>>>,
    overflow_warned: Arc<AtomicBool>,
    running: Arc<AtomicBool>,
    wake: Arc<(Mutex<()>, Condvar)>,
    init_tx: SyncSender<Result<()>>,
) {
    let stream_error = Arc::new(AtomicBool::new(false));
    let (mut stream, mut active_id, mut using_fallback) = match open_cpal_input_stream(
        device_name.as_deref(),
        &buffer,
        &overflow_warned,
        &stream_error,
        &wake,
    ) {
        Ok((s, id, fb)) => {
            let _ = init_tx.send(Ok(()));
            (Some(s), id, fb)
        }
        Err(e) => {
            let _ = init_tx.send(Err(e));
            return;
        }
    };

    let mut backoff = RECONNECT_MIN_BACKOFF;
    while running.load(Ordering::Acquire) {
        let wait_time = if stream.is_some() {
            DEVICE_CHECK_INTERVAL
        } else {
            backoff
        };
        if let Ok(guard) = wake.0.lock() {
            let _ = wake.1.wait_timeout(guard, wait_time);
        }
        if !running.load(Ordering::Acquire) {
            break;
        }

        let had_error = stream_error.swap(false, Ordering::AcqRel);
        let switch = had_error
            || stream.is_none()
            || should_switch_device(
                device_name.as_deref(),
                active_id.as_ref(),
                using_fallback,
                true,
            );
        if !switch {
            continue;
        }

        if stream.take().is_some() {
            warn!("cpal capture: input route changed or disconnected, reopening stream");
        }
        stream_error.store(false, Ordering::Release);

        match open_cpal_input_stream(
            device_name.as_deref(),
            &buffer,
            &overflow_warned,
            &stream_error,
            &wake,
        ) {
            Ok((s, id, fb)) => {
                stream = Some(s);
                active_id = id;
                using_fallback = fb;
                backoff = RECONNECT_MIN_BACKOFF;
            }
            Err(e) => {
                debug!("cpal capture reopen failed ({e}); retrying in {backoff:?}");
                backoff = (backoff * 2).min(RECONNECT_MAX_BACKOFF);
            }
        }
    }
}

// -- Factory -------------------------------------------------------

/// Desktop audio device factory backed by cpal.
pub struct CpalAudioFactory;

impl super::AudioDeviceFactory for CpalAudioFactory {
    fn create_capture(
        device_name: Option<&str>,
        frame_size: usize,
        volume: Arc<AtomicU32>,
    ) -> std::result::Result<Box<dyn AudioCapture>, String> {
        CpalCapture::new(device_name, frame_size, volume)
            .map(|c| Box::new(c) as _)
            .map_err(|e| format!("Capture init: {e}"))
    }

    fn create_mixing_playback(
        device_name: Option<&str>,
        volume: Arc<AtomicU32>,
        buffers: mumble_protocol::audio::mixer::SpeakerBuffers,
        speaker_volumes: mumble_protocol::audio::mixer::SpeakerVolumes,
    ) -> std::result::Result<Box<dyn super::MixingPlayback>, String> {
        CpalMixingPlayback::new(device_name, volume, buffers, speaker_volumes)
            .map(|c| Box::new(c) as _)
            .map_err(|e| format!("Mixing playback init: {e}"))
    }
}

// -- Mixing playback -----------------------------------------------

/// Batch-drain up to `mono_needed` samples from every active speaker
/// into `mixed_buf` (summed/mixed).
///
/// Per-speaker volume is applied from `speaker_vols` (0.0-2.0,
/// defaulting to 1.0 when absent).
///
/// Returns `(had_data, valid_count, max_buf_before)`: whether any
/// speaker contributed, the number of valid mixed samples (max drained
/// from any single speaker), and the maximum buffer level across all
/// speakers before draining.  Positions beyond `valid_count` in
/// `mixed_buf` are zero and should be treated as underrun by the caller.
pub(super) fn batch_drain_speakers(
    bufs: &mut HashMap<u32, VecDeque<f32>>,
    speaker_vols: &HashMap<u32, f32>,
    mixed_buf: &mut Vec<f32>,
    mono_needed: usize,
) -> (bool, usize, usize) {
    mixed_buf.clear();
    mixed_buf.resize(mono_needed, 0.0_f32);
    let mut any = false;
    let mut max_drained: usize = 0;
    let mut max_buf_before: usize = 0;

    for (session, buf) in bufs.iter_mut() {
        if buf.is_empty() {
            continue;
        }
        any = true;
        max_buf_before = max_buf_before.max(buf.len());
        let vol = speaker_vols.get(session).copied().unwrap_or(1.0);
        let n = buf.len().min(mono_needed);
        max_drained = max_drained.max(n);
        let (a, b) = buf.as_slices();
        let from_a = n.min(a.len());
        for (dst, src) in mixed_buf[..from_a].iter_mut().zip(&a[..from_a]) {
            let scaled = *src * vol;
            if scaled.is_finite() {
                *dst += scaled;
            }
        }
        if from_a < n {
            let from_b = n - from_a;
            for (dst, src) in mixed_buf[from_a..n].iter_mut().zip(&b[..from_b]) {
                let scaled = *src * vol;
                if scaled.is_finite() {
                    *dst += scaled;
                }
            }
        }
        let _ = buf.drain(..n);
    }

    (any, max_drained, max_buf_before)
}

/// Multi-speaker mixing playback backed by cpal.
///
/// Instead of receiving frames via `write_frame`, this device reads
/// decoded samples directly from per-speaker ring buffers (managed by
/// [`AudioMixer`](mumble_protocol::audio::mixer::AudioMixer)) and sums
/// them in the cpal output callback.
pub struct CpalMixingPlayback {
    _monitor_thread: Option<thread::JoinHandle<()>>,
    running: Arc<AtomicBool>,
    wake: Arc<(Mutex<()>, Condvar)>,
    device_name: Option<String>,
    volume: Arc<AtomicU32>,
    buffers: mumble_protocol::audio::mixer::SpeakerBuffers,
    speaker_volumes: mumble_protocol::audio::mixer::SpeakerVolumes,
}

impl Drop for CpalMixingPlayback {
    fn drop(&mut self) {
        let _ = super::MixingPlayback::stop(self);
    }
}

/// Mutable per-callback underrun tracking state for `CpalMixingPlayback`.
struct PlaybackState {
    last_sample: f32,
    in_underrun: bool,
    ramp_pos: usize,
    underrun_samples: usize,
}

/// Try to drain speaker buffers into `mixed_buf`. Returns
/// `Some((had_data, valid_count, buf_depth))` on success, or `None`
/// when the caller should fill zeros and return early (not yet primed
/// or lock failure).
fn try_drain_speakers_checked(
    buffers: &mumble_protocol::audio::mixer::SpeakerBuffers,
    speaker_volumes: &mumble_protocol::audio::mixer::SpeakerVolumes,
    primed_cb: &AtomicBool,
    mixed_buf: &mut Vec<f32>,
    mono_needed: usize,
) -> Option<(bool, usize, usize)> {
    const PRE_BUFFER_SAMPLES: usize = 4800;
    let Ok(mut bufs) = buffers.lock() else { return None };
    if !primed_cb.load(Ordering::Relaxed) {
        let max_available = bufs.values().map(VecDeque::len).max().unwrap_or(0);
        if max_available < PRE_BUFFER_SAMPLES {
            return None;
        }
        primed_cb.store(true, Ordering::Relaxed);
    }
    // try_lock avoids blocking the real-time audio thread on a second
    // mutex; on contention we fall back to default volumes (1.0).
    // Borrow the guard instead of cloning the HashMap - this runs on
    // every output callback and a clone would allocate each time.
    let sv_guard = speaker_volumes.try_lock().ok();
    let empty = HashMap::new();
    let sv = sv_guard.as_deref().unwrap_or(&empty);
    Some(batch_drain_speakers(&mut bufs, sv, mixed_buf, mono_needed))
}

/// Apply a short anti-pop ramp when exiting an underrun, then return
/// the output sample. Updates `state` in-place.
fn apply_underrun_ramp(sample: f32, state: &mut PlaybackState) -> f32 {
    if !state.in_underrun {
        return sample;
    }
    const MAX_RAMP: usize = 48; // 1 ms at 48 kHz
    let ramp_len = state.underrun_samples.clamp(8, MAX_RAMP);
    state.ramp_pos += 1;
    if state.ramp_pos >= ramp_len {
        state.in_underrun = false;
        state.ramp_pos = 0;
        state.underrun_samples = 0;
        sample
    } else {
        let t = state.ramp_pos as f32 / ramp_len as f32;
        // Simple linear crossfade from last held value to new audio.
        state.last_sample * (1.0 - t) + sample * t
    }
}

/// Linearly interpolate one sample from `mixed_buf` at the fractional
/// position given by `out_index * src_ratio`. Returns `None` if the
/// computed source index falls outside `valid_count`.
#[cfg(test)]
fn resample_linear(
    mixed_buf: &[f32],
    valid_count: usize,
    drained: bool,
    out_index: usize,
    src_ratio: f64,
) -> Option<f32> {
    if !drained {
        return None;
    }
    let src_pos = out_index as f64 * src_ratio;
    let idx = src_pos as usize;
    if idx >= valid_count {
        return None;
    }
    let frac = (src_pos - idx as f64) as f32;
    let s0 = mixed_buf[idx];
    let s1 = if idx + 1 < valid_count { mixed_buf[idx + 1] } else { s0 };
    Some(s0 + (s1 - s0) * frac)
}

/// Write one output frame (mono sample duplicated to all channels) with
/// volume, underrun decay, and anti-pop ramp. Updates `state` in-place.
fn write_output_frame(
    frame: &mut [f32],
    sample_opt: Option<f32>,
    state: &mut PlaybackState,
    vol: f32,
) {
    const DECAY: f32 = 0.997;
    if let Some(raw) = sample_opt {
        let out = apply_underrun_ramp(raw, state);
        state.last_sample = out;
        let v = super::soft_clip(out * vol);
        for ch in frame.iter_mut() {
            *ch = v;
        }
    } else {
        state.in_underrun = true;
        state.ramp_pos = 0;
        state.underrun_samples += 1;
        state.last_sample *= DECAY;
        if state.last_sample.abs() < 1e-6 {
            state.last_sample = 0.0;
        }
        let v = super::soft_clip(state.last_sample * vol);
        for ch in frame.iter_mut() {
            *ch = v;
        }
    }
}

impl CpalMixingPlayback {
    pub fn new(
        device_name: Option<&str>,
        volume: Arc<AtomicU32>,
        buffers: mumble_protocol::audio::mixer::SpeakerBuffers,
        speaker_volumes: mumble_protocol::audio::mixer::SpeakerVolumes,
    ) -> Result<Self> {
        let host = cpal::default_host();
        let _ = if let Some(name) = device_name {
            find_output_device_by_name(name)
                .ok_or_else(|| Error::InvalidState(format!("Output device not found: {name}")))?
        } else {
            host.default_output_device()
                .ok_or_else(|| Error::InvalidState("No default output device".into()))?
        };

        Ok(Self {
            _monitor_thread: None,
            running: Arc::new(AtomicBool::new(false)),
            wake: Arc::new((Mutex::new(()), Condvar::new())),
            device_name: device_name.map(str::to_owned),
            volume,
            buffers,
            speaker_volumes,
        })
    }
}

/// Diagnostic counters for the playback callback, logged periodically.
struct CallbackDiag {
    callbacks: u64,
    underrun: u64,
    partial: u64,
    none: u64,
    peak: f32,
    buf_depth: usize,
}

impl CallbackDiag {
    fn log_if_due(&self, src_needed: usize, valid_count: usize, out_frames: usize, src_ratio: f64) {
        if self.callbacks.is_multiple_of(500) {
            warn!(
                "audio diag: cb={}, none={}, underrun={}, partial={}, \
                 src_needed={}, valid={}, out_frames={}, ratio={:.4}, \
                 peak={:.4}, buf={}",
                self.callbacks, self.none, self.underrun, self.partial,
                src_needed, valid_count, out_frames, src_ratio,
                self.peak, self.buf_depth,
            );
        }
    }
}

/// Per-stream output buffering and resampling state owned exclusively by the
/// audio output callback thread.
struct OutputPipelineState {
    mixed_buf: Vec<f32>,
    resampled_buf: VecDeque<f32>,
    out_resampler: MonoResampler,
    pb_state: PlaybackState,
    diag: CallbackDiag,
    consecutive_empty: u32,
    device_rate: u32,
    src_ratio: f64,
    out_channels: usize,
}

fn fill_output_buffer(
    data: &mut [f32],
    vol: f32,
    buffers: &mumble_protocol::audio::mixer::SpeakerBuffers,
    speaker_volumes: &mumble_protocol::audio::mixer::SpeakerVolumes,
    primed_cb: &AtomicBool,
    st: &mut OutputPipelineState,
) {
    let out_frames = data.len() / st.out_channels;
    st.diag.callbacks += 1;

    let deficit_out = out_frames.saturating_sub(st.resampled_buf.len());
    if deficit_out == 0 {
        st.consecutive_empty = 0;
        resample_and_write_output(data, 0, true, st, vol);
        return;
    }

    let src_needed = if st.device_rate == MONO_48K_RATE {
        deficit_out
    } else {
        // Extra 2 source samples absorb initial 4-point lookahead priming and
        // non-integer ratio remainder so output frames never underrun at boundary.
        ((deficit_out as f64 * st.src_ratio).ceil() as usize).max(1) + 2
    };

    let drain_result = try_drain_speakers_checked(
        buffers,
        speaker_volumes,
        primed_cb,
        &mut st.mixed_buf,
        src_needed,
    );
    let Some((drained, valid_count, buf_depth)) = drain_result else {
        st.diag.none += 1;
        resample_and_write_output(data, 0, false, st, vol);
        return;
    };
    st.diag.buf_depth = buf_depth;

    if (!drained || valid_count == 0) && st.resampled_buf.len() < out_frames {
        st.diag.underrun += 1;
        st.consecutive_empty += 1;
        // Only reprime after sustained silence (1.5 s).
        // Natural speech pauses (100-500 ms) are absorbed
        // by the buffer; repriming during those pauses
        // would introduce ~100 ms audible gaps.
        const REPRIME_AFTER: u32 = 150;
        if st.consecutive_empty >= REPRIME_AFTER {
            primed_cb.store(false, Ordering::Relaxed);
            st.out_resampler = MonoResampler::new(MONO_48K_RATE, st.device_rate);
            st.resampled_buf.clear();
        }
    } else if drained && valid_count > 0 {
        st.consecutive_empty = 0;
        if valid_count < src_needed {
            st.diag.partial += 1;
        }
    }
    st.diag.log_if_due(src_needed, valid_count, out_frames, st.src_ratio);
    resample_and_write_output(data, valid_count, drained, st, vol);
}

fn resample_and_write_output(
    data: &mut [f32],
    valid_count: usize,
    drained: bool,
    st: &mut OutputPipelineState,
    vol: f32,
) {
    if drained && valid_count > 0 {
        for &s in &st.mixed_buf[..valid_count] {
            st.out_resampler.push(s, |out| st.resampled_buf.push_back(out));
        }
    }
    for frame in data.chunks_exact_mut(st.out_channels) {
        let sample_opt = st.resampled_buf.pop_front();
        if let Some(s) = &sample_opt {
            st.diag.peak = st.diag.peak.max(s.abs());
        }
        write_output_frame(frame, sample_opt, &mut st.pb_state, vol);
    }
}

fn resolve_output_device(device_name: Option<&str>) -> Result<(cpal::Device, bool)> {
    let host = cpal::default_host();
    if let Some(name) = device_name {
        if let Some(device) = find_output_device_by_name(name) {
            return Ok((device, false));
        }
        warn!("cpal playback: selected output '{name}' missing, falling back to default");
        let default = host
            .default_output_device()
            .ok_or_else(|| Error::InvalidState("No default output device".into()))?;
        return Ok((default, true));
    }
    let default = host
        .default_output_device()
        .ok_or_else(|| Error::InvalidState("No default output device".into()))?;
    Ok((default, false))
}

fn open_cpal_output_stream(
    device_name: Option<&str>,
    buffers: &mumble_protocol::audio::mixer::SpeakerBuffers,
    speaker_volumes: &mumble_protocol::audio::mixer::SpeakerVolumes,
    volume: &Arc<AtomicU32>,
    stream_error: &Arc<AtomicBool>,
    wake: &Arc<(Mutex<()>, Condvar)>,
) -> Result<(cpal::Stream, Option<cpal::DeviceId>, bool)> {
    let (device, using_fallback) = resolve_output_device(device_name)?;
    let device_id = device_id_of(&device);

    // Query the device's preferred output format. On WASAPI shared
    // mode the system mixer rate is fixed; hardcoding 48 kHz when
    // the device runs at a different rate causes the callback to
    // fire at the native rate while we feed 48 kHz data, starving
    // the speaker buffers.
    let default_config = device
        .default_output_config()
        .map_err(|e| Error::InvalidState(format!("output config query: {e}")))?;
    let device_rate = default_config.sample_rate();
    let device_channels = default_config.channels();

    warn!(
        "cpal output device: rate={} Hz, channels={}, format={:?}",
        device_rate, device_channels, default_config.sample_format()
    );

    let stream_config = cpal::StreamConfig {
        channels: device_channels,
        sample_rate: device_rate,
        buffer_size: cpal::BufferSize::Default,
    };

    // Source-to-output sample ratio for resampling.
    // < 1.0 when the device rate exceeds 48 kHz (upsampling).
    let src_ratio: f64 = 48_000.0 / device_rate as f64;
    let out_channels = device_channels as usize;

    let primed_cb = Arc::new(AtomicBool::new(false));
    let mut output_state = OutputPipelineState {
        mixed_buf: Vec::with_capacity(4096),
        resampled_buf: VecDeque::with_capacity(4096),
        out_resampler: MonoResampler::new(MONO_48K_RATE, device_rate),
        pb_state: PlaybackState {
            last_sample: 0.0,
            in_underrun: false,
            ramp_pos: 0,
            underrun_samples: 0,
        },
        diag: CallbackDiag {
            callbacks: 0,
            underrun: 0,
            partial: 0,
            none: 0,
            peak: 0.0,
            buf_depth: 0,
        },
        consecutive_empty: 0,
        device_rate,
        src_ratio,
        out_channels,
    };

    let buffers = buffers.clone();
    let speaker_volumes = speaker_volumes.clone();
    let volume = volume.clone();
    let err_flag = stream_error.clone();
    let wake_cb = wake.clone();

    let stream = device
        .build_output_stream(
            &stream_config,
            move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
                let vol = f32::from_bits(volume.load(Ordering::Relaxed));
                fill_output_buffer(
                    data,
                    vol,
                    &buffers,
                    &speaker_volumes,
                    &primed_cb,
                    &mut output_state,
                );
            },
            move |err| {
                error!("cpal mixing output error: {err}");
                err_flag.store(true, Ordering::Release);
                wake_cb.1.notify_all();
            },
            None,
        )
        .map_err(|e| Error::InvalidState(e.to_string()))?;

    stream
        .play()
        .map_err(|e| Error::InvalidState(e.to_string()))?;

    Ok((stream, device_id, using_fallback))
}

struct CpalPlaybackMonitorArgs {
    device_name: Option<String>,
    buffers: mumble_protocol::audio::mixer::SpeakerBuffers,
    speaker_volumes: mumble_protocol::audio::mixer::SpeakerVolumes,
    volume: Arc<AtomicU32>,
    running: Arc<AtomicBool>,
    wake: Arc<(Mutex<()>, Condvar)>,
    init_tx: SyncSender<Result<()>>,
}

fn cpal_playback_supervisor(args: CpalPlaybackMonitorArgs) {
    let stream_error = Arc::new(AtomicBool::new(false));
    let (mut stream, mut active_id, mut using_fallback) = match open_cpal_output_stream(
        args.device_name.as_deref(),
        &args.buffers,
        &args.speaker_volumes,
        &args.volume,
        &stream_error,
        &args.wake,
    ) {
        Ok((s, id, fb)) => {
            let _ = args.init_tx.send(Ok(()));
            (Some(s), id, fb)
        }
        Err(e) => {
            let _ = args.init_tx.send(Err(e));
            return;
        }
    };

    let mut backoff = RECONNECT_MIN_BACKOFF;
    while args.running.load(Ordering::Acquire) {
        let wait_time = if stream.is_some() {
            DEVICE_CHECK_INTERVAL
        } else {
            backoff
        };
        if let Ok(guard) = args.wake.0.lock() {
            let _ = args.wake.1.wait_timeout(guard, wait_time);
        }
        if !args.running.load(Ordering::Acquire) {
            break;
        }

        let had_error = stream_error.swap(false, Ordering::AcqRel);
        let switch = had_error
            || stream.is_none()
            || should_switch_device(
                args.device_name.as_deref(),
                active_id.as_ref(),
                using_fallback,
                false,
            );
        if !switch {
            continue;
        }

        if stream.take().is_some() {
            warn!("cpal playback: output route changed or disconnected, reopening stream");
        }
        stream_error.store(false, Ordering::Release);

        match open_cpal_output_stream(
            args.device_name.as_deref(),
            &args.buffers,
            &args.speaker_volumes,
            &args.volume,
            &stream_error,
            &args.wake,
        ) {
            Ok((s, id, fb)) => {
                stream = Some(s);
                active_id = id;
                using_fallback = fb;
                backoff = RECONNECT_MIN_BACKOFF;
            }
            Err(e) => {
                debug!("cpal playback reopen failed ({e}); retrying in {backoff:?}");
                backoff = (backoff * 2).min(RECONNECT_MAX_BACKOFF);
            }
        }
    }
}

impl super::MixingPlayback for CpalMixingPlayback {
    fn start(&mut self) -> Result<()> {
        let _ = self.stop();
        self.running.store(true, Ordering::Release);

        let (init_tx, init_rx) = mpsc::sync_channel::<Result<()>>(1);
        let args = CpalPlaybackMonitorArgs {
            device_name: self.device_name.clone(),
            buffers: self.buffers.clone(),
            speaker_volumes: self.speaker_volumes.clone(),
            volume: self.volume.clone(),
            running: self.running.clone(),
            wake: self.wake.clone(),
            init_tx,
        };

        let handle = thread::Builder::new()
            .name("cpal-playback-monitor".into())
            .spawn(move || cpal_playback_supervisor(args))
            .map_err(|e| Error::InvalidState(format!("Spawn cpal playback monitor: {e}")))?;

        match init_rx.recv() {
            Ok(Ok(())) => {
                self._monitor_thread = Some(handle);
                Ok(())
            }
            Ok(Err(e)) => {
                self.running.store(false, Ordering::Release);
                self.wake.1.notify_all();
                let _ = handle.join();
                Err(e)
            }
            Err(_) => {
                self.running.store(false, Ordering::Release);
                self.wake.1.notify_all();
                let _ = handle.join();
                Err(Error::InvalidState(
                    "cpal playback monitor exited during init".into(),
                ))
            }
        }
    }

    fn stop(&mut self) -> Result<()> {
        self.running.store(false, Ordering::Release);
        self.wake.1.notify_all();
        if let Some(handle) = self._monitor_thread.take() {
            let _ = handle.join();
        }
        if let Ok(mut bufs) = self.buffers.lock() {
            bufs.clear();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, unused_results, reason = "acceptable in test code")]
    use super::*;
    use mumble_protocol::audio::sample::AudioFormat;

    #[test]
    #[ignore = "requires audio hardware - run with --ignored"]
    fn capture_reports_mono_48khz_f32_format() {
        let vol = Arc::new(AtomicU32::new(1.0_f32.to_bits()));
        let Ok(capture) = CpalCapture::new(None, 960, vol) else {
            eprintln!("Skipping: no audio input device available");
            return;
        };
        assert_eq!(capture.format(), AudioFormat::MONO_48KHZ_F32);
    }

    #[test]
    #[ignore = "requires audio hardware - run with --ignored"]
    fn mixing_playback_can_be_created() {
        let vol = Arc::new(AtomicU32::new(1.0_f32.to_bits()));
        let bufs: mumble_protocol::audio::mixer::SpeakerBuffers = Arc::new(
            Mutex::new(HashMap::new()),
        );
        let svols: mumble_protocol::audio::mixer::SpeakerVolumes =
            Arc::new(Mutex::new(HashMap::new()));
        let Ok(_p) = CpalMixingPlayback::new(None, vol, bufs, svols) else {
            eprintln!("Skipping: no audio output device available");
            return;
        };
    }

    #[test]
    #[ignore = "requires audio hardware - run with --ignored"]
    fn capture_read_before_start_returns_error() {
        let vol = Arc::new(AtomicU32::new(1.0_f32.to_bits()));
        let Ok(mut capture) = CpalCapture::new(None, 960, vol) else { return };
        // Without calling start(), the buffer is empty so read_frame should fail.
        assert!(capture.read_frame().is_err());
    }

    #[test]
    fn batch_drain_sums_multiple_speakers() {
        let mut bufs = HashMap::new();
        bufs.insert(1u32, VecDeque::from(vec![0.5_f32; 10]));
        bufs.insert(2, VecDeque::from(vec![0.25; 10]));
        let speaker_vols: HashMap<u32, f32> = HashMap::new();
        let mut mixed = Vec::new();

        let (had, valid, _depth) = batch_drain_speakers(&mut bufs, &speaker_vols, &mut mixed, 10);
        assert!(had);
        assert_eq!(valid, 10);
        assert_eq!(mixed.len(), 10);
        for &s in &mixed {
            assert!((s - 0.75).abs() < 1e-6, "expected 0.75, got {s}");
        }
        // Both speakers fully drained (entries kept with empty buffers).
        for buf in bufs.values() {
            assert!(buf.is_empty());
        }
    }

    #[test]
    fn batch_drain_partial_speaker() {
        let mut bufs = HashMap::new();
        bufs.insert(1u32, VecDeque::from(vec![1.0_f32; 5]));
        let speaker_vols: HashMap<u32, f32> = HashMap::new();
        let mut mixed = Vec::new();

        let (had, valid, _depth) = batch_drain_speakers(&mut bufs, &speaker_vols, &mut mixed, 10);
        assert!(had);
        assert_eq!(valid, 5);
        // First 5 samples mixed, rest zero-filled.
        assert_eq!(mixed.len(), 10);
        for &s in &mixed[..5] {
            assert!((s - 1.0).abs() < 1e-6);
        }
        for &s in &mixed[5..] {
            assert!(s.abs() < 1e-6);
        }
    }

    #[test]
    fn batch_drain_empty_returns_false() {
        let mut bufs: HashMap<u32, VecDeque<f32>> = HashMap::new();
        let speaker_vols: HashMap<u32, f32> = HashMap::new();
        let mut mixed = Vec::new();
        assert!(!batch_drain_speakers(&mut bufs, &speaker_vols, &mut mixed, 10).0);
    }

    #[test]
    fn batch_drain_retains_leftover_samples() {
        let mut bufs = HashMap::new();
        bufs.insert(1u32, VecDeque::from(vec![0.5_f32; 20]));
        let speaker_vols: HashMap<u32, f32> = HashMap::new();
        let mut mixed = Vec::new();

        batch_drain_speakers(&mut bufs, &speaker_vols, &mut mixed, 10);
        // 10 drained, 10 remain.
        assert_eq!(bufs[&1].len(), 10);
    }

    #[test]
    fn batch_drain_applies_per_speaker_volume() {
        let mut bufs = HashMap::new();
        bufs.insert(1u32, VecDeque::from(vec![1.0_f32; 4]));
        bufs.insert(2u32, VecDeque::from(vec![1.0_f32; 4]));

        let mut speaker_vols = HashMap::new();
        speaker_vols.insert(1u32, 0.5_f32); // speaker 1 at 50%
        speaker_vols.insert(2u32, 1.5_f32); // speaker 2 at 150%

        let mut mixed = Vec::new();
        let (had, valid, _depth) = batch_drain_speakers(&mut bufs, &speaker_vols, &mut mixed, 4);
        assert!(had);
        assert_eq!(valid, 4);
        // Each sample = 1.0*0.5 + 1.0*1.5 = 2.0
        for &s in &mixed {
            assert!((s - 2.0).abs() < 1e-6, "expected 2.0, got {s}");
        }
    }

    #[test]
    fn batch_drain_default_volume_is_unity() {
        let mut bufs = HashMap::new();
        bufs.insert(1u32, VecDeque::from(vec![0.8_f32; 4]));

        // No entry for speaker 1 means default volume (1.0)
        let speaker_vols: HashMap<u32, f32> = HashMap::new();
        let mut mixed = Vec::new();
        batch_drain_speakers(&mut bufs, &speaker_vols, &mut mixed, 4);

        for &s in &mixed {
            assert!((s - 0.8).abs() < 1e-6, "expected 0.8 (unity), got {s}");
        }
    }

    fn make_speaker_buffers(
        data: HashMap<u32, VecDeque<f32>>,
    ) -> mumble_protocol::audio::mixer::SpeakerBuffers {
        Arc::new(Mutex::new(data))
    }

    fn make_speaker_volumes(
        data: HashMap<u32, f32>,
    ) -> mumble_protocol::audio::mixer::SpeakerVolumes {
        Arc::new(Mutex::new(data))
    }

    #[test]
    fn try_drain_returns_none_before_primed() {
        let bufs = make_speaker_buffers(HashMap::from([(1, VecDeque::from(vec![1.0; 100]))]));
        let vols = make_speaker_volumes(HashMap::new());
        let primed = AtomicBool::new(false);
        let mut mixed = Vec::new();

        // 100 samples is below PRE_BUFFER_SAMPLES (4800) -> returns None
        let result = try_drain_speakers_checked(&bufs, &vols, &primed, &mut mixed, 100);
        assert!(result.is_none());
        assert!(!primed.load(Ordering::Relaxed));
    }

    #[test]
    fn try_drain_primes_when_buffer_sufficient() {
        let bufs = make_speaker_buffers(HashMap::from([(1, VecDeque::from(vec![1.0; 5000]))]));
        let vols = make_speaker_volumes(HashMap::new());
        let primed = AtomicBool::new(false);
        let mut mixed = Vec::new();

        let result = try_drain_speakers_checked(&bufs, &vols, &primed, &mut mixed, 480);
        assert!(result.is_some());
        assert!(primed.load(Ordering::Relaxed));
        let (had_data, valid, _depth) = result.unwrap();
        assert!(had_data);
        assert_eq!(valid, 480);
    }

    #[test]
    fn try_drain_stays_primed_when_empty() {
        let bufs = make_speaker_buffers(HashMap::from([(1, VecDeque::from(vec![1.0; 5000]))]));
        let vols = make_speaker_volumes(HashMap::new());
        let primed = AtomicBool::new(false);
        let mut mixed = Vec::new();

        // Prime the buffer
        let _ = try_drain_speakers_checked(&bufs, &vols, &primed, &mut mixed, 480);
        assert!(primed.load(Ordering::Relaxed));

        // Drain all remaining data
        {
            let mut locked = bufs.lock().unwrap();
            locked.get_mut(&1).unwrap().clear();
        }

        // Once primed, stays primed even when empty (returns zero-filled data)
        let result = try_drain_speakers_checked(&bufs, &vols, &primed, &mut mixed, 480);
        assert!(result.is_some());
        assert!(primed.load(Ordering::Relaxed));
        let (had_data, _valid, _depth) = result.unwrap();
        assert!(!had_data);
    }

    #[test]
    fn try_drain_stays_primed_with_data() {
        let bufs = make_speaker_buffers(HashMap::from([(1, VecDeque::from(vec![1.0; 10000]))]));
        let vols = make_speaker_volumes(HashMap::new());
        let primed = AtomicBool::new(false);
        let mut mixed = Vec::new();

        // Prime
        let _ = try_drain_speakers_checked(&bufs, &vols, &primed, &mut mixed, 480);
        assert!(primed.load(Ordering::Relaxed));

        // Drain again - still has data, should stay primed
        let result = try_drain_speakers_checked(&bufs, &vols, &primed, &mut mixed, 480);
        assert!(result.is_some());
        assert!(primed.load(Ordering::Relaxed));
    }

    #[test]
    fn resample_linear_returns_none_when_not_drained() {
        let buf = vec![1.0_f32; 10];
        assert!(resample_linear(&buf, 10, false, 0, 1.0).is_none());
    }

    #[test]
    fn resample_linear_identity_at_ratio_one() {
        let buf = vec![0.0, 0.25, 0.5, 0.75, 1.0];
        for i in 0..5 {
            let s = resample_linear(&buf, 5, true, i, 1.0).unwrap();
            assert!((s - buf[i]).abs() < 1e-6, "index {i}: expected {}, got {s}", buf[i]);
        }
    }

    #[test]
    fn resample_linear_upsamples() {
        // 2 source samples, ratio 0.5 (device at 2x source rate)
        let buf = vec![0.0, 1.0];
        let s0 = resample_linear(&buf, 2, true, 0, 0.5).unwrap();
        let s1 = resample_linear(&buf, 2, true, 1, 0.5).unwrap();
        assert!((s0 - 0.0).abs() < 1e-6);
        assert!((s1 - 0.5).abs() < 1e-6);
    }

    #[test]
    fn fill_output_buffer_44100_and_96000_have_zero_underruns() {
        for (device_rate, out_frames) in [(44_100_u32, 441_usize), (96_000, 960)] {
            // Feed continuous 1.2s of 48 kHz sine samples (~57_600 samples).
            let src: VecDeque<f32> = (0..57_600)
                .map(|i| (2.0 * std::f32::consts::PI * 440.0 * (i as f32 / 48_000.0)).sin() * 0.4)
                .collect();
            let bufs = make_speaker_buffers(HashMap::from([(1, src)]));
            let vols = make_speaker_volumes(HashMap::new());
            let primed = AtomicBool::new(false);
            let mut st = OutputPipelineState {
                mixed_buf: Vec::with_capacity(4096),
                resampled_buf: VecDeque::with_capacity(4096),
                out_resampler: MonoResampler::new(MONO_48K_RATE, device_rate),
                pb_state: PlaybackState {
                    last_sample: 0.0,
                    in_underrun: false,
                    ramp_pos: 0,
                    underrun_samples: 0,
                },
                diag: CallbackDiag {
                    callbacks: 0,
                    underrun: 0,
                    partial: 0,
                    none: 0,
                    peak: 0.0,
                    buf_depth: 0,
                },
                consecutive_empty: 0,
                device_rate,
                src_ratio: 48_000.0 / f64::from(device_rate),
                out_channels: 2,
            };

            let mut out = vec![0.0_f32; out_frames * 2];
            for cb in 0..100 {
                out.fill(0.0);
                fill_output_buffer(&mut out, 1.0, &bufs, &vols, &primed, &mut st);
                assert_eq!(
                    st.pb_state.underrun_samples, 0,
                    "rate={device_rate} callback={cb}: unexpected underrun_samples={}",
                    st.pb_state.underrun_samples
                );
            }
            assert_eq!(st.diag.underrun, 0, "rate={device_rate}: expected 0 underruns");
            // Stereo L/R parity check on last buffer.
            for frame in out.as_chunks::<2>().0 {
                assert!((frame[0] - frame[1]).abs() < 1e-6);
            }
        }
    }
}
