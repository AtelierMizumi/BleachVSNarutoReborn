//! Replays an input script against `game.swf` and prints a state digest every 60 ticks.
//!
//! `sync_probe <game.swf> <script> [--ticks N] [--lag] [--flip TICK] [--shots DIR] [--every N]
//! [--dump TICK,FILE] [--size WxH] [--sound]`
//!
//! Two runs of the same script must print identical digests on any machine. `--lag` stalls and
//! skips rendering at random to imitate a slow peer; `--flip` changes P2's input for 40 ticks and
//! must make the digests diverge, proving that the comparison can fail.
//!
//! Script lines: `<from> <to> <p1 keys> <p2 keys>` (keys from `WSADJKLUIO`, `E`
//! start, `X` back, `-` for none), `seed <n>`,
//! `random <from>` for pseudo-random play from that tick, `shot <tick>...` for screenshots.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bvn_protocol::BvnInputMask as Mask;
use bvn_runtime::ruffle_backend::RuffleRuntime;
use bvn_runtime::{GameRuntime, RuntimeMode};
use ruffle_render_wgpu::backend::{create_wgpu_instance, request_adapter_and_device};
use ruffle_render_wgpu::descriptors::Descriptors;
use ruffle_render_wgpu::wgpu;

fn mask(keys: &str) -> Mask {
    let mut mask = Mask::empty();
    for key in keys.chars() {
        let bit = match key {
            'W' => Mask::UP,
            'S' => Mask::DOWN,
            'A' => Mask::LEFT,
            'D' => Mask::RIGHT,
            'J' => Mask::ATTACK,
            'K' => Mask::JUMP,
            'L' => Mask::DASH,
            'U' => Mask::SKILL,
            'I' => Mask::ULTIMATE,
            'O' => Mask::ASSIST,
            'E' => Mask::START,
            'X' => Mask::BACK,
            _ => continue,
        };
        mask.set(bit, true);
    }
    mask
}

fn random_mask(tick: u32, salt: u32) -> Mask {
    const KEYS: [Mask; 9] = [
        Mask::LEFT, Mask::RIGHT, Mask::DOWN, Mask::ATTACK, Mask::JUMP, Mask::DASH, Mask::SKILL,
        Mask::ULTIMATE, Mask::ASSIST,
    ];
    let mut x = (tick / 12).wrapping_mul(2_654_435_761) ^ salt;
    x ^= x >> 15;
    x = x.wrapping_mul(2_246_822_519);
    x ^= x >> 13;
    let mut out = Mask::empty();
    for (i, key) in KEYS.into_iter().enumerate() {
        if (x >> i) & 1 == 1 && (x >> (i + 9)) & 1 == 1 {
            out.set(key, true);
        }
    }
    out
}

fn or(a: Mask, b: Mask) -> Mask {
    Mask::from_bits_truncate(a.bits() | b.bits())
}

#[derive(Default)]
struct Script {
    holds: Vec<(u32, u32, Mask, Mask)>,
    random_from: Option<u32>,
    shots: Vec<u32>,
    seed: Option<u64>,
}

impl Script {
    fn parse(path: &Path) -> Self {
        let text = std::fs::read_to_string(path).expect("read script");
        let mut script = Self::default();
        for line in text.lines() {
            let words: Vec<&str> = line.split_whitespace().collect();
            let num = |i: usize| words[i].parse::<u32>().expect("tick number");
            match words.first() {
                None | Some(&"#") => {}
                Some(&"seed") => script.seed = Some(words[1].parse().expect("seed")),
                Some(&"shot") => script.shots.extend((1..words.len()).map(num)),
                Some(&"random") => script.random_from = Some(num(1)),
                Some(_) => script.holds.push((num(0), num(1), mask(words[2]), mask(words[3]))),
            }
        }
        script
    }

    fn inputs(&self, tick: u32) -> (Mask, Mask) {
        let mut out = (Mask::empty(), Mask::empty());
        for (from, to, p1, p2) in &self.holds {
            if (*from..*to).contains(&tick) {
                out = (or(out.0, *p1), or(out.1, *p2));
            }
        }
        if self.random_from.is_some_and(|from| tick >= from) {
            out = (or(out.0, random_mask(tick, 1)), or(out.1, random_mask(tick, 77)));
        }
        out
    }
}

