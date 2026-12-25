import { useMemo, useRef, type CSSProperties } from "react";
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
    <section className={styles.stage} aria-label="语音频道舞台">
      <header className={styles.header}>
        <div className={styles.headerLeft}>
          {onMenuToggle && (
            <button
              type="button"
              className={styles.menuBtn}
              onClick={onMenuToggle}
              aria-label="打开频道列表"
            >
              <MenuIcon width={18} height={18} aria-hidden="true" />
            </button>
          )}
          <span className={styles.channelIcon} aria-hidden="true">
            <VolumeIcon width={16} height={16} />
          </span>
          <h1 className={styles.channelName}>{viewedChannel?.name ?? "语音大厅"}</h1>
          <span className={styles.headerMetaSep} aria-hidden="true">·</span>
          <span className={styles.countText}>{members.length} 人</span>
          <span
            className={`${styles.transportStatus} ${
              !isVoiceJoined ? "" : udpActive ? styles.transportUdp : styles.transportTcp
            }`}
            title={!isVoiceJoined ? "尚未加入语音" : udpActive ? "UDP 低延迟直连" : "TCP 兼容转发模式"}
          >
            <span className={styles.transportDot} aria-hidden="true" />
            <span>{!isVoiceJoined ? "语音待机" : udpActive ? "连接良好" : "兼容模式"}</span>
          </span>
          <span className={styles.headerPingWrap}>
            <VoicePingBadge onClick={onAudioLabToggle} />
          </span>
        </div>

        <div className={styles.headerActions} role="toolbar" aria-label="语音通话控制">
          <div className={styles.callControlCluster}>
            <button
              type="button"
              data-testid="voice-stage-mic"
              className={`${styles.toolIconBtn} ${isMicMuted ? styles.toolIconDanger : ""}`}
              onClick={() => {
                if (!isVoiceJoined) {
                  void handleJoinVoice();
                } else {
                  void toggleMute();
                }
              }}
              title={isMicMuted ? "开麦" : "闭麦"}
              aria-label={isMicMuted ? "开麦" : "闭麦"}
              aria-pressed={isMicMuted}
            >
              {isMicMuted ? <MicOffIcon width={16} height={16} aria-hidden="true" /> : <MicIcon width={16} height={16} aria-hidden="true" />}
            </button>

            <button
              type="button"
              data-testid="voice-stage-deafen"
              className={`${styles.toolIconBtn} ${isDeafened ? styles.toolIconDanger : ""}`}
              onClick={() => void toggleDeafen()}
              title={isDeafened ? "开听" : "闭听"}
              aria-label={isDeafened ? "开听" : "闭听"}
              aria-pressed={isDeafened}
            >
              {isDeafened ? (
                <HeadphonesOffIcon width={16} height={16} aria-hidden="true" />
              ) : (
                <HeadphonesIcon width={16} height={16} aria-hidden="true" />
              )}
            </button>

            {isVoiceJoined ? (
              <button
                type="button"
                data-testid="voice-stage-call"
                className={`${styles.callActionBtn} ${styles.callLeave}`}
                onClick={() => void disableVoice()}
                aria-label="退出语音"
              >
                <PhoneOffIcon width={14} height={14} aria-hidden="true" />
                <span className={styles.callActionText}>退出语音</span>
              </button>
            ) : (
              <button
                type="button"
                data-testid="voice-stage-call"
                className={`${styles.callActionBtn} ${styles.callJoin}`}
                onClick={() => void handleJoinVoice()}
                aria-label="加入语音"
              >
                <PhoneIcon width={14} height={14} aria-hidden="true" />
                <span className={styles.callActionText}>加入语音</span>
              </button>
            )}
          </div>

          <span className={styles.toolDivider} aria-hidden="true" />

          <button
            type="button"
            data-testid="voice-stage-lab"
            className={`${styles.toolIconBtn} ${audioLabOpen ? styles.toolIconActive : ""}`}
            onClick={onAudioLabToggle}
            title="语音诊断"
            aria-label="语音诊断"
            aria-pressed={audioLabOpen}
          >
            <ActivityIcon width={15} height={15} aria-hidden="true" />
          </button>

          {onChannelInfoToggle && (
            <button
              type="button"
              className={styles.toolIconBtn}
              onClick={onChannelInfoToggle}
              title="频道详情"
              aria-label="频道详情"
            >
              <InfoIcon width={15} height={15} aria-hidden="true" />
            </button>
          )}

          <button
            type="button"
            data-testid="voice-stage-switch-chat"
            className={styles.ghostTextBtn}
            onClick={onSwitchToChat}
            title="收起语音区，全屏看聊天"
            aria-label="全屏聊天"
          >
            <MessageIcon width={14} height={14} aria-hidden="true" />
            <span className={styles.ghostBtnText}>全屏聊天</span>
          </button>
        </div>
      </header>

      {isViewingDifferentChannel && viewedChannel && (
        <div className={styles.switchBanner}>
          <span>
            正在看「{viewedChannel.name}」 · 你当前在「{activeChannel?.name ?? "当前频道"}」语音中
          </span>
          <button
            type="button"
            className={styles.joinChannelBtn}
            onClick={() => void joinChannel(viewedChannel.id)}
          >
            切到此频道
          </button>
        </div>
      )}

      <div className={styles.gridScroll}>
        {members.length === 0 ? (
          <div className={styles.emptyStage}>
            <VolumeIcon width={24} height={24} />
            <p className={styles.emptyTitle}>当前频道还没有人</p>
            {(!isVoiceJoined || isViewingDifferentChannel) && (
              <button
                type="button"
                className={styles.joinChannelBtn}
                onClick={() => void handleJoinVoice()}
              >
                加入语音
              </button>
            )}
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
    </section>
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
      ? "已闭听"
      : muted
        ? "已闭麦"
        : "";

  const handleToggleUserMute = () => {
    if (!onVolumeChange) return;
    if (volumePct > 0) {
      lastVolumeRef.current = volumePct;
      onVolumeChange(0);
    } else {
      onVolumeChange(lastVolumeRef.current > 0 ? lastVolumeRef.current : 100);
    }
  };

  const avatarTint = colorFor(user.name);
  const selfFooterLabel = deafened
    ? "已闭听"
    : muted
      ? "已闭麦"
      : isTalking
        ? "语音发送中"
        : "麦克风就绪";

  return (
    <article
      className={`${styles.memberCard} ${isTalking ? styles.memberCardTalking : ""} ${
        muted || deafened ? styles.tileMuted : ""
      }`}
      style={{ "--tile-tint": avatarTint } as CSSProperties}
      data-testid={`voice-tile-${user.session}`}
      data-talking={isTalking ? "true" : "false"}
    >
      <button
        type="button"
        className={styles.memberCardMain}
        onClick={onSelectProfile}
        title={`查看 ${user.name} 资料`}
      >
        <div className={`${styles.cardAvatarWrap} ${isTalking ? styles.cardAvatarTalking : ""}`}>
          {avatarUrl ? (
            <img src={avatarUrl} alt="" className={styles.avatarImg} />
          ) : (
            <div
              className={styles.cardAvatarFallback}
              style={{ backgroundColor: avatarTint }}
              aria-hidden="true"
            >
              {user.name.charAt(0).toUpperCase()}
            </div>
          )}
          {(muted || deafened) && (
            <span className={styles.avatarStateBadge} aria-hidden="true">
              {deafened ? (
                <HeadphonesOffIcon width={11} height={11} />
              ) : (
                <MicOffIcon width={11} height={11} />
              )}
            </span>
          )}
        </div>

        <div className={styles.cardMeta}>
          <div className={styles.cardNameRow}>
            <span className={styles.nameText}>{user.name}</span>
            {isSelf && <span className={styles.selfTag}>我</span>}
          </div>
          <div className={`${styles.cardStatusLine} ${isTalking ? styles.cardStatusTalking : ""}`}>
            {statusLabel ? <span>{statusLabel}</span> : null}
            {isTalking && (
              <span className={styles.eqBars} aria-hidden="true">
                <span />
                <span />
                <span />
                <span />
              </span>
            )}
          </div>
        </div>
      </button>

      {onVolumeChange ? (
        <div className={`${styles.volumeBar} ${volumePct === 0 ? styles.volumeBarMuted : ""}`}>
          <button
            type="button"
            className={`${styles.volumeMuteBtn} ${volumePct === 0 ? styles.volumeMuteBtnActive : ""}`}
            onClick={handleToggleUserMute}
            title={volumePct === 0 ? "恢复声音" : "屏蔽此人声音"}
            aria-label={volumePct === 0 ? `恢复 ${user.name} 音量` : `静音 ${user.name}`}
            aria-pressed={volumePct === 0}
          >
            {volumePct === 0 ? <VolumeOffIcon width={14} height={14} aria-hidden="true" /> : <VolumeIcon width={14} height={14} aria-hidden="true" />}
          </button>
          <input
            type="range"
            min={0}
            max={200}
            step={5}
            value={volumePct}
            onChange={(e) => onVolumeChange(Number(e.target.value))}
            className={`${styles.volumeSlider} ${volumePct === 0 ? styles.volumeSliderMuted : ""}`}
            style={{ "--vol-fill": `${Math.min(100, Math.max(0, volumePct / 2))}%` } as CSSProperties}
            aria-label={`${user.name} 音量`}
          />
          <span className={styles.volumePct}>{volumePct}%</span>
        </div>
      ) : (
        <div
          className={`${styles.selfCardFooter} ${
            deafened || muted ? styles.selfCardFooterMuted : isTalking ? styles.selfCardFooterLive : ""
          }`}
        >
          <span className={styles.selfStatusDot} aria-hidden="true" />
          <span>{selfFooterLabel}</span>
        </div>
      )}
    </article>
  );
}
