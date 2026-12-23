#!/usr/bin/env bash
set -euo pipefail

REPO="AtelierMizumi/BleachVSNarutoReborn"
APP_NAME="Bleach vs Naruto 3.3 Reborn"
BIN_NAME="bvn-reborn"

VERSION="latest"
INSTALL_DIR="${BVN_INSTALL_DIR:-${HOME}/.local/bin}"
DATA_DIR="${XDG_DATA_HOME:-${HOME}/.local/share}/bvn-reborn"
APPS_DIR="${XDG_DATA_HOME:-${HOME}/.local/share}/applications"
CACHE_DIR="${XDG_CACHE_HOME:-${HOME}/.cache}/bvn-reborn"
ARCHIVE_PATH=""
NO_DESKTOP=0
DRY_RUN=0
UNINSTALL=0
PURGE=0
TMP_DIR=""
SWF_PATH=""
NO_DEPS=0
# The game build both players need (Bleach vs Naruto 3.3).
SWF_SHA256="${BVN_SWF_SHA256:-c10533a4491110816093c19861ee496e173eaf402818f4c58aaf5a94992b435d}"
OS_RELEASE="${BVN_OS_RELEASE:-/etc/os-release}"

cleanup() {
  if [[ -n "${TMP_DIR}" && -d "${TMP_DIR}" ]]; then
    rm -rf "${TMP_DIR}"
  fi
}
trap cleanup EXIT

usage() {
  cat <<'EOF'
Bleach vs Naruto 3.3 Reborn — Cross-Platform Unix Installer

Usage:
  install.sh [OPTIONS]

Options:
  --version <vX.Y.Z>   Release tag to install (default: latest)
  --dir <PATH>         Binary install directory (default: ~/.local/bin)
  --archive <PATH>     Install from a local .tar.gz archive (offline/testing)
  --swf <PATH>         Your game.swf (default: look here and in Downloads)
  --no-deps            Do not install system libraries with apt or pacman
  --no-desktop         Skip creating ~/.local/share/applications/bvn-reborn.desktop
  --dry-run            Print planned steps without modifying any files
  --uninstall          Remove installed binary and .desktop shortcut
  --purge              With --uninstall, also remove cached game.swf, config, and saves
  -h, --help           Show this help message

Examples:
  curl -fsSL https://raw.githubusercontent.com/AtelierMizumi/BleachVSNarutoReborn/main/scripts/install.sh | bash
  ./scripts/install.sh --uninstall
EOF
}

log() { printf '[bvn-install] %s\n' "$*"; }
warn() { printf '[bvn-install] WARN: %s\n' "$*" >&2; }
die() { printf '[bvn-install] ERROR: %s\n' "$*" >&2; exit 1; }

require_cmd() {
  command -v "$1" >/dev/null 2>&1 || die "Required command '$1' not found. Please install it first."
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --version)
      [[ $# -ge 2 ]] || die "--version requires an argument"
      VERSION="$2"
      shift 2
      ;;
    --dir)
      [[ $# -ge 2 ]] || die "--dir requires an argument"
      INSTALL_DIR="$2"
      shift 2
      ;;
    --archive)
      [[ $# -ge 2 ]] || die "--archive requires an argument"
      ARCHIVE_PATH="$2"
      shift 2
      ;;
    --swf)
      [[ $# -ge 2 ]] || die "--swf requires an argument"
      SWF_PATH="$2"
      shift 2
      ;;
    --no-deps)
      NO_DEPS=1
      shift
      ;;
    --no-desktop)
      NO_DESKTOP=1
      shift
      ;;
    --dry-run)
      DRY_RUN=1
      shift
      ;;
    --uninstall)
      UNINSTALL=1
      shift
      ;;
    --purge)
      PURGE=1
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      die "Unknown option: $1 (run with --help for usage)"
      ;;
  esac
done

run_cmd() {
  if [[ "${DRY_RUN}" -eq 1 ]]; then
    log "[dry-run] $*"
  else
    "$@"
  fi
}

do_uninstall() {
  local bin_target="${INSTALL_DIR}/${BIN_NAME}"
  local desktop_target="${APPS_DIR}/bvn-reborn.desktop"
  local helper_target="${DATA_DIR}/fetch-swf.sh"

  log "Uninstalling ${APP_NAME}..."
  for p in "${bin_target}" "${desktop_target}" "${helper_target}"; do
    if [[ -e "${p}" || -L "${p}" ]]; then
      log "Removing ${p}"
      run_cmd rm -f "${p}"
    fi
  done
  if [[ -d "${DATA_DIR}" ]]; then
    run_cmd rmdir "${DATA_DIR}" 2>/dev/null || true
  fi

  if [[ "${PURGE}" -eq 1 ]]; then
    local cfg_dir="${XDG_CONFIG_HOME:-${HOME}/.config}/bvn-reborn"
    local save_dir="${XDG_DATA_HOME:-${HOME}/.local/share}/bvn-reborn/flash_storage"
    for dir in "${CACHE_DIR}" "${cfg_dir}" "${save_dir}"; do
      if [[ -d "${dir}" ]]; then
        log "Purging ${dir}"
        run_cmd rm -rf "${dir}"
      fi
    done
  else
    log "Preserved cached SWF, config, and saves (pass --purge to delete them)."
  fi

  log "Uninstall complete."
  exit 0
}

