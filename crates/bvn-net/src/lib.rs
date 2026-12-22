pub mod transfer;

use std::fmt;
use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use bvn_protocol::{
    AudioChunkPacket, ControlMessage, GuestInputDatagram, InputDatagram, VideoFramePacket,
    WireError,
};
use iroh::Endpoint;
use iroh::dns::{BoxIter, DnsError, DnsResolver, FallbackMode, Resolver, TxtRecordData};
use iroh::endpoint::{Connection, RecvStream, SendStream, presets};
use iroh_tickets::{Ticket, endpoint::EndpointTicket};
use thiserror::Error;
use tokio::sync::mpsc;
use tokio::sync::mpsc::error::TrySendError;
use tokio::task::AbortHandle;

pub const BVN_ALPN: &[u8] = b"bvn-reborn/1";

const ONLINE_TIMEOUT: Duration = Duration::from_secs(15);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

const STREAM_KIND_CONTROL: u8 = 0x01;
const STREAM_KIND_SWF: u8 = 0x02;
const STREAM_KIND_INPUT_FALLBACK: u8 = 0x03;
const STREAM_KIND_VIDEO: u8 = 0x04;
const STREAM_KIND_AUDIO: u8 = 0x05;
const STREAM_KIND_GUEST_INPUT_FALLBACK: u8 = 0x06;
const MAX_IN_FLIGHT_VIDEO_FRAMES: usize = 2;
const MAX_VIDEO_FRAME_BYTES: usize = 2 * 1024 * 1024;
const VIDEO_HEADER_LEN: usize = 12;

const DATAGRAM_KIND_LOCKSTEP: u8 = 0x01;
const DATAGRAM_KIND_GUEST_INPUT: u8 = 0x02;

#[derive(Debug, Error)]
pub enum NetError {
    #[error("invalid room ticket: {0}")]
    InvalidTicket(String),
    #[error("failed to bind iroh endpoint: {0}")]
    Bind(String),
    #[error("failed to connect to peer: {0}")]
    Connect(String),
    #[error("failed to accept peer connection: {0}")]
    Accept(String),
    #[error("channel closed")]
    ChannelClosed,
    #[error("outbound command queue full")]
    QueueFull,
    #[error("protocol serialization error: {0}")]
    Wire(#[from] WireError),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PathKind {
    Direct,
    Relayed,
    #[default]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NetworkTelemetry {
    pub path_kind: PathKind,
    pub rtt_ms: u32,
    pub jitter_ms: u32,
    pub packets_lost: u64,
    pub loss_permille: u16,
    pub tx_kbps: u32,
    pub rx_kbps: u32,
    pub video_dropped_backpressure: u64,
}

/// Computes packet loss in permille (`0..=1000`, where `50` = `5.0%`) for one sample window.
pub fn compute_loss_permille(delta_lost: u64, delta_sent: u64) -> u16 {
    let total = delta_sent.saturating_add(delta_lost);
    delta_lost
        .saturating_mul(1000)
        .checked_div(total)
        .map_or(0, |v| v.min(1000) as u16)
}

/// Updates EWMA RTT jitter (`RFC 3550`-style `0.75 * prev + 0.25 * |rtt - prev_rtt|`).
pub fn update_jitter_ewma(prev_jitter: f32, prev_rtt_ms: Option<u32>, curr_rtt_ms: u32) -> f32 {
    match prev_rtt_ms {
        None => prev_jitter,
        Some(prev) => prev_jitter * 0.75 + (curr_rtt_ms.abs_diff(prev) as f32) * 0.25,
    }
}

struct InFlightGuard(Arc<AtomicUsize>);

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

#[derive(Debug, Clone)]
pub enum NetCommand {
    SendControl(ControlMessage),
    SendInput(InputDatagram),
    SendGuestInput(GuestInputDatagram),
    SendVideoFrame(VideoFramePacket),
    SendAudioChunk(AudioChunkPacket),
    SendSwfFile(PathBuf),
    AcceptSwfTransfer {
        dest_path: PathBuf,
        expected_size: u64,
        expected_blake3: [u8; 32],
    },
    Shutdown,
}

#[derive(Debug, Clone)]
pub enum NetEvent {
    Connected {
        peer_ticket: String,
    },
    Control(ControlMessage),
    Input(InputDatagram),
    GuestInput(GuestInputDatagram),
    SwfProgress {
        received_bytes: u64,
        total_bytes: u64,
    },
    SwfReady {
        path: PathBuf,
        blake3: [u8; 32],
    },
    SwfTransferFailed(String),
    Telemetry(NetworkTelemetry),
    Disconnected(String),
}

struct SwfReceivePlan {
    dest_path: PathBuf,
    expected_size: u64,
    expected_blake3: [u8; 32],
}

/// Non-blocking handle used by the 60 FPS game loop to communicate with the
/// background `iroh` P2P session tasks.
pub struct PeerSession {
    ticket: String,
    cmd_tx: mpsc::Sender<NetCommand>,
    reliable_event_rx: mpsc::UnboundedReceiver<NetEvent>,
    unreliable_event_rx: mpsc::Receiver<NetEvent>,
    video_rx: mpsc::Receiver<VideoFramePacket>,
    audio_rx: mpsc::Receiver<AudioChunkPacket>,
    rt_handle: tokio::runtime::Handle,
    endpoint: Arc<Endpoint>,
    tasks: Vec<AbortHandle>,
    shut_down: bool,
}

impl PeerSession {
    pub fn try_send(&self, cmd: NetCommand) -> Result<(), NetError> {
        self.cmd_tx.try_send(cmd).map_err(|err| match err {
            TrySendError::Full(_) => NetError::QueueFull,
            TrySendError::Closed(_) => NetError::ChannelClosed,
        })
    }

