use bvn_app::assets;
use bvn_app::config::AppConfig;
use bvn_app::input::InputState;
use bvn_protocol::{BvnInputMask, MAX_INPUT_DELAY, MIN_INPUT_DELAY};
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
fn app_config_persists_network_options_and_normalizes_custom_relay() {
    let dir = tempdir().unwrap();
    let cfg_path = dir.path().join("config.toml");

    // Legacy TOML without network fields keeps safe defaults.
    std::fs::write(&cfg_path, "input_delay = 3\n").unwrap();
    let legacy = AppConfig::load_from(&cfg_path).unwrap();
    assert!(!legacy.direct_only);
    assert_eq!(legacy.custom_relay_url, None);

    let cfg = AppConfig {
        direct_only: true,
        custom_relay_url: Some("  https://relay.example.com  ".into()),
        ..Default::default()
    };
    cfg.save_to(&cfg_path).unwrap();
    let loaded = AppConfig::load_from(&cfg_path).unwrap();
    assert!(loaded.direct_only);
    assert_eq!(
        loaded.custom_relay_url.as_deref(),
        Some("https://relay.example.com")
    );

    let blank_relay = AppConfig {
        custom_relay_url: Some("   ".into()),
        ..Default::default()
    };
    blank_relay.save_to(&cfg_path).unwrap();
    let loaded_blank = AppConfig::load_from(&cfg_path).unwrap();
    assert_eq!(loaded_blank.custom_relay_url, None);
}

#[test]
fn focus_loss_flushes_active_keys() {
    let mut state = InputState::new(KeyBindingSet::default_p1(), KeyBindingSet::default_p2());
    state.handle_key_event(LogicalKey::W, true);
    state.handle_key_event(LogicalKey::J, true);

    assert!(state.held_keys().contains(&LogicalKey::W));
    assert!(state.held_keys().contains(&LogicalKey::J));

    assert_ne!(state.p1_mask(), BvnInputMask::empty());

    state.release_all();
    assert!(state.held_keys().is_empty());
    assert_eq!(state.p1_mask(), BvnInputMask::empty());
}
