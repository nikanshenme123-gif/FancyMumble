//! Audio / voice pipeline management: enable, disable, mute, deafen,
//! and the background outbound audio loop.
//!
//! Platform-specific audio I/O is abstracted behind factory functions
//! (`create_capture` / `create_playback`) that return trait objects.
//! On desktop, cpal is used; on Android, oboe.

use tauri::Emitter;

use super::types::VoiceState;
use super::AppState;

// -- Shared methods (all platforms) --------------------------------

impl AppState {
    /// Get current audio settings.
    pub fn audio_settings(&self) -> super::types::AudioSettings {
        self.inner.snapshot()
            .lock()
            .map(|s| s.audio.settings.clone())
            .unwrap_or_default()
    }

    /// Update audio settings.
    ///
    /// If any pipeline-relevant setting changed while voice is active,
    /// the outbound pipeline is automatically restarted.
    /// Volume changes are applied live via atomic handles (no restart).
    pub fn set_audio_settings(&self, settings: super::types::AudioSettings) -> Option<(bool, bool, bool)> {
        let (old_settings, voice_state) = {
            let __session = self.inner.snapshot();
            let state = __session.lock().ok()?;
            (state.audio.settings.clone(), state.audio.voice_state)
        };

        let restart_outbound =
            voice_state == VoiceState::Active && old_settings.needs_pipeline_restart(&settings);
        let restart_inbound =
            voice_state != VoiceState::Inactive && old_settings.needs_inbound_restart(&settings);
        let force_tcp_changed = old_settings.force_tcp_audio != settings.force_tcp_audio;

        // Update live volume handles (no pipeline restart needed).
        if let Ok(state) = self.inner.snapshot().lock() {
            use std::sync::atomic::Ordering;
            if let Some(ref h) = state.audio.input_volume_handle {
                h.store(settings.input_volume.to_bits(), Ordering::Relaxed);
            }
            if let Some(ref h) = state.audio.output_volume_handle {
                h.store(settings.output_volume.to_bits(), Ordering::Relaxed);
            }
        }

        if let Ok(mut state) = self.inner.snapshot().lock() {
            state.audio.settings = settings;
        }

        Some((restart_outbound, restart_inbound, force_tcp_changed))
    }

    /// Get current voice state.
    pub fn voice_state(&self) -> VoiceState {
        self.inner.snapshot()
            .lock()
            .map(|s| s.audio.voice_state)
            .unwrap_or_default()
    }

    /// Emit voice-state-changed event to the frontend.
    pub(super) fn emit_voice_state(&self) {
        if let Some(app) = self.app_handle() {
            let vs = self.voice_state();
            let _ = app.emit("voice-state-changed", vs);
        }
    }

    /// Set the local playback volume for a specific remote user.
    ///
    /// `volume` is a multiplier (0.0 = muted, 1.0 = normal, 2.0 = 200%).
    pub fn set_user_volume(&self, session: u32, volume: f32) {
        // Guard against NaN: `f32::clamp` propagates NaN, which would poison the
        // mixer (every `sample * NaN` becomes NaN) and silently break this
        // user's audio. Drop the update instead.
        if volume.is_nan() {
            return;
        }
        if let Ok(state) = self.inner.snapshot().lock() {
            if let Ok(mut sv) = state.audio.speaker_volumes.lock() {
                if (volume - 1.0).abs() < f32::EPSILON {
                    let _ = sv.remove(&session);
                } else {
                    let _ = sv.insert(session, volume.clamp(0.0, 2.0));
                }
            }
        }
    }
}

// -- Voice pipeline (all platforms) ---------------------------------

mod voice_pipeline {
    use std::sync::atomic::AtomicU32;
    use std::sync::Arc;
    use std::time::Duration;

    use tauri::Emitter;
    use tracing::info;

    use mumble_protocol::audio::encoder::{OpusEncoder, OpusEncoderConfig};
    use mumble_protocol::audio::filter::automatic_gain::{AgcConfig, AutomaticGainControl};
    use mumble_protocol::audio::filter::denoiser::{
        DenoiserConfig, NoiseSuppressionAlgorithm, SpectralDenoiser,
    };
    use mumble_protocol::audio::filter::high_pass::{HighPassConfig, HighPassFilter};
    use mumble_protocol::audio::filter::noise_gate::{NoiseGate, NoiseGateConfig};
    use mumble_protocol::audio::filter::tonal_suppressor::{
        TonalSuppressor, TonalSuppressorConfig,
    };
    use mumble_protocol::audio::filter::FilterChain;
    use mumble_protocol::audio::mixer::{AudioMixer, SpeakerBuffers};
    use mumble_protocol::audio::pipeline::OutboundPipeline;
    use mumble_protocol::audio::sample::AudioFormat;
    use mumble_protocol::client::ClientHandle;
    use mumble_protocol::command;

    use crate::audio::{AudioDeviceFactory, PlatformAudioFactory};

    use crate::state::types::{AudioSettings, VoiceState};
    use crate::state::AppState;

    #[cfg(target_os = "android")]
    fn set_android_voice_active(app: Option<&tauri::AppHandle>, active: bool) {
        use tauri::Manager as _;
        if let Some(app) = app {
            if let Some(handle) = app.try_state::<crate::platform::android::connection_service::ConnectionServiceHandle>() {
                crate::platform::android::connection_service::set_voice_active(&handle, active);
            }
        }
    }

    #[cfg(not(target_os = "android"))]
    fn set_android_voice_active(_app: Option<&tauri::AppHandle>, _active: bool) {}

    impl AppState {
        /// Enable voice calling: unmute + undeaf, start audio pipelines.
        pub async fn enable_voice(&self) -> Result<(), String> {
            self.stop_audio();

            let (handle, audio_settings) = {
                let __session = self.inner.snapshot();
                let state = __session.lock().map_err(|e| e.to_string())?;
                (state.conn.client_handle.clone(), state.audio.settings.clone())
            };

            info!("enable_voice: starting audio pipelines");
            set_android_voice_active(self.app_handle().as_ref(), true);

            // Create shared volume handles for live updates.
            let input_vol = Arc::new(AtomicU32::new(audio_settings.input_volume.to_bits()));
            let output_vol = Arc::new(AtomicU32::new(audio_settings.output_volume.to_bits()));

            // Inbound: per-speaker decoders + mixing playback.
            let speaker_buffers: SpeakerBuffers = Arc::new(
                std::sync::Mutex::new(std::collections::HashMap::new()),
            );
            let speaker_volumes = {
                let __session = self.inner.snapshot();
                let state = __session.lock().map_err(|e| e.to_string())?;
                state.audio.speaker_volumes.clone()
            };
            let mixer = AudioMixer::new(speaker_buffers.clone(), AudioFormat::MONO_48KHZ_F32);
            let mut mixing_playback = match PlatformAudioFactory::create_mixing_playback(
                audio_settings.selected_output_device.as_deref(),
                output_vol.clone(),
                speaker_buffers,
                speaker_volumes,
            ) {
                Ok(pb) => pb,
                Err(e) => {
                    self.mark_voice_inactive();
                    return Err(e);
                }
            };
            if let Err(e) = mixing_playback.start() {
                self.mark_voice_inactive();
                return Err(format!("Playback start: {e}"));
            }

            {
                let __session = self.inner.snapshot();
                let mut state = __session.lock().map_err(|e| e.to_string())?;
                if let Ok(mut ib) = state.audio.inbound.lock() {
                    ib.mixer = Some(mixer);
                }
                state.audio.mixing_playback = Some(mixing_playback);
                state.audio.input_volume_handle = Some(input_vol);
                state.audio.output_volume_handle = Some(output_vol);
            }

            // Outbound: capture -> filters -> encoder -> network.
            if let Err(e) = self.start_outbound_pipeline(&audio_settings, &handle) {
                self.stop_audio();
                self.mark_voice_inactive();
                return Err(e);
            }

            {
                let __session = self.inner.snapshot();
                let mut state = __session.lock().map_err(|e| e.to_string())?;
                state.audio.voice_state = VoiceState::Active;
            }

            info!("enable_voice: pipelines started, sending unmute");

            // SetSelfMute{false} already carries self_deaf=false (undeafen).
            if let Some(handle) = handle {
                handle
                    .send(command::SetSelfMute { muted: false })
                    .await
                    .map_err(|e| format!("Failed to unmute: {e}"))?;
            }

            self.emit_voice_state();
            Ok(())
        }