    pub fn try_recv(&mut self) -> Option<NetEvent> {
        if let Ok(ev) = self.reliable_event_rx.try_recv() {
            return Some(ev);
        }
        self.unreliable_event_rx.try_recv().ok()
    }

    pub fn try_recv_video(&mut self) -> Option<VideoFramePacket> {
        self.video_rx.try_recv().ok()
    }

    pub fn try_recv_audio(&mut self) -> Option<AudioChunkPacket> {
        self.audio_rx.try_recv().ok()
    }

    pub fn ticket(&self) -> &str {
        &self.ticket
    }

    pub fn shutdown(&mut self) {
        if self.shut_down {
            return;
        }
        self.shut_down = true;
        if self.cmd_tx.try_send(NetCommand::Shutdown).is_err() {
            for handle in &self.tasks {
                handle.abort();
            }
            let endpoint = Arc::clone(&self.endpoint);
            self.rt_handle.spawn(async move {
                endpoint.close().await;
            });
        }
    }
}

impl Drop for PeerSession {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Hybrid DNS resolver preferring OS `getaddrinfo` for hostnames (which avoids
/// raw UDP DNS timeouts under local stub resolvers/VPNs like Cloudflare WARP)
/// while delegating `_iroh` TXT lookups and fallback resolution to `iroh::dns`.
#[derive(Debug, Clone)]
struct SystemHybridResolver {
    inner: DnsResolver,
}

impl SystemHybridResolver {
    fn new() -> Self {
        let inner = DnsResolver::builder()
            .with_system_defaults()
            .with_fallback_mode(FallbackMode::Eager)
            .build();
        Self { inner }
    }
}

impl Resolver for SystemHybridResolver {
    fn lookup_ipv4(
        &self,
        host: String,
    ) -> Pin<Box<dyn Future<Output = Result<BoxIter<Ipv4Addr>, DnsError>> + Send + 'static>> {
        let fallback = self.inner.clone();
        Box::pin(async move {
            if let Ok(addrs) = tokio::net::lookup_host((host.as_str(), 0u16)).await {
                let v4s: Vec<Ipv4Addr> = addrs
                    .filter_map(|sa| match sa.ip() {
                        IpAddr::V4(ip) => Some(ip),
                        IpAddr::V6(_) => None,
                    })
                    .collect();
                if !v4s.is_empty() {
                    let iter: BoxIter<Ipv4Addr> = Box::new(v4s.into_iter());
                    return Ok(iter);
                }
            }
            let v4s: Vec<Ipv4Addr> = fallback
                .lookup_ipv4(host, Duration::from_secs(3))
                .await?
                .filter_map(|ip| match ip {
                    IpAddr::V4(v4) => Some(v4),
                    IpAddr::V6(_) => None,
                })
                .collect();
            let iter: BoxIter<Ipv4Addr> = Box::new(v4s.into_iter());
            Ok(iter)
        })
    }

    fn lookup_ipv6(
        &self,
        host: String,
    ) -> Pin<Box<dyn Future<Output = Result<BoxIter<Ipv6Addr>, DnsError>> + Send + 'static>> {
        let fallback = self.inner.clone();
        Box::pin(async move {
            if let Ok(addrs) = tokio::net::lookup_host((host.as_str(), 0u16)).await {
                let v6s: Vec<Ipv6Addr> = addrs
                    .filter_map(|sa| match sa.ip() {
                        IpAddr::V6(ip) => Some(ip),
                        IpAddr::V4(_) => None,
                    })
                    .collect();
                if !v6s.is_empty() {
                    let iter: BoxIter<Ipv6Addr> = Box::new(v6s.into_iter());
                    return Ok(iter);
                }
            }
            let v6s: Vec<Ipv6Addr> = fallback
                .lookup_ipv6(host, Duration::from_secs(3))
                .await?
                .filter_map(|ip| match ip {
                    IpAddr::V6(v6) => Some(v6),
                    IpAddr::V4(_) => None,
                })
                .collect();
            let iter: BoxIter<Ipv6Addr> = Box::new(v6s.into_iter());
            Ok(iter)
        })
    }

