# BleachVSNarutoReborn — Native Rust Client & P2P Online Design Spec

**Date:** 2026-12-16  
**Status:** Implemented (Host-Stream Fallback Activated per Phase 0 Gate)  
**Targets:** Linux (`x86_64`) + Windows (`x86_64`)  
**Repository:** `BleachVSNarutoReborn`

---

## 1. Context & Verified Baseline

### Host Tooling Baseline
Verified on the development host:
- `rustc 1.100.1`
- `cargo 1.100.1`
- `OpenJDK 17` (`17.0.21.1`, required by `ruffle_core` during ActionScript 3 `playerglobals` compilation)

### Reference SWF Asset
User-provided external reference asset (never committed to Git):
- **Source Repository:** `https://github.com/naptestdev/bleach-vs-naruto-3.3` (branch `master`)
- **Single Standalone File:** `game.swf`
  - Size: `69,431,196` bytes
  - Git blob SHA-1: `159c1176515dd31ea24c9f1dbc856c7f8021d09d`
- **Upstream Embed Parameters (`index.html`):**
  - `quality="high"`
  - `wmode="direct"`
  - `base="."`
  - No `flashvars`, no external asset directories required.

Because all sprites, characters, assists, stages, audio, and ActionScript 3 game logic reside inside `game.swf`, verifying a single `BLAKE3` hash between peers guarantees identical content.

---

## 2. Goals & Non-Goals

### Goals
1. **100% Original Gameplay Fidelity:** Run original *Bleach vs Naruto 3.3* (`game.swf`) natively in Rust with identical characters, movesets, AI, stages, audio, and modes.
2. **Built-in P2P Hole Punching (Zero VPN / Zero Self-Hosted Server):** Connect two players directly over UDP/QUIC hole punching via `iroh`, with automatic public relay fallback when symmetric NAT or CGNAT blocks direct paths. No Tailscale, Radmin, Hamachi, port forwarding, or self-hosted matchmaking server required.
3. **Simple UX:** Play Offline, Host Room (copy `EndpointTicket` Room Code), Join Room (paste Room Code), plus optional one-time P2P transfer of `game.swf` if the Guest does not already have a matching copy.
4. **Cross-Platform Linux ↔ Windows Play & Ergonomic Input:** Both Host (Player 1) and Guest (Player 2) can play using their own comfortable keyboard bindings (default `WASD + JKL UIO`), transparently mapped to BVN's P1 and P2 key slots.

### Non-Goals
- Rewriting *Bleach vs Naruto 3.3* characters, physics, or ActionScript 3 scripts from scratch in Rust.
- User accounts, public lobbies, matchmaking queues, leaderboards, friend lists, or mod managers.
- Committing copyrighted `.swf` binaries to version control (`assets/game.swf` must be listed in `.gitignore`).

---

## 3. Workspace Architecture

The repository uses a 4-crate Cargo workspace with strict separation of concerns:

```text
BleachVSNarutoReborn/
├── Cargo.toml
├── .gitignore                 # Excludes assets/*.swf and build artifacts
├── assets/                    # Local runtime directory for game.swf (not committed)
├── crates/
│   ├── bvn-protocol/          # Pure Rust wire types + LockstepSession state machine (0 I/O)
│   ├── bvn-net/               # Async P2P transport using iroh + iroh-tickets + tokio
│   ├── bvn-runtime/           # Embedded ruffle_core + wgpu + cpal + deterministic harness
│   └── bvn-app/               # Native binary (bvn-reborn): winit + wgpu + egui overlay
└── docs/
    └── specs/
        └── 2026-12-16-bvn33-rust-p2p-design.md
```

### 3.1 `crates/bvn-protocol`
Pure Rust crate with zero I/O, zero async runtime, and zero Ruffle dependencies.

- **`BvnInputMask(u16)`:** Compact bitflags covering the 12 canonical BVN controls:
  - `UP`, `DOWN`, `LEFT`, `RIGHT`
  - `ATTACK`, `JUMP`, `DASH`, `SKILL`, `ULTIMATE`, `ASSIST`
  - `START`, `BACK`
