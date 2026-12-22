use std::time::{Duration, Instant};

use bvn_net::{
    NetCommand, NetError, NetEvent, P2pClient, P2pHost, PeerSession, build_dns_resolver, transfer,
    validate_ticket,
};
use bvn_protocol::{
    AudioChunkPacket, BvnInputMask, ControlMessage, GuestInputDatagram, InputDatagram,
    VideoFramePacket,
};
use tempfile::tempdir;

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
            tick_rate_hz: 60,
        })
    ));

    for frame in 0..100u32 {
        client
            .try_send(NetCommand::SendInput(InputDatagram {
                epoch: 1,
                latest_frame: frame,
                history: [frame as u16, 0, 0, 0],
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
async fn chunked_swf_transfer_verifies_blake3() {
    let dir = tempdir().unwrap();
    let src_path = dir.path().join("src.swf");
    let dst_path = dir.path().join("dst.swf");

    let payload: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(&src_path, &payload).unwrap();
    let (expected_hash, expected_size) = transfer::compute_file_blake3(&src_path).unwrap();
    assert_eq!(expected_size, 200_000);

    let host = P2pHost::bind().await.unwrap();
    let ticket = host.ticket();
    let accept_task = tokio::spawn(async move { host.accept().await });
    let mut client = P2pClient::connect(&ticket).await.unwrap();
    let mut server = accept_task.await.unwrap().unwrap();

    client
        .try_send(NetCommand::AcceptSwfTransfer {
            dest_path: dst_path.clone(),
            expected_size,
            expected_blake3: expected_hash,
        })
        .unwrap();
    server.try_send(NetCommand::SendSwfFile(src_path)).unwrap();

    let ev = drain_until(&mut client, Duration::from_secs(10), |ev| {
        matches!(ev, NetEvent::SwfReady { .. } | NetEvent::SwfTransferFailed(_))
    });
    assert!(matches!(
        ev,
        NetEvent::SwfReady { blake3, .. } if blake3 == expected_hash
    ));
    assert_eq!(std::fs::read(&dst_path).unwrap(), payload);

    server.shutdown();
    client.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reject_corrupted_swf_transfer_without_caching() {
    let dir = tempdir().unwrap();
    let src_path = dir.path().join("src.swf");
    let dst_path = dir.path().join("bad.swf");

    let payload = vec![0x5Au8; 100_000];
    std::fs::write(&src_path, &payload).unwrap();
    let (mut bad_hash, expected_size) = transfer::compute_file_blake3(&src_path).unwrap();
    bad_hash[0] ^= 0xFF;

    let host = P2pHost::bind().await.unwrap();
    let ticket = host.ticket();
    let accept_task = tokio::spawn(async move { host.accept().await });
    let mut client = P2pClient::connect(&ticket).await.unwrap();
    let mut server = accept_task.await.unwrap().unwrap();

    client
        .try_send(NetCommand::AcceptSwfTransfer {
            dest_path: dst_path.clone(),
            expected_size,
            expected_blake3: bad_hash,
        })
        .unwrap();
    server.try_send(NetCommand::SendSwfFile(src_path)).unwrap();

    let ev = drain_until(&mut client, Duration::from_secs(10), |ev| {
        matches!(ev, NetEvent::SwfReady { .. } | NetEvent::SwfTransferFailed(_))
    });
    assert!(matches!(ev, NetEvent::SwfTransferFailed(_)));
    assert!(!dst_path.exists());
    assert!(!dst_path.with_extension("swf.part").exists());

    server.shutdown();
    client.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn large_chunked_swf_transfer_does_not_drop_ready_event() {
    let dir = tempdir().unwrap();
    let src_path = dir.path().join("big.swf");
    let dst_path = dir.path().join("big_dst.swf");

    let payload: Vec<u8> = (0..8_000_000u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(&src_path, &payload).unwrap();
    let (expected_hash, expected_size) = transfer::compute_file_blake3(&src_path).unwrap();

    let host = P2pHost::bind().await.unwrap();
    let ticket = host.ticket();
    let accept_task = tokio::spawn(async move { host.accept().await });
    let mut client = P2pClient::connect(&ticket).await.unwrap();
    let mut server = accept_task.await.unwrap().unwrap();

    client
        .try_send(NetCommand::AcceptSwfTransfer {
            dest_path: dst_path.clone(),
            expected_size,
            expected_blake3: expected_hash,
        })
        .unwrap();
    server.try_send(NetCommand::SendSwfFile(src_path)).unwrap();

    let ev = drain_until(&mut client, Duration::from_secs(15), |ev| {
        matches!(ev, NetEvent::SwfReady { .. } | NetEvent::SwfTransferFailed(_))
    });
    assert!(matches!(
        ev,
        NetEvent::SwfReady { blake3, .. } if blake3 == expected_hash
    ));

    server.shutdown();
    client.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn host_stream_video_audio_and_guest_input_over_iroh() {
    let host = P2pHost::bind().await.expect("bind host");
    let ticket = host.ticket();

    let accept_task = tokio::spawn(async move { host.accept().await });
    let mut client = P2pClient::connect(&ticket).await.expect("client connect");
    let mut server = accept_task.await.expect("join").expect("host accept");

    server
        .try_send(NetCommand::SendControl(ControlMessage::StreamHello {
            protocol_version: 1,
            width: 800,
            height: 600,
            fps: 30,
            jpeg_quality: 82,
        }))
        .unwrap();

    let hello = drain_until(&mut client, Duration::from_secs(5), |ev| {
        matches!(ev, NetEvent::Control(ControlMessage::StreamHello { .. }))
    });
    assert!(matches!(
        hello,
        NetEvent::Control(ControlMessage::StreamHello {
            width: 800,
            height: 600,
            fps: 30,
            ..
        })
    ));

    for seq in 0..4u32 {
        server
            .try_send(NetCommand::SendVideoFrame(VideoFramePacket {
                seq,
                width: 800,
                height: 600,
                jpeg: vec![0xFF, 0xD8, seq as u8, 0xFF, 0xD9],
            }))
            .unwrap();
        server
            .try_send(NetCommand::SendAudioChunk(AudioChunkPacket {
                seq,
                sample_rate: 48_000,
                channels: 2,
                pcm_i16_le: vec![1, 2, 3, 4],
            }))
            .unwrap();
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    for seq in 0..10u32 {
        client
            .try_send(NetCommand::SendGuestInput(GuestInputDatagram::new(
                seq,
                BvnInputMask::ATTACK.bits(),
                [0; 4],
            )))
            .unwrap();
    }

    let mut got_videos = 0u32;
    let mut got_audios = 0u32;
    let mut got_inputs = 0u32;
    let deadline = Instant::now() + Duration::from_secs(5);
    while (got_videos < 4 || got_audios < 4 || got_inputs < 10) && Instant::now() < deadline {
        while client.try_recv_video().is_some() {
            got_videos += 1;
        }
        while client.try_recv_audio().is_some() {
            got_audios += 1;
        }
        while let Some(ev) = server.try_recv() {
            if matches!(ev, NetEvent::GuestInput(_)) {
                got_inputs += 1;
            }
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    assert_eq!(got_videos, 4);
    assert_eq!(got_audios, 4);
    assert_eq!(got_inputs, 10);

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
