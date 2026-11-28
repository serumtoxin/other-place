#!/bin/sh
# Builds a release and wraps it in "target/release/Other Place.app", so the
# Dock, menu bar and app switcher show "Other Place".
#
#   scripts/bundle-macos.sh              this Mac's architecture
#   scripts/bundle-macos.sh --universal  Apple Silicon + Intel in one app
#   scripts/bundle-macos.sh --package    also dist/other-place-macos-<arch>.zip
#                                        and .dmg (both flags can be combined)
#
# Environment:
#   CODESIGN_IDENTITY  identity to sign with; default "-" (ad hoc, needs no
#                      developer account or keychain)
#   CARGO_FLAGS        extra cargo build flags, e.g. --locked
set -eu
cd "$(dirname "$0")/.."

universal=false
package=false
for arg in "$@"; do
    case $arg in
        --universal) universal=true ;;
        --package) package=true ;;
        *) echo "unknown option: $arg" >&2; exit 2 ;;
    esac
done
identity=${CODESIGN_IDENTITY:--}

if [ -z "${DEVELOPER_DIR:-}" ] && ! xcrun -sdk macosx --find metal >/dev/null 2>&1 \
    && [ -d /Applications/Xcode.app/Contents/Developer ]; then
    export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
fi

if $universal; then
    arch=universal
    for target in aarch64-apple-darwin x86_64-apple-darwin; do
        # shellcheck disable=SC2086
        cargo build --release ${CARGO_FLAGS:-} -p other-place --target "$target"
    done
    mkdir -p target/release
    lipo -create -output target/release/other-place-universal \
        target/aarch64-apple-darwin/release/other-place \
        target/x86_64-apple-darwin/release/other-place
    binary=target/release/other-place-universal
else
    case $(uname -m) in
        arm64) arch=arm64 ;;
        *) arch=$(uname -m) ;;
    esac
    # shellcheck disable=SC2086
    cargo build --release ${CARGO_FLAGS:-} -p other-place
    binary=target/release/other-place
fi

app="target/release/Other Place.app"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
version=${version:-0.1.0}
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp crates/app/assets/icon/AppIcon.icns "$app/Contents/Resources/AppIcon.icns"
cp "$binary" "$app/Contents/MacOS/other-place"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleName</key><string>Other Place</string>
<key>CFBundleDisplayName</key><string>Other Place</string>
<key>CFBundleIdentifier</key><string>dev.otherplace.OtherPlace</string>
<key>CFBundleExecutable</key><string>other-place</string>
<key>CFBundleIconFile</key><string>AppIcon</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>$version</string>
<key>CFBundleVersion</key><string>${OTHER_PLACE_BUILD:-$version}</string>
<key>LSMinimumSystemVersion</key><string>13.0</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST
# Sign the whole bundle (ad hoc by default, no developer account), so its
# signature carries the bundle id: Notification Center won't take
# notifications from the app otherwise.
codesign --force --sign "$identity" "$app"
"$app/Contents/MacOS/other-place" --version
echo "Built $app ($arch)"

if $package; then
    mkdir -p dist
    zip="dist/other-place-macos-$arch.zip"
    dmg="dist/other-place-macos-$arch.dmg"
    rm -f "$zip" "$dmg"
    # ditto keeps the bundle's symlinks, permissions and signature intact.
    ditto -c -k --sequesterRsrc --keepParent "$app" "$zip"
    stage=$(mktemp -d)
    trap 'rm -rf "$stage"' EXIT
    ditto "$app" "$stage/Other Place.app"
    ln -s /Applications "$stage/Applications"
    hdiutil create -volname "Other Place" -srcfolder "$stage" -fs HFS+ -format UDZO -ov "$dmg" >/dev/null
    echo "Packaged $zip and $dmg"
fi