    fn lookup_txt(
        &self,
        host: String,
    ) -> Pin<Box<dyn Future<Output = Result<BoxIter<TxtRecordData>, DnsError>> + Send + 'static>> {
        let fallback = self.inner.clone();
        Box::pin(async move {
            let records: Vec<TxtRecordData> = fallback
                .lookup_txt(host, Duration::from_secs(4))
                .await?
                .collect();
            let iter: BoxIter<TxtRecordData> = Box::new(records.into_iter());
            Ok(iter)
        })
    }

    fn clear_cache(&self) {
        self.inner.clear_cache();
    }

    fn reset(&self) -> Box<dyn Resolver> {
        Box::new(Self::new())
    }
}

/// Builds `iroh`'s DNS resolver backed by OS lookup + eager public fallback.
pub fn build_dns_resolver() -> DnsResolver {
    DnsResolver::custom(SystemHybridResolver::new())
}

struct EndpointGuard {
    endpoint: Option<Arc<Endpoint>>,
    rt_handle: tokio::runtime::Handle,
}

impl fmt::Debug for EndpointGuard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EndpointGuard")
            .field("active", &self.endpoint.is_some())
            .finish()
    }
}

impl EndpointGuard {
    fn new(endpoint: Arc<Endpoint>, rt_handle: tokio::runtime::Handle) -> Self {
        Self {
            endpoint: Some(endpoint),
            rt_handle,
        }
    }

    fn get(&self) -> Option<&Arc<Endpoint>> {
        self.endpoint.as_ref()
    }

    fn take(&mut self) -> Option<Arc<Endpoint>> {
        self.endpoint.take()
    }
}

impl Drop for EndpointGuard {
    fn drop(&mut self) {
        if let Some(endpoint) = self.endpoint.take() {
            self.rt_handle.spawn(async move {
                endpoint.close().await;
            });
        }
    }
}

fn sanitize_ticket(raw: &str) -> String {
    raw.chars().filter(|c| !c.is_whitespace()).collect()
}

/// Host listener bound to an `iroh` endpoint with automatic hole punching and
/// public relay fallback.
pub struct P2pHost {
    endpoint: EndpointGuard,
    ticket: String,
    rt_handle: tokio::runtime::Handle,
}

impl P2pHost {
    pub async fn bind() -> Result<Self, NetError> {
        let rt_handle = tokio::runtime::Handle::current();
        let endpoint = Endpoint::builder(presets::N0)
            .dns_resolver(build_dns_resolver())
            .alpns(vec![BVN_ALPN.to_vec()])
            .bind()
            .await
            .map_err(|e| NetError::Bind(e.to_string()))?;
        let guard = EndpointGuard::new(Arc::new(endpoint), rt_handle.clone());
        let ep_ref = guard.get().expect("guard just initialized");

        if tokio::time::timeout(ONLINE_TIMEOUT, ep_ref.online())
            .await
            .is_err()
        {
            tracing::warn!(
                timeout_secs = ONLINE_TIMEOUT.as_secs(),
                "P2P host relay wait timed out; continuing with available direct addresses"
            );
        }

        let addr = ep_ref.addr();
        let relays: Vec<String> = addr.relay_urls().map(|u| u.to_string()).collect();
        let direct_addrs: Vec<String> = addr.ip_addrs().map(|a| a.to_string()).collect();
        tracing::info!(
            endpoint_id = %addr.id,
            ?relays,
            ?direct_addrs,
            "P2P host endpoint ready"
        );

        let ticket = EndpointTicket::new(addr).encode_string();
        Ok(Self {
            endpoint: guard,
            ticket,
            rt_handle,
        })
    }

    pub fn ticket(&self) -> String {
        self.ticket.clone()
    }

