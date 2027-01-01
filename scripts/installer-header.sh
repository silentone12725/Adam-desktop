#!/bin/sh
# Adam — self-extracting installer
# Usage: ./adam.run [--force] [--system] [--no-lossless] [--tray-support | --no-tray-check] [--uninstall [--keep-data | --delete-data]]
#
# --force        reinstall even if already at this version
# --system       install to /opt/adam + /usr/local/bin (needs sudo)
# --no-lossless  skip downloading Apple's FairPlay libraries (lossless/ALAC stays off)
# --tray-support    install the system-tray package for this desktop if it has none (GNOME, bare Wayland compositors)
# --no-tray-check   skip the system-tray check
# --uninstall    remove a previous installation, and everything Adam set up for you: your settings, the DRM session,
#                the web sign-in, caches, launch at login and the link associations it wrote
# --keep-data    with --uninstall: keep the settings, DRM session and web sign-in (for reinstalling or testing)
# --delete-data  with --uninstall: delete them without asking. With neither flag a terminal is asked; with no
#                terminal (a script) they are deleted.

VERSION="__VERSION__"

# ── defaults (user install) ───────────────────────────────────────────────────
INSTALL_DIR="${XDG_DATA_HOME:-$HOME/.local/lib}/adam"
BIN_DIR="$HOME/.local/bin"
DESKTOP_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
ICON_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor/256x256/apps"

FORCE=0
SYSTEM=0
UNINSTALL=0
LOSSLESS=1
TRAY=ask   # ask | yes | no
KEEP_DATA=ask   # ask | 1 (keep) | 0 (delete)

# ── launcher directory ───────────────────────────────────────────────────────
# The command is installed as `adam`. The standard home for user executables is
# $HOME/.local/bin (XDG Base Directory spec 0.8, systemd file-hierarchy(7)); putting it on PATH
# is the distribution's job, so this installer does not edit shell startup files: the shell and
# how it is configured are the user's business, and the installer cannot know them. The one
# adaptation is to the user's *current* PATH: if ~/.local/bin is not on it but ~/bin (the older
# convention) is, the launcher goes there so the command works immediately.
on_path() { case ":$PATH:" in *":$1:"*) return 0 ;; esac; return 1; }

for arg in "$@"; do
    case "$arg" in
        --force)    FORCE=1 ;;
        --system)   SYSTEM=1 ;;
        --uninstall) UNINSTALL=1 ;;
        --keep-data) KEEP_DATA=1 ;;
        --delete-data) KEEP_DATA=0 ;;
        --no-lossless) LOSSLESS=0 ;;
        --tray-support) TRAY=yes ;;
        --no-tray-check) TRAY=no ;;
        --help|-h)
            echo "Usage: $0 [--force] [--system] [--no-lossless] [--tray-support | --no-tray-check] [--uninstall [--keep-data | --delete-data]]"
            exit 0 ;;
        *) echo "Unknown option: $arg"; exit 1 ;;
    esac
done

if [ "$SYSTEM" = "1" ]; then
    INSTALL_DIR="/opt/adam"
    BIN_DIR="/usr/local/bin"
    DESKTOP_DIR="/usr/share/applications"
    ICON_DIR="/usr/share/icons/hicolor/256x256/apps"
fi

if [ "$SYSTEM" != "1" ] && ! on_path "$BIN_DIR" && [ -d "$HOME/bin" ] && [ -w "$HOME/bin" ] && on_path "$HOME/bin"; then
    BIN_DIR="$HOME/bin"
fi

# Remove the block Adam wrote ("Adam launch at login" markers) from a compositor config; a symlinked config is
# written through the link, so a dotfiles repo stays in step.
strip_adam_block() {
    [ -f "$1" ] && grep -q "Adam launch at login (managed by Adam" "$1" 2>/dev/null || return 0
    # Without the closing marker everything after the opening one would go: such a file is left alone.
    grep -q "<<< Adam launch at login <<<" "$1" || return 0
    tmp=$(mktemp) || return 0
    awk '/>>> Adam launch at login \(managed by Adam/ { skip = 1 } !skip { print } /<<< Adam launch at login <<</ { skip = 0 }' "$1" > "$tmp" \
        && cat "$tmp" > "$1"
    rm -f "$tmp"
}