- **Wire Serialization (`postcard`):**
  - **`ControlMessage` (sent over reliable QUIC stream):**
    - `Hello { protocol_version: u16, swf_blake3: Option<[u8; 32]> }`
    - `SwfOffer { size: u64, blake3: [u8; 32] }`
    - `SwfRequest`
    - `SwfAccept`
    - `SessionStart { rng_seed: u64, input_delay: u8, tick_rate_hz: u8 }`
    - `SyncChecksum { frame: u32, digest: u64 }`
    - `ResyncRequest`
    - `Disconnect { reason: String }`
  - **`InputDatagram` (sent over unreliable QUIC datagram):**
    - `{ latest_frame: u32, history: [u16; 4] }`
    - Carries `latest_frame` plus the preceding 3 frames (`latest_frame - 1`, `- 2`, `- 3`) to recover from isolated packet loss without head-of-line blocking.
- **`LockstepSession`:**
  - Holds local and remote input ring buffers indexed by frame number.
  - Configurable `input_delay` (default `3` frames ≈ `50 ms` at 60 Hz; valid range `1..=8`).
  - `submit_local_input(frame, BvnInputMask)` and `ingest_remote_datagram(InputDatagram)`.
  - `advance_if_ready() -> StepDecision` returning:
    - `Step { frame: u32, p1: BvnInputMask, p2: BvnInputMask }`
    - `WaitForRemote`
    - `Stalled { missing_frame: u32, elapsed_ms: u64 }`
  - Periodic `SyncChecksum` comparison every `60` frames (`1 Hz`), surfacing `Desync { frame, local_digest, remote_digest }` on mismatch.

### 3.2 `crates/bvn-net`
Async P2P networking layer built on `iroh` (`presets::N0`), `iroh-tickets` (`EndpointTicket`), and `tokio`.

- **ALPN:** `b"bvn-reborn/1"`.
- **NAT Traversal:** Uses `iroh` N0 discovery presets (QUIC UDP hole punching, UPnP/PCP/NAT-PMP port mapping, LAN discovery, and automatic fallback to public n0 relays when symmetric NAT prevents direct hole punching).
- **Non-blocking Game Loop Boundary:** Exposes `P2pHost`, `P2pClient`, and `PeerSession` handles communicating with the synchronous 60 FPS render/simulation loop via bounded channels (`crossbeam_channel` or `tokio::sync::mpsc::try_recv` / `try_send`) so the main thread never blocks on network I/O.
- **Two Channels per Connection:**
  1. **Control Bidirectional Reliable Stream:** Framed `ControlMessage` exchange plus `game.swf` streaming in `64 KiB` chunks, verified against the expected `BLAKE3` digest upon completion.
  2. **Input Unreliable Datagram Channel:** Carries `InputDatagram` packets at 60 Hz, with automatic fallback to a unidirectional stream if a network path disables QUIC datagrams.
- **Live Telemetry:** Exposes `NetworkTelemetry` (`path_kind: PathKind::Direct | PathKind::Relayed`, smoothed `rtt_ms: u32`, and recent packet-loss counter) for the corner HUD.

### 3.3 `crates/bvn-runtime`
Embeds `ruffle_core`, `ruffle_render_wgpu`, and `cpal`, pinned to a specific tested `ruffle-rs/ruffle` Git `rev`.

- **`GameRuntime` Trait Seam:**
  - Defines `load_swf(&mut self, bytes: &[u8], mode: RuntimeMode)`, `reset_match(&mut self, rng_seed: u64)`, `apply_player_inputs(&mut self, p1: BvnInputMask, p2: BvnInputMask)`, `tick_fixed(&mut self)`, `state_digest(&self) -> u64`, and `render(...)`.
  - Isolates Ruffle behind a trait so that if the Phase 0 Determinism Gate demonstrates irreconcilable cross-OS divergence, a `HostStreamRuntime` backend can replace `RuffleRuntime` without modifying `bvn-net` or `bvn-app`'s room UX.
