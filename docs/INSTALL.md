# Installation Guide — Bleach vs Naruto 3.3 Reborn

This guide covers automated one-line installers, manual archive installs, OS runtime dependencies, SWF setup, GPU/P2P tuning, and clean uninstallation across **Linux**, **Windows**, and **macOS**.

---

## Which Mode Do You Need?

| Role | `game.swf` Required? | Recommended Install |
|---|---|---|
| **Offline 1P / Local 2P / P2P Host** | **Yes** (once per machine) | Install app + `--with-swf` / `-WithSwf` |
| **Online P2P Guest (Joining a Host)** | **No** (Host streams video & audio) | Install app only |

---

## Linux (`x86_64`)

### 1. Arch Linux (Native `PKGBUILD` / `makepkg` — Recommended for Arch)

On Arch Linux (and derivatives like EndeavourOS / CachyOS / Garuda), the repo ships idiomatic `PKGBUILD` packages under [`packaging/arch/`](../packaging/arch/) managed cleanly by `pacman`:

- **`bvn-reborn` (Recommended — Native Source Package):** Compiles against your Arch system's current `openssl` (`libssl.so.4`), `glibc`, and `alsa-lib`, avoiding OpenSSL `libssl.so.3` vs `.so.4` mismatches from Ubuntu-built binaries:
  ```bash
  git clone --depth 1 https://github.com/AtelierMizumi/BleachVSNarutoReborn.git
  cd BleachVSNarutoReborn/packaging/arch/bvn-reborn
  makepkg -si
  ```
- **`bvn-reborn-bin` (Prebuilt Binary Package):** Faster install without compiling Rust (`makepkg -si` inside `packaging/arch/bvn-reborn-bin`). Note: if `ldd` reports missing `libssl.so.3`, install `openssl-3` or use `bvn-reborn` above.

Post-install on Arch:
- **Online Guest (no `game.swf` required):** Run `bvn-reborn` (or launch from KDE/GNOME application menu).
- **Host / Offline:** Fetch & verify `game.swf` once into your user cache:
  ```bash
  bash /usr/share/bvn-reborn/fetch-swf.sh ~/.cache/bvn-reborn/game.swf
  ```
- **Clean uninstall:**
  ```bash
  sudo pacman -Rns bvn-reborn   # or bvn-reborn-bin
  ```

### 2. One-Line Installer (Ubuntu / Debian / Fedora / Generic Linux)

**For Host / Offline (installs binary, `.desktop` shortcut, and verified `game.swf`):**
```bash
curl -fsSL https://raw.githubusercontent.com/AtelierMizumi/BleachVSNarutoReborn/main/scripts/install.sh | bash -s -- --with-swf
```

**For Online Guest only (no `game.swf` downloaded):**
```bash
curl -fsSL https://raw.githubusercontent.com/AtelierMizumi/BleachVSNarutoReborn/main/scripts/install.sh | bash
```

What `install.sh` does:
- Downloads the latest `bvn-reborn-*-linux-x86_64.tar.gz` and verifies its `SHA256SUMS` hash.
- Installs `bvn-reborn` to `~/.local/bin/bvn-reborn` (override with `--dir <PATH>`).
- Adds a desktop launcher at `~/.local/share/applications/bvn-reborn.desktop` (skip with `--no-desktop`).
- With `--with-swf`, downloads and verifies `game.swf` (exact size `69,431,196` bytes + Git blob SHA-1) to `~/.cache/bvn-reborn/game.swf`.

If `~/.local/bin` is not in your `PATH` yet:
```bash
# fish
fish_add_path ~/.local/bin

# bash
echo 'export PATH="$HOME/.local/bin:$PATH"' >> ~/.bashrc && source ~/.bashrc

# zsh
echo 'export PATH="$HOME/.local/bin:$PATH"' >> ~/.zshrc && source ~/.zshrc
```

### 3. Linux Runtime Libraries

Prebuilt binaries dynamically link standard Vulkan/Wayland/X11/ALSA libraries. Most desktop distributions already include them; if missing on a minimal install:

- **Arch Linux:**
  ```bash
  sudo pacman -S --needed vulkan-icd-loader alsa-lib libxkbcommon wayland
  ```
- **Ubuntu / Debian:**
  ```bash
  sudo apt-get update && sudo apt-get install -y \
    libasound2t64 libxkbcommon0 libwayland-client0 libvulkan1 libx11-6
  ```
- **Fedora:**
  ```bash
  sudo dnf install -y vulkan-loader alsa-lib libxkbcommon libwayland-client libX11
  ```

### 4. Manual Linux Install