    pub async fn accept(mut self) -> Result<PeerSession, NetError> {
        let incoming = self
            .endpoint
            .get()
            .ok_or_else(|| NetError::Accept("endpoint already closed".into()))?
            .accept()
            .await
            .ok_or_else(|| NetError::Accept("endpoint closed before accept".into()))?;
        let conn = incoming
            .await
            .map_err(|e| NetError::Accept(e.to_string()))?;
        tracing::info!(remote_id = %conn.remote_id(), "incoming P2P peer accepted");

        let (mut ctrl_send, ctrl_recv) = conn
            .open_bi()
            .await
            .map_err(|e| NetError::Accept(e.to_string()))?;
        ctrl_send
            .write_all(&[STREAM_KIND_CONTROL])
            .await
            .map_err(|e| NetError::Accept(e.to_string()))?;

        let endpoint = self
            .endpoint
            .take()
            .ok_or_else(|| NetError::Accept("endpoint missing during session handoff".into()))?;
        Ok(spawn_session(
            self.rt_handle.clone(),
            endpoint,
            conn,
            self.ticket.clone(),
            ctrl_send,
            ctrl_recv,
        ))
    }
}

/// Validates a Host's `EndpointTicket` string synchronously without binding a socket.
pub fn validate_ticket(ticket_str: &str) -> Result<(), NetError> {
    let cleaned = sanitize_ticket(ticket_str);
    if cleaned.is_empty() {
        return Err(NetError::InvalidTicket("empty room ticket".into()));
    }
    EndpointTicket::decode_string(&cleaned)
        .map(|_| ())
        .map_err(|e| NetError::InvalidTicket(e.to_string()))
}

/// Client connector parsing a Host's `EndpointTicket` Room Code.
pub struct P2pClient;

impl P2pClient {
    pub async fn connect(ticket_str: &str) -> Result<PeerSession, NetError> {
        let cleaned = sanitize_ticket(ticket_str);
        if cleaned.is_empty() {
            return Err(NetError::InvalidTicket("empty room ticket".into()));
        }
        let ticket = EndpointTicket::decode_string(&cleaned)
            .map_err(|e| NetError::InvalidTicket(e.to_string()))?;
        let peer_addr = ticket.endpoint_addr().clone();
        let peer_relays: Vec<String> = peer_addr.relay_urls().map(|u| u.to_string()).collect();
        let peer_ips: Vec<String> = peer_addr.ip_addrs().map(|a| a.to_string()).collect();
        tracing::info!(
            peer_id = %peer_addr.id,
            relays = ?peer_relays,
            direct_addrs = ?peer_ips,
            "connecting to P2P host"
        );

        let rt_handle = tokio::runtime::Handle::current();
        let endpoint = Endpoint::builder(presets::N0)
            .dns_resolver(build_dns_resolver())
            .bind()
            .await
            .map_err(|e| NetError::Bind(e.to_string()))?;
        let mut guard = EndpointGuard::new(Arc::new(endpoint), rt_handle.clone());
        let ep_ref = guard.get().expect("guard just initialized");

        if tokio::time::timeout(ONLINE_TIMEOUT, ep_ref.online())
            .await
            .is_err()
        {
            tracing::warn!(
                timeout_secs = ONLINE_TIMEOUT.as_secs(),
                "P2P guest relay wait timed out; attempting direct connection"
            );
        }

        let conn = tokio::time::timeout(CONNECT_TIMEOUT, ep_ref.connect(peer_addr, BVN_ALPN))
            .await
            .map_err(|_| {
                NetError::Connect(format!(
                    "connection timed out after {}s (check Host is still open and firewall allows UDP)",
                    CONNECT_TIMEOUT.as_secs()
                ))
            })?
            .map_err(|e| NetError::Connect(e.to_string()))?;

        let (ctrl_send, mut ctrl_recv) = tokio::time::timeout(HANDSHAKE_TIMEOUT, conn.accept_bi())
            .await
            .map_err(|_| {
                NetError::Connect(format!(
                    "control handshake timed out after {}s",
                    HANDSHAKE_TIMEOUT.as_secs()
                ))
            })?
            .map_err(|e| NetError::Connect(e.to_string()))?;

        let mut kind = [0u8; 1];
        tokio::time::timeout(HANDSHAKE_TIMEOUT, ctrl_recv.read_exact(&mut kind))
            .await
            .map_err(|_| NetError::Connect("control header read timed out".into()))?
            .map_err(|e| NetError::Connect(e.to_string()))?;
        if kind[0] != STREAM_KIND_CONTROL {
            return Err(NetError::Connect(format!(
                "unexpected initial stream kind {}",
                kind[0]
            )));
        }

        let local_ticket = EndpointTicket::new(ep_ref.addr()).encode_string();
        let endpoint = guard
            .take()
            .ok_or_else(|| NetError::Connect("endpoint missing during session handoff".into()))?;
        tracing::info!(remote_id = %conn.remote_id(), "P2P client session established");
        Ok(spawn_session(
            rt_handle,
            endpoint,
            conn,
            local_ticket,
            ctrl_send,
            ctrl_recv,
        ))
    }
}

