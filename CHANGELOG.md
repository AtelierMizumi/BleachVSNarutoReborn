# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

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
