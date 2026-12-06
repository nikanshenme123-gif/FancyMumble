//! Client orchestrator - the async event loop that ties everything together.
//!
//! Spawns independent tasks for TCP reading, UDP reading, and a periodic
//! ping timer, all feeding into the priority work queue. The main loop
//! drains the queue and dispatches each item.

use std::sync::Arc;
use std::time::Duration;

use tokio::net::UdpSocket;
use tokio::sync::{mpsc, watch};
use tracing::{debug, error, info, trace, warn};

use crate::command::{BoxedCommand, CommandAction};
use crate::error::{Error, Result};
use crate::event::EventHandler;
use crate::fancy_codec::{self, FancyCodec};
use crate::message::{ControlMessage, ServerMessage, UdpMessage};
use crate::transport::ocb2::Ocb2CryptState;
use crate::proto::mumble_tcp;
use crate::state::ServerState;
use crate::transport::tcp::{TcpConfig, TcpTransport};
use crate::transport::udp::{CryptState, UdpConfig, UdpTransport};
use crate::work_queue::{self, WorkItem, WorkQueueSender};

/// The Mumble protocol version advertised to the server.
///
/// The server uses this to decide which features to enable (e.g. channel
/// listen requires >= 1.4, protobuf audio requires >= 1.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MumbleVersion {
    /// Major version component (e.g. **1** in 1.6.0).
    pub major: u16,
    /// Minor version component (e.g. **6** in 1.6.0).
    pub minor: u16,
    /// Patch version component (e.g. **0** in 1.6.0).
    pub patch: u16,
}

impl MumbleVersion {
    /// Create a new version from major/minor/patch components.
    pub const fn new(major: u16, minor: u16, patch: u16) -> Self {
        Self { major, minor, patch }
    }

    /// Legacy v1 encoding: `(major << 16) | (minor << 8) | patch`.
    pub const fn encode_v1(self) -> u32 {
        ((self.major as u32) << 16) | ((self.minor as u32) << 8) | (self.patch as u32)
    }

    /// v2 encoding: `(major << 48) | (minor << 32) | (patch << 16)`.
    pub const fn encode_v2(self) -> u64 {
        ((self.major as u64) << 48) | ((self.minor as u64) << 32) | ((self.patch as u64) << 16)
    }
}

impl std::fmt::Display for MumbleVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

impl Default for MumbleVersion {
    fn default() -> Self {
        Self::new(1, 6, 0)
    }
}

/// Top-level configuration for the Mumble client.
#[derive(Debug, Clone)]
pub struct ClientConfig {
    /// TCP transport configuration (host, port, TLS).
    pub tcp: TcpConfig,
    /// UDP transport configuration (host, port).
    pub udp: UdpConfig,
    /// Interval between keep-alive TCP pings.
    pub ping_interval: Duration,
    /// Mumble protocol version advertised to the server.
    pub version: MumbleVersion,
    /// When true, always send audio via TCP tunnel even if UDP is available.
    pub force_tcp: bool,
}

impl Default for ClientConfig {
    fn default() -> Self {
        Self {
            tcp: TcpConfig::default(),
            udp: UdpConfig::default(),
            ping_interval: Duration::from_secs(15),
            version: MumbleVersion::default(),
            force_tcp: false,
        }
    }
}

/// Handle returned to callers for submitting commands into the running client.
#[derive(Debug, Clone)]
pub struct ClientHandle {
    cmd_tx: mpsc::Sender<BoxedCommand>,
    force_tcp_tx: watch::Sender<bool>,
    audio_out_tx: mpsc::Sender<UdpMessage>,
}

impl ClientHandle {
    /// Submit a command to the running client.
    ///
    /// The command carries its own data and will produce the right protocol
    /// messages when processed by the event loop.
    pub async fn send<C: CommandAction>(&self, cmd: C) -> Result<()> {
        self.cmd_tx
            .send(Box::new(cmd))
            .await
            .map_err(|_| Error::QueueClosed)
    }

    /// Submit an outbound audio packet on the high-priority audio channel.
    ///
    /// Unlike [`send`], this bypasses the command queue and is drained at
    /// the same priority as inbound UDP, so audio is never starved by
    /// control traffic.  Non-blocking: drops the packet if the channel is
    /// full.
    pub fn send_audio(&self, msg: UdpMessage) -> Result<()> {
        self.audio_out_tx.try_send(msg).map_err(|e| match e {
            mpsc::error::TrySendError::Full(_) => {
                Error::InvalidState("audio channel full".into())
            }
            mpsc::error::TrySendError::Closed(_) => Error::QueueClosed,
        })
    }

    /// Toggle force-TCP mode at runtime.
    ///
    /// When set to `true`, any active UDP transport is torn down and audio
    /// falls back to the TCP tunnel.  When set back to `false`, the event
    /// loop re-establishes UDP using the stored crypto material from the
    /// last `CryptSetup`.
    pub fn set_force_tcp(&self, force: bool) {
        // watch::Sender::send only fails if all receivers are dropped,
        // which means the event loop has already exited.
        let _ = self.force_tcp_tx.send(force);
    }
}

/// Build and run the Mumble client.
///
/// Returns a [`ClientHandle`] for submitting commands and a `JoinHandle`
/// for the main event loop task.
pub async fn run<H: EventHandler>(
    config: ClientConfig,
    handler: H,
) -> Result<(ClientHandle, tokio::task::JoinHandle<()>)> {
    // 1. Connect TCP - a single attempt.  Retry/backoff is owned by the
    //    caller (the desktop app's auto-reconnect loop drives retries with a
    //    growing Fibonacci delay).  Doing it here as well meant every caller
    //    "attempt" silently fanned out into several fixed-delay TCP tries,
    //    which slowed the visible reconnect cadence and contradicted the
    //    caller's backoff schedule.  Fail fast and let the caller decide.
    let mut tcp = TcpTransport::connect(&config.tcp).await?;
    info!("TCP connected to {}:{}", config.tcp.server_host, config.tcp.server_port);

    // 2. Send the Version message FIRST - before anything else touches the
    //    stream.  The server requires version >= 1.4 for channel listen.
    let ver = config.version;
    let version_msg = ControlMessage::Version(mumble_tcp::Version {
        version_v1: Some(ver.encode_v1()),
        version_v2: Some(ver.encode_v2()),
        release: Some(format!("FancyMumble {}", env!("CARGO_PKG_VERSION"))),
        os: Some(std::env::consts::OS.into()),
        os_version: None,
        // Announce Fancy Mumble extension support, version derived from Cargo.toml.
        // The server responds with its own fancy_version if it supports them.
        fancy_version: Some(crate::FANCY_VERSION),
    });
    tcp.send(&version_msg).await?;
    info!("Version {ver} sent");

    let (tcp_reader, tcp_writer) = tcp.split();

    // 2. Create work queue
    let (wq_sender, wq_receiver, audio_out_rx) = work_queue::create();

    // 3. Build client handle (for external command submission)
    let (ext_cmd_tx, ext_cmd_rx) = mpsc::channel::<BoxedCommand>(32);
    let (force_tcp_tx, force_tcp_rx) = watch::channel(config.force_tcp);
    let client_handle = ClientHandle {
        cmd_tx: ext_cmd_tx,
        force_tcp_tx,
        audio_out_tx: wq_sender.audio_sender(),
    };

    // 4. Spawn the main event loop
    let ping_interval = config.ping_interval;
    let udp_config = config.udp;

    let join = tokio::spawn(async move {
        if let Err(e) = event_loop(
            handler,
            tcp_reader,
            tcp_writer,
            udp_config,
            force_tcp_rx,
            wq_sender,
            wq_receiver,
            audio_out_rx,
            ext_cmd_rx,
            ping_interval,
        )
        .await
        {
            error!("client event loop error: {e}");
        }
        warn!("client event loop task exiting");
    });

    Ok((client_handle, join))
}