        /// Disable voice calling: go back to deaf + muted, stop pipelines.
        pub async fn disable_voice(&self) -> Result<(), String> {
            self.stop_audio();

            let handle = {
                let __session = self.inner.snapshot();
                let mut state = __session.lock().map_err(|e| e.to_string())?;
                state.audio.voice_state = VoiceState::Inactive;
                state.conn.client_handle.clone()
            };

            // SetSelfDeaf{true} already carries self_mute=true (deaf implies mute).
            if let Some(handle) = handle {
                handle
                    .send(command::SetSelfDeaf { deafened: true })
                    .await
                    .map_err(|e| format!("Failed to deafen: {e}"))?;
            }

            self.emit_voice_state();
            Ok(())
        }

        /// Stop all running audio pipelines and tasks.
        pub(in crate::state) fn stop_audio(&self) {
            self.stop_audio_on(&self.inner.snapshot());
        }

        fn mark_voice_inactive(&self) {
            set_android_voice_active(self.app_handle().as_ref(), false);
            if let Ok(mut state) = self.inner.snapshot().lock() {
                state.audio.voice_state = VoiceState::Inactive;
            }
            self.emit_voice_state();
        }

        /// Stop all running audio pipelines and tasks for a specific
        /// session arc.  Used during multi-server active-session swaps
        /// so the previous session's pipeline can be torn down even
        /// after `inner` has already been swapped to a new session.
        #[allow(unused_assignments, reason = "had_outbound is only read on desktop")]
        pub(in crate::state) fn stop_audio_on(
            &self,
            arc: &Arc<std::sync::Mutex<crate::state::SharedState>>,
        ) {
            let mut app_for_routing = None;
            let mut old_playback = None;
            let mut had_outbound = false;
            let mut had_voice_replay = false;
            let stopped_sessions: Vec<(u32, tauri::AppHandle)> = if let Ok(mut state) = arc.lock() {
                app_for_routing = state.conn.tauri_app_handle.clone();
                if let Some(handle) = state.audio.outbound_task_handle.take() {
                    had_outbound = true;
                    handle.abort();
                }
                if let Some(handle) = state.audio.mic_test_handle.take() {
                    handle.abort();
                }
                if let Some(handle) = state.audio.latency_test_handle.take() {
                    handle.abort();
                }
                let _ = state.audio.voice_replay_stop.take();
                if let Some(handle) = state.audio.voice_replay_handle.take() {
                    had_voice_replay = true;
                    handle.abort();
                }
                old_playback = state.audio.mixing_playback.take();
                state.audio.input_volume_handle = None;
                state.audio.output_volume_handle = None;
                state.audio.active_voice_target.store(0, std::sync::atomic::Ordering::Relaxed);
                state.audio.voice_priority_prev_state = None;
                state.audio.ptt_held = false;
                state.audio.ptt_generation = state.audio.ptt_generation.wrapping_add(1);
                state.audio.voice_priority_held = false;
                state.audio.voice_priority_generation =
                    state.audio.voice_priority_generation.wrapping_add(1);

                // Collect sessions to notify OUTSIDE the locks.
                if let Ok(mut ib) = state.audio.inbound.lock() {
                    ib.mixer = None;
                    let sessions: Vec<(u32, tauri::AppHandle)> = state
                        .conn
                        .tauri_app_handle
                        .as_ref()
                        .filter(|_| !ib.talking_sessions.is_empty())
                        .map(|app| ib.talking_sessions.iter().map(|&s| (s, app.clone())).collect())
                        .unwrap_or_default();
                    ib.talking_sessions.clear();
                    sessions
                } else {
                    Vec::new()
                }
            } else {
                Vec::new()
            };

            // Stop playback and emit outside the lock to avoid blocking SharedState or deadlocking with Tauri IPC.
            if let Some(mut playback) = old_playback {
                let _ = playback.stop();
            }
            set_android_voice_active(app_for_routing.as_ref(), false);
            #[cfg(not(target_os = "android"))]
            if had_outbound {
                if let Some(app) = app_for_routing.as_ref() {
                    crate::platform::desktop::tray::clear_tray_talking(app);
                }
            }
            for (session, app) in stopped_sessions {
                let _ = app.emit("user-talking", (session, false));
            }
            if had_voice_replay {
                if let Some(app) = app_for_routing.as_ref() {
                    let _ = app.emit(
                        "voice-replay-state",
                        crate::state::types::VoiceReplayState::Idle,
                    );
                }
            }
        }

        /// Stop only the outbound (mic capture) pipeline.
        fn stop_outbound(&self) {
            if let Ok(mut state) = self.inner.snapshot().lock() {
                if let Some(handle) = state.audio.outbound_task_handle.take() {
                    handle.abort();
                }
            }
        }

        /// Restart the outbound pipeline with the current audio settings.
        ///
        /// Called when the input device (or other capture-relevant settings)
        /// change while voice is active.
        pub fn restart_outbound(&self) -> Result<(), String> {
            info!("restart_outbound: restarting capture pipeline with new settings");
            self.stop_outbound();

            let (audio_settings, client_handle) = {
                let __session = self.inner.snapshot();
                let state = __session.lock().map_err(|e| e.to_string())?;
                (state.audio.settings.clone(), state.conn.client_handle.clone())
            };

            self.start_outbound_pipeline(&audio_settings, &client_handle)
        }

