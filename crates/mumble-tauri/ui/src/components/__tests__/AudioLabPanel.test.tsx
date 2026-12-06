import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, fireEvent, waitFor, act } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import AudioLabPanel from "../server/AudioLabPanel";
import { useAppStore } from "../../store";
import { AUDIO_SETTINGS_CHANGED_EVENT } from "../../utils/audioActivation";

const MOCK_SETTINGS = {
  selected_device: null,
  auto_gain: true,
  vad_threshold: 0.01,
  max_gain_db: 15,
  noise_gate_close_ratio: 0.8,
  hold_frames: 15,
  push_to_talk: false,
  push_to_talk_key: null,
  bitrate_bps: 72000,
  frame_size_ms: 20,
  noise_suppression: true,
  denoiser_algorithm: "deepfilternet",
  denoiser_params: {},
  selected_output_device: null,
  input_volume: 1.0,
  output_volume: 1.0,
  auto_input_sensitivity: false,
  force_tcp_audio: false,
};

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn((cmd: string) => {
    if (cmd === "get_audio_settings") {
      return Promise.resolve({ ...MOCK_SETTINGS });
    }
    return Promise.resolve();
  }),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(() => Promise.resolve(() => {})),
}));

vi.mock("../../preferencesStorage", () => ({
  saveAudioSettings: vi.fn(() => Promise.resolve()),
}));

