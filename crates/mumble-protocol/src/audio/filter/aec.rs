//! Acoustic Echo Cancellation (AEC) filter powered by pure-Rust `aec3`.
//!
//! Uses a lock-free SPSC [`ringbuf::HeapRb`] to receive far-end (speaker)
//! reference audio from the playback mixer and cancel echo from the
//! near-end (microphone) capture stream in 10 ms (480-sample @ 48 kHz mono)
//! chunks.
//!
//! `VoipAec3` in `aec3 0.1` is `!Send`, and the workspace denies `unsafe_code`,
//! so [`AecFilter`] owns a dedicated worker thread that holds `VoipAec3`
//! exclusively and processes frames synchronously over bounded channels.

use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread::{self, JoinHandle};

use aec3::voip::VoipAec3;
use ringbuf::traits::{Consumer, Observer, Producer, Split};
use ringbuf::{HeapCons, HeapProd, HeapRb};

use crate::audio::filter::AudioFilter;
use crate::audio::sample::{AudioFrame, SampleFormat};
use crate::error::Result;

/// 10 ms frame size at 48 kHz mono.
const AEC_FRAME_SAMPLES: usize = 480;

/// Maximum buffered reference samples before draining stale audio (40 ms = 4 frames).
const MAX_STALE_SAMPLES: usize = AEC_FRAME_SAMPLES * 4;

/// Producer handle for pushing far-end playback reference samples (48 kHz mono `f32`).
pub struct AecReferenceProducer {
    prod: HeapProd<f32>,
}

impl std::fmt::Debug for AecReferenceProducer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AecReferenceProducer").finish_non_exhaustive()
    }
}

impl AecReferenceProducer {
    /// Push a slice of 48 kHz mono `f32` playback samples into the lock-free ring buffer.
    ///
    /// Excess samples are silently dropped if the buffer is full (e.g. when capture is paused).
    pub fn push_samples(&mut self, samples: &[f32]) {
        let _ = self.prod.push_slice(samples);
    }
}

/// Consumer handle for reading far-end playback reference samples inside [`AecFilter`].
pub struct AecReferenceConsumer {
    cons: HeapCons<f32>,
}

impl std::fmt::Debug for AecReferenceConsumer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AecReferenceConsumer").finish_non_exhaustive()
    }
}

impl AecReferenceConsumer {
    /// Drain all currently buffered samples.
    pub fn clear(&mut self) {
        let _ = self.cons.clear();
    }

    /// Read exactly `out.len()` samples, skipping stale backlog if the buffer
    /// has accumulated more than [`MAX_STALE_SAMPLES`], and zero-padding if
    /// fewer samples are available.
    fn read_aligned(&mut self, out: &mut [f32]) {
        let avail = self.cons.occupied_len();
        if avail > MAX_STALE_SAMPLES {
            let skip = avail - out.len().min(avail);
            let _ = self.cons.skip(skip);
        }
        let read = self.cons.pop_slice(out);
        if read < out.len() {
            out[read..].fill(0.0);
        }
    }
}

/// Create a lock-free SPSC reference-signal channel with the given sample capacity.
#[must_use]
pub fn aec_reference_channel(capacity_samples: usize) -> (AecReferenceProducer, AecReferenceConsumer) {
    let rb = HeapRb::<f32>::new(capacity_samples.max(AEC_FRAME_SAMPLES * 8));
    let (prod, cons) = rb.split();
    (AecReferenceProducer { prod }, AecReferenceConsumer { cons })
}

enum AecCmd {
    Process {
        render: Vec<f32>,
        capture: Vec<f32>,
    },
    Reset,
    Shutdown,
}

fn build_aec() -> Option<VoipAec3> {
    VoipAec3::builder(48_000, 1, 1)
        .enable_high_pass(false)
        .build()
        .ok()
}