        /// Restart the inbound pipeline with the current audio settings.
        ///
        /// Called when the output device changes while voice is active.
        pub fn restart_inbound(&self) -> Result<(), String> {
            info!("restart_inbound: restarting playback pipeline with new settings");

            // Stop the old inbound pipeline outside the state lock.
            let old_playback = self
                .inner
                .snapshot()
                .lock()
                .ok()
                .and_then(|mut state| {
                    if let Ok(mut ib) = state.audio.inbound.lock() {
                        ib.mixer = None;
                    }
                    state.audio.mixing_playback.take()
                });
            if let Some(mut playback) = old_playback {
                let _ = playback.stop();
            }

            let audio_settings = {
                let __session = self.inner.snapshot();
                let state = __session.lock().map_err(|e| e.to_string())?;
                state.audio.settings.clone()
            };

            let output_vol = Arc::new(AtomicU32::new(audio_settings.output_volume.to_bits()));

            let speaker_buffers: SpeakerBuffers = Arc::new(
                std::sync::Mutex::new(std::collections::HashMap::new()),
            );
            let speaker_volumes = {
                let __session = self.inner.snapshot();
                let state = __session.lock().map_err(|e| e.to_string())?;
                state.audio.speaker_volumes.clone()
            };
            let mixer = AudioMixer::new(speaker_buffers.clone(), AudioFormat::MONO_48KHZ_F32);
            let mut mixing_playback = PlatformAudioFactory::create_mixing_playback(
                audio_settings.selected_output_device.as_deref(),
                output_vol.clone(),
                speaker_buffers,
                speaker_volumes,
            )?;
            mixing_playback
                .start()
                .map_err(|e| format!("Playback start: {e}"))?;

            let __session = self.inner.snapshot();

            let mut state = __session.lock().map_err(|e| e.to_string())?;
            if let Ok(mut ib) = state.audio.inbound.lock() {
                ib.mixer = Some(mixer);
            }
            state.audio.mixing_playback = Some(mixing_playback);
            state.audio.output_volume_handle = Some(output_vol);
            Ok(())
        }

        /// Create and start a fresh outbound audio pipeline (mic -> encoder -> network).
        fn start_outbound_pipeline(
            &self,
            audio_settings: &AudioSettings,
            client_handle: &Option<ClientHandle>,
        ) -> Result<(), String> {
            // Re-use existing input volume handle or create a new one.
            let (input_vol, app, own_session, max_bandwidth, active_voice_target) = {
                let __session = self.inner.snapshot();
                let state = __session.lock().map_err(|e| e.to_string())?;
                (
                    state.audio.input_volume_handle.clone(),
                    state.conn.tauri_app_handle.clone(),
                    state.conn.own_session,
                    state.server.max_bandwidth,
                    state.audio.active_voice_target.clone(),
                )
            };
            let input_vol =
                input_vol.unwrap_or_else(|| Arc::new(AtomicU32::new(audio_settings.input_volume.to_bits())));

            let (bitrate_bps, frame_size_ms) = adjust_to_server_bandwidth(
                audio_settings.bitrate_bps,
                audio_settings.frame_size_ms,
                max_bandwidth,
            );
            if (bitrate_bps, frame_size_ms)
                != (audio_settings.bitrate_bps, audio_settings.frame_size_ms)
            {
                info!(
                    "outbound audio clamped to server bandwidth limit {:?} bps: \
                     {} bps @ {} ms (configured: {} bps @ {} ms)",
                    max_bandwidth,
                    bitrate_bps,
                    frame_size_ms,
                    audio_settings.bitrate_bps,
                    audio_settings.frame_size_ms,
                );
            }
            let frame_size_samples = AudioSettings::frame_ms_to_samples(frame_size_ms);

            let capture = PlatformAudioFactory::create_capture(
                audio_settings.selected_device.as_deref(),
                frame_size_samples,
                input_vol.clone(),
            )?;

            let encoder_config = OpusEncoderConfig {
                bitrate: bitrate_bps,
                frame_size: frame_size_samples,
                ..OpusEncoderConfig::default()
            };
            let encoder = OpusEncoder::new(encoder_config, AudioFormat::MONO_48KHZ_F32)
                .map_err(|e| format!("Encoder init: {e}"))?;

            let outbound_filters = build_outbound_filters(audio_settings);

            info!(
                "start_outbound_pipeline: filters={}, noise_suppression={}, threshold={:.5}",
                outbound_filters.len(),
                audio_settings.noise_suppression,
                audio_settings.vad_threshold,
            );

            let outbound = OutboundPipeline::new(
                capture,
                outbound_filters,
                Box::new(encoder),
            );
            // capture.start() is deferred to outbound_audio_loop so the
            // cpal stream only begins producing samples once the encoding
            // loop is ready to consume them, avoiding buffer overflow on
            // startup.

            let outbound_handle = if let Some(ref client) = client_handle {
                let client = client.clone();
                let app = app.clone();
                Some(tokio::spawn(async move {
                    outbound_audio_loop(outbound, client, app, own_session, active_voice_target).await;
                }))
            } else {
                None
            };

            let __session = self.inner.snapshot();

            let mut state = __session.lock().map_err(|e| e.to_string())?;
            state.audio.outbound_task_handle = outbound_handle;
            state.audio.input_volume_handle = Some(input_vol);
            Ok(())
        }

        /// Enable voice in muted state: start inbound pipeline (hearing)
        /// but keep outbound stopped (mic off).
        ///
        /// Used when undeafening from Inactive to land in Muted state.
        pub async fn enable_voice_muted(&self) -> Result<(), String> {
            self.stop_audio();

            let (handle, audio_settings) = {
                let __session = self.inner.snapshot();
                let state = __session.lock().map_err(|e| e.to_string())?;
                (state.conn.client_handle.clone(), state.audio.settings.clone())
            };

            info!("enable_voice_muted: starting inbound pipeline only");
            set_android_voice_active(self.app_handle().as_ref(), true);

            let output_vol = Arc::new(AtomicU32::new(audio_settings.output_volume.to_bits()));

            let speaker_buffers: SpeakerBuffers = Arc::new(
                std::sync::Mutex::new(std::collections::HashMap::new()),
            );
            let speaker_volumes = {
                let __session = self.inner.snapshot();
                let state = __session.lock().map_err(|e| e.to_string())?;
                state.audio.speaker_volumes.clone()
            };
            let mixer = AudioMixer::new(speaker_buffers.clone(), AudioFormat::MONO_48KHZ_F32);
            let mut mixing_playback = match PlatformAudioFactory::create_mixing_playback(
                audio_settings.selected_output_device.as_deref(),
                output_vol.clone(),
                speaker_buffers,
                speaker_volumes,
            ) {
                Ok(pb) => pb,
                Err(e) => {
                    self.mark_voice_inactive();
                    return Err(e);
                }
            };
            if let Err(e) = mixing_playback.start() {
                self.mark_voice_inactive();
                return Err(format!("Playback start: {e}"));
            }

            {
                let __session = self.inner.snapshot();
                let mut state = __session.lock().map_err(|e| e.to_string())?;
                state.audio.voice_state = VoiceState::Muted;
                if let Ok(mut ib) = state.audio.inbound.lock() {
                    ib.mixer = Some(mixer);
                }
                state.audio.mixing_playback = Some(mixing_playback);
                state.audio.output_volume_handle = Some(output_vol);
            }

            info!("enable_voice_muted: inbound started, sending undeafen");

            if let Some(handle) = handle {
                handle
                    .send(command::SetSelfDeaf { deafened: false })
                    .await
                    .map_err(|e| format!("Failed to undeafen: {e}"))?;
                handle
                    .send(command::SetSelfMute { muted: true })
                    .await
                    .map_err(|e| format!("Failed to mute: {e}"))?;
            }

            self.emit_voice_state();
            Ok(())
        }

