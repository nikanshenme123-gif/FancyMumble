import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, waitFor, act } from "@testing-library/react";

const invokeMock = vi.fn<(cmd: string, args?: unknown) => Promise<unknown>>();
const connectMock = vi.fn<(...args: unknown[]) => Promise<void>>();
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

vi.mock("react-router-dom", () => ({
  useNavigate: () => vi.fn(),
}));

vi.mock("../../utils/platform", () => ({
  isDesktopPlatform: () => true,
  isMobile: false,
}));

vi.mock("../../utils/e2e", () => ({
  isE2E: () => false,
}));

vi.mock("../../serverStorage", () => ({
  getSavedServers: vi.fn(async () => [
    {
      id: "srv-1",
      label: "Main Voice",
      host: "voice.example.org",
      port: 10611,
      username: "Tester",
      cert_label: "default",
      favorite: true,
      autoConnect: true,
    },
  ]),
  addServer: vi.fn(),
  removeServer: vi.fn(),
  updateServer: vi.fn(),
  getServerPassword: vi.fn(async () => null),
  setServerPassword: vi.fn(),
}));

vi.mock("../../preferencesStorage", () => ({
  getPreferences: vi.fn(async () => ({
    userMode: "normal",
    hasCompletedSetup: true,
    defaultUsername: "Tester",
  })),
}));

const storeState = {
  connect: (...args: unknown[]) => connectMock(...args),
  disconnect: vi.fn(async () => {}),
  status: "disconnected",
  error: null,
  passwordRequired: false,
  pendingConnect: null,
  retryWithPassword: vi.fn(),
  dismissPasswordPrompt: vi.fn(),
  bootstrapStage: null,
};

vi.mock("../../store", () => ({
  useAppStore: Object.assign(() => storeState, {
    getState: () => storeState,
  }),
}));

import ConnectPage from "../ConnectPage";

describe("ConnectPage startup autoConnect gating", () => {
  beforeEach(() => {
    listeners.clear();
    connectMock.mockReset().mockResolvedValue(undefined);
    invokeMock.mockReset().mockImplementation(async (cmd: string) => {
      if (cmd === "is_main_window_revealed") return false;
      if (cmd === "list_certificates") return ["default"];
      if (cmd === "ping_server") {
        return {
          online: true,
          latency_ms: 20,
          user_count: 1,
          max_user_count: 10,
          server_version: "1.5.0",
        };
      }
      return null;
    });
  });

  it("waits for main-window-revealed before triggering autoConnect", async () => {
    render(<ConnectPage />);

    await waitFor(() => {
      expect(listeners.has("main-window-revealed")).toBe(true);
    });
    expect(connectMock).not.toHaveBeenCalled();

    act(() => {
      listeners.get("main-window-revealed")?.({ payload: null });
    });

    await waitFor(() => {
      expect(connectMock).toHaveBeenCalledTimes(1);
    });
    expect(connectMock).toHaveBeenCalledWith(
      "voice.example.org",
      10611,
      "Tester",
      "default",
      null,
    );
  });
});
