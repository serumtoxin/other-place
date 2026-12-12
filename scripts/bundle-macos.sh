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
#   CODESIGN_IDENTITY  identity to sign with; defaults to "Other Place Signing"
#                      if installed in your keychain, otherwise "-" (ad hoc)
#   CODESIGN_KEYCHAIN  optional keychain path containing CODESIGN_IDENTITY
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
if [ -n "${CODESIGN_IDENTITY:-}" ]; then
    identity="$CODESIGN_IDENTITY"
else
    # Reuse the persistent local signing certificate if installed in the user's
    # keychain so local builds match GitHub Actions builds.
    found=$(security find-identity -p codesigning 2>/dev/null \
        | grep '"Other Place Signing"' \
        | sed -n 's/^[[:space:]]*[0-9]*) \([0-9A-F]\{40\}\) .*/\1/p' \
        | head -n 1 || true)
    identity="${found:--}"
fi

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
# Sign the whole bundle. When a persistent certificate is configured (via
# CODESIGN_IDENTITY or a local "Other Place Signing" cert), every build shares
# the same Designated Requirement so macOS Keychain & firewall permissions
# persist across updates. Falls back to ad hoc ("-") when no cert is present.
if [ -n "${CODESIGN_KEYCHAIN:-}" ]; then
    codesign --force --sign "$identity" --keychain "$CODESIGN_KEYCHAIN" --timestamp=none "$app"
elif [ "$identity" = "-" ]; then
    codesign --force --sign "-" "$app"
else
    codesign --force --sign "$identity" --timestamp=none "$app"
fi
codesign -d -r- "$app" 2>&1 | grep -E '^(Executable|designated)' || true
"$app/Contents/MacOS/other-place" --version
echo "Built $app ($arch, signed: $identity)"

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