        /// Toggle mute.
        ///
        /// | Current   | Result  |
        /// |-----------|---------|
        /// | Inactive  | Active  | (full unmute + undeaf)
        /// | Active    | Muted   |
        /// | Muted     | Active  |
        pub async fn toggle_mute(&self) -> Result<(), String> {
            let (voice_state, handle, audio_settings) = {
                let __session = self.inner.snapshot();
                let state = __session.lock().map_err(|e| e.to_string())?;
                (
                    state.audio.voice_state,
                    state.conn.client_handle.clone(),
                    state.audio.settings.clone(),
                )
            };

            match voice_state {
                VoiceState::Active => {
                    info!("toggle_mute: muting (stopping outbound)");
                    self.stop_outbound();
                    {
                        let __session = self.inner.snapshot();
                        let mut state = __session.lock().map_err(|e| e.to_string())?;
                        state.audio.voice_state = VoiceState::Muted;
                    }
                    if let Some(handle) = handle {
                        handle
                            .send(command::SetSelfMute { muted: true })
                            .await
                            .map_err(|e| format!("Failed to mute: {e}"))?;
                    }
                }
                VoiceState::Muted => {
                    info!("toggle_mute: unmuting (restarting outbound)");
                    self.start_outbound_pipeline(&audio_settings, &handle)?;
                    {
                        let __session = self.inner.snapshot();
                        let mut state = __session.lock().map_err(|e| e.to_string())?;
                        state.audio.voice_state = VoiceState::Active;
                    }
                    if let Some(handle) = handle {
                        handle
                            .send(command::SetSelfMute { muted: false })
                            .await
                            .map_err(|e| format!("Failed to unmute: {e}"))?;
                    }
                }
                VoiceState::Inactive => {
                    info!("toggle_mute: enabling voice from inactive");
                    self.enable_voice().await?;
                    return Ok(());
                }
            }

            self.emit_voice_state();
            Ok(())
        }

        /// Toggle deafen.
        ///
        /// | Current   | Result   |
        /// |-----------|----------|
        /// | Inactive  | Muted    | (undeaf, stay muted)
        /// | Active    | Inactive | (deaf + muted)
        /// | Muted     | Inactive | (deaf + muted)
        pub async fn toggle_deafen(&self) -> Result<(), String> {
            let voice_state = {
                let __session = self.inner.snapshot();
                let state = __session.lock().map_err(|e| e.to_string())?;
                state.audio.voice_state
            };

            match voice_state {
                VoiceState::Active | VoiceState::Muted => {
                    self.disable_voice().await?;
                }
                VoiceState::Inactive => {
                    self.enable_voice_muted().await?;
                }
            }
            Ok(())
        }

        fn ptt_is_active_for(&self, gen: u64) -> Option<bool> {
            self.inner.snapshot().lock().ok().and_then(|s| {
                (s.audio.ptt_generation == gen).then_some(s.audio.ptt_held)
            })
        }

        async fn finish_ptt_release(&self, handle: &Option<ClientHandle>) -> Result<(), String> {
            self.stop_outbound();
            self.set_audio_voice_state(VoiceState::Muted);
            if let Some(handle) = handle {
                handle
                    .send(command::SetSelfMute { muted: true })
                    .await
                    .map_err(|e| format!("Failed to mute after PTT: {e}"))?;
            }
            self.emit_voice_state();
            Ok(())
        }

        /// Activate the mic for push-to-talk (key pressed).
        ///
        /// Transitions Muted/Inactive -> Active and sends unmute to the server.
        /// If already Active, this is a no-op so rapid key repeats are harmless.
        pub async fn push_to_talk_start(&self) -> Result<(), String> {
            let (voice_state, handle, audio_settings, gen) = {
                let __session = self.inner.snapshot();
                let mut state = __session.lock().map_err(|e| e.to_string())?;
                state.audio.ptt_held = true;
                let gen = state.audio.ptt_generation.wrapping_add(1);
                state.audio.ptt_generation = gen;
                (
                    state.audio.voice_state,
                    state.conn.client_handle.clone(),
                    state.audio.settings.clone(),
                    gen,
                )
            };

            if voice_state == VoiceState::Active {
                return Ok(());
            }

            if voice_state == VoiceState::Inactive {
                self.enable_voice_muted().await?;
                match self.ptt_is_active_for(gen) {
                    Some(true) => {}
                    Some(false) => return self.disable_voice().await,
                    None => return Ok(()),
                }
            }

            self.start_outbound_pipeline(&audio_settings, &handle)?;
            self.set_audio_voice_state(VoiceState::Active);
            if let Some(ref client) = handle {
                client
                    .send(command::SetSelfMute { muted: false })
                    .await
                    .map_err(|e| format!("Failed to unmute for PTT: {e}"))?;
            }
            if self.ptt_is_active_for(gen) == Some(false) {
                return self.finish_ptt_release(&handle).await;
            }
            self.emit_voice_state();
            Ok(())
        }

        /// Deactivate the mic for push-to-talk (key released).
        ///
        /// Transitions Active -> Muted and sends mute to the server.
        /// If not Active, this is a no-op.
        pub async fn push_to_talk_end(&self) -> Result<(), String> {
            let (voice_state, handle) = {
                let __session = self.inner.snapshot();
                let mut state = __session.lock().map_err(|e| e.to_string())?;
                state.audio.ptt_held = false;
                (state.audio.voice_state, state.conn.client_handle.clone())
            };

            if voice_state != VoiceState::Active {
                return Ok(());
            }

            self.finish_ptt_release(&handle).await
        }

        fn clear_voice_priority_state(&self) {
            if let Ok(mut state) = self.inner.snapshot().lock() {
                state.audio.voice_priority_prev_state = None;
                state.audio.voice_priority_held = false;
            }
        }

        fn voice_priority_is_active_for(&self, gen: u64) -> Option<bool> {
            self.inner.snapshot().lock().ok().and_then(|s| {
                (s.audio.voice_priority_generation == gen).then_some(s.audio.voice_priority_held)
            })
        }

        async fn restore_voice_after_priority(
            &self,
            prev: VoiceState,
            handle: &Option<ClientHandle>,
        ) -> Result<(), String> {
            if prev == VoiceState::Inactive {
                return self.disable_voice().await;
            }
            if prev == VoiceState::Active {
                return Ok(());
            }
            self.stop_outbound();
            self.set_audio_voice_state(VoiceState::Muted);
            if let Some(handle) = handle {
                handle
                    .send(command::SetSelfMute { muted: true })
                    .await
                    .map_err(|e| format!("Failed to mute after Voice Priority: {e}"))?;
            }
            self.emit_voice_state();
            Ok(())
        }