if [[ "${UNINSTALL}" -eq 1 ]]; then
  do_uninstall
fi

OS="$(uname -s)"
ARCH="$(uname -m)"

resolve_latest_tag() {
  require_cmd curl
  local api_url="https://api.github.com/repos/${REPO}/releases/latest"
  local json
  json="$(curl -fsSL -H "Accept: application/vnd.github+json" "${api_url}")" \
    || die "Failed to query latest release from GitHub API (${api_url}). Try passing --version v0.2.0."
  local tag
  tag="$(printf '%s\n' "${json}" | grep -m1 '"tag_name"' | sed -E 's/.*"tag_name"[[:space:]]*:[[:space:]]*"([^"]+)".*/\1/')"
  [[ -n "${tag}" ]] || die "Could not parse tag_name from GitHub API response. Pass --version <tag> explicitly."
  printf '%s' "${tag}"
}

sha256_verify() {
  local expected_file="$1"
  local archive_file="$2"
  local archive_base
  archive_base="$(basename "${archive_file}")"

  local expected_hash
  expected_hash="$(awk -v name="${archive_base}" '$2 == name || $2 == ("*" name) { print $1; exit }' "${expected_file}")"
  [[ -n "${expected_hash}" ]] || die "Checksum entry for ${archive_base} not found in ${expected_file}"

  local actual_hash=""
  if command -v sha256sum >/dev/null 2>&1; then
    actual_hash="$(sha256sum "${archive_file}" | awk '{print $1}')"
  elif command -v shasum >/dev/null 2>&1; then
    actual_hash="$(shasum -a 256 "${archive_file}" | awk '{print $1}')"
  else
    warn "Neither sha256sum nor shasum found; skipping SHA-256 verification."
    return 0
  fi

  if [[ "${actual_hash}" != "${expected_hash}" ]]; then
    die "SHA-256 mismatch for ${archive_base}: expected ${expected_hash}, got ${actual_hash}"
  fi
  log "SHA-256 verified: ${actual_hash}"
}

is_right_swf() {
  [[ -f "$1" ]] && [[ "$(sha256sum "$1" | awk '{print $1}')" == "${SWF_SHA256}" ]]
}

# The game is never downloaded: it is either named with --swf or already on this computer.
find_swf() {
  if [[ -n "${SWF_PATH}" ]]; then
    [[ -f "${SWF_PATH}" ]] || die "File not found: ${SWF_PATH}"
    is_right_swf "${SWF_PATH}" \
      || die "${SWF_PATH} is not the expected game.swf (SHA-256 ${SWF_SHA256}). Both players need the same file."
    return 0
  fi
  local downloads=""
  if command -v xdg-user-dir >/dev/null 2>&1; then
    downloads="$(xdg-user-dir DOWNLOAD 2>/dev/null || true)"
  fi
  local candidate
  for candidate in "${PWD}/game.swf" "${PWD}/assets/game.swf" \
    ${downloads:+"${downloads}/game.swf"} "${HOME}/Downloads/game.swf"; do
    if is_right_swf "${candidate}"; then
      SWF_PATH="${candidate}"
      return 0
    fi
  done
}

install_swf() {
  [[ -n "${SWF_PATH}" ]] || return 0
  run_cmd mkdir -p "${CACHE_DIR}"
  run_cmd cp "${SWF_PATH}" "${CACHE_DIR}/game.swf"
  log "Game file installed from ${SWF_PATH}"
}

install_linux_deps() {
  local family=""
  if [[ -r "${OS_RELEASE}" ]]; then
    family="$(. "${OS_RELEASE}" && printf '%s %s' "${ID:-}" "${ID_LIKE:-}")"
  fi
  local sudo=()
  [[ "$(id -u)" -eq 0 ]] || sudo=(sudo)

  # </dev/null: under `curl | bash` stdin is this script.
  case " ${family} " in
    *" arch "*)
      run_cmd "${sudo[@]}" pacman -S --needed --noconfirm \
        curl alsa-lib vulkan-icd-loader libxkbcommon libxkbcommon-x11 wayland \
        libx11 libxcursor libxi libxrandr zlib brotli zstd openssl-3 </dev/null \
        || die "pacman failed. Update the system with 'sudo pacman -Syu', then run this again."
      ;;
    *" debian "* | *" ubuntu "*)
      run_cmd "${sudo[@]}" apt-get update </dev/null || warn "apt-get update reported errors; continuing."
      # Ubuntu 24.04 renamed some libraries with a t64 suffix.
      local lib renamed=()
      for lib in libasound2 libssl3; do
        if command -v apt-cache >/dev/null 2>&1 && apt-cache show "${lib}t64" >/dev/null 2>&1; then
          renamed+=("${lib}t64")
        else
          renamed+=("${lib}")
        fi
      done
      run_cmd "${sudo[@]}" apt-get install -y \
        curl ca-certificates libudev1 libxkbcommon0 libxkbcommon-x11-0 libwayland-client0 \
        libvulkan1 mesa-vulkan-drivers libx11-6 libxcursor1 libxi6 libxrandr2 zlib1g \
        "${renamed[@]}" </dev/null \
        || die "apt-get failed; see the messages above."
      ;;
    *)
      warn "Unknown distribution; install Vulkan, ALSA, Wayland/X11 and OpenSSL 3 libraries yourself (docs/INSTALL.md)."
      ;;
  esac
}

