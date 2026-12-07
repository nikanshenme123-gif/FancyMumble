import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, fireEvent, waitFor, act } from "@testing-library/react";
import type { UpdateInfo } from "../api";

const invokeMock = vi.fn<(cmd: string, args?: unknown) => Promise<unknown>>();
const openUrlMock = vi.fn<(url: string) => Promise<void>>();
const listeners = new Map<string, (event: { payload: unknown }) => void>();

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(args[0] as string, args[1]),
}));

vi.mock("@tauri-apps/plugin-opener", () => ({
  openUrl: (url: string) => openUrlMock(url),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (event: string, cb: (ev: { payload: unknown }) => void) => {
    listeners.set(event, cb);
    return () => {
      listeners.delete(event);
    };
  }),
}));

vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({
    close: vi.fn().mockResolvedValue(undefined),
  }),
}));

vi.mock("../../utils/store", () => ({
  load: vi.fn(),
}));

import UpdaterWindow from "../UpdaterWindow";

describe("UpdaterWindow startup splash", () => {
  beforeEach(() => {
    invokeMock.mockReset().mockResolvedValue(null);
    openUrlMock.mockReset().mockResolvedValue(undefined);
    listeners.clear();
    window.history.replaceState({}, "", "/?updater=1&checking=1");
  });

  it("shows checking splash without calling updater_check and transitions when check-result arrives", async () => {
    render(<UpdaterWindow />);

    expect(screen.getByText("Checking for updates")).toBeTruthy();
    expect(screen.getByText("Skip & open app")).toBeTruthy();

    await waitFor(() => {
      expect(listeners.has("updater://check-result")).toBe(true);
    });
    expect(invokeMock).not.toHaveBeenCalledWith("updater_check", expect.anything());
    expect(invokeMock).not.toHaveBeenCalledWith("updater_check");

    const info: UpdateInfo = {
      version: "0.3.3",
      current_version: "0.3.2",
      date: null,
      body: "Splash test release",
    };

    act(() => {
      listeners.get("updater://check-result")?.({ payload: info });
    });

    await waitFor(() => {
      expect(screen.getByText("Update available")).toBeTruthy();
    });
    expect(screen.getByText("v0.3.2")).toBeTruthy();
    expect(screen.getByText("v0.3.3")).toBeTruthy();
    expect(screen.getByText("Update now")).toBeTruthy();
  });

  it("dismisses splash and reveals main window when Skip is clicked", async () => {
    render(<UpdaterWindow />);

    fireEvent.click(screen.getByText("Skip & open app"));

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("updater_dismiss", undefined);
    });
  });

  it("shows failure message and retries startup check when updater://check-error arrives", async () => {
    render(<UpdaterWindow />);

    await waitFor(() => {
      expect(listeners.has("updater://check-error")).toBe(true);
    });

    act(() => {
      listeners.get("updater://check-error")?.({
        payload: { timed_out: false, message: "network unreachable" },
      });
    });

    await waitFor(() => {
      expect(screen.getByText("Update check failed")).toBeTruthy();
    });
    expect(screen.getByText("network unreachable")).toBeTruthy();
    expect(screen.getByText("Skip & open app")).toBeTruthy();

    fireEvent.click(screen.getByText("Retry"));

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("updater_retry_startup_check", undefined);
    });
    expect(screen.getByText("Checking for updates")).toBeTruthy();
  });

  it("shows timeout heading when timed_out is true and allows skipping", async () => {
    invokeMock.mockImplementation(async (cmd) => {
      if (cmd === "updater_check_error") {
        return { timed_out: true, message: "检测更新超时（12s），请重试" };
      }
      return null;
    });

    render(<UpdaterWindow />);

    await waitFor(() => {
      expect(screen.getByText("Update check timed out")).toBeTruthy();
    });
    expect(screen.getByText("检测更新超时（12s），请重试")).toBeTruthy();

    fireEvent.click(screen.getByText("Skip & open app"));

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("updater_dismiss", undefined);
    });
  });

  it("shows Retry and Close buttons when auto-install download fails", async () => {
    window.history.replaceState({}, "", "/?updater=1&auto=1");
    const info: UpdateInfo = {
      version: "0.3.4",
      current_version: "0.3.3",
      date: null,
      body: "Auto install release",
    };
    invokeMock.mockImplementation(async (cmd) => {
      if (cmd === "updater_pending") return info;
      if (cmd === "updater_download_and_install") {
        throw new Error("mirror failure");
      }
      return null;
    });

    render(<UpdaterWindow />);

    await waitFor(() => {
      expect(screen.getByText("Update failed")).toBeTruthy();
    });
    expect(screen.getByText("mirror failure")).toBeTruthy();
    expect(screen.getByText("Retry")).toBeTruthy();
    expect(screen.getByText("Close")).toBeTruthy();
  });

  it("renders markdown release notes and opens http(s) links via opener", async () => {
    window.history.replaceState({}, "", "/?updater=1");
    const info: UpdateInfo = {
      version: "0.3.5",
      current_version: "0.3.4",
      date: null,
      body: "## Changes\n- Fixed **bug**\n- [PR #1](https://example.com/pr/1)",
    };
    invokeMock.mockImplementation(async (cmd) => {
      if (cmd === "updater_pending") return info;
      return null;
    });

    render(<UpdaterWindow />);

    await waitFor(() => {
      expect(screen.getByRole("heading", { level: 2, name: "Changes" })).toBeTruthy();
    });
    const bold = screen.getByText("bug");
    expect(bold.tagName).toBe("STRONG");

    const link = screen.getByRole("link", { name: "PR #1" });
    expect(link.getAttribute("href")).toBe("https://example.com/pr/1");

    const clickEvent = new MouseEvent("click", { bubbles: true, cancelable: true });
    link.dispatchEvent(clickEvent);
    expect(clickEvent.defaultPrevented).toBe(true);

    await waitFor(() => {
      expect(openUrlMock).toHaveBeenCalledWith("https://example.com/pr/1");
    });
  });
});
