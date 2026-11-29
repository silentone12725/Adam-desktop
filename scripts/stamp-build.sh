#!/bin/sh
# Writes electron/build-info.json (gitignored) for the build about to be packaged.
#   scripts/stamp-build.sh [--channel nightly|release]
# Channel precedence: --channel (or ADAM_CHANNEL), then the CI ref (GITHUB_REF_NAME), then the attached branch
# (git symbolic-ref), else "unknown". A detached or missing branch never means "release".
# "commit" is the HEAD SHA at build time: source provenance, not a claim about the binary.
set -eu
repo=$(cd "$(dirname "$0")/.." && pwd)
out="${ADAM_BUILD_INFO:-$repo/electron/build-info.json}"

channel=""
while [ $# -gt 0 ]; do
    case "$1" in
        --channel) channel="${2:-}"; shift 2 ;;
        --channel=*) channel="${1#--channel=}"; shift ;;
        *) echo "usage: $0 [--channel nightly|release]" >&2; exit 2 ;;
    esac
done

[ -n "$channel" ] || channel="${ADAM_CHANNEL:-}"

from_ref() {
    case "$1" in
        nightly) echo nightly ;;
        main|v[0-9]*) echo release ;;
        *) echo unknown ;;
    esac
}
if [ -n "$channel" ]; then
    case "$channel" in nightly|release) ;; *) echo "stamp-build: unknown channel '$channel'" >&2; exit 2 ;; esac
elif [ -n "${GITHUB_REF_NAME:-}" ]; then
    channel=$(from_ref "$GITHUB_REF_NAME")
elif branch=$(git -C "$repo" symbolic-ref --short -q HEAD 2>/dev/null) && [ -n "$branch" ]; then
    channel=$(from_ref "$branch")
else
    channel=unknown
fi

commit=$(git -C "$repo" rev-parse HEAD 2>/dev/null || echo "")
dirty=false
if [ -n "$commit" ] && [ -n "$(git -C "$repo" status --porcelain --untracked-files=no 2>/dev/null)" ]; then dirty=true; fi
version=$(sed -n 's/^[[:space:]]*"version":[[:space:]]*"\([^"]*\)".*/\1/p' "$repo/electron/package.json" | head -1)
built=$(date -u +%Y-%m-%dT%H:%M:%SZ)

tmp="$out.tmp.$$"
printf '{"schema":1,"version":"%s","commit":"%s","dirty":%s,"channel":"%s","builtAt":"%s"}\n' \
    "$version" "$commit" "$dirty" "$channel" "$built" > "$tmp"
mv "$tmp" "$out"
echo "stamp-build: $channel $(printf "%.12s" "$commit")$([ "$dirty" = true ] && echo '+dirty')" >&2
