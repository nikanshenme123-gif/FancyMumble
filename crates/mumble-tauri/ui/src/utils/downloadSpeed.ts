/** Shared byte/speed formatting and smoothed download-rate tracker. */

export function formatBytes(n: number): string {
  if (!Number.isFinite(n) || n < 0) return "0 B";
  if (n < 1024) return `${Math.round(n)} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  if (n < 1024 * 1024 * 1024) return `${(n / (1024 * 1024)).toFixed(1)} MB`;
  return `${(n / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

export function formatSpeed(bytesPerSec: number): string {
  if (!Number.isFinite(bytesPerSec) || bytesPerSec <= 0) return "0 B/s";
  if (bytesPerSec < 1024) return `${Math.round(bytesPerSec)} B/s`;
  if (bytesPerSec < 1024 * 1024) return `${(bytesPerSec / 1024).toFixed(1)} KB/s`;
  return `${(bytesPerSec / (1024 * 1024)).toFixed(1)} MB/s`;
}

/** Exponentially-smoothed transfer rate estimator (~250 ms sampling window). */
export class SpeedTracker {
  private lastBytes = 0;
  private lastTime = 0;
  private rate = 0;

  reset(now = performance.now()): void {
    this.lastBytes = 0;
    this.lastTime = now;
    this.rate = 0;
  }

  sample(downloaded: number, now = performance.now()): number {
    if (this.lastTime === 0) {
      this.lastBytes = downloaded;
      this.lastTime = now;
      return this.rate;
    }
    const dtMs = now - this.lastTime;
    if (dtMs >= 250) {
      const deltaBytes = Math.max(0, downloaded - this.lastBytes);
      const instant = (deltaBytes * 1000) / dtMs;
      this.rate = this.rate > 0 ? this.rate * 0.65 + instant * 0.35 : instant;
      this.lastBytes = downloaded;
      this.lastTime = now;
    }
    return this.rate;
  }
}
