# User Guide — Bleach vs Naruto 3.3 Reborn

Complete guide to playing offline and online P2P with the lowest possible latency, reading the HUD, configuring presets, remapping controls, and troubleshooting common issues.

---

## 1. Roles: Host vs Guest

| Role | Needs `game.swf`? | Controls | Notes |
|---|---|---|---|
| **Offline (1P / Local 2P)** | Yes | P1 (`WASD + JKL UIO`) & P2 (`Arrows + Num 1..6`) | Zero-copy native GPU rendering at 1:1 speed |
| **Online Host** | Yes | Player 1 (`WASD + JKL UIO`) | Runs Flash engine locally, streams video + audio to Guest |
| **Online Guest** | **No** | Local P1 keys drive **Player 2** | Receives low-latency video/audio, sends edge-triggered inputs immediately |

---

## 2. Step-by-Step Online P2P Match

1. **Host:**
   - Launch `bvn-reborn` (ensure `game.swf` is loaded; the app auto-downloads and verifies it on first run unless `--no-auto-download` is passed).
   - Press **`F1`** → **Play & P2P** tab → choose a **Stream Preset** (recommended: **`Low Latency (WAN)`** for internet matches).
   - Click **Host Room** → wait 1–3 seconds for the Room Code (`endpoint1...`) → click **Copy Room Code** and send it to your opponent.
   - Once connected, close the menu (`F1` / **Close (F1)**) and pick **TEAM VS PEOPLE** or **SINGLE VS PEOPLE** inside *Bleach vs Naruto*.
2. **Guest:**
   - Launch `bvn-reborn` (you do **not** need `game.swf`; any background download cancels automatically when joining).
   - Press **`F1`** → **Play & P2P** tab → paste the Room Code (`Ctrl+V`) into **Join Online Room** → click **Join**.
   - Play using your own **P1 keys** (`WASD + JKL UIO`) — the Host maps them directly into Player 2.

---

## 3. Controls & System Hotkeys

### Gameplay Controls

| Action | Player 1 (Offline / Host / Guest) | Player 2 (Local Offline Only) |
|---|---|---|
| Move (Up / Down / Left / Right) | `W` `S` `A` `D` | `↑` `↓` `←` `→` |
| Attack / Jump / Dash | `J` / `K` / `L` | `Num 1` / `Num 2` / `Num 3` |
| Skill / Ultimate / Assist | `U` / `I` / `O` | `Num 4` / `Num 5` / `Num 6` |
| Start / Back | `Enter` / `Esc` | `Num 0` / `Backspace` |

You can rebind any P1 key inside **`F1` → Settings → Local Keybinds (P1 / Guest)**. Duplicate assignments are flagged automatically, and **Reset Defaults** restores `WASD + JKL UIO`.

### System Hotkeys

| Key | Action |
|---|---|
| **`F1`** | Open / close overlay menu (`Play & P2P` · `Settings` · `Guide`) |
| **`F2`** | Show / hide bottom-center HUD pill |
| **`F3`** | Switch HUD between **Compact** and **Detailed** telemetry |

---

## 4. Stream Presets & Latency Tuning

Because Host-Stream sends rendered frames over P2P, keeping frame size small is the single biggest win for responsiveness on internet links:

| Preset | Resolution | FPS | JPEG Quality | Recommended For |
|---|---|---|---|---|
| **Low Latency (WAN)** *(default)* | `800×600` (Native) | `30 FPS` | `75%` (`4:2:2`) | Internet matches. BVN animates natively at `30 Hz`, so this matches original speed with minimal bandwidth. |
| **Balanced** | `800×600` (Native) | `60 FPS` | `82%` (`4:2:2`) | Fast Wi-Fi / low-ping broadband (`RTT < 35 ms`). |
| **Crisp LAN** | `1200×900` (HD) | `60 FPS` | `90%` (`4:4:4`) | Local LAN / gigabit fiber (`RTT < 15 ms`). |

### Built-in Low-Latency Optimizations
- **Adaptive Quality (ON by default):** Automatically steps effective JPEG quality down (floor `52%`) if RTT spikes above `100 ms`, packet loss reaches `2%`, jitter exceeds `25 ms`, or frames drop—and recovers gradually once the link stays clean. Your saved target quality is never overwritten.
- **Immediate Edge-Driven Guest Input:** Press/release edges are sent immediately over QUIC datagrams (no wait for the next 60 Hz tick) with a 4-frame action-button history to recover quick taps lost to isolated UDP drops.
- **Non-Blocking Double-Buffered GPU Readback:** Host captures frames asynchronously without stalling the main render thread.
- **Tight Audio Jitter Buffer & Presentation:** `Mailbox` VSync (with `Fifo` fallback), `desired_maximum_frame_latency = 1`, zero-copy raw video headers, and a capped ~75 ms remote audio buffer prevent bufferbloat.

> **Honest limitation:** Host-Stream always incurs roughly `RTT / 2 + encode/decode` delay for Guest inputs. For zero-lag local rendering under true fighting-game conditions, both peers need local deterministic simulation (tracked separately in `BleachVSNarutoRevamp`).

---

## 5. Reading the Bottom-Center HUD

The HUD sits at the **bottom-center** between P1 and P2 Qi gauges so HP bars and title text stay unobstructed.

- **Compact mode (`F3`):** `● Excellent · HOST P1 · Direct · 18ms · 30fps · F1 Menu · F3+`
- **Detailed mode (`F3`):** Adds jitter (`±ms`), estimated 1-way delay, active JPEG quality (`Q75%`), bitrate (`Mbps`), encode/decode time (`ms`), packet loss (`%`), dropped frames, local FPS, and RAM (`MB`).

| Health Badge | Meaning | What To Do |
|---|---|---|
| **● Excellent** | `Direct`, `RTT ≤ 45 ms`, low jitter/loss | Play normally; try `Balanced` if desired |
| **● Good** | `RTT ≤ 90 ms` or clean `Relay` | Keep `Low Latency (WAN)` preset |
| **● Fair** | `RTT 91–160 ms`, jitter `> 20 ms`, or loss `≥ 2%` | Confirm `Adaptive Quality` is ON; switch to Ethernet |
| **● Poor** | `RTT > 160 ms`, loss `≥ 5%`, or stalled stream | Check firewall/UDP, close heavy downloads, or retry host/guest |

---

## 6. Troubleshooting

- **`Invalid Room Code`:** Copy the entire `endpoint1...` line (line wraps from chat apps are stripped automatically, missing characters are not).
- **Stuck on `Relayed` / high ping:** Both routers' NAT blocked direct UDP hole punching. Allow UDP traffic for `bvn-reborn` in your firewall, or connect on the same LAN / closer network.
- **Guest sees `Waiting for Host video stream...`:** Confirm the Host did not minimize the window on an aggressive compositor and check `F1` → **Settings** (`Low Latency (WAN)`).
- **No sound on Guest:** Verify Host audio device is active (`TeeCpalAudioBackend` tees Host PCM output); check system volume/output device.
- **Need logs for a bug report:** Run `./bvn-reborn --debug` to log FPS, frame timings, RSS, and P2P path/telemetry details.

For OS installation instructions and package builds, see [INSTALL.md](INSTALL.md).
