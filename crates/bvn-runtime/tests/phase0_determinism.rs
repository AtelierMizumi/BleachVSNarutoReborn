use std::path::PathBuf;

use bvn_protocol::BvnInputMask;
use bvn_runtime::ruffle_backend::RuffleRuntime;
use bvn_runtime::{GameRuntime, RuntimeMode};

#[test]
fn phase0_determinism_gate_600_frames() {
    if std::env::var("BVN_SKIP_SWF_TEST").as_deref() == Ok("1") {
        eprintln!("Skipping phase0_determinism_gate_600_frames because BVN_SKIP_SWF_TEST=1");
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

    let seed = 0xDEAD_BEEF_CAFE_BABEu64;
    let mut rt_a = RuffleRuntime::new_headless(800, 600);
    let mut rt_b = RuffleRuntime::new_headless(800, 600);

    rt_a.load_swf(&swf_bytes, RuntimeMode::Online { rng_seed: seed })
        .expect("rt_a load_swf");
    rt_b.load_swf(&swf_bytes, RuntimeMode::Online { rng_seed: seed })
        .expect("rt_b load_swf");

    for frame in 1..=600u32 {
        let mut p1 = BvnInputMask::empty();
        let mut p2 = BvnInputMask::empty();

        // Scripted navigation & combat-like inputs across 600 frames
        if (60..70).contains(&frame) || (180..190).contains(&frame) {
            p1.set(BvnInputMask::START, true);
        }
        if (120..135).contains(&frame) {
            p1.set(BvnInputMask::ATTACK, true);
        }
        if (240..300).contains(&frame) {
            p1.set(BvnInputMask::RIGHT, true);
            p2.set(BvnInputMask::LEFT, true);
        }
        if (310..330).contains(&frame) {
            p1.set(BvnInputMask::SKILL, true);
            p2.set(BvnInputMask::JUMP, true);
        }

        rt_a.apply_player_inputs(p1, p2);
        rt_b.apply_player_inputs(p1, p2);

        rt_a.tick_fixed();
        rt_b.tick_fixed();

        if frame % 60 == 0 {
            let da = rt_a.state_digest();
            let db = rt_b.state_digest();
            eprintln!("checkpoint frame {frame}: digest_a={da:#018x}, digest_b={db:#018x}");
            assert_ne!(da, 0, "state_digest should be non-zero at frame {frame}");
            assert_eq!(da, db, "determinism divergence at frame {frame}");
        }
    }
}
