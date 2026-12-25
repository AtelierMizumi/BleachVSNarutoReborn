# Bleach vs Naruto 3.3 Reborn

[![Build & Test](https://github.com/AtelierMizumi/BleachVSNarutoReborn/actions/workflows/build.yml/badge.svg)](https://github.com/AtelierMizumi/BleachVSNarutoReborn/actions/workflows/build.yml)
[![Release](https://img.shields.io/github/v/release/AtelierMizumi/BleachVSNarutoReborn?display_name=tag)](https://github.com/AtelierMizumi/BleachVSNarutoReborn/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

Runs the original *Bleach vs Naruto 3.3* (`game.swf`) on your computer and adds online play between two friends. The game itself is not remade: fighters, moves, damage, maps and menus all come from your own copy of the game file.

- **Same game, two computers.** Both computers run the game and exchange only key presses (*lockstep*). Nobody watches a video stream, so the picture is equally sharp for both players.
- **No VPN or port forwarding — with optional Direct-only LAN / Tailscale mode.** Send a room code; [`iroh`](https://github.com/n0-computer/iroh) finds a direct route or falls back to an encrypted relay. For strict NAT/CGNAT or lowest latency, enable **Direct only — LAN / Tailscale** (or enter a custom `iroh-relay` URL) in `F1 → Settings`.
- **Input delay that follows the connection**, up during jitter and back down when it is calm. Lower ping means more responsive controls.
- **Checked while you play.** The two games compare their state every second. If they ever differ, the match stops and a replay is saved instead of letting you play two different fights.
- Keyboard or gamepad, Vietnamese or English.

## Getting started

1. Install the latest release from [GitHub Releases](https://github.com/AtelierMizumi/BleachVSNarutoReborn/releases/latest) (or run a one-line installer):
   - **Windows (PowerShell):**
     ```powershell
     irm https://raw.githubusercontent.com/AtelierMizumi/BleachVSNarutoReborn/main/scripts/install.ps1 | iex
     ```
   - **Linux (Ubuntu / Arch / CachyOS):**
     ```bash
     curl -fsSL https://raw.githubusercontent.com/AtelierMizumi/BleachVSNarutoReborn/main/scripts/install.sh | bash
     ```
   Full installation options: [docs/INSTALL.md](docs/INSTALL.md).
2. Start it and choose your own `game.swf` (version 3.3). The app does not include or download the game. **Both players need the same file.**
3. Press **F1**. One player chooses **Create room** and sends the code; the other chooses **Paste code and join**.
4. The match opens at character select. The host is P1, the guest is P2, and each uses their own usual keys.

More detail, including what to do when something goes wrong: [docs/USER_GUIDE.md](docs/USER_GUIDE.md).
For direct LAN or Tailscale setup (lowest ping, zero relay): [docs/TAILSCALE_SETUP.md](docs/TAILSCALE_SETUP.md).

## Default Controls

| Action | You (online, or P1 offline) | P2 (same computer) |
|---|---|---|
| Move (Up / Down / Left / Right) | `W` `S` `A` `D` | `↑` `↓` `←` `→` |
| Attack / Jump / Dash | `J` / `K` / `L` | `Numpad 1` / `Numpad 2` / `Numpad 3` |
| Skill / Ultimate / Assist | `U` / `I` / `O` | `Numpad 4` / `Numpad 5` / `Numpad 6` |
| Start / Back | `Enter` / `Esc` | `Numpad 0` / `Backspace` |


**F1** opens the room menu (guide button or right-stick click on a gamepad) and **F2** shows the connection status. Keys can be changed under F1 → Controls.

## Command line

| Flag | Description |
|---|---|
| `--swf <PATH>` | Use this `game.swf` and remember it |
| `--mute` | Start without sound |
| `--perf-log` | Log frame rate, timings and memory every 2 seconds |
| `--debug` | Verbose logs (implies `--perf-log`) |

## How it works

| Crate | Responsibility |
|---|---|
| [`bvn-protocol`](crates/bvn-protocol) | Input mask, wire messages and the lockstep session (delay, history, state comparison) |
| [`bvn-net`](crates/bvn-net) | `iroh` connections, room codes, link measurements |
| [`bvn-runtime`](crates/bvn-runtime) | Runs `game.swf` in [Ruffle](https://github.com/ruffle-rs/ruffle) so that equal inputs give equal games |
| [`bvn-app`](crates/bvn-app) | Window, room menu, controls, match flow |

Lockstep needs both computers to compute exactly the same thing, which stock Ruffle does not promise. [`patches/ruffle`](patches/ruffle) replaces the wall clock, sound-card timing, platform maths functions and address-dependent ordering with deterministic versions. The reasoning is in the [design document](docs/specs/2026-12-22-lockstep-on-original-file-design.md).

To check that two computers agree, run this on both and compare the output files:

```bash
cargo run --release -p bvn-runtime --example sync_probe -- assets/game.swf tests/scripts/versus.txt --ticks 36000 > digests.txt
```

## Building from Source

### Prerequisites
- **Rust** `1.100+` (`rustup` stable toolchain)
- **git**, and **JDK 17+** (required by Ruffle's `playerglobals` build script)
- **Linux system libraries** (Debian/Ubuntu):
  ```bash
  sudo apt-get install -y \
    libasound2-dev libxkbcommon-dev libwayland-dev libvulkan-dev \
    libx11-dev libxcursor-dev libxi-dev libxrandr-dev libssl-dev libudev-dev pkg-config
  ```

### Test, Lint & Build
```bash
# Fetch the pinned Ruffle source and apply patches/ruffle (once, and after a patch changes)
bash scripts/setup-ruffle.sh

# Run unit & integration tests (set BVN_SKIP_SWF_TEST=1 if assets/game.swf is absent)
cargo test --workspace

# Run clippy with warnings denied
cargo clippy --workspace --all-targets -- -D warnings

# Build optimized release binary (thin LTO)
cargo build --release -p bvn-app
```

---

## Disclaimer

This repository contains **source code only** under the [MIT License](LICENSE). *Bleach vs Naruto 3.3* and its character, audio, and stage assets belong to their original creators (**5DPLAY Game Studio**) and copyright holders. No copyrighted `.swf` or game assets are hosted or redistributed in this repository or its release packages.
