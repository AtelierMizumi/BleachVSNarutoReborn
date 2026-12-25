use bvn_protocol::{BvnInputMask, ControlMessage, InputDatagram, WireError};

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
        ControlMessage::SessionStart {
            epoch: 2,
            rng_seed: 0xDEAD_BEEF_CAFE_BABE,
            input_delay: 3,
            auto_delay: true,
            tick_rate_hz: 60,
        },
        ControlMessage::SyncChecksum {
            epoch: 2,
            frame: 180,
            digest: 0x0123_4567_89AB_CDEF,
        },
        ControlMessage::ResyncRequest,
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
        history: history_of(&[1, 2, 4, 8]),
        report: Default::default(),
    };

    let encoded = pkt.encode().expect("encode datagram");
    let decoded = InputDatagram::decode(&encoded).expect("decode datagram");
    assert_eq!(decoded, pkt);

    let err = InputDatagram::decode(&[0xFF]).expect_err("corrupt byte must fail");
    assert!(matches!(err, WireError::Decode(_)));
}

/// Pads the given newest-first masks to a full datagram history.
fn history_of(masks: &[u16]) -> [u16; bvn_protocol::INPUT_HISTORY_LEN] {
    let mut out = [0; bvn_protocol::INPUT_HISTORY_LEN];
    out[..masks.len()].copy_from_slice(masks);
    out
}
