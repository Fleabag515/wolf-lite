#!/bin/sh
# Install LiteWolf for the current user. Because it lives in your home directory, the
# in-app updater can replace it in place. Only the system parts it needs (the web engine,
# video and sound) need root, and only if some are missing: on Ubuntu and its relatives
# they are installed here, which asks for your password.
#   ./install.sh            install
#   ./install.sh --uninstall
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
PREFIX="${PREFIX:-$HOME/.local}"
BIN="$PREFIX/bin/litewolf"
APP="$PREFIX/share/applications/litewolf.desktop"
ICON="$PREFIX/share/icons/hicolor/scalable/apps/litewolf.svg"
# Up to 0.4.3 LiteWolf was called WolfLite. What goes by these names starts LiteWolf now.
OLD_BIN="$PREFIX/bin/wolf-shell"
OLD_APP="$PREFIX/share/applications/wolflite.desktop"
OLD_ICON="$PREFIX/share/icons/hicolor/scalable/apps/wolflite.svg"

if [ "${1:-}" = "--uninstall" ]; then
  rm -f "$BIN" "$APP" "$ICON" "$OLD_BIN" "$OLD_APP" "$OLD_ICON"
  echo "LiteWolf removed."
  exit 0
fi

# Everything it needs from the system is there, and new enough.
runs() { ! ldd -r "$HERE/bin/litewolf" 2>&1 | grep -qE "not found|undefined symbol"; }
PARTS="libwebkit2gtk-4.1-0 gstreamer1.0-plugins-good gstreamer1.0-plugins-bad gstreamer1.0-libav gstreamer1.0-pulseaudio"
if command -v apt-get >/dev/null 2>&1; then
  missing=""
  for p in $PARTS; do
    dpkg-query -W -f='${Status}' "$p" 2>/dev/null | grep -q "ok installed" || missing="$missing $p"
  done
  if [ -n "$missing" ] || ! runs; then
    echo "Installing the system parts LiteWolf needs. This may ask for your password (nothing shows while you type it)."
    as_root() { if [ "$(id -u)" = 0 ]; then "$@"; else sudo "$@"; fi; }
    as_root apt-get update -qq || true   # one broken source elsewhere must not stop this
    as_root apt-get install -y $PARTS
  fi
fi
if ! runs; then
  echo "LiteWolf can't run here yet. It needs WebKitGTK 4.1, version 2.40 or newer"
  echo "(Debian/Ubuntu: libwebkit2gtk-4.1-0; Fedora: webkit2gtk4.1; Arch: webkit2gtk-4.1)."
  exit 1
fi

mkdir -p "$PREFIX/bin" "$PREFIX/share/applications" "$PREFIX/share/icons/hicolor/scalable/apps"
install -m 755 "$HERE/bin/litewolf" "$BIN"
install -m 644 "$HERE/share/applications/litewolf.desktop" "$APP"
install -m 644 "$HERE/share/icons/hicolor/scalable/apps/litewolf.svg" "$ICON"
install -m 644 "$HERE/share/applications/wolflite.desktop" "$OLD_APP"
rm -f "$OLD_ICON"
ln -sfn litewolf "$OLD_BIN"
# Point the launcher at the installed binary (desktop files need an absolute path outside PATH).
sed -i "s|^Exec=litewolf|Exec=$BIN|" "$APP" "$OLD_APP"
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$PREFIX/share/applications" 2>/dev/null || true
echo "LiteWolf is installed. You find it among your apps."
# Pasted into a terminal on a desktop: open it right away. It stays open when the terminal
# is closed (a signal ignored here is ignored by what is started from here).
if [ -t 1 ] && [ -n "${DISPLAY:-}${WAYLAND_DISPLAY:-}" ]; then
  trap '' HUP
  "$BIN" >/dev/null 2>&1 </dev/null &
fi