describe("AudioLabPanel", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.mocked(invoke).mockImplementation((cmd: string) => {
      if (cmd === "get_audio_settings") {
        return Promise.resolve({ ...MOCK_SETTINGS });
      }
      return Promise.resolve();
    });
    vi.mocked(listen).mockImplementation(() => Promise.resolve(() => {}));
    useAppStore.setState({ udpActive: false, voiceState: "active" });
  });

  it("displays TCP tunnel badge when udpActive is false and UDP when true", () => {
    const { rerender } = render(<AudioLabPanel onClose={() => {}} />);
    expect(screen.getByTestId("audiolab-transport").textContent).toBe("TCP 隧道");

    useAppStore.setState({ udpActive: true });
    rerender(<AudioLabPanel onClose={() => {}} />);
    expect(screen.getByTestId("audiolab-transport").textContent).toBe("UDP 直连");
  });

  it("applies studio preset and invokes set_audio_settings", async () => {
    render(<AudioLabPanel onClose={() => {}} />);
    const gamingBtn = await screen.findByTestId("audiolab-preset-gaming");
    await waitFor(() => expect((gamingBtn as HTMLButtonElement).disabled).toBe(false));

    fireEvent.click(gamingBtn);
    await waitFor(() => {
      expect(invoke).toHaveBeenCalledWith(
        "set_audio_settings",
        expect.objectContaining({
          settings: expect.objectContaining({
            denoiser_algorithm: "rnnoise",
            noise_suppression: true,
            denoiser_params: {},
          }),
        }),
      );
    });
  });

  it("toggles mic test and starts solo voice replay", async () => {
    render(<AudioLabPanel onClose={() => {}} />);

    fireEvent.click(screen.getByTestId("audiolab-mic-test"));
    await waitFor(() => expect(invoke).toHaveBeenCalledWith("start_mic_test"));

    fireEvent.click(screen.getByTestId("audiolab-mic-test"));
    await waitFor(() => expect(invoke).toHaveBeenCalledWith("stop_mic_test"));

    fireEvent.click(screen.getByTestId("audiolab-replay"));
    await waitFor(() => expect(invoke).toHaveBeenCalledWith("start_voice_replay"));
  });

  it("calls onClose when close button is clicked", () => {
    const onClose = vi.fn();
    render(<AudioLabPanel onClose={onClose} />);
    fireEvent.click(screen.getByLabelText("关闭语音诊断"));
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("preserves activation mode and resets stale denoiser_params when applying preset", async () => {
    vi.mocked(invoke).mockImplementationOnce((cmd: string) => {
      if (cmd === "get_audio_settings") {
        return Promise.resolve({
          ...MOCK_SETTINGS,
          noise_suppression: false,
          push_to_talk: true,
          denoiser_algorithm: "rnnoise",
          denoiser_params: { atten_lim_db: 40, post_filter_beta: 0.02 },
        });
      }
      return Promise.resolve();
    });

    render(<AudioLabPanel onClose={() => {}} />);
    await screen.findByLabelText("噪声门触发阈值");

    const gamingBtn = screen.getByTestId("audiolab-preset-gaming");
    const clarityBtn = screen.getByTestId("audiolab-preset-clarity");
    expect(gamingBtn.className).toMatch(/presetBtnActive/);

    fireEvent.click(clarityBtn);
    await waitFor(() => {
      expect(invoke).toHaveBeenCalledWith(
        "set_audio_settings",
        expect.objectContaining({
          settings: expect.objectContaining({
            denoiser_algorithm: "deepfilternet",
            noise_suppression: false,
            push_to_talk: true,
            denoiser_params: {},
          }),
        }),
      );
    });
  });

  it("syncs external activation-mode changes before threshold slider saves", async () => {
    render(<AudioLabPanel onClose={() => {}} />);
    const slider = await screen.findByLabelText("噪声门触发阈值");

    act(() => {
      window.dispatchEvent(
        new CustomEvent(AUDIO_SETTINGS_CHANGED_EVENT, {
          detail: {
            ...MOCK_SETTINGS,
            push_to_talk: true,
            noise_suppression: false,
          },
        }),
      );
    });

    vi.useFakeTimers();
    try {
      fireEvent.change(slider, { target: { value: "0.025" } });
      await vi.advanceTimersByTimeAsync(150);

      const calls = vi
        .mocked(invoke)
        .mock.calls.filter(([cmd]) => cmd === "set_audio_settings");
      expect(calls).toHaveLength(1);
      expect(calls[0]?.[1]).toEqual({
        settings: expect.objectContaining({
          vad_threshold: 0.025,
          push_to_talk: true,
          noise_suppression: false,
        }),
      });
    } finally {
      vi.useRealTimers();
    }
  });

  it("debounces threshold slider changes before persisting and applying", async () => {
    render(<AudioLabPanel onClose={() => {}} />);
    const slider = await screen.findByLabelText("噪声门触发阈值");

    vi.useFakeTimers();
    try {
      fireEvent.change(slider, { target: { value: "0.02" } });
      fireEvent.change(slider, { target: { value: "0.035" } });
      fireEvent.change(slider, { target: { value: "0.05" } });

      expect(
        vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === "set_audio_settings"),
      ).toHaveLength(0);

      await vi.advanceTimersByTimeAsync(150);

      const calls = vi
        .mocked(invoke)
        .mock.calls.filter(([cmd]) => cmd === "set_audio_settings");
      expect(calls).toHaveLength(1);
      expect(calls[0]?.[1]).toEqual({
        settings: expect.objectContaining({
          vad_threshold: 0.05,
          auto_input_sensitivity: false,
        }),
      });
    } finally {
      vi.useRealTimers();
    }
  });

  it("stops active mic test before starting solo voice replay", async () => {
    render(<AudioLabPanel onClose={() => {}} />);

    fireEvent.click(screen.getByTestId("audiolab-mic-test"));
    await waitFor(() => expect(invoke).toHaveBeenCalledWith("start_mic_test"));

    fireEvent.click(screen.getByTestId("audiolab-replay"));
    await waitFor(() => expect(invoke).toHaveBeenCalledWith("start_voice_replay"));

    const cmds = vi.mocked(invoke).mock.calls.map(([cmd]) => cmd);
    const stopIdx = cmds.lastIndexOf("stop_mic_test");
    const replayIdx = cmds.lastIndexOf("start_voice_replay");
    expect(stopIdx).toBeGreaterThan(-1);
    expect(replayIdx).toBeGreaterThan(stopIdx);
  });

  it("stops active voice replay on unmount even before voice-replay-state arrives", async () => {
    const { unmount } = render(<AudioLabPanel onClose={() => {}} />);

    fireEvent.click(screen.getByTestId("audiolab-replay"));
    await waitFor(() => expect(invoke).toHaveBeenCalledWith("start_voice_replay"));

    unmount();

    const stopCalls = vi
      .mocked(invoke)
      .mock.calls.filter(([cmd]) => cmd === "stop_voice_replay");
    expect(stopCalls).toHaveLength(2);
  });

  it("scales playback progress bar against total_ms instead of 20s capacity", async () => {
    let replayHandler: ((ev: { payload: unknown }) => void) | null = null;
    vi.mocked(listen).mockImplementation((event, handler) => {
      if (event === "voice-replay-state") {
        replayHandler = handler as (ev: { payload: unknown }) => void;
      }
      return Promise.resolve(() => {});
    });

    render(<AudioLabPanel onClose={() => {}} />);
    await waitFor(() => expect(replayHandler).not.toBeNull());

    act(() => {
      replayHandler?.({ payload: { phase: "playing", elapsed_ms: 1500, total_ms: 3000 } });
    });

    const fillEl = screen.getByTestId("audiolab-replay").querySelector("span");
    expect(fillEl?.style.width).toBe("50%");
  });

  it("stops mic test if panel unmounts before start_mic_test resolves", async () => {
    let resolveMicStart!: () => void;
    vi.mocked(invoke).mockImplementation((cmd: string) => {
      if (cmd === "get_audio_settings") {
        return Promise.resolve({ ...MOCK_SETTINGS });
      }
      if (cmd === "start_mic_test") {
        return new Promise<void>((resolve) => {
          resolveMicStart = resolve;
        });
      }
      return Promise.resolve();
    });

    const { unmount } = render(<AudioLabPanel onClose={() => {}} />);
    fireEvent.click(screen.getByTestId("audiolab-mic-test"));
    await waitFor(() => expect(invoke).toHaveBeenCalledWith("start_mic_test"));

    unmount();
    resolveMicStart();

    await waitFor(() => expect(invoke).toHaveBeenCalledWith("stop_mic_test"));
  });

  it("combines from_client and to_client counters in packet loss percentage", async () => {
    let statsHandler: ((ev: { payload: unknown }) => void) | null = null;
    vi.mocked(listen).mockImplementation((event, handler) => {
      if (event === "crypto-stats") {
        statsHandler = handler as (ev: { payload: unknown }) => void;
      }
      return Promise.resolve(() => {});
    });

    render(<AudioLabPanel onClose={() => {}} />);
    await waitFor(() => expect(statsHandler).not.toBeNull());

    act(() => {
      statsHandler?.({
        payload: {
          from_client: { good: 90, lost: 10, late: 0, resync: 0 },
          to_client: { good: 0, lost: 0, late: 0, resync: 0 },
        },
      });
    });

    expect(screen.getByText(/10\.0%/)).toBeTruthy();
  });
});
