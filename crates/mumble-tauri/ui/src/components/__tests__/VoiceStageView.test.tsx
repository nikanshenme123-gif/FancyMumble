import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, fireEvent, waitFor } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { invoke } from "@tauri-apps/api/core";
import VoiceStageView from "../voice/VoiceStageView";
import { useAppStore } from "../../store";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => Promise.resolve()),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(() => Promise.resolve(() => {})),
}));

vi.mock("../../lazyBlobs", () => ({
  useUserAvatar: () => null,
}));

describe("VoiceStageView", () => {
  const toggleMute = vi.fn(() => Promise.resolve());
  const toggleDeafen = vi.fn(() => Promise.resolve());
  const enableVoice = vi.fn(() => Promise.resolve());
  const disableVoice = vi.fn(() => Promise.resolve());
  const joinChannel = vi.fn(() => Promise.resolve());
  const setUserVolume = vi.fn();

  beforeEach(() => {
    vi.clearAllMocks();
    useAppStore.setState({
      channels: [
        {
          id: 1,
          parent_id: 0,
          name: "开黑语音大厅",
          description_size: null,
          user_count: 2,
          permissions: null,
          temporary: false,
          position: 1,
          max_users: 0,
        },
      ],
      users: [
        {
          session: 1,
          name: "StudioTester",
          channel_id: 1,
          texture_size: null,
          mute: false,
          deaf: false,
          suppress: false,
          self_mute: false,
          self_deaf: false,
          priority_speaker: false,
        },
        {
          session: 2,
          name: "Alex",
          channel_id: 1,
          hash: "alex-cert-hash",
          texture_size: null,
          mute: false,
          deaf: false,
          suppress: false,
          self_mute: false,
          self_deaf: false,
          priority_speaker: false,
        },
      ],
      currentChannel: 1,
      selectedChannel: 1,
      ownSession: 1,
      talkingSessions: new Set([2]),
      voiceState: "active",
      udpActive: true,
      userVolumes: {},
      toggleMute,
      toggleDeafen,
      enableVoice,
      disableVoice,
      joinChannel,
      setUserVolume,
    });
  });

  it("renders channel members and marks talking users", () => {
    render(
      <MemoryRouter>
        <VoiceStageView
          onSwitchToChat={() => {}}
          onAudioLabToggle={() => {}}
          audioLabOpen={false}
        />
      </MemoryRouter>,
    );

    const selfTile = screen.getByTestId("voice-tile-1");
    const alexTile = screen.getByTestId("voice-tile-2");
    expect(selfTile.getAttribute("data-talking")).toBe("false");
    expect(alexTile.getAttribute("data-talking")).toBe("true");
    expect(screen.getByText("UDP 直连")).toBeTruthy();
  });

  it("triggers voice controls, audio lab, and chat switch actions", () => {
    const onSwitchToChat = vi.fn();
    const onAudioLabToggle = vi.fn();

    render(
      <MemoryRouter>
        <VoiceStageView
          onSwitchToChat={onSwitchToChat}
          onAudioLabToggle={onAudioLabToggle}
          audioLabOpen={false}
        />
      </MemoryRouter>,
    );

    fireEvent.click(screen.getByTestId("voice-stage-mic"));
    expect(toggleMute).toHaveBeenCalledTimes(1);

    fireEvent.click(screen.getByTestId("voice-stage-deafen"));
    expect(toggleDeafen).toHaveBeenCalledTimes(1);

    fireEvent.click(screen.getByTestId("voice-stage-call"));
    expect(disableVoice).toHaveBeenCalledTimes(1);

    fireEvent.click(screen.getByTestId("voice-stage-lab"));
    expect(onAudioLabToggle).toHaveBeenCalledTimes(1);

    fireEvent.click(screen.getByTestId("voice-stage-switch-chat"));
    expect(onSwitchToChat).toHaveBeenCalledTimes(1);
  });

  it("adjusts remote teammate volume directly via inline slider", () => {
    render(
      <MemoryRouter>
        <VoiceStageView
          onSwitchToChat={() => {}}
          onAudioLabToggle={() => {}}
          audioLabOpen={false}
        />
      </MemoryRouter>,
    );

    const slider = screen.getByLabelText("Alex 音量");
    fireEvent.change(slider, { target: { value: "135" } });
    expect(setUserVolume).toHaveBeenCalledWith(
      "alex-cert-hash",
      135,
      expect.arrayContaining(["alex-cert-hash"]),
    );
    expect(invoke).toHaveBeenCalledWith("set_user_volume", { session: 2, volume: 1.35 });
  });

  it("joins the viewed channel before enabling voice when inactive in another channel", async () => {
    useAppStore.setState({
      channels: [
        {
          id: 1,
          parent_id: 0,
          name: "休息大厅",
          description_size: null,
          user_count: 1,
          permissions: null,
          temporary: false,
          position: 1,
          max_users: 0,
        },
        {
          id: 2,
          parent_id: 0,
          name: "五排开黑房",
          description_size: null,
          user_count: 1,
          permissions: null,
          temporary: false,
          position: 2,
          max_users: 0,
        },
      ],
      currentChannel: 1,
      selectedChannel: 2,
      voiceState: "inactive",
    });

    render(
      <MemoryRouter>
        <VoiceStageView
          onSwitchToChat={() => {}}
          onAudioLabToggle={() => {}}
          audioLabOpen={false}
        />
      </MemoryRouter>,
    );

    fireEvent.click(screen.getByTestId("voice-stage-call"));
    await waitFor(() => {
      expect(joinChannel).toHaveBeenCalledWith(2);
      expect(enableVoice).toHaveBeenCalledTimes(1);
    });
  });
});