// -- Event loop -----------------------------------------------------

#[allow(clippy::too_many_arguments, reason = "protocol event loop requires all transport handles")]
async fn event_loop<H: EventHandler>(
    mut handler: H,
    tcp_reader: crate::transport::tcp::TcpReader,
    tcp_writer: crate::transport::tcp::TcpWriter,
    udp_config: UdpConfig,
    mut force_tcp_rx: watch::Receiver<bool>,
    wq_sender: WorkQueueSender,
    mut wq_receiver: work_queue::WorkQueueReceiver,
    mut audio_out_rx: mpsc::Receiver<UdpMessage>,
    ext_cmd_rx: mpsc::Receiver<BoxedCommand>,
    ping_interval: Duration,
) -> Result<()> {
    let mut state = ServerState::new();
    let state_decrypt_stats = state.decrypt_stats.clone();

    let (audio_tunnel_tx, audio_tunnel_rx) = mpsc::channel::<ControlMessage>(128);
    let (outbound_tx, outbound_rx) = mpsc::channel::<ControlMessage>(64);
    let mut sub_tasks = spawn_event_loop_subtasks(
        tcp_reader, tcp_writer, audio_tunnel_rx, outbound_tx.clone(), outbound_rx,
        &state, wq_sender.clone(), ext_cmd_rx, ping_interval,
    );

    let mut codec: Box<dyn FancyCodec> = Box::new(fancy_codec::LegacyCodec);
    let mut udp_sender: Option<UdpSender> = None;
    let mut udp_reader_task: Option<tokio::task::JoinHandle<()>> = None;
    let mut udp_resync_tx: Option<mpsc::Sender<Vec<u8>>> = None;
    let mut stored_crypto: Option<StoredCrypto> = None;
    let mut force_tcp = *force_tcp_rx.borrow();

    info!("entering main event loop");
    let mut outbound_audio_count: u64 = 0;
    let mut loop_iteration: u64 = 0;
    let mut udp_recovery = UdpRecoveryState::default();

    loop {
        loop_iteration += 1;

        let item = tokio::select! {
            biased;
            Some(msg) = audio_out_rx.recv() => {
                send_and_drain_outbound_audio(
                    &msg, &mut audio_out_rx, &mut udp_sender, &audio_tunnel_tx,
                    &mut outbound_audio_count, state.connection.supports_protobuf_audio(),
                );
                None
            }
            item = wq_receiver.recv() => Some(item),
            Ok(()) = force_tcp_rx.changed() => {
                let new_force = *force_tcp_rx.borrow_and_update();
                if new_force != force_tcp {
                    force_tcp = new_force;
                    udp_recovery.reset();
                    handle_force_tcp_change(
                        force_tcp, &mut stored_crypto, &udp_config, &wq_sender,
                        &mut udp_sender, &mut udp_reader_task, &mut udp_resync_tx,
                        &outbound_tx, &state.decrypt_stats, &mut handler,
                        state.connection.supports_protobuf_audio(),
                    ).await;
                }
                None
            }
            result = await_udp_reader(&mut udp_reader_task), if udp_reader_task.is_some() => {
                handle_udp_reader_exit(
                    result, &mut stored_crypto, &outbound_tx,
                    &mut udp_reader_task, &mut udp_sender, &mut udp_resync_tx, &mut handler,
                );
                udp_recovery.schedule_if_allowed(force_tcp);
                None
            }
            () = sleep_until_opt(udp_recovery.next_probe), if udp_recovery.can_start_probe(force_tcp, udp_reader_task.is_none()) => {
                udp_recovery.start_probe(&stored_crypto, &udp_config, state.connection.supports_protobuf_audio());
                None
            }
            probe_result = await_udp_probe(&mut udp_recovery.probe_task), if udp_recovery.probe_task.is_some() => {
                handle_probe_complete(
                    probe_result, force_tcp, &mut udp_recovery, &mut stored_crypto,
                    &udp_config, &wq_sender, &outbound_tx, &mut udp_sender,
                    &mut udp_reader_task, &mut udp_resync_tx, &state.decrypt_stats,
                    &mut handler, state.connection.supports_protobuf_audio(),
                ).await;
                None
            }
            result = &mut sub_tasks.tcp_reader_task, if sub_tasks.tcp_reader_alive => {
                sub_tasks.tcp_reader_alive = false;
                warn!("TCP reader ended unexpectedly: {result:?}");
                Some(WorkItem::Shutdown)
            }
        };

        let Some(item) = item else { continue };
        drain_ready_outbound_audio(
            &mut audio_out_rx, &mut udp_sender, &audio_tunnel_tx,
            &mut outbound_audio_count, state.connection.supports_protobuf_audio(),
        );
        let mut ctx = EventLoopCtx {
            handler: &mut handler, state: &mut state, outbound_tx: &outbound_tx,
            audio_tunnel_tx: &audio_tunnel_tx, codec: &mut codec, udp_sender: &mut udp_sender,
            udp_reader_task: &mut udp_reader_task, udp_resync_tx: &mut udp_resync_tx,
            stored_crypto: &mut stored_crypto, decrypt_stats: state_decrypt_stats.clone(),
            udp_config: &udp_config, wq_sender: &wq_sender, force_tcp,
        };
        if ctx.dispatch_item(item, loop_iteration).await == LoopAction::Break {
            break;
        }
    }

    udp_recovery.reset();
    sub_tasks.abort_all(udp_reader_task.as_ref());
    debug!("all sub-tasks aborted");
    Ok(())
}

struct EventLoopSubtasks {
    ping_task: tokio::task::JoinHandle<()>,
    cmd_forwarder_task: tokio::task::JoinHandle<()>,
    tcp_reader_task: tokio::task::JoinHandle<()>,
    tcp_writer_task: tokio::task::JoinHandle<()>,
    tcp_reader_alive: bool,
}

impl EventLoopSubtasks {
    fn abort_all(&self, udp_reader_task: Option<&tokio::task::JoinHandle<()>>) {
        self.ping_task.abort();
        self.cmd_forwarder_task.abort();
        if self.tcp_reader_alive {
            self.tcp_reader_task.abort();
        }
        self.tcp_writer_task.abort();
        if let Some(task) = udp_reader_task {
            task.abort();
        }
    }
}

#[allow(clippy::too_many_arguments, reason = "spawns the four background I/O subtasks of the event loop")]
fn spawn_event_loop_subtasks(
    tcp_reader: crate::transport::tcp::TcpReader,
    tcp_writer: crate::transport::tcp::TcpWriter,
    audio_tunnel_rx: mpsc::Receiver<ControlMessage>,
    outbound_tx: mpsc::Sender<ControlMessage>,
    outbound_rx: mpsc::Receiver<ControlMessage>,
    state: &ServerState,
    wq_sender: WorkQueueSender,
    ext_cmd_rx: mpsc::Receiver<BoxedCommand>,
    ping_interval: Duration,
) -> EventLoopSubtasks {
    let tcp_writer_task = tokio::spawn(tcp_writer_loop(
        tcp_writer,
        audio_tunnel_rx,
        outbound_rx,
    ));
    let tcp_reader_task = tokio::spawn(tcp_reader_loop(tcp_reader, wq_sender.clone()));
    let ping_task = tokio::spawn(ping_loop(
        outbound_tx,
        state.ping_stats.clone(),
        state.decrypt_stats.clone(),
        ping_interval,
    ));
    let cmd_forwarder_task = tokio::spawn(cmd_forwarder_loop(ext_cmd_rx, wq_sender));
    EventLoopSubtasks {
        ping_task,
        cmd_forwarder_task,
        tcp_reader_task,
        tcp_writer_task,
        tcp_reader_alive: true,
    }
}

