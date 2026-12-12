#!/bin/sh
# Installs or updates Other Place on Linux (x86_64) from GitHub Releases.
#
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/serumtoxin/other-place/main/install.sh | sh
#   sh install.sh              # install latest release (falls back to dev if none yet),
#                              # or stay on the currently installed channel
#   sh install.sh --dev        # install/switch to the latest dev build
#   sh install.sh --stable     # install/switch to the latest tagged release
#
# Installs to ~/.local/share/other-place, symlinks `other-place` and
# `other-place-uninstall` into ~/.local/bin, and creates a desktop entry.
set -eu

repo=serumtoxin/other-place
archive=other-place-linux-x86_64.tar.gz
data="${XDG_DATA_HOME:-$HOME/.local/share}"
dest="$data/other-place"
bin="$HOME/.local/bin"
apps="$data/applications"
icons="$data/icons/hicolor/256x256/apps"

usage() {
    cat <<'EOF'
Usage: install.sh [--dev | --stable | --help]

Installs or updates Other Place for Linux (x86_64) into ~/.local/share/other-place
with commands in ~/.local/bin and a desktop launcher entry.

Options:
  --dev       Install or switch to the latest development build
  --stable    Install or switch to the latest stable release
  -h, --help  Show this help message
EOF
}

requested=""
for arg in "$@"; do
    case $arg in
        --dev) requested=dev ;;
        --stable) requested=stable ;;
        -h|--help) usage; exit 0 ;;
        *) echo "unknown option: $arg (try --help)" >&2; exit 2 ;;
    esac
done

[ "$(uname -s)" = Linux ] || {
    echo "This installer is for Linux (detected $(uname -s))." >&2
    exit 1
}
[ "$(uname -m)" = x86_64 ] || {
    echo "Only x86_64 Linux builds exist (detected $(uname -m))." >&2
    exit 1
}
command -v tar >/dev/null 2>&1 || {
    echo "Needs tar to unpack the release archive." >&2
    exit 1
}

download() {
    url="$1"
    out="$2"
    if command -v curl >/dev/null 2>&1; then
        curl -fL --progress-bar -o "$out" "$url"
    elif command -v wget >/dev/null 2>&1; then
        wget -q --show-progress -O "$out" "$url"
    else
        echo "Needs curl or wget to download Other Place." >&2
        return 127
    fi
}

download_quiet() {
    url="$1"
    out="$2"
    if command -v curl >/dev/null 2>&1; then
        curl -fsSL -o "$out" "$url"
    elif command -v wget >/dev/null 2>&1; then
        wget -q -O "$out" "$url"
    else
        return 127
    fi
}

installed=$("$dest/other-place" --version 2>/dev/null || true)
channel="$requested"
auto_fallback=0
if [ -z "$channel" ]; then
    case $installed in
        *"(build "*) channel=dev ;;
        ?*) channel=stable ;;
        *) channel=stable; auto_fallback=1 ;;
    esac
fi

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

if [ "$channel" = dev ]; then
    url="https://github.com/$repo/releases/download/dev/$archive"
    echo "Downloading Other Place (dev) from $url..."
    download "$url" "$tmp/$archive" || {
        echo "Download failed (no dev build published on GitHub yet?)." >&2
        exit 1
    }
else
    url="https://github.com/$repo/releases/latest/download/$archive"
    echo "Downloading Other Place from $url..."
    if ! download "$url" "$tmp/$archive"; then
        if [ "$auto_fallback" = 1 ]; then
            dev_url="https://github.com/$repo/releases/download/dev/$archive"
            echo "No stable release found yet; downloading latest dev build from $dev_url..."
            download "$dev_url" "$tmp/$archive" || {
                echo "Download failed (no release or dev build published on GitHub yet?)." >&2
                exit 1
            }
        else
            echo "Download failed (no stable release published on GitHub yet? Try --dev)." >&2
            exit 1
        fi
    fi
fi

tar -xzf "$tmp/$archive" -C "$tmp"
if [ ! -x "$tmp/other-place/other-place" ]; then
    echo "Release archive did not contain other-place/other-place." >&2
    exit 1
fi

new=$("$tmp/other-place/other-place" --version) || {
    echo "The downloaded binary failed to start on this system." >&2
    exit 1
}

mkdir -p "$data" "$bin" "$apps" "$icons"

# Ensure uninstall.sh is present inside the install directory even if an older
# release archive did not bundle it yet.
if [ ! -f "$tmp/other-place/uninstall.sh" ]; then
    if download_quiet "https://raw.githubusercontent.com/$repo/main/uninstall.sh" "$tmp/other-place/uninstall.sh" 2>/dev/null; then
        chmod 0755 "$tmp/other-place/uninstall.sh"
    fi
else
    chmod 0755 "$tmp/other-place/uninstall.sh"
fi
[ -f "$tmp/other-place/linux-update.sh" ] && chmod 0755 "$tmp/other-place/linux-update.sh"

# Swap the whole folder so a running copy keeps its files until it quits.
rm -rf "$dest.new"
mv "$tmp/other-place" "$dest.new"
rm -rf "$dest"
mv "$dest.new" "$dest"

ln -sf "$dest/other-place" "$bin/other-place"
if [ -f "$dest/uninstall.sh" ]; then
    ln -sf "$dest/uninstall.sh" "$bin/other-place-uninstall"
fi
if [ -f "$dest/linux-update.sh" ]; then
    ln -sf "$dest/linux-update.sh" "$bin/other-place-update"
fi

if [ -f "$dest/other-place.png" ]; then
    cp "$dest/other-place.png" "$icons/dev.otherplace.OtherPlace.png"
fi

# Named after the app id gpui gives the window, so the launcher and the
# compositor match it to this entry and its icon.
cat > "$apps/dev.otherplace.OtherPlace.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Other Place
Comment=Twitch player with a custom chat
Exec=$dest/other-place
Icon=$dest/other-place.png
Terminal=false
Categories=AudioVideo;Video;Network;
StartupWMClass=dev.otherplace.OtherPlace
EOF

command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$apps" 2>/dev/null || true
command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -q -t "$data/icons/hicolor" 2>/dev/null || true

if [ "$new" = "$installed" ]; then
    echo "$installed is already up to date (launcher entry refreshed)."
else
    echo "Installed $new."
fi
echo "Start it from your app launcher or run: other-place"
echo "Uninstall later with: other-place-uninstall"

case :$PATH: in
    *":$bin:"*) ;;
    *) echo "Note: add $bin to your PATH to run other-place from a terminal." ;;
esac
