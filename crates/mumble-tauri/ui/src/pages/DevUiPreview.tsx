import { useEffect, useState } from "react";
import { useLocation, useNavigate } from "react-router-dom";
import TitleBar from "../components/layout/TitleBar";
import ChatPage from "./ChatPage";
import { useAppStore } from "../store";
import { applyTheme, type ThemeId } from "../themes";
import i18n from "../i18n";

const PREVIEW_CHANNELS = [
  {
    id: 0,
    parent_id: null,
    name: "大电语音服务器",
    description_size: null,
    user_count: 4,
    permissions: null,
    temporary: false,
    position: 0,
    max_users: 0,
  },
  {
    id: 1,
    parent_id: 0,
    name: "开黑语音大厅",
    description_size: null,
    user_count: 4,
    permissions: null,
    temporary: false,
    position: 1,
    max_users: 0,
  },
  {
    id: 2,
    parent_id: 0,
    name: "排位五黑房",
    description_size: null,
    user_count: 0,
    permissions: null,
    temporary: false,
    position: 2,
    max_users: 5,
  },
  {
    id: 3,
    parent_id: 0,
    name: "挂机摸鱼区",
    description_size: null,
    user_count: 0,
    permissions: null,
    temporary: false,
    position: 3,
    max_users: 0,
  },
];

const PREVIEW_USERS = [
  {
    session: 1,
    name: "大电队长",
    channel_id: 1,
    hash: "self-hash",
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
    name: "阿杰",
    channel_id: 1,
    hash: "ajie-hash",
    texture_size: null,
    mute: false,
    deaf: false,
    suppress: false,
    self_mute: false,
    self_deaf: false,
    priority_speaker: false,
  },
  {
    session: 3,
    name: "小雨",
    channel_id: 1,
    hash: "xiaoyu-hash",
    texture_size: null,
    mute: false,
    deaf: false,
    suppress: false,
    self_mute: true,
    self_deaf: false,
    priority_speaker: false,
  },
  {
    session: 4,
    name: "老陈",
    channel_id: 1,
    hash: "laochen-hash",
    texture_size: null,
    mute: false,
    deaf: false,
    suppress: false,
    self_mute: false,
    self_deaf: false,
    priority_speaker: false,
  },
];

const NOW = Date.now();

const PREVIEW_MESSAGES = [
  {
    sender_session: 2,
    sender_name: "阿杰",
    sender_hash: "ajie-hash",
    body: "今晚八点准时发车，语音和聊天中间现在可以上下拖着调大小了，爽多了！",
    channel_id: 1,
    is_own: false,
    message_id: "preview-m1",
    timestamp: NOW - 180_000,
  },
  {
    sender_session: 1,
    sender_name: "大电队长",
    sender_hash: "self-hash",
    body: "收到！已统一大电蓝黑配色，详情见 <a href=\"https://github.com/nikanshenme123-gif/FancyMumble\">项目仓库</a>",
    channel_id: 1,
    is_own: true,
    message_id: "preview-m2",
    timestamp: NOW - 90_000,
  },
  {
    sender_session: 3,
    sender_name: "小雨",
    sender_hash: "xiaoyu-hash",
    body: "我先闭麦倒杯水，等会直接开打。",
    channel_id: 1,
    is_own: false,
    message_id: "preview-m3",
    timestamp: NOW - 25_000,
  },
];

