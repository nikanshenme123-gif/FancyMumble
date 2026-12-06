import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, fireEvent, waitFor, act } from "@testing-library/react";
import type { UpdateInfo } from "../api";

const invokeMock = vi.fn<(cmd: string, args?: unknown) => Promise<unknown>>();
const listeners = new Map<string, (event: { payload: unknown }) => void>();

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(args[0] as string, args[1]),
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
});
