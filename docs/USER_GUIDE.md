# User Guide

## Playing online

Both players need this app in the same version and the same `game.swf` (3.3).

1. **Host:** press **F1** → **Create room** → **Copy invitation**, and paste it into a chat with your friend.
2. **Guest:** copy the whole message, press **F1** → **Paste invitation and join**. The app finds the room code in it.
3. After a short preparation both of you are at character select. The host is P1 and the guest is P2. Both use the keys shown under F1 → Controls.

**Rematch** (F1) takes both players back to character select in the same room. Closing the room returns you to the normal offline game with your own save data. Online matches start from a clean save on both sides, so unlocks and settings from your own save do not apply there.

An online match cannot be paused by opening the F1 menu: the game goes on for your friend, and your fighter stands still.

## Input delay and ping

Both computers must know both players' keys before showing a frame, so every key press is held back by a few frames. The app starts from the measured ping (at least 3 frames, 50 ms) and then follows the connection during the match: up to 6 frames (100 ms) when inputs arrive late, back down after about ten calm seconds. A match that starts above 6 because of a long ping keeps that limit. The host can fix the delay by hand under F1 → Settings.

| Ping | What to expect |
|---|---|
| up to about 60 ms | Comfortable |
| 60 to 120 ms | Playable, noticeably heavier |
| above 120 ms | Sluggish; combos are hard to time |

These ranges are estimates. If the game often shows "Waiting for your opponent", fix the delay at 7 or 8; a wired connection helps more than anything else. The status line (F2) counts pauses in the last minute and says whether the connection or one of the computers caused them.

## Direct mode (LAN / Tailscale) and custom relay

By default, the app uses `iroh` relays only to introduce both computers and then upgrades to a direct UDP path (up to 4 seconds are given during room setup for this upgrade to complete before locking the initial delay). The **F2** status line shows **`(Direct)`** or **`(Relay)`** next to the ping.

If your network forces traffic through a relay with high ping, or if both players are on the same router/LAN:

- **Direct only — LAN / Tailscale** (`F1 → Settings`): skips internet relays completely and uses LAN, Tailscale, ZeroTier, or port-forwarded IP addresses. When the host creates a room in this mode, the waiting screen shows whether a Tailscale IP (`100.x.y.z`) or only a LAN IP was detected. Guests pasting a relay-free invitation automatically switch to direct mode.
- **Custom relay** (`F1 → Settings`): enter your own `iroh-relay` HTTPS URL (`https://...`) to replace the default public relays. Leave empty for automatic nearest-relay selection.

For step-by-step Tailscale setup (using free separate accounts via *Share machine*) and LAN play, see [docs/TAILSCALE_SETUP.md](TAILSCALE_SETUP.md).

## Controls

| Action | You (online, or P1 offline) | P2 on the same computer | Gamepad |
|---|---|---|---|
| Move | `W` `A` `S` `D` | Arrow keys | D-pad or left stick |
| Attack / Jump / Dash | `J` / `K` / `L` | Numpad `1` / `2` / `3` | West / South / East |
| Skill / Ultimate / Assist | `U` / `I` / `O` | Numpad `4` / `5` / `6` | North / right shoulder / left shoulder |
| Start / Back | `Enter` / `Esc` | Numpad `0` / `Backspace` | Start / Select |
| Room menu | `F1` | | Guide, or click the right stick |
| Connection status | `F2` | | |

In the room menu, move with the arrow keys or D-pad, confirm with `Enter` or South, and close with `Esc` or East.

## When something goes wrong

- **"The two computers have different game.swf files":** one of you has another version of the game. Use the same file on both sides.
- **"The two computers run different versions of this app":** update both.
- **"No room code found":** copy the whole invitation again.
- **"The two games went out of sync":** the app stopped the match because the two games no longer agreed. Choose **Rematch** to go on. A replay was saved in the `desync` folder of the app's data directory (`~/.local/share/bvn-reborn/desync` on Linux, `%LOCALAPPDATA%\bvn-reborn\desync` on Windows); please attach the files from both computers to a bug report.
- **"The computers could not connect directly":** the match runs through a relay, which adds a lot of ping. VPNs (including Cloudflare WARP) are the usual cause; turn them off on both sides and rejoin. If strict NAT/CGNAT still blocks hole-punching, use **Tailscale** with **Direct only — LAN / Tailscale** enabled (see [docs/TAILSCALE_SETUP.md](TAILSCALE_SETUP.md)).
- **Cannot connect:** allow UDP for the app in the firewall on both sides, then try with the other player hosting.
- **Logs:** start the app with `--debug`.
