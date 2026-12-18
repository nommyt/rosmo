#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
cargo build --locked --release
app="${1:-target/rosmo.app}"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" target/rosmo.iconset
cp packaging/Info.plist "$app/Contents/"
cp target/release/rosmo "$app/Contents/MacOS/"
cp -R licenses THIRD_PARTY.md "$app/Contents/Resources/"
for size in 16 32 128 256 512; do
    magick -background none packaging/rosmo.svg -resize "$size" "target/rosmo.iconset/icon_${size}x${size}.png"
    magick -background none packaging/rosmo.svg -resize "$((size * 2))" "target/rosmo.iconset/icon_${size}x${size}@2x.png"
done
iconutil -c icns target/rosmo.iconset -o "$app/Contents/Resources/rosmo.icns"
codesign --force --sign - "$app"
codesign --verify --deep --strict "$app"
