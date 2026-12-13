# FMX Arabic build

This branch adds an Arabic locale for FMX 0.6.0.

## Build

The GitHub Actions workflow `.github/workflows/build-arabic.yml` runs on pushes
to `feature/arabic-localization`. It checks formatting, runs the Rust test
suite, runs Clippy, builds the Linux release binary and packages it as
`fmx-arabic_0.6.0+ar1_amd64.deb`.

The resulting `fmx-arabic-linux-amd64` workflow artifact is a separate Debian
package for 64-bit Debian/Ubuntu-based systems, including Linux Mint.

## Installation and isolation

The package installs as `fmx-arabic`, uses a separate desktop entry named
`FMX العربية`, and stores its configuration, data and cache separately from
the official FMX installation. Its launcher selects Arabic and disables the
upstream self-update mechanism for this unofficial build.

The bundled FFmpeg, FFprobe and yt-dlp tools live under
`/usr/lib/fmx-arabic/tools`, matching FMX's normal `tools/bin` discovery.

## Fonts and licenses

The Arabic interface bundles Noto Sans Arabic. Its SIL Open Font License is
included in `assets/fonts/NotoSansArabic-OFL.txt` and in the installed package.
