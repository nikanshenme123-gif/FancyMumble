//! Voice replay: record the local microphone through the live
//! outbound filter chain (AGC + denoiser + noise gate) into a buffer,
//! then play that buffer back through the output device so the user
//! can hear what others hear.
//!
//! The replay loop is intentionally tiny: it does not own pipeline
//! state, it owns one capture, one filter chain, and one mixing
//! playback that it tears down on exit.  See
//! [`AppState::start_voice_replay`](crate::state::AppState) for the
//! state-management glue that wires it into the rest of the Tauri
//! audio module.

use std::collections::VecDeque;
use std::sync::atomic::AtomicU32;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tauri::Emitter;
use tracing::{debug, warn};

use mumble_protocol::audio::capture::AudioCapture;
use mumble_protocol::audio::filter::FilterChain;
use mumble_protocol::audio::mixer::{SpeakerBuffers, SpeakerVolumes};

use crate::audio::{AudioDeviceFactory, MixingPlayback, PlatformAudioFactory};

use super::types::{AudioSettings, VoiceReplayState};

/// Maximum recording length for the voice replay feature, in seconds.
pub(super) const VOICE_REPLAY_CAPACITY_SECS: u32 = 20;

/// Reserved speaker-buffer key for replay playback.  Picked to be far
/// outside any plausible Mumble session id so it cannot collide.
const VOICE_REPLAY_SESSION_KEY: u32 = u32::MAX;

const VOICE_REPLAY_SAMPLE_RATE: u32 = 48_000;

/// Inputs gathered on the audio thread before the replay task spawns.
/// Bundles capture, the matching outbound filter chain, and the
/// playback handle so the async task does not have to touch
/// platform-specific factories itself.
pub(super) struct VoiceReplayContext {
    pub capture: Box<dyn AudioCapture>,
    pub filters: FilterChain,
    pub playback: Box<dyn MixingPlayback>,
    pub speaker_buffers: SpeakerBuffers,
}

/// Build the playback side of the replay path.  Mirrors the mixing
/// playback setup used by `enable_voice` so the user hears the replay
/// through the same device they normally hear other speakers on.
pub(super) fn make_voice_replay_playback(
    settings: &AudioSettings,
    output_volume: Arc<AtomicU32>,
    speaker_volumes: SpeakerVolumes,
) -> Result<(Box<dyn MixingPlayback>, SpeakerBuffers), String> {
    let speaker_buffers: SpeakerBuffers =
        Arc::new(std::sync::Mutex::new(std::collections::HashMap::new()));
    let playback = PlatformAudioFactory::create_mixing_playback(
        settings.selected_output_device.as_deref(),
        output_volume,
        speaker_buffers.clone(),
        speaker_volumes,
    )?;
    Ok((playback, speaker_buffers))
}

/// Background task that records the user through the live outbound
/// filter chain, then plays the captured buffer back through the
/// output device.
///
/// `stop_rx` starts at `0`; each stop request increments it by `1` so the
/// first signal ends capture early and starts playback, while a second
/// signal stops playback (or skips playback altogether when sent back-to-back).
pub(super) async fn voice_replay_loop(
    mut ctx: VoiceReplayContext,
    app: tauri::AppHandle,
    mut stop_rx: tokio::sync::watch::Receiver<u32>,
) {
    let _ = ctx.playback.start();
    if let Err(e) = ctx.capture.start() {
        warn!("voice_replay: capture start failed: {e}");
        emit_state(&app, VoiceReplayState::Idle);
        return;
    }
    emit_state(
        &app,
        VoiceReplayState::Recording {
            elapsed_ms: 0,
            capacity_ms: VOICE_REPLAY_CAPACITY_SECS * 1000,
        },
    );

    let (buffer, stopped_early) = record(&mut ctx, &app, &mut stop_rx).await;
    let _ = ctx.capture.stop();

    let playback_stop_threshold = if stopped_early { 2 } else { 1 };
    if buffer.is_empty() || stop_at_or_above(&mut stop_rx, playback_stop_threshold) {
        let _ = ctx.playback.stop();
        emit_state(&app, VoiceReplayState::Idle);
        return;
    }

    playback(&mut ctx, &app, &mut stop_rx, buffer, playback_stop_threshold).await;

    if let Ok(mut bufs) = ctx.speaker_buffers.lock() {
        let _ = bufs.remove(&VOICE_REPLAY_SESSION_KEY);
    }
    let _ = ctx.playback.stop();
    emit_state(&app, VoiceReplayState::Idle);
}

