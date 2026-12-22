# Bleach vs Naruto 3.3 Reborn

[![Build & Test](https://github.com/AtelierMizumi/BleachVSNarutoReborn/actions/workflows/build.yml/badge.svg)](https://github.com/AtelierMizumi/BleachVSNarutoReborn/actions/workflows/build.yml)
[![Release](https://img.shields.io/github/v/release/AtelierMizumi/BleachVSNarutoReborn?display_name=tag)](https://github.com/AtelierMizumi/BleachVSNarutoReborn/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

**Native Rust desktop port of *Bleach vs Naruto 3.3*** with **built-in P2P hole punching online multiplayer**—no Tailscale, Radmin, Hamachi, port forwarding, or self-hosted lobby server required.

<p align="center">
  <img src="docs/images/gameplay-hud.png" alt="Bleach vs Naruto 3.3 Reborn — Native Rust desktop port with live P2P Stream Health & Latency HUD" width="820" />
</p>

---

## Highlights

- **1:1 Original Gameplay Fidelity:** Powered by [`ruffle_core`](https://github.com/ruffle-rs/ruffle) + `wgpu` + `egui` at the original `30 FPS` Flash timing—all 59 fighters, 37 assists, and 15 stages run identically.
- **Zero-VPN Online P2P (`iroh` QUIC Hole Punching):** Share a one-line **Room Code** (`endpoint1...`) to establish a direct peer-to-peer connection through NAT/firewalls (with automatic `iroh` relay fallback and OS-hybrid DNS resolution).
- **Crisp Host-Stream P2P (Guest Needs Zero Game Files):** Smart streaming presets (`Low Latency WAN` `800×600 @ 30fps`, `Balanced`, `Crisp LAN` `1200×900 @ 60fps`), automatic **Adaptive Quality** on lag/loss, **double-buffered non-blocking GPU readback**, zero-copy video framing, and **immediate edge-driven Guest inputs with 4-frame action-tap loss recovery**.
- **Auto-Load & Auto-Download `game.swf`:** Remembers your last loaded `game.swf` (`last_swf_path` in `config.toml`), auto-downloads and BLAKE3-verifies the canonical SWF on first launch (`--no-auto-download` to opt out), and cancels background downloads instantly if Guest joins a room.
- **Clean HUD & Built-In Usage Guide:** Unobtrusive **bottom-center** Compact/Detailed HUD pill (`F2` Show/Hide, `F3` Toggle Density), 3-tab `F1` overlay (**Play & P2P** · **Settings** · **Guide**), duplicate keybind conflict warnings, and live health badge (`Excellent` / `Good` / `Fair` / `Poor`). See [**docs/USER_GUIDE.md**](docs/USER_GUIDE.md) for latency tuning and troubleshooting.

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
2. *(Optional — app auto-downloads and caches `game.swf` on first run unless `--no-auto-download` is set)* Or provide standalone *Bleach vs Naruto 3.3* `game.swf` manually (discovered in order: `--swf <path>` → `./assets/game.swf` → `<exe_dir>/assets/game.swf` → saved `last_swf_path` → OS user cache → `F1` file picker):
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
   - Check the **`F1` Stream Health & Latency** panel or top-right **`F2`** HUD for stream health (`Excellent` / `Good` / `Fair` / `Poor`), path (`Direct` vs `Relay`), RTT, jitter, estimated 1-way latency, bitrate, packet loss, and dropped frames.

<p align="center">
  <img src="docs/images/p2p-overlay.png" alt="F1 P2P Overlay with Stream Health, Latency Telemetry, and HD Stream Controls" width="820" />
</p>

---

## Default Controls

| Action | Player 1 (Offline / Host / Guest) | Player 2 (Offline Local) |
|---|---|---|
| Move (Up / Down / Left / Right) | `W` `S` `A` `D` | `↑` `↓` `←` `→` |
| Attack / Jump / Dash | `J` / `K` / `L` | `Numpad 1` / `Numpad 2` / `Numpad 3` |
| Skill / Ultimate / Assist | `U` / `I` / `O` | `Numpad 4` / `Numpad 5` / `Numpad 6` |
| Start / Back | `Enter` / `Esc` | `Numpad 0` / `Backspace` |

> **System Hotkeys:** **`F1`** toggles the 3-tab overlay (**Play & P2P** · **Settings** · **Guide**); **`F2`** shows/hides the bottom-center HUD; **`F3`** toggles **Compact** / **Detailed** telemetry. P1 keybinds can be remapped inside **`F1` → Settings** with duplicate conflict warnings and **Reset Defaults**. Full guide & latency tips: [**docs/USER_GUIDE.md**](docs/USER_GUIDE.md).

---

## CLI Options

| Flag | Description |
|---|---|
| `--swf <PATH>` | Load a specific `game.swf` file on startup (and persist its path) |
| `--no-auto-download` | Disable automatic background `game.swf` download when no local SWF is found |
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
