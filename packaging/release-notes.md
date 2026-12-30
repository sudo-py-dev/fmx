## What's new

### Downloads
- FMX says a download is done only when the finished file is really there.
- A remembered download is fetched again when its file was deleted.
- Videos with a very long name, or a name that starts with a dot, no longer fail or disappear.
- Unfinished pieces wait in one folder, `fmx-unfinished-…`, until you try the download again.

### Saving
- **Same folder** goes back from your own folder to the folder of the original files.
- With files from several folders, FMX says that each result is saved beside its original.
- CDs and DVDs are saved in your Music and Videos folders when you choose no other folder.
- A missing or read-only folder gives a clear message.

### Faster and safer
- HEIC and AVIF photos open about four times faster.
- FMX also finds updates on networks that block api.github.com.
- Two security fixes in a library of the Linux version.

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