1. Download `bvn-reborn-vX.Y.Z-linux-x86_64.tar.gz` from [GitHub Releases](https://github.com/AtelierMizumi/BleachVSNarutoReborn/releases).
2. Extract and run:
   ```bash
   tar -xzf bvn-reborn-v0.1.0-linux-x86_64.tar.gz
   cd bvn-reborn-v0.1.0-linux-x86_64
   bash scripts/fetch-swf.sh   # optional: Host/Offline only
   ./bvn-reborn
   ```

### 5. Uninstall on Generic Linux

```bash
curl -fsSL https://raw.githubusercontent.com/AtelierMizumi/BleachVSNarutoReborn/main/scripts/install.sh | bash -s -- --uninstall
# Add --purge to also delete cached game.swf, config.toml, and Flash saves:
curl -fsSL https://raw.githubusercontent.com/AtelierMizumi/BleachVSNarutoReborn/main/scripts/install.sh | bash -s -- --uninstall --purge
```

---

## Windows 10 / 11 (`x86_64`)

### 1. One-Line PowerShell Installer (Recommended)

Open **PowerShell** (standard user, no Administrator needed):

**For Host / Offline (installs `bvn-reborn.exe`, Start Menu shortcut, User PATH, and verified `game.swf`):**
```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/AtelierMizumi/BleachVSNarutoReborn/main/scripts/install.ps1))) -WithSwf
```

**For Online Guest only (no `game.swf` downloaded):**
```powershell
irm https://raw.githubusercontent.com/AtelierMizumi/BleachVSNarutoReborn/main/scripts/install.ps1 | iex
```

What `install.ps1` does:
- Downloads `bvn-reborn-*-windows-x86_64.zip`, verifies its SHA-256 hash, and extracts into `%LOCALAPPDATA%\Programs\bvn-reborn`.
- Adds that folder to your User `PATH` (`-NoPath` to skip) and creates a **Start Menu** shortcut (`-NoShortcut` to skip).
- With `-WithSwf`, saves verified `game.swf` to `%LOCALAPPDATA%\bvn-reborn\game.swf` using pure .NET SHA-1/TLS 1.2 (no Python or `curl` needed).

### 2. Manual Windows Install

1. Download `bvn-reborn-vX.Y.Z-windows-x86_64.zip` from [GitHub Releases](https://github.com/AtelierMizumi/BleachVSNarutoReborn/releases) and extract it.
2. *(Host / Offline only)* Right-click `scripts\fetch-swf.ps1` → **Run with PowerShell** (or place your own `game.swf` into `assets\game.swf` next to `bvn-reborn.exe`).
3. Launch `bvn-reborn.exe`.

> **Windows SmartScreen & Firewall:** Because release binaries are unsigned open-source builds, Windows Defender SmartScreen may prompt once ("More info → Run anyway"). When hosting or joining an online match, allow UDP access in Windows Firewall so `iroh` QUIC hole punching can establish a **Direct P2P** path.

### 3. Uninstall on Windows

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/AtelierMizumi/BleachVSNarutoReborn/main/scripts/install.ps1))) -Uninstall
# Add -Purge to also delete cached game.swf, config, and saves
```

---

## macOS (Build from Source)

Prebuilt macOS bundles are not published yet, so install via Rust + Cargo:

1. Install Xcode Command Line Tools and JDK 17+ (needed by Ruffle's `playerglobals` build):
   ```bash
   xcode-select --install
   brew install openjdk@17
   ```
2. Install Rust if needed:
   ```bash
   curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
   ```
3. Clone and install (or run `install.sh` directly—it auto-detects macOS and runs the source build when `cargo` + `java` exist):
   ```bash
   git clone https://github.com/AtelierMizumi/BleachVSNarutoReborn.git
   cd BleachVSNarutoReborn
   cargo build --release -p bvn-app
   bash scripts/fetch-swf.sh   # optional: Host/Offline only
   ./target/release/bvn-reborn
   ```

---

## Troubleshooting & Performance Tuning

- **Dual-GPU Laptops (Linux Intel + NVIDIA/AMD):** Check which GPU was selected in the startup log (`graphics initialized gpu=...`). To force a discrete GPU:
  - NVIDIA PRIME: `__NV_PRIME_RENDER_OFFLOAD=1 __GLX_VENDOR_LIBRARY_NAME=nvidia bvn-reborn`
  - Mesa/AMD PRIME: `DRI_PRIME=1 bvn-reborn`
  - Or run `bvn-reborn --perf-log` and adjust **Stage Quality (`Low | Medium | High`)** inside the `F1` menu.
- **P2P Shows `Relayed` Instead of `Direct P2P`:** Both peers are behind symmetric/carrier-grade NATs, so `iroh` automatically routes encrypted QUIC traffic via the nearest relay (`Relayed` mode works out of the box without any setup). Lowering **Host Stream Quality** (`65–82%` JPEG in `F1`) reduces bandwidth on relayed connections.
- **Inspecting Runtime Logs:**
  - `./bvn-reborn --perf-log` prints `display_fps`, `swf_fps`, `tick`, `swf_render`, `egui_present`, `max_frame`, and `rss` every 2 seconds.
  - `./bvn-reborn --debug` enables debug-level app/runtime/network logs alongside `--perf-log`.