- **Deterministic Online Configuration (`RuntimeMode::Online { rng_seed }`):**
  - Strictly fixed step: `tick(1000.0 / 60.0)` driven solely by `LockstepSession::advance_if_ready()`.
  - Deterministic virtual monotonic clock advancing by fixed `16.666_666 ms` per frame instead of wall-clock OS time.
  - Shared `rng_seed` from `SessionStart` applied to deterministic PRNG seeding at session start/reset.
  - Ephemeral in-memory `StorageBackend` during online sessions so differing local Flash `SharedObject` save files never desync menus, difficulty, or character state; persistent storage remains enabled for `RuntimeMode::Offline`.
- **`InputRemapper`:**
  - Maintains independent local keybindings for Player 1 and Player 2 slots.
  - In online play, both Host and Guest press their own local key layout (default `WASD + JKL UIO`), and `InputRemapper` emits exact `PlayerEvent::KeyDown` / `PlayerEvent::KeyUp` state-change diffs into Ruffle's P1 key bindings (Host inputs) and P2 key bindings (Guest inputs).

### 3.4 `crates/bvn-app`
Single native executable (`bvn-reborn`) combining `winit`, `wgpu`, and a minimal `egui` overlay.

- **SWF Discovery Order:**
  1. `--swf <path>` CLI argument
  2. `./assets/game.swf` (next to working directory / executable)
  3. User cache directory (`$XDG_CACHE_HOME/bvn-reborn/game.swf` on Linux; `%LOCALAPPDATA%\bvn-reborn\game.swf` on Windows)
  4. Interactive file picker or P2P download from Host when joining a room
- **Minimalist UI:**
  - **Main Overlay:** Play Offline, Host Room (generates copyable `EndpointTicket` Room Code + connection status), Join Room (paste Room Code + optional SWF transfer prompt), Input Delay slider (`1–8` frames, default `3`), and local Keybind configuration.
  - **In-Match Corner HUD:** Compact, toggleable status pill (e.g., `Direct P2P | 22ms | Delay 3f` or `Relayed | 68ms | Delay 3f`).

---

## 4. Data Flow & Session Lifecycle

```mermaid
sequenceDiagram
    participant Host as Host (bvn-app / P1)
    participant Iroh as iroh P2P (QUIC + Hole Punch / Relay)
    participant Guest as Guest (bvn-app / P2)

    Host->>Iroh: Bind Endpoint (presets::N0)
    Iroh-->>Host: EndpointTicket (Room Code)
    Host-->>Guest: User shares Room Code (chat/clipboard)
    Guest->>Iroh: Connect(EndpointTicket, ALPN "bvn-reborn/1")
    Iroh-->>Host: Direct P2P (or Relayed fallback)
    Iroh-->>Guest: Direct P2P (or Relayed fallback)

    Host->>Guest: ControlMessage::Hello(version, host_swf_blake3)
    Guest->>Host: ControlMessage::Hello(version, guest_swf_blake3)

    alt Guest missing SWF or hash mismatch
        Host->>Guest: ControlMessage::SwfOffer(size, blake3)
        Guest->>Host: ControlMessage::SwfRequest (after user confirmation)
        Host->>Guest: Stream game.swf (64 KiB chunks) + BLAKE3 verify & cache
    end

    Host->>Guest: ControlMessage::SessionStart(rng_seed, input_delay, 60)
    Note over Host,Guest: Both load RuffleRuntime(Online, rng_seed) at Frame 0

    loop Every 16.67 ms (60 Hz Lockstep)
        Host->>Guest: InputDatagram(frame, last 4 P1 masks)
        Guest->>Host: InputDatagram(frame, last 4 P2 masks)
        Host->>Host: LockstepSession.advance_if_ready() -> tick_fixed()
        Guest->>Guest: LockstepSession.advance_if_ready() -> tick_fixed()
    end

    loop Every 60 Frames (1 Hz)
        Host->>Guest: ControlMessage::SyncChecksum(frame, digest)
        Guest->>Host: ControlMessage::SyncChecksum(frame, digest)
    end
```