/// Record phase: capture frames, run the filter chain, append to the buffer.
async fn record(
    ctx: &mut VoiceReplayContext,
    app: &tauri::AppHandle,
    stop_rx: &mut tokio::sync::watch::Receiver<u32>,
) -> (Vec<f32>, bool) {
    let capacity_samples =
        VOICE_REPLAY_CAPACITY_SECS as usize * VOICE_REPLAY_SAMPLE_RATE as usize;
    let mut buffer: Vec<f32> = Vec::with_capacity(capacity_samples);

    let mut interval = tokio::time::interval(Duration::from_millis(20));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    // Drop a placeholder entry so the mixing callback owns a buffer
    // before playback begins; this avoids a first-frame underrun pop.
    if let Ok(mut bufs) = ctx.speaker_buffers.lock() {
        let _ = bufs.insert(VOICE_REPLAY_SESSION_KEY, VecDeque::new());
    }

    let start = Instant::now();
    let mut stopped_early = false;
    loop {
        let _ = interval.tick().await;

        if stop_at_or_above(stop_rx, 1) {
            stopped_early = true;
            break;
        }

        let mut got_any = false;
        while let Ok(mut frame) = ctx.capture.read_frame() {
            got_any = true;
            if let Err(e) = ctx.filters.process(&mut frame) {
                debug!("voice_replay: filter chain error: {e}");
            }

            for &sample in frame.as_f32_samples() {
                if buffer.len() >= capacity_samples {
                    break;
                }
                buffer.push(sample);
            }
            if buffer.len() >= capacity_samples {
                break;
            }
        }

        if got_any {
            emit_state(
                app,
                VoiceReplayState::Recording {
                    elapsed_ms: elapsed_ms(start),
                    capacity_ms: VOICE_REPLAY_CAPACITY_SECS * 1000,
                },
            );
        }

        if buffer.len() >= capacity_samples {
            break;
        }
    }
    (buffer, stopped_early)
}

/// Playback phase: hand the recorded samples to the mixing callback
/// and tick until the speaker buffer drains.
async fn playback(
    ctx: &mut VoiceReplayContext,
    app: &tauri::AppHandle,
    stop_rx: &mut tokio::sync::watch::Receiver<u32>,
    buffer: Vec<f32>,
    stop_threshold: u32,
) {
    let total_ms = (buffer.len() as u64 * 1000 / VOICE_REPLAY_SAMPLE_RATE as u64) as u32;

    if let Ok(mut bufs) = ctx.speaker_buffers.lock() {
        let entry = bufs.entry(VOICE_REPLAY_SESSION_KEY).or_default();
        entry.extend(buffer.iter().copied());
    }

    let playback_start = Instant::now();
    let mut tick = tokio::time::interval(Duration::from_millis(50));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        let _ = tick.tick().await;

        if stop_at_or_above(stop_rx, stop_threshold) {
            break;
        }

        let remaining = ctx
            .speaker_buffers
            .lock()
            .ok()
            .and_then(|bufs| bufs.get(&VOICE_REPLAY_SESSION_KEY).map(VecDeque::len))
            .unwrap_or(0);

        let elapsed = elapsed_ms(playback_start).min(total_ms);
        emit_state(
            app,
            VoiceReplayState::Playing {
                elapsed_ms: elapsed,
                total_ms,
            },
        );

        if remaining == 0 {
            break;
        }
    }
}

fn stop_at_or_above(stop_rx: &mut tokio::sync::watch::Receiver<u32>, threshold: u32) -> bool {
    match stop_rx.has_changed() {
        Ok(changed) => {
            if changed {
                stop_rx.mark_unchanged();
            }
            *stop_rx.borrow() >= threshold
        }
        Err(_) => true,
    }
}

fn elapsed_ms(start: Instant) -> u32 {
    u32::try_from(start.elapsed().as_millis()).unwrap_or(u32::MAX)
}

fn emit_state(app: &tauri::AppHandle, state: VoiceReplayState) {
    let _ = app.emit("voice-replay-state", state);
}

#[cfg(test)]
mod tests {
    use super::stop_at_or_above;

    #[test]
    fn stop_at_or_above_supports_two_phase_and_natural_transitions() {
        let (tx, mut rx) = tokio::sync::watch::channel(0_u32);
        // Initial counter 0 does not stop recording (threshold 1).
        assert!(!stop_at_or_above(&mut rx, 1));

        // First stop signal ends early recording (threshold 1) without stopping
        // the subsequent playback phase (threshold 2).
        let _ = tx.send(1);
        assert!(stop_at_or_above(&mut rx, 1));
        assert!(!stop_at_or_above(&mut rx, 2));

        // Second stop signal ends playback (threshold 2).
        let _ = tx.send(2);
        assert!(stop_at_or_above(&mut rx, 2));

        // When recording finishes naturally after 20s, playback threshold is 1.
        let (tx_nat, mut rx_nat) = tokio::sync::watch::channel(0_u32);
        assert!(!stop_at_or_above(&mut rx_nat, 1));
        let _ = tx_nat.send(1);
        assert!(stop_at_or_above(&mut rx_nat, 1));

        let (tx2, mut rx2) = tokio::sync::watch::channel(0_u32);
        drop(tx2);
        assert!(stop_at_or_above(&mut rx2, 1));
        assert!(stop_at_or_above(&mut rx2, 2));
    }
}
