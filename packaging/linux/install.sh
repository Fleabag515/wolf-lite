#!/bin/sh
# Install WolfLite for the current user. Because it lives in your home directory, the
# in-app updater can replace it in place. Only the system parts it needs (the web engine,
# video and sound) need root, and only if some are missing: on Ubuntu and its relatives
# they are installed here, which asks for your password.
#   ./install.sh            install
#   ./install.sh --uninstall
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
PREFIX="${PREFIX:-$HOME/.local}"
BIN="$PREFIX/bin/wolf-shell"
APP="$PREFIX/share/applications/wolflite.desktop"
ICON="$PREFIX/share/icons/hicolor/scalable/apps/wolflite.svg"

refresh_menu() {
  command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$PREFIX/share/applications" 2>/dev/null || true
}

if [ "${1:-}" = "--uninstall" ]; then
  if [ ! -e "$BIN" ] && [ ! -e "$APP" ]; then
    echo "WolfLite is not installed in $PREFIX."
    exit 0
  fi
  # (.old, .new and .bad are what an update keeps next to it for a while)
  rm -f "$BIN" "$BIN.old" "$BIN.new" "$BIN.bad" "$APP" "$ICON"
  refresh_menu
  echo "WolfLite removed. Your bookmarks, history and settings are still in ${XDG_DATA_HOME:-$HOME/.local/share}/wolflite."
  exit 0
fi

# A damaged download, or one for another kind of computer: no system part would help.
if LC_ALL=C ldd "$HERE/bin/wolf-shell" 2>&1 | grep -q "not a dynamic executable"; then
  echo "This copy of WolfLite can't run on this computer: it is damaged, or made for another processor."
  echo "Download it again from github.com/Fleabag515/wolf-lite/releases (it needs a 64-bit Intel or AMD processor)."
  exit 1
fi

# Everything it needs from the system is there, and new enough.
runs() { ! LC_ALL=C ldd -r "$HERE/bin/wolf-shell" 2>&1 | grep -qE "not found|undefined symbol"; }
PARTS="libwebkit2gtk-4.1-0 gstreamer1.0-plugins-good gstreamer1.0-plugins-bad gstreamer1.0-libav gstreamer1.0-pulseaudio"
if command -v apt-get >/dev/null 2>&1; then
  missing=""
  for p in $PARTS; do
    dpkg-query -W -f='${Status}' "$p" 2>/dev/null | grep -q "ok installed" || missing="$missing $p"
  done
  if [ -n "$missing" ] || ! runs; then
    echo "Installing the system parts WolfLite needs. This may ask for your password (nothing shows while you type it)."
    as_root() { if [ "$(id -u)" = 0 ]; then "$@"; else sudo "$@"; fi; }
    as_root apt-get update -qq || true   # one broken source elsewhere must not stop this
    as_root apt-get install -y $PARTS
  fi
fi
if ! runs; then
  echo "WolfLite can't run here yet. It needs WebKitGTK 4.1, version 2.40 or newer"
  echo "(Debian/Ubuntu: libwebkit2gtk-4.1-0; Fedora: webkit2gtk4.1; Arch: webkit2gtk-4.1)."
  exit 1
fi

mkdir -p "$PREFIX/bin" "$PREFIX/share/applications" "$PREFIX/share/icons/hicolor/scalable/apps"
install -m 755 "$HERE/bin/wolf-shell" "$BIN"
install -m 644 "$HERE/share/icons/hicolor/scalable/apps/wolflite.svg" "$ICON"
# Point the launcher at the installed binary (desktop files need an absolute path outside PATH,
# in quotes if there is anything unusual in it; launch.rs writes it the same way).
exec_path=$BIN
case $BIN in *[!A-Za-z0-9_/.,:=@+-]*)
  exec_path="\"$(printf '%s' "$BIN" | sed 's/\\/\\\\\\\\/g; s/["`$]/\\\\&/g; s/%/%%/g')\"" ;;
esac
rm -f "$APP"
EXEC_PATH=$exec_path awk 'index($0, "Exec=wolf-shell") == 1 { $0 = "Exec=" ENVIRON["EXEC_PATH"] substr($0, 16) } 1' \
  "$HERE/share/applications/wolflite.desktop" > "$APP"
chmod 644 "$APP"
refresh_menu
echo "WolfLite is installed. You find it among your apps."
# Pasted into a terminal on a desktop: open it right away. It stays open when the terminal
# is closed (a signal ignored here is ignored by what is started from here).
if [ -t 1 ] && [ -n "${DISPLAY:-}${WAYLAND_DISPLAY:-}" ]; then
  trap '' HUP
  "$BIN" >/dev/null 2>&1 </dev/null &
fi
