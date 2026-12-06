//! Oboe-based audio capture and mixing playback for Android.
//!
//! Mirrors the desktop cpal implementation: callbacks push/pull samples
//! through shared ring buffers, while the mixer drives speaker-level I/O
//! via the [`AudioCapture`] and [`MixingPlayback`](super::MixingPlayback) traits.
//!
//! Android disconnects active AAudio/Oboe streams whenever the audio route
//! changes (e.g. plugging/unplugging wired earphones or connecting/disconnecting
//! a Bluetooth headset). Both [`OboeCapture`] and [`OboeMixingPlayback`]
//! detect disconnected streams via Oboe's error callbacks and stream state and
//! automatically reopen a fresh stream on the active route.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use oboe::{
    AudioInputCallback, AudioOutputCallback, AudioOutputStreamSafe, AudioStream,
    AudioStreamAsync, AudioStreamBuilder, AudioStreamSafe, ContentType, DataCallbackResult, Input,
    InputPreset, Mono, Output, PerformanceMode, SampleRateConversionQuality, SessionId,
    SharingMode, StreamState, Usage,
};
use tracing::{error, info, warn};

use mumble_protocol::audio::capture::AudioCapture;
use mumble_protocol::audio::sample::{AudioFormat, AudioFrame};
use mumble_protocol::error::{Error, Result};

/// Minimum delay between capture stream reopen attempts while Android's audio
/// policy manager is transitioning routes (e.g. activating Bluetooth SCO).
const CAPTURE_REOPEN_COOLDOWN: Duration = Duration::from_millis(250);

// -- Capture --------------------------------------------------------

/// Callback struct that receives microphone samples from oboe and
/// pushes them into a shared ring buffer.
struct CaptureCallback {
    buffer: Arc<Mutex<VecDeque<f32>>>,
    overflow_warned: Arc<AtomicBool>,
    disconnected: Arc<AtomicBool>,
}

impl AudioInputCallback for CaptureCallback {
    type FrameType = (f32, Mono);

    fn on_audio_ready(
        &mut self,
        _stream: &mut dyn oboe::AudioInputStreamSafe,
        frames: &[f32],
    ) -> DataCallbackResult {
        if let Ok(mut buf) = self.buffer.lock() {
            buf.extend(frames.iter().copied());
            // Cap at ~200 ms (9 600 samples at 48 kHz) to avoid
            // accumulating stale audio when the encoding loop is
            // throttled (e.g. app backgrounded on Android).
            if buf.len() > 9_600 {
                if !self.overflow_warned.swap(true, Ordering::Relaxed) {
                    warn!("oboe capture buffer overflow, discarding oldest samples");
                }
                let excess = buf.len() - 9_600;
                let _ = buf.drain(..excess);
            }
        }
        DataCallbackResult::Continue
    }

    fn on_error_before_close(
        &mut self,
        _stream: &mut dyn oboe::AudioInputStreamSafe,
        e: oboe::Error,
    ) {
        warn!("oboe capture error before close: {e:?}");
        self.disconnected.store(true, Ordering::Release);
    }

    fn on_error_after_close(
        &mut self,
        _stream: &mut dyn oboe::AudioInputStreamSafe,
        e: oboe::Error,
    ) {
        warn!("oboe capture error after close: {e:?}");
        self.disconnected.store(true, Ordering::Release);
    }
}

/// Captures microphone input via oboe (Android) and makes it available
/// as [`AudioFrame`]s through the [`AudioCapture`] trait.
pub struct OboeCapture {
    format: AudioFormat,
    frame_size: usize,
    sequence: u64,
    buffer: Arc<Mutex<VecDeque<f32>>>,
    stream: Option<AudioStreamAsync<Input, CaptureCallback>>,
    volume: Arc<AtomicU32>,
    overflow_warned: Arc<AtomicBool>,
    disconnected: Arc<AtomicBool>,
    last_reopen_attempt: Option<Instant>,
}

