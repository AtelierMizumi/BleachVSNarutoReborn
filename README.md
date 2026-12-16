# Bleach vs Naruto 3.3 Reborn

[![Build & Test](https://github.com/AtelierMizumi/BleachVSNarutoReborn/actions/workflows/build.yml/badge.svg)](https://github.com/AtelierMizumi/BleachVSNarutoReborn/actions/workflows/build.yml)
[![Release](https://img.shields.io/github/v/release/AtelierMizumi/BleachVSNarutoReborn?display_name=tag)](https://github.com/AtelierMizumi/BleachVSNarutoReborn/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

**Native Rust desktop port of *Bleach vs Naruto 3.3*** with **built-in P2P hole punching online multiplayer**—no Tailscale, Radmin, Hamachi, port forwarding, or self-hosted lobby server required.

---

## Highlights

- **1:1 Original Gameplay Fidelity:** Powered by [`ruffle_core`](https://github.com/ruffle-rs/ruffle) + `wgpu` + `egui` at the original `800×600` stage and `30 FPS` Flash timing—all 59 fighters, 37 assists, and 15 stages work identically.
- **Zero-VPN Online P2P (`iroh` QUIC Hole Punching):** Share a one-line **Room Code** (`endpoint1...`) to establish a direct peer-to-peer connection through NAT/firewalls (with automatic `iroh` relay fallback if strict symmetric NAT blocks hole punching).
- **Guest Needs Zero Game Files:** Online play uses a deterministic **Host-Stream P2P** architecture—the Host streams compressed `800×600` video and live audio while the Guest sends `60 Hz` Player 2 inputs. Only the Host needs `game.swf`.
- **Native Performance:** Hardware-accelerated `wgpu` rendering (Vulkan / DX12 / Metal), zero-copy Offline presentation, configurable Stage Quality (`Low | Medium | High`), and live FPS/latency telemetry (`F2`).

---

## Quick Start

### 1. Download
Grab the latest archive for your OS from [**GitHub Releases**](https://github.com/AtelierMizumi/BleachVSNarutoReborn/releases):
- **Linux (`x86_64`):** `bvn-reborn-vX.Y.Z-linux-x86_64.tar.gz`
- **Windows (`x86_64`):** `bvn-reborn-vX.Y.Z-windows-x86_64.zip`

### 2. Provide `game.swf` (Required for Offline & Host; Optional for Guest)
Game assets are not distributed inside binaries or Git. Place a standalone *Bleach vs Naruto 3.3* `game.swf` in one of these locations (checked in order):
1. Passed explicitly via `--swf /path/to/game.swf`
2. `./assets/game.swf` next to the binary/working directory
3. User cache directory (`~/.cache/bvn-reborn/game.swf` on Linux, `%LOCALAPPDATA%\bvn-reborn\game.swf` on Windows)
4. Selected at runtime inside the **`F1` → Select `game.swf...`** picker

On Linux/macOS with `curl` and `python3`, you can fetch and checksum-verify the standalone SWF automatically:
```bash
bash scripts/fetch-swf.sh
```

### 3. Launch
```bash
# Linux
tar -xzf bvn-reborn-v0.1.0-linux-x86_64.tar.gz
cd bvn-reborn-v0.1.0-linux-x86_64
./bvn-reborn
```
On Windows, extract the `.zip` and double-click `bvn-reborn.exe`.

---

## Online P2P Multiplayer Guide

1. **Host:** Press **`F1`** → click **Host Room** → click **Copy Room Code** and send it to your opponent → close menu (`F1` / **Play**) and choose **2P VS** inside *Bleach vs Naruto*.
2. **Guest:** Open `bvn-reborn` (no `game.swf` required) → press **`F1`** → paste the Room Code → click **Join**.
3. Once connected:
   - **Host controls Player 1** with their configured local keys.
   - **Guest controls Player 2** using their own local Player 1 keys (`WASD + JKL UIO`), transparently mapped to BVN's Player 2 slots on the Host.
   - Check the top-right HUD (**`F2`**) for connection status (`Direct P2P` vs `Relayed`), RTT (`ms`), FPS, and frame time.

---

## Default Controls

| Action | Player 1 (Offline / Host / Guest) | Player 2 (Offline Local) |
|---|---|---|
| Move (Up / Down / Left / Right) | `W` `S` `A` `D` | `↑` `↓` `←` `→` |
| Attack / Jump / Dash | `J` / `K` / `L` | `Numpad 1` / `Numpad 2` / `Numpad 3` |
| Skill / Ultimate / Assist | `U` / `I` / `O` | `Numpad 4` / `Numpad 5` / `Numpad 6` |
| Start / Back | `Enter` / `Esc` | `Numpad 0` / `Backspace` |

> **System Hotkeys:** **`F1`** toggles the P2P & Settings overlay; **`F2`** toggles the corner HUD. P1 keybinds can be remapped inside the `F1` menu and are saved automatically to `config.toml`.

---

## CLI Options

| Flag | Description |
|---|---|
| `--swf <PATH>` | Load a specific `game.swf` file on startup |
| `--perf-log` | Log FPS, tick/SWF-render/present timings (`ms`), and RSS memory every 2 seconds |
| `--debug` | Enable verbose debug logs for `bvn_app`, `bvn_runtime`, and `bvn_net` (implies `--perf-log`) |

Custom tracing levels can also be supplied via `RUST_LOG` (for example `RUST_LOG=info,bvn_net=debug ./bvn-reborn`).

---

## Architecture

| Crate | Responsibility |
|---|---|
| [`bvn-protocol`](crates/bvn-protocol) | Compact `BvnInputMask(u16)`, control messages, video/audio stream packets (`postcard`), and protocol versioning |
| [`bvn-net`](crates/bvn-net) | `iroh` QUIC endpoint setup, `EndpointTicket` Room Codes, NAT hole punching, split reliable/unreliable/media streams |
| [`bvn-runtime`](crates/bvn-runtime) | `ruffle_core` lifecycle, zero-copy Offline `SharedTextureTarget`, JPEG stream codec, `cpal` audio tee/playback, input remapping |
| [`bvn-app`](crates/bvn-app) | Native `winit` + `wgpu` + `egui` desktop shell (`bvn-reborn`), P2P session controller, settings & HUD overlay |

For design rationale and protocol details, see [docs/specs/2026-12-16-bvn33-rust-p2p-design.md](docs/specs/2026-12-16-bvn33-rust-p2p-design.md).

---

## Building from Source

### Prerequisites
- **Rust** `1.100+` (`rustup` stable toolchain)
- **JDK 17+** (required by Ruffle's `playerglobals` build script)
- **Linux system libraries** (Debian/Ubuntu):
  ```bash
  sudo apt-get install -y \
    libasound2-dev libxkbcommon-dev libwayland-dev libvulkan-dev \
    libx11-dev libxcursor-dev libxi-dev libxrandr-dev libssl-dev pkg-config
  ```

### Test, Lint & Build
```bash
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
