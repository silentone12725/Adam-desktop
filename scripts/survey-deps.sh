#!/usr/bin/env bash
# survey-deps.sh — lists the shared libraries a Linux package still needs from the system.
#
# For every ELF file under DIR, the DT_NEEDED libraries that are neither shipped in DIR (by file name) nor part of the base
# every Linux system has (glibc, libgcc, libstdc++) are printed with the files that need them. It is a report, not a gate: its
# job is to show what a user's system must provide (OpenSSL 3, libcurl, libdbus, PulseAudio ...) so that nothing is a surprise
# on a distribution we did not build on. The output is what the release notes and the missing-library message must cover.
#
# Usage: scripts/survey-deps.sh DIR
set -euo pipefail

DIR="${1:?usage: survey-deps.sh DIR}"
command -v objdump >/dev/null || { echo "error: objdump (binutils) is required" >&2; exit 2; }

BASE='^(libc\.so\.6|libm\.so\.6|libdl\.so\.2|libpthread\.so\.0|librt\.so\.1|libresolv\.so\.2|libutil\.so\.1|libanl\.so\.1|ld-linux-x86-64\.so\.2|linux-vdso\.so\.1|libgcc_s\.so\.1|libstdc\+\+\.so\.6)$'

shipped="$(mktemp)"; needs="$(mktemp)"
trap 'rm -f "$shipped" "$needs"' EXIT
find "$DIR" \( -type f -o -type l \) -printf '%f\n' | sort -u > "$shipped"

while IFS= read -r -d '' f; do
    [ "$(head -c4 "$f" 2>/dev/null | od -An -c | tr -d ' ')" = '177ELF' ] || continue
    rel="${f#"$DIR"/}"
    objdump -p "$f" 2>/dev/null | awk '/NEEDED/ {print $2}' | while read -r lib; do
        printf '%s\t%s\n' "$lib" "$rel"
    done
done < <(find "$DIR" -type f -print0) | sort -u > "$needs"

echo "System libraries this package needs (not shipped in it, not glibc/libgcc/libstdc++):"
awk -F'\t' '{print $1}' "$needs" | sort -u | while read -r lib; do
    grep -qxF "$lib" "$shipped" && continue
    [[ "$lib" =~ $BASE ]] && continue
    users="$(awk -F'\t' -v l="$lib" '$1==l {print $2}' "$needs" | head -3 | tr '\n' ' ')"
    n="$(awk -F'\t' -v l="$lib" '$1==l' "$needs" | wc -l)"
    printf '  %-28s %3d file(s): %s\n' "$lib" "$n" "$users"
done
