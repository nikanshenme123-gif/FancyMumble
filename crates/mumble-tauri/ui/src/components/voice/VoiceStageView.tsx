import { useMemo, useRef } from "react";
import { useNavigate } from "react-router-dom";
import { invoke } from "@tauri-apps/api/core";
import {
  ActivityIcon,
  HeadphonesIcon,
  HeadphonesOffIcon,
  InfoIcon,
  MenuIcon,
  MessageIcon,
  MicIcon,
  MicOffIcon,
  PhoneIcon,
  PhoneOffIcon,
  SettingsIcon,
  VolumeIcon,
  VolumeOffIcon,
} from "../../icons";
import { useAppStore } from "../../store";
import { useUserAvatar } from "../../lazyBlobs";
import { colorFor } from "../../utils/format";
import {
  getUserVolumeCandidateKeys,
  getUserVolumeKey,
  lookupUserVolume,
  resolveActiveServerKey,
} from "../../utils/userVolume";
import { VoicePingBadge } from "../sidebar/channel/VoiceDockEnhancements";
import type { UserEntry } from "../../types";
import styles from "./VoiceStageView.module.css";

interface VoiceStageViewProps {
  readonly onMenuToggle?: () => void;
  readonly onSwitchToChat: () => void;
  readonly onAudioLabToggle: () => void;
  readonly audioLabOpen: boolean;
  readonly onChannelInfoToggle?: () => void;
}

