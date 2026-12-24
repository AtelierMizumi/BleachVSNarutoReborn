# Bleach vs Naruto 3.3 Reborn

[![Build & Test](https://github.com/AtelierMizumi/BleachVSNarutoReborn/actions/workflows/build.yml/badge.svg)](https://github.com/AtelierMizumi/BleachVSNarutoReborn/actions/workflows/build.yml)
[![Release](https://img.shields.io/github/v/release/AtelierMizumi/BleachVSNarutoReborn?display_name=tag)](https://github.com/AtelierMizumi/BleachVSNarutoReborn/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

**Native Rust desktop port of *Bleach vs Naruto 3.3*** with **built-in P2P hole punching online multiplayer**—no Tailscale, Radmin, Hamachi, port forwarding, or self-hosted lobby server required.

---

> [!NOTE]
> The next version works differently: both players run their own copy of the game and exchange only key presses, instead of the host streaming video. Try the [v0.2.0 beta](https://github.com/AtelierMizumi/BleachVSNarutoReborn/releases/tag/v0.2.0-beta.1) or read about it in [pull request 1](https://github.com/AtelierMizumi/BleachVSNarutoReborn/pull/1). This page describes v0.1.

## Highlights

- **1:1 Original Gameplay Fidelity:** Powered by [`ruffle_core`](https://github.com/ruffle-rs/ruffle) + `wgpu` + `egui` at the original `800×600` stage and `30 FPS` Flash timing—all 59 fighters, 37 assists, and 15 stages work identically.
- **Zero-VPN Online P2P (`iroh` QUIC Hole Punching):** Share a one-line **Room Code** (`endpoint1...`) to establish a direct peer-to-peer connection through NAT/firewalls (with automatic `iroh` relay fallback if strict symmetric NAT blocks hole punching).
- **Guest Needs Zero Game Files:** Online play uses a deterministic **Host-Stream P2P** architecture—the Host streams compressed `800×600` video and live audio while the Guest sends `60 Hz` Player 2 inputs. Only the Host needs `game.swf`.
- **Native Performance:** Hardware-accelerated `wgpu` rendering (Vulkan / DX12 / Metal), zero-copy Offline presentation, configurable Stage Quality (`Low | Medium | High`), and live FPS/latency telemetry (`F2`).

---

## Quick Start

### Option A: One-Line Installer (Recommended)

- **Arch Linux (`makepkg -si` — Native `pacman` Package):**
  ```bash
  git clone --depth 1 https://github.com/AtelierMizumi/BleachVSNarutoReborn.git
  cd BleachVSNarutoReborn/packaging/arch/bvn-reborn && makepkg -si
  # Optional (Host / Offline only):
  bash /usr/share/bvn-reborn/fetch-swf.sh ~/.cache/bvn-reborn/game.swf
  ```
- **Linux (`x86_64`) — Host / Offline (installs app + shortcut + verified `game.swf`):**
  ```bash
  curl -fsSL https://raw.githubusercontent.com/AtelierMizumi/BleachVSNarutoReborn/main/scripts/install.sh | bash -s -- --with-swf
  ```
- **Linux (`x86_64`) — Guest Only (no `game.swf` downloaded):**
  ```bash
  curl -fsSL https://raw.githubusercontent.com/AtelierMizumi/BleachVSNarutoReborn/main/scripts/install.sh | bash
  ```
- **Windows 10/11 (`x86_64`, PowerShell) — Host / Offline:**
  ```powershell
  & ([scriptblock]::Create((irm https://raw.githubusercontent.com/AtelierMizumi/BleachVSNarutoReborn/main/scripts/install.ps1))) -WithSwf
  ```
- **Windows 10/11 (`x86_64`, PowerShell) — Guest Only:**
  ```powershell
  irm https://raw.githubusercontent.com/AtelierMizumi/BleachVSNarutoReborn/main/scripts/install.ps1 | iex
  ```

> Full OS dependencies, macOS source instructions, GPU PRIME flags, and uninstallation steps are documented in the [**Installation Guide (`docs/INSTALL.md`)**](docs/INSTALL.md).

### Option B: Manual Archive Download

1. Grab `bvn-reborn-vX.Y.Z-linux-x86_64.tar.gz` or `bvn-reborn-vX.Y.Z-windows-x86_64.zip` from [**GitHub Releases**](https://github.com/AtelierMizumi/BleachVSNarutoReborn/releases).
2. *(Required for Offline & Host; optional for Guest)* Provide standalone *Bleach vs Naruto 3.3* `game.swf` (discovered in order: `--swf <path>` → `./assets/game.swf` → OS user cache → `F1` file picker):
   - Linux/macOS: `bash scripts/fetch-swf.sh`
   - Windows PowerShell: `.\scripts\fetch-swf.ps1`
3. Run `./bvn-reborn` (Linux) or `bvn-reborn.exe` (Windows).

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