// SAFETY: The oboe stream is only accessed from the pipeline thread
// after construction. The audio callback thread communicates solely
// through the `Arc<Mutex<VecDeque>>` buffer and atomics.
#[allow(unsafe_code, reason = "oboe stream accessed from single pipeline thread; callback uses Arc<Mutex> and atomics")]
unsafe impl Send for OboeCapture {}

impl OboeCapture {
    /// Create a new capture source for Android.
    ///
    /// * `frame_size` - samples per channel per frame (960 for Mumble 20 ms).
    /// * `volume` - shared atomic volume multiplier (f32 bits as u32).
    pub fn new(frame_size: usize, volume: Arc<AtomicU32>) -> Result<Self> {
        Ok(Self {
            format: AudioFormat::MONO_48KHZ_F32,
            frame_size,
            sequence: 0,
            buffer: Arc::new(Mutex::new(VecDeque::with_capacity(9_600))),
            stream: None,
            volume,
            overflow_warned: Arc::new(AtomicBool::new(false)),
            disconnected: Arc::new(AtomicBool::new(false)),
            last_reopen_attempt: None,
        })
    }

    fn open_and_start_stream(&self) -> Result<AudioStreamAsync<Input, CaptureCallback>> {
        let callback = CaptureCallback {
            buffer: self.buffer.clone(),
            overflow_warned: self.overflow_warned.clone(),
            disconnected: self.disconnected.clone(),
        };

        let mut stream = AudioStreamBuilder::default()
            .set_input()
            .set_performance_mode(PerformanceMode::LowLatency)
            .set_sharing_mode(SharingMode::Shared)
            .set_format::<f32>()
            .set_channel_count::<Mono>()
            .set_sample_rate(48_000)
            .set_sample_rate_conversion_quality(SampleRateConversionQuality::Medium)
            .set_input_preset(InputPreset::VoiceCommunication)
            .set_session_id(SessionId::None)
            .set_callback(callback)
            .open_stream()
            .map_err(|e| Error::InvalidState(format!("oboe input open: {e:?}")))?;

        stream
            .start()
            .map_err(|e| Error::InvalidState(format!("oboe input start: {e:?}")))?;

        Ok(stream)
    }

    fn reopen_if_needed(&mut self) {
        let stream_disconnected = self
            .stream
            .as_ref()
            .is_some_and(|s| s.get_state() == StreamState::Disconnected);
        if !self.disconnected.load(Ordering::Acquire) && !stream_disconnected {
            return;
        }

        let now = Instant::now();
        if let Some(last) = self.last_reopen_attempt {
            if now.duration_since(last) < CAPTURE_REOPEN_COOLDOWN {
                return;
            }
        }
        self.last_reopen_attempt = Some(now);

        // Drop the disconnected stream before opening the replacement so the
        // audio HAL releases exclusive/shared resources cleanly.
        if let Some(mut old) = self.stream.take() {
            let _ = old.stop();
        }
        if let Ok(mut buf) = self.buffer.lock() {
            buf.clear();
        }
        self.disconnected.store(false, Ordering::Release);

        match self.open_and_start_stream() {
            Ok(stream) => {
                self.stream = Some(stream);
                info!("oboe capture stream reopened after audio route change");
            }
            Err(e) => {
                warn!("oboe capture reopen failed (will retry): {e}");
                self.disconnected.store(true, Ordering::Release);
            }
        }
    }
}

impl AudioCapture for OboeCapture {
    fn format(&self) -> AudioFormat {
        self.format
    }

