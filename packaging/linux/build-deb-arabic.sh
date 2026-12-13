#!/bin/sh
# Build a separate Arabic FMX .deb without replacing the official fmx package.
# Usage: sh packaging/linux/build-deb-arabic.sh <version> <release-bin-dir> <output-dir>
set -eu

version="$1"
bin="$2"
out="$3"
here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
root="$(mktemp -d)"
chmod 755 "$root"
trap 'rm -rf "$root"' EXIT

install -dm755 "$root/usr/lib/fmx-arabic/tools"
if [ -x "$bin/tools/bin/ffmpeg" ] && [ -x "$bin/tools/bin/yt-dlp" ]; then
    cp -r "$bin/tools/bin" "$bin/tools/lib" "$root/usr/lib/fmx-arabic/tools/"
else
    (cd "$repo" && cargo xtask fetch-bundled "$root/usr/lib/fmx-arabic/tools" linux64)
fi

install -Dm755 "$bin/fmx" "$root/usr/lib/fmx-arabic/fmx"
install -Dm644 "$here/fmx-arabic.desktop" "$root/usr/share/applications/fmx-arabic.desktop"
for size in 16 24 32 48 64 128 256 512; do
    install -Dm644 "$repo/packaging/icons/fmx-${size}.png" "$root/usr/share/icons/hicolor/${size}x${size}/apps/fmx-arabic.png"
done
install -Dm644 "$repo/README.md" "$root/usr/share/doc/fmx-arabic/README.md"
install -Dm644 "$repo/LICENSE-MIT" "$root/usr/share/doc/fmx-arabic/copyright"
install -Dm644 "$repo/packaging/THIRD-PARTY-NOTICES.md" "$root/usr/share/doc/fmx-arabic/THIRD-PARTY-NOTICES.md"
install -Dm644 "$repo/assets/fonts/NotoSansArabic-OFL.txt" "$root/usr/share/doc/fmx-arabic/NotoSansArabic-OFL.txt"
install -Dm644 "$repo/assets/fonts/NotoSansHebrew-OFL.txt" "$root/usr/share/doc/fmx-arabic/NotoSansHebrew-OFL.txt"

# FMX searches tools/bin beside its executable; keep the bundled tools under this directory.
# Keep the Arabic build separate from the official app's settings, logs and process identity.
mkdir -p "$root/usr/bin"
cat > "$root/usr/bin/fmx-arabic" <<'LAUNCHER'
#!/bin/sh
set -eu
export FMX_LANG="${FMX_LANG:-ar}"
export FMX_DISABLE_UPDATES=1
export XDG_CONFIG_HOME="${XDG_CONFIG_HOME:-$HOME/.config}/fmx-arabic"
export XDG_DATA_HOME="${XDG_DATA_HOME:-$HOME/.local/share}/fmx-arabic"
export XDG_CACHE_HOME="${XDG_CACHE_HOME:-$HOME/.cache}/fmx-arabic"
exec /usr/lib/fmx-arabic/fmx "$@"
LAUNCHER
chmod 755 "$root/usr/bin/fmx-arabic"

mkdir -p "$root/debian"
printf 'Source: fmx-arabic\n' > "$root/debian/control"
depends="$(cd "$root" && dpkg-shlibdeps -O usr/lib/fmx-arabic/fmx 2>/dev/null | sed -n 's/^shlibs:Depends=//p')"
rm -rf "$root/debian"
size="$(du -sk "$root" | cut -f1)"

mkdir -p "$root/DEBIAN"
cat > "$root/DEBIAN/control" <<CONTROL
Package: fmx-arabic
Version: $version
Section: video
Priority: optional
Architecture: amd64
Maintainer: DB-Lenrah <https://github.com/DB-Lenrah>
Installed-Size: $size
Depends: ${depends:-libc6}, libxkbcommon-x11-0
Suggests: poppler-utils, ghostscript, xorriso, calibre
Homepage: https://github.com/DB-Lenrah/fmx
Description: FMX Arabic - all-in-one media, document and disc converter
 Arabic-language build of Free Media Xpress, installed alongside official FMX.
 Ships its own ffmpeg, ffprobe and yt-dlp and uses separate settings and logs.
CONTROL

mkdir -p "$out"
dpkg-deb --root-owner-group -Zxz -z9 --build "$root" "$out/fmx-arabic_${version}_amd64.deb"
