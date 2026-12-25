use std::time::{Duration, Instant};

use bvn_net::{
    NetCommand, NetError, NetEvent, NetworkOptions, P2pClient, P2pHost, PathKind, PeerSession,
    build_dns_resolver, validate_ticket,
};
use bvn_protocol::{ControlMessage, InputDatagram};

fn drain_until<F>(session: &mut PeerSession, timeout: Duration, mut pred: F) -> NetEvent
where
    F: FnMut(&NetEvent) -> bool,
{
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if let Some(ev) = session.try_recv() {
            if pred(&ev) {
                return ev;
            }
        } else {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    panic!("timed out waiting for expected NetEvent");
}

#[tokio::test]
async fn reject_malformed_room_ticket() {
    assert!(matches!(
        P2pClient::connect("").await,
        Err(NetError::InvalidTicket(_))
    ));
    assert!(matches!(
        P2pClient::connect("not-a-valid-ticket").await,
        Err(NetError::InvalidTicket(_))
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn handshake_and_input_datagram_burst_over_iroh() {
    let host = P2pHost::bind().await.expect("bind host");
    let ticket = host.ticket();
    assert!(!ticket.is_empty());

    let accept_task = tokio::spawn(async move { host.accept().await });
    let mut client = P2pClient::connect(&ticket).await.expect("client connect");
    let mut server = accept_task.await.unwrap().expect("host accept");

    server
        .try_send(NetCommand::SendControl(ControlMessage::Hello {
            protocol_version: 1,
            swf_blake3: Some([7u8; 32]),
        }))
        .unwrap();
    client
        .try_send(NetCommand::SendControl(ControlMessage::SessionStart {
            epoch: 1,
            rng_seed: 99,
            input_delay: 3,
            auto_delay: true,
            tick_rate_hz: 60,
        }))
        .unwrap();

    let ev_on_client = drain_until(&mut client, Duration::from_secs(5), |ev| {
        matches!(ev, NetEvent::Control(ControlMessage::Hello { .. }))
    });
    assert!(matches!(
        ev_on_client,
        NetEvent::Control(ControlMessage::Hello {
            protocol_version: 1,
            swf_blake3: Some(h),
        }) if h == [7u8; 32]
    ));

    let ev_on_server = drain_until(&mut server, Duration::from_secs(5), |ev| {
        matches!(ev, NetEvent::Control(ControlMessage::SessionStart { .. }))
    });
    assert!(matches!(
        ev_on_server,
        NetEvent::Control(ControlMessage::SessionStart {
            epoch: 1,
            rng_seed: 99,
            input_delay: 3,
            auto_delay: true,
            tick_rate_hz: 60,
        })
    ));

    for frame in 0..100u32 {
        client
            .try_send(NetCommand::SendInput(InputDatagram {
                epoch: 1,
                latest_frame: frame,
                history: history_of(&[frame as u16, 0, 0, 0]),
                report: Default::default(),
            }))
            .unwrap();
    }

    let mut received = 0u32;
    let deadline = Instant::now() + Duration::from_secs(5);
    while received < 100 && Instant::now() < deadline {
        if let Some(NetEvent::Input(_)) = server.try_recv() {
            received += 1;
        } else {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
    assert_eq!(received, 100);

    let telemetry = drain_until(&mut server, Duration::from_secs(5), |ev| {
        matches!(ev, NetEvent::Telemetry(_))
    });
    if let NetEvent::Telemetry(t) = telemetry {
        assert!(t.rtt_ms < 5000);
    }

    server.shutdown();
    client.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn validate_and_connect_accepts_whitespace_wrapped_ticket() {
    let host = P2pHost::bind().await.expect("bind host");
    let raw = host.ticket();
    // Simulate line-wrapping and extra whitespace introduced by chat/clipboard copy.
    let wrapped = raw
        .as_bytes()
        .chunks(24)
        .map(|chunk| std::str::from_utf8(chunk).unwrap())
        .collect::<Vec<_>>()
        .join("\n  ");

    validate_ticket(&wrapped).expect("wrapped ticket should validate cleanly");

    let accept_task = tokio::spawn(async move { host.accept().await });
    let mut client = P2pClient::connect(&wrapped)
        .await
        .expect("wrapped ticket should connect");
    let mut server = accept_task.await.unwrap().expect("host accept");

    server.shutdown();
    client.shutdown();
}

#[tokio::test]
async fn hybrid_dns_resolver_resolves_localhost() {
    let resolver = build_dns_resolver();
    let addrs: Vec<_> = resolver
        .lookup_ipv4("localhost", Duration::from_secs(3))
        .await
        .expect("localhost ipv4 lookup")
        .collect();
    assert!(
        addrs.iter().any(|ip| ip.is_loopback()),
        "expected loopback IP from hybrid DNS resolver, got {addrs:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dropping_unbound_host_closes_endpoint_cleanly() {
    let host = P2pHost::bind().await.expect("bind host");
    drop(host);
    tokio::time::sleep(Duration::from_millis(50)).await;
}

#[test]
fn telemetry_helpers_compute_loss_permille_and_ewma_jitter() {
    assert_eq!(bvn_net::compute_loss_permille(0, 100), 0);
    assert_eq!(bvn_net::compute_loss_permille(5, 95), 50);
    assert_eq!(bvn_net::compute_loss_permille(0, 0), 0);
    assert_eq!(bvn_net::compute_loss_permille(100, 0), 1000);

    assert_eq!(bvn_net::update_jitter_ewma(0.0, None, 20), 0.0);
    let j1 = bvn_net::update_jitter_ewma(0.0, Some(20), 40);
    assert!((j1 - 5.0).abs() < 1e-4, "expected 5.0, got {j1}");
    let j2 = bvn_net::update_jitter_ewma(j1, Some(40), 40);
    assert!(j2 < j1, "steady RTT should decay jitter ({j2} < {j1})");
}

/// Pads the given newest-first masks to a full datagram history.
fn history_of(masks: &[u16]) -> [u16; bvn_protocol::INPUT_HISTORY_LEN] {
    let mut out = [0; bvn_protocol::INPUT_HISTORY_LEN];
    out[..masks.len()].copy_from_slice(masks);
    out
}

async fn endpoint_speaking(alpn: &[u8]) -> iroh::Endpoint {
    iroh::Endpoint::builder(iroh::endpoint::presets::N0)
        .alpns(vec![alpn.to_vec()])
        .bind()
        .await
        .expect("bind")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_visitor_does_not_close_the_room() {
    let host = P2pHost::bind().await.expect("bind host");
    let ticket = host.ticket();
    let accept_task = tokio::spawn(async move { host.accept().await });

    let old_app = endpoint_speaking(b"bvn-reborn/1").await;
    let address = <iroh_tickets::endpoint::EndpointTicket as iroh_tickets::Ticket>::decode_string(&ticket)
        .unwrap()
        .endpoint_addr()
        .clone();
    assert!(old_app.connect(address, b"bvn-reborn/1").await.is_err());

    let _client = P2pClient::connect(&ticket).await.expect("the room is still open");
    accept_task.await.unwrap().expect("host accepts the second visitor");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn joining_another_app_version_is_reported_as_such() {
    let old_host = endpoint_speaking(b"bvn-reborn/1").await;
    old_host.online().await;
    let ticket = iroh_tickets::Ticket::encode_string(&iroh_tickets::endpoint::EndpointTicket::new(old_host.addr()));
    let accept = tokio::spawn(async move {
        if let Some(incoming) = old_host.accept().await {
            let _ = incoming.await;
        }
    });
    let result = P2pClient::connect(&ticket).await.map(|_| ());
    assert!(matches!(result, Err(NetError::VersionMismatch)), "{result:?}");
    accept.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn direct_only_loopback_connects_without_relays() {
    let host = P2pHost::bind_with(NetworkOptions {
        direct_only: true,
        custom_relay_url: None,
    })
    .await
    .expect("bind direct-only host");
    let ticket = host.ticket();
    let decoded =
        <iroh_tickets::endpoint::EndpointTicket as iroh_tickets::Ticket>::decode_string(&ticket)
            .expect("decode ticket");
    assert!(
        decoded.endpoint_addr().relay_urls().next().is_none(),
        "direct-only ticket must not carry relay URLs"
    );

    let accept_task = tokio::spawn(async move { host.accept().await });
    // Even with default options, a relay-free ticket must automatically connect directly.
    let mut client = P2pClient::connect(&ticket)
        .await
        .expect("client connects directly to relay-free ticket");
    let mut server = accept_task.await.unwrap().expect("host accepts direct client");

    server
        .try_send(NetCommand::SendControl(ControlMessage::ResyncRequest))
        .unwrap();
    let _ = drain_until(&mut client, Duration::from_secs(5), |ev| {
        matches!(ev, NetEvent::Control(ControlMessage::ResyncRequest))
    });

    client
        .try_send(NetCommand::SendInput(InputDatagram {
            epoch: 1,
            latest_frame: 4,
            history: history_of(&[1, 2, 3]),
            report: Default::default(),
        }))
        .unwrap();
    let _ = drain_until(&mut server, Duration::from_secs(5), |ev| {
        matches!(ev, NetEvent::Input(_))
    });

    let telemetry = drain_until(&mut server, Duration::from_secs(5), |ev| {
        matches!(ev, NetEvent::Telemetry(t) if t.path_kind == PathKind::Direct)
    });
    assert!(matches!(
        telemetry,
        NetEvent::Telemetry(t) if t.path_kind == PathKind::Direct
    ));

    server.shutdown();
    client.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn direct_only_client_strips_relays_and_connects_directly() {
    let host = P2pHost::bind().await.expect("bind normal host");
    let ticket = host.ticket();
    let accept_task = tokio::spawn(async move { host.accept().await });

    let mut client = P2pClient::connect_with(
        &ticket,
        NetworkOptions {
            direct_only: true,
            custom_relay_url: None,
        },
    )
    .await
    .expect("direct-only client connects over direct loopback");
    let mut server = accept_task.await.unwrap().expect("host accepts client");

    let telemetry = drain_until(&mut client, Duration::from_secs(5), |ev| {
        matches!(ev, NetEvent::Telemetry(t) if t.path_kind == PathKind::Direct)
    });
    assert!(matches!(
        telemetry,
        NetEvent::Telemetry(t) if t.path_kind == PathKind::Direct
    ));

    server.shutdown();
    client.shutdown();
}