fn save_shot(runtime: &RuffleRuntime, dir: &Path, tick: u32) {
    let (tx, rx) = crossbeam_channel::bounded(1);
    runtime.enable_frame_capture(Some(tx));
    let mut frame = None;
    for _ in 0..50 {
        runtime.player().unwrap().lock().unwrap().render();
        std::thread::sleep(Duration::from_millis(3));
        if let Ok(captured) = rx.try_recv() {
            frame = Some(captured);
        }
    }
    runtime.enable_frame_capture(None);
    let Some((rgba, w, h)) = frame else { return };
    let mut file = std::fs::File::create(dir.join(format!("{tick:06}.ppm"))).unwrap();
    write!(file, "P6\n{w} {h}\n255\n").unwrap();
    let rgb: Vec<u8> = rgba.as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
    file.write_all(&rgb).unwrap();
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let option = |name: &str| {
        args.iter().position(|a| a == name).map(|i| args.get(i + 1).cloned().unwrap_or_default())
    };
    // Script errors inside the game are logged as errors by Ruffle.
    tracing_subscriber::fmt()
        .with_env_filter("error,symphonia=off,symphonia_bundle_mp3=off,symphonia_core=off")
        .with_writer(std::io::stderr)
        .init();
    bvn_runtime::sync_audio::set_muted(option("--sound").is_none());
    let swf = std::fs::read(&args[1]).expect("read game.swf");
    let script = Script::parse(Path::new(&args[2]));
    let ticks: u32 = option("--ticks").map_or(6000, |t| t.parse().unwrap());
    let flip: Option<u32> = option("--flip").map(|t| t.parse().unwrap());
    let shots: Option<PathBuf> = option("--shots").map(PathBuf::from);
    let lag = option("--lag").is_some();
    let dump = option("--dump").map(|t| {
        let (tick, file) = t.split_once(',').expect("--dump TICK,FILE");
        (tick.parse::<u32>().unwrap(), PathBuf::from(file))
    });
    let every: u32 = option("--every").map_or(60, |t| t.parse().unwrap());

    let (width, height) = option("--size").map_or((800, 600), |t| {
        let (w, h) = t.split_once('x').expect("--size WxH");
        (w.parse().unwrap(), h.parse().unwrap())
    });

    let instance =
        create_wgpu_instance(wgpu::Backends::all(), wgpu::BackendOptions::default(), None);
    let (adapter, device, queue) = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(request_adapter_and_device(
            wgpu::Backends::all(),
            &instance,
            None,
            wgpu::PowerPreference::HighPerformance,
        ))
        .expect("no GPU adapter");
    eprintln!("gpu: {}", adapter.get_info().name);
    let descriptors = Arc::new(Descriptors::new(instance, adapter, device, queue));
    let mut runtime = RuffleRuntime::new_wgpu(descriptors, width, height, None).unwrap();
    runtime.load_swf(&swf, RuntimeMode::Online { rng_seed: script.seed.unwrap_or(42) }).unwrap();

    let mut timings = Vec::new();
    let mut last_fps = 0.0;
    for tick in 1..=ticks {
        let (p1, mut p2) = script.inputs(tick);
        if flip.is_some_and(|from| (from..from + 40).contains(&tick)) {
            p2 = Mask::LEFT;
        }
        if lag && tick % 37 == 0 {
            std::thread::sleep(Duration::from_millis(u64::from(tick % 5) * 12));
        }
        let start = Instant::now();
        runtime.apply_player_inputs(p1, p2);
        runtime.tick_fixed();
        if !lag || tick % 3 == 0 {
            runtime.render_frame();
        }
        timings.push(start.elapsed().as_secs_f64() * 1000.0);
        if tick % 1200 == 0 {
            let mut recent = timings[timings.len() - 1200..].to_vec();
            recent.sort_by(f64::total_cmp);
            eprintln!("tick {tick}: p50 {:.2} p98 {:.2} max {:.2} ms", recent[600], recent[1176], recent[1199]);
        }
        let fps = runtime.player().unwrap().lock().unwrap().frame_rate();
        if fps != last_fps {
            eprintln!("tick {tick}: game switched to {fps} fps");
            last_fps = fps;
        }
        if dump.as_ref().is_some_and(|(at, _)| *at == tick) {
            let text = runtime.player().unwrap().lock().unwrap().sync_dump();
            std::fs::write(&dump.as_ref().unwrap().1, text).unwrap();
        }
        if tick % every == 0 {
            println!("{tick} {:016x}", runtime.state_digest());
        }
        if let Some(dir) = &shots
            && script.shots.contains(&tick)
        {
            save_shot(&runtime, dir, tick);
        }
    }
    timings.sort_by(f64::total_cmp);
    let at = |q: usize| timings[(timings.len() - 1) * q / 100];
    eprintln!("tick+render ms: p50 {:.2} p99 {:.2} max {:.2}", at(50), at(99), at(100));
}
