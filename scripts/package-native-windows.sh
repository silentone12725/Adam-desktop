#!/usr/bin/env bash
# package-native-windows.sh — lays out the native Windows app in dist/native/windows and makes adam-setup-<ver>.exe.
# Usage: scripts/package-native-windows.sh PARTS_DIR FFMPEG_EXE
#   PARTS_DIR  the DLLs made on Windows: libdrm_client.dll (drm\Makefile windows-build) with the MSYS2 runtime DLLs it
#              needs, libhybris-core.dll, composition-backdrop.dll, hybris-linker/q.so, android-stubs/*.so
#   FFMPEG_EXE a static Windows ffmpeg.exe (scripts/ffmpeg-builds.lock), with ffprobe.exe next to it
# First: cargo xwin build --release --target x86_64-pc-windows-msvc in engine-rs/native (static CRT, GPUI_SHADERS_DIR set).
# The MSIX is packed from the same folder on Windows by scripts/pack-msix-native.ps1.
set -euo pipefail

REPO="$(cd "$(dirname "$0")/.." && pwd)"
PARTS="$(realpath "${1:?usage: package-native-windows.sh PARTS_DIR FFMPEG_EXE}")"
FFMPEG="$(realpath "${2:?usage: package-native-windows.sh PARTS_DIR FFMPEG_EXE}")"
OUT="$REPO/dist/native/windows"
EXE="${CARGO_TARGET_DIR:-$REPO/engine-rs/native/target}/x86_64-pc-windows-msvc/release/adam-native.exe"
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' "$REPO/engine-rs/native/Cargo.toml" | head -1)

rm -rf "$OUT"
mkdir -p "$OUT/hybris-linker" "$OUT/android-stubs" "$OUT/ffmpeg"
cp "$EXE" "$OUT/Adam.exe"
cp "$PARTS"/*.dll "$OUT/"
cp "$PARTS/hybris-linker/q.so" "$OUT/hybris-linker/"
cp "$PARTS"/android-stubs/*.so "$OUT/android-stubs/"
cp "$FFMPEG" "$OUT/ffmpeg/ffmpeg.exe"
cp "$(dirname "$FFMPEG")/ffprobe.exe" "$OUT/ffmpeg/ffprobe.exe"
cp "$REPO/drm/fairplay-libs.lock" "$OUT/"
printf 'version=%s\nbuild=%s\nchannel=%s\ncommit=%s\nbuilt=%s\n' "$VERSION" "$(cat "$REPO/engine-rs/native/BUILD_NUMBER")" \
    "${ADAM_CHANNEL:-nightly}" "$(git -C "$REPO" rev-parse --short HEAD)" "$(date -u +%Y-%m-%dT%H:%M:%SZ)" > "$OUT/BUILD_INFO"
leak=$(find "$OUT" \( -name MUSIC_TOKEN -o -name STOREFRONT_ID -o -name mpl_db -o -name adi.pb \) -print -quit)
[ -z "$leak" ] || { echo "a session file is in the package: $leak" >&2; exit 1; }

# The uninstaller removes exactly these files (and then the folders, if empty): the install folder is the user's choice and
# may hold files of theirs.
UNLIST="$REPO/dist/native/uninstall-files.nsh"
{
    (cd "$OUT" && find . -type f | LC_ALL=C sort | sed -e 's|^\./||' -e 's|\$|$$|g' -e 's|/|\\|g' -e 's|.*|Delete "$INSTDIR\\&"|')
    (cd "$OUT" && find . -mindepth 1 -type d | LC_ALL=C sort -r | sed -e 's|^\./||' -e 's|\$|$$|g' -e 's|/|\\|g' -e 's|.*|RMDir "$INSTDIR\\&"|')
} >"$UNLIST"

if command -v makensis >/dev/null; then
    makensis -V2 -DVERSION="$VERSION" -DSTAGE="$OUT" -DOUT="$REPO/dist/native/adam-setup-$VERSION.exe" -DREPO="$REPO" -DUNLIST="$UNLIST" \
        "$REPO/scripts/native-installer.nsi"
else
    podman run --rm -v "$REPO:/src" adam-build:22.04 makensis -V2 -DVERSION="$VERSION" -DSTAGE=/src/dist/native/windows \
        -DOUT="/src/dist/native/adam-setup-$VERSION.exe" -DREPO=/src -DUNLIST=/src/dist/native/uninstall-files.nsh /src/scripts/native-installer.nsi
fi