check_linux_runtime() {
  local bin="${INSTALL_DIR}/${BIN_NAME}" missing
  missing="$(ldd "${bin}" 2>/dev/null | grep 'not found' || true)"
  [[ -z "${missing}" ]] || die "The program is installed but these libraries are missing:"$'\n'"${missing}"
  if ! compgen -G '/usr/share/vulkan/icd.d/*.json' >/dev/null \
    && ! compgen -G '/etc/vulkan/icd.d/*.json' >/dev/null; then
    warn "No Vulkan driver found. Install the one for your graphics card (vulkan-intel, vulkan-radeon, nvidia-utils or mesa-vulkan-drivers)."
  fi
}

install_macos_source() {
  log "Detected macOS (${ARCH}). Prebuilt macOS binaries are not yet published."
  if ! command -v cargo >/dev/null 2>&1 || ! command -v java >/dev/null 2>&1; then
    cat <<EOF

To build ${APP_NAME} from source on macOS:
  1. Install Xcode Command Line Tools:  xcode-select --install
  2. Install JDK 17+ (for Ruffle build): brew install openjdk@17
  3. Install Rust:                       curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
  4. Build & install:
     git clone https://github.com/${REPO}.git
     cd BleachVSNarutoReborn
     bash scripts/setup-ruffle.sh
     cargo install --path crates/bvn-app --locked

EOF
    exit 1
  fi

  TMP_DIR="$(mktemp -d)"

  if [[ "${DRY_RUN}" -eq 1 ]]; then
    log "[dry-run] Would clone https://github.com/${REPO}.git and run cargo build --release -p bvn-app"
    return 0
  fi

  require_cmd git
  log "Building from source with cargo (this takes several minutes on first build)..."
  git clone --depth 1 "https://github.com/${REPO}.git" "${TMP_DIR}/src"
  (cd "${TMP_DIR}/src" && bash scripts/setup-ruffle.sh && cargo build --release -p bvn-app)
  mkdir -p "${INSTALL_DIR}"
  cp "${TMP_DIR}/src/target/release/${BIN_NAME}" "${INSTALL_DIR}/${BIN_NAME}"
  chmod +x "${INSTALL_DIR}/${BIN_NAME}"
}

