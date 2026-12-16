#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ASSET_PATH="${1:-${ROOT_DIR}/assets/game.swf}"
SWF_URL="https://raw.githubusercontent.com/naptestdev/bleach-vs-naruto-3.3/master/game.swf"
EXPECTED_SIZE=69431196
EXPECTED_BLOB_SHA1="159c1176515dd31ea24c9f1dbc856c7f8021d09d"

mkdir -p "$(dirname "${ASSET_PATH}")"

verify_swf() {
    python3 - "$1" "$EXPECTED_SIZE" "$EXPECTED_BLOB_SHA1" <<'PY'
import hashlib, os, sys
path, exp_size, exp_sha1 = sys.argv[1], int(sys.argv[2]), sys.argv[3]
data = open(path, "rb").read()
if len(data) != exp_size:
    raise SystemExit(f"size mismatch: got {len(data)}, expected {exp_size}")
blob = f"blob {len(data)}\0".encode("ascii") + data
sha1 = hashlib.sha1(blob).hexdigest()
if sha1 != exp_sha1:
    raise SystemExit(f"git-blob sha1 mismatch: got {sha1}, expected {exp_sha1}")
print(f"Verified {path}: {len(data)} bytes, git-blob sha1 {sha1}")
PY
}

if [[ -f "${ASSET_PATH}" ]]; then
    if verify_swf "${ASSET_PATH}"; then
        exit 0
    fi
    echo "Existing ${ASSET_PATH} failed verification; re-downloading..." >&2
    rm -f "${ASSET_PATH}"
fi

TMP_PATH="${ASSET_PATH}.part"
rm -f "${TMP_PATH}"
curl -fL --retry 3 -o "${TMP_PATH}" "${SWF_URL}"
verify_swf "${TMP_PATH}"
mv "${TMP_PATH}" "${ASSET_PATH}"
