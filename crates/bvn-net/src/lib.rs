use std::fmt;
use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bvn_protocol::{ControlMessage, InputDatagram, WireError};
use iroh::Endpoint;
use iroh::dns::{BoxIter, DnsError, DnsResolver, FallbackMode, Resolver, TxtRecordData};
use iroh::endpoint::{Connection, RecvStream, RelayMode, SendStream, presets};
use iroh_tickets::{Ticket, endpoint::EndpointTicket};
use thiserror::Error;
use tokio::sync::mpsc;
use tokio::sync::mpsc::error::TrySendError;
use tokio::task::AbortHandle;

pub const BVN_ALPN: &[u8] = b"bvn-reborn/3";

const ONLINE_TIMEOUT: Duration = Duration::from_secs(15);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

const STREAM_KIND_CONTROL: u8 = 0x01;
const STREAM_KIND_INPUT_FALLBACK: u8 = 0x03;

const DATAGRAM_KIND_LOCKSTEP: u8 = 0x01;

#[derive(Debug, Error)]
pub enum NetError {
    #[error("the other computer runs a different version of this app")]
    VersionMismatch,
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

#[derive(Debug, Clone)]
pub enum NetCommand {
    SendControl(ControlMessage),
    SendInput(InputDatagram),
    Shutdown,
}

#[derive(Debug, Clone)]
pub enum NetEvent {
    Connected {
        peer_ticket: String,
    },
    Control(ControlMessage),
    Input(InputDatagram),
    Telemetry(NetworkTelemetry),
    Disconnected(String),
}

/// Artificial network conditions for testing, applied to outgoing input packets.
#[derive(Debug, Clone, Copy)]
pub struct Impairment {
    pub delay_ms: u32,
    /// Extra delay between zero and this, different for every packet.
    pub jitter_ms: u32,
    pub loss_percent: u32,
    /// Every `gap_period_ms`, packets are held for `gap_ms` and then arrive together, as on Wi-Fi.
    pub gap_ms: u32,
    pub gap_period_ms: u32,
}

impl Impairment {
    /// Parses `delay,jitter,loss,gap,period` from `BVN_NET_SIM`; absent in normal use.
    fn from_env() -> Option<Self> {
        let value = std::env::var("BVN_NET_SIM").ok()?;
        let mut parts = value.split(',').map(|part| part.trim().parse().unwrap_or(0));
        let mut next = || parts.next().unwrap_or(0);
        Some(Self {
            delay_ms: next(),
            jitter_ms: next(),
            loss_percent: next(),
            gap_ms: next(),
            gap_period_ms: next(),
        })
    }
}

/// Non-blocking handle used by the 60 FPS game loop to communicate with the
/// background `iroh` P2P session tasks.
pub struct PeerSession {
    ticket: String,
    cmd_tx: mpsc::Sender<NetCommand>,
    reliable_event_rx: mpsc::UnboundedReceiver<NetEvent>,
    unreliable_event_rx: mpsc::Receiver<NetEvent>,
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

/// How long the relays get to answer before a room is opened without them.
const RELAY_PROBE_TIMEOUT: Duration = Duration::from_millis(1500);
/// Relays this much slower than the nearest one are left out.
const RELAY_SLACK: Duration = Duration::from_millis(40);

/// Relays close enough to play through, for players who cannot connect directly.
///
/// iroh ranks relays by UDP probes and takes whichever answer. Where a network drops the probe to
/// the nearest relay, that picks one on another continent, and every key press makes the trip.
async fn nearby_relays() -> RelayMode {
    let all = iroh::defaults::prod::default_relay_map();
    let mut probes = tokio::task::JoinSet::new();
    for relay in all.relays::<Vec<_>>() {
        probes.spawn(async move {
            let host = relay.url.host_str()?.trim_end_matches('.').to_owned();
            let port = relay.url.port_or_known_default()?;
            let address = tokio::net::lookup_host((host, port)).await.ok()?.next()?;
            let mut best = None;
            for _ in 0..2 {
                let start = Instant::now();
                tokio::net::TcpStream::connect(address).await.ok()?;
                let took = start.elapsed();
                best = Some(best.map_or(took, |best: Duration| best.min(took)));
            }
            Some((relay, best?))
        });
    }
    let mut measured = Vec::new();
    let deadline = tokio::time::Instant::now() + RELAY_PROBE_TIMEOUT;
    while let Ok(Some(result)) = tokio::time::timeout_at(deadline, probes.join_next()).await {
        measured.extend(result.ok().flatten());
    }
    let near = within_slack(measured);
    if near.is_empty() {
        return RelayMode::Default;
    }
    tracing::info!(relays = ?near.iter().map(|relay| relay.url.to_string()).collect::<Vec<_>>(), "nearest relays");
    RelayMode::Custom(near.into_iter().collect())
}

/// How long to look for our public address through the far relays.
const ADDRESS_DISCOVERY_TIMEOUT: Duration = Duration::from_secs(4);

/// The nearest relay may not answer the UDP question that reveals our public address, without
/// which nobody can connect to us directly. The far ones are asked then, and removed again so that
/// keys never travel through them. Returns the address to share.
async fn discover_address(endpoint: &Endpoint) -> iroh::EndpointAddr {
    use iroh::Watcher as _;
    let near = endpoint.addr();
    if near.ip_addrs().any(is_public) || near.relay_urls().next().is_none() {
        return near;
    }
    let mut far = iroh::defaults::prod::default_relay_map().relays::<Vec<_>>();
    far.retain(|relay| near.relay_urls().all(|url| *url != relay.url));
    for relay in &far {
        endpoint.insert_relay(relay.url.clone(), relay.clone()).await;
    }
    let mut addresses = endpoint.watch_addr();
    let found = tokio::time::timeout(ADDRESS_DISCOVERY_TIMEOUT, async {
        loop {
            let current = addresses.get();
            if current.ip_addrs().any(is_public) {
                return current;
            }
            if addresses.updated().await.is_err() {
                std::future::pending::<()>().await;
            }
        }
    })
    .await;
    for relay in &far {
        endpoint.remove_relay(&relay.url).await;
    }
    let mut shared = near;
    if let Ok(found) = found {
        shared.addrs.extend(found.ip_addrs().map(|ip| iroh::TransportAddr::Ip(*ip)));
    }
    shared
}

fn is_public(address: &std::net::SocketAddr) -> bool {
    match address.ip() {
        IpAddr::V4(ip) => {
            let shared = ip.octets()[0] == 100 && (64..128).contains(&ip.octets()[1]);
            !(ip.is_private() || ip.is_loopback() || ip.is_link_local() || shared)
        }
        IpAddr::V6(ip) => ip.segments()[0] & 0xe000 == 0x2000,
    }
}

fn within_slack<T>(measured: Vec<(T, Duration)>) -> Vec<T> {
    let Some(best) = measured.iter().map(|(_, took)| *took).min() else {
        return Vec::new();
    };
    measured.into_iter().filter(|(_, took)| *took <= best + RELAY_SLACK).map(|(item, _)| item).collect()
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
            .relay_mode(nearby_relays().await)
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

        let addr = discover_address(ep_ref).await;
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
        let endpoint = self
            .endpoint
            .get()
            .ok_or_else(|| NetError::Accept("endpoint already closed".into()))?;
        // The room stays open when a visitor fails to connect, for example with an old app version.
        let conn = loop {
            let incoming = endpoint
                .accept()
                .await
                .ok_or_else(|| NetError::Accept("endpoint closed before accept".into()))?;
            match tokio::time::timeout(CONNECT_TIMEOUT, incoming).await {
                Ok(Ok(conn)) => break conn,
                Ok(Err(err)) => tracing::warn!("a visitor could not connect: {err}"),
                Err(_) => tracing::warn!("a visitor took too long to connect"),
            }
        };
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

/// The protocol name carries the app's protocol version, so TLS rejects other versions itself.
/// iroh does not expose that alert (number 120) as a typed error.
fn is_alpn_rejection(details: &str) -> bool {
    details.contains("error 120:")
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
            .relay_mode(nearby_relays().await)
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

        discover_address(ep_ref).await;
        let conn = tokio::time::timeout(CONNECT_TIMEOUT, ep_ref.connect(peer_addr, BVN_ALPN))
            .await
            .map_err(|_| {
                NetError::Connect(format!(
                    "connection timed out after {}s (check Host is still open and firewall allows UDP)",
                    CONNECT_TIMEOUT.as_secs()
                ))
            })?
            .map_err(|e| {
                let details = format!("{e:?}");
                tracing::warn!("could not connect: {details}");
                if is_alpn_rejection(&details) {
                    NetError::VersionMismatch
                } else {
                    NetError::Connect(e.to_string())
                }
            })?;

        let (ctrl_send, mut ctrl_recv) = tokio::time::timeout(HANDSHAKE_TIMEOUT, conn.accept_bi())
            .await
            .map_err(|_| {
                NetError::Connect(format!(
                    "control handshake timed out after {}s",
                    HANDSHAKE_TIMEOUT.as_secs()
                ))
            })?
            .map_err(|e| {
                let details = format!("{e:?}");
                tracing::warn!("could not connect: {details}");
                if is_alpn_rejection(&details) {
                    NetError::VersionMismatch
                } else {
                    NetError::Connect(e.to_string())
                }
            })?;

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

    let peer_ticket =
        EndpointTicket::new(iroh::EndpointAddr::new(conn.remote_id())).encode_string();
    let _ = reliable_tx.send(NetEvent::Connected { peer_ticket });

    let mut tasks = Vec::with_capacity(5);

    // Outbound command pump.
    let conn_out = conn.clone();
    let rel_tx_out = reliable_tx.clone();
    let endpoint_out = Arc::clone(&endpoint);
    tasks.push(
        rt_handle
            .spawn(async move {
                let mut ctrl_send = ctrl_send;
                let impairment = Impairment::from_env();
                let mut dice = 0x9E37_79B9u32;
                let sim_start = Instant::now();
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
                                let Some(sim) = impairment else {
                                    send_datagram_or_uni(&conn_out, payload, STREAM_KIND_INPUT_FALLBACK);
                                    continue;
                                };
                                dice ^= dice << 13;
                                dice ^= dice >> 17;
                                dice ^= dice << 5;
                                if dice % 100 < sim.loss_percent {
                                    continue;
                                }
                                let mut wait = sim.delay_ms + (dice >> 8) % (sim.jitter_ms + 1);
                                if sim.gap_period_ms > 0 {
                                    let arrival = sim_start.elapsed().as_millis() as u32 + wait;
                                    let phase = arrival % sim.gap_period_ms;
                                    wait += sim.gap_ms.saturating_sub(phase);
                                }
                                let conn = conn_out.clone();
                                tokio::spawn(async move {
                                    tokio::time::sleep(Duration::from_millis(wait.into())).await;
                                    send_datagram_or_uni(&conn, payload, STREAM_KIND_INPUT_FALLBACK);
                                });
                            }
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
    let rel_tx_ctrl = reliable_tx;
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
                    if let Some((&DATAGRAM_KIND_LOCKSTEP, rest)) = bytes.split_first()
                        && let Ok(pkt) = InputDatagram::decode(rest)
                    {
                        let _ = unrel_tx_dgram.try_send(NetEvent::Input(pkt));
                    }
                }
            })
            .abort_handle(),
    );

