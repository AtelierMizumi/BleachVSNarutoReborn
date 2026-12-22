#!/usr/bin/env bash
# Fetches the pinned Ruffle revision into third_party/ruffle and applies patches/ruffle/*.patch.
# Run once before `cargo build`; re-run with --force after changing a patch.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
REV=1ca47167315deb09c2305a52a74268f427124b2d
URL="${RUFFLE_GIT_URL:-https://github.com/ruffle-rs/ruffle.git}"
DIR=third_party/ruffle
STAMP="$REV $(cat patches/ruffle/*.patch | git hash-object --stdin)"
if [ "${1:-}" != "--force" ] && [ -f "$DIR/.bvn-stamp" ] && [ "$(cat "$DIR/.bvn-stamp")" = "$STAMP" ]; then
  echo "third_party/ruffle is up to date"; exit 0
fi
mkdir -p "$DIR"
[ -d "$DIR/.git" ] || git -C "$DIR" init -q
# Windows Git would otherwise rewrite line endings and the patches would not apply.
git -C "$DIR" config core.autocrlf false
# Some Ruffle test paths exceed the 260 characters Windows allows by default.
git -C "$DIR" config core.longpaths true
git -C "$DIR" fetch -q --depth 1 "$URL" "$REV"
git -C "$DIR" checkout -q -f "$REV"
for p in patches/ruffle/*.patch; do git -C "$DIR" apply --whitespace=nowarn "../../$p"; done
echo "$STAMP" > "$DIR/.bvn-stamp"
echo "Ruffle $REV ready in $DIR"
