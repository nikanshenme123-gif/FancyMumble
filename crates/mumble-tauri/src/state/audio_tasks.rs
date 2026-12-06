//! Background async tasks for audio: outbound encoding/sending loop,
//! mic test loop with auto-calibration, and latency ping loop.
//!
//! Extracted from `audio.rs` to keep file sizes manageable.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tracing::{debug, warn};

use mumble_protocol::audio::capture::AudioCapture;
use mumble_protocol::audio::filter::automatic_gain::AutomaticGainControl;
use mumble_protocol::audio::pipeline::{OutboundPipeline, OutboundTick};
use mumble_protocol::client::ClientHandle;
use mumble_protocol::command;
use mumble_protocol::message::UdpMessage;
use mumble_protocol::proto::mumble_udp;

use super::calibration::{
    frame_peak, frame_rms, CalibrationResult, Calibrator, AUTO_CALIBRATION_WINDOW,
};
use super::types::{MicAmplitudePayload, VoiceActivationCalibrationPayload};
use super::SharedState;

// -----------------------------------------------------------------------
//  Outbound audio
// -----------------------------------------------------------------------

/// Raise the current OS thread priority on Windows so audio capture,
/// neural denoising, and Opus encoding are not starved under heavy CPU
/// load (e.g. games or rendering).
#[cfg(target_os = "windows")]
#[allow(unsafe_code, reason = "Win32 SetThreadPriority on the current dedicated audio thread")]
fn promote_outbound_audio_thread() {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL,
    };
    // SAFETY: GetCurrentThread returns a pseudo-handle to the calling thread.
    let ok = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL) };
    if ok == 0 {
        debug!("outbound_audio: SetThreadPriority(ABOVE_NORMAL) failed");
    } else {
        debug!("outbound_audio: thread priority elevated to ABOVE_NORMAL");
    }
}

#[cfg(not(target_os = "windows"))]
fn promote_outbound_audio_thread() {}

#[cfg(target_os = "windows")]
struct HighResSleeper {
    handle: windows_sys::Win32::Foundation::HANDLE,
}

#[cfg(target_os = "windows")]
impl HighResSleeper {
    #[allow(
        unsafe_code,
        reason = "Win32 high-resolution waitable timer for steady 20ms audio pacing"
    )]
    fn new() -> Self {
        use windows_sys::Win32::System::Threading::{
            CreateWaitableTimerExW, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
            SYNCHRONIZATION_SYNCHRONIZE, TIMER_MODIFY_STATE,
        };
        let handle = unsafe {
            CreateWaitableTimerExW(
                std::ptr::null(),
                std::ptr::null(),
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_MODIFY_STATE | SYNCHRONIZATION_SYNCHRONIZE,
            )
        };
        if handle.is_null() {
            debug!("outbound_audio: CreateWaitableTimerExW returned null, falling back to thread::sleep");
        }
        Self { handle }
    }

    #[allow(
        unsafe_code,
        reason = "Win32 SetWaitableTimer + WaitForSingleObject for sub-millisecond sleep precision"
    )]
    fn sleep(&self, dur: Duration) {
        use windows_sys::Win32::System::Threading::{
            SetWaitableTimer, WaitForSingleObject, INFINITE,
        };
        if self.handle.is_null() {
            std::thread::sleep(dur);
            return;
        }
        // Negative 100-nanosecond intervals denote a relative wait.
        let ticks = -((dur.as_nanos() / 100).max(1) as i64);
        let ok = unsafe { SetWaitableTimer(self.handle, &ticks, 0, None, std::ptr::null(), 0) };
        if ok == 0 {
            std::thread::sleep(dur);
            return;
        }
        let _ = unsafe { WaitForSingleObject(self.handle, INFINITE) };
    }
}

#[cfg(target_os = "windows")]
impl Drop for HighResSleeper {
    #[allow(unsafe_code, reason = "Close Win32 waitable timer handle on thread exit")]
    fn drop(&mut self) {
        if !self.handle.is_null() {
            let _ = unsafe { windows_sys::Win32::Foundation::CloseHandle(self.handle) };
        }
    }
}

#[cfg(not(target_os = "windows"))]
struct HighResSleeper;

#[cfg(not(target_os = "windows"))]
impl HighResSleeper {
    fn new() -> Self {
        Self
    }

    fn sleep(&self, dur: Duration) {
        std::thread::sleep(dur);
    }
}