export default function DevUiPreview() {
  const navigate = useNavigate();
  const location = useLocation();
  const [ready, setReady] = useState(false);
  const [theme, setTheme] = useState<ThemeId>("dark");
  const [showUpdateBadge, setShowUpdateBadge] = useState(true);

  useEffect(() => {
    if (location.pathname !== "/chat") {
      navigate("/chat?preview=ui", { replace: true });
    }
    void i18n.changeLanguage("zh");
    applyTheme("dark");

    useAppStore.setState({
      status: "connected",
      bootstrapStage: null,
      error: null,
      activeServerId: "preview-srv",
      sessions: [
        {
          id: "preview-srv",
          host: "voice.dadian.local",
          port: 64738,
          username: "大电队长",
          label: "大电开黑服",
          status: "connected",
          certLabel: "default",
        },
      ],
      channels: PREVIEW_CHANNELS,
      users: PREVIEW_USERS,
      currentChannel: 1,
      selectedChannel: 1,
      ownSession: 1,
      talkingSessions: new Set([2]),
      voiceState: "active",
      udpActive: true,
      userVolumes: {
        "laochen-hash": 0,
        "xiaoyu-hash": 85,
        "ajie-hash": 115,
      },
      messages: PREVIEW_MESSAGES,
      toggleMute: async () => {
        const s = useAppStore.getState();
        const next = s.voiceState === "active" ? "muted" : "active";
        useAppStore.setState({
          voiceState: next,
          users: s.users.map((u) =>
            u.session === s.ownSession ? { ...u, self_mute: next !== "active", self_deaf: false } : u,
          ),
        });
      },
      toggleDeafen: async () => {
        const s = useAppStore.getState();
        const next = s.voiceState === "inactive" ? "active" : "inactive";
        useAppStore.setState({
          voiceState: next,
          users: s.users.map((u) =>
            u.session === s.ownSession
              ? { ...u, self_mute: next === "inactive", self_deaf: next === "inactive" }
              : u,
          ),
        });
      },
      enableVoice: async () => {
        const s = useAppStore.getState();
        useAppStore.setState({
          voiceState: "active",
          users: s.users.map((u) =>
            u.session === s.ownSession ? { ...u, self_mute: false, self_deaf: false } : u,
          ),
        });
      },
      disableVoice: async () => {
        const s = useAppStore.getState();
        useAppStore.setState({
          voiceState: "inactive",
          users: s.users.map((u) =>
            u.session === s.ownSession ? { ...u, self_mute: true, self_deaf: true } : u,
          ),
        });
      },
      selectChannel: async (id: number) => {
        useAppStore.setState({ selectedChannel: id, selectedDmUser: null });
      },
      joinChannel: async (id: number) => {
        const s = useAppStore.getState();
        useAppStore.setState({
          currentChannel: id,
          selectedChannel: id,
          users: s.users.map((u) => (u.session === s.ownSession ? { ...u, channel_id: id } : u)),
        });
      },
      setUserVolume: (key: string, vol: number) => {
        useAppStore.setState((s) => ({
          userVolumes: { ...s.userVolumes, [key]: vol },
        }));
      },
      sendMessage: async (channelId: number, body: string) => {
        const s = useAppStore.getState();
        useAppStore.setState({
          messages: [
            ...s.messages,
            {
              sender_session: 1,
              sender_name: "大电队长",
              sender_hash: "self-hash",
              body,
              channel_id: channelId,
              is_own: true,
              message_id: `preview-${Date.now()}`,
              timestamp: Date.now(),
            },
          ],
        });
      },
    });

    setReady(true);
  }, []);

  useEffect(() => {
    if (!ready) return;
    window.dispatchEvent(
      new CustomEvent("dev-preview-update-badge", {
        detail: showUpdateBadge ? "0.6.5" : null,
      }),
    );
  }, [ready, showUpdateBadge]);

  const handleToggleTheme = () => {
    const next: ThemeId = theme === "dark" ? "light" : "dark";
    setTheme(next);
    applyTheme(next);
  };

  const handleToggleBadge = () => {
    setShowUpdateBadge((prev) => !prev);
  };

  if (!ready) return null;

  return (
    <div className="app">
      <TitleBar />
      <ChatPage />
      <div
        style={{
          position: "fixed",
          right: 20,
          bottom: 76,
          zIndex: 99999,
          display: "flex",
          gap: 8,
          padding: "6px 10px",
          borderRadius: 999,
          background: "var(--color-bg-elevated)",
          border: "1px solid var(--color-accent-border)",
          boxShadow: "var(--shadow-lg)",
          fontSize: 12,
        }}
      >
        <button
          type="button"
          onClick={handleToggleTheme}
          style={{
            padding: "4px 10px",
            borderRadius: 999,
            border: "none",
            background: "var(--color-accent)",
            color: "#fff",
            fontWeight: 600,
            cursor: "pointer",
          }}
        >
          {theme === "dark" ? "切到浅色看看" : "切回大电蓝黑"}
        </button>
        <button
          type="button"
          onClick={handleToggleBadge}
          style={{
            padding: "4px 10px",
            borderRadius: 999,
            border: "1px solid var(--color-glass-border)",
            background: "var(--color-surface)",
            color: "var(--color-text-primary)",
            cursor: "pointer",
          }}
        >
          {showUpdateBadge ? "隐藏新版本标" : "显示新版本标"}
        </button>
      </div>
    </div>
  );
}
