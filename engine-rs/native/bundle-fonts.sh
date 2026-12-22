#!/bin/sh
# Copies the SF Pro faces the native client uses from an installed copy (default: /usr/local/share/fonts/apple-fonts, or pass a
# folder) into a `fonts` folder next to the program: `./bundle-fonts.sh <output dir, e.g. target/release>`.
# The files are Apple's: keep them out of the repository and check their licence before shipping them with a release.
set -eu
out="${1:?output directory (the one holding adam-native)}"
src="${2:-/usr/local/share/fonts/apple-fonts}"
mkdir -p "$out/fonts"
for w in Regular Medium Semibold Bold; do
  for f in Text Display; do cp "$src/SF-Pro-$f-$w.otf" "$out/fonts/"; done
done
echo "SF Pro copied to $out/fonts"