    // Inbound unidirectional stream reader.
    let conn_uni = conn.clone();
    let unrel_tx_uni = unreliable_tx.clone();
    tasks.push(
        rt_handle
            .spawn(async move {
                while let Ok(mut recv) = conn_uni.accept_uni().await {
                    let unrel_tx = unrel_tx_uni.clone();
                    tokio::spawn(async move {
                        let mut kind = [0u8; 1];
                        if recv.read_exact(&mut kind).await.is_ok()
                            && kind[0] == STREAM_KIND_INPUT_FALLBACK
                            && let Ok(buf) = recv.read_to_end(1024).await
                            && let Ok(pkt) = InputDatagram::decode(&buf)
                        {
                            let _ = unrel_tx.try_send(NetEvent::Input(pkt));
                        }
                    });
                }
            })
            .abort_handle(),
    );

    // Periodic telemetry task (every 500ms).
    let conn_tel = conn;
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
                        }
                    } else {
                        NetworkTelemetry::default()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn far_relays_are_left_out() {
        let ms = Duration::from_millis;
        let relays = vec![("us", ms(200)), ("asia", ms(40)), ("eu", ms(210)), ("near", ms(75))];
        assert_eq!(within_slack(relays), ["asia", "near"]);
        assert!(within_slack::<()>(vec![]).is_empty());
    }
}