export default function VoiceStageView({
  onMenuToggle,
  onSwitchToChat,
  onAudioLabToggle,
  audioLabOpen,
  onChannelInfoToggle,
}: VoiceStageViewProps) {
  const navigate = useNavigate();

  const channels = useAppStore((s) => s.channels);
  const users = useAppStore((s) => s.users);
  const currentChannel = useAppStore((s) => s.currentChannel);
  const selectedChannel = useAppStore((s) => s.selectedChannel);
  const ownSession = useAppStore((s) => s.ownSession);
  const talkingSessions = useAppStore((s) => s.talkingSessions);
  const voiceState = useAppStore((s) => s.voiceState);
  const udpActive = useAppStore((s) => s.udpActive);
  const userVolumes = useAppStore((s) => s.userVolumes);
  const activeServerId = useAppStore((s) => s.activeServerId);
  const sessions = useAppStore((s) => s.sessions);
  const pendingConnect = useAppStore((s) => s.pendingConnect);

  const toggleMute = useAppStore((s) => s.toggleMute);
  const toggleDeafen = useAppStore((s) => s.toggleDeafen);
  const enableVoice = useAppStore((s) => s.enableVoice);
  const disableVoice = useAppStore((s) => s.disableVoice);
  const joinChannel = useAppStore((s) => s.joinChannel);
  const selectUser = useAppStore((s) => s.selectUser);
  const setUserVolume = useAppStore((s) => s.setUserVolume);

  const viewedChannelId = selectedChannel ?? currentChannel;
  const viewedChannel = useMemo(
    () => channels.find((c) => c.id === viewedChannelId) ?? null,
    [channels, viewedChannelId],
  );
  const activeChannel = useMemo(
    () => channels.find((c) => c.id === currentChannel) ?? null,
    [channels, currentChannel],
  );

  const members = useMemo(() => {
    if (viewedChannelId === null) return [];
    const list = users.filter((u) => u.channel_id === viewedChannelId);
    return [...list].sort((a, b) => {
      if (a.session === ownSession) return -1;
      if (b.session === ownSession) return 1;
      return a.name.localeCompare(b.name);
    });
  }, [users, viewedChannelId, ownSession]);

  const serverKey = useMemo(
    () => resolveActiveServerKey({ activeServerId, sessions, pendingConnect }),
    [activeServerId, sessions, pendingConnect],
  );

  const isVoiceJoined = voiceState !== "inactive";
  const isMicMuted = voiceState !== "active";
  const isDeafened = voiceState === "inactive";

  const isViewingDifferentChannel =
    viewedChannelId !== null && currentChannel !== null && viewedChannelId !== currentChannel;

  const handleJoinVoice = async () => {
    if (isViewingDifferentChannel && viewedChannel) {
      await joinChannel(viewedChannel.id);
    }
    await enableVoice();
  };

  return (
    <main className={styles.stage} aria-label="语音频道舞台">
      <header className={styles.header}>
        <div className={styles.headerLeft}>
          {onMenuToggle && (
            <button
              type="button"
              className={styles.menuBtn}
              onClick={onMenuToggle}
              aria-label="打开频道列表"
            >
              <MenuIcon width={18} height={18} />
            </button>
          )}
          <span className={styles.channelIcon}>
            <VolumeIcon width={18} height={18} />
          </span>
          <h1 className={styles.channelName}>{viewedChannel?.name ?? "语音大厅"}</h1>
          <span className={styles.countBadge}>{members.length} 人</span>
          <span
            className={`${styles.transportPill} ${
              !isVoiceJoined ? "" : udpActive ? styles.transportUdp : styles.transportTcp
            }`}
            title={!isVoiceJoined ? "尚未加入语音" : udpActive ? "UDP 低延迟直连" : "TCP 兼容转发模式"}
          >
            <span className={styles.transportDot} />
            {!isVoiceJoined ? "语音待机" : udpActive ? "连接良好" : "兼容模式"}
          </span>
          <VoicePingBadge onClick={onAudioLabToggle} />
        </div>

        <div className={styles.headerActions}>
          {onChannelInfoToggle && (
            <button
              type="button"
              className={styles.headerIconBtn}
              onClick={onChannelInfoToggle}
              title="频道详情"
              aria-label="频道详情"
            >
              <InfoIcon width={16} height={16} />
            </button>
          )}
          <button
            type="button"
            data-testid="voice-stage-header-lab"
            className={`${styles.headerPillBtn} ${audioLabOpen ? styles.headerPillActive : ""}`}
            onClick={onAudioLabToggle}
          >
            <ActivityIcon width={14} height={14} />
            <span>语音诊断</span>
          </button>
          <button
            type="button"
            data-testid="voice-stage-switch-chat"
            className={styles.headerPillBtn}
            onClick={onSwitchToChat}
          >
            <MessageIcon width={14} height={14} />
            <span>文字聊天</span>
          </button>
        </div>
      </header>

      {isViewingDifferentChannel && viewedChannel && (
        <div className={styles.switchBanner}>
          <span>
            正在浏览「{viewedChannel.name}」 · 你当前在「{activeChannel?.name ?? "当前频道"}」语音中
          </span>
          <button
            type="button"
            className={styles.joinChannelBtn}
            onClick={() => void joinChannel(viewedChannel.id)}
          >
            加入此语音频道
          </button>
        </div>
      )}

      <div className={styles.gridScroll}>
        {members.length === 0 ? (
          <div className={styles.emptyStage}>
            <VolumeIcon width={24} height={24} />
            <p className={styles.emptyTitle}>暂无成员</p>
          </div>
        ) : (
          <div className={styles.memberGrid} aria-label="频道成员">
            {members.map((user) => {
              const isSelf = user.session === ownSession;
              const isTalking = talkingSessions.has(user.session);
              const vol = lookupUserVolume(userVolumes, user, serverKey);
              const volKey = getUserVolumeKey(user, serverKey);
              const aliases = getUserVolumeCandidateKeys(user, serverKey);
              return (
                <ParticipantTile
                  key={user.session}
                  user={user}
                  variant={isTalking ? "speaker" : "listener"}
                  isSelf={isSelf}
                  isTalking={isTalking}
                  volumePct={vol}
                  onSelectProfile={() => selectUser(user.session)}
                  onVolumeChange={
                    !isSelf
                      ? (nextVol) => {
                          if (volKey) {
                            setUserVolume(volKey, nextVol, aliases);
                          }
                          invoke("set_user_volume", { session: user.session, volume: nextVol / 100 }).catch(
                            (err: unknown) => console.error("set_user_volume failed:", err),
                          );
                        }
                      : undefined
                  }
                />
              );
            })}
          </div>
        )}
      </div>

      <div className={styles.bottomDockWrap}>
        <div className={styles.bottomDock} role="toolbar" aria-label="语音通话控制">
          <button
            type="button"
            data-testid="voice-stage-mic"
            className={`${styles.dockRoundBtn} ${isMicMuted ? styles.dockRoundMuted : ""}`}
            onClick={() => {
              if (!isVoiceJoined) {
                void handleJoinVoice();
              } else {
                void toggleMute();
              }
            }}
            title={isMicMuted ? "开启麦克风" : "静音麦克风"}
            aria-label={isMicMuted ? "开启麦克风" : "静音麦克风"}
          >
            {isMicMuted ? <MicOffIcon width={19} height={19} /> : <MicIcon width={19} height={19} />}
          </button>

          <button
            type="button"
            data-testid="voice-stage-deafen"
            className={`${styles.dockRoundBtn} ${isDeafened ? styles.dockRoundMuted : ""}`}
            onClick={() => void toggleDeafen()}
            title={isDeafened ? "取消拒听" : "耳机静音"}
            aria-label={isDeafened ? "取消拒听" : "耳机静音"}
          >
            {isDeafened ? (
              <HeadphonesOffIcon width={19} height={19} />
            ) : (
              <HeadphonesIcon width={19} height={19} />
            )}
          </button>

          <button
            type="button"
            data-testid="voice-stage-lab"
            className={`${styles.dockRoundBtn} ${audioLabOpen ? styles.dockRoundActive : ""}`}
            onClick={onAudioLabToggle}
            title="语音诊断实验室"
            aria-label="语音诊断实验室"
          >
            <ActivityIcon width={18} height={18} />
          </button>

          <button
            type="button"
            data-testid="voice-stage-settings"
            className={styles.dockRoundBtn}
            onClick={() => navigate("/settings")}
            title="语音设置"
            aria-label="语音设置"
          >
            <SettingsIcon width={18} height={18} />
          </button>

          <span className={styles.dockDivider} />

          {isVoiceJoined ? (
            <button
              type="button"
              data-testid="voice-stage-call"
              className={`${styles.callActionBtn} ${styles.callLeave}`}
              onClick={() => void disableVoice()}
            >
              <PhoneOffIcon width={16} height={16} />
              <span>退出语音</span>
            </button>
          ) : (
            <button
              type="button"
              data-testid="voice-stage-call"
              className={`${styles.callActionBtn} ${styles.callJoin}`}
              onClick={() => void handleJoinVoice()}
            >
              <PhoneIcon width={16} height={16} />
              <span>加入语音</span>
            </button>
          )}
        </div>
      </div>
    </main>
  );
}