        fn set_audio_voice_state(&self, vs: VoiceState) {
            if let Ok(mut state) = self.inner.snapshot().lock() {
                state.audio.voice_state = vs;
            }
        }

        async fn activate_voice_for_priority(
            &self,
            voice_state: VoiceState,
            audio_settings: &AudioSettings,
            handle: &Option<ClientHandle>,
        ) -> Result<(), String> {
            if voice_state == VoiceState::Inactive {
                self.enable_voice_muted().await?;
            }

            if voice_state == VoiceState::Active {
                return Ok(());
            }

            if let Err(e) = self.start_outbound_pipeline(audio_settings, handle) {
                if voice_state == VoiceState::Inactive {
                    let _ = self.disable_voice().await;
                }
                return Err(e);
            }

            self.set_audio_voice_state(VoiceState::Active);

            let send_res = match handle {
                Some(ref client) => client.send(command::SetSelfMute { muted: false }).await,
                None => Ok(()),
            };

            if let Err(e) = send_res {
                self.stop_outbound();
                if voice_state == VoiceState::Inactive {
                    let _ = self.disable_voice().await;
                } else {
                    self.set_audio_voice_state(voice_state);
                }
                return Err(format!("Failed to unmute for Voice Priority: {e}"));
            }

            self.emit_voice_state();
            Ok(())
        }

        /// Activate Voice Priority shout routing (Mumble `VoiceTarget` slot 1).
        ///
        /// Registers a `VoiceTarget` targeting the user's current channel
        /// (with optional sub-channels / linked channels from settings) and
        /// routes outbound UDP audio to `Target(1)` until released.
        pub async fn voice_priority_start(&self) -> Result<(), String> {
            use std::sync::atomic::Ordering;

            const VOICE_PRIORITY_TARGET_ID: u32 = 1;

            let (voice_state, handle, audio_settings, current_channel, already_active, gen) = {
                let __session = self.inner.snapshot();
                let mut state = __session.lock().map_err(|e| e.to_string())?;
                state.audio.voice_priority_held = true;
                let already = state.audio.voice_priority_prev_state.is_some();
                let gen = if already {
                    state.audio.voice_priority_generation
                } else {
                    let next = state.audio.voice_priority_generation.wrapping_add(1);
                    state.audio.voice_priority_generation = next;
                    state.audio.voice_priority_prev_state = Some(state.audio.voice_state);
                    next
                };
                (
                    state.audio.voice_state,
                    state.conn.client_handle.clone(),
                    state.audio.settings.clone(),
                    state.current_channel.unwrap_or(0),
                    already,
                    gen,
                )
            };

            if already_active {
                return Ok(());
            }

            let target_result = match handle {
                Some(ref client) => {
                    let target_cmd = command::SetVoiceTarget {
                        id: VOICE_PRIORITY_TARGET_ID,
                        targets: vec![command::VoiceTargetEntry {
                            sessions: Vec::new(),
                            channel_id: Some(current_channel),
                            group: None,
                            links: audio_settings.voice_priority_links,
                            children: audio_settings.voice_priority_children,
                        }],
                    };
                    Some(client.send(target_cmd).await)
                }
                None => None,
            };
            if let Some(Err(e)) = target_result {
                self.clear_voice_priority_state();
                return Err(format!("Failed to register voice target: {e}"));
            }

            if self.voice_priority_is_active_for(gen) != Some(true) {
                self.clear_voice_priority_state();
                return Ok(());
            }

            if let Err(e) = self
                .activate_voice_for_priority(voice_state, &audio_settings, &handle)
                .await
            {
                self.clear_voice_priority_state();
                return Err(e);
            }

            if self.voice_priority_is_active_for(gen) != Some(true) {
                if self.voice_priority_is_active_for(gen) == Some(false) {
                    self.clear_voice_priority_state();
                    return self.restore_voice_after_priority(voice_state, &handle).await;
                }
                return Ok(());
            }

            if let Ok(state) = self.inner.snapshot().lock() {
                state
                    .audio
                    .active_voice_target
                    .store(VOICE_PRIORITY_TARGET_ID, Ordering::Relaxed);
            }

            Ok(())
        }

        /// Deactivate Voice Priority shout routing and restore normal channel talk.
        pub async fn voice_priority_end(&self) -> Result<(), String> {
            use std::sync::atomic::Ordering;

            let (prev_state, handle) = {
                let __session = self.inner.snapshot();
                let mut state = __session.lock().map_err(|e| e.to_string())?;
                state.audio.voice_priority_held = false;
                state.audio.active_voice_target.store(0, Ordering::Relaxed);
                (
                    state.audio.voice_priority_prev_state.take(),
                    state.conn.client_handle.clone(),
                )
            };

            let Some(prev) = prev_state else {
                return Ok(());
            };

            self.restore_voice_after_priority(prev, &handle).await
        }


        /// `mic-amplitude` events to the frontend at ~30 Hz.
        ///
        /// When `auto_input_sensitivity` is enabled, the measured
        /// noise floor (post-AGC) is used to auto-adjust `vad_threshold`.
        pub fn start_mic_test(&self) -> Result<(), String> {
            // Stop any already-running mic test.
            self.stop_mic_test();

            let audio_settings = {
                let __session = self.inner.snapshot();
                let state = __session.lock().map_err(|e| e.to_string())?;
                state.audio.settings.clone()
            };

            let input_vol = Arc::new(AtomicU32::new(audio_settings.input_volume.to_bits()));

            let mut capture = PlatformAudioFactory::create_capture(
                audio_settings.selected_device.as_deref(),
                960, // 20ms @ 48kHz
                input_vol,
            )?;

            capture.start().map_err(|e| format!("Mic test capture start: {e}"))?;

            // Same AGC config as the voice pipeline so the calibrator
            // measures the post-gain signal the noise gate will see.
            let agc_filter = build_agc_filter(&audio_settings);

            let app = self.app_handle().ok_or("No app handle")?;
            let auto_sensitivity = audio_settings.auto_input_sensitivity;
            let inner = self.inner.clone_arc();

            let handle = tauri::async_runtime::spawn(async move {
                mic_test_loop(capture, app, auto_sensitivity, inner, agc_filter).await;
            });

            let __session = self.inner.snapshot();

            let mut state = __session.lock().map_err(|e| e.to_string())?;
            state.audio.mic_test_handle = Some(handle);
            Ok(())
        }

        /// Stop the mic test.
        pub fn stop_mic_test(&self) {
            if let Ok(mut state) = self.inner.snapshot().lock() {
                if let Some(handle) = state.audio.mic_test_handle.take() {
                    handle.abort();
                }
            }
        }

