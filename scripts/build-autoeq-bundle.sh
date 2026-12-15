#!/usr/bin/env bash
# Builds the baked-in AutoEQ presets (engine/core/autoeq/bundle/autoeq-presets.bin.gz) from autoeq.app and records its SHA-256 in
# autoeq-bundle.lock. Release-time only: routine builds embed no bundle, or the pinned asset downloaded with --fetch.
# Before the first published bundle, confirm each data source's redistribution terms (oratory1990, crinacle, Innerfidelity, Rtings...).
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
out="$root/engine/core/autoeq/bundle/autoeq-presets.bin.gz"
lock="$root/autoeq-bundle.lock"
if [ "${1:-}" = "--fetch" ]; then
  url="$(sed -n 's/^url=//p' "$lock")"; sum="$(sed -n 's/^sha256=//p' "$lock")"
  [ -n "$url" ] && [ -n "$sum" ] || { echo "no pinned bundle in $lock"; exit 0; }
  curl -fsSL "$url" -o "$out.tmp"
  echo "$sum  $out.tmp" | sha256sum -c - && mv "$out.tmp" "$out"
  exit 0
fi
(cd "$root/engine" && go run ./core/autoeq/bundlegen -out "$out" "${@}")
sum="$(sha256sum "$out" | cut -d' ' -f1)"
printf 'date=%s\nsha256=%s\nurl=%s\n' "$(date -u +%F)" "$sum" "$(sed -n 's/^url=//p' "$lock" 2>/dev/null)" > "$lock"
echo "bundle written; publish $out as a release asset and set url= in $lock"
