#!/usr/bin/env bash
# Tests of the QA sandbox helpers on any host: launcher and binary resolution, stub start time, drive.py browser search.
set -uo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
fail=0

check() {
  if [ "$2" = "$3" ]; then echo "ok   $1"; else echo "FAIL $1: want '$2', got '$3'"; fail=1; fi
}

py=$(command -v python3)
mkdir -p "$work/nosetsid" "$work/fakesetsid"
ln -s "$py" "$work/nosetsid/python3"
printf '#!/bin/sh\nexec "$@"\n' > "$work/fakesetsid/setsid"
chmod +x "$work/fakesetsid/setsid"

check "launcher is setsid when installed" setsid \
  "$(PATH="$work/fakesetsid:/usr/bin:/bin" "$root/scripts/qa/sandbox.sh" launcher)"
check "launcher falls back to python3 without setsid" python3 \
  "$(PATH="$work/nosetsid" /bin/sh "$root/scripts/qa/sandbox.sh" launcher)"

check "binary honours CARGO_TARGET_DIR" "$work/tgt/debug/overseer" \
  "$(CARGO_TARGET_DIR="$work/tgt" "$root/scripts/qa/sandbox.sh" bin)"
check "desktop binary honours CARGO_TARGET_DIR" "$work/tgt/debug/overseer-app" \
  "$(CARGO_TARGET_DIR="$work/tgt" "$root/scripts/qa/sandbox.sh" app-bin)"
check "QA_DIR defaults to the cache dir, never /tmp" "$work/xdg/sbqa" \
  "$(env -u QA_DIR XDG_CACHE_HOME="$work/xdg" "$root/scripts/qa/sandbox.sh" dir)"
check "QA_DIR falls back to ~/.cache without XDG_CACHE_HOME" "$work/h/.cache/sbqa" \
  "$(env -u QA_DIR -u XDG_CACHE_HOME HOME="$work/h" "$root/scripts/qa/sandbox.sh" dir)"
check "QA_DIR overrides the default" "$work/qa" "$(QA_DIR="$work/qa" "$root/scripts/qa/sandbox.sh" dir)"
check "drive.py defaults to the same dir" "$work/xdg/sbqa" \
  "$(cd "$root/scripts/qa" && env -u QA_DIR XDG_CACHE_HOME="$work/xdg" python3 -c 'import sys, types; sys.modules["playwright"] = types.ModuleType("playwright"); m = types.ModuleType("playwright.sync_api"); m.sync_playwright = None; sys.modules["playwright.sync_api"] = m; import drive; print(drive.D)')"
stub_pw='import sys, types; sys.modules["playwright"] = types.ModuleType("playwright"); m = types.ModuleType("playwright.sync_api"); m.sync_playwright = None; sys.modules["playwright.sync_api"] = m; import drive'
check "drive.py explains a WebKit cross-origin error as a harness problem" 1 \
  "$(cd "$root/scripts/qa" && python3 -c "$stub_pw; print(int('QA harness' in drive.annotate('Fetch API cannot load http://127.0.0.1:1/v1/folders due to access control checks.')))")"
check "drive.py leaves other errors alone" "boom" \
  "$(cd "$root/scripts/qa" && python3 -c "$stub_pw; print(drive.annotate('boom'))")"
check "QA_DISPLAY accepts a bare number" 97 "$(QA_DISPLAY=97 "$root/scripts/qa/sandbox.sh" display)"
check "QA_DISPLAY accepts a leading colon" 97 "$(QA_DISPLAY=:97 "$root/scripts/qa/sandbox.sh" display)"
check "QA_PATH_FIRST puts a directory before the stubs on the daemon PATH" "$work/mybin:$root/tests/stubs" \
  "$(QA_PATH_FIRST="$work/mybin" "$root/scripts/qa/sandbox.sh" daemon-path | cut -d: -f1,2)"
check "QA_STUBS keeps only the named stubs on the daemon PATH" "claude gh" \
  "$(QA_DIR="$work/qa" QA_STUBS="claude gh" "$root/scripts/qa/sandbox.sh" daemon-path >/dev/null && ls "$work/qa/stubs" | tr '\n' ' ' | sed 's/ $//')"
check "daemon PATH has the stubs first and Homebrew when present" "$root/tests/stubs" \
  "$("$root/scripts/qa/sandbox.sh" daemon-path | cut -d: -f1)"

cfg=$work/cfg
mkdir -p "$cfg" "$work/home"
printf '#!/bin/sh\necho "$@" >> "%s/hooks"\n' "$work" > "$work/overseer"
chmod +x "$work/overseer"
{ sleep 1; echo busy; sleep 1.3; echo task; echo untask; sleep 1; } |
  CLAUDE_CONFIG_DIR=$cfg SB_STUB_LOG=$work/stub.log SB_BIN=$work/overseer \
    "$root/tests/stubs/claude" > /dev/null &
stub=$!
sleep 0.5
first=$(sed 's/.*"startedAt":\([0-9]*\).*/\1/' "$cfg"/sessions/*.json)
sleep 2
second=$(sed 's/.*"startedAt":\([0-9]*\).*/\1/' "$cfg"/sessions/*.json)
check "stub startedAt stable across status writes" "$first" "$second"
wait "$stub"
check "stub task and untask emit TaskCreated and TaskCompleted" "2" \
  "$(grep -c 'hook claude Task\(Created\|Completed\)' "$work/hooks")"

mkdir -p "$work/pw/playwright" "$work/cache/chromium_headless_shell-9/chrome-headless-shell-mac-arm64"
: > "$work/pw/playwright/__init__.py"
echo 'sync_playwright = None' > "$work/pw/playwright/sync_api.py"
exe=$work/cache/chromium_headless_shell-9/chrome-headless-shell-mac-arm64/chrome-headless-shell
printf '#!/bin/sh\n' > "$exe"
chmod +x "$exe"
mkdir -p "$work/mac/Library/Caches"
ln -s "$work/cache" "$work/mac/Library/Caches/ms-playwright"
got=$(HOME=$work/mac PLAYWRIGHT_BROWSERS_PATH= PYTHONPATH="$work/pw:$root/scripts/qa" \
  python3 -c 'import drive; print(drive.newest_chromium())')
check "drive.py searches ~/Library/Caches/ms-playwright" "$work/mac/Library/Caches/ms-playwright/chromium_headless_shell-9/chrome-headless-shell-mac-arm64/chrome-headless-shell" "$got"

check "desktop puts the daemon binary on the app PATH" "1" \
  "$(grep -c 'ln -sf "$BIN" "$D/appbin/overseer"' "$root/scripts/qa/sandbox.sh")"

if command -v node > /dev/null; then
  node "$root/scripts/qa/shim.test.mjs" | tee "$work/shim.out"
  grep -q '^FAIL' "$work/shim.out" && fail=1
else
  echo "skip shim tests: node not installed"
fi

exit $fail
