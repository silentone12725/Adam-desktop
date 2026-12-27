#!/usr/bin/env bash
# package-native-linux.sh — makes dist/native/adam.run, the AppImage and the Flatpak from dist/native/linux (which
# scripts/build-native-linux.sh lays out). Usage: scripts/package-native-linux.sh [run|appimage|flatpak]...
set -euo pipefail

REPO="$(cd "$(dirname "$0")/.." && pwd)"
STAGE="$REPO/dist/native/linux"
OUT="$REPO/dist/native"
ID=io.github.silentone12725.Adam
VERSION=$(sed -n 's/^version=//p' "$STAGE/BUILD_INFO")
[ -x "$STAGE/adam" ] || { echo "run scripts/build-native-linux.sh first" >&2; exit 1; }
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

run_installer() {
    cp -a "$STAGE" "$work/linux-unpacked"
    sed "s/__VERSION__/$VERSION/g" "$REPO/scripts/installer-header.sh" > "$OUT/adam.run"
    tar -cf - -C "$work" linux-unpacked | zstd -19 --long=31 -T0 -q >> "$OUT/adam.run"
    chmod +x "$OUT/adam.run"
    rm -rf "$work/linux-unpacked"
}

appimage() {
    # The tool and the statically linked runtime, pinned as in scripts/repack-appimage.sh (no libfuse2 needed to run).
    fetch() { curl -fsSL --retry 3 -o "$3" "$1"; echo "$2  $3" | sha256sum -c --status; }
    pin() { sed -n "s/^$1=\"\(.*\)\"/\1/p" "$REPO/scripts/repack-appimage.sh"; }
    fetch "$(pin RUNTIME_URL)" "$(pin RUNTIME_SHA256)" "$work/runtime"
    fetch "$(pin TOOL_URL)" "$(pin TOOL_SHA256)" "$work/appimagetool"
    chmod +x "$work/appimagetool"
    d="$work/AppDir"
    mkdir -p "$d/usr/lib"
    cp -a "$STAGE" "$d/usr/lib/adam"
    printf '#!/bin/sh\nexec "$(dirname "$(readlink -f "$0")")/usr/lib/adam/adam" "$@"\n' > "$d/AppRun"
    chmod +x "$d/AppRun"
    cp "$STAGE/icon.png" "$d/adam.png"
    sed -e 's/^Icon=.*/Icon=adam/' -e 's/^StartupWMClass=.*/StartupWMClass=adam-native/' \
        "$REPO/flatpak/$ID.native.desktop" > "$d/adam.desktop"
    ARCH=x86_64 "$work/appimagetool" --appimage-extract-and-run --no-appstream --runtime-file "$work/runtime" \
        "$d" "$OUT/Adam-$VERSION-x86_64.AppImage"
}

flatpak_bundle() {
    # Built inside a container, so nothing has to be installed on this machine. --privileged is what lets
    # flatpak-builder make its own sandbox inside it (rootless: no more rights than this user has).
    mkdir -p "$REPO/.native-build/flatpak"
    podman run --rm --privileged -v "$REPO:/src:ro" -v "$OUT:/out" -v "$REPO/.native-build/flatpak:/var/lib/flatpak" \
        -e ID="$ID" registry.fedoraproject.org/fedora:43 bash -euc '
        dnf -q -y install flatpak flatpak-builder >/dev/null
        flatpak remote-add --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
        flatpak install -y --noninteractive flathub org.freedesktop.Platform//25.08 org.freedesktop.Sdk//25.08 >/dev/null
        mkdir -p /build/flatpak
        cp /src/flatpak/icon-512.png /src/flatpak/$ID.native.desktop /src/flatpak/$ID.metainfo.xml /src/flatpak/adam-native.sh /src/flatpak/$ID.native.yml /build/flatpak/
        cp -a /src/dist/native/linux /build/flatpak/linux
        cd /build/flatpak
        flatpak-builder --force-clean --disable-rofiles-fuse --repo=/build/repo /build/out $ID.native.yml
        flatpak build-bundle /build/repo /out/adam.flatpak $ID --runtime-repo=https://dl.flathub.org/repo/flathub.flatpakrepo
    '
}

mkdir -p "$OUT"
for what in "${@:-run appimage flatpak}"; do
    for w in $what; do
        case "$w" in
            run) run_installer ;;
            appimage) appimage ;;
            flatpak) flatpak_bundle ;;
            *) echo "unknown: $w" >&2; exit 2 ;;
        esac
        echo "built $w"
    done
done
