/**
 * Deterministic pure-JS WAV cue synthesizer for crisp OOPZ / Discord-style
 * voice chat chimes (join, leave, mute, unmute, deafen, undeafen, soft pop).
 *
 * Generates tiny cached `data:audio/wav;base64,...` data URLs on demand so no
 * binary audio blobs need to be bundled and every cue plays cleanly via `Audio`.
 */

export interface ToneNote {
  /** Fundamental frequency in Hz. */
  readonly freq: number;
  /** Offset from start of clip in seconds. */
  readonly startSec: number;
  /** Note duration in seconds. */
  readonly durationSec: number;
  /** Peak amplitude multiplier (0..1). Defaults to 0.34. */
  readonly gain?: number;
  /** Optional 2nd harmonic blend (0..1). Defaults to 0.18. */
  readonly harmonic?: number;
}

const SAMPLE_RATE = 24_000;

function encodeWavBase64(samples: Float32Array): string {
  const numSamples = samples.length;
  const dataSize = numSamples * 2;
  const buf = new ArrayBuffer(44 + dataSize);
  const view = new DataView(buf);

  const writeStr = (offset: number, s: string) => {
    for (let i = 0; i < s.length; i++) {
      view.setUint8(offset + i, s.charCodeAt(i));
    }
  };

  writeStr(0, "RIFF");
  view.setUint32(4, 36 + dataSize, true);
  writeStr(8, "WAVE");
  writeStr(12, "fmt ");
  view.setUint32(16, 16, true); // PCM chunk size
  view.setUint16(20, 1, true); // PCM format
  view.setUint16(22, 1, true); // Mono
  view.setUint32(24, SAMPLE_RATE, true);
  view.setUint32(28, SAMPLE_RATE * 2, true);
  view.setUint16(32, 2, true);
  view.setUint16(34, 16, true);
  writeStr(36, "data");
  view.setUint32(40, dataSize, true);

  let pos = 44;
  for (let i = 0; i < numSamples; i++) {
    const clamped = Math.max(-1, Math.min(1, samples[i]));
    view.setInt16(pos, clamped < 0 ? clamped * 0x8000 : clamped * 0x7fff, true);
    pos += 2;
  }

  const bytes = new Uint8Array(buf);
  let binary = "";
  const CHUNK = 0x2000;
  for (let i = 0; i < bytes.length; i += CHUNK) {
    const slice = bytes.subarray(i, Math.min(i + CHUNK, bytes.length));
    binary += String.fromCharCode(...slice);
  }
  return `data:audio/wav;base64,${btoa(binary)}`;
}

/** Synthesize a sequence of soft-enveloped sine+harmonic chimes into a WAV data URL. */
export function synthesizeToneSequence(notes: readonly ToneNote[]): string {
  let totalSec = 0.05;
  for (const n of notes) {
    totalSec = Math.max(totalSec, n.startSec + n.durationSec + 0.03);
  }
  const len = Math.ceil(totalSec * SAMPLE_RATE);
  const out = new Float32Array(len);

  for (const note of notes) {
    const startIdx = Math.max(0, Math.floor(note.startSec * SAMPLE_RATE));
    const durSamples = Math.max(1, Math.floor(note.durationSec * SAMPLE_RATE));
    const endIdx = Math.min(len, startIdx + durSamples);
    const gain = note.gain ?? 0.34;
    const harmonic = note.harmonic ?? 0.18;
    const attackSamples = Math.max(1, Math.floor(0.01 * SAMPLE_RATE));

    for (let idx = startIdx; idx < endIdx; idx++) {
      const local = idx - startIdx;
      const t = local / SAMPLE_RATE;
      const progress = local / durSamples;
      const attack = local < attackSamples
        ? 0.5 * (1 - Math.cos((Math.PI * local) / attackSamples))
        : 1;
      const release = Math.pow(1 - progress, 1.55);
      const env = attack * release;

      const phase = 2 * Math.PI * note.freq * t;
      const wave = Math.sin(phase) + harmonic * Math.sin(phase * 2);
      out[idx] += wave * gain * env;
    }
  }

  // Soft-clip safeguard if notes overlap
  for (let i = 0; i < len; i++) {
    if (out[i] > 0.92) out[i] = 0.92;
    else if (out[i] < -0.92) out[i] = -0.92;
  }

  return encodeWavBase64(out);
}

export type VoiceCueId =
  | "cue-join"
  | "cue-leave"
  | "cue-mute"
  | "cue-unmute"
  | "cue-deafen"
  | "cue-undeafen"
  | "cue-pop"
  | "cue-disconnect"
  | "cue-reconnect"
  | "cue-muted-alert";

