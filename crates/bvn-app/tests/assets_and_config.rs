use bvn_app::app::InputState;
use bvn_app::assets;
use bvn_app::config::{AppConfig, HudMode, StreamPreset, StreamResolution};
use bvn_app::overlay::{StreamHealth, StreamStats};
use bvn_net::{NetworkTelemetry, PathKind};
use bvn_protocol::{MAX_INPUT_DELAY, MIN_INPUT_DELAY};
use bvn_runtime::{KeyBindingSet, LogicalKey, RenderQuality};
use tempfile::tempdir;

#[test]
fn discover_swf_precedence_cli_then_assets_then_saved_then_cache() {
    let dir = tempdir().unwrap();
    let cli_swf = dir.path().join("cli.swf");
    let cwd_dir = dir.path().join("cwd");
    let assets_dir = cwd_dir.join("assets");
    let saved_swf = dir.path().join("saved/game.swf");
    let cache_swf = dir.path().join("cache/game.swf");

    std::fs::create_dir_all(&assets_dir).unwrap();
    std::fs::create_dir_all(saved_swf.parent().unwrap()).unwrap();
    std::fs::create_dir_all(cache_swf.parent().unwrap()).unwrap();
    std::fs::write(&cli_swf, b"cli").unwrap();
    std::fs::write(assets_dir.join("game.swf"), b"assets").unwrap();
    std::fs::write(&saved_swf, b"saved").unwrap();
    std::fs::write(&cache_swf, b"cache").unwrap();

    assert_eq!(
        assets::discover_swf_with_roots(
            Some(&cli_swf),
            &cwd_dir,
            Some(&saved_swf),
            Some(&cache_swf),
        ),
        Some(cli_swf.clone())
    );
    assert_eq!(
        assets::discover_swf_with_roots(None, &cwd_dir, Some(&saved_swf), Some(&cache_swf)),
        Some(assets_dir.join("game.swf"))
    );

    std::fs::remove_file(assets_dir.join("game.swf")).unwrap();
    assert_eq!(
        assets::discover_swf_with_roots(None, &cwd_dir, Some(&saved_swf), Some(&cache_swf)),
        Some(saved_swf.clone())
    );

    std::fs::remove_file(&saved_swf).unwrap();
    assert_eq!(
        assets::discover_swf_with_roots(None, &cwd_dir, Some(&saved_swf), Some(&cache_swf)),
        Some(cache_swf)
    );
}

#[test]
fn discover_swf_missing_returns_none() {
    let dir = tempdir().unwrap();
    let missing_saved = dir.path().join("nonexistent-saved/game.swf");
    let missing_cache = dir.path().join("nonexistent/game.swf");
    assert_eq!(
        assets::discover_swf_with_roots(
            None,
            dir.path(),
            Some(&missing_saved),
            Some(&missing_cache),
        ),
        None
    );
}

#[test]
fn app_config_persists_last_swf_path_and_defaults_none_for_legacy_toml() {
    let dir = tempdir().unwrap();
    let cfg_path = dir.path().join("config.toml");

    std::fs::write(&cfg_path, "input_delay = 2\nshow_hud = true\n").unwrap();
    let legacy = AppConfig::load_from(&cfg_path).unwrap();
    assert_eq!(legacy.last_swf_path, None);

    let saved_path = std::path::PathBuf::from("/tmp/bvn/game.swf");
    let cfg = AppConfig {
        last_swf_path: Some(saved_path.clone()),
        ..Default::default()
    };
    cfg.save_to(&cfg_path).unwrap();
    let reloaded = AppConfig::load_from(&cfg_path).unwrap();
    assert_eq!(reloaded.last_swf_path, Some(saved_path));
}

#[test]
fn verify_swf_bytes_checks_magic_size_and_blake3() {
    let expected_hash = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    assert!(assets::validate_swf_download(100, b"FWS", expected_hash, 100, expected_hash).is_ok());
    assert!(assets::validate_swf_download(100, b"CWS", expected_hash, 100, expected_hash).is_ok());
    assert!(assets::validate_swf_download(100, b"ZWS", expected_hash, 100, expected_hash).is_ok());

    assert!(assets::validate_swf_download(100, b"", expected_hash, 100, expected_hash).is_err());
    assert!(assets::validate_swf_download(100, b"PNG", expected_hash, 100, expected_hash).is_err());
    assert!(assets::validate_swf_download(99, b"FWS", expected_hash, 100, expected_hash).is_err());
    assert!(assets::validate_swf_download(100, b"FWS", "wrong", 100, expected_hash).is_err());
}