install_linux_binary() {
  [[ "${ARCH}" == "x86_64" || "${ARCH}" == "amd64" ]] \
    || die "Unsupported Linux architecture '${ARCH}'. Only x86_64 has prebuilt binaries; see docs/INSTALL.md to build from source."

  require_cmd tar

  if [[ -n "${ARCHIVE_PATH}" ]]; then
    [[ -f "${ARCHIVE_PATH}" ]] || die "Archive not found: ${ARCHIVE_PATH}"
    log "Installing from local archive: ${ARCHIVE_PATH}"
    TMP_DIR="$(mktemp -d)"

    local sibling_sums
    sibling_sums="$(dirname "${ARCHIVE_PATH}")/SHA256SUMS-linux-x86_64.txt"
    if [[ -f "${sibling_sums}" && "${DRY_RUN}" -eq 0 ]]; then
      sha256_verify "${sibling_sums}" "${ARCHIVE_PATH}"
    fi

    if [[ "${DRY_RUN}" -eq 1 ]]; then
      log "[dry-run] Would extract ${ARCHIVE_PATH} and install ${BIN_NAME} to ${INSTALL_DIR}/${BIN_NAME}"
      return 0
    fi
    tar -xzf "${ARCHIVE_PATH}" -C "${TMP_DIR}"
  else
    require_cmd curl
    if [[ "${VERSION}" == "latest" ]]; then
      if [[ "${DRY_RUN}" -eq 1 ]]; then
        VERSION="latest (resolved via GitHub API)"
      else
        VERSION="$(resolve_latest_tag)"
      fi
    fi

    local pkg_name="bvn-reborn-${VERSION}-linux-x86_64.tar.gz"
    local base_url="https://github.com/${REPO}/releases/download/${VERSION}"

    if [[ "${DRY_RUN}" -eq 1 ]]; then
      log "[dry-run] Would download ${base_url}/${pkg_name}"
      log "[dry-run] Would verify against SHA256SUMS-linux-x86_64.txt"
      log "[dry-run] Would install ${BIN_NAME} -> ${INSTALL_DIR}/${BIN_NAME}"
      if [[ "${NO_DESKTOP}" -eq 0 ]]; then
        log "[dry-run] Would create desktop entry -> ${APPS_DIR}/bvn-reborn.desktop"
      fi
      return 0
    fi

    TMP_DIR="$(mktemp -d)"

    log "Downloading ${pkg_name} (${VERSION})..."
    curl -fL --retry 3 -o "${TMP_DIR}/${pkg_name}" "${base_url}/${pkg_name}" \
      || die "Failed to download ${base_url}/${pkg_name}"
    if curl -fsSL --retry 2 -o "${TMP_DIR}/SHA256SUMS-linux-x86_64.txt" "${base_url}/SHA256SUMS-linux-x86_64.txt"; then
      sha256_verify "${TMP_DIR}/SHA256SUMS-linux-x86_64.txt" "${TMP_DIR}/${pkg_name}"
    else
      warn "SHA256SUMS-linux-x86_64.txt not found on release; continuing without checksum verification."
    fi
    tar -xzf "${TMP_DIR}/${pkg_name}" -C "${TMP_DIR}"
  fi

  local extracted_bin
  extracted_bin="$(find "${TMP_DIR}" -type f -name "${BIN_NAME}" | head -n 1)"
  [[ -n "${extracted_bin}" ]] || die "Extracted archive did not contain '${BIN_NAME}'"

  mkdir -p "${INSTALL_DIR}"
  cp "${extracted_bin}" "${INSTALL_DIR}/${BIN_NAME}"
  chmod +x "${INSTALL_DIR}/${BIN_NAME}"
  log "Installed binary -> ${INSTALL_DIR}/${BIN_NAME}"

  if [[ "${NO_DESKTOP}" -eq 0 ]]; then
    mkdir -p "${APPS_DIR}"
    cat > "${APPS_DIR}/bvn-reborn.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=${APP_NAME}
Comment=Play Bleach vs Naruto 3.3 with friends online
Exec=${INSTALL_DIR}/${BIN_NAME}
Categories=Game;ActionGame;
Terminal=false
StartupWMClass=bvn-reborn
EOF
    log "Created desktop entry -> ${APPS_DIR}/bvn-reborn.desktop"
  fi
}

case "${OS}" in
  Linux)
    find_swf
    [[ "${NO_DEPS}" -eq 1 ]] || install_linux_deps
    install_linux_binary
    install_swf
    [[ "${DRY_RUN}" -eq 1 ]] || check_linux_runtime
    ;;
  Darwin)
    install_macos_source
    ;;
  *)
    die "Unsupported OS '${OS}'. On Windows, use scripts/install.ps1."
    ;;
esac

if [[ "${DRY_RUN}" -eq 0 ]]; then
  if [[ ":${PATH}:" != *":${INSTALL_DIR}:"* ]]; then
    printf '\n'
    warn "${INSTALL_DIR} is not currently in your PATH."
    printf 'Add it to your shell config:\n'
    printf '  fish: fish_add_path %s\n' "${INSTALL_DIR}"
    printf '  bash: echo '\''export PATH="%s:$PATH"'\'' >> ~/.bashrc && source ~/.bashrc\n' "${INSTALL_DIR}"
    printf '  zsh:  echo '\''export PATH="%s:$PATH"'\'' >> ~/.zshrc && source ~/.zshrc\n\n' "${INSTALL_DIR}"
  fi

  log "Done! Run '${BIN_NAME}' (or '${INSTALL_DIR}/${BIN_NAME}') to launch."
  if [[ -z "${SWF_PATH}" ]]; then
    log "No game.swf found. Put it in ~/Downloads and run this again, pass --swf <file>,"
    log "or choose it on first launch. Both players need the same file."
  fi
fi
