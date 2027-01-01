#!/usr/bin/env bash
# build-native-linux.sh — the native app for Linux: builds it in an Ubuntu 22.04 container (so it runs on any
# distribution of that age or newer, and links OpenSSL 3) and lays out, in dist/native/linux, the folder that the .run
# installer, the AppImage and the Flatpak are made from.
#
# Usage: scripts/build-native-linux.sh FFMPEG_BINARY
#   FFMPEG_BINARY  a static ffmpeg with HTTPS (a BtbN LGPL build from scripts/ffmpeg-builds.lock), shipped beside the
#                  app with the ffprobe next to it (local files need both).
# LIBHYBRIS_SRC (optional): a libhybris-win checkout. libhybris and its linker are then built from it in the container,
# instead of taking the repository's prebuilt ones, which need a newer glibc than the rest of the package.
# Needs: podman. The build image comes from scripts/native-build.Containerfile (built here when missing).
set -euo pipefail

REPO="$(cd "$(dirname "$0")/.." && pwd)"
FFMPEG="$(realpath "${1:?usage: build-native-linux.sh FFMPEG_BINARY}")"
# Local files and videos must really play with it.
"$REPO/scripts/check-ffmpeg.sh" "$FFMPEG" "$(dirname "$FFMPEG")/ffprobe" >/dev/null || { echo "$FFMPEG cannot play local media: run scripts/check-ffmpeg.sh on it" >&2; exit 1; }
IMAGE=adam-build:22.04
WORK="$REPO/.native-build"
OUT="$REPO/dist/native/linux"
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' "$REPO/engine-rs/native/Cargo.toml" | head -1)
# Compiled into the app (the container has no git): which updates it follows, and what it was built from.
CHANNEL="${ADAM_CHANNEL:-nightly}"
BUILD=$(cat "$REPO/engine-rs/native/BUILD_NUMBER")
COMMIT=$(git -C "$REPO" rev-parse --short HEAD)
BUILT_DAY=$(date -u +%Y-%m-%d)

podman image exists "$IMAGE" || podman build -t "$IMAGE" - < "$REPO/scripts/native-build.Containerfile"
mkdir -p "$WORK/target" "$WORK/cargo" "$WORK/drm" "$WORK/ssl"

hybris=()
[ -z "${LIBHYBRIS_SRC:-}" ] || hybris=(-v "$(realpath "$LIBHYBRIS_SRC"):/hyb:ro")

# shellcheck disable=SC2016 # expanded inside the container
podman run --rm "${hybris[@]}" -v "$REPO:/src:ro" -v "$WORK:/work" -e ADAM_VERSION="$VERSION" \
    -e ADAM_CHANNEL="$CHANNEL" -e ADAM_COMMIT="$COMMIT" -e ADAM_BUILD_DATE="$BUILT_DAY" "$IMAGE" bash -euc '
    export CARGO_HOME=/work/cargo CARGO_TARGET_DIR=/work/target
    cd /src/engine-rs/native
    cargo build --release --locked
    # The DRM library is built from a copy: the checkout stays untouched.
    rm -rf /work/drm && mkdir -p /work/drm
    tar -C /src/drm --exclude=./files --exclude="./rootfs*" --exclude="*.o" --exclude=./embedded_blobs \
        --exclude=./stubs/out --exclude=./libdrm_client.so -cf - . | tar -C /work/drm -xf -
    if [ -d /hyb ]; then
        bash /hyb/_core.sh >/work/hybris.log 2>&1
        cp /tmp/core-only-build/libhybris-core.so /work/drm/
        sed -n "1,/^ls -lh .tmp.hybris-linker.q.so/p" /hyb/build-and-test-x86_64.sh | sed "s|^ROOT=.*|ROOT=/hyb|" >/tmp/q.sh
        bash /tmp/q.sh >>/work/hybris.log 2>&1
        cp /tmp/hybris-linker/q.so /work/drm/hybris-linker/q.so
    fi
    make -C /work/drm libdrm_client.so android-stubs >/dev/null
    # libhybris is embedded in the library. The makefile does not stop when that step fails, so check.
    [ "$(stat -c %s /work/drm/embedded_blobs/libhybris-core.so.o)" -gt "$(stat -c %s /work/drm/libhybris-core.so)" ] ||
        { echo "libhybris was not embedded in libdrm_client.so" >&2; exit 1; }
    cp -L /usr/lib/x86_64-linux-gnu/libssl.so.3 /usr/lib/x86_64-linux-gnu/libcrypto.so.3 /work/ssl/
'

rm -rf "$OUT"
mkdir -p "$OUT/hybris-linker" "$OUT/android-stubs" "$OUT/ffmpeg" "$OUT/openssl-fallback"
install -m755 "$WORK/target/release/adam-native" "$OUT/adam"
strip "$OUT/adam"
cp "$WORK/drm/libdrm_client.so" "$OUT/"
# Newer glibc refuses to load a library that asks for an executable stack: lossless would be off on those systems.
! readelf -lW "$OUT/libdrm_client.so" | grep -q 'GNU_STACK.*RWE' ||
    { echo "libdrm_client.so asks for an executable stack" >&2; exit 1; }
cp "$WORK/drm/hybris-linker/q.so" "$OUT/hybris-linker/"
cp "$WORK/drm/stubs/out/"*.so "$OUT/android-stubs/"
cp "$REPO/drm/fairplay-libs.lock" "$REPO/scripts/fetch-fairplay-libs.sh" "$OUT/"
install -m755 "$FFMPEG" "$OUT/ffmpeg/ffmpeg"
install -m755 "$(dirname "$FFMPEG")/ffprobe" "$OUT/ffmpeg/ffprobe"
cp "$WORK/ssl/"* "$OUT/openssl-fallback/"
cp "$REPO/scripts/openssl-fallback-NOTICE.txt" "$OUT/openssl-fallback/NOTICE.txt"
cp "$REPO/electron/icon.png" "$OUT/icon.png"
printf 'version=%s\nbuild=%s\nchannel=%s\ncommit=%s\nbuilt=%s\n' "$VERSION" "$BUILD" "$CHANNEL" "$COMMIT" \
    "$(date -u +%Y-%m-%dT%H:%M:%SZ)" > "$OUT/BUILD_INFO"
# A personal Apple session must never be packaged.
leak=$(find "$OUT" \( -name MUSIC_TOKEN -o -name STOREFRONT_ID -o -name mpl_db -o -name adi.pb \) -print -quit)
[ -z "$leak" ] || { echo "a session file is in the package: $leak" >&2; exit 1; }
echo "staged $VERSION in $OUT"