// -- Helpers --------------------------------------------------------

enum OutboundTcpFrame {
    AudioBatch(Vec<u8>),
    Control(Box<ControlMessage>),
}

async fn recv_next_tcp_frame(
    audio_tunnel_rx: &mut mpsc::Receiver<ControlMessage>,
    outbound_rx: &mut mpsc::Receiver<ControlMessage>,
    audio_closed: &mut bool,
    control_closed: &mut bool,
) -> Option<OutboundTcpFrame> {
    loop {
        if *audio_closed && *control_closed {
            return None;
        }
        tokio::select! {
            biased;
            maybe_audio = audio_tunnel_rx.recv(), if !*audio_closed => {
                match maybe_audio {
                    Some(first) => {
                        let Ok(mut batch) = crate::transport::codec::encode(&first) else {
                            continue;
                        };
                        for _ in 0..8 {
                            let Ok(more) = audio_tunnel_rx.try_recv() else { break };
                            if let Ok(bytes) = crate::transport::codec::encode(&more) {
                                batch.extend_from_slice(&bytes);
                            }
                        }
                        return Some(OutboundTcpFrame::AudioBatch(batch));
                    }
                    None => *audio_closed = true,
                }
            }
            maybe_ctrl = outbound_rx.recv(), if !*control_closed => {
                match maybe_ctrl {
                    Some(msg) => return Some(OutboundTcpFrame::Control(Box::new(msg))),
                    None => *control_closed = true,
                }
            }
        }
    }
}

/// Drains the outbound audio tunnel and control channels and writes to TCP.
async fn tcp_writer_loop(
    mut tcp_writer: crate::transport::tcp::TcpWriter,
    mut audio_tunnel_rx: mpsc::Receiver<ControlMessage>,
    mut outbound_rx: mpsc::Receiver<ControlMessage>,
) {
    let mut audio_closed = false;
    let mut control_closed = false;
    while let Some(frame) = recv_next_tcp_frame(
        &mut audio_tunnel_rx,
        &mut outbound_rx,
        &mut audio_closed,
        &mut control_closed,
    )
    .await
    {
        let res = match frame {
            OutboundTcpFrame::AudioBatch(bytes) => tcp_writer.send_bytes(&bytes).await,
            OutboundTcpFrame::Control(msg) => tcp_writer.send(&msg).await,
        };
        if let Err(e) = res {
            error!("failed to send TCP message: {e}");
            break;
        }
    }
}

/// Reads control messages from the TCP stream and feeds them into the
/// work queue.
async fn tcp_reader_loop(
    mut tcp_reader: crate::transport::tcp::TcpReader,
    wq_sender: WorkQueueSender,
) {
    loop {
        match tcp_reader.recv().await {
            Ok(ControlMessage::UdpTunnel(data)) => {
                match crate::transport::audio_codec::decode_tunnel_audio(&data) {
                    Ok(audio) => {
                        if wq_sender.send_udp(UdpMessage::Audio(audio)).await.is_err() {
                            break;
                        }
                    }
                    Err(e) => {
                        warn!("UdpTunnel audio decode failed ({} bytes): {e}", data.len());
                    }
                }
            }
            Ok(msg) => {
                if wq_sender.send_tcp(msg).await.is_err() {
                    break;
                }
            }
            Err(e) => {
                warn!("TCP read error: {e}");
                break;
            }
        }
    }
}

/// Sends periodic TCP pings with accumulated latency statistics.
async fn ping_loop(
    outbound_tx: mpsc::Sender<ControlMessage>,
    ping_stats: crate::state::SharedPingStats,
    decrypt_stats: crate::transport::ocb2::SharedPacketStats,
    interval_duration: Duration,
) {
    let mut interval = tokio::time::interval(interval_duration);
    loop {
        let _ = interval.tick().await;
        let stats_snapshot = ping_stats
            .lock()
            .ok()
            .map(|s| s.clone())
            .unwrap_or_default();
        let crypto_snapshot = decrypt_stats
            .lock()
            .ok()
            .map(|s| s.clone())
            .unwrap_or_default();
        let ping = mumble_tcp::Ping {
            timestamp: Some(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as u64,
            ),
            good: Some(crypto_snapshot.good),
            late: Some(crypto_snapshot.late),
            lost: Some(crypto_snapshot.lost),
            resync: Some(crypto_snapshot.resync),
            tcp_packets: Some(stats_snapshot.tcp_packets),
            tcp_ping_avg: Some(stats_snapshot.tcp_ping_avg),
            tcp_ping_var: Some(stats_snapshot.tcp_ping_var),
            udp_packets: Some(stats_snapshot.udp_packets),
            udp_ping_avg: Some(stats_snapshot.udp_ping_avg),
            udp_ping_var: Some(stats_snapshot.udp_ping_var),
        };
        if outbound_tx
            .send(ControlMessage::Ping(ping))
            .await
            .is_err()
        {
            break;
        }
    }
}

/// Forwards externally submitted commands into the priority work queue.
async fn cmd_forwarder_loop(
    mut ext_cmd_rx: mpsc::Receiver<BoxedCommand>,
    wq_sender: WorkQueueSender,
) {
    while let Some(cmd) = ext_cmd_rx.recv().await {
        if wq_sender.send_command(cmd).await.is_err() {
            break;
        }
    }
}

/// Signal from a dispatch handler: keep looping or exit.
#[derive(PartialEq, Eq)]
enum LoopAction {
    Continue,
    Break,
}

/// Mutable context threaded through event-loop dispatch helpers,
/// avoiding long parameter lists on each function call.
struct EventLoopCtx<'a, H> {
    handler: &'a mut H,
    state: &'a mut ServerState,
    outbound_tx: &'a mpsc::Sender<ControlMessage>,
    audio_tunnel_tx: &'a mpsc::Sender<ControlMessage>,
    codec: &'a mut Box<dyn FancyCodec>,
    udp_sender: &'a mut Option<UdpSender>,
    udp_reader_task: &'a mut Option<tokio::task::JoinHandle<()>>,
    /// Sender side of the channel that pushes new server decrypt nonces
    /// into the active UDP reader task (see `udp_reader_loop`).
    udp_resync_tx: &'a mut Option<mpsc::Sender<Vec<u8>>>,
    stored_crypto: &'a mut Option<StoredCrypto>,
    decrypt_stats: crate::transport::ocb2::SharedPacketStats,
    udp_config: &'a UdpConfig,
    wq_sender: &'a WorkQueueSender,
    force_tcp: bool,
}