/// Signals the dedicated outbound audio OS thread to stop when the
/// enclosing Tokio task is aborted or dropped.
struct StopOnDrop(Arc<AtomicBool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

/// Payload queued from the encoding loop to the network send task.
pub(super) struct AudioPacketOut {
    pub data: Vec<u8>,
    pub sequence: u64,
    pub is_terminator: bool,
}

/// When dropped, emits a `user-talking` = false event so the frontend
/// clears the self-talking indicator if the task is cancelled.
struct TalkingGuard {
    app: Option<tauri::AppHandle>,
    session: Option<u32>,
    is_talking: bool,
}

impl Drop for TalkingGuard {
    fn drop(&mut self) {
        if self.is_talking {
            if let (Some(app), Some(session)) = (&self.app, self.session) {
                use tauri::Emitter;
                let _ = app.emit("user-talking", (session, false));
            }
        }
    }
}

/// Background task that reads from the microphone, encodes, and queues
/// Opus packets for network transmission.
///
/// Encoding and network I/O are decoupled via a bounded channel so
/// that slow network sends never stall the audio processing loop.
///
/// When `app` and `own_session` are provided, the loop emits
/// `user-talking` events so the frontend can show a self-talking
/// indicator.
pub(super) async fn outbound_audio_loop(
    pipeline: OutboundPipeline,
    handle: ClientHandle,
    app: Option<tauri::AppHandle>,
    own_session: Option<u32>,
    active_voice_target: Arc<std::sync::atomic::AtomicU32>,
) {
    debug!("outbound_audio_loop: task started");

    // Bounded channel: 50 packets ~ 1 second of audio at 20ms/frame.
    let (tx, rx) = tokio::sync::mpsc::channel::<AudioPacketOut>(50);
    let _outbound_send_task = tokio::spawn(outbound_send_task(rx, handle, active_voice_target));

    let stop_flag = Arc::new(AtomicBool::new(false));
    let _stop_guard = StopOnDrop(Arc::clone(&stop_flag));
    let (done_tx, done_rx) = tokio::sync::oneshot::channel::<()>();

    let thread_res = std::thread::Builder::new()
        .name("mumble-outbound-audio".into())
        .spawn(move || {
            promote_outbound_audio_thread();
            run_outbound_encoder_thread(pipeline, tx, app, own_session, &stop_flag);
            let _ = done_tx.send(());
        });

    if let Err(e) = thread_res {
        warn!("outbound_audio_loop: failed to spawn audio thread: {e}");
        return;
    }

    let _ = done_rx.await;
}

/// Dedicated OS-thread encoding loop so CPU-heavy DSP (`DeepFilterNet3` +
/// Opus) never blocks Tokio async workers and keeps above-normal priority.
fn run_outbound_encoder_thread(
    mut pipeline: OutboundPipeline,
    tx: tokio::sync::mpsc::Sender<AudioPacketOut>,
    app: Option<tauri::AppHandle>,
    own_session: Option<u32>,
    stop_flag: &AtomicBool,
) {
    // Start the capture device inside the encoding thread so the cpal
    // stream only begins producing samples when we are ready to consume.
    if let Err(e) = pipeline.start() {
        warn!("outbound_audio_loop: capture start failed: {e}");
        return;
    }

    // Brief yield so the cpal callback can deliver an initial batch of
    // samples, then drain any that accumulated during startup without
    // running filters or encoding.
    let sleeper = HighResSleeper::new();
    sleeper.sleep(Duration::from_millis(2));
    pipeline.discard_pending_audio();

    debug!("outbound_audio_loop: entering encoding loop");

    let poll_interval = Duration::from_millis(2);
    let mut stats = OutboundStats::default();
    let mut last_tick = Instant::now();
    let mut guard = TalkingGuard {
        app: app.clone(),
        session: own_session,
        is_talking: false,
    };

    while !stop_flag.load(Ordering::Acquire) {
        // Detect when the OS stalled the thread (e.g. Android background
        // throttling or extreme CPU contention).  Discard stale raw samples
        // directly so we never burn CPU encoding/denoising an obsolete backlog.
        let now = Instant::now();
        let elapsed = now.duration_since(last_tick);
        last_tick = now;
        if elapsed > Duration::from_millis(200) {
            warn!(
                "outbound_audio: tick delayed by {:.0} ms, discarding stale samples",
                elapsed.as_millis()
            );
            pipeline.discard_pending_audio();
            sleeper.sleep(poll_interval);
            continue;
        }

        let mut drained_all = false;
        for _ in 0..5 {
            if !process_outbound_tick(
                &mut pipeline,
                &tx,
                &app,
                own_session,
                &mut guard,
                &mut stats,
            ) {
                drained_all = true;
                break;
            }
        }
        if drained_all && !stop_flag.load(Ordering::Acquire) {
            sleeper.sleep(poll_interval);
        }
    }

    let _ = pipeline.stop();
}

/// Counters for periodic outbound audio diagnostics.
#[derive(Default)]
struct OutboundStats {
    packets: u64,
    silence: u64,
    total: u64,
}

/// Process a single outbound pipeline tick.
///
/// Returns `true` when more frames may be available in the same tick
/// batch, `false` when the caller should stop the inner loop.
fn process_outbound_tick(
    pipeline: &mut OutboundPipeline,
    tx: &tokio::sync::mpsc::Sender<AudioPacketOut>,
    app: &Option<tauri::AppHandle>,
    own_session: Option<u32>,
    guard: &mut TalkingGuard,
    stats: &mut OutboundStats,
) -> bool {
    use tauri::Emitter;

    match pipeline.tick() {
        Ok(OutboundTick::Audio(packet)) => {
            stats.packets += 1;
            stats.total += 1;
            if !guard.is_talking {
                guard.is_talking = true;
                if let (Some(app), Some(session)) = (app, own_session) {
                    let _ = app.emit("user-talking", (session, true));
                }
            }
            if stats.packets == 1 || stats.packets.is_multiple_of(500) {
                debug!(
                    "outbound_audio: sending packet #{} (opus {} bytes, seq {})",
                    stats.packets,
                    packet.data.len(),
                    packet.sequence
                );
            }
            if tx
                .try_send(AudioPacketOut {
                    data: packet.data,
                    sequence: packet.sequence,
                    is_terminator: false,
                })
                .is_err()
            {
                warn!("outbound_audio: send channel full, dropping packet");
            }
            true
        }
        Ok(OutboundTick::Terminator(packet)) => {
            stats.total += 1;
            if guard.is_talking {
                guard.is_talking = false;
                if let (Some(app), Some(session)) = (app, own_session) {
                    let _ = app.emit("user-talking", (session, false));
                }
            }
            debug!(
                "outbound_audio: sending terminator (opus {} bytes)",
                packet.data.len()
            );
            let _ = tx.try_send(AudioPacketOut {
                data: packet.data,
                sequence: packet.sequence,
                is_terminator: true,
            });
            true
        }
        Ok(OutboundTick::Silence) => {
            stats.silence += 1;
            stats.total += 1;
            if stats.total.is_multiple_of(500) {
                debug!(
                    "outbound_audio stats: total={}, sent={}, silenced={}, silence_rate={:.1}%",
                    stats.total,
                    stats.packets,
                    stats.silence,
                    if stats.total > 0 {
                        stats.silence as f64 / stats.total as f64 * 100.0
                    } else {
                        0.0
                    },
                );
            }
            true
        }
        Ok(OutboundTick::NoData) => false,
        Err(e) => {
            warn!("outbound audio error: {e}");
            false
        }
    }
}

/// Drains encoded audio packets from the channel and sends them to
/// the server via the high-priority audio path.
async fn outbound_send_task(
    mut rx: tokio::sync::mpsc::Receiver<AudioPacketOut>,
    handle: ClientHandle,
    active_voice_target: Arc<std::sync::atomic::AtomicU32>,
) {
    use std::sync::atomic::Ordering;

    let mut sent: u64 = 0;
    let mut dropped: u64 = 0;
    while let Some(pkt) = rx.recv().await {
        let target_id = active_voice_target.load(Ordering::Relaxed);
        let audio = mumble_udp::Audio {
            header: Some(mumble_udp::audio::Header::Target(target_id)),
            sender_session: 0,
            frame_number: pkt.sequence,
            opus_data: pkt.data,
            positional_data: Vec::new(),
            volume_adjustment: 0.0,
            is_terminator: pkt.is_terminator,
        };
        match handle.send_audio(UdpMessage::Audio(audio)) {
            Ok(()) => {
                sent += 1;
                if sent == 1 {
                    debug!("outbound_send_task: first packet queued to event loop");
                }
            }
            Err(e) => {
                dropped += 1;
                if dropped == 1 || dropped.is_multiple_of(100) {
                    warn!(
                        "outbound_audio: send failed (dropped={dropped}, sent={sent}): {e}",
                    );
                }
            }
        }
    }
    debug!("outbound_send_task: channel closed, sent={sent}, dropped={dropped}");
}

// -----------------------------------------------------------------------
//  Mic test
// -----------------------------------------------------------------------

/// Background loop for the mic test.
///
/// Reads frames from the capture device, computes RMS/peak, and
/// emits `mic-amplitude` events to the frontend.  When
/// `auto_sensitivity` is enabled, applies AGC to measure
/// post-gain levels for noise floor estimation and writes the
/// auto-computed `vad_threshold` back into `AudioSettings`.
pub(super) async fn mic_test_loop(
    mut capture: Box<dyn AudioCapture>,
    app: tauri::AppHandle,
    auto_sensitivity: bool,
    inner: Arc<std::sync::Mutex<SharedState>>,
    mut agc_filter: Option<AutomaticGainControl>,
) {
    use mumble_protocol::audio::filter::AudioFilter as _;
    use tauri::Emitter;

    let mut interval = tokio::time::interval(Duration::from_millis(33));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    let mut calibrator = Calibrator::new(AUTO_CALIBRATION_WINDOW);
    let mut frames_since_emit: u32 = 0;
    const EMIT_INTERVAL_FRAMES: u32 = 10;

    loop {
        let _ = interval.tick().await;

        // Drain all buffered frames to avoid latency buildup.
        let mut latest = None;
        while let Ok(frame) = capture.read_frame() {
            latest = Some(frame);
        }
        let Some(mut frame) = latest else {
            continue;
        };

        let pre_agc_rms = frame_rms(&frame);

        // Apply AGC so the emitted RMS/peak match what the noise gate
        // sees in the live pipeline.  No-op when AGC is disabled.
        if let Some(ref mut agc) = agc_filter {
            let _ = agc.process(&mut frame);
        }

        let rms = frame_rms(&frame);
        let peak = frame_peak(&frame);

        if rms == 0.0 && peak == 0.0 {
            continue;
        }

        let _ = app.emit("mic-amplitude", MicAmplitudePayload { rms, peak });

        if !auto_sensitivity {
            continue;
        }

        calibrator.push(rms, pre_agc_rms);
        frames_since_emit += 1;

        if frames_since_emit < EMIT_INTERVAL_FRAMES {
            continue;
        }
        frames_since_emit = 0;

        let Some(calibration) = calibrator.compute() else {
            continue;
        };

        if let Some(payload) = update_voice_activation_if_changed(&inner, calibration) {
            let _ = app.emit("voice-activation-calibrated", payload);
        }
    }
}

// -----------------------------------------------------------------------
//  Latency test
// -----------------------------------------------------------------------

/// Background task that sends TCP pings at ~2 Hz so the event handler can
/// compute RTT and emit `"ping-latency"` events for the latency graph.
pub(super) async fn latency_ping_loop(client_handle: ClientHandle) {
    let mut interval = tokio::time::interval(Duration::from_millis(500));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        let _ = interval.tick().await;
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        if client_handle
            .send(command::SendPing { timestamp: ts })
            .await
            .is_err()
        {
            break;
        }
    }
}

