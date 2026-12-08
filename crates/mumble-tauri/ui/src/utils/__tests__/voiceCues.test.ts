import { describe, it, expect } from "vitest";
import { VOICE_CUE_URLS, type VoiceCueId } from "../voiceCues";

describe("voiceCues WAV synthesizer", () => {
  const cueIds: VoiceCueId[] = [
    "cue-join",
    "cue-leave",
    "cue-mute",
    "cue-unmute",
    "cue-deafen",
    "cue-undeafen",
    "cue-pop",
  ];

  it("generates valid RIFF/WAVE base64 data URLs for all voice cues", () => {
    for (const id of cueIds) {
      const url = VOICE_CUE_URLS[id];
      expect(url.startsWith("data:audio/wav;base64,")).toBe(true);
      const b64 = url.slice("data:audio/wav;base64,".length);
      const raw = Buffer.from(b64, "base64");
      expect(raw.subarray(0, 4).toString("ascii")).toBe("RIFF");
      expect(raw.subarray(8, 12).toString("ascii")).toBe("WAVE");
      expect(raw.length).toBeGreaterThan(1000);
    }
  });
});