impl<H: EventHandler> EventLoopCtx<'_, H> {
    async fn dispatch_item(&mut self, item: WorkItem, loop_iteration: u64) -> LoopAction {
        let before = tokio::time::Instant::now();
        let action = match item {
            WorkItem::ServerMessage(msg) => self.handle_server_message(msg).await,
            WorkItem::UserCommand(cmd) => self.handle_user_command(cmd).await,
            WorkItem::Shutdown => {
                info!("shutdown signal");
                self.handler.on_disconnected();
                LoopAction::Break
            }
        };
        let elapsed = before.elapsed();
        if elapsed.as_millis() > 50 {
            warn!("event loop: processing took {elapsed:?} (iter={loop_iteration})");
        }
        action
    }

    async fn handle_server_message(&mut self, server_msg: ServerMessage) -> LoopAction {
        // Decode: unwrap Fancy messages from PluginData on legacy servers.
        let server_msg = match server_msg {
            ServerMessage::Control(ctrl) => ServerMessage::Control(self.codec.decode(ctrl)),
            udp @ ServerMessage::Udp(_) => udp,
        };

        match &server_msg {
            ServerMessage::Control(ctrl) => {
                if !matches!(
                    ctrl,
                    ControlMessage::UdpTunnel(_)
                        | ControlMessage::Ping(_)
                        | ControlMessage::PermissionQuery(_)
                ) {
                    trace!(type_id = ctrl.type_id(), "inbound control message");
                }
                if let ControlMessage::UdpTunnel(ref data) = ctrl {
                    trace!("handle_server_message: UdpTunnel ({} bytes)", data.len());
                    match crate::transport::audio_codec::decode_tunnel_audio(data) {
                        Ok(audio) => self.handler.on_udp_message(&UdpMessage::Audio(audio)),
                        Err(e) => {
                            warn!(
                                "UdpTunnel audio decode failed ({} bytes): {e}",
                                data.len()
                            );
                        }
                    }
                } else {
                    if let ControlMessage::CryptSetup(cs) = ctrl {
                        handle_crypt_setup(
                            cs,
                            self.udp_config,
                            self.force_tcp,
                            self.wq_sender,
                            self.outbound_tx,
                            self.stored_crypto,
                            self.udp_sender,
                            self.udp_reader_task,
                            self.udp_resync_tx,
                            &self.decrypt_stats,
                            self.handler,
                            self.state.connection.supports_protobuf_audio(),
                        )
                        .await;
                    }

                    handle_control_message(ctrl, self.state, self.handler);

                    // Upgrade the codec when the server announces its Fancy version.
                    if matches!(ctrl, ControlMessage::Version(_)) {
                        *self.codec = fancy_codec::select_codec(
                            self.state.connection.server_fancy_version,
                        );
                    }

                    // Piggyback a UDP ping on every TCP Ping response to
                    // keep the NAT mapping alive.
                    if matches!(ctrl, ControlMessage::Ping(_)) {
                        self.send_udp_ping().await;
                    }

                    if matches!(ctrl, ControlMessage::Reject(_)) {
                        info!("server rejected connection, exiting event loop");
                        self.handler.on_disconnected();
                        return LoopAction::Break;
                    }
                }
            }
            ServerMessage::Udp(udp_msg) => {
                trace!("handle_server_message: UDP message");
                self.handler.on_udp_message(udp_msg);
                trace!("handle_server_message: on_udp_message returned");
            }
        }
        LoopAction::Continue
    }

    async fn handle_user_command(&mut self, cmd: BoxedCommand) -> LoopAction {
        let output = cmd.execute(self.state);

        for msg in output.tcp_messages {
            let type_id = msg.type_id();
            let Some(msg) = self.codec.encode(msg, self.state) else {
                warn!(type_id, "codec dropped outbound message");
                continue;
            };
            if self.outbound_tx.send(msg).await.is_err() {
                error!("outbound channel closed");
                break;
            }
        }

        self.send_udp_output(&output.udp_messages).await;

        if output.disconnect {
            info!("disconnect requested");
            self.handler.on_disconnected();
            return LoopAction::Break;
        }
        LoopAction::Continue
    }

    /// Send a UDP ping to keep the NAT mapping alive.
    async fn send_udp_ping(&mut self) {
        let protobuf_audio = self.state.connection.supports_protobuf_audio();
        if let Some(sender) = &mut self.udp_sender {
            let payload = crate::transport::udp::encode_udp_message_for(
                &udp_ping_message(),
                protobuf_audio,
            );
            if let Err(e) = sender.send_raw(&payload).await {
                warn!("UDP ping send failed: {e}");
            }
        }
    }

    /// Send outbound UDP audio, preferring real UDP with TCP tunnel fallback.
    async fn send_udp_output(&mut self, messages: &[UdpMessage]) {
        let protobuf_audio = self.state.connection.supports_protobuf_audio();
        for udp_msg in messages {
            let UdpMessage::Audio(audio) = udp_msg else {
                continue;
            };

            let use_tunnel = if let Some(sender) = &mut self.udp_sender {
                let payload =
                    crate::transport::udp::encode_udp_message_for(udp_msg, protobuf_audio);
                if let Err(e) = sender.send_raw(&payload).await {
                    warn!("UDP send failed, falling back to TCP tunnel: {e}");
                    true
                } else {
                    false
                }
            } else {
                true
            };

            if use_tunnel {
                let tunnel_data =
                    crate::transport::audio_codec::encode_tunnel_audio(audio, protobuf_audio);
                let tunnel = ControlMessage::UdpTunnel(tunnel_data);
                if self.audio_tunnel_tx.send(tunnel).await.is_err() {
                    error!("audio tunnel channel closed");
                    break;
                }
            }
        }
    }
}

