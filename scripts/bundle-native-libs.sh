#!/usr/bin/env bash
# bundle-native-libs.sh — makes dist/native/linux self-contained: the shared libraries the program loads, curl (Apple's
# API is reached through it), certificates, fonts for the scripts Adam is translated into, and the launcher that picks
# between these and the system's. Run after scripts/build-native-linux.sh.
# Left to the system: glibc, and the graphics driver (libGL, EGL, Vulkan drivers, libdrm), which belong to the desktop.
set -euo pipefail

REPO="$(cd "$(dirname "$0")/.." && pwd)"
STAGE="$REPO/dist/native/linux"
[ -f "$STAGE/adam" ] || { echo "run scripts/build-native-linux.sh first" >&2; exit 1; }
[ -f "$STAGE/adam.bin" ] || mv "$STAGE/adam" "$STAGE/adam.bin"

podman run --rm -v "$STAGE:/s" adam-build:22.04 bash -euc '
    apt-get update -qq
    apt-get install -y -qq --no-install-recommends curl fonts-noto-core fonts-noto-cjk libxcursor1 libxi6 libxrandr2 \
        libwayland-cursor0 libwayland-egl1 >/dev/null
    rm -rf /s/lib /s/tools /s/fonts-fallback /s/openssl-fallback
    mkdir -p /s/lib /s/tools /s/fonts-fallback
    cp -L /usr/bin/curl /s/tools/curl
    cp -L /etc/ssl/certs/ca-certificates.crt /s/cacert.pem

    # Loaded by name while running, so ldd does not list them.
    byname="libasound.so.2 libwayland-client.so.0 libwayland-cursor.so.0 libwayland-egl.so.1 libxkbcommon.so.0
        libxkbcommon-x11.so.0 libX11.so.6 libX11-xcb.so.1 libxcb.so.1 libXcursor.so.1 libXi.so.6 libXrandr.so.2
        libfontconfig.so.1 libfreetype.so.6 libvulkan.so.1 libva.so.2 libva-drm.so.2 libssl.so.3 libcrypto.so.3"
    roots="/s/adam.bin /s/libdrm_client.so /s/tools/curl"
    for n in $byname; do
        p=$(ldconfig -p | awk -v n="$n" "\$1 == n && /x86-64/ {print \$NF; exit}")
        [ -n "$p" ] || { echo "no $n in the build image" >&2; exit 1; }
        roots="$roots $p"
    done
    { for r in $roots; do case "$r" in /s/*) ;; *) echo "$r" ;; esac; ldd "$r" | awk "/=> \// {print \$3}"; done; } |
        sort -u | while read -r p; do
            n=${p##*/}
            case "$n" in
                libc.so.*|libm.so.*|libdl.so.*|libpthread.so.*|librt.so.*|ld-linux*|libresolv.so.*) continue ;;
                libGL*|libEGL*|libgbm*|libdrm*) continue ;;
            esac
            mkdir -p "/s/lib/$n" && cp -L "$p" "/s/lib/$n/$n"
        done
    cp /usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc /usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc /s/fonts-fallback/
    for f in Arabic Hebrew Thai Devanagari; do
        cp /usr/share/fonts/truetype/noto/NotoSans$f-Regular.ttf /usr/share/fonts/truetype/noto/NotoSans$f-Bold.ttf /s/fonts-fallback/
    done
    # The newest glibc anything in the package asks for: the oldest system it runs on.
    find /s -type f \( -name "*.so*" -o -name adam.bin -o -name curl \) -exec objdump -T {} + 2>/dev/null |
        grep -o "GLIBC_[0-9.]*" | sort -Vu | tail -1
'
install -m755 "$REPO/scripts/native-launcher.sh" "$STAGE/adam"
du -sh "$STAGE" "$STAGE/lib" "$STAGE/fonts-fallback"
