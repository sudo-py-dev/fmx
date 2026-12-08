## What's new

**This is an alpha pre-release.** It is for testing and is not offered as an update to
current users. Please report problems on GitHub.

### Interface
- Smaller tool cards, so more tools fit on screen.
- The tool page header shows the first sentence of the description. Hover for the full text.
- The action bar status is one short line.
- In narrow windows the sidebar becomes an icon rail.
- Tool card titles no longer run under the menu button.

### Fixes
- "Shut down when done" no longer fires while new work is running, or after failures.
- Settings that cannot be read are kept instead of being replaced by defaults.
- Retry gives a job a new output name when the old one is taken.
- Right-click menu changes no longer overlap.

### Image presets for each format
- Set your own quality (1–100) and maximum width for each image format with the
  **Configure preset** button in the image tools.

### Maintenance
- yt-dlp 2026.12.06, with a weekly check for newer tool versions.
- Update dependencies.

## Download

| System | File |
|---|---|
| Windows 10/11 (64-bit) | `fmx-@VERSION@-windows-x64-setup.exe` |
| macOS 11+ (Intel and Apple silicon) | `fmx-@VERSION@-macos-universal.dmg` |
| Ubuntu / Debian (64-bit) | `fmx_@VERSION@_amd64.deb` |
| Other Linux (64-bit, portable) | `fmx-@VERSION@-linux-x86_64.tar.gz` |

**macOS:** FMX is not notarized by Apple yet. The first time, right-click FMX in
Applications and choose **Open**.

**Windows:** SmartScreen may warn about an unknown publisher; choose **More info → Run anyway**.

## Verify a download

Every file has a `.minisig` signature made with FMX's release key, and `SHA256SUMS` lists
their checksums. FMX's built-in updater checks the signature before installing anything.
To check a file yourself with [minisign](https://jedisct1.github.io/minisign/):

```
minisign -Vm <file> -P @RELEASE_PUBLIC_KEY@
```
