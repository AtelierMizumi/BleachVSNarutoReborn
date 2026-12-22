use std::collections::BTreeSet;
use std::path::PathBuf;

use bvn_protocol::BvnInputMask;
use bvn_runtime::ruffle_backend::RuffleRuntime;
use bvn_runtime::stream_codec::{
    chroma_label_for_quality, decode_jpeg_rgba, encode_rgba_jpeg, encode_rgba_jpeg_into,
};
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

#[test]
fn jpeg_chroma_tiers_roundtrip_and_high_quality_preserves_edges() {
    assert_eq!(chroma_label_for_quality(95), "4:4:4");
    assert_eq!(chroma_label_for_quality(90), "4:4:4");
    assert_eq!(chroma_label_for_quality(82), "4:2:2");
    assert_eq!(chroma_label_for_quality(75), "4:2:2");
    assert_eq!(chroma_label_for_quality(65), "4:2:0");

    let (w, h) = (64u16, 64u16);
    let mut rgba = vec![0u8; w as usize * h as usize * 4];
    for y in 0..h as usize {
        for x in 0..w as usize {
            let idx = (y * w as usize + x) * 4;
            if x % 2 == 0 {
                rgba[idx] = 255;
            } else {
                rgba[idx + 2] = 255;
            }
            rgba[idx + 3] = 255;
        }
    }

    let j95 = encode_rgba_jpeg(&rgba, w, h, 95).unwrap();
    let j82 = encode_rgba_jpeg(&rgba, w, h, 82).unwrap();
    let j65 = encode_rgba_jpeg(&rgba, w, h, 65).unwrap();

    let mean_err = |jpeg: &[u8]| -> f64 {
        let (dec, dw, dh) = decode_jpeg_rgba(jpeg).unwrap();
        assert_eq!((dw, dh), (w, h));
        dec.as_chunks::<4>()
            .0
            .iter()
            .zip(rgba.as_chunks::<4>().0.iter())
            .map(|(a, b)| {
                (a[0] as f64 - b[0] as f64).abs()
                    + (a[1] as f64 - b[1] as f64).abs()
                    + (a[2] as f64 - b[2] as f64).abs()
            })
            .sum::<f64>()
            / (w as f64 * h as f64)
    };

    let err95 = mean_err(&j95);
    let _err82 = mean_err(&j82);
    let err65 = mean_err(&j65);
    assert!(
        err95 < err65,
        "4:4:4 quality 95 error ({err95:.2}) should be strictly smaller than 4:2:0 quality 65 ({err65:.2})"
    );
}

#[test]
fn encode_rgba_jpeg_into_reuses_buffer_and_matches_allocating_encoder() {
    let (w, h) = (32u16, 32u16);
    let rgba = vec![120u8; w as usize * h as usize * 4];
    let expected = encode_rgba_jpeg(&rgba, w, h, 75).unwrap();
    let mut reused = Vec::with_capacity(4096);
    reused.extend_from_slice(b"stale-prefix");
    encode_rgba_jpeg_into(&rgba, w, h, 75, &mut reused).unwrap();
    assert_eq!(reused, expected);
}