interface ParticipantTileProps {
  readonly user: UserEntry;
  readonly variant: "speaker" | "listener";
  readonly isSelf: boolean;
  readonly isTalking: boolean;
  readonly volumePct: number;
  readonly onSelectProfile: () => void;
  readonly onVolumeChange?: (volume: number) => void;
}

function ParticipantTile({
  user,
  isSelf,
  isTalking,
  volumePct,
  onSelectProfile,
  onVolumeChange,
}: ParticipantTileProps) {
  const avatarUrl = useUserAvatar(user.session, user.texture_size);
  const lastVolumeRef = useRef<number>(volumePct > 0 ? volumePct : 100);
  if (volumePct > 0) {
    lastVolumeRef.current = volumePct;
  }
  const muted = user.self_mute || user.mute || user.suppress;
  const deafened = user.self_deaf || user.deaf;

  const statusLabel = isTalking
    ? "正在说话"
    : deafened
      ? "已拒听"
      : muted
        ? "已静音"
        : "已连接";

  const handleToggleUserMute = () => {
    if (!onVolumeChange) return;
    if (volumePct > 0) {
      lastVolumeRef.current = volumePct;
      onVolumeChange(0);
    } else {
      onVolumeChange(lastVolumeRef.current > 0 ? lastVolumeRef.current : 100);
    }
  };

  return (
    <article
      className={`${styles.memberCard} ${isTalking ? styles.memberCardTalking : ""} ${
        muted || deafened ? styles.tileMuted : ""
      }`}
      data-testid={`voice-tile-${user.session}`}
      data-talking={isTalking ? "true" : "false"}
    >
      <button
        type="button"
        className={styles.memberCardMain}
        onClick={onSelectProfile}
        aria-label={`查看 ${user.name} 资料`}
      >
        <div className={`${styles.cardAvatarWrap} ${isTalking ? styles.cardAvatarTalking : ""}`}>
          {avatarUrl ? (
            <img src={avatarUrl} alt={user.name} className={styles.avatarImg} />
          ) : (
            <div className={styles.cardAvatarFallback} style={{ background: colorFor(user.name) }}>
              {user.name.charAt(0).toUpperCase()}
            </div>
          )}
          <span
            className={`${styles.statusLight} ${
              isTalking
                ? styles.statusLightOn
                : muted || deafened
                  ? styles.statusLightMuted
                  : styles.statusLightIdle
            }`}
            aria-hidden="true"
          />
        </div>

        <div className={styles.cardMeta}>
          <div className={styles.cardNameRow}>
            <span className={styles.nameText}>{user.name}</span>
            {isSelf && <span className={styles.selfChip}>我</span>}
          </div>
          <div className={styles.cardStatusRow}>
            <span>{statusLabel}</span>
            {isTalking && (
              <span className={styles.eqBars} aria-label="说话中">
                <span />
                <span />
                <span />
                <span />
              </span>
            )}
          </div>
        </div>
      </button>

      {(muted || deafened) && (
        <span className={styles.cardStateBadge}>
          {muted && (
            <span className={styles.stateIconDanger} title="已静音">
              <MicOffIcon width={12} height={12} />
            </span>
          )}
          {deafened && (
            <span className={styles.stateIconDanger} title="已拒听">
              <HeadphonesOffIcon width={12} height={12} />
            </span>
          )}
        </span>
      )}

      {onVolumeChange && (
        <div className={styles.volumePopover}>
          <button
            type="button"
            className={styles.volumeMuteBtn}
            onClick={handleToggleUserMute}
            title={volumePct === 0 ? "恢复音量" : "静音此人"}
            aria-label={volumePct === 0 ? `恢复 ${user.name} 音量` : `静音 ${user.name}`}
          >
            {volumePct === 0 ? <VolumeOffIcon width={12} height={12} /> : <VolumeIcon width={12} height={12} />}
          </button>
          <input
            type="range"
            min={0}
            max={200}
            step={5}
            value={volumePct}
            onChange={(e) => onVolumeChange(Number(e.target.value))}
            className={styles.volumeSlider}
            aria-label={`${user.name} 音量`}
          />
          <span className={styles.volumePct}>{volumePct}%</span>
        </div>
      )}
    </article>
  );
}
