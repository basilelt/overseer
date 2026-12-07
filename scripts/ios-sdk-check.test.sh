#!/usr/bin/env bash
set -uo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
fail=0

expect() {
  local want=$1 label=$2
  shift 2
  if "$root/scripts/ios-sdk-check.sh" "$@" >"$work/out" 2>&1; then got=pass; else got=fail; fi
  if [ "$got" = "$want" ]; then
    echo "ok   $label"
  else
    echo "FAIL $label: $want expected"
    cat "$work/out"
    fail=1
  fi
}

expect pass "iOS 27 passes after the deadline" 27.0 2027-06-01
expect pass "iOS 28.1 passes" 28.1 2027-06-01
expect pass "iOS 26.5 only warns before the deadline" 26.5 2026-12-07
if grep -q '::warning' "$work/out"; then echo "ok   the early build is flagged"; else echo "FAIL the early build is flagged"; fail=1; fi
expect fail "iOS 26.5 fails on the deadline" 26.5 2027-04-01
if grep -q '::error.*iOS SDK 26.5' "$work/out"; then echo "ok   the error names the SDK"; else echo "FAIL the error names the SDK"; fail=1; fi

exit "$fail"
