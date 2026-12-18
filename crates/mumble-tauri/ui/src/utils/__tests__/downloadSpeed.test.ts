import { describe, expect, it } from "vitest";
import { formatBytes, formatSpeed, SpeedTracker } from "../downloadSpeed";

describe("downloadSpeed", () => {
  it("formats byte sizes across B / KB / MB / GB", () => {
    expect(formatBytes(512)).toBe("512 B");
    expect(formatBytes(1536)).toBe("1.5 KB");
    expect(formatBytes(10 * 1024 * 1024)).toBe("10.0 MB");
    expect(formatBytes(2 * 1024 * 1024 * 1024)).toBe("2.00 GB");
  });

  it("formats transfer speeds in B/s, KB/s, MB/s", () => {
    expect(formatSpeed(0)).toBe("0 B/s");
    expect(formatSpeed(800)).toBe("800 B/s");
    expect(formatSpeed(512 * 1024)).toBe("512.0 KB/s");
    expect(formatSpeed(10 * 1024 * 1024)).toBe("10.0 MB/s");
  });

  it("tracks smoothed speed over >=250ms sampling windows", () => {
    const tracker = new SpeedTracker();
    tracker.reset(0);
    // Within 250ms window: holds 0
    expect(tracker.sample(1024 * 1024, 100)).toBe(0);
    // At 500ms: 5 MB in 0.5s = 10 MB/s
    const rate = tracker.sample(5 * 1024 * 1024, 500);
    expect(formatSpeed(rate)).toBe("10.0 MB/s");
  });
});
