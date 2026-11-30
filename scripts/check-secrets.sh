#!/bin/sh
# Fails when a key, certificate password or secret file is tracked by git. Used by scripts/lint.sh and by CI,
# so a mistaken `git add -f` cannot reach the remote unnoticed.
set -eu
repo=$(cd "$(dirname "$0")/.." && pwd)
leaked=$(git -C "$repo" ls-files | grep -iE '\.(pfx|p12|pwd|pem|key|jks|keystore|p8|ppk)$|(^|/)id_(rsa|ed25519|ecdsa)|^signing/|telemetry-secrets|\.dev\.vars$|^drm/files/|(^|/)MUSIC_TOKEN$|(^|/)\.env(\.|$)' | grep -viE '\.env\.example$' || true)
if [ -n "$leaked" ]; then
    echo "tracked files that must stay local:"
    echo "$leaked"
    exit 1
fi