    fn read_frame(&mut self) -> Result<AudioFrame> {
        self.reopen_if_needed();
        if self.stream.is_none() {
            return Err(Error::NotEnoughSamples);
        }

        let mut buf = self
            .buffer
            .lock()
            .map_err(|e| Error::InvalidState(e.to_string()))?;

        if buf.len() < self.frame_size {
            return Err(Error::NotEnoughSamples);
        }

        // If the buffer has accumulated significantly more than one
        // frame, the encoding loop fell behind (e.g. app
        // backgrounded).  Skip old audio to avoid sending stale
        // voice packets that cause the chipmunk effect.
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

        let vol = f32::from_bits(self.volume.load(Ordering::Relaxed));
        self.overflow_warned.store(false, Ordering::Relaxed);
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

    fn start(&mut self) -> Result<()> {
        self.disconnected.store(false, Ordering::Release);
        self.last_reopen_attempt = None;

        // Retry briefly in case the OS is mid-way through switching routes
        // (e.g. Bluetooth SCO negotiation just triggered).
        let mut last_err = None;
        for attempt in 0..6 {
            match self.open_and_start_stream() {
                Ok(stream) => {
                    self.stream = Some(stream);
                    return Ok(());
                }
                Err(e) => {
                    warn!("oboe capture start attempt {} failed: {e}", attempt + 1);
                    last_err = Some(e);
                    if attempt < 5 {
                        std::thread::sleep(Duration::from_millis(150));
                    }
                }
            }
        }

        Err(last_err.unwrap_or_else(|| Error::InvalidState("oboe input start failed".into())))
    }

    fn stop(&mut self) -> Result<()> {
        self.disconnected.store(false, Ordering::Release);
        if let Some(mut stream) = self.stream.take() {
            let _ = stream.stop();
        }
        if let Ok(mut buf) = self.buffer.lock() {
            buf.clear();
        }
        Ok(())
    }
}

// -- Factory -------------------------------------------------------

/// Android audio device factory backed by oboe.
pub struct OboeAudioFactory;

impl super::AudioDeviceFactory for OboeAudioFactory {
    fn create_capture(
        _device_name: Option<&str>,
        frame_size: usize,
        volume: Arc<AtomicU32>,
    ) -> std::result::Result<Box<dyn AudioCapture>, String> {
        OboeCapture::new(frame_size, volume)
            .map(|c| Box::new(c) as _)
            .map_err(|e| format!("Capture init: {e}"))
    }

    fn create_mixing_playback(
        _device_name: Option<&str>,
        volume: Arc<AtomicU32>,
        buffers: mumble_protocol::audio::mixer::SpeakerBuffers,
        _speaker_volumes: mumble_protocol::audio::mixer::SpeakerVolumes,
    ) -> std::result::Result<Box<dyn super::MixingPlayback>, String> {
        OboeMixingPlayback::new(volume, buffers)
            .map(|c| Box::new(c) as _)
            .map_err(|e| format!("Mixing playback init: {e}"))
    }
}

// -- Mixing playback -----------------------------------------------

#[derive(Default)]
struct PlaybackCtrl {
    needs_reopen: bool,
    stopped: bool,
}

/// Callback for the mixing playback stream.
/// Reads from all per-speaker buffers, sums them, and outputs.
struct MixingPlaybackCallback {
    buffers: mumble_protocol::audio::mixer::SpeakerBuffers,
    volume: Arc<AtomicU32>,
    last_sample: f32,
    ctrl: Arc<(Mutex<PlaybackCtrl>, Condvar)>,
}

impl MixingPlaybackCallback {
    fn mix_buffers(map: &mut std::collections::HashMap<u32, VecDeque<f32>>) -> Option<f32> {
        let mut sum = 0.0f32;
        let mut count = 0u32;
        for buf in map.values_mut() {
            if let Some(s) = buf.pop_front() {
                sum += s;
                count += 1;
            }
        }
        (count > 0).then_some(sum)
    }

    fn next_sample(last_sample: &mut f32, mixed: Option<f32>, vol: f32) -> f32 {
        match mixed {
            Some(m) => {
                let out = m.tanh();
                *last_sample = out;
                out * vol
            }
            None => {
                *last_sample *= 0.99;
                if last_sample.abs() < 1e-6 {
                    *last_sample = 0.0;
                }
                *last_sample * vol
            }
        }
    }

