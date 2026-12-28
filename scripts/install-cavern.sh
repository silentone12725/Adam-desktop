#!/usr/bin/env bash
set -euo pipefail

# Pinned Cavern commit. To bump: `git ls-remote https://github.com/VoidXH/Cavern HEAD`, review the diff, paste the sha here.
CAVERN_COMMIT=42c5850c3ead324e303c87e8e6d99142851e3b17

echo "=== Cavern JOC Installer for Adam ==="
echo ""

# ── Detect package manager ─────────────────────────────────────────────────────
if command -v pacman &>/dev/null; then
    PKG=pacman
elif command -v apt-get &>/dev/null; then
    PKG=apt
elif command -v dnf &>/dev/null; then
    PKG=dnf
elif command -v zypper &>/dev/null; then
    PKG=zypper
else
    echo "ERROR: No supported package manager found (pacman / apt / dnf / zypper)."
    echo "       Install .NET SDK 8.0 manually then re-run."
    exit 1
fi

# ── Install .NET SDK ───────────────────────────────────────────────────────────
if ! command -v dotnet &>/dev/null; then
    echo "Installing .NET SDK..."
    case $PKG in
        pacman)  sudo pacman -S --needed --noconfirm dotnet-sdk ;;
        apt)     sudo apt-get install -y dotnet-sdk-8.0 ;;
        dnf)     sudo dnf install -y dotnet-sdk-8.0 ;;
        zypper)  sudo zypper install -y dotnet-sdk-8.0 ;;
    esac
else
    echo ".NET SDK already installed: $(dotnet --version)"
fi

# ── Clone Cavern ───────────────────────────────────────────────────────────────
# Absolute: "git -C" below would look for a relative patch path inside the clone.
HERE="$(cd "$(dirname "$0")" && pwd)"

# A private directory: fixed names in /tmp would let another local user pre-create them and have their
# binary installed by the sudo step below.
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
echo "Cloning Cavern repository..."
git init -q "$WORK/Cavern"
git -C "$WORK/Cavern" fetch -q --depth=1 https://github.com/VoidXH/Cavern "$CAVERN_COMMIT"
git -C "$WORK/Cavern" checkout -q FETCH_HEAD

# Stock CavernPipeServer cannot read from its own input queue and answers one reply per message; this patch fixes both
# (it is the same patch the engine applies when it installs Cavern itself).
git -C "$WORK/Cavern" apply --whitespace=nowarn "$HERE/cavern-pipe.patch"

# ── Build CavernPipeServer ─────────────────────────────────────────────────────
echo "Building CavernPipeServer (Release, linux-x64, self-contained)..."
dotnet publish "$WORK/Cavern/CavernSamples/CavernPipeServer.Multiplatform" \
    --configuration Release \
    --runtime linux-x64 \
    --self-contained true \
    -p:PublishSingleFile=true \
    --output "$WORK/publish"

# Find the binary (self-contained publish names it after the project)
BINARY=""
for candidate in "$WORK/publish/CavernPipeServer" \
                 "$WORK/publish/CavernPipeServer.Multiplatform"; do
    if [ -f "$candidate" ] && [ -x "$candidate" ]; then
        BINARY="$candidate"
        break
    fi
done

if [ -z "$BINARY" ]; then
    # Fallback: any executable that isn't a .pdb/.json/.so
    BINARY=$(find "$WORK/publish" -maxdepth 1 -type f -perm /111 \
        ! -name "*.pdb" ! -name "*.json" ! -name "*.so" ! -name "*.dylib" \
        | head -1)
fi

if [ -z "$BINARY" ] || [ ! -f "$BINARY" ]; then
    echo "ERROR: Could not locate built binary in $WORK/publish"
    ls "$WORK/publish/" 2>/dev/null || true
    exit 1
fi

echo "Found binary: $BINARY"

# ── Install ────────────────────────────────────────────────────────────────────
echo "Installing to /usr/local/bin/CavernPipeServer..."
sudo install -m 755 "$BINARY" /usr/local/bin/CavernPipeServer

# ── Verify ────────────────────────────────────────────────────────────────────
if command -v CavernPipeServer &>/dev/null; then
    echo "Verified: CavernPipeServer is in PATH"
else
    echo "WARNING: /usr/local/bin is not in PATH. Add it or set ADAM_CAVERN=/usr/local/bin/CavernPipeServer"
fi

# ── Clean up ───────────────────────────────────────────────────────────────────
echo "Cleaning up build artifacts..."
rm -rf "$WORK"

echo ""
echo "DONE!"