        /// Start a voice replay session.
        ///
        /// Records the local microphone through the *exact* filter chain
        /// used for live transmission (AGC + denoiser + noise gate), then
        /// plays the captured buffer back through the output device.
        ///
        /// Either press stop again (which advances or ends the cycle) or
        /// let the loop auto-stop when the ~20 s buffer fills.
        pub fn start_voice_replay(&self) -> Result<(), String> {
            let (audio_settings, speaker_volumes) = {
                let __session = self.inner.snapshot();
                let mut state = __session.lock().map_err(|e| e.to_string())?;
                let _ = state.audio.voice_replay_stop.take();
                if let Some(prev) = state.audio.voice_replay_handle.take() {
                    prev.abort();
                }
                (
                    state.audio.settings.clone(),
                    state.audio.speaker_volumes.clone(),
                )
            };

            let input_vol = Arc::new(AtomicU32::new(audio_settings.input_volume.to_bits()));
            let output_vol = Arc::new(AtomicU32::new(audio_settings.output_volume.to_bits()));

            let capture = PlatformAudioFactory::create_capture(
                audio_settings.selected_device.as_deref(),
                960,
                input_vol,
            )?;
            let filters = build_outbound_filters(&audio_settings);
            let (playback, speaker_buffers) = super::super::voice_replay::make_voice_replay_playback(
                &audio_settings,
                output_vol,
                speaker_volumes,
            )?;

            let app = self.app_handle().ok_or("No app handle")?;
            let (stop_tx, stop_rx) = tokio::sync::watch::channel(0_u32);

            let context = super::super::voice_replay::VoiceReplayContext {
                capture,
                filters,
                playback,
                speaker_buffers,
            };

            let handle = tauri::async_runtime::spawn(async move {
                super::super::voice_replay::voice_replay_loop(context, app, stop_rx).await;
            });

            let __session = self.inner.snapshot();
            let mut state = __session.lock().map_err(|e| e.to_string())?;
            state.audio.voice_replay_handle = Some(handle);
            state.audio.voice_replay_stop = Some(stop_tx);
            Ok(())
        }

        /// Signal the replay loop to advance: from Recording it stops
        /// capture and starts playback; from Playing it stops playback;
        /// from Idle it is a no-op.  The task itself emits the matching
        /// `voice-replay-state` event so the UI stays in sync.
        pub fn stop_voice_replay(&self) {
            let session = self.inner.snapshot();
            let Ok(state) = session.lock() else {
                return;
            };
            if let Some(tx) = &state.audio.voice_replay_stop {
                // Increment the stop counter so the first signal stops recording
                // and transitions into playback, while a second signal stops
                // playback cleanly.
                let next = tx.borrow().saturating_add(1);
                let _ = tx.send(next);
            }
        }

        /// Start sending TCP pings at high frequency to measure round-trip latency.
        ///
        /// RTT is computed in the event handler when the server echoes the ping
        /// back, and emitted as a `"ping-latency"` Tauri event.
        pub fn start_latency_test(&self) -> Result<(), String> {
            self.stop_latency_test();

            let client_handle = {
                let __session = self.inner.snapshot();
                let state = __session.lock().map_err(|e| e.to_string())?;
                state
                    .conn.client_handle
                    .clone()
                    .ok_or_else(|| "Not connected".to_string())?
            };

            let handle = tauri::async_runtime::spawn(async move {
                latency_ping_loop(client_handle).await;
            });

            let __session = self.inner.snapshot();

            let mut state = __session.lock().map_err(|e| e.to_string())?;
            state.audio.latency_test_handle = Some(handle);
            Ok(())
        }

        /// Stop the latency test.
        pub fn stop_latency_test(&self) {
            if let Ok(mut state) = self.inner.snapshot().lock() {
                if let Some(handle) = state.audio.latency_test_handle.take() {
                    handle.abort();
                }
            }
        }

        /// One-shot voice activation calibration.
        ///
        /// Opens the microphone, applies the same AGC filter chain as
        /// the voice pipeline, feeds ~3 seconds of audio into the
        /// shared [`Calibrator`], and writes the resulting open
        /// threshold, close ratio, and hold time back into
        /// [`AudioSettings`].  Returns the new open threshold.
        ///
        /// The estimator rejects digital silence (see
        /// [`super::super::calibration`]) so a user who pauses during
        /// calibration no longer collapses the noise floor.
        pub async fn calibrate_voice_threshold(&self) -> Result<f32, String> {
            use super::super::calibration::{frame_rms, Calibrator, AUTO_CALIBRATION_WINDOW};

            let audio_settings = {
                let __session = self.inner.snapshot();
                let state = __session.lock().map_err(|e| e.to_string())?;
                state.audio.settings.clone()
            };

            let input_vol = Arc::new(AtomicU32::new(audio_settings.input_volume.to_bits()));

            let mut capture = PlatformAudioFactory::create_capture(
                audio_settings.selected_device.as_deref(),
                960,
                input_vol,
            )?;
            capture.start().map_err(|e| format!("Calibration capture start: {e}"))?;

            let mut pre_filters = FilterChain::new();
            pre_filters.push(Box::new(HighPassFilter::new(&HighPassConfig::default())));
            if audio_settings.denoiser_algorithm != NoiseSuppressionAlgorithm::None {
                pre_filters.push(Box::new(TonalSuppressor::new(
                    &TonalSuppressorConfig::default(),
                )));
                pre_filters.push(Box::new(SpectralDenoiser::new(DenoiserConfig {
                    algorithm: audio_settings.denoiser_algorithm,
                    params: audio_settings.denoiser_params.clone(),
                    ..DenoiserConfig::default()
                })));
            }

            let mut agc_filter = build_agc_filter(&audio_settings);

            let mut calibrator = Calibrator::new(AUTO_CALIBRATION_WINDOW);
            let mut interval = tokio::time::interval(Duration::from_millis(33));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

            // Sample for ~3 s (90 frames at 30 Hz) so the percentile
            // estimator has enough non-silent frames to be meaningful.
            for _ in 0..90 {
                let _ = interval.tick().await;

                let mut latest = None;
                while let Ok(mut frame) = capture.read_frame() {
                    let _ = pre_filters.process(&mut frame);
                    latest = Some(frame);
                }
                let Some(mut frame) = latest else {
                    continue;
                };

                if let Some(ref mut agc) = agc_filter {
                    use mumble_protocol::audio::filter::AudioFilter as _;
                    let pre_agc_rms = frame_rms(&frame);
                    let _ = agc.process(&mut frame);
                    calibrator.push(frame_rms(&frame), pre_agc_rms);
                } else {
                    let rms = frame_rms(&frame);
                    calibrator.push(rms, rms);
                }
            }

            let _ = capture.stop();

            let Some(calibration) = calibrator.compute() else {
                return Err(
                    "Calibration failed: not enough audio captured.  Speak normally for a few seconds and try again.".into(),
                );
            };

            info!(
                "calibrate_voice_threshold: open={:.5}, close_ratio={:.3}, hold_frames={}, max_gain_db={:.1}",
                calibration.vad_threshold, calibration.noise_gate_close_ratio, calibration.hold_frames, calibration.max_gain_db,
            );

            let payload = if let Ok(mut state) = self.inner.snapshot().lock() {
                state.audio.settings.vad_threshold = calibration.vad_threshold;
                state.audio.settings.noise_gate_close_ratio = calibration.noise_gate_close_ratio;
                state.audio.settings.hold_frames = calibration.hold_frames;
                state.audio.settings.max_gain_db = calibration.max_gain_db;
                Some(super::super::types::VoiceActivationCalibrationPayload {
                    vad_threshold: calibration.vad_threshold,
                    noise_gate_close_ratio: calibration.noise_gate_close_ratio,
                    hold_frames: calibration.hold_frames,
                    max_gain_db: calibration.max_gain_db,
                })
            } else {
                None
            };

            if let (Some(app), Some(payload)) = (self.app_handle(), payload) {
                use tauri::Emitter as _;
                let _ = app.emit("voice-activation-calibrated", payload);
            }

            Ok(calibration.vad_threshold)
        }
    }