# Drop adam.desktop from x-scheme-handler lines of a mimeapps.list. Only an exact adam.desktop after "=" or ";" goes,
# so another application's entry (winpodx-adam.desktop, say) is never touched; a line left empty is removed.
strip_adam_mime() {
    [ -f "$1" ] && grep -q "adam\.desktop" "$1" 2>/dev/null || return 0
    tmp=$(mktemp) || return 0
    sed -e 's/\([=;]\)adam\.desktop;\{0,1\}/\1/g' "$1" | sed -e '/^x-scheme-handler\/[^=]*=[[:space:]]*;*[[:space:]]*$/d' \
        -e '/^audio\/[^=]*=[[:space:]]*;*[[:space:]]*$/d' -e '/^video\/[^=]*=[[:space:]]*;*[[:space:]]*$/d' > "$tmp" \
        && cat "$tmp" > "$1"
    rm -f "$tmp"
}

# ── uninstall ─────────────────────────────────────────────────────────────────
if [ "$UNINSTALL" = "1" ]; then
    rm -rf "$INSTALL_DIR"
    for d in "$BIN_DIR" "$HOME/.local/bin" "$HOME/bin"; do
        # only a launcher this installer wrote (it execs the installed binary)
        if [ -f "$d/adam" ] && grep -qF "$INSTALL_DIR/adam" "$d/adam" 2>/dev/null; then
            rm -f "$d/adam"
        fi
    done
    rm -f  "$DESKTOP_DIR/adam.desktop"
    rm -f  "$ICON_DIR/adam.png"
    update-desktop-database "$DESKTOP_DIR" 2>/dev/null || true

    # Everything else Adam set up for this user. The config, data and cache folders follow the XDG variables.
    CFG="${XDG_CONFIG_HOME:-$HOME/.config}"
    DATA="${XDG_DATA_HOME:-$HOME/.local/share}"
    CACHE="${XDG_CACHE_HOME:-$HOME/.cache}"

    # Launch at login: the autostart entry, the systemd user unit, and the marked block Adam may have put in a
    # compositor config (its toggle in Settings → Startup writes exactly one of these).
    rm -f "$CFG/autostart/adam.desktop"
    if [ -f "$CFG/systemd/user/adam-autostart.service" ]; then
        systemctl --user disable adam-autostart.service >/dev/null 2>&1 || true
        rm -f "$CFG/systemd/user/adam-autostart.service"
        systemctl --user daemon-reload >/dev/null 2>&1 || true
    fi
    for f in "$CFG/hypr/hyprland.conf" "$CFG/sway/config" "$HOME/.sway/config" "$CFG/i3/config" "$HOME/.i3/config" \
             "$CFG/niri/config.kdl" "$CFG/labwc/autostart" "$CFG/bspwm/bspwmrc" "$CFG/river/init"; do
        strip_adam_block "$f"
    done
    # The link types Adam was made the handler of (Settings → Links): only entries that are exactly adam.desktop.
    for f in "$CFG/mimeapps.list" "$DATA/applications/mimeapps.list"; do strip_adam_mime "$f"; done

    # Settings, the DRM session (its token), the web sign-in (the Electron session) and every cache. --keep-data
    # leaves them, for a reinstall or for testing. At a terminal, with neither flag, the user chooses.
    if [ "$KEEP_DATA" = "ask" ]; then
        KEEP_DATA=0
        # Only stdin has to be a terminal: output piped to `tee` must still be asked, not silently deleted.
        if [ -t 0 ]; then
            echo
            echo "Adam also keeps your data in these folders (older Adam names included):"
            echo "  $CFG/adam, $CFG/apple-music-linux, $CFG/aml   settings, the Apple Music sign-in and DRM session"
            echo "  $CACHE/adam   cached and pre-cached audio and other caches"
            echo "(Music you exported is not touched.)"
            printf "Delete them too? [Y/n] "
            read -r answer || answer=""
            case "$answer" in [nN]*) KEEP_DATA=1 ;; esac
        fi
    fi
    if [ "$KEEP_DATA" = "1" ]; then
        echo "Uninstalled Adam. Kept your settings and sign-in in $CFG/adam."
        echo "To remove them too:  rm -rf \"$CFG/adam\" \"$CACHE/adam\""
    else
        for d in "$CFG/adam" "$CFG/adam-native" "$CFG/apple-music-linux" "$CFG/aml" "$CACHE/adam"; do
            [ -n "$HOME" ] && rm -rf "$d"
        done
        echo "Uninstalled Adam, including your settings, sign-in and caches."
    fi
    exit 0
