import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, fireEvent, waitFor, act } from "@testing-library/react";
import type { UserPreferences } from "../../types";

const invokeMock = vi.fn<(cmd: string, args?: unknown) => Promise<unknown>>();
const windowMinimizeMock = vi.fn<() => Promise<void>>();
const windowCloseMock = vi.fn<() => Promise<void>>();
let currentWindowLabel = "main";

const mockPrefs: UserPreferences = {
  userMode: "normal",
  hasCompletedSetup: true,
  defaultUsername: "tester",
  timeFormat: "auto",
  convertToLocalTime: true,
  closeAction: "ask",
  minimizeToTray: true,
};

const updatePreferencesMock = vi.fn<(patch: Partial<UserPreferences>) => Promise<UserPreferences>>();

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) =>
    args.length > 1
      ? invokeMock(args[0] as string, args[1])
      : invokeMock(args[0] as string),
}));

vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({
    label: currentWindowLabel,
    minimize: windowMinimizeMock,
    toggleMaximize: vi.fn().mockResolvedValue(undefined),
    close: windowCloseMock,
  }),
}));

vi.mock("../../utils/platform", () => ({
  isDesktopPlatform: () => true,
  isMobile: false,
}));

vi.mock("../../preferencesStorage", () => ({
  getPreferences: vi.fn(async () => ({ ...mockPrefs })),
  updatePreferences: (...args: unknown[]) =>
    updatePreferencesMock(args[0] as Partial<UserPreferences>),
}));

vi.mock("../layout/ServerTabsBar", () => ({
  default: () => <div data-testid="server-tabs" />,
}));

import TitleBar from "../layout/TitleBar";
import CloseConfirmModal, { OPEN_CLOSE_CONFIRM_EVENT } from "../elements/CloseConfirmModal";

describe("Close-to-tray behaviour", () => {
  beforeEach(() => {
    invokeMock.mockReset().mockResolvedValue(undefined);
    windowMinimizeMock.mockReset().mockResolvedValue(undefined);
    windowCloseMock.mockReset().mockResolvedValue(undefined);
    updatePreferencesMock.mockReset().mockImplementation(async (patch) => {
      Object.assign(mockPrefs, patch);
      return { ...mockPrefs };
    });
    currentWindowLabel = "main";
    mockPrefs.closeAction = "ask";
    mockPrefs.minimizeToTray = true;
  });

  it("dispatches open-close-confirm when clicking X with closeAction='ask'", async () => {
    const events: Event[] = [];
    const listener = (e: Event) => events.push(e);
    window.addEventListener(OPEN_CLOSE_CONFIRM_EVENT, listener);

    render(<TitleBar />);
    fireEvent.click(screen.getByLabelText("Close"));

    await waitFor(() => {
      expect(events).toHaveLength(1);
    });
    expect(windowCloseMock).not.toHaveBeenCalled();
    expect(invokeMock).not.toHaveBeenCalled();

    window.removeEventListener(OPEN_CLOSE_CONFIRM_EVENT, listener);
  });

  it("minimizes directly to tray when closeAction='tray'", async () => {
    mockPrefs.closeAction = "tray";
    render(<TitleBar />);
    fireEvent.click(screen.getByLabelText("Close"));

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("execute_close_action", { action: "tray" });
    });
    expect(windowCloseMock).not.toHaveBeenCalled();
  });

  it("quits directly when closeAction='quit'", async () => {
    mockPrefs.closeAction = "quit";
    render(<TitleBar />);
    fireEvent.click(screen.getByLabelText("Close"));

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("execute_close_action", { action: "quit" });
    });
    expect(windowCloseMock).not.toHaveBeenCalled();
  });

  it("closes non-main popout windows directly", async () => {
    currentWindowLabel = "popout-123";
    render(<TitleBar />);
    fireEvent.click(screen.getByLabelText("Close"));

    await waitFor(() => {
      expect(windowCloseMock).toHaveBeenCalledTimes(1);
    });
    expect(invokeMock).not.toHaveBeenCalled();
  });

  it("CloseConfirmModal persists default choice only when checkbox is checked", async () => {
    render(<CloseConfirmModal />);

    act(() => {
      window.dispatchEvent(new CustomEvent(OPEN_CLOSE_CONFIRM_EVENT));
    });

    const trayBtn = await screen.findByText("Minimize to tray");
    fireEvent.click(trayBtn);

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("execute_close_action", { action: "tray" });
    });
    expect(updatePreferencesMock).not.toHaveBeenCalled();

    // Open again, check remember, and choose Quit completely
    invokeMock.mockClear();
    act(() => {
      window.dispatchEvent(new CustomEvent(OPEN_CLOSE_CONFIRM_EVENT));
    });

    const checkbox = await screen.findByRole("checkbox");
    fireEvent.click(checkbox);
    fireEvent.click(screen.getByText("Quit completely"));

    await waitFor(() => {
      expect(updatePreferencesMock).toHaveBeenCalledWith({ closeAction: "quit" });
      expect(invokeMock).toHaveBeenCalledWith("execute_close_action", { action: "quit" });
    });
  });

  it("CloseConfirmModal cancel leaves preferences untouched", async () => {
    render(<CloseConfirmModal />);

    act(() => {
      window.dispatchEvent(new CustomEvent(OPEN_CLOSE_CONFIRM_EVENT));
    });

    const cancelBtn = await screen.findByText("Cancel");
    fireEvent.click(cancelBtn);

    expect(updatePreferencesMock).not.toHaveBeenCalled();
    expect(invokeMock).not.toHaveBeenCalled();
    expect(screen.queryByRole("alertdialog")).toBeNull();
  });

  it("renders version badge next to Fancy Mumble title without calling invoke", () => {
    render(<TitleBar />);
    expect(screen.getByText("Fancy Mumble")).toBeTruthy();
    expect(screen.getByText(/^v\d+\.\d+\.\d+/)).toBeTruthy();
    expect(invokeMock).not.toHaveBeenCalled();
  });

  it("minimizes main window to tray when minimizeToTray is true", async () => {
    mockPrefs.minimizeToTray = true;
    render(<TitleBar />);
    fireEvent.click(screen.getByLabelText("Minimize"));

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("minimize_to_tray");
    });
    expect(windowMinimizeMock).not.toHaveBeenCalled();
  });

  it("uses native window minimize when minimizeToTray is false", async () => {
    mockPrefs.minimizeToTray = false;
    render(<TitleBar />);
    fireEvent.click(screen.getByLabelText("Minimize"));

    await waitFor(() => {
      expect(windowMinimizeMock).toHaveBeenCalledTimes(1);
    });
    expect(invokeMock).not.toHaveBeenCalled();
  });

  it("uses native window minimize on non-main popout windows", async () => {
    currentWindowLabel = "popout-123";
    mockPrefs.minimizeToTray = true;
    render(<TitleBar />);
    fireEvent.click(screen.getByLabelText("Minimize"));

    await waitFor(() => {
      expect(windowMinimizeMock).toHaveBeenCalledTimes(1);
    });
    expect(invokeMock).not.toHaveBeenCalled();
  });
});
