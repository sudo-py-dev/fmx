## What's new

### Interface
- Icons on the Settings language list (a flag for each language) and on the Appearance buttons.
- A 3-step welcome guide for new users.
- Tool cards are wider, so German, French, Russian and Spanish names are no longer cut off.
- The tool page header shows the first sentence of the description. Hover for the full text.
- The action bar status is one short line.
- In narrow windows the sidebar becomes an icon rail.
- Hebrew e-book cards show their format (EPUB, MOBI and so on).
- A Retry button on each failed job in the queue.

### Fixes
- "Shut down when done" no longer fires while new work is running, or after failures.
- Settings that cannot be read are kept instead of being replaced by defaults.
- Retry gives a job a new output name when the old one is taken.
- Right-click menu changes no longer overlap.
- Screen recording works with FFmpeg 9.1.

### Image presets for each format
- Set your own quality (1-100) and maximum width for each image format with the
  **Configure preset** button in the image tools.

### Security and maintenance
- FFmpeg 9.1 and yt-dlp 2026.12.06, with a weekly check for newer tool versions.
- FFmpeg is limited to the file, pipe and capture protocols it needs.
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