    fn signal_reopen(&self) {
        let (lock, cvar) = &*self.ctrl;
        if let Ok(mut state) = lock.lock() {
            if !state.stopped {
                state.needs_reopen = true;
                cvar.notify_all();
            }
        }
    }
}

impl AudioOutputCallback for MixingPlaybackCallback {
    type FrameType = (f32, Mono);

    fn on_audio_ready(
        &mut self,
        _stream: &mut dyn AudioOutputStreamSafe,
        frames: &mut [f32],
    ) -> DataCallbackResult {
        let vol = f32::from_bits(self.volume.load(Ordering::Relaxed));

        if let Ok(mut bufs) = self.buffers.lock() {
            for sample in frames.iter_mut() {
                *sample = Self::next_sample(&mut self.last_sample, Self::mix_buffers(&mut bufs), vol);
            }
            bufs.retain(|_, b| !b.is_empty());
        } else {
            frames.fill(0.0);
        }

        DataCallbackResult::Continue
    }

    fn on_error_before_close(
        &mut self,
        _stream: &mut dyn AudioOutputStreamSafe,
        e: oboe::Error,
    ) {
        warn!("oboe mixing playback error before close: {e:?}");
    }

    fn on_error_after_close(
        &mut self,
        _stream: &mut dyn AudioOutputStreamSafe,
        e: oboe::Error,
    ) {
        warn!("oboe mixing playback error after close: {e:?}; scheduling stream reopen");
        self.signal_reopen();
    }
}

fn open_and_start_output_stream(
    buffers: mumble_protocol::audio::mixer::SpeakerBuffers,
    volume: Arc<AtomicU32>,
    ctrl: Arc<(Mutex<PlaybackCtrl>, Condvar)>,
) -> Result<AudioStreamAsync<Output, MixingPlaybackCallback>> {
    let callback = MixingPlaybackCallback {
        buffers,
        volume,
        last_sample: 0.0,
        ctrl,
    };

    let mut stream = AudioStreamBuilder::default()
        .set_performance_mode(PerformanceMode::LowLatency)
        .set_sharing_mode(SharingMode::Shared)
        .set_format::<f32>()
        .set_channel_count::<Mono>()
        .set_sample_rate(48_000)
        .set_sample_rate_conversion_quality(SampleRateConversionQuality::Medium)
        .set_usage(Usage::VoiceCommunication)
        .set_content_type(ContentType::Speech)
        .set_callback(callback)
        .open_stream()
        .map_err(|e| Error::InvalidState(format!("oboe mixing output open: {e:?}")))?;

    stream
        .start()
        .map_err(|e| Error::InvalidState(format!("oboe mixing output start: {e:?}")))?;

    Ok(stream)
}

fn wait_interruptible(ctrl: &(Mutex<PlaybackCtrl>, Condvar), dur: Duration) -> bool {
    let (lock, cvar) = ctrl;
    let Ok(guard) = lock.lock() else {
        return true;
    };
    if guard.stopped {
        return true;
    }
    let (guard, _) = match cvar.wait_timeout_while(guard, dur, |s| !s.stopped) {
        Ok(res) => res,
        Err(poisoned) => poisoned.into_inner(),
    };
    guard.stopped
}

/// Multi-speaker mixing playback backed by oboe (Android).
///
/// Owns a lightweight supervisor thread that holds the Oboe stream and
/// automatically reopens it when Android disconnects the stream during
/// headset/Bluetooth route transitions.
pub struct OboeMixingPlayback {
    volume: Arc<AtomicU32>,
    buffers: mumble_protocol::audio::mixer::SpeakerBuffers,
    ctrl: Option<Arc<(Mutex<PlaybackCtrl>, Condvar)>>,
    supervisor: Option<JoinHandle<()>>,
}

impl OboeMixingPlayback {
    pub fn new(
        volume: Arc<AtomicU32>,
        buffers: mumble_protocol::audio::mixer::SpeakerBuffers,
    ) -> Result<Self> {
        Ok(Self {
            volume,
            buffers,
            ctrl: None,
            supervisor: None,
        })
    }
}

impl super::MixingPlayback for OboeMixingPlayback {
    fn start(&mut self) -> Result<()> {
        let _ = self.stop();

        let ctrl = Arc::new((Mutex::new(PlaybackCtrl::default()), Condvar::new()));
        let ctrl_thread = ctrl.clone();
        let buffers = self.buffers.clone();
        let volume = self.volume.clone();
        let (init_tx, init_rx) = mpsc::sync_channel::<Result<()>>(1);

        let handle = std::thread::Builder::new()
            .name("oboe-playback".into())
            .spawn(move || {
                let mut stream = match open_and_start_output_stream(
                    buffers.clone(),
                    volume.clone(),
                    ctrl_thread.clone(),
                ) {
                    Ok(s) => {
                        let _ = init_tx.send(Ok(()));
                        Some(s)
                    }
                    Err(e) => {
                        let _ = init_tx.send(Err(e));
                        return;
                    }
                };

                loop {
                    let should_reopen = {
                        let (lock, cvar) = &*ctrl_thread;
                        let Ok(mut guard) = lock.lock() else {
                            break;
                        };
                        while !guard.stopped && !guard.needs_reopen {
                            guard = match cvar.wait(guard) {
                                Ok(g) => g,
                                Err(poisoned) => poisoned.into_inner(),
                            };
                        }
                        if guard.stopped {
                            break;
                        }
                        guard.needs_reopen = false;
                        true
                    };

                    if !should_reopen {
                        continue;
                    }

                    // Drop the closed/disconnected stream and allow the OS
                    // audio policy manager a moment to finish switching routes.
                    drop(stream.take());
                    if wait_interruptible(&ctrl_thread, Duration::from_millis(150)) {
                        break;
                    }

                    for attempt in 0..20 {
                        match open_and_start_output_stream(
                            buffers.clone(),
                            volume.clone(),
                            ctrl_thread.clone(),
                        ) {
                            Ok(new_stream) => {
                                stream = Some(new_stream);
                                info!("oboe mixing playback reopened after audio route change");
                                break;
                            }
                            Err(e) => {
                                error!(
                                    "oboe mixing playback reopen attempt {} failed: {e}",
                                    attempt + 1
                                );
                                if wait_interruptible(&ctrl_thread, Duration::from_millis(250)) {
                                    return;
                                }
                            }
                        }
                    }
                }

                if let Some(mut s) = stream.take() {
                    let _ = s.stop();
                }
            })
            .map_err(|e| Error::InvalidState(format!("spawn oboe playback thread: {e}")))?;

        match init_rx.recv() {
            Ok(Ok(())) => {
                self.ctrl = Some(ctrl);
                self.supervisor = Some(handle);
                Ok(())
            }
            Ok(Err(e)) => {
                let _ = handle.join();
                Err(e)
            }
            Err(e) => {
                let _ = handle.join();
                Err(Error::InvalidState(format!("oboe playback init channel: {e}")))
            }
        }
    }

    fn stop(&mut self) -> Result<()> {
        if let Some(ctrl) = self.ctrl.take() {
            let (lock, cvar) = &*ctrl;
            if let Ok(mut guard) = lock.lock() {
                guard.stopped = true;
                cvar.notify_all();
            }
        }
        if let Some(handle) = self.supervisor.take() {
            let _ = handle.join();
        }
        if let Ok(mut bufs) = self.buffers.lock() {
            bufs.clear();
        }
        Ok(())
    }
}

impl Drop for OboeMixingPlayback {
    fn drop(&mut self) {
        let _ = <Self as super::MixingPlayback>::stop(self);
    }
}