fi

# ── version guard ─────────────────────────────────────────────────────────────
if [ "$FORCE" = "0" ] && [ -f "$INSTALL_DIR/.version" ]; then
    installed=$(cat "$INSTALL_DIR/.version")
    if [ "$installed" = "$VERSION" ]; then
        echo "Adam $VERSION is already installed."
        echo "Run: adam   or pass --force to reinstall."
        exit 0
    fi
fi

# ── zstd check ───────────────────────────────────────────────────────────────
if ! command -v zstd >/dev/null 2>&1; then
    # The one command for this system: by its package manager, not its name, so derivatives are covered.
    fix=""
    for entry in "apt-get:sudo apt-get install zstd" "dnf:sudo dnf install zstd" "yum:sudo yum install zstd" \
        "pacman:sudo pacman -S zstd" "zypper:sudo zypper install zstd" "apk:sudo apk add zstd" \
        "xbps-install:sudo xbps-install -S zstd" "emerge:sudo emerge app-arch/zstd" "eopkg:sudo eopkg install zstd" \
        "nix-shell:nix-shell -p zstd --run \"sh '$0'\""; do
        if command -v "${entry%%:*}" >/dev/null 2>&1; then fix=${entry#*:}; break; fi
    done
    # An image-based system (Silverblue, SteamOS) does not take packages this way: the other downloads need no zstd.
    if command -v rpm-ostree >/dev/null 2>&1 || command -v steamos-readonly >/dev/null 2>&1; then fix=""; fi
    message="Adam was not installed: this system has no 'zstd', which unpacks the installer. Nothing was changed.

To fix it, either:
  1. ${fix:-Install the package named zstd with your system's software manager}
     then run this installer again:  sh '$0'
  2. Or download the AppImage or the Flatpak of Adam $VERSION instead: they need no zstd."
    echo "Error: $message" >&2
    # Started from a file manager there is no terminal to read this in: show it in a window.
    if [ ! -t 2 ] && [ -n "${DISPLAY:-}${WAYLAND_DISPLAY:-}" ]; then
        if command -v zenity >/dev/null 2>&1; then zenity --error --no-markup --title="Adam" --text="$message"
        elif command -v kdialog >/dev/null 2>&1; then kdialog --title "Adam" --error "$message"
        elif command -v notify-send >/dev/null 2>&1; then notify-send "Adam was not installed" "$message"
        elif command -v xmessage >/dev/null 2>&1; then xmessage "$message"
        fi
    fi
    exit 1
fi

# ── extract ───────────────────────────────────────────────────────────────────
# Payload starts after the __PAYLOAD_BELOW__ sentinel line.
# Byte-offset method (binary-safe): count bytes through that line, then tail -c.
SENTINEL_LINE=$(grep -an '^__PAYLOAD_BELOW__$' "$0" | tail -1 | cut -d: -f1)
HEADER_BYTES=$(head -n "$SENTINEL_LINE" "$0" | wc -c)
PAYLOAD_START=$((HEADER_BYTES + 1))

echo "Installing Adam $VERSION..."

# Extract beside the install and swap it in only when every step succeeded: a truncated download must not leave a
# half-written install that the next run calls "already installed", and files of the version being replaced (outside-asar
# bundles the app prefers, for one) must not survive into the new one. Plain sh has no pipefail, so each stage is its own
# command with its own status.
STAGE="$INSTALL_DIR.new.$$"
rm -rf "$STAGE"
mkdir -p "$STAGE" || { echo "Error: cannot create $STAGE"; exit 1; }
if ! tail -c +"$PAYLOAD_START" "$0" | zstd -d --long=31 -q > "$STAGE.tar"; then
    echo "Error: the installer is damaged or truncated (decompression failed). Download it again."
    rm -rf "$STAGE" "$STAGE.tar"
    exit 1
fi
if ! tar -x --strip-components=1 -C "$STAGE" -f "$STAGE.tar"; then
    echo "Error: the installer is damaged or truncated (extraction failed). Download it again."
    rm -rf "$STAGE" "$STAGE.tar"
    exit 1
fi
rm -f "$STAGE.tar"
if [ ! -x "$STAGE/adam" ]; then
    echo "Error: the installer did not contain the Adam program. Download it again."
    rm -rf "$STAGE"
    exit 1
fi
# A running copy (the version being replaced) is asked to quit, so the new one can start: only this user's processes
# whose program is inside the install folder.
for exe in /proc/[0-9]*/exe; do
    case "$(readlink "$exe" 2>/dev/null)" in
        "$INSTALL_DIR"/*) pid=${exe%/exe}; kill "${pid#/proc/}" 2>/dev/null || true ;;
    esac
done

# The old version is kept aside until the new one is in its place, and put back if that fails.
OLD="$INSTALL_DIR.old.$$"
rm -rf "$OLD"
if [ -e "$INSTALL_DIR" ] && ! mv "$INSTALL_DIR" "$OLD"; then
    echo "Error: could not move the old version aside"
    rm -rf "$STAGE"
    exit 1
fi
if ! mv "$STAGE" "$INSTALL_DIR"; then
    echo "Error: could not move the new files into $INSTALL_DIR"
    if [ -e "$OLD" ]; then mv "$OLD" "$INSTALL_DIR"; fi
    rm -rf "$STAGE"
    exit 1
fi
rm -rf "$OLD"

# The native app keeps its files beside the program; the Electron app had them in resources/.
RES="$INSTALL_DIR"
[ -d "$INSTALL_DIR/resources" ] && RES="$INSTALL_DIR/resources"

# ── system libraries ──────────────────────────────────────────────────────────
# The app (GTK 3, NSS and the other libraries Electron needs) and the engine (OpenSSL 3, libcurl, libvlc) link system
# libraries. When one is missing the program exits at once and silently, and the app then only says "Failed to fetch" or
# does not open: say which are missing now instead (the install carries on). OpenSSL 3 alone is covered by the copy shipped
# in resources/openssl-fallback, which the app puts on the library path when the system has none.
missing_libs=""
# The native app brings its libraries with it (lib/), so there is nothing to check for it.
for prog in "$INSTALL_DIR/adam" "$INSTALL_DIR/resources/engine"; do
    [ ! -d "$INSTALL_DIR/lib" ] || break
    [ -x "$prog" ] || continue
    command -v ldd >/dev/null 2>&1 || break
    found=$(LD_LIBRARY_PATH="$INSTALL_DIR/resources:$INSTALL_DIR/resources/vlc${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" \
        ldd "$prog" 2>/dev/null | sed -n 's/^[[:space:]]*\([^[:space:]]*\) => not found.*/\1/p')
    missing_libs="$missing_libs $found"
done
missing_libs=$(printf '%s\n' $missing_libs | sed '/^$/d' | sort -u | tr '\n' ' ')
missing_libs=${missing_libs% }
if [ -n "$missing_libs" ] && [ -f "$RES/openssl-fallback/libssl.so.3" ]; then
    # Only OpenSSL 3 missing: the shipped copy stands in for it.
    other=$(printf '%s\n' $missing_libs | grep -Ev '^lib(ssl|crypto)\.so\.3$' | tr '\n' ' ' || true)
    missing_libs=${other% }
fi
if [ -n "$missing_libs" ]; then
    echo ""
    echo "Warning: these system libraries are missing, so Adam cannot start or play: $missing_libs"
    if [ ! -d "$INSTALL_DIR/resources" ]; then
        echo "  Debian/Ubuntu:  sudo apt install libasound2t64 libcurl4t64 libdbus-1-3 libfontconfig1 libxkbcommon-x11-0 libwayland-client0"
        echo "  Fedora:         sudo dnf install alsa-lib libcurl dbus-libs fontconfig libxkbcommon-x11 libwayland-client"
        echo "  Arch:           sudo pacman -S alsa-lib curl dbus fontconfig libxkbcommon-x11 wayland"
    else
    echo "  Debian/Ubuntu:  sudo apt install libgtk-3-0t64 libnss3 libasound2t64 libcurl4t64 libpulse0 libdbus-1-3"
    echo "                  (without the t64 suffix before Ubuntu 24.04)"
    echo "  Fedora:         sudo dnf install gtk3 nss alsa-lib libcurl pulseaudio-libs dbus-libs"
    echo "  Arch:           sudo pacman -S gtk3 nss alsa-lib curl libpulse dbus"
    fi
    echo ""
fi

# ── permissions ───────────────────────────────────────────────────────────────
chmod +x "$INSTALL_DIR/adam"
for f in adam.bin chrome_crashpad_handler resources/engine ffmpeg/ffmpeg ffmpeg/ffprobe tools/curl; do
    if [ -f "$INSTALL_DIR/$f" ]; then chmod +x "$INSTALL_DIR/$f"; fi
done

# chrome-sandbox: needs setuid root for the Chromium sandbox.
# The launcher below keeps the sandbox on whenever it can work (a setuid-root chrome-sandbox, or unprivileged
# user namespaces) and passes --no-sandbox only when neither is available.
if [ "$SYSTEM" = "1" ] && [ "$(id -u)" = "0" ] && [ -f "$INSTALL_DIR/chrome-sandbox" ]; then
    chown root:root "$INSTALL_DIR/chrome-sandbox"
    chmod 4755      "$INSTALL_DIR/chrome-sandbox"
fi

# ── launcher ──────────────────────────────────────────────────────────────────
mkdir -p "$BIN_DIR"
if [ ! -f "$INSTALL_DIR/chrome-sandbox" ]; then
    printf '#!/bin/sh\nexec "%s/adam" "$@"\n' "$INSTALL_DIR" > "$BIN_DIR/adam"
else
cat > "$BIN_DIR/adam" <<EOF
#!/bin/sh
# Chromium's sandbox needs a setuid-root chrome-sandbox or unprivileged user namespaces; only without both is it
# switched off, because Adam would not start at all.
flag=""
if ! { [ -u "$INSTALL_DIR/chrome-sandbox" ] && [ "\$(stat -c %u "$INSTALL_DIR/chrome-sandbox" 2>/dev/null)" = "0" ]; } \\
   && ! unshare -Ur true >/dev/null 2>&1; then
    flag="--no-sandbox"
fi
exec "$INSTALL_DIR/adam" \$flag "\$@"
EOF
fi
chmod +x "$BIN_DIR/adam"

# ── desktop entry + icon ──────────────────────────────────────────────────────
mkdir -p "$DESKTOP_DIR" "$ICON_DIR"

# Resolve the best app icon: bundled icon.png > tray-icon.png fallback
APP_ICON="$RES/icon.png"
if [ ! -f "$APP_ICON" ]; then
    APP_ICON="$RES/tray-icon.png"
fi

# Copy to hicolor theme dir (for DEs that resolve icon names)
cp "$APP_ICON" "$ICON_DIR/adam.png" 2>/dev/null || true
gtk-update-icon-cache -f -t "$HOME/.local/share/icons/hicolor" 2>/dev/null || true

# Use absolute path for Icon= — bypasses icon theme cache entirely,
# guaranteed to show the correct icon regardless of DE cache state.
# (Freedesktop spec: absolute paths are used directly, no theme lookup.)
cat > "$DESKTOP_DIR/adam.desktop" <<EOF
[Desktop Entry]
Name=Adam
GenericName=Music Player
Comment=Apple Music desktop client for Linux and Windows
Exec="$BIN_DIR/adam" %u
Icon=$APP_ICON
Type=Application
Categories=AudioVideo;Music;Network;
StartupWMClass=adam-native
MimeType=x-scheme-handler/adam;x-scheme-handler/music;x-scheme-handler/musics;x-scheme-handler/itms;x-scheme-handler/itmss;x-scheme-handler/itunes;x-scheme-handler/itals;x-scheme-handler/italss;x-scheme-handler/itvls;x-scheme-handler/itvlss;x-scheme-handler/itsradio;x-scheme-handler/itunesradio;x-scheme-handler/daap;x-scheme-handler/itpc;x-scheme-handler/ame;
Keywords=music;apple;streaming;
EOF

# The native app also plays files from the disk, so it is offered in "Open with" for them.
if [ ! -d "$INSTALL_DIR/resources" ]; then
    MEDIA_MIME="audio/flac;audio/mpeg;audio/mp4;audio/x-m4b;audio/aac;audio/ogg;audio/x-vorbis+ogg;audio/x-opus+ogg;audio/vnd.wave;audio/x-wav;audio/x-aiff;audio/x-caf;audio/x-ms-wma;audio/x-wavpack;audio/x-ape;audio/x-tta;audio/ac3;video/mp4;video/matroska;video/x-matroska;video/webm;video/quicktime;video/vnd.avi;video/x-msvideo;video/x-ms-wmv;video/mpeg;video/mp2t;video/ogg;"
    sed -i -e 's/ %u$/ %U/' -e 's/^Categories=.*/Categories=AudioVideo;Audio;Video;Music;Player;Network;/' \
        -e "s#^MimeType=.*#&$MEDIA_MIME#" "$DESKTOP_DIR/adam.desktop"
fi

update-desktop-database "$DESKTOP_DIR" 2>/dev/null || true
xdg-mime default adam.desktop x-scheme-handler/adam 2>/dev/null || true

# ── FairPlay libraries (lossless) ─────────────────────────────────────────────
# Apple's Android FairPlay libraries cannot be redistributed with Adam, so they are
# downloaded here from pinned sources and checked against SHA-256 sums
# (resources/fairplay-libs.lock). They live per user, so a system-wide install
# leaves them to each user's first launch, which fetches them automatically.
FETCH="$RES/fetch-fairplay-libs.sh"
if [ "$LOSSLESS" = "1" ] && [ "$SYSTEM" != "1" ] && [ -f "$FETCH" ]; then
    echo "Downloading Apple's FairPlay libraries for lossless playback (~65 MB)..."
    if sh "$FETCH"; then
        :
    else
        echo "Lossless playback is off for now; Adam will retry on its next launch,"
        echo "or run: sh \"$FETCH\""
    fi
fi

# ── system tray (optional) ────────────────────────────────────────────────────
# Adam's tray icon needs a StatusNotifier host on the session bus. KDE Plasma, MATE, Cinnamon, LXQt, Budgie, Deepin,
# COSMIC and current Xfce have one; GNOME does not, and a bare Wayland compositor needs a bar with a tray module.
# On X11 the older XEmbed tray is used, which the usual bars provide. This only offers the package for the desktop in
# use: nothing is installed without a yes (or --tray-support), and a refusal or a failure never stops the install.
# >>> tray functions
tray_host() {
    command -v dbus-send >/dev/null 2>&1 || { echo unknown; return; }
    out=$(dbus-send --session --print-reply --dest=org.freedesktop.DBus /org/freedesktop/DBus \
        org.freedesktop.DBus.NameHasOwner string:org.kde.StatusNotifierWatcher 2>/dev/null) || { echo unknown; return; }
    case "$out" in *"boolean true"*) echo true ;; *"boolean false"*) echo false ;; *) echo unknown ;; esac
}

