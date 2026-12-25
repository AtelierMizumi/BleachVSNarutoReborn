# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.2.0] - 2026-12-25

### Added
- Lockstep online play: both computers run the game and exchange only inputs, with an input delay that follows the connection during the match and a state comparison every second.
- Direct-only mode (`LAN / Tailscale`) and optional custom `iroh-relay` URL under `F1 → Settings` (guests automatically detect relay-free room tickets).
- Tailscale/LAN readiness status in the room waiting screen, an in-app `Direct / Tailscale` setup guide (`F1 → Guide`), [`docs/TAILSCALE_SETUP.md`](docs/TAILSCALE_SETUP.md), and a `(Direct)` / `(Relay)` route indicator on the `F2` HUD.
- The status line counts pauses and names their cause: the connection, this computer or the other one.
- Room menu with steps for inviting and joining, invitations that can be pasted whole, a first-run tour, and a guide that explains how online play works.
- Rematch in the same room, gamepad support, and a room menu that works without a mouse.
- Vietnamese interface. `--mute`.

### Changed
- **Both players now need their own copy of the same `game.swf`.** The protocol is not compatible with 0.1.x.
- Ruffle is built from a pinned revision with local patches; run `scripts/setup-ruffle.sh` before building.

### Removed
- Video streaming from host to guest, sending the game file to a guest, and automatic download of `game.swf`.

### Fixed
- Public IPv4 NAT address discovery on IPv6-enabled ISPs (previously skipped IPv4 discovery when a global IPv6 address existed, and lost discovered public IPv4 after removing temporary far relays).
- Low-latency QUIC transport tuning (bounded datagram send buffer, 40 ms initial RTT, 2s keep-alive, no reliable-stream fallback spikes when datagrams are supported) and waiting up to 4 seconds for `Relayed → Direct` upgrade before locking initial match delay.
- Players who cannot connect directly now go through the nearest relay instead of one on another continent.
- Games no longer slow down over a long session (Ruffle kept every clip whose method had been bound).
- The game keeps running when its window is covered.

## [0.1.1] - 2026-12-17

### Fixed
- **P2P DNS Timeout & Connection Reliability (`bvn-net`, `bvn-app`):** Added `SystemHybridResolver` (prefers OS `tokio::net::lookup_host` IPv4/IPv6 with eager `iroh::dns::DnsResolver` fallback) to eliminate `pkarr` DNS timeout loops under Cloudflare WARP / `systemd-resolved`, added graceful `Endpoint::close()` cleanup via `EndpointGuard`, stripped whitespace/newlines from pasted Room Codes (`sanitize_ticket`), and enforced explicit bind/connect/handshake timeouts (`15s` / `20s` / `10s`).

### Added
- **Automatic `game.swf` Loading, Persistence & First-Run Download (`bvn-app`):**
  - Persists the loaded `game.swf` canonical path (`last_swf_path` in `config.toml`) so subsequent launches open straight into the game from any working directory or desktop launcher without re-picking the SWF.
  - Automatically streams `game.swf` into user cache in the background on first run when no local SWF is found (with `--no-auto-download` opt-out), verifying SWF magic header, byte size (`69,431,196`), and BLAKE3 digest before atomic rename.
  - Displays a live download progress bar with Cancel/Select controls in the `F1` overlay and automatically cancels background downloads when a Guest joins a Host room.

## [0.1.0] - 2026-12-16

### Added
- **Native Rust Desktop Client (`bvn-reborn`):** Runs **Bleach vs Naruto 3.3** natively via `ruffle_core` + `wgpu` + `egui` + `winit` at its original `800×600` @ `30 FPS` logic cadence (`1:1` gameplay fidelity, embedded save support via local storage).
- **Zero-VPN Online P2P Multiplayer (`iroh` QUIC Hole Punching):**
  - Connect directly over the internet using copy-paste **Room Code** (`EndpointTicket`) with automatic NAT hole punching and `iroh` relay fallback—no Tailscale, Radmin, Hamachi, port forwarding, or self-hosted game servers required.
  - **Host-Stream P2P Architecture:** Host runs the canonical SWF and streams `800×600` JPEG video + mixed `cpal` PCM audio to the Guest while receiving `60 Hz` `GuestInputDatagram` packets for Player 2. **Guests do not need a local `game.swf`.**
- **In-Game Overlay & Telemetry:**
  - `F1` menu for Offline play, Host/Join P2P rooms, local P1 keybind remapping (`config.toml` persistence), Host Stream Quality (`50–95%` JPEG), and Stage Quality (`Low | Medium | High`).
  - `F2` corner HUD showing Direct/Relayed P2P status, RTT ms, display FPS, frame time (`ms`), and process RSS (`MB`).
- **Diagnostics & Performance Optimizations:**
  - Generation-tracked `wgpu` stage texture reuse in `egui-wgpu` (zero per-frame sampler/bind-group churn).
  - Lightweight `SharedTextureTarget` skipping GPU→CPU staging readbacks in Offline mode.
  - `player.needs_render()` gating and direct `WgpuRenderBackend` execution without per-frame `CommandList` hashing.
  - Coalesced mouse move events, Wayland `pre_present_notify()`, lazy `RemoteAudioPlayer`, thin-LTO release profile, `EnvFilter` log noise suppression, `--perf-log`, and `--debug`.
- **Automation & Tooling:** GitHub Actions CI (`build.yml`) and cross-platform Release packaging (`release.yml`) for Linux (`x86_64`) and Windows (`x86_64`), plus `scripts/fetch-swf.sh` with size and Git blob SHA-1 verification.
