//! Plays an online match without a window, for testing the whole path with the real game.
//!
//! `netplay_probe host|guest <game.swf> <ticket file> [--seconds N] [--delay N] [--data DIR]`
//!
//! Start one of each; they meet through the ticket file. Both press pseudo-random keys and exit
//! with status 0 only if the match stayed in sync for the whole time. `BVN_NET_SIM=delay,jitter,loss,gap,period`
//! (one way, in ms and percent) degrades the connection; see `bvn_net::Impairment`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bvn_app::config::AppConfig;
use bvn_app::online::OnlineController;
use bvn_app::overlay::{OverlayAction, OverlayPhase};
use bvn_protocol::BvnInputMask;
use bvn_runtime::RuffleRuntime;
use ruffle_render_wgpu::backend::{create_wgpu_instance, request_adapter_and_device};
use ruffle_render_wgpu::descriptors::Descriptors;

const TICK: Duration = Duration::from_nanos(16_666_667);

fn main() {
    // Test runs must not disturb whoever is using the computer.
    bvn_runtime::sync_audio::set_muted(std::env::var_os("BVN_SOUND").is_none());
    let filter = std::env::var("RUST_LOG").unwrap_or_else(|_| "bvn_app=info,bvn_net=warn".into());
    tracing_subscriber::fmt().with_env_filter(filter).with_ansi(false).init();
    let args: Vec<String> = std::env::args().collect();
    let option = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1));
    let hosting = args[1] == "host";
    let swf = PathBuf::from(&args[2]);
    let ticket_file = Path::new(&args[3]);
    let seconds: u64 = option("--seconds").map_or(60, |s| s.parse().unwrap());

    let tokio = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let instance =
        create_wgpu_instance(wgpu::Backends::all(), wgpu::BackendOptions::default(), None);
    let (adapter, device, queue) = tokio
        .block_on(request_adapter_and_device(
            wgpu::Backends::all(),
            &instance,
            None,
            wgpu::PowerPreference::HighPerformance,
        ))
        .expect("no GPU adapter");
    let descriptors = Arc::new(Descriptors::new(instance, adapter, device, queue));
    let runtime = RuffleRuntime::new_wgpu(descriptors, 800, 600, None).unwrap();

    let mut config = AppConfig::default();
    if let Some(delay) = option("--delay") {
        config.auto_delay = false;
        config.input_delay = delay.parse().unwrap();
    }
    let mut game = OnlineController::new(tokio.handle().clone(), runtime, None, config);
    let data_dir = option("--data").map_or_else(std::env::temp_dir, PathBuf::from);
    game.set_data_dir(&data_dir);
    game.load_swf(&swf);

    if hosting {
        let _ = std::fs::remove_file(ticket_file);
        game.handle_action(OverlayAction::HostRoom);
    } else {
        while !ticket_file.exists() {
            std::thread::sleep(Duration::from_millis(100));
        }
        std::thread::sleep(Duration::from_millis(100));
        game.handle_action(OverlayAction::JoinRoom(std::fs::read_to_string(ticket_file).unwrap()));
    }

    let start = Instant::now();
    let mut next_tick = start;
    let mut published = false;
    let mut playing_since: Option<Instant> = None;
    let (mut frames, mut stalls, mut longest_stall, mut late) = (0u32, 0u32, 0u32, 0u32);
    let mut stall = 0u32;
    let (mut pauses, mut delay_sum) = (0u32, 0u64);
    let mut dice = if hosting { 0x1234_5678u32 } else { 0x8765_4321 };
    let mut held = BvnInputMask::empty();
    loop {
        if hosting
            && !published
            && let OverlayPhase::WaitingForGuest { ticket } = &game.state().phase
        {
            std::fs::write(ticket_file, ticket).unwrap();
            published = true;
        }
        if frames % 10 == 0 {
            dice ^= dice << 13;
            dice ^= dice >> 17;
            dice ^= dice << 5;
            held = BvnInputMask::from_bits_truncate((dice & (dice >> 12) & 0x3FF) as u16);
            // The character select screens need clean presses of the attack key.
            if frames < 900 {
                held = if frames % 80 < 10 { BvnInputMask::ATTACK } else { BvnInputMask::empty() };
            }
        }
        let advanced = game.step(held, start.elapsed().as_millis() as u64);
        if advanced {
            game.runtime_mut().render_frame();
        }
        if game.state().phase == OverlayPhase::Playing {
            let since = *playing_since.get_or_insert_with(Instant::now);
            if advanced {
                frames += 1;
                delay_sum += u64::from(game.state().input_delay);
                stall = 0;
            } else {
                stalls += 1;
                stall += 1;
                pauses += u32::from(stall == 1 && frames > 600);
                longest_stall = longest_stall.max(stall);
            }
            if since.elapsed() >= Duration::from_secs(seconds) {
                break;
            }
        }
        if let Some(notice) = &game.state().notice {
            eprintln!("{} FAILED after {frames} frames: {notice:?}", args[1]);
            std::process::exit(1);
        }
        if start.elapsed() > Duration::from_secs(seconds + 90) {
            eprintln!("{} FAILED: never finished, phase {:?}", args[1], game.state().phase);
            std::process::exit(1);
        }
        next_tick += game.tick_duration();
        match next_tick.checked_duration_since(Instant::now()) {
            Some(wait) => std::thread::sleep(wait),
            None => {
                late += 1;
                next_tick = Instant::now();
            }
        }
    }
    println!(
        "{} OK: {frames} frames in {seconds}s, {:?}, mean delay {:.2}, ping {} ms, {pauses} pauses, waited {stalls} ticks (longest {longest_stall}), late {late}",
        args[1],
        game.state().telemetry.path_kind,
        delay_sum as f64 / f64::from(frames.max(1)),
        game.state().telemetry.rtt_ms,
    );
    // Let the peer reach its own end before the connection drops.
    let grace = Instant::now();
    while grace.elapsed() < Duration::from_millis(500) {
        game.step(held, start.elapsed().as_millis() as u64);
        std::thread::sleep(TICK);
    }
}
