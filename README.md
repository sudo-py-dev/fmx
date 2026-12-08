<div align="center">
  <img src="packaging/icons/fmx-128.png" alt="FMX icon" width="88">
  <h1>FMX</h1>
  <p><strong>Convert video, audio, images, documents and discs.</strong></p>
  <p>Free, open source, no ads and no account.<br>For Windows, macOS and Linux, in 6 languages.</p>

[**Download FMX**](#download) · [First conversion](#your-first-conversion) · [What it does](#what-it-does) · [Problems and fixes](#problems-and-fixes)

[![Latest release](https://img.shields.io/github/v/release/sudo-py-dev/fmx?color=3584e4)](https://github.com/sudo-py-dev/fmx/releases/latest)
[![License: MIT or Apache-2.0](https://img.shields.io/badge/license-MIT%20%2F%20Apache--2.0-9141ac)](#license)

</div>

![FMX main window](assets/screenshot.png)

Add your files, pick a format and let the queue do the work. FFmpeg and yt-dlp are included.

## Download

Get the file for your computer from the **[latest release](https://github.com/sudo-py-dev/fmx/releases/latest)**:

| Computer | File | Then |
| --- | --- | --- |
| **Windows 10 / 11** (64-bit) | `…-windows-x64-setup.exe` | Run it and follow the steps. |
| **macOS 11+** (Intel or Apple silicon) | `…-macos-universal.dmg` | Open it and drag FMX to Applications. |
| **Ubuntu / Debian** | `…_amd64.deb` | Double-click it, or run `sudo apt install ./fmx_*_amd64.deb` |
| **Other Linux** (x86-64) | `…-linux-x86_64.tar.gz` | Unpack it and run `./fmx`. Keep the `tools/` folder beside it. |

**Windows says "Windows protected your PC"?** Click **More info**, then **Run anyway**.
**Mac says FMX "can't be opened"?** Right-click FMX in Applications and choose **Open** the first time.

## Your first conversion

1. **Pick a format.** Choose a category on the left, then a format such as MP4 or MP3.
2. **Add files.** Drag them into the window or click **Add files**.
3. **Check the output folder.**
4. **Click Add to queue.** If automatic start is off, click **Start** in the queue.

The defaults work for most people. Open **Output settings** or **Edit** for more control.

![Converting a video in FMX](assets/screenshot-editor.png)

## What it does

| Category | Examples |
| --- | --- |
| **Video** | MP4, MKV, WebM, MOV, AVI, GIF. Join, crop, rotate, subtitles, watermark. |
| **Phones and devices** | Presets for iPhone, iPad, Android, TVs, YouTube, WhatsApp, PlayStation, Xbox. |
| **Audio** | MP3, M4A, FLAC, WAV, OGG. Extract audio, ringtones, tags and cover art. |
| **Edit media** | Trim, split, change speed, reverse, fade. Media info and repair. |
| **Images** | JPG, PNG, WebP and more. Resize, combine, remove photo metadata. Opens HEIC. |
| **Documents** | Pictures to PDF, PDF to Word, Excel or pictures, Office to PDF. Merge, split, shrink PDFs. eBooks. |
| **Discs and ISO** | Copy DVDs and Blu-rays, rip music CDs, make or open ISO files. |
| **Download and record** | Download videos from a link, record the screen or microphone, take a screenshot. |

Also: batch queue with parallel jobs, favorites, search (**Ctrl+F**, **⌘F** on macOS), light and dark mode, and a right-click **Convert with FMX** menu on Windows and Linux.

Languages: English, Español, Français, Deutsch, עברית (mirrored layout) and Русский.

## Problems and fixes

1. Open **Settings → General** and turn on **Debug logging**.
2. Try again.
3. Click **Open logs folder** and attach the files when you [report the problem](https://github.com/sudo-py-dev/fmx/issues).

If FMX closes unexpectedly it saves a crash report there and tells you next time.

- Copy-protected DVDs and Blu-rays can't be converted.
- Some tools need an extra program: Poppler (PDF to pictures, Word, text), Ghostscript (smaller PDFs), Calibre (Kindle books), xorriso (folder to ISO), LibreOffice (old `.doc` and `.ppt`). **Settings → Programs** shows what FMX found.
- On Linux with Wayland, screen capture asks you to pick the screen in the system dialog.
- On Windows and Mac, choose your language in **Settings → General**.
- On Ubuntu, turn off the right-click menu in Settings before uninstalling.
- Updates are signed. FMX checks once a day and shows a blue dot on **Settings**.

## Build it yourself

FMX is written in Rust only (Rust 1.95 or newer). See **[DEVELOPMENT.md](DEVELOPMENT.md)** to build, test and contribute.

## License

[MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE).
