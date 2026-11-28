#!/bin/sh
# Installs or updates Other Place on Linux from GitHub Releases. Nothing is
# built here.
#
#   sh linux-update.sh           the latest release (v0.1.0, …)
#   sh linux-update.sh --dev     the newest development build: the `dev`
#                                prerelease that .github/workflows/build.yml
#                                replaces on every push to main
#   sh linux-update.sh --stable  back from development builds to releases
#
# Without a flag it stays on what is installed. Development builds then
# update themselves; releases tell you when a newer one is out, and running
# this again (or `other-place-update`) installs it. It also repairs the
# launcher entry.
#
# Installs to ~/.local/share/other-place, with `other-place` and
# `other-place-update` in ~/.local/bin and a launcher entry. Needs curl and tar.
set -eu

repo=serumtoxin/other-place
archive=other-place-linux-x86_64.tar.gz
data="${XDG_DATA_HOME:-$HOME/.local/share}"
dest="$data/other-place"
bin="$HOME/.local/bin"
apps="$data/applications"

installed=$("$dest/other-place" --version 2>/dev/null || true)
case $installed in
    *"(build "*) channel=dev ;;
    *) channel=stable ;;
esac
for arg in "$@"; do
    case $arg in
        --dev) channel=dev ;;
        --stable) channel=stable ;;
        *) echo "unknown option: $arg (use --dev or --stable)" >&2; exit 2 ;;
    esac
done
if [ "$channel" = dev ]; then
    url="https://github.com/$repo/releases/download/dev/$archive"
else
    url="https://github.com/$repo/releases/latest/download/$archive"
fi

command -v curl >/dev/null 2>&1 || {
    echo "Needs curl." >&2
    exit 1
}
[ "$(uname -m)" = x86_64 ] || {
    echo "Only x86_64 builds exist (this is $(uname -m))." >&2
    exit 1
}

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
echo "Downloading $url…"
curl -fL --progress-bar -o "$tmp/$archive" "$url" || {
    echo "Download failed (no $channel build on GitHub yet?)." >&2
    exit 1
}
tar -xzf "$tmp/$archive" -C "$tmp"
new=$("$tmp/other-place/other-place" --version) || {
    echo "The downloaded program doesn't start on this system." >&2
    exit 1
}

if [ "$new" = "$installed" ]; then
    echo "$installed is up to date."
    exit 0
fi

# Swap the whole folder, so a running copy keeps its files until it quits.
mkdir -p "$data" "$bin" "$apps"
rm -rf "$dest.new"
mv "$tmp/other-place" "$dest.new"
rm -rf "$dest"
mv "$dest.new" "$dest"

ln -sf "$dest/other-place" "$bin/other-place"
ln -sf "$dest/linux-update.sh" "$bin/other-place-update"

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

echo "Installed $new. Start it from the launcher or run: other-place"
case :$PATH: in
    *":$bin:"*) ;;
    *) echo "(Add $bin to your PATH to run other-place and other-place-update from a terminal.)" ;;
esac
