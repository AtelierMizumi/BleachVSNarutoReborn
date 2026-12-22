use bvn_protocol::{
    AudioChunkPacket, BvnInputMask, ControlMessage, GUEST_INPUT_HISTORY_LEN, GuestInputDatagram,
    InputDatagram, PROTOCOL_VERSION, VideoFramePacket, WireError,
};

#[test]
fn input_mask_bitflags_set_clear_and_truncate() {
    let all_flags = [
        BvnInputMask::UP,
        BvnInputMask::DOWN,
        BvnInputMask::LEFT,
        BvnInputMask::RIGHT,
        BvnInputMask::ATTACK,
        BvnInputMask::JUMP,
        BvnInputMask::DASH,
        BvnInputMask::SKILL,
        BvnInputMask::ULTIMATE,
        BvnInputMask::ASSIST,
        BvnInputMask::START,
        BvnInputMask::BACK,
    ];

    let mut mask = BvnInputMask::empty();
    assert_eq!(mask.bits(), 0);

    for (idx, flag) in all_flags.iter().enumerate() {
        assert!(!mask.contains(*flag));
        mask.set(*flag, true);
        assert!(mask.contains(*flag), "flag {idx} should be set");
    }
    assert_eq!(mask.bits(), 0x0FFF);

    mask.set(BvnInputMask::ATTACK, false);
    assert!(!mask.contains(BvnInputMask::ATTACK));
    assert!(mask.contains(BvnInputMask::JUMP));

    let truncated = BvnInputMask::from_bits_truncate(0xFFFF);
    assert_eq!(truncated.bits(), 0x0FFF);
}

#[test]
fn control_message_postcard_roundtrip() {
    let variants = vec![
        ControlMessage::Hello {
            protocol_version: 1,
            swf_blake3: Some([0xAB; 32]),
        },
        ControlMessage::Hello {
            protocol_version: 1,
            swf_blake3: None,
        },
        ControlMessage::SwfOffer {
            size: 69_431_196,
            blake3: [0x11; 32],
        },
        ControlMessage::SwfRequest,
        ControlMessage::SwfAccept,
        ControlMessage::SessionStart {
            epoch: 2,
            rng_seed: 0xDEAD_BEEF_CAFE_BABE,
            input_delay: 3,
            tick_rate_hz: 60,
        },
        ControlMessage::SyncChecksum {
            epoch: 2,
            frame: 180,
            digest: 0x0123_4567_89AB_CDEF,
        },
        ControlMessage::ResyncRequest,
        ControlMessage::StreamHello {
            protocol_version: 1,
            width: 800,
            height: 600,
            fps: 30,
            jpeg_quality: 82,
        },
        ControlMessage::StreamReady,
        ControlMessage::Disconnect {
            reason: "opponent left".to_string(),
        },
    ];

    for msg in variants {
        let encoded = msg.encode().expect("encode should succeed");
        let decoded = ControlMessage::decode(&encoded).expect("decode should succeed");
        assert_eq!(decoded, msg);
    }
}

#[test]
fn input_datagram_roundtrip_and_corrupt_bytes() {
    let pkt = InputDatagram {
        epoch: 1,
        latest_frame: 42,
        history: [1, 2, 4, 8],
    };

    let encoded = pkt.encode().expect("encode datagram");
    let decoded = InputDatagram::decode(&encoded).expect("decode datagram");
    assert_eq!(decoded, pkt);

    let err = InputDatagram::decode(&[0xFF]).expect_err("corrupt byte must fail");
    assert!(matches!(err, WireError::Decode(_)));
}

#[test]
fn host_stream_packets_roundtrip() {
    assert_eq!(PROTOCOL_VERSION, 2);
    let guest_in = GuestInputDatagram::new(
        123,
        BvnInputMask::ATTACK.bits() | BvnInputMask::RIGHT.bits(),
        [BvnInputMask::RIGHT.bits(), BvnInputMask::JUMP.bits(), 0, 0],
    );
    let dec_in = GuestInputDatagram::decode(&guest_in.encode().unwrap()).unwrap();
    assert_eq!(dec_in, guest_in);
    assert_eq!(GUEST_INPUT_HISTORY_LEN, 4);

    // Gap of 3 frames (prev=10, curr=13 -> missed 12, 11): recovers transient action presses
    // from history without injecting stale movement directions.
    let gap_pkt = GuestInputDatagram::new(
        13,
        0,
        [
            BvnInputMask::ATTACK.bits() | BvnInputMask::LEFT.bits(),
            BvnInputMask::SKILL.bits(),
            BvnInputMask::ULTIMATE.bits(), // outside gap of 2 missed packets (seq 12, 11)
            0,
        ],
    );
    let recovered = gap_pkt.missed_action_bits_since(10);
    assert!(recovered.contains(BvnInputMask::ATTACK));
    assert!(recovered.contains(BvnInputMask::SKILL));
    assert!(!recovered.contains(BvnInputMask::LEFT));
    assert!(!recovered.contains(BvnInputMask::ULTIMATE));
    // Sequential packet has zero gap recovery.
    assert_eq!(gap_pkt.missed_action_bits_since(12), BvnInputMask::empty());
    // Out-of-order/stale packet recovers nothing.
    assert_eq!(gap_pkt.missed_action_bits_since(13), BvnInputMask::empty());
    assert_eq!(gap_pkt.missed_action_bits_since(20), BvnInputMask::empty());

    let video = VideoFramePacket {
        seq: 45,
        width: 800,
        height: 600,
        jpeg: vec![0xFF, 0xD8, 0xFF, 0xD9],
    };
    let dec_vid = VideoFramePacket::decode(&video.encode().unwrap()).unwrap();
    assert_eq!(dec_vid, video);

    let audio = AudioChunkPacket {
        seq: 77,
        sample_rate: 48_000,
        channels: 2,
        pcm_i16_le: vec![0, 1, 2, 3, 4, 5, 6, 7],
    };
    let dec_aud = AudioChunkPacket::decode(&audio.encode().unwrap()).unwrap();
    assert_eq!(dec_aud, audio);
}
