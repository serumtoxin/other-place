#!/bin/sh
# Uninstalls Other Place on Linux.
#
# Usage:
#   other-place-uninstall
#   curl -fsSL https://raw.githubusercontent.com/serumtoxin/other-place/main/uninstall.sh | sh
#   sh uninstall.sh --purge    # also remove settings, cache, and logs
set -eu

data="${XDG_DATA_HOME:-$HOME/.local/share}"
config="${XDG_CONFIG_HOME:-$HOME/.config}"
cache="${XDG_CACHE_HOME:-$HOME/.cache}"
state="${XDG_STATE_HOME:-$HOME/.local/state}"

dest="$data/other-place"
bin="$HOME/.local/bin"
apps="$data/applications"
desktop="$apps/dev.otherplace.OtherPlace.desktop"
icon="$data/icons/hicolor/256x256/apps/dev.otherplace.OtherPlace.png"

usage() {
    cat <<'EOF'
Usage: uninstall.sh [--purge | --help]

Removes the Other Place binary, desktop launcher entry, icon, and symlinks in
~/.local/bin. Settings, login session, cache, and logs are kept unless --purge
is passed.

Options:
  --purge     Also remove configuration, cache, and log directories
  -h, --help  Show this help message
EOF
}

purge=0
for arg in "$@"; do
    case $arg in
        --purge) purge=1 ;;
        -h|--help) usage; exit 0 ;;
        *) echo "unknown option: $arg (try --help)" >&2; exit 2 ;;
    esac
done

removed=0
remove_path() {
    target="$1"
    if [ -e "$target" ] || [ -L "$target" ]; then
        rm -rf "$target"
        removed=1
    fi
}

remove_path "$bin/other-place"
remove_path "$bin/other-place-uninstall"
remove_path "$bin/other-place-update"
remove_path "$desktop"
remove_path "$icon"
remove_path "$dest.new"
remove_path "$dest"

command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$apps" 2>/dev/null || true
command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -q -t "$data/icons/hicolor" 2>/dev/null || true

if [ "$purge" = 1 ]; then
    remove_path "$config/Other Place"
    remove_path "$cache/Other Place"
    remove_path "$state/Other Place"
    remove_path "$data/Other Place"
fi

if [ "$removed" = 0 ]; then
    echo "Other Place does not appear to be installed."
    exit 0
fi

echo "Uninstalled Other Place."
if [ "$purge" = 1 ]; then
    echo "Removed settings, cache, and logs."
elif [ -d "$config/Other Place" ] || [ -d "$cache/Other Place" ] || [ -d "$state/Other Place" ]; then
    echo "Kept settings and data in \"$config/Other Place\"."
    echo "Re-run with --purge to remove settings, cache, and logs too."
fi