fn handle_control_message<H: EventHandler>(
    msg: &ControlMessage,
    state: &mut ServerState,
    handler: &mut H,
) {
    // Update internal state
    match msg {
        ControlMessage::Version(v) => {
            state.apply_version(v);
            if let Some(fv) = v.fancy_version {
                let version_str = fancy_utils::version::fancy_version_string(fv);
                info!(fancy_version = %version_str, "server supports Fancy Mumble extensions");
            }
        }
        ControlMessage::Ping(p) => {
            if let Some(ts) = p.timestamp {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as u64;
                let rtt_ms = now.saturating_sub(ts) as f32;
                state.record_tcp_ping(rtt_ms);
            }
            // Store the server's packet counters from the Ping reply.
            let to_client = crate::transport::ocb2::PacketStats {
                good: p.good.unwrap_or(0),
                late: p.late.unwrap_or(0),
                lost: p.lost.unwrap_or(0),
                resync: p.resync.unwrap_or(0),
            };
            if let Ok(mut stats) = state.server_packet_stats.lock() {
                stats.clone_from(&to_client);
            }
            let from_client = state
                .decrypt_stats
                .lock()
                .ok()
                .map(|s| s.clone())
                .unwrap_or_default();
            handler.on_ping_stats(from_client, to_client);
        }
        ControlMessage::ServerSync(sync) => {
            state.apply_server_sync(sync);
            info!(
                session = state.own_session(),
                "server sync complete"
            );
            handler.on_connected();
        }
        ControlMessage::UserState(us) => state.apply_user_state(us),
        ControlMessage::UserRemove(ur) => state.remove_user(ur.session),
        ControlMessage::ChannelState(cs) => state.apply_channel_state(cs),
        ControlMessage::ChannelRemove(cr) => state.remove_channel(cr.channel_id),
        ControlMessage::Reject(r) => {
            warn!(reason = ?r.reason, reject_type = ?r.r#type, "connection rejected");
        }
        ControlMessage::PermissionDenied(pd) => {
            warn!(reason = ?pd.reason, r#type = ?pd.r#type, "permission denied");
        }
        ControlMessage::PermissionQuery(pq) => {
            state.apply_permission_query(pq);
        }
        _ => {}
    }

    // Notify the event handler
    handler.on_control_message(msg);
}

// -- UDP sender handle -----------------------------------------------

/// Lightweight handle for sending encrypted UDP packets.
struct UdpSender {
    socket: Arc<UdpSocket>,
    crypt: Ocb2CryptState,
}

impl UdpSender {
    /// Encrypt and send a pre-encoded UDP payload.
    async fn send_raw(&mut self, payload: &[u8]) -> Result<()> {
        let encrypted = self.crypt.encrypt(payload)?;
        let _n = self.socket
            .send(&encrypted)
            .await
            .map_err(Error::Io)?;
        Ok(())
    }

    /// Non-blocking encrypt + send. Returns `Ok(true)` when the packet
    /// was sent, `Ok(false)` when the OS buffer was full (packet dropped),
    /// or `Err` for other failures.
    fn try_send_raw(&mut self, payload: &[u8]) -> Result<bool> {
        let encrypted = self.crypt.encrypt(payload)?;
        match self.socket.try_send(&encrypted) {
            Ok(_) => Ok(true),
            Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => Ok(false),
            Err(e) => Err(Error::Io(e)),
        }
    }
}

fn send_and_drain_outbound_audio(
    first: &UdpMessage,
    audio_out_rx: &mut mpsc::Receiver<UdpMessage>,
    udp_sender: &mut Option<UdpSender>,
    audio_tunnel_tx: &mpsc::Sender<ControlMessage>,
    counter: &mut u64,
    protobuf_audio: bool,
) {
    send_one_audio_packet(first, udp_sender, audio_tunnel_tx, counter, protobuf_audio);
    drain_ready_outbound_audio(audio_out_rx, udp_sender, audio_tunnel_tx, counter, protobuf_audio);
}

fn drain_ready_outbound_audio(
    audio_out_rx: &mut mpsc::Receiver<UdpMessage>,
    udp_sender: &mut Option<UdpSender>,
    audio_tunnel_tx: &mpsc::Sender<ControlMessage>,
    counter: &mut u64,
    protobuf_audio: bool,
) {
    for _ in 0..8 {
        let Ok(more) = audio_out_rx.try_recv() else {
            break;
        };
        send_one_audio_packet(&more, udp_sender, audio_tunnel_tx, counter, protobuf_audio);
    }
}

/// Send a single outbound audio packet via UDP (preferred) or TCP tunnel
/// (fallback).  Fully non-blocking -- uses `try_send_raw` on the UDP
/// socket and `try_send` on the TCP channel, so this function **never
/// awaits** and cannot stall the event loop.
fn send_one_audio_packet(
    msg: &UdpMessage,
    udp_sender: &mut Option<UdpSender>,
    audio_tunnel_tx: &mpsc::Sender<ControlMessage>,
    counter: &mut u64,
    protobuf_audio: bool,
) {
    let UdpMessage::Audio(audio) = msg else {
        return;
    };
    *counter += 1;
    if *counter == 1 || counter.is_multiple_of(500) {
        debug!(
            "event loop: outbound audio #{} (udp={})",
            counter,
            udp_sender.is_some(),
        );
    }

    let sent_udp = if let Some(sender) = udp_sender.as_mut() {
        let payload = crate::transport::udp::encode_udp_message_for(msg, protobuf_audio);
        match sender.try_send_raw(&payload) {
            Ok(true) => true,
            Ok(false) => {
                trace!("UDP send would block, falling back to TCP tunnel");
                false
            }
            Err(e) => {
                warn!("UDP audio send failed: {e}");
                false
            }
        }
    } else {
        false
    };

    if !sent_udp {
        let tunnel_data =
            crate::transport::audio_codec::encode_tunnel_audio(audio, protobuf_audio);
        let tunnel = ControlMessage::UdpTunnel(tunnel_data);
        if audio_tunnel_tx.try_send(tunnel).is_err() {
            warn!("TCP tunnel channel full, dropping audio packet");
        }
    }
}

/// Stored key material from the last `CryptSetup` so UDP can be
/// (re-)enabled at runtime when `force_tcp` is toggled off.
struct StoredCrypto {
    key: Vec<u8>,
    client_nonce: Vec<u8>,
    server_nonce: Vec<u8>,
}

/// Handle a `CryptSetup` message: extract keys and start the UDP transport.
#[allow(clippy::too_many_arguments, reason = "mirrors handle_control_message pattern; grouping would add indirection")]
async fn handle_crypt_setup<H: EventHandler>(
    cs: &mumble_tcp::CryptSetup,
    udp_config: &UdpConfig,
    force_tcp: bool,
    wq_sender: &WorkQueueSender,
    outbound_tx: &mpsc::Sender<ControlMessage>,
    stored_crypto: &mut Option<StoredCrypto>,
    udp_sender: &mut Option<UdpSender>,
    udp_reader_task: &mut Option<tokio::task::JoinHandle<()>>,
    udp_resync_tx: &mut Option<mpsc::Sender<Vec<u8>>>,
    decrypt_stats: &crate::transport::ocb2::SharedPacketStats,
    handler: &mut H,
    protobuf_audio: bool,
) {
    // Full key setup: key + client_nonce + server_nonce all present
    let (Some(key), Some(client_nonce), Some(server_nonce)) =
        (&cs.key, &cs.client_nonce, &cs.server_nonce)
    else {
        // Partial CryptSetup (nonce resync) - update the running reader's
        // decrypt nonce so it can decrypt the server's continuing stream,
        // or respond with our encrypt nonce when the server asks for resync.
        if let Some(sn) = &cs.server_nonce {
            if let Some(crypto) = stored_crypto.as_mut() {
                crypto.server_nonce = sn.clone();
            }
            if let Some(tx) = udp_resync_tx.as_ref() {
                if tx.try_send(sn.clone()).is_err() {
                    warn!("CryptSetup nonce resync received but reader channel full or closed");
                } else {
                    info!("CryptSetup nonce resync forwarded to UDP reader");
                }
            } else {
                debug!("CryptSetup nonce resync received but UDP reader is not running");
            }
        } else if cs.key.is_none() && cs.client_nonce.is_none() {
            if let Some(sender) = udp_sender.as_ref() {
                let reply = ControlMessage::CryptSetup(mumble_tcp::CryptSetup {
                    key: None,
                    client_nonce: Some(sender.crypt.encrypt_iv().to_vec()),
                    server_nonce: None,
                });
                if outbound_tx.try_send(reply).is_ok() {
                    info!("CryptSetup empty resync request from server; replied with client_nonce");
                }
            }
        }
        return;
    };

    // Always store the crypto material so UDP can be enabled later.
    *stored_crypto = Some(StoredCrypto {
        key: key.clone(),
        client_nonce: client_nonce.clone(),
        server_nonce: server_nonce.clone(),
    });

    if force_tcp {
        info!("UDP disabled (force_tcp=true), using TCP tunnel for audio");
        handler.on_audio_transport_changed(false);
        return;
    }

    start_udp(
        key,
        client_nonce,
        server_nonce,
        udp_config,
        wq_sender,
        outbound_tx,
        udp_sender,
        udp_reader_task,
        udp_resync_tx,
        decrypt_stats,
        handler,
        protobuf_audio,
    )
    .await;
}

type UdpProbeResult = Option<(Vec<u8>, Vec<u8>)>;
type UdpProbeTask = tokio::task::JoinHandle<UdpProbeResult>;

#[derive(Default)]
struct UdpRecoveryState {
    attempts: u32,
    next_probe: Option<tokio::time::Instant>,
    probe_task: Option<UdpProbeTask>,
}

impl UdpRecoveryState {
    fn reset(&mut self) {
        if let Some(t) = self.probe_task.take() {
            t.abort();
        }
        self.attempts = 0;
        self.next_probe = None;
    }

    fn schedule_if_allowed(&mut self, force_tcp: bool) {
        if force_tcp {
            return;
        }
        self.next_probe = next_probe_deadline(self.attempts);
    }

    fn can_start_probe(&self, force_tcp: bool, udp_down: bool) -> bool {
        !force_tcp && udp_down && self.probe_task.is_none() && self.next_probe.is_some()
    }

    fn start_probe(
        &mut self,
        stored_crypto: &Option<StoredCrypto>,
        udp_config: &UdpConfig,
        protobuf_audio: bool,
    ) {
        self.next_probe = None;
        self.attempts = self.attempts.saturating_add(1);
        self.probe_task = spawn_non_disruptive_udp_probe(stored_crypto, udp_config, protobuf_audio);
    }
}

/// Compute exponential backoff deadline (`45s -> 120s -> 300s`), stopping
/// after 3 failed probes so TCP-only servers are not polled forever.
fn next_probe_deadline(attempts: u32) -> Option<tokio::time::Instant> {
    let delay_secs = match attempts {
        0 => 45,
        1 => 120,
        2 => 300,
        _ => return None,
    };
    Some(tokio::time::Instant::now() + Duration::from_secs(delay_secs))
}

async fn sleep_until_opt(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(ts) => tokio::time::sleep_until(ts).await,
        None => std::future::pending().await,
    }
}

async fn await_udp_probe(task: &mut Option<UdpProbeTask>) -> UdpProbeResult {
    match task.as_mut() {
        Some(handle) => handle.await.unwrap_or(None),
        None => std::future::pending().await,
    }
}

/// Probe UDP reachability on an isolated temporary socket WITHOUT touching
/// the active TCP audio tunnel. Returns the updated `(client_nonce, server_nonce)`
/// pair on a valid, decryptable UDP reply within 2.5 seconds, or `None` otherwise.
fn spawn_non_disruptive_udp_probe(
    stored_crypto: &Option<StoredCrypto>,
    udp_config: &UdpConfig,
    protobuf_audio: bool,
) -> Option<UdpProbeTask> {
    let crypto = stored_crypto.as_ref()?;
    let key = crypto.key.clone();
    let client_nonce = crypto.client_nonce.clone();
    let server_nonce = crypto.server_nonce.clone();
    let cfg = udp_config.clone();
    Some(tokio::spawn(async move {
        let mut enc = Ocb2CryptState::new();
        let mut dec = Ocb2CryptState::new();
        if enc.set_key(&key, &client_nonce, &server_nonce).is_err()
            || dec.set_key(&key, &client_nonce, &server_nonce).is_err()
        {
            return None;
        }
        let Ok(transport) =
            UdpTransport::connect(&cfg, crate::transport::udp::PlaintextCryptState).await
        else {
            return None;
        };
        let sock = transport.socket_arc();
        let ping_payload =
            crate::transport::udp::encode_udp_message_for(&udp_ping_message(), protobuf_audio);
        let Ok(encrypted) = enc.encrypt(&ping_payload) else {
            return None;
        };
        if sock.send(&encrypted).await.is_err() {
            return None;
        }
        let mut buf = [0u8; 2048];
        match tokio::time::timeout(Duration::from_millis(2500), sock.recv(&mut buf)).await {
            Ok(Ok(n)) if n >= 4 && dec.decrypt(&buf[..n]).is_ok() => Some((
                enc.encrypt_iv().to_vec(),
                dec.decrypt_iv().to_vec(),
            )),
            _ => None,
        }
    }))
}

fn save_client_nonce(
    stored_crypto: &mut Option<StoredCrypto>,
    udp_sender: &Option<UdpSender>,
) {
    if let (Some(crypto), Some(sender)) = (stored_crypto.as_mut(), udp_sender.as_ref()) {
        crypto.client_nonce = sender.crypt.encrypt_iv().to_vec();
    }
}

fn handle_udp_reader_exit<H: EventHandler>(
    result: std::result::Result<(), tokio::task::JoinError>,
    stored_crypto: &mut Option<StoredCrypto>,
    outbound_tx: &mpsc::Sender<ControlMessage>,
    udp_reader_task: &mut Option<tokio::task::JoinHandle<()>>,
    udp_sender: &mut Option<UdpSender>,
    udp_resync_tx: &mut Option<mpsc::Sender<Vec<u8>>>,
    handler: &mut H,
) {
    save_client_nonce(stored_crypto, udp_sender);
    // Request a fresh server_nonce over TCP so future recovery probes stay synced.
    let _ = outbound_tx.try_send(ControlMessage::CryptSetup(mumble_tcp::CryptSetup::default()));
    *udp_reader_task = None;
    *udp_sender = None;
    *udp_resync_tx = None;
    match result {
        Ok(()) => warn!("UDP reader stopped unexpectedly; falling back to TCP tunnel"),
        Err(e) => warn!("UDP reader task panicked ({e}); falling back to TCP tunnel"),
    }
    handler.on_audio_transport_changed(false);
}

#[allow(clippy::too_many_arguments, reason = "forwards transport handles on probe completion")]
async fn handle_probe_complete<H: EventHandler>(
    probe_result: UdpProbeResult,
    force_tcp: bool,
    udp_recovery: &mut UdpRecoveryState,
    stored_crypto: &mut Option<StoredCrypto>,
    udp_config: &UdpConfig,
    wq_sender: &WorkQueueSender,
    outbound_tx: &mpsc::Sender<ControlMessage>,
    udp_sender: &mut Option<UdpSender>,
    udp_reader_task: &mut Option<tokio::task::JoinHandle<()>>,
    udp_resync_tx: &mut Option<mpsc::Sender<Vec<u8>>>,
    decrypt_stats: &crate::transport::ocb2::SharedPacketStats,
    handler: &mut H,
    protobuf_audio: bool,
) {
    udp_recovery.probe_task = None;
    if let (Some((next_client_nonce, next_server_nonce)), false, true) =
        (probe_result, force_tcp, udp_reader_task.is_none())
    {
        if let Some(crypto) = stored_crypto.as_mut() {
            crypto.client_nonce = next_client_nonce;
            crypto.server_nonce = next_server_nonce;
        }
        udp_recovery.reset();
        probe_udp_recovery(
            stored_crypto, udp_config, wq_sender, outbound_tx,
            udp_sender, udp_reader_task, udp_resync_tx,
            decrypt_stats, handler, protobuf_audio,
        )
        .await;
    } else {
        udp_recovery.schedule_if_allowed(force_tcp);
    }
}

#[allow(clippy::too_many_arguments, reason = "forwards transport handles to start_udp")]
async fn probe_udp_recovery<H: EventHandler>(
    stored_crypto: &Option<StoredCrypto>,
    udp_config: &UdpConfig,
    wq_sender: &WorkQueueSender,
    outbound_tx: &mpsc::Sender<ControlMessage>,
    udp_sender: &mut Option<UdpSender>,
    udp_reader_task: &mut Option<tokio::task::JoinHandle<()>>,
    udp_resync_tx: &mut Option<mpsc::Sender<Vec<u8>>>,
    decrypt_stats: &crate::transport::ocb2::SharedPacketStats,
    handler: &mut H,
    protobuf_audio: bool,
) {
    let Some(crypto) = stored_crypto else {
        return;
    };
    debug!("attempting background UDP transport recovery from TCP fallback");
    start_udp(
        &crypto.key,
        &crypto.client_nonce,
        &crypto.server_nonce,
        udp_config,
        wq_sender,
        outbound_tx,
        udp_sender,
        udp_reader_task,
        udp_resync_tx,
        decrypt_stats,
        handler,
        protobuf_audio,
    )
    .await;
}

/// Handle a runtime `force_tcp` toggle from the UI.
#[allow(clippy::too_many_arguments, reason = "mirrors handle_crypt_setup pattern")]
async fn handle_force_tcp_change<H: EventHandler>(
    force_tcp: bool,
    stored_crypto: &mut Option<StoredCrypto>,
    udp_config: &UdpConfig,
    wq_sender: &WorkQueueSender,
    udp_sender: &mut Option<UdpSender>,
    udp_reader_task: &mut Option<tokio::task::JoinHandle<()>>,
    udp_resync_tx: &mut Option<mpsc::Sender<Vec<u8>>>,
    outbound_tx: &mpsc::Sender<ControlMessage>,
    decrypt_stats: &crate::transport::ocb2::SharedPacketStats,
    handler: &mut H,
    protobuf_audio: bool,
) {
    if force_tcp {
        save_client_nonce(stored_crypto, udp_sender);
        // Tear down active UDP transport.
        if let Some(task) = udp_reader_task.take() {
            task.abort();
        }
        *udp_sender = None;
        *udp_resync_tx = None;
        info!("force_tcp enabled at runtime, switched to TCP tunnel");
        handler.on_audio_transport_changed(false);
    } else {
        // Re-enable UDP if we have stored crypto material.
        if let Some(crypto) = stored_crypto.as_ref() {
            start_udp(
                &crypto.key,
                &crypto.client_nonce,
                &crypto.server_nonce,
                udp_config,
                wq_sender,
                outbound_tx,
                udp_sender,
                udp_reader_task,
                udp_resync_tx,
                decrypt_stats,
                handler,
                protobuf_audio,
            )
            .await;
        } else {
            debug!("force_tcp disabled but no CryptSetup received yet; UDP will start when server sends keys");
        }
    }
}

/// Initialize the encrypted UDP transport and spawn the reader task.
#[allow(clippy::too_many_arguments, reason = "groups all transport handles needed to set up UDP")]
async fn start_udp<H: EventHandler>(
    key: &[u8],
    client_nonce: &[u8],
    server_nonce: &[u8],
    udp_config: &UdpConfig,
    wq_sender: &WorkQueueSender,
    outbound_tx: &mpsc::Sender<ControlMessage>,
    udp_sender: &mut Option<UdpSender>,
    udp_reader_task: &mut Option<tokio::task::JoinHandle<()>>,
    udp_resync_tx: &mut Option<mpsc::Sender<Vec<u8>>>,
    decrypt_stats: &crate::transport::ocb2::SharedPacketStats,
    handler: &mut H,
    protobuf_audio: bool,
) {

    // Initialize encrypt CryptState (for outbound audio)
    let mut encrypt_crypt = Ocb2CryptState::new();
    if let Err(e) = encrypt_crypt.set_key(key, client_nonce, server_nonce) {
        warn!("failed to initialize UDP encrypt crypto: {e}");
        return;
    }

    // Initialize decrypt CryptState (for inbound audio)
    let mut decrypt_crypt = Ocb2CryptState::new();
    if let Err(e) = decrypt_crypt.set_key(key, client_nonce, server_nonce) {
        warn!("failed to initialize UDP decrypt crypto: {e}");
        return;
    }

    // Connect UDP socket
    let transport = match UdpTransport::connect(udp_config, crate::transport::udp::PlaintextCryptState).await {
        Ok(t) => t,
        Err(e) => {
            warn!("failed to connect UDP socket: {e}");
            return;
        }
    };

    let socket = transport.socket_arc();

    // Abort any previous reader task
    if let Some(task) = udp_reader_task.take() {
        task.abort();
    }

    // Channel used by the control loop to push new server decrypt nonces
    // (from a partial CryptSetup resync) into the running reader.  Bounded
    // small because resync messages are very rare; if we fall behind it is
    // safe to drop -- the reader will request another resync soon.
    let (server_nonce_tx, server_nonce_rx) = mpsc::channel::<Vec<u8>>(4);
    *udp_resync_tx = Some(server_nonce_tx);

    // Spawn UDP reader task
    let reader_socket = socket.clone();
    let reader_wq = wq_sender.clone();
    let reader_stats = decrypt_stats.clone();
    let reader_outbound = outbound_tx.clone();
    *udp_reader_task = Some(tokio::spawn(async move {
        udp_reader_loop(
            reader_socket,
            decrypt_crypt,
            reader_stats,
            reader_wq,
            server_nonce_rx,
            reader_outbound,
        )
        .await;
    }));

    // Store sender handle
    *udp_sender = Some(UdpSender {
        socket,
        crypt: encrypt_crypt,
    });

    // Send an initial encrypted UDP ping so the server discovers our
    // public UDP endpoint (NAT traversal).  Without this the server
    // has no address to forward audio to.
    if let Some(sender) = udp_sender.as_mut() {
        let payload = crate::transport::udp::encode_udp_message_for(
            &udp_ping_message(),
            protobuf_audio,
        );
        if let Err(e) = sender.send_raw(&payload).await {
            warn!("failed to send initial UDP ping: {e}");
        } else {
            debug!("sent initial UDP ping for NAT traversal");
        }
    }

    info!("UDP transport started with OCB2-AES128 encryption");
    handler.on_audio_transport_changed(true);
}

/// Build a timestamped UDP ping message.
fn udp_ping_message() -> UdpMessage {
    use crate::proto::mumble_udp;
    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    UdpMessage::Ping(mumble_udp::Ping {
        timestamp,
        ..Default::default()
    })
}

async fn await_udp_reader(
    task: &mut Option<tokio::task::JoinHandle<()>>,
) -> std::result::Result<(), tokio::task::JoinError> {
    match task.as_mut() {
        Some(handle) => handle.await,
        None => std::future::pending().await,
    }
}

/// Background task: reads encrypted UDP datagrams, decrypts, decodes, and
/// feeds them into the work queue.
///
/// Also recovers from OCB2 nonce desync in two ways:
///   1. A `server_nonce_rx` channel delivers fresh decrypt nonces pushed
///      by the control loop when the server sends a partial `CryptSetup`
///      resync.  These are applied via `set_decrypt_iv`.
///   2. When more than [`RESYNC_FAILURE_THRESHOLD`] consecutive packets
///      fail to decrypt, the reader sends an empty `CryptSetup` to the
///      server (rate-limited to one per [`RESYNC_REQUEST_COOLDOWN`]).
///      The server replies with a partial `CryptSetup` carrying its
///      current encrypt IV, which path #1 then applies.
async fn udp_reader_loop(
    socket: Arc<UdpSocket>,
    mut crypt: Ocb2CryptState,
    shared_stats: crate::transport::ocb2::SharedPacketStats,
    wq_sender: WorkQueueSender,
    mut server_nonce_rx: mpsc::Receiver<Vec<u8>>,
    outbound_tx: mpsc::Sender<ControlMessage>,
) {
    /// Minimum interval between transient UDP socket warning logs.
    const RECV_ERROR_LOG_COOLDOWN: Duration = Duration::from_secs(5);
    /// Large enough for standard MTU / multi-frame Opus + OCB2 overhead so
    /// Winsock does not fail with `WSAEMSGSIZE` (10040).
    const UDP_RECV_BUF_SIZE: usize = 8192;
    /// Initial handshake deadline: if no valid UDP packet arrives within 3 s,
    /// fall back to TCP tunnel immediately instead of blackholing audio.
    const INITIAL_UDP_TIMEOUT: Duration = Duration::from_secs(3);

    let mut buf = vec![0u8; UDP_RECV_BUF_SIZE];
    let mut consecutive_failures: u32 = 0;
    let mut consecutive_recv_errors: u32 = 0;
    let mut has_received_valid_udp = false;
    let handshake_deadline = tokio::time::Instant::now() + INITIAL_UDP_TIMEOUT;
    let mut last_recv_error_log = tokio::time::Instant::now()
        .checked_sub(RECV_ERROR_LOG_COOLDOWN)
        .unwrap_or_else(tokio::time::Instant::now);
    let mut last_resync_request = tokio::time::Instant::now()
        .checked_sub(Duration::from_secs(5))
        .unwrap_or_else(tokio::time::Instant::now);

    loop {
        let n = tokio::select! {
            biased;
            maybe_nonce = server_nonce_rx.recv() => {
                match maybe_nonce {
                    Some(nonce) => {
                        crypt.set_decrypt_iv(&nonce);
                        consecutive_failures = 0;
                        info!("UDP: applied server-supplied decrypt nonce resync");
                        continue;
                    }
                    None => {
                        debug!("UDP reader: resync channel closed");
                        break;
                    }
                }
            }
            () = tokio::time::sleep_until(handshake_deadline), if !has_received_valid_udp => {
                warn!("UDP handshake timed out after 3s with no packets; falling back to TCP tunnel");
                break;
            }
            recv = socket.recv(&mut buf) => {
                match recv {
                    Ok(n) if n > 0 => {
                        consecutive_recv_errors = 0;
                        n
                    }
                    Ok(_) => {
                        debug!("UDP socket closed");
                        break;
                    }
                    Err(e) if is_recoverable_udp_recv_error(&e) => {
                        if handle_recoverable_udp_error(
                            &e,
                            has_received_valid_udp,
                            &mut consecutive_recv_errors,
                            &mut last_recv_error_log,
                        )
                        .await
                        {
                            break;
                        }
                        continue;
                    }
                    Err(e) => {
                        warn!("UDP read error: {e}");
                        break;
                    }
                }
            }
        };

        let decrypted = match crypt.decrypt(&buf[..n]) {
            Ok(data) => {
                consecutive_failures = 0;
                has_received_valid_udp = true;
                data
            }
            Err(e) => {
                if handle_udp_decrypt_failure(
                    &e,
                    &mut consecutive_failures,
                    &mut last_resync_request,
                    &outbound_tx,
                ) {
                    break;
                }
                continue;
            }
        };

        // Publish updated counters after each decrypt attempt.
        if let Ok(mut stats) = shared_stats.lock() {
            stats.clone_from(&crypt.stats);
        }

        match crate::transport::udp::decode_udp_message(&decrypted) {
            Ok(msg) => {
                if wq_sender.send_udp(msg).await.is_err() {
                    break;
                }
            }
            Err(e) => {
                warn!("UDP decode failed, skipping: {e}");
            }
        }
    }
}

async fn handle_recoverable_udp_error(
    err: &std::io::Error,
    has_received_valid_udp: bool,
    consecutive_recv_errors: &mut u32,
    last_recv_error_log: &mut tokio::time::Instant,
) -> bool {
    const MAX_CONSECUTIVE_RECV_ERRORS: u32 = 50;
    const RECV_ERROR_LOG_COOLDOWN: Duration = Duration::from_secs(5);

    *consecutive_recv_errors = consecutive_recv_errors.saturating_add(1);
    if last_recv_error_log.elapsed() >= RECV_ERROR_LOG_COOLDOWN {
        warn!("Transient UDP read error (retry #{}): {err}", *consecutive_recv_errors);
        *last_recv_error_log = tokio::time::Instant::now();
    }
    if !has_received_valid_udp && *consecutive_recv_errors >= MAX_CONSECUTIVE_RECV_ERRORS {
        warn!(
            "UDP read failed {} times; falling back to TCP: {err}",
            *consecutive_recv_errors
        );
        return true;
    }
    if *consecutive_recv_errors >= 5 {
        let delay_ms = if *consecutive_recv_errors >= 20 { 50 } else { 5 };
        tokio::time::sleep(Duration::from_millis(delay_ms)).await;
    }
    false
}

/// Handle a failed UDP OCB2 decryption and request a `CryptSetup` resync
/// if consecutive failures cross the threshold. Returns `true` when the
/// outbound control channel is closed and the reader loop should exit.
fn handle_udp_decrypt_failure(
    err: &Error,
    consecutive_failures: &mut u32,
    last_resync_request: &mut tokio::time::Instant,
    outbound_tx: &mpsc::Sender<ControlMessage>,
) -> bool {
    const RESYNC_FAILURE_THRESHOLD: u32 = 50;
    const RESYNC_REQUEST_COOLDOWN: Duration = Duration::from_secs(5);

    *consecutive_failures = consecutive_failures.saturating_add(1);
    warn!("UDP decrypt failed, skipping: {err}");
    if *consecutive_failures < RESYNC_FAILURE_THRESHOLD
        || last_resync_request.elapsed() < RESYNC_REQUEST_COOLDOWN
    {
        return false;
    }

    let resync_msg = ControlMessage::CryptSetup(mumble_tcp::CryptSetup::default());
    match outbound_tx.try_send(resync_msg) {
        Ok(()) => {
            info!(
                "UDP: requested CryptSetup resync ({} consecutive decrypt failures)",
                *consecutive_failures
            );
            *last_resync_request = tokio::time::Instant::now();
            *consecutive_failures = 0;
            false
        }
        Err(mpsc::error::TrySendError::Full(_)) => {
            warn!("UDP: cannot send resync request, outbound channel full");
            false
        }
        Err(mpsc::error::TrySendError::Closed(_)) => {
            debug!("UDP reader: outbound channel closed, exiting");
            true
        }
    }
}

/// Returns true for UDP socket receive errors that are transient (or specific to
/// a single datagram) and should not terminate the inbound UDP stream.
fn is_recoverable_udp_recv_error(err: &std::io::Error) -> bool {
    use std::io::ErrorKind;
    if matches!(
        err.kind(),
        ErrorKind::ConnectionReset
            | ErrorKind::ConnectionRefused
            | ErrorKind::ConnectionAborted
            | ErrorKind::Interrupted
            | ErrorKind::WouldBlock
            | ErrorKind::TimedOut
    ) {
        return true;
    }

    // Windows Winsock datagram/transient codes:
    // 10040 = WSAEMSGSIZE (datagram larger than buffer),
    // 10052 = WSAENETRESET, 10053 = WSAECONNABORTED,
    // 10054 = WSAECONNRESET, 10061 = WSAECONNREFUSED.
    #[cfg(windows)]
    if matches!(
        err.raw_os_error(),
        Some(10040 | 10052 | 10053 | 10054 | 10061)
    ) {
        return true;
    }

    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mumble_version_v1_encoding() {
        let v = MumbleVersion::new(1, 6, 0);
        // (1 << 16) | (6 << 8) | 0 = 0x0001_0600
        assert_eq!(v.encode_v1(), 0x0001_0600);
    }

    #[test]
    fn mumble_version_v2_encoding() {
        let v = MumbleVersion::new(1, 6, 0);
        assert_eq!(v.encode_v2(), (1u64 << 48) | (6u64 << 32));
    }

    #[test]
    fn mumble_version_display() {
        assert_eq!(MumbleVersion::new(1, 6, 0).to_string(), "1.6.0");
        assert_eq!(MumbleVersion::new(1, 5, 1).to_string(), "1.5.1");
    }

    #[test]
    fn mumble_version_default_is_1_6_0() {
        let v = MumbleVersion::default();
        assert_eq!(v, MumbleVersion::new(1, 6, 0));
    }

    #[test]
    fn mumble_version_v1_v2_consistency() {
        // v1 and v2 should encode the same version, just different bit layout
        let v = MumbleVersion::new(1, 5, 0);
        assert_eq!(v.encode_v1(), (1 << 16) | (5 << 8));
        assert_eq!(v.encode_v2(), 0x0001_0005_0000_0000);
    }

    #[test]
    fn recoverable_udp_errors_are_recognized() {
        use std::io::{Error, ErrorKind};
        assert!(is_recoverable_udp_recv_error(&Error::from(
            ErrorKind::ConnectionReset
        )));
        assert!(is_recoverable_udp_recv_error(&Error::from(
            ErrorKind::Interrupted
        )));
        assert!(is_recoverable_udp_recv_error(&Error::from(
            ErrorKind::WouldBlock
        )));
        assert!(!is_recoverable_udp_recv_error(&Error::from(
            ErrorKind::InvalidInput
        )));
    }
}
