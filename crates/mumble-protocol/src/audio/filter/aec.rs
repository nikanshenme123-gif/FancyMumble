//! Acoustic Echo Cancellation (AEC) filter powered by pure-Rust `aec3`.
//!
//! Uses a lock-free SPSC [`ringbuf::HeapRb`] to receive far-end (speaker)
//! reference audio from the playback mixer and cancel echo from the
//! near-end (microphone) capture stream in 10 ms (480-sample @ 48 kHz mono)
//! chunks.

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

/// Acoustic Echo Cancellation filter implementing [`AudioFilter`].
pub struct AecFilter {
    aec: Option<VoipAec3>,
    ref_cons: AecReferenceConsumer,
    enabled: bool,
    render_buf: Vec<f32>,
    capture_buf: Vec<f32>,
    out_buf: Vec<f32>,
}

impl std::fmt::Debug for AecFilter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AecFilter")
            .field("enabled", &self.enabled)
            .finish_non_exhaustive()
    }
}

impl AecFilter {
    /// Create a new [`AecFilter`] reading far-end reference audio from `ref_cons`.
    #[must_use]
    pub fn new(ref_cons: AecReferenceConsumer, enabled: bool) -> Self {
        Self {
            aec: Self::build_aec(),
            ref_cons,
            enabled,
            render_buf: vec![0.0; AEC_FRAME_SAMPLES],
            capture_buf: vec![0.0; AEC_FRAME_SAMPLES],
            out_buf: vec![0.0; AEC_FRAME_SAMPLES],
        }
    }

    fn build_aec() -> Option<VoipAec3> {
        VoipAec3::builder(48_000, 1, 1)
            .enable_high_pass(false)
            .build()
            .ok()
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
        let Some(aec) = self.aec.as_mut() else {
            return Ok(());
        };

        let chunk_bytes = AEC_FRAME_SAMPLES * 4;
        for byte_chunk in frame.data.chunks_exact_mut(chunk_bytes) {
            for (dst, src) in self.capture_buf.iter_mut().zip(byte_chunk.chunks_exact(4)) {
                *dst = f32::from_le_bytes([src[0], src[1], src[2], src[3]]);
            }
            self.ref_cons.read_aligned(&mut self.render_buf);
            if aec.process_render(&self.render_buf).is_ok()
                && aec.process_capture(&self.capture_buf, &mut self.out_buf).is_ok()
            {
                for (dst, &sample) in byte_chunk.chunks_exact_mut(4).zip(self.out_buf.iter()) {
                    dst.copy_from_slice(&sample.to_le_bytes());
                }
            }
        }
        Ok(())
    }

    fn reset(&mut self) {
        self.ref_cons.clear();
        self.aec = Self::build_aec();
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