fn spawn_session(
    rt_handle: tokio::runtime::Handle,
    endpoint: Arc<Endpoint>,
    conn: Connection,
    local_ticket: String,
    ctrl_send: SendStream,
    ctrl_recv: RecvStream,
) -> PeerSession {
    let (cmd_tx, mut cmd_rx) = mpsc::channel::<NetCommand>(512);
    let (reliable_tx, reliable_event_rx) = mpsc::unbounded_channel::<NetEvent>();
    let (unreliable_tx, unreliable_event_rx) = mpsc::channel::<NetEvent>(256);
    let (video_tx, video_rx) = mpsc::channel::<VideoFramePacket>(8);
    let (audio_tx, audio_rx) = mpsc::channel::<AudioChunkPacket>(32);

    let peer_ticket =
        EndpointTicket::new(iroh::EndpointAddr::new(conn.remote_id())).encode_string();
    let _ = reliable_tx.send(NetEvent::Connected { peer_ticket });

    let (swf_plan_tx, swf_plan_rx) = mpsc::channel::<SwfReceivePlan>(4);
    let swf_plan_rx = Arc::new(tokio::sync::Mutex::new(swf_plan_rx));
    let video_in_flight = Arc::new(AtomicUsize::new(0));
    let video_dropped_backpressure = Arc::new(AtomicU64::new(0));
    let mut tasks = Vec::with_capacity(5);

    // Outbound command pump.
    let conn_out = conn.clone();
    let rel_tx_out = reliable_tx.clone();
    let endpoint_out = Arc::clone(&endpoint);
    let in_flight_out = Arc::clone(&video_in_flight);
    let dropped_bp_out = Arc::clone(&video_dropped_backpressure);
    tasks.push(
        rt_handle
            .spawn(async move {
                let mut ctrl_send = ctrl_send;
                while let Some(cmd) = cmd_rx.recv().await {
                    match cmd {
                        NetCommand::SendControl(msg) => {
                            if let Err(err) = write_control_frame(&mut ctrl_send, &msg).await {
                                let _ = rel_tx_out.send(NetEvent::Disconnected(err.to_string()));
                                break;
                            }
                        }
                        NetCommand::SendInput(datagram) => {
                            if let Ok(encoded) = datagram.encode() {
                                let mut payload = Vec::with_capacity(1 + encoded.len());
                                payload.push(DATAGRAM_KIND_LOCKSTEP);
                                payload.extend_from_slice(&encoded);
                                send_datagram_or_uni(&conn_out, payload, STREAM_KIND_INPUT_FALLBACK);
                            }
                        }
                        NetCommand::SendGuestInput(datagram) => {
                            if let Ok(encoded) = datagram.encode() {
                                let mut payload = Vec::with_capacity(1 + encoded.len());
                                payload.push(DATAGRAM_KIND_GUEST_INPUT);
                                payload.extend_from_slice(&encoded);
                                send_datagram_or_uni(
                                    &conn_out,
                                    payload,
                                    STREAM_KIND_GUEST_INPUT_FALLBACK,
                                );
                            }
                        }
                        NetCommand::SendVideoFrame(pkt) => {
                            if in_flight_out.load(Ordering::Relaxed) >= MAX_IN_FLIGHT_VIDEO_FRAMES {
                                dropped_bp_out.fetch_add(1, Ordering::Relaxed);
                                continue;
                            }
                            in_flight_out.fetch_add(1, Ordering::AcqRel);
                            let guard = InFlightGuard(Arc::clone(&in_flight_out));
                            let conn_vid = conn_out.clone();
                            tokio::spawn(async move {
                                let _guard = guard;
                                let _ = write_video_frame_uni(&conn_vid, &pkt).await;
                            });
                        }
                        NetCommand::SendAudioChunk(pkt) => {
                            if let Ok(encoded) = pkt.encode() {
                                let conn_aud = conn_out.clone();
                                tokio::spawn(async move {
                                    let _ = send_tagged_uni(&conn_aud, STREAM_KIND_AUDIO, &encoded)
                                        .await;
                                });
                            }
                        }
                        NetCommand::SendSwfFile(path) => {
                            let conn_swf = conn_out.clone();
                            let ev_tx = rel_tx_out.clone();
                            tokio::spawn(async move {
                                match conn_swf.open_uni().await {
                                    Ok(mut send) => {
                                        if let Err(err) = send.write_all(&[STREAM_KIND_SWF]).await {
                                            let _ = ev_tx.send(NetEvent::SwfTransferFailed(
                                                err.to_string(),
                                            ));
                                            return;
                                        }
                                        if let Err(err) =
                                            transfer::send_swf_stream(&mut send, &path).await
                                        {
                                            let _ = ev_tx.send(NetEvent::SwfTransferFailed(
                                                err.to_string(),
                                            ));
                                        }
                                    }
                                    Err(err) => {
                                        let _ = ev_tx
                                            .send(NetEvent::SwfTransferFailed(err.to_string()));
                                    }
                                }
                            });
                        }
                        NetCommand::AcceptSwfTransfer {
                            dest_path,
                            expected_size,
                            expected_blake3,
                        } => {
                            let _ = swf_plan_tx
                                .send(SwfReceivePlan {
                                    dest_path,
                                    expected_size,
                                    expected_blake3,
                                })
                                .await;
                        }
                        NetCommand::Shutdown => {
                            let _ = ctrl_send.finish();
                            tokio::time::sleep(Duration::from_millis(25)).await;
                            conn_out.close(0u32.into(), b"shutdown");
                            endpoint_out.close().await;
                            return;
                        }
                    }
                }
                endpoint_out.close().await;
            })
            .abort_handle(),
    );

    // Inbound control stream reader.
    let rel_tx_ctrl = reliable_tx.clone();
    tasks.push(
        rt_handle
            .spawn(async move {
                let mut ctrl_recv = ctrl_recv;
                loop {
                    match read_control_frame(&mut ctrl_recv).await {
                        Ok(Some(msg)) => {
                            let _ = rel_tx_ctrl.send(NetEvent::Control(msg));
                        }
                        Ok(None) => {
                            let _ = rel_tx_ctrl
                                .send(NetEvent::Disconnected("control stream closed".into()));
                            break;
                        }
                        Err(err) => {
                            let _ = rel_tx_ctrl.send(NetEvent::Disconnected(err.to_string()));
                            break;
                        }
                    }
                }
            })
            .abort_handle(),
    );

    // Inbound datagram reader.
    let conn_dgram = conn.clone();
    let unrel_tx_dgram = unreliable_tx.clone();
    tasks.push(
        rt_handle
            .spawn(async move {
                while let Ok(bytes) = conn_dgram.read_datagram().await {
                    let Some((&tag, rest)) = bytes.split_first() else {
                        continue;
                    };
                    match tag {
                        DATAGRAM_KIND_LOCKSTEP => {
                            if let Ok(pkt) = InputDatagram::decode(rest) {
                                let _ = unrel_tx_dgram.try_send(NetEvent::Input(pkt));
                            }
                        }
                        DATAGRAM_KIND_GUEST_INPUT => {
                            if let Ok(pkt) = GuestInputDatagram::decode(rest) {
                                let _ = unrel_tx_dgram.try_send(NetEvent::GuestInput(pkt));
                            }
                        }
                        _ => {}
                    }
                }
            })
            .abort_handle(),
    );

    // Inbound unidirectional stream reader.
    let conn_uni = conn.clone();
    let rel_tx_uni = reliable_tx;
    let unrel_tx_uni = unreliable_tx.clone();
    tasks.push(
        rt_handle
            .spawn(async move {
                while let Ok(mut recv) = conn_uni.accept_uni().await {
                    let plan_rx = Arc::clone(&swf_plan_rx);
                    let rel_tx = rel_tx_uni.clone();
                    let unrel_tx = unrel_tx_uni.clone();
                    let vid_tx = video_tx.clone();
                    let aud_tx = audio_tx.clone();
                    tokio::spawn(async move {
                        let mut kind = [0u8; 1];
                        if recv.read_exact(&mut kind).await.is_err() {
                            return;
                        }
                        match kind[0] {
                            STREAM_KIND_SWF => {
                                let plan = {
                                    let mut guard = plan_rx.lock().await;
                                    tokio::time::timeout(Duration::from_secs(30), guard.recv())
                                        .await
                                        .ok()
                                        .flatten()
                                };
                                let Some(plan) = plan else {
                                    let _ = rel_tx.send(NetEvent::SwfTransferFailed(
                                        "received unsolicited SWF stream without active transfer plan"
                                            .into(),
                                    ));
                                    return;
                                };
                                let res = transfer::receive_swf_stream(
                                    &mut recv,
                                    &plan.dest_path,
                                    plan.expected_size,
                                    plan.expected_blake3,
                                    |received_bytes, total_bytes| {
                                        let _ = unrel_tx.try_send(NetEvent::SwfProgress {
                                            received_bytes,
                                            total_bytes,
                                        });
                                    },
                                )
                                .await;
                                match res {
                                    Ok(blake3) => {
                                        let _ = rel_tx.send(NetEvent::SwfReady {
                                            path: plan.dest_path,
                                            blake3,
                                        });
                                    }
                                    Err(err) => {
                                        let _ = rel_tx
                                            .send(NetEvent::SwfTransferFailed(err.to_string()));
                                    }
                                }
                            }
                            STREAM_KIND_INPUT_FALLBACK => {
                                if let Ok(buf) = recv.read_to_end(1024).await
                                    && let Ok(pkt) = InputDatagram::decode(&buf)
                                {
                                    let _ = unrel_tx.try_send(NetEvent::Input(pkt));
                                }
                            }
                            STREAM_KIND_GUEST_INPUT_FALLBACK => {
                                if let Ok(buf) = recv.read_to_end(1024).await
                                    && let Ok(pkt) = GuestInputDatagram::decode(&buf)
                                {
                                    let _ = unrel_tx.try_send(NetEvent::GuestInput(pkt));
                                }
                            }
                            STREAM_KIND_VIDEO => {
                                if let Ok(pkt) = read_video_frame_uni(&mut recv).await {
                                    let _ = vid_tx.try_send(pkt);
                                }
                            }
                            STREAM_KIND_AUDIO => {
                                if let Ok(buf) = recv.read_to_end(256 * 1024).await
                                    && let Ok(pkt) = AudioChunkPacket::decode(&buf)
                                {
                                    let _ = aud_tx.try_send(pkt);
                                }
                            }
                            _ => {}
                        }
                    });
                }
            })
            .abort_handle(),
    );

    // Periodic telemetry task (every 500ms).
    let conn_tel = conn;
    let dropped_bp_tel = video_dropped_backpressure;
    tasks.push(
        rt_handle
            .spawn(async move {
                let mut interval = tokio::time::interval(Duration::from_millis(500));
                let mut prev_rtt_ms: Option<u32> = None;
                let mut ewma_jitter: f32 = 0.0;
                let mut prev_sent: u64 = 0;
                let mut prev_lost: u64 = 0;
                let mut prev_tx_bytes: u64 = 0;
                let mut prev_rx_bytes: u64 = 0;
                let mut prev_tick = Instant::now();

                loop {
                    interval.tick().await;
                    if conn_tel.close_reason().is_some() {
                        break;
                    }
                    let now = Instant::now();
                    let dt_ms = now.saturating_duration_since(prev_tick).as_millis().max(1) as u64;
                    prev_tick = now;

                    let bp_drops = dropped_bp_tel.load(Ordering::Relaxed);
                    let paths = conn_tel.paths();
                    let telemetry = if let Some(selected) = paths.iter().find(|p| p.is_selected())
                    {
                        let path_kind = if selected.is_ip() {
                            PathKind::Direct
                        } else if selected.is_relay() {
                            PathKind::Relayed
                        } else {
                            PathKind::Unknown
                        };
                        let stats = selected.stats();
                        let rtt_ms = selected.rtt().as_millis() as u32;
                        ewma_jitter = update_jitter_ewma(ewma_jitter, prev_rtt_ms, rtt_ms);
                        prev_rtt_ms = Some(rtt_ms);

                        let (delta_sent, delta_lost) = if stats.sent_packets < prev_sent {
                            (stats.sent_packets, stats.lost_packets)
                        } else {
                            (
                                stats.sent_packets.saturating_sub(prev_sent),
                                stats.lost_packets.saturating_sub(prev_lost),
                            )
                        };
                        let (delta_tx, delta_rx) = if stats.udp_tx.bytes < prev_tx_bytes
                            || stats.udp_rx.bytes < prev_rx_bytes
                        {
                            (stats.udp_tx.bytes, stats.udp_rx.bytes)
                        } else {
                            (
                                stats.udp_tx.bytes.saturating_sub(prev_tx_bytes),
                                stats.udp_rx.bytes.saturating_sub(prev_rx_bytes),
                            )
                        };
                        prev_sent = stats.sent_packets;
                        prev_lost = stats.lost_packets;
                        prev_tx_bytes = stats.udp_tx.bytes;
                        prev_rx_bytes = stats.udp_rx.bytes;

                        NetworkTelemetry {
                            path_kind,
                            rtt_ms,
                            jitter_ms: ewma_jitter.round() as u32,
                            packets_lost: stats.lost_packets,
                            loss_permille: compute_loss_permille(delta_lost, delta_sent),
                            tx_kbps: ((delta_tx.saturating_mul(8)) / dt_ms) as u32,
                            rx_kbps: ((delta_rx.saturating_mul(8)) / dt_ms) as u32,
                            video_dropped_backpressure: bp_drops,
                        }
                    } else {
                        NetworkTelemetry {
                            video_dropped_backpressure: bp_drops,
                            ..Default::default()
                        }
                    };
                    let _ = unreliable_tx.try_send(NetEvent::Telemetry(telemetry));
                }
            })
            .abort_handle(),
    );

    PeerSession {
        ticket: local_ticket,
        cmd_tx,
        reliable_event_rx,
        unreliable_event_rx,
        video_rx,
        audio_rx,
        rt_handle,
        endpoint,
        tasks,
        shut_down: false,
    }
}

