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
WITH_SWF=0
NO_DESKTOP=0
DRY_RUN=0
UNINSTALL=0
PURGE=0
TMP_DIR=""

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
  --with-swf           Also fetch & verify standalone BVN 3.3 game.swf into cache
  --no-desktop         Skip creating ~/.local/share/applications/bvn-reborn.desktop
  --dry-run            Print planned steps without modifying any files
  --uninstall          Remove installed binary, helper script, and .desktop shortcut
  --purge              With --uninstall, also remove cached game.swf, config, and saves
  -h, --help           Show this help message

Examples:
  curl -fsSL https://raw.githubusercontent.com/AtelierMizumi/BleachVSNarutoReborn/main/scripts/install.sh | bash
  curl -fsSL https://raw.githubusercontent.com/AtelierMizumi/BleachVSNarutoReborn/main/scripts/install.sh | bash -s -- --with-swf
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
    --with-swf)
      WITH_SWF=1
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
    || die "Failed to query latest release from GitHub API (${api_url}). Try passing --version v0.1.0."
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
  (cd "${TMP_DIR}/src" && cargo build --release -p bvn-app)
  mkdir -p "${INSTALL_DIR}" "${DATA_DIR}"
  cp "${TMP_DIR}/src/target/release/${BIN_NAME}" "${INSTALL_DIR}/${BIN_NAME}"
  chmod +x "${INSTALL_DIR}/${BIN_NAME}"
  cp "${TMP_DIR}/src/scripts/fetch-swf.sh" "${DATA_DIR}/fetch-swf.sh"
  chmod +x "${DATA_DIR}/fetch-swf.sh"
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
      if [[ "${WITH_SWF}" -eq 1 ]]; then
        log "[dry-run] Would fetch & verify game.swf -> ${CACHE_DIR}/game.swf"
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

  mkdir -p "${INSTALL_DIR}" "${DATA_DIR}"
  cp "${extracted_bin}" "${INSTALL_DIR}/${BIN_NAME}"
  chmod +x "${INSTALL_DIR}/${BIN_NAME}"
  log "Installed binary -> ${INSTALL_DIR}/${BIN_NAME}"

  local extracted_helper
  extracted_helper="$(find "${TMP_DIR}" -type f -name "fetch-swf.sh" | head -n 1 || true)"
  if [[ -n "${extracted_helper}" ]]; then
    cp "${extracted_helper}" "${DATA_DIR}/fetch-swf.sh"
    chmod +x "${DATA_DIR}/fetch-swf.sh"
  fi

  if [[ "${NO_DESKTOP}" -eq 0 ]]; then
    mkdir -p "${APPS_DIR}"
    cat > "${APPS_DIR}/bvn-reborn.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=${APP_NAME}
Comment=Native Rust port of Bleach vs Naruto 3.3 with P2P multiplayer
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
    install_linux_binary
    ;;
  Darwin)
    install_macos_source
    ;;
  *)
    die "Unsupported OS '${OS}'. On Windows, use scripts/install.ps1."
    ;;
esac

if [[ "${DRY_RUN}" -eq 0 && "${WITH_SWF}" -eq 1 ]]; then
  local_cache_swf="${CACHE_DIR}/game.swf"
  if [[ -x "${DATA_DIR}/fetch-swf.sh" ]] && command -v python3 >/dev/null 2>&1; then
    log "Fetching & verifying standalone Bleach vs Naruto 3.3 game.swf..."
    bash "${DATA_DIR}/fetch-swf.sh" "${local_cache_swf}"
  else
    warn "Skipping --with-swf because python3 or fetch-swf.sh is unavailable."
  fi
fi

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
  if [[ "${WITH_SWF}" -eq 0 ]]; then
    log "Guests do not need game.swf. Hosts/Offline players can run:"
    log "  bash ${DATA_DIR}/fetch-swf.sh ${CACHE_DIR}/game.swf"
  fi
fi