---

## 5. Error Handling, Edge Cases & Fallback Policy

- **Packet Loss & Jitter:** Each `InputDatagram` carries 4 frames of input history, healing up to 3 consecutive dropped datagrams silently. If a frame's remote input still has not arrived, `LockstepSession` pauses simulation (`WaitForRemote` / `Stalled`), shows a non-intrusive `"Waiting for opponent..."` banner, and cleanly disconnects back to the menu if the stall exceeds `5,000 ms`.
- **Strict Symmetric NAT / CGNAT:** Handled automatically by `iroh`'s relay fallback. The corner HUD explicitly displays `Relayed` instead of `Direct P2P` so players understand why RTT may be higher.
- **SWF Missing or Mismatched on Guest:** Detected immediately during `Hello` via `BLAKE3`. Guest is prompted to accept the verified `game.swf` (~69.4 MB) directly from Host over the QUIC reliable stream and caches it locally in the platform cache directory for future sessions.
- **Runtime Desync:** Detected within 60 frames (`1 s`) via `SyncChecksum`. Displays a clear `DESYNC DETECTED` overlay banner with a one-click synchronized **Resync / Restart Match** action (`ResyncRequest`), resetting both `GameRuntime` instances cleanly to frame 0 with a new `rng_seed`.
- **Cross-OS Determinism Fallback Policy (Phase 0 Exit Criteria — ACTIVATED):**
  - During the Phase 0 Active Determinism Gate (`with_autoplay(true)`), `game.swf` (`800×600 @ 30 FPS`) diverged at frame 30 across two identically seeded `ruffle_core` instances because ActionScript's `flash.utils.getTimer()` reads the OS wall-clock `Instant::now()`. Per this fallback policy, online multiplayer runs in **Host-Stream** mode over `iroh`: Host executes `game.swf` locally, encodes `800×600 @ 30 FPS` JPEG frames + live `cpal` PCM audio chunks over independent QUIC unidirectional streams, and receives `GuestInputDatagram` (`BvnInputMask`) packets at 60 Hz from Guest (Guest needs no local `game.swf`). Offline mode remains 100% native 1:1 `ruffle_core`.

---

## 6. Testing & Verification Strategy

Development follows strict TDD (`RED -> GREEN -> REFACTOR`) and gated verification:

1. **Unit Tests (`bvn-protocol`):**
   - `BvnInputMask` bitflag invariants and `postcard` serialization roundtrips for all `ControlMessage` and `InputDatagram` variants.
   - `LockstepSession` delay scheduling (`input_delay` 1..=8), out-of-order and 3-frame packet-drop recovery via `history: [u16; 4]`, 5-second stall timeout transition, and `SyncChecksum` desync detection.
2. **Integration Tests (`bvn-net`):**
   - Spawn two real local `iroh` endpoints, encode/parse `EndpointTicket`, establish a connection over ALPN `b"bvn-reborn/1"`, exchange `ControlMessage`, stream and `BLAKE3`-verify a multi-chunk payload, and exchange `InputDatagram` bursts.
3. **Phase 0 Compatibility & Determinism Gate (`bvn-runtime` + `game.swf`):**
   - Load `game.swf` (`69,431,196` bytes) in `bvn-runtime`; verify clean boot, character select, in-match combat, audio playback, and 60 FPS stability without crashes or broken core UI text.
   - Run two independent `bvn-runtime` instances seeded identically with a scripted 600-frame (`10 s`) match input trace and assert identical `state_digest` at all 10 checkpoints (every 60 frames).
   - Repeat the 600-frame cross-check between Linux (`x86_64`) and Windows (`x86_64`) builds before approving Lockstep for release.
4. **End-to-End Real NAT Traversal Check:**
   - Verify Room Code connection between two distinct networks (e.g., home Wi-Fi ↔ cellular hotspot) confirming `Direct P2P` hole punching (and `Relayed` fallback behavior under restrictive NAT) without any VPN tool.