fn send_datagram_or_uni(conn: &Connection, tagged_payload: Vec<u8>, fallback_stream_kind: u8) {
    if conn.max_datagram_size().is_some()
        && conn.send_datagram(tagged_payload.clone().into()).is_ok()
    {
        return;
    }
    let conn_fb = conn.clone();
    tokio::spawn(async move {
        let payload = &tagged_payload[1..];
        let _ = send_tagged_uni(&conn_fb, fallback_stream_kind, payload).await;
    });
}

async fn send_tagged_uni(conn: &Connection, kind: u8, payload: &[u8]) -> Result<(), NetError> {
    let mut send = conn
        .open_uni()
        .await
        .map_err(|e| NetError::Io(std::io::Error::other(e)))?;
    send.write_all(&[kind])
        .await
        .map_err(std::io::Error::other)?;
    send.write_all(payload)
        .await
        .map_err(std::io::Error::other)?;
    send.finish().map_err(std::io::Error::other)?;
    Ok(())
}

/// Sends a video frame over a uni-stream using a compact fixed 12-byte header
/// followed directly by the JPEG slice (avoids copying the full frame buffer).
async fn write_video_frame_uni(conn: &Connection, pkt: &VideoFramePacket) -> Result<(), NetError> {
    if pkt.jpeg.len() > MAX_VIDEO_FRAME_BYTES {
        return Err(NetError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "video frame exceeds 2 MiB limit",
        )));
    }
    let mut header = [0u8; 1 + VIDEO_HEADER_LEN];
    header[0] = STREAM_KIND_VIDEO;
    header[1..5].copy_from_slice(&pkt.seq.to_le_bytes());
    header[5..7].copy_from_slice(&pkt.width.to_le_bytes());
    header[7..9].copy_from_slice(&pkt.height.to_le_bytes());
    header[9..13].copy_from_slice(&(pkt.jpeg.len() as u32).to_le_bytes());

    let mut send = conn
        .open_uni()
        .await
        .map_err(|e| NetError::Io(std::io::Error::other(e)))?;
    send.write_all(&header)
        .await
        .map_err(std::io::Error::other)?;
    send.write_all(&pkt.jpeg)
        .await
        .map_err(std::io::Error::other)?;
    send.finish().map_err(std::io::Error::other)?;
    Ok(())
}