    /// Clamp the configured encoder settings to the server's per-user
    /// bandwidth budget (`ServerSync.max_bandwidth`), mirroring the
    /// official client's `AudioInput::adjustBandwidth`.
    ///
    /// The budget covers the full network cost: Opus payload plus
    /// per-packet IP/UDP/OCB2/header overhead.  Servers *silently drop*
    /// voice packets from clients that exceed it (legacy servers default
    /// to 72 kbit/s), so sending more only causes bursts of lost audio.
    /// Keeps the configured packet duration when a reduced bitrate still
    /// fits; otherwise falls back to longer packets to shrink the
    /// per-packet overhead before giving up quality entirely.
    fn adjust_to_server_bandwidth(
        bitrate_bps: i32,
        frame_size_ms: u32,
        max_bandwidth: Option<u32>,
    ) -> (i32, u32) {
        /// Quality floor below which longer packets beat lower bitrate.
        const MIN_BITRATE: i32 = 8_000;
        /// Valid Opus packet durations in ms, shortest first.
        const FRAME_STEPS: [u32; 4] = [10, 20, 40, 60];
        /// Per-packet overhead: IP (20) + UDP (8) + OCB2 tag (4) +
        /// audio header byte and sequence/length varints (~6).
        const OVERHEAD_BYTES: i32 = 20 + 8 + 4 + 6;

        let Some(max_bw) = max_bandwidth else {
            return (bitrate_bps, frame_size_ms);
        };
        let max_bw = max_bw as i32;

        let mut frame_ms = if FRAME_STEPS.contains(&frame_size_ms) {
            frame_size_ms
        } else {
            20
        };
        loop {
            let packets_per_sec = 1000_u32.div_ceil(frame_ms) as i32;
            let allowed_bitrate = max_bw - packets_per_sec * OVERHEAD_BYTES * 8;
            if bitrate_bps <= allowed_bitrate {
                return (bitrate_bps, frame_ms);
            }
            if allowed_bitrate >= MIN_BITRATE {
                return (allowed_bitrate, frame_ms);
            }
            match FRAME_STEPS.iter().find(|&&f| f > frame_ms) {
                Some(&next) => frame_ms = next,
                None => return (MIN_BITRATE, frame_ms),
            }
        }
    }

    /// Build the full outbound filter chain used by the live voice
    /// pipeline.  Shared by `start_outbound_pipeline` and the voice
    /// replay task so users hear *exactly* what is sent over the wire,
    /// gating, denoising, AGC and all.
    pub(super) fn build_outbound_filters(settings: &AudioSettings) -> FilterChain {
        let mut filters = FilterChain::new();

        // 0. Acoustic Echo Cancellation (desktop only): must run before denoiser,
        // noise gate, and AGC so the far-end reference matches the raw mic signal.
        #[cfg(not(target_os = "android"))]
        if settings.echo_cancellation {
            let ref_cons = crate::audio::install_aec_reference_channel();
            filters.push(Box::new(
                mumble_protocol::audio::filter::aec::AecFilter::new(ref_cons, true),
            ));
        }

        // 1. 85 Hz High-Pass Filter: strips DC bias, 50/60 Hz power/ground hum,
        // and subsonic desk/breathing thumps before any amplification or inference.
        filters.push(Box::new(HighPassFilter::new(&HighPassConfig::default())));

        // 1.5 Adaptive Tonal Suppressor + 2. AI Denoiser: notch persistent
        // narrowband squeals/harmonics before AI denoising so dry-mix leakage
        // and AGC never re-introduce or amplify tonal interference.
        if settings.denoiser_algorithm != NoiseSuppressionAlgorithm::None {
            filters.push(Box::new(TonalSuppressor::new(
                &TonalSuppressorConfig::default(),
            )));
            let denoiser_config = DenoiserConfig {
                algorithm: settings.denoiser_algorithm,
                params: settings.denoiser_params.clone(),
                ..DenoiserConfig::default()
            };
            filters.push(Box::new(SpectralDenoiser::new(denoiser_config)));
        }

        // 3. AGC: operates on already-denoised signal so it normalizes clean
        // speech without pumping or distorting background hum.
        if let Some(agc) = build_agc_filter(settings) {
            filters.push(Box::new(agc));
        }

        // 4. NoiseGate: gates out silence when using voice activation.
        if settings.noise_suppression && !settings.push_to_talk {
            filters.push(Box::new(NoiseGate::new(NoiseGateConfig {
                open_threshold: settings.vad_threshold,
                close_threshold: settings.vad_threshold * settings.noise_gate_close_ratio,
                hold_frames: settings.hold_frames,
                ..NoiseGateConfig::default()
            })));
        }

        filters
    }

    /// Build the AGC filter used by the calibration paths.  Mirrors
    /// the configuration applied by `start_outbound_pipeline` so the
    /// calibrator sees the same post-gain signal the noise gate will.
    fn build_agc_filter(settings: &AudioSettings) -> Option<AutomaticGainControl> {
        if !settings.auto_gain {
            return None;
        }
        let max_gain_linear = 10.0_f32.powf(settings.max_gain_db / 20.0);
        #[cfg(target_os = "android")]
        let agc_config = AgcConfig {
            max_gain: max_gain_linear.min(2.0),
            gate_threshold: 0.005,
            ..AgcConfig::default()
        };
        #[cfg(not(target_os = "android"))]
        let agc_config = AgcConfig {
            max_gain: max_gain_linear,
            gate_threshold: 0.005,
            ..AgcConfig::default()
        };
        Some(AutomaticGainControl::new(agc_config))
    }

    // Background task functions are in the `audio_tasks` sibling module
    // to keep this file's size manageable.
    use super::super::audio_tasks::{latency_ping_loop, mic_test_loop, outbound_audio_loop};

