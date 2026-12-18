#!/bin/sh
set -eu
cd "$(dirname "$0")"
prefix="$HOME/.local"
command -v ffmpeg >/dev/null && command -v ffprobe >/dev/null || {
    echo "FFmpeg is required. On Omarchy run sudo pacman -S --needed ffmpeg wayland libxkbcommon" >&2
    exit 1
}
install -Dm755 rosmo "$prefix/bin/rosmo"
install -Dm644 rosmo.svg "$prefix/share/icons/hicolor/scalable/apps/rosmo.svg"
mkdir -p "$prefix/share/applications"
sed "s|^Exec=.*|Exec=\"$prefix/bin/rosmo\" %F|" rosmo.desktop > "$prefix/share/applications/rosmo.desktop"
echo "Installed rosmo in $prefix/bin. Launch it from your app menu."
