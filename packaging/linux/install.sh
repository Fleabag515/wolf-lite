#!/bin/sh
# Install WolfLite for the current user (no root needed). Because it lives in
# your home directory, the in-app updater can replace it in place.
#   ./install.sh            install
#   ./install.sh --uninstall
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
PREFIX="${PREFIX:-$HOME/.local}"
BIN="$PREFIX/bin/wolf-shell"
APP="$PREFIX/share/applications/wolflite.desktop"
ICON="$PREFIX/share/icons/hicolor/scalable/apps/wolflite.svg"

if [ "${1:-}" = "--uninstall" ]; then
  rm -f "$BIN" "$APP" "$ICON"
  echo "WolfLite removed."
  exit 0
fi

mkdir -p "$PREFIX/bin" "$PREFIX/share/applications" "$PREFIX/share/icons/hicolor/scalable/apps"
install -m 755 "$HERE/bin/wolf-shell" "$BIN"
install -m 644 "$HERE/share/applications/wolflite.desktop" "$APP"
install -m 644 "$HERE/share/icons/hicolor/scalable/apps/wolflite.svg" "$ICON"
# Point the launcher at the installed binary (desktop files need an absolute path outside PATH).
sed -i "s|^Exec=.*|Exec=$BIN|" "$APP"
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$PREFIX/share/applications" 2>/dev/null || true
echo "WolfLite installed to $BIN"
echo "It needs the system WebKitGTK library (Debian/Ubuntu: libwebkit2gtk-4.1-0; Fedora: webkit2gtk4.1; Arch: webkit2gtk-4.1)."