/// Apply a calibration result to the live audio settings.
///
/// Returns a payload to emit if anything actually changed.  The
/// threshold is the most sensitive value; the close ratio and hold
/// frames are compared with a small epsilon to avoid spamming events
/// when the calibrator is stable.
fn update_voice_activation_if_changed(
    inner: &std::sync::Mutex<SharedState>,
    calibration: CalibrationResult,
) -> Option<VoiceActivationCalibrationPayload> {
    let Ok(mut state) = inner.lock() else {
        return None;
    };
    let settings = &mut state.audio.settings;

    let threshold_changed = (settings.vad_threshold - calibration.vad_threshold).abs() > 0.002;
    let ratio_changed =
        (settings.noise_gate_close_ratio - calibration.noise_gate_close_ratio).abs() > 0.01;
    let hold_changed = settings.hold_frames != calibration.hold_frames;
    let gain_changed = (settings.max_gain_db - calibration.max_gain_db).abs() > 0.5;

    if !threshold_changed && !ratio_changed && !hold_changed && !gain_changed {
        return None;
    }

    settings.vad_threshold = calibration.vad_threshold;
    settings.noise_gate_close_ratio = calibration.noise_gate_close_ratio;
    settings.hold_frames = calibration.hold_frames;
    settings.max_gain_db = calibration.max_gain_db;

    Some(VoiceActivationCalibrationPayload {
        vad_threshold: settings.vad_threshold,
        noise_gate_close_ratio: settings.noise_gate_close_ratio,
        hold_frames: settings.hold_frames,
        max_gain_db: settings.max_gain_db,
    })
}

