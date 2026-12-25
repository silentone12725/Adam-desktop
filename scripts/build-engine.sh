#!/usr/bin/env bash
# build-engine.sh — builds the Go engine with in-process DRM into OUT_DIR.
#
# The engine MUST be built with CGO and the adamplay_backend tag: without it the
# DRM backend is a stub and the app silently falls back to AAC-only playback.
# It links libdrm_client.so and finds it at runtime next to itself via an $ORIGIN rpath,
# so it is copied into OUT_DIR too.
#
# Usage: scripts/build-engine.sh OUT_DIR [extra go build flags...]
#   scripts/build-engine.sh electron/dist/resources
#   scripts/build-engine.sh electron/dist/resources -ldflags="-w -s" -trimpath

set -euo pipefail

REPO="$(cd "$(dirname "$0")/.." && pwd)"
OUT="${1:?usage: build-engine.sh OUT_DIR [go build flags...]}"
shift
mkdir -p "$OUT"
OUT="$(cd "$OUT" && pwd)"

# Check for required DRM library
if [ ! -f "$REPO/drm/libdrm_client.so" ]; then
    echo "error: drm/libdrm_client.so not found — build the DRM client first" >&2
    exit 1
fi

# The Android linker is resolved beside the engine, including in development.
# Without it a successful Go build cannot restore or authenticate FairPlay.
test -s "$REPO/drm/hybris-linker/q.so" || { echo 'error: missing drm/hybris-linker/q.so (run git lfs pull)' >&2; exit 1; }
make -C "$REPO/drm" android-stubs

# CGO splits CGO_LDFLAGS on spaces, and the repo path may contain one, so link
# against the libraries through a spaceless temporary directory.
LINKDIR="$(mktemp -d)"
trap 'rm -rf "$LINKDIR"' EXIT
ln -s "$REPO/drm/libdrm_client.so" "$LINKDIR/libdrm_client.so"

cd "$REPO/engine"
CGO_ENABLED=1 CGO_LDFLAGS="-L$LINKDIR -Wl,-rpath,\$ORIGIN" \
    go build -tags adamplay_backend "$@" -o "$OUT/engine" ./cmd
cp "$REPO/drm/libdrm_client.so" "$OUT/"
# OpenSSL 3 fallback. The engine and libdrm_client.so link the system's OpenSSL 3, and a system without it (a minimal install,
# or a distribution that moved on to OpenSSL 4) cannot start the engine at all. The copy this build linked is shipped beside
# the engine; the app puts it on the library path only when the system has none (a newer system OpenSSL must never be
# replaced by an older bundled one: libcurl may need its newer symbols). Nothing to copy when the build linked another
# OpenSSL (a rolling-release dev machine): the directory stays, empty but for its notice.
rm -rf "$OUT/openssl-fallback"
mkdir -p "$OUT/openssl-fallback"
cp "$REPO/scripts/openssl-fallback-NOTICE.txt" "$OUT/openssl-fallback/NOTICE.txt"
for lib in $(ldd "$REPO/drm/libdrm_client.so" | awk '/lib(ssl|crypto)\.so\.3 =>/ {print $3}'); do
    cp -L "$lib" "$OUT/openssl-fallback/$(basename "$lib")"
done
if ldd "$REPO/drm/libdrm_client.so" | grep -Eq 'lib(ssl|crypto)\.so\.[0-9]+ =>' \
    && ! ldd "$REPO/drm/libdrm_client.so" | grep -Eq 'lib(ssl|crypto)\.so\.3 =>'; then
    echo "warning: libdrm_client.so links an OpenSSL other than 3: fine for this machine, but a package built from it will not start on" >&2
    echo "         a system without that OpenSSL, and build-installer.sh refuses it. Build on an OpenSSL 3 system for a release." >&2
fi
mkdir -p "$OUT/hybris-linker" "$OUT/android-stubs"
cp "$REPO/drm/hybris-linker/q.so" "$OUT/hybris-linker/"
cp "$REPO/drm/stubs/out/"*.so "$OUT/android-stubs/"

echo "engine + DRM libs → $OUT"
