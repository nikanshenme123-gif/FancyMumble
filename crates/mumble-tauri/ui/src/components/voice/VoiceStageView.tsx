import { useEffect, useMemo, useRef, useState } from "react";
import { useNavigate } from "react-router-dom";
import { invoke } from "@tauri-apps/api/core";
import {
  ActivityIcon,
  GripVerticalIcon,
  HeadphonesIcon,
  HeadphonesOffIcon,
  InfoIcon,
  LockIcon,
  MenuIcon,
  MessageIcon,
  MicIcon,
  MicOffIcon,
  OverlayIcon,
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
import {
  VoicePingBadge,
  useVoiceOverlayToggle,
} from "../sidebar/channel/VoiceDockEnhancements";
import { isMobile } from "../../utils/platform";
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
  const {
    enabled: overlayEnabled,
    toggle: toggleOverlay,
    locked: overlayLocked,
    toggleLocked: toggleOverlayLocked,
    onlySpeaking: overlayOnlySpeaking,
    toggleOnlySpeaking: toggleOverlayOnlySpeaking,
    opacity: overlayOpacity,
    setOpacity: setOverlayOpacity,
    resetPosition: resetOverlayPosition,
  } = useVoiceOverlayToggle();

  const [overlayMenuOpen, setOverlayMenuOpen] = useState(false);
  const overlayControlRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!overlayEnabled) setOverlayMenuOpen(false);
  }, [overlayEnabled]);

  useEffect(() => {
    if (!overlayMenuOpen) return;
    const onPointerDown = (e: MouseEvent) => {
      if (
        overlayControlRef.current &&
        !overlayControlRef.current.contains(e.target as Node)
      ) {
        setOverlayMenuOpen(false);
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") setOverlayMenuOpen(false);
    };
    document.addEventListener("mousedown", onPointerDown);
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("mousedown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown);
    };
  }, [overlayMenuOpen]);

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
          >
            <span className={styles.transportDot} />
            {!isVoiceJoined ? "语音待机" : udpActive ? "UDP 直连" : "TCP 隧道"}
          </span>
          <VoicePingBadge onClick={onAudioLabToggle} />
        </div>

        <div className={styles.headerActions}>
          {!isMobile && (
            <div ref={overlayControlRef} className={styles.overlayControlWrap}>
              <button
                type="button"
                className={`${styles.headerPillBtn} ${overlayEnabled ? styles.headerPillActive : ""}`}
                onClick={toggleOverlay}
                title="开启/关闭游戏内语音悬浮窗"
              >
                <OverlayIcon width={14} height={14} />
                <span>{overlayEnabled ? "悬浮窗已开" : "开黑悬浮窗"}</span>
              </button>

              {overlayEnabled && (
                <>
                  <button
                    type="button"
                    data-testid="voice-stage-overlay-lock"
                    className={`${styles.headerPillBtn} ${!overlayLocked ? styles.headerPillWarn : ""}`}
                    onClick={toggleOverlayLocked}
                    title={overlayLocked ? "解锁悬浮窗并拖动位置" : "锁定悬浮窗并恢复鼠标穿透"}
                  >
                    {overlayLocked ? <GripVerticalIcon width={13} height={13} /> : <LockIcon width={13} height={13} />}
                    <span>{overlayLocked ? "拖动位置" : "锁定穿透"}</span>
                  </button>
                  <button
                    type="button"
                    data-testid="voice-stage-overlay-more"
                    className={`${styles.headerIconBtn} ${overlayMenuOpen ? styles.headerPillActive : ""}`}
                    onClick={() => setOverlayMenuOpen((v) => !v)}
                    title="悬浮窗外观调节"
                    aria-label="悬浮窗外观调节"
                    aria-expanded={overlayMenuOpen}
                  >
                    <SettingsIcon width={14} height={14} />
                  </button>
                </>
              )}

              {overlayEnabled && overlayMenuOpen && (
                <div className={styles.overlayPopover} role="dialog" aria-label="悬浮窗快捷调节">
                  <div className={styles.overlayPopRow}>
                    <span className={styles.overlayPopLabel}>仅显示说话者</span>
                    <button
                      type="button"
                      role="switch"
                      aria-checked={overlayOnlySpeaking}
                      className={`${styles.miniSwitch} ${overlayOnlySpeaking ? styles.miniSwitchOn : ""}`}
                      onClick={toggleOverlayOnlySpeaking}
                    >
                      <span className={styles.miniSwitchThumb} />
                    </button>
                  </div>
                  <div className={styles.overlayPopCol}>
                    <div className={styles.overlayPopRow}>
                      <span className={styles.overlayPopLabel}>背景透明度</span>
                      <span className={styles.overlayPopVal}>{Math.round(overlayOpacity * 100)}%</span>
                    </div>
                    <input
                      type="range"
                      min={24}
                      max={92}
                      step={2}
                      value={Math.round(overlayOpacity * 100)}
                      onChange={(e) => setOverlayOpacity(Number(e.target.value) / 100)}
                      className={styles.volumeSlider}
                      aria-label="悬浮窗透明度"
                    />
                  </div>
                  <button
                    type="button"
                    className={styles.overlayResetBtn}
                    onClick={() => {
                      resetOverlayPosition();
                      setOverlayMenuOpen(false);
                    }}
                  >
                    重置到默认边缘位置
                  </button>
                </div>
              )}
            </div>
          )}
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
            <VolumeIcon width={32} height={32} />
            <p className={styles.emptyTitle}>当前语音频道暂无在线成员</p>
            <p className={styles.emptySub}>
              点击下方「加入语音」或从左侧切换到朋友所在的语音频道即可直接开黑。
            </p>
          </div>
        ) : (
          <div className={styles.spatialStage}>
            {(() => {
              const speakers = members.filter((m) => talkingSessions.has(m.session));
              const listeners = members.filter((m) => !talkingSessions.has(m.session));

              const renderMember = (user: UserEntry, variant: "speaker" | "listener") => {
                const isSelf = user.session === ownSession;
                const isTalking = talkingSessions.has(user.session);
                const vol = lookupUserVolume(userVolumes, user, serverKey);
                const volKey = getUserVolumeKey(user, serverKey);
                const aliases = getUserVolumeCandidateKeys(user, serverKey);
                return (
                  <ParticipantTile
                    key={user.session}
                    user={user}
                    variant={variant}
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
              };

              return (
                <>
                  <section className={styles.spotlightSection} aria-label="正在说话">
                    <span className={styles.spotlightLabel}>
                      {speakers.length > 0 ? `正在说话 · ${speakers.length}` : "当前安静"}
                    </span>
                    <div className={styles.spotlightRow}>
                      {speakers.length > 0 ? (
                        speakers.map((u) => renderMember(u, "speaker"))
                      ) : (
                        <div className={styles.quietPill}>暂无成员发言</div>
                      )}
                    </div>
                  </section>

                  {listeners.length > 0 && (
                    <>
                      <div className={styles.sectionDivider} aria-hidden="true">
                        <span className={styles.sectionDividerLine} />
                        <span className={styles.sectionDividerText}>
                          频道内其他成员 · {listeners.length}
                        </span>
                        <span className={styles.sectionDividerLine} />
                      </div>

                      <section className={styles.listenerCloud} aria-label="频道内其他成员">
                        {listeners.map((u) => renderMember(u, "listener"))}
                      </section>
                    </>
                  )}
                </>
              );
            })()}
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
  variant,
  isSelf,
  isTalking,
  volumePct,
  onSelectProfile,
  onVolumeChange,
}: ParticipantTileProps) {
  const avatarUrl = useUserAvatar(user.session, user.texture_size);
  const muted = user.self_mute || user.mute || user.suppress;
  const deafened = user.self_deaf || user.deaf;

  if (variant === "speaker") {
    return (
      <article
        className={styles.speakerCard}
        data-testid={`voice-tile-${user.session}`}
        data-talking="true"
      >
        <button
          type="button"
          className={styles.avatarBtn}
          onClick={onSelectProfile}
          aria-label={`查看 ${user.name} 资料`}
        >
          <div className={styles.speakerAvatarRing}>
            {avatarUrl ? (
              <img src={avatarUrl} alt={user.name} className={styles.avatarImg} />
            ) : (
              <div className={styles.speakerAvatarFallback} style={{ background: colorFor(user.name) }}>
                {user.name.charAt(0).toUpperCase()}
              </div>
            )}
          </div>
        </button>

        <button
          type="button"
          className={styles.speakerNameRow}
          onClick={onSelectProfile}
        >
          <span className={styles.nameText}>{user.name}</span>
          {isSelf && <span className={styles.selfChip}>我</span>}
          <span className={styles.eqBars} aria-label="说话中">
            <span />
            <span />
            <span />
            <span />
          </span>
        </button>

        {onVolumeChange && (
          <div className={styles.volumePopover}>
            {volumePct === 0 ? <VolumeOffIcon width={12} height={12} /> : <VolumeIcon width={12} height={12} />}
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

  return (
    <article
      className={`${styles.listenerPill} ${muted || deafened ? styles.tileMuted : ""}`}
      data-testid={`voice-tile-${user.session}`}
      data-talking={isTalking ? "true" : "false"}
    >
      <button
        type="button"
        className={styles.avatarBtn}
        onClick={onSelectProfile}
        aria-label={`查看 ${user.name} 资料`}
      >
        <div className={styles.pillAvatar}>
          {avatarUrl ? (
            <img src={avatarUrl} alt={user.name} className={styles.avatarImg} />
          ) : (
            <div className={styles.pillAvatarFallback} style={{ background: colorFor(user.name) }}>
              {user.name.charAt(0).toUpperCase()}
            </div>
          )}
        </div>
      </button>

      <button
        type="button"
        className={styles.pillNameBtn}
        onClick={onSelectProfile}
      >
        <span className={styles.nameText}>{user.name}</span>
        {isSelf && <span className={styles.selfChip}>我</span>}
      </button>

      {(muted || deafened) && (
        <span className={styles.statusIcons}>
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
          {volumePct === 0 ? <VolumeOffIcon width={12} height={12} /> : <VolumeIcon width={12} height={12} />}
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