async fn read_video_frame_uni(recv: &mut RecvStream) -> Result<VideoFramePacket, NetError> {
    let mut header = [0u8; VIDEO_HEADER_LEN];
    recv.read_exact(&mut header)
        .await
        .map_err(|e| NetError::Io(std::io::Error::other(e)))?;
    let seq = u32::from_le_bytes(header[0..4].try_into().expect("4 bytes"));
    let width = u16::from_le_bytes(header[4..6].try_into().expect("2 bytes"));
    let height = u16::from_le_bytes(header[6..8].try_into().expect("2 bytes"));
    let len = u32::from_le_bytes(header[8..12].try_into().expect("4 bytes")) as usize;
    if len > MAX_VIDEO_FRAME_BYTES {
        return Err(NetError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "video frame exceeds 2 MiB limit",
        )));
    }
    let mut jpeg = vec![0u8; len];
    recv.read_exact(&mut jpeg)
        .await
        .map_err(|e| NetError::Io(std::io::Error::other(e)))?;
    Ok(VideoFramePacket {
        seq,
        width,
        height,
        jpeg,
    })
}

async fn write_control_frame(send: &mut SendStream, msg: &ControlMessage) -> Result<(), NetError> {
    let payload = msg.encode()?;
    let len = payload.len() as u32;
    send.write_all(&len.to_le_bytes())
        .await
        .map_err(std::io::Error::other)?;
    send.write_all(&payload)
        .await
        .map_err(std::io::Error::other)?;
    Ok(())
}

async fn read_control_frame(recv: &mut RecvStream) -> Result<Option<ControlMessage>, NetError> {
    let mut len_buf = [0u8; 4];
    match recv.read_exact(&mut len_buf).await {
        Ok(()) => {}
        Err(iroh::endpoint::ReadExactError::FinishedEarly(0)) => return Ok(None),
        Err(err) => return Err(NetError::Io(std::io::Error::other(err))),
    }
    let len = u32::from_le_bytes(len_buf) as usize;
    if len > 1024 * 1024 {
        return Err(NetError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "control frame exceeds 1 MiB limit",
        )));
    }
    let mut payload = vec![0u8; len];
    recv.read_exact(&mut payload)
        .await
        .map_err(|e| NetError::Io(std::io::Error::other(e)))?;
    Ok(Some(ControlMessage::decode(&payload)?))
}
