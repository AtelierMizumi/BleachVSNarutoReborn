#!/usr/bin/env bash
# Tests scripts/install.sh against a fake release archive, a throwaway HOME and
# stub package managers. Nothing outside a temporary directory is touched.
set -uo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.." || exit
ROOT="$(mktemp -d)"
trap 'rm -rf "${ROOT:?}"' EXIT
FAILED=0

check() { # check <description> <command...>
  local what="$1"
  shift
  if "$@" >/dev/null 2>&1; then echo "ok   $what"; else echo "FAIL $what"; FAILED=1; fi
}

mkdir -p "$ROOT/pkg/bvn-reborn-test" "$ROOT/stubs"
printf '#!/bin/sh\necho stub\n' > "$ROOT/pkg/bvn-reborn-test/bvn-reborn"
chmod +x "$ROOT/pkg/bvn-reborn-test/bvn-reborn"
tar -C "$ROOT/pkg" -czf "$ROOT/app.tar.gz" bvn-reborn-test

for tool in apt-get pacman sudo; do
  # sudo runs the rest of its command line; package managers only record it.
  if [[ $tool == sudo ]]; then
    printf '#!/bin/sh\nexec "$@"\n' > "$ROOT/stubs/$tool"
  else
    printf '#!/bin/sh\necho "%s $*" >> "$STUB_LOG"\n' "$tool" > "$ROOT/stubs/$tool"
  fi
  chmod +x "$ROOT/stubs/$tool"
done

printf 'ID=ubuntu\nID_LIKE=debian\n' > "$ROOT/ubuntu"
printf 'ID=cachyos\nID_LIKE=arch\n' > "$ROOT/cachyos"

printf 'the real game' > "$ROOT/good.swf"
GOOD_SHA="$(sha256sum "$ROOT/good.swf" | cut -d' ' -f1)"

run() { # run <case> <os-release> [installer args...]; runs in an empty directory
  local name="$1" os="$2"
  shift 2
  H="$ROOT/$name"
  LOG="$H/stub.log"
  mkdir -p "$H/cwd"
  touch "$LOG"
  local repo="$PWD"
  (cd "$H/cwd" && env -u XDG_DATA_HOME -u XDG_CACHE_HOME -u XDG_CONFIG_HOME -u XDG_DOWNLOAD_DIR \
    HOME="$H" PATH="$ROOT/stubs:$PATH" STUB_LOG="$LOG" BVN_OS_RELEASE="$ROOT/$os" \
    BVN_SWF_SHA256="$GOOD_SHA" bash "$repo/scripts/install.sh" --archive "$ROOT/app.tar.gz" "$@") \
    > "$H/out.log" 2>&1
  STATUS=$?
}

run explicit ubuntu --swf "$ROOT/good.swf"
check "installs with --swf" test "$STATUS" -eq 0
check "binary installed" test -x "$H/.local/bin/bvn-reborn"
check "game copied to the cache the app searches" cmp "$ROOT/good.swf" "$H/.cache/bvn-reborn/game.swf"
check "ubuntu uses apt-get -y" grep -q '^apt-get install -y' "$LOG"
check "ubuntu installs a Vulkan driver" grep -q 'mesa-vulkan-drivers' "$LOG"

run arch cachyos
check "installs without a game file" test "$STATUS" -eq 0
check "cachyos uses pacman without prompting" grep -q '^pacman -S --needed --noconfirm' "$LOG"
check "arch never refreshes the database alone" bash -c '! grep -q "pacman -Sy" "$1"' _ "$LOG"
check "arch does not request zlib (conflicts with zlib-ng-compat)" bash -c '! grep -Eq "^pacman .* zlib( |$)" "$1"' _ "$LOG"
check "says how to add the game later" grep -q -- '--swf' "$H/out.log"

mkdir -p "$ROOT/found/Downloads"
cp "$ROOT/good.swf" "$ROOT/found/Downloads/game.swf"
run found ubuntu
check "finds game.swf in Downloads" cmp "$ROOT/good.swf" "$H/.cache/bvn-reborn/game.swf"

printf 'another game' > "$ROOT/bad.swf"
run wrong ubuntu --swf "$ROOT/bad.swf"
check "rejects a different game.swf" test "$STATUS" -ne 0
check "does not copy a rejected file" test ! -e "$H/.cache/bvn-reborn/game.swf"

run nodeps ubuntu --no-deps
check "--no-deps skips the package manager" test ! -s "$LOG"

[[ $FAILED -eq 0 ]] && echo "all passed"
exit "$FAILED"
