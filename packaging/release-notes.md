## What's new

### Arabic
- FMX is now available in Arabic, with a mirrored layout. Choose it in Settings → General.
- In Hebrew and Arabic, numbers stay beside their units, and drop-downs and scroll bars are mirrored.

### Nothing gets lost
- Stopping a long recording keeps it.
- FMX asks before closing while jobs are unfinished.
- The queue keeps working while the window is minimized.
- One unreadable CD track no longer throws away the others.
- Cancel and Stop end downloads and picture jobs completely.

### Video and sound
- Phone and camera videos with extra tracks, portrait videos and odd sizes convert correctly.
- Joining clips keeps the sound when one of them is silent.
- Normalize works with more sound rates.

### Pictures and documents
- Phone photos stay upright, and long picture strips are no longer cut off.
- PDFs made by FMX show Hebrew and Arabic text.
- Spreadsheets become PDFs with every row, and with readable dates and percentages.
- Old text files and subtitles open in the right encoding.

### Window
- Slow network disks and open file dialogs no longer freeze the window.
- The welcome guide fits small windows in every language.
- Text on selected choices is easier to read in dark mode.
- New files go to the Downloads, Pictures, Videos and Music folders your desktop uses.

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