    #[cfg(test)]
    #[allow(
        clippy::expect_used,
        reason = "panic-on-failure is acceptable in test code"
    )]
    mod tests {
        use super::*;
        use mumble_protocol::audio::sample::AudioFormat;

        #[test]
        fn bandwidth_unknown_keeps_settings() {
            assert_eq!(
                adjust_to_server_bandwidth(128_000, 10, None),
                (128_000, 10)
            );
        }

        #[test]
        fn bandwidth_generous_budget_keeps_settings() {
            // Mumble 1.5+ default budget of 558 kbit/s fits everything.
            assert_eq!(
                adjust_to_server_bandwidth(128_000, 10, Some(558_000)),
                (128_000, 10)
            );
        }

        #[test]
        fn bandwidth_legacy_default_clamps_bitrate() {
            // Legacy 72 kbit/s budget at 10 ms packets: 100 packets/s
            // of 38-byte overhead leaves 41.6 kbit/s for Opus.
            let (bitrate, frame_ms) = adjust_to_server_bandwidth(128_000, 10, Some(72_000));
            assert_eq!(frame_ms, 10, "frame size kept when clamped bitrate fits");
            assert!((8_000..=41_600).contains(&bitrate), "got {bitrate}");
            // The result must actually fit the budget.
            assert!(bitrate + 100 * 38 * 8 <= 72_000);
        }

        #[test]
        fn bandwidth_tight_budget_grows_frame_size() {
            // 16 kbit/s leaves no room at 10/20 ms, so packets get longer.
            let (bitrate, frame_ms) = adjust_to_server_bandwidth(72_000, 10, Some(16_000));
            assert!(frame_ms > 20, "expected longer packets, got {frame_ms} ms");
            assert!(bitrate >= 8_000);
        }

        #[test]
        fn bandwidth_absurd_budget_floors_at_min_bitrate() {
            let (bitrate, frame_ms) = adjust_to_server_bandwidth(72_000, 20, Some(1_000));
            assert_eq!(bitrate, 8_000);
            assert_eq!(frame_ms, 60);
        }

        #[test]
        #[ignore = "requires audio hardware - run with --ignored"]
        fn create_capture_returns_correct_format() {
            let vol = Arc::new(AtomicU32::new(1.0_f32.to_bits()));
            let Ok(capture) = PlatformAudioFactory::create_capture(None, 960, vol) else {
                eprintln!("Skipping: no audio input device available");
                return;
            };
            assert_eq!(capture.format(), AudioFormat::MONO_48KHZ_F32);
        }

        #[test]
        #[ignore = "requires audio hardware - run with --ignored"]
        fn factory_capture_is_compatible_with_pipeline() {
            use mumble_protocol::audio::filter::FilterChain;
            use mumble_protocol::audio::pipeline::OutboundPipeline;

            let vol = Arc::new(AtomicU32::new(1.0_f32.to_bits()));
            let Ok(capture) = PlatformAudioFactory::create_capture(None, 960, vol) else { return };

            let Ok(encoder) = OpusEncoder::new(
                OpusEncoderConfig::default(),
                AudioFormat::MONO_48KHZ_F32,
            ) else {
                return;
            };

            let _pipeline = OutboundPipeline::new(
                capture,
                FilterChain::new(),
                Box::new(encoder),
            );
        }

        #[test]
        #[ignore = "requires audio hardware - run with --ignored"]
        fn factory_mixing_playback_can_be_started() {
            let vol = Arc::new(AtomicU32::new(1.0_f32.to_bits()));
            let bufs: SpeakerBuffers = Arc::new(
                std::sync::Mutex::new(std::collections::HashMap::new()),
            );
            let sv: mumble_protocol::audio::mixer::SpeakerVolumes = Default::default();
            let Ok(mut playback) = PlatformAudioFactory::create_mixing_playback(None, vol, bufs, sv)
            else {
                eprintln!("Skipping: no audio output device available");
                return;
            };
            if playback.start().is_err() {
                eprintln!("Skipping: audio output device found but stream could not start");
                return;
            }
            assert!(playback.stop().is_ok());
        }

        #[test]
        fn mock_capture_pipeline_lifecycle() {
            use mumble_protocol::audio::capture::SilentCapture;
            use mumble_protocol::audio::filter::FilterChain;
            use mumble_protocol::audio::pipeline::OutboundPipeline;

            let capture = SilentCapture::new(AudioFormat::MONO_48KHZ_F32, 960);
            let encoder = OpusEncoder::new(
                OpusEncoderConfig::default(),
                AudioFormat::MONO_48KHZ_F32,
            )
            .expect("encoder init");

            let mut pipeline = OutboundPipeline::new(
                Box::new(capture),
                FilterChain::new(),
                Box::new(encoder),
            );
            assert!(pipeline.start().is_ok());
            let tick = pipeline.tick();
            assert!(tick.is_ok());
            assert!(pipeline.stop().is_ok());
        }

        #[test]
        fn mock_playback_lifecycle() {
            use mumble_protocol::audio::playback::{AudioPlayback, NullPlayback};

            let mut playback = NullPlayback::new(AudioFormat::MONO_48KHZ_F32);
            assert_eq!(playback.format(), AudioFormat::MONO_48KHZ_F32);
            assert!(playback.start().is_ok());
            assert!(playback.stop().is_ok());
        }

        #[tokio::test]
        async fn priority_restore_returns_inactive_when_previously_deafened() {
            let state = AppState::new();
            state.set_audio_voice_state(VoiceState::Active);
            state
                .restore_voice_after_priority(VoiceState::Inactive, &None)
                .await
                .expect("restore inactive ok");
            assert_eq!(state.voice_state(), VoiceState::Inactive);
        }

        #[tokio::test]
        async fn ptt_and_priority_generation_guards_detect_release_and_teardown() {
            let state = AppState::new();
            let gen = {
                let arc = state.inner.snapshot();
                let mut s = arc.lock().expect("lock");
                s.audio.ptt_held = true;
                s.audio.ptt_generation = 1;
                s.audio.voice_priority_held = true;
                s.audio.voice_priority_generation = 1;
                1
            };

            assert_eq!(state.ptt_is_active_for(gen), Some(true));
            assert_eq!(state.voice_priority_is_active_for(gen), Some(true));

            state.push_to_talk_end().await.expect("ptt end ok");
            state.voice_priority_end().await.expect("priority end ok");
            assert_eq!(state.ptt_is_active_for(gen), Some(false));
            assert_eq!(state.voice_priority_is_active_for(gen), Some(false));

            let arc = state.inner.snapshot();
            state.stop_audio_on(&arc);
            assert_eq!(state.ptt_is_active_for(gen), None);
            assert_eq!(state.voice_priority_is_active_for(gen), None);
        }

        #[test]
        fn audio_settings_detects_muted_output_change_and_ptt_toggle() {
            let state = AppState::new();
            let base = state.audio_settings();

            // Changing output device while muted must restart inbound playback.
            state.set_audio_voice_state(VoiceState::Muted);
            let mut out_changed = base.clone();
            out_changed.selected_output_device = Some("Headphones".into());
            assert_eq!(
                state.set_audio_settings(out_changed.clone()),
                Some((false, true, false)),
            );

            // Changing output device while inactive must not restart pipelines.
            state.set_audio_voice_state(VoiceState::Inactive);
            assert_eq!(
                state.set_audio_settings(base.clone()),
                Some((false, false, false)),
            );

            // Toggling push_to_talk while active must rebuild outbound NoiseGate.
            state.set_audio_voice_state(VoiceState::Active);
            let mut ptt_changed = base;
            ptt_changed.push_to_talk = !ptt_changed.push_to_talk;
            assert_eq!(
                state.set_audio_settings(ptt_changed),
                Some((true, false, false)),
            );
        }
    }
}
