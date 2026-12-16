use std::collections::BTreeSet;
use std::path::PathBuf;

use bvn_protocol::BvnInputMask;
use bvn_runtime::ruffle_backend::RuffleRuntime;
use bvn_runtime::stream_codec::{decode_jpeg_rgba, encode_rgba_jpeg};
use bvn_runtime::{GameRuntime, RenderQuality, RuntimeMode};

#[test]
fn game_swf_boots_and_animates_actively() {
    if std::env::var("BVN_SKIP_SWF_TEST").as_deref() == Ok("1") {
        eprintln!("Skipping game_swf_boots_and_animates_actively because BVN_SKIP_SWF_TEST=1");
        return;
    }

    let swf_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/game.swf");
    let swf_bytes = std::fs::read(&swf_path).unwrap_or_else(|e| {
        panic!(
            "missing {} ({e}); run `bash scripts/fetch-swf.sh` first",
            swf_path.display()
        )
    });
    assert_eq!(swf_bytes.len(), 69_431_196);

    let mut rt = RuffleRuntime::new_headless(800, 600);
    rt.load_swf(&swf_bytes, RuntimeMode::Offline)
        .expect("rt load_swf");

    assert!(
        rt.player().unwrap().lock().unwrap().is_playing(),
        "Ruffle player must be playing immediately after load_swf (autoplay=true)"
    );

    let mut distinct_raw_frames = BTreeSet::new();
    for frame in 1..=120u32 {
        let mut p1 = BvnInputMask::empty();
        if (20..30).contains(&frame) || (60..70).contains(&frame) {
            p1.set(BvnInputMask::START, true);
        }
        rt.apply_player_inputs(p1, BvnInputMask::empty());
        rt.tick_fixed();

        if frame % 15 == 0 {
            let raw = rt.raw_frame_digest();
            assert_ne!(raw, 0, "rendered frame digest should be non-zero at frame {frame}");
            distinct_raw_frames.insert(raw);
        }
    }

    assert!(
        distinct_raw_frames.len() >= 2,
        "SWF appears frozen on a single frame ({} distinct raw frames)",
        distinct_raw_frames.len()
    );
}

#[test]
fn jpeg_rgba_roundtrip_800x600() {
    let w = 800u16;
    let h = 600u16;
    let mut rgba = vec![0u8; w as usize * h as usize * 4];
    for y in 0..h as usize {
        for x in 0..w as usize {
            let idx = (y * w as usize + x) * 4;
            rgba[idx] = (x % 256) as u8;
            rgba[idx + 1] = (y % 256) as u8;
            rgba[idx + 2] = 128;
            rgba[idx + 3] = 255;
        }
    }

    let jpeg = encode_rgba_jpeg(&rgba, w, h, 82).expect("encode jpeg");
    assert!(!jpeg.is_empty());
    assert!(jpeg.len() < 200_000, "unexpected large jpeg size: {}", jpeg.len());

    let (decoded, dw, dh) = decode_jpeg_rgba(&jpeg).expect("decode jpeg");
    assert_eq!((dw, dh), (w, h));
    assert_eq!(decoded.len(), rgba.len());
}

#[test]
fn render_frame_gates_on_needs_render_and_quality_updates() {
    if std::env::var("BVN_SKIP_SWF_TEST").as_deref() == Ok("1") {
        eprintln!(
            "Skipping render_frame_gates_on_needs_render_and_quality_updates because BVN_SKIP_SWF_TEST=1"
        );
        return;
    }

    let swf_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/game.swf");
    let swf_bytes = std::fs::read(&swf_path).expect("assets/game.swf present");

    let mut rt = RuffleRuntime::new_headless(800, 600);
    rt.set_quality(RenderQuality::Low);
    rt.load_swf(&swf_bytes, RuntimeMode::Offline)
        .expect("rt load_swf");

    assert_eq!(
        rt.player().unwrap().lock().unwrap().quality(),
        ruffle_render::quality::StageQuality::Low
    );

    // First render_frame() after load always renders at least once.
    assert!(rt.render_frame());
    // Immediate repeat without a SWF frame must be skipped.
    assert!(!rt.render_frame());

    // Changing quality on a live player updates StageQuality immediately.
    rt.set_quality(RenderQuality::Medium);
    assert_eq!(
        rt.player().unwrap().lock().unwrap().quality(),
        ruffle_render::quality::StageQuality::Medium
    );
}
