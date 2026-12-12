## Install

| System | Download |
| --- | --- |
| macOS 13+ (Apple Silicon and Intel) | `other-place-macos-universal.dmg` or `.zip` |
| Windows 10/11 (x86_64) | `other-place-windows-x86_64.exe` |
| Linux (x86_64) | `other-place-linux-x86_64.tar.gz` |

**macOS:** the app isn't notarized by Apple, so the first time macOS says it
can't be opened. Drag *Other Place* to Applications, then right-click it →
**Open** → **Open** (on macOS 15 and later: try to open it once, then System
Settings → Privacy & Security → **Open Anyway**). Or in Terminal:

```sh
xattr -dr com.apple.quarantine "/Applications/Other Place.app"
```

**Windows:** SmartScreen may warn about an unknown publisher: **More info** →
**Run anyway**.

**Linux:** extract and run `other-place/other-place`, or install it with a
launcher entry and PATH command using:

```sh
curl -fsSL https://raw.githubusercontent.com/serumtoxin/other-place/main/install.sh | sh
```

To uninstall later, run `other-place-uninstall` (or add `--purge` to also remove settings and cache):

```sh
curl -fsSL https://raw.githubusercontent.com/serumtoxin/other-place/main/uninstall.sh | sh
```