pkg_install_cmd() { # $1 = package; prints the install command for this distribution, or nothing
    rel="${ADAM_OS_RELEASE:-/etc/os-release}"
    [ -r "$rel" ] || return 0
    ids=$(sed -n 's/^ID=//p;s/^ID_LIKE=//p' "$rel" | tr -d '"' | tr '\n' ' ' | tr 'A-Z' 'a-z')
    case " $ids " in
        *" arch "*|*" cachyos "*|*" manjaro "*|*" endeavouros "*|*" garuda "*|*" artix "*) echo "sudo pacman -S --needed $1" ;;
        *" debian "*|*" ubuntu "*|*" linuxmint "*|*" pop "*|*" elementary "*|*" zorin "*) echo "sudo apt install $1" ;;
        *" fedora "*|*" rhel "*|*" centos "*|*" rocky "*|*" almalinux "*|*" nobara "*) echo "sudo dnf install $1" ;;
        *" opensuse "*|*" opensuse-leap "*|*" opensuse-tumbleweed "*|*" suse "*|*" sles "*) echo "sudo zypper install $1" ;;
    esac
}

tray_offer() {
    [ "$TRAY" = "no" ] && return 0
    [ "$(tray_host)" = "false" ] || return 0
    desk=$(printf '%s:%s:%s' "$XDG_CURRENT_DESKTOP" "$XDG_SESSION_DESKTOP" "$DESKTOP_SESSION" | tr 'A-Z' 'a-z')
    enable=""
    case ":$desk:" in
        *:gnome:*|*:gnome-flashback:*|*:ubuntu:*)
            pkg=gnome-shell-extension-appindicator
            enable="gnome-extensions enable appindicatorsupport@rgcjonas.gmail.com" ;;
        *:kde:*|*:plasma:*|*:x-cinnamon:*|*:cinnamon:*|*:mate:*|*:lxqt:*|*:budgie:*|*:budgie-desktop:*|*:deepin:*|*:cosmic:*|*:xfce:*)
            return 0 ;; # the panel has its own tray; it is just not running
        *)
            [ "$XDG_SESSION_TYPE" = "wayland" ] || return 0 # X11 bars have the XEmbed tray
            pkg=waybar ;;
    esac
    cmd=$(pkg_install_cmd "$pkg")
    echo ""
    echo "No system tray was found on this desktop, so Adam's tray icon will not show."
    if [ "$pkg" = "waybar" ]; then
        echo "A bar with a tray module provides one, for example Waybar: enable its \"tray\" module and start it."
    else
        echo "GNOME needs the AppIndicator extension for a tray."
    fi
    if [ -z "$cmd" ]; then echo "Package to install: $pkg"; return 0; fi
    if [ "$TRAY" = "yes" ]; then
        answer=y
    elif [ -t 0 ]; then
        printf 'Install it now with: %s [y/N] ' "$cmd"; read -r answer
    else
        echo "To install it:  $cmd"; [ -n "$enable" ] && echo "Then:           $enable"; return 0
    fi
    case "$answer" in
        y|Y|yes|YES)
            if sh -c "$cmd"; then
                [ -n "$enable" ] && { sh -c "$enable" 2>/dev/null || true; echo "Log out and back in to start using the tray."; }
            else
                echo "That did not work; the tray is optional, Adam is installed."
            fi ;;
        *) echo "Skipped. Later:  $cmd"; [ -n "$enable" ] && echo "Then:            $enable" ;;
    esac
    return 0
}
# <<< tray functions
tray_offer || true

# ── version stamp ─────────────────────────────────────────────────────────────
echo "$VERSION" > "$INSTALL_DIR/.version"

echo ""
echo "Adam $VERSION installed to $INSTALL_DIR"
echo "Launcher: $BIN_DIR/adam"

if ! on_path "$BIN_DIR"; then
    echo ""
    echo "Note: $BIN_DIR is not on your PATH in this session, so 'adam' will not be"
    echo "found by name yet. It is the standard per-user location for commands, and most systems"
    echo "add it automatically at your next login once the directory exists. If the command is"
    echo "still not found after logging in again, add $BIN_DIR to PATH in your shell's startup file."
    echo "Until then:  $BIN_DIR/adam"
fi

exit 0
__PAYLOAD_BELOW__