#[test]
fn app_config_toml_roundtrip_and_delay_clamping() {
    let dir = tempdir().unwrap();
    let cfg_path = dir.path().join("config.toml");

    let mut p1_bindings = KeyBindingSet::default_p1();
    p1_bindings.attack = LogicalKey::Z;
    let cfg = AppConfig {
        input_delay: 99,
        p1_bindings,
        show_hud: false,
        ..Default::default()
    };
    cfg.save_to(&cfg_path).unwrap();

    let loaded = AppConfig::load_from(&cfg_path).unwrap();
    assert_eq!(loaded.input_delay, MAX_INPUT_DELAY);
    assert_eq!(loaded.p1_bindings.attack, LogicalKey::Z);
    assert!(!loaded.show_hud);

    std::fs::write(&cfg_path, "input_delay = 0\nshow_hud = true\n").unwrap();
    let clamped_low = AppConfig::load_from(&cfg_path).unwrap();
    assert_eq!(clamped_low.input_delay, MIN_INPUT_DELAY);
    assert_eq!(clamped_low.render_quality, RenderQuality::High);

    let med_cfg = AppConfig {
        render_quality: RenderQuality::Medium,
        ..Default::default()
    };
    med_cfg.save_to(&cfg_path).unwrap();
    let loaded_med = AppConfig::load_from(&cfg_path).unwrap();
    assert_eq!(loaded_med.render_quality, RenderQuality::Medium);
}

#[test]
fn focus_loss_flushes_active_keys() {
    let mut state = InputState::new(KeyBindingSet::default_p1(), KeyBindingSet::default_p2());
    state.handle_key_event(LogicalKey::W, true);
    state.handle_key_event(LogicalKey::J, true);

    assert!(state.held_keys().contains(&LogicalKey::W));
    assert!(state.held_keys().contains(&LogicalKey::J));

    let released = state.handle_focus_lost();
    assert!(state.held_keys().is_empty());
    assert_eq!(released.len(), 2);
    assert!(released.iter().all(|k| !k.pressed));
}

#[test]
fn app_config_stream_settings_roundtrip_and_legacy_defaults() {
    let dir = tempdir().unwrap();
    let cfg_path = dir.path().join("config.toml");

    std::fs::write(&cfg_path, "input_delay = 2\nshow_hud = true\n").unwrap();
    let legacy = AppConfig::load_from(&cfg_path).unwrap();
    assert_eq!(legacy.stream_resolution, StreamResolution::Standard);
    assert_eq!(legacy.stream_fps, 30);
    assert_eq!(legacy.jpeg_quality, 75);
    assert!(legacy.auto_adaptive_quality);
    assert_eq!(legacy.hud_mode, HudMode::Compact);
    assert_eq!(legacy.active_preset(), StreamPreset::LowLatency);

    let cfg = AppConfig {
        stream_resolution: StreamResolution::FullHd,
        stream_fps: 30,
        jpeg_quality: 98,
        auto_adaptive_quality: false,
        hud_mode: HudMode::Detailed,
        ..Default::default()
    };
    cfg.save_to(&cfg_path).unwrap();
    let reloaded = AppConfig::load_from(&cfg_path).unwrap();
    assert_eq!(reloaded.stream_resolution, StreamResolution::FullHd);
    assert_eq!(reloaded.stream_fps, 30);
    assert_eq!(reloaded.jpeg_quality, 98);
    assert!(!reloaded.auto_adaptive_quality);
    assert_eq!(reloaded.hud_mode, HudMode::Detailed);
    assert_eq!(reloaded.active_preset(), StreamPreset::Custom);

    std::fs::write(
        &cfg_path,
        "jpeg_quality = 120\nstream_fps = 45\n",
    )
    .unwrap();
    let clamped_high = AppConfig::load_from(&cfg_path).unwrap();
    assert_eq!(clamped_high.jpeg_quality, 98);
    assert_eq!(clamped_high.stream_fps, 60);

    std::fs::write(&cfg_path, "stream_fps = 20\n").unwrap();
    let clamped_low = AppConfig::load_from(&cfg_path).unwrap();
    assert_eq!(clamped_low.stream_fps, 30);
}

