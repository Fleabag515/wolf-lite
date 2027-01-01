#!/bin/sh
# Puts the .deb together.
#   make-deb.sh VERSION WOLF-SHELL WOLFLITE-VAULT OUT.deb
set -eu
VER=$1 SHELL_BIN=$2 VAULT_BIN=$3 OUT=$4
HERE=$(cd "$(dirname "$0")" && pwd)
D=$(mktemp -d)
trap 'rm -rf "$D"' EXIT
chmod 755 "$D"
mkdir -p "$D/DEBIAN" "$D/usr/bin" "$D/usr/lib/wolflite" "$D/usr/lib/systemd/system" \
  "$D/usr/share/applications" "$D/usr/share/icons/hicolor/scalable/apps"
install -m 755 "$SHELL_BIN" "$D/usr/bin/wolf-shell"
install -m 755 "$VAULT_BIN" "$D/usr/lib/wolflite/wolflite-vault"
install -m 644 "$HERE/wolflite-vault.socket" "$HERE/wolflite-vault.service" "$D/usr/lib/systemd/system/"
install -m 644 "$HERE/wolflite.desktop" "$D/usr/share/applications/"
install -m 644 "$HERE/../../docs/brand/wolflite-icon.svg" "$D/usr/share/icons/hicolor/scalable/apps/wolflite.svg"
install -m 755 "$HERE/deb/postinst" "$HERE/deb/prerm" "$HERE/deb/postrm" "$D/DEBIAN/"
cat > "$D/DEBIAN/control" <<EOF
Package: wolflite-shell
Version: $VER
Section: web
Priority: optional
Architecture: amd64
Depends: libwebkit2gtk-4.1-0 (>= 2.40), libgtk-3-0, adduser
Recommends: gstreamer1.0-plugins-good, gstreamer1.0-plugins-bad, gstreamer1.0-libav, gstreamer1.0-pulseaudio
Maintainer: WolfLite <wolflite@localhost>
Description: WolfLite - a tiny, private, fast browser
 Uses the system WebKitGTK engine. Built-in content blocking, SponsorBlock,
 local-first search. No telemetry.
EOF
dpkg-deb -Zxz --build --root-owner-group "$D" "$OUT"