const CUE_RECIPES: Record<VoiceCueId, readonly ToneNote[]> = {
  // Warm rising fifth (C5 -> G5)
  "cue-join": [
    { freq: 523.25, startSec: 0, durationSec: 0.095, gain: 0.28 },
    { freq: 783.99, startSec: 0.068, durationSec: 0.145, gain: 0.34 },
  ],
  // Gentle falling fifth (G5 -> C5)
  "cue-leave": [
    { freq: 783.99, startSec: 0, durationSec: 0.085, gain: 0.26 },
    { freq: 523.25, startSec: 0.065, durationSec: 0.145, gain: 0.28 },
  ],
  // Subtle downward mic-off blip (E5 -> B4)
  "cue-mute": [
    { freq: 659.25, startSec: 0, durationSec: 0.055, gain: 0.24, harmonic: 0.1 },
    { freq: 493.88, startSec: 0.042, durationSec: 0.09, gain: 0.26, harmonic: 0.08 },
  ],
  // Crisp upward mic-on blip (B4 -> E5)
  "cue-unmute": [
    { freq: 493.88, startSec: 0, durationSec: 0.055, gain: 0.24, harmonic: 0.12 },
    { freq: 659.25, startSec: 0.042, durationSec: 0.105, gain: 0.3, harmonic: 0.14 },
  ],
  // Three-note descending chime for deafen (F#5 -> C#5 -> A4)
  "cue-deafen": [
    { freq: 739.99, startSec: 0, durationSec: 0.07, gain: 0.24 },
    { freq: 554.37, startSec: 0.052, durationSec: 0.075, gain: 0.25 },
    { freq: 440.0, startSec: 0.105, durationSec: 0.13, gain: 0.28 },
  ],
  // Three-note ascending chime for undeafen (A4 -> C#5 -> F#5)
  "cue-undeafen": [
    { freq: 440.0, startSec: 0, durationSec: 0.07, gain: 0.24 },
    { freq: 554.37, startSec: 0.052, durationSec: 0.075, gain: 0.27 },
    { freq: 739.99, startSec: 0.105, durationSec: 0.14, gain: 0.32 },
  ],
  // Ultra-light rounded chat pop (D5 -> A5)
  "cue-pop": [
    { freq: 587.33, startSec: 0, durationSec: 0.04, gain: 0.22, harmonic: 0.06 },
    { freq: 880.0, startSec: 0.025, durationSec: 0.065, gain: 0.24, harmonic: 0.08 },
  ],
  // Low falling double-tone for connection drop (F4 -> C4)
  "cue-disconnect": [
    { freq: 349.23, startSec: 0, durationSec: 0.09, gain: 0.26, harmonic: 0.08 },
    { freq: 261.63, startSec: 0.085, durationSec: 0.16, gain: 0.28, harmonic: 0.06 },
  ],
  // Crisp short rising chime for reconnect recovery (E5 -> A5)
  "cue-reconnect": [
    { freq: 659.25, startSec: 0, durationSec: 0.07, gain: 0.24, harmonic: 0.1 },
    { freq: 880.0, startSec: 0.06, durationSec: 0.13, gain: 0.28, harmonic: 0.12 },
  ],
  // Soft single blip reminding user they are talking while muted (A4)
  "cue-muted-alert": [
    { freq: 440.0, startSec: 0, durationSec: 0.065, gain: 0.2, harmonic: 0.06 },
  ],
};

const cache: Partial<Record<VoiceCueId, string>> = {};

export function getVoiceCueUrl(id: VoiceCueId): string {
  const cached = cache[id];
  if (cached) return cached;
  const url = synthesizeToneSequence(CUE_RECIPES[id]);
  cache[id] = url;
  return url;
}

export const VOICE_CUE_URLS: Record<VoiceCueId, string> = {
  "cue-join": getVoiceCueUrl("cue-join"),
  "cue-leave": getVoiceCueUrl("cue-leave"),
  "cue-mute": getVoiceCueUrl("cue-mute"),
  "cue-unmute": getVoiceCueUrl("cue-unmute"),
  "cue-deafen": getVoiceCueUrl("cue-deafen"),
  "cue-undeafen": getVoiceCueUrl("cue-undeafen"),
  "cue-pop": getVoiceCueUrl("cue-pop"),
  "cue-disconnect": getVoiceCueUrl("cue-disconnect"),
  "cue-reconnect": getVoiceCueUrl("cue-reconnect"),
  "cue-muted-alert": getVoiceCueUrl("cue-muted-alert"),
};
