#!/usr/bin/env bash
# build-engine-rs.sh — builds the Rust engine (engine-rs) into OUT_DIR, next to the same DRM inputs the Go engine uses.
#
# The Rust engine opens libdrm_client.so at run time (it is not linked), looking in the engine's own folder first, so the
# library is copied into OUT_DIR as for the Go engine, with the Android linker shim and stubs.
#
# Usage: scripts/build-engine-rs.sh OUT_DIR [extra cargo build flags...]
#   scripts/build-engine-rs.sh electron/dist/resources
#   ADAM_ENGINE_IMPL=rust npx electron electron/   # then runs it

set -euo pipefail

REPO="$(cd "$(dirname "$0")/.." && pwd)"
OUT="${1:?usage: build-engine-rs.sh OUT_DIR [cargo build flags...]}"
shift
mkdir -p "$OUT"
OUT="$(cd "$OUT" && pwd)"

cd "$REPO/engine-rs"
cargo build --release -p bad-apple-server "$@"
cp "${CARGO_TARGET_DIR:-target}/release/engine-rs" "$OUT/engine-rs"

# The DRM inputs, when they exist: without them the engine runs without DRM (AAC and music video only).
if [ -f "$REPO/drm/libdrm_client.so" ]; then
    cp "$REPO/drm/libdrm_client.so" "$OUT/"
    if [ -s "$REPO/drm/hybris-linker/q.so" ]; then
        mkdir -p "$OUT/hybris-linker" "$OUT/android-stubs"
        cp "$REPO/drm/hybris-linker/q.so" "$OUT/hybris-linker/"
        make -C "$REPO/drm" android-stubs >/dev/null
        cp "$REPO/drm/stubs/out/"*.so "$OUT/android-stubs/"
    fi
else
    echo "note: drm/libdrm_client.so not found — the engine will run without DRM" >&2
fi
echo "engine-rs → $OUT"