fn run_aec_worker(cmd_rx: &Receiver<AecCmd>, out_tx: &SyncSender<Vec<f32>>) {
    let mut aec = build_aec();
    let mut out = vec![0.0_f32; AEC_FRAME_SAMPLES];

    while let Ok(cmd) = cmd_rx.recv() {
        match cmd {
            AecCmd::Process { render, capture } => {
                if let Some(engine) = aec.as_mut() {
                    let _ = engine.handle_render_frame(&render);
                    if engine.process_capture_frame(&capture, false, &mut out).is_ok() {
                        let _ = out_tx.send(out.clone());
                    } else {
                        let _ = out_tx.send(capture);
                    }
                } else {
                    let _ = out_tx.send(capture);
                }
            }
            AecCmd::Reset => {
                aec = build_aec();
            }
            AecCmd::Shutdown => break,
        }
    }
}

/// Acoustic Echo Cancellation filter implementing [`AudioFilter`].
pub struct AecFilter {
    cmd_tx: SyncSender<AecCmd>,
    out_rx: Receiver<Vec<f32>>,
    worker: Option<JoinHandle<()>>,
    ref_cons: AecReferenceConsumer,
    enabled: bool,
    render_buf: Vec<f32>,
    capture_buf: Vec<f32>,
}

impl std::fmt::Debug for AecFilter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AecFilter")
            .field("enabled", &self.enabled)
            .finish_non_exhaustive()
    }
}

impl Drop for AecFilter {
    fn drop(&mut self) {
        let _ = self.cmd_tx.send(AecCmd::Shutdown);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

impl AecFilter {
    /// Create a new [`AecFilter`] reading far-end reference audio from `ref_cons`.
    #[must_use]
    pub fn new(ref_cons: AecReferenceConsumer, enabled: bool) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::sync_channel::<AecCmd>(4);
        let (out_tx, out_rx) = mpsc::sync_channel::<Vec<f32>>(4);
        let worker = thread::Builder::new()
            .name("aec3-worker".to_string())
            .spawn(move || run_aec_worker(&cmd_rx, &out_tx))
            .ok();

        Self {
            cmd_tx,
            out_rx,
            worker,
            ref_cons,
            enabled,
            render_buf: vec![0.0; AEC_FRAME_SAMPLES],
            capture_buf: vec![0.0; AEC_FRAME_SAMPLES],
        }
    }
}

impl AudioFilter for AecFilter {
    fn name(&self) -> &str {
        "AEC3"
    }

    fn process(&mut self, frame: &mut AudioFrame) -> Result<()> {
        if !self.enabled || frame.format.sample_rate != 48_000 || frame.format.channels != 1 {
            self.ref_cons.clear();
            return Ok(());
        }
        if frame.format.sample_format != SampleFormat::F32 {
            return Ok(());
        }

        let chunk_bytes = AEC_FRAME_SAMPLES * 4;
        for byte_chunk in frame.data.chunks_exact_mut(chunk_bytes) {
            for (dst, src) in self.capture_buf.iter_mut().zip(byte_chunk.chunks_exact(4)) {
                *dst = f32::from_le_bytes([src[0], src[1], src[2], src[3]]);
            }
            self.ref_cons.read_aligned(&mut self.render_buf);
            if self
                .cmd_tx
                .send(AecCmd::Process {
                    render: self.render_buf.clone(),
                    capture: self.capture_buf.clone(),
                })
                .is_err()
            {
                break;
            }
            let Ok(processed) = self.out_rx.recv() else {
                break;
            };
            for (dst, &sample) in byte_chunk.chunks_exact_mut(4).zip(processed.iter()) {
                dst.copy_from_slice(&sample.to_le_bytes());
            }
        }
        Ok(())
    }

    fn reset(&mut self) {
        self.ref_cons.clear();
        let _ = self.cmd_tx.send(AecCmd::Reset);
    }

    fn is_enabled(&self) -> bool {
        self.enabled
    }

    fn set_enabled(&mut self, enabled: bool) {
        if self.enabled != enabled {
            self.enabled = enabled;
            self.reset();
        }
    }
}