#[test]
fn stream_health_rating_responds_to_rtt_jitter_loss_and_stall() {
    let active_stream = StreamStats {
        stream_fps: 30.0,
        frames_total: 10,
        ..Default::default()
    };

    let excellent_net = NetworkTelemetry {
        path_kind: PathKind::Direct,
        rtt_ms: 20,
        jitter_ms: 2,
        loss_permille: 0,
        ..Default::default()
    };
    assert_eq!(
        StreamHealth::evaluate(&excellent_net, &active_stream, true),
        StreamHealth::Excellent
    );

    let good_direct = NetworkTelemetry {
        path_kind: PathKind::Direct,
        rtt_ms: 65,
        jitter_ms: 5,
        loss_permille: 0,
        ..Default::default()
    };
    assert_eq!(
        StreamHealth::evaluate(&good_direct, &active_stream, true),
        StreamHealth::Good
    );

    let good_relayed = NetworkTelemetry {
        path_kind: PathKind::Relayed,
        rtt_ms: 40,
        jitter_ms: 4,
        loss_permille: 0,
        ..Default::default()
    };
    assert_eq!(
        StreamHealth::evaluate(&good_relayed, &active_stream, true),
        StreamHealth::Good
    );

    let fair_net = NetworkTelemetry {
        path_kind: PathKind::Direct,
        rtt_ms: 120,
        jitter_ms: 5,
        loss_permille: 0,
        ..Default::default()
    };
    assert_eq!(
        StreamHealth::evaluate(&fair_net, &active_stream, true),
        StreamHealth::Fair
    );

    let poor_rtt = NetworkTelemetry {
        path_kind: PathKind::Direct,
        rtt_ms: 200,
        ..Default::default()
    };
    assert_eq!(
        StreamHealth::evaluate(&poor_rtt, &active_stream, true),
        StreamHealth::Poor
    );

    let poor_loss = NetworkTelemetry {
        path_kind: PathKind::Direct,
        rtt_ms: 20,
        loss_permille: 50,
        ..Default::default()
    };
    assert_eq!(
        StreamHealth::evaluate(&poor_loss, &active_stream, true),
        StreamHealth::Poor
    );

    let stalled_stream = StreamStats {
        frames_total: 10,
        stall_ms: 1500,
        ..Default::default()
    };
    assert_eq!(
        StreamHealth::evaluate(&excellent_net, &stalled_stream, true),
        StreamHealth::Poor
    );
}

#[test]
fn stream_presets_and_adaptive_quality_controller() {
    use bvn_app::app::AdaptiveQualityController;

    let mut cfg = AppConfig::default();
    cfg.apply_preset(StreamPreset::CrispLan);
    assert_eq!(cfg.stream_resolution, StreamResolution::Hd);
    assert_eq!(cfg.stream_fps, 60);
    assert_eq!(cfg.jpeg_quality, 90);
    assert_eq!(cfg.active_preset(), StreamPreset::CrispLan);

    cfg.apply_preset(StreamPreset::Balanced);
    assert_eq!(cfg.stream_resolution, StreamResolution::Standard);
    assert_eq!(cfg.stream_fps, 60);
    assert_eq!(cfg.jpeg_quality, 82);
    assert_eq!(cfg.active_preset(), StreamPreset::Balanced);

    cfg.apply_preset(StreamPreset::LowLatency);
    assert_eq!(cfg.stream_resolution, StreamResolution::Standard);
    assert_eq!(cfg.stream_fps, 30);
    assert_eq!(cfg.jpeg_quality, 75);
    assert_eq!(cfg.active_preset(), StreamPreset::LowLatency);

    let mut adaptive = AdaptiveQualityController::new(82);
    let congested = NetworkTelemetry {
        path_kind: PathKind::Direct,
        rtt_ms: 135,
        loss_permille: 25,
        ..Default::default()
    };
    let q1 = adaptive.update(82, true, &congested, 2, 1000);
    assert_eq!(q1, 74);
    // Cooldown prevents thrashing on consecutive ticks.
    assert_eq!(adaptive.update(82, true, &congested, 2, 1200), 74);
    // Floors cleanly at 52%.
    let mut now = 2500u64;
    for _ in 0..8 {
        adaptive.update(82, true, &congested, 3, now);
        now += 1100;
    }
    assert_eq!(adaptive.effective_quality(), 52);

    // Recovers slowly after 3s of clean link.
    let healthy = NetworkTelemetry {
        path_kind: PathKind::Direct,
        rtt_ms: 20,
        loss_permille: 0,
        ..Default::default()
    };
    let q_rec = adaptive.update(82, true, &healthy, 0, now + 100);
    assert_eq!(q_rec, 52);
    let q_up = adaptive.update(82, true, &healthy, 0, now + 3200);
    assert_eq!(q_up, 56);

    // Disabled adaptive mode returns user base quality immediately.
    assert_eq!(adaptive.update(82, false, &congested, 5, now + 4000), 82);
}
