#!/usr/bin/env bash
# make-update-manifest.sh — writes adam-update.json and adam-update.json.sig for the packages in dist/native. A GitHub
# release carrying both is what the app's updater accepts: attach them next to the packages.
#
# Usage: scripts/make-update-manifest.sh stable|nightly TAG [PACKAGE_DIR]
#   ADAM_UPDATE_KEY       the Ed25519 private key (default signing/update-ed25519.pem)
#   ADAM_UPDATE_NO_REMOTE set to 1 to skip the check against the releases already on GitHub (tests only)
# The version is read from engine-rs/native/Cargo.toml and the build number from engine-rs/native/BUILD_NUMBER: build the
# packages from the same checkout. Publish one release at a time, and run this again just before publishing it.
set -euo pipefail

REPO="$(cd "$(dirname "$0")/.." && pwd)"
channel=${1:?usage: make-update-manifest.sh stable|nightly TAG [PACKAGE_DIR]}
tag=${2:?usage: make-update-manifest.sh stable|nightly TAG [PACKAGE_DIR]}
dir=${3:-$REPO/dist/native}
key=${ADAM_UPDATE_KEY:-$REPO/signing/update-ed25519.pem}
case "$channel" in stable | nightly) ;; *) echo "channel must be stable or nightly" >&2; exit 2 ;; esac
[ -f "$key" ] || { echo "no signing key at $key" >&2; exit 1; }

version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$REPO/engine-rs/native/Cargo.toml" | head -1)
build=$(tr -dc '0-9' <"$REPO/engine-rs/native/BUILD_NUMBER")
commit=$(git -C "$REPO" rev-parse --short HEAD)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

published=$work/published.json
echo '[]' >"$published"
if [ "${ADAM_UPDATE_NO_REMOTE:-}" != 1 ]; then
    # The manifests of every published and draft release: the new build number must be above all of theirs.
    gh api 'repos/silentone12725/Adam-desktop/releases?per_page=100' >"$work/releases.json"
    i=0
    python3 -I -c 'import json,sys
for r in json.load(open(sys.argv[1])):
    for a in r["assets"]:
        if a["name"] == "adam-update.json" and r["tag_name"] != sys.argv[2]:
            print(a["url"])' "$work/releases.json" "$tag" >"$work/assets.txt"
    while read -r url; do
        i=$((i + 1))
        gh api -H 'Accept: application/octet-stream' "$url" >"$work/m$i.json"
    done <"$work/assets.txt"
    python3 -I -c 'import glob,json,sys
print(json.dumps([json.load(open(f)) for f in glob.glob(sys.argv[1] + "/m*.json")]))' "$work" >"$published"
fi

python3 -I - "$dir" "$channel" "$tag" "$version" "$build" "$commit" "$published" "$work/adam-update.json" <<'EOF'
import datetime, glob, hashlib, json, os, sys

dir_, channel, tag, version, build, commit, published, out = sys.argv[1:]
build = int(build)
number = lambda v: tuple(int(x) for x in v.split("."))
for m in json.load(open(published)):
    if m["build"] >= build:
        sys.exit(f"build number {build} is not above {m['version']} ({m['build']}): raise engine-rs/native/BUILD_NUMBER")
    if channel == "nightly" and m["channel"] == "stable" and number(version) <= number(m["version"]):
        sys.exit(f"a nightly must be numbered above the latest stable ({m['version']}), not {version}")

files = {}
for kind, pattern in (("run", "adam.run"), ("appimage", f"Adam-{version}-x86_64.AppImage"),
                      ("windows-setup", f"adam-setup-{version}.exe")):
    for path in glob.glob(os.path.join(glob.escape(dir_), pattern)):
        h = hashlib.sha256()
        with open(path, "rb") as f:
            for block in iter(lambda: f.read(1 << 20), b""):
                h.update(block)
        files[kind] = {"name": os.path.basename(path), "size": os.path.getsize(path), "sha256": h.hexdigest()}
if not files:
    sys.exit(f"no packages for {version} in {dir_}")
manifest = {"format": 1, "channel": channel, "version": version, "build": build,
            "date": datetime.date.today().isoformat(), "commit": commit, "tag": tag, "files": files}
with open(out, "w") as f:
    json.dump(manifest, f, indent=2)
    f.write("\n")
print("packages:", ", ".join(sorted(files)))
EOF

openssl pkeyutl -sign -rawin -inkey "$key" -in "$work/adam-update.json" -out "$work/adam-update.json.sig"
# Signed with the key the app holds? A mismatch would make every installed copy ignore the release.
openssl pkey -in "$key" -pubout -outform DER | tail -c 32 | od -An -tx1 | tr -d ' \n' >"$work/pub"
if [ -z "${ADAM_UPDATE_KEY:-}" ] && ! cmp -s "$work/pub" "$REPO/engine-rs/native/update-key.pub"; then
    echo "the signing key does not match engine-rs/native/update-key.pub" >&2
    exit 1
fi
install -m644 "$work/adam-update.json" "$work/adam-update.json.sig" "$dir/"
echo "wrote $dir/adam-update.json and .sig ($channel $version, build $build)"
