#!/usr/bin/env bash
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/bin"
sed -n '/^ *run: |$/,$p' "$root/.github/workflows/release-pr.yml" | tail -n +2 | sed 's/^ \{10\}//' >"$work/step.sh"
grep -q 'gh pr create' "$work/step.sh" || { echo "FAIL no step found in release-pr.yml"; exit 1; }

cat >"$work/bin/gh" <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
what="$1 $2"
filter=
while [ $# -gt 0 ]; do
  if [ "$1" = --jq ]; then filter=$2; fi
  shift
done
case $what in
  "pr list") jq -r "$filter" <<<"$PRS" ;;
  "pr create") touch "$CREATED"; echo https://example.test/new ;;
  api*) jq -r "$filter" <<<"{\"ahead_by\": $AHEAD}" ;;
  *) echo "unexpected gh $what" >&2; exit 1 ;;
esac
STUB
chmod +x "$work/bin/gh"

fail=0
expect() {
  local name=$1 created=$2 text=$3 ahead=$4 prs=$5 out got=no
  rm -f "$work/created"
  out=$(PATH="$work/bin:$PATH" CREATED="$work/created" PRS="$prs" AHEAD="$ahead" \
    GH_REPO=owner/repo TITLE="chore: release" bash -e "$work/step.sh" 2>&1) || out="exit $?: $out"
  if [ -e "$work/created" ]; then got=yes; fi
  if [ "$got" = "$created" ] && [[ $out == *"$text"* ]]; then
    echo "ok   $name"
  else
    echo "FAIL $name: created=$got, output: $out"
    fail=1
  fi
}

own='{"url": "https://example.test/own", "isCrossRepository": false}'
fork='{"url": "https://example.test/fork", "isCrossRepository": true}'
expect "opens the PR when there is none" yes "Opened https://example.test/new" 3 "[]"
expect "keeps the PR that is open" no "already open: https://example.test/own" 3 "[$own]"
expect "opens the PR next to one from a fork" yes "Opened https://example.test/new" 3 "[$fork]"
expect "finds the own PR among forks" no "already open: https://example.test/own" 3 "[$fork, $own]"
expect "does nothing when next is not ahead" no "no commits ahead" 0 "[]"

exit "$fail"
