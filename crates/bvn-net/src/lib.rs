pub mod transfer;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use bvn_protocol::{
    AudioChunkPacket, ControlMessage, GuestInputDatagram, InputDatagram, VideoFramePacket,
    WireError,
};
use iroh::Endpoint;
use iroh::endpoint::{Connection, RecvStream, SendStream, presets};
use iroh_tickets::{Ticket, endpoint::EndpointTicket};
use thiserror::Error;
use tokio::sync::mpsc;
use tokio::sync::mpsc::error::TrySendError;
use tokio::task::AbortHandle;

pub const BVN_ALPN: &[u8] = b"bvn-reborn/1";

const STREAM_KIND_CONTROL: u8 = 0x01;
const STREAM_KIND_SWF: u8 = 0x02;
const STREAM_KIND_INPUT_FALLBACK: u8 = 0x03;
const STREAM_KIND_VIDEO: u8 = 0x04;
const STREAM_KIND_AUDIO: u8 = 0x05;
const STREAM_KIND_GUEST_INPUT_FALLBACK: u8 = 0x06;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathKind {
    Direct,
    Relayed,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NetworkTelemetry {
    pub path_kind: PathKind,
    pub rtt_ms: u32,
    pub packets_lost: u64,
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

/// Host listener bound to an `iroh` endpoint with automatic hole punching and
/// public relay fallback.
pub struct P2pHost {
    endpoint: Arc<Endpoint>,
    ticket: String,
    rt_handle: tokio::runtime::Handle,
}

impl P2pHost {
    pub async fn bind() -> Result<Self, NetError> {
        let rt_handle = tokio::runtime::Handle::current();
        let endpoint = Endpoint::builder(presets::N0)
            .alpns(vec![BVN_ALPN.to_vec()])
            .bind()
            .await
            .map_err(|e| NetError::Bind(e.to_string()))?;
        endpoint.online().await;
        let ticket = EndpointTicket::new(endpoint.addr()).encode_string();
        Ok(Self {
            endpoint: Arc::new(endpoint),
            ticket,
            rt_handle,
        })
    }

    pub fn ticket(&self) -> String {
        self.ticket.clone()
    }

    pub async fn accept(self) -> Result<PeerSession, NetError> {
        let incoming = self
            .endpoint
            .accept()
            .await
            .ok_or_else(|| NetError::Accept("endpoint closed before accept".into()))?;
        let conn = incoming
            .await
            .map_err(|e| NetError::Accept(e.to_string()))?;

        let (mut ctrl_send, ctrl_recv) = conn
            .open_bi()
            .await
            .map_err(|e| NetError::Accept(e.to_string()))?;
        ctrl_send
            .write_all(&[STREAM_KIND_CONTROL])
            .await
            .map_err(|e| NetError::Accept(e.to_string()))?;

        Ok(spawn_session(
            self.rt_handle,
            self.endpoint,
            conn,
            self.ticket,
            ctrl_send,
            ctrl_recv,
        ))
    }
}

/// Validates a Host's `EndpointTicket` string synchronously without binding a socket.
pub fn validate_ticket(ticket_str: &str) -> Result<(), NetError> {
    let trimmed = ticket_str.trim();
    if trimmed.is_empty() {
        return Err(NetError::InvalidTicket("empty room ticket".into()));
    }
    EndpointTicket::decode_string(trimmed)
        .map(|_| ())
        .map_err(|e| NetError::InvalidTicket(e.to_string()))
}

/// Client connector parsing a Host's `EndpointTicket` Room Code.
pub struct P2pClient;

impl P2pClient {
    pub async fn connect(ticket_str: &str) -> Result<PeerSession, NetError> {
        let trimmed = ticket_str.trim();
        if trimmed.is_empty() {
            return Err(NetError::InvalidTicket("empty room ticket".into()));
        }
        let ticket = EndpointTicket::decode_string(trimmed)
            .map_err(|e| NetError::InvalidTicket(e.to_string()))?;
        let peer_addr = ticket.endpoint_addr().clone();
        let rt_handle = tokio::runtime::Handle::current();

        let endpoint = Endpoint::builder(presets::N0)
            .bind()
            .await
            .map_err(|e| NetError::Bind(e.to_string()))?;
        endpoint.online().await;

        let conn = endpoint
            .connect(peer_addr, BVN_ALPN)
            .await
            .map_err(|e| NetError::Connect(e.to_string()))?;

        let (ctrl_send, mut ctrl_recv) = conn
            .accept_bi()
            .await
            .map_err(|e| NetError::Connect(e.to_string()))?;
        let mut kind = [0u8; 1];
        ctrl_recv
            .read_exact(&mut kind)
            .await
            .map_err(|e| NetError::Connect(e.to_string()))?;
        if kind[0] != STREAM_KIND_CONTROL {
            return Err(NetError::Connect(format!(
                "unexpected initial stream kind {}",
                kind[0]
            )));
        }

        let local_ticket = EndpointTicket::new(endpoint.addr()).encode_string();
        Ok(spawn_session(
            rt_handle,
            Arc::new(endpoint),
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
    let mut tasks = Vec::with_capacity(5);

    // Outbound command pump.
    let conn_out = conn.clone();
    let rel_tx_out = reliable_tx.clone();
    let endpoint_out = Arc::clone(&endpoint);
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
                            if let Ok(encoded) = pkt.encode() {
                                let conn_vid = conn_out.clone();
                                tokio::spawn(async move {
                                    let _ = send_tagged_uni(&conn_vid, STREAM_KIND_VIDEO, &encoded)
                                        .await;
                                });
                            }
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
                                if let Ok(buf) = recv.read_to_end(2 * 1024 * 1024).await
                                    && let Ok(pkt) = VideoFramePacket::decode(&buf)
                                {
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
    tasks.push(
        rt_handle
            .spawn(async move {
                let mut interval = tokio::time::interval(Duration::from_millis(500));
                loop {
                    interval.tick().await;
                    if conn_tel.close_reason().is_some() {
                        break;
                    }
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
                        NetworkTelemetry {
                            path_kind,
                            rtt_ms: selected.rtt().as_millis() as u32,
                            packets_lost: stats.lost_packets,
                        }
                    } else {
                        NetworkTelemetry {
                            path_kind: PathKind::Unknown,
                            rtt_ms: 0,
                            packets_lost: 0,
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
