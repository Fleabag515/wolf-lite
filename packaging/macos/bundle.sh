#!/bin/bash
# Makes WolfLite.app, and a .zip of it, out of one or more builds of wolf-shell (one for each
# kind of processor; they become one program that runs on all of them). Needs a Mac.
#   bundle.sh <out-folder> <wolf-shell> [<wolf-shell for another processor>]
# It is signed "ad hoc", which Apple silicon insists on. That is no developer's signature:
# macOS warns about a downloaded copy (see the README).
set -euo pipefail
OUT=$1; shift
HERE=$(cd "$(dirname "$0")" && pwd); ROOT=$HERE/../..
VERSION=$(grep -m1 '^version' "$ROOT/rust/Cargo.toml" | cut -d'"' -f2)
APP=$OUT/WolfLite.app
rm -rf "$APP"; mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
lipo -create "$@" -output "$APP/Contents/MacOS/wolf-shell"
chmod 755 "$APP/Contents/MacOS/wolf-shell"
sed "s/@VERSION@/$VERSION/" "$HERE/Info.plist" > "$APP/Contents/Info.plist"
plutil -lint "$APP/Contents/Info.plist"
cp "$ROOT/LICENSE" "$ROOT/NOTICE" "$APP/Contents/Resources/"

ICONS=$(mktemp -d)/WolfLite.iconset; mkdir "$ICONS"
for s in 16 32 128 256; do
  sips -z $s $s "$ROOT/docs/brand/wolflite-icon-256.png" --out "$ICONS/icon_${s}x${s}.png" > /dev/null
done
cp "$ICONS/icon_32x32.png" "$ICONS/icon_16x16@2x.png"
cp "$ICONS/icon_256x256.png" "$ICONS/icon_128x128@2x.png"
iconutil -c icns "$ICONS" -o "$APP/Contents/Resources/WolfLite.icns"

codesign --force --sign - "$APP"
codesign --verify --strict --verbose=2 "$APP"
lipo -info "$APP/Contents/MacOS/wolf-shell"
# (ditto keeps what a Mac needs to know about the files)
ditto -c -k --keepParent "$APP" "$OUT/wolflite-macos-universal.zip"
ls -l "$OUT"
