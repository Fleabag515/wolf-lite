#!/bin/bash
# Headless test that WolfLite listens on no network port, whoever has its old one (8090), and
# works like that. Run under `xvfb-run` (and a session bus), like smoke.sh:
#   smoke-port.sh <path-to-wolf-shell> <screenshot.png>
# Needs xdotool, curl, python3 and ss. Uses a throwaway data folder.
set -u
BIN=$1; SHOT=$2
export WEBKIT_DISABLE_SANDBOX_THISISSAFE=1 WEBKIT_DISABLE_DMABUF_RENDERER=1 LIBGL_ALWAYS_SOFTWARE=1 GDK_BACKEND=x11
unset WOLFLITE_PORT WOLFLITE_HIDDEN WOLFLITE_TEST_HTTP WOLFLITE_DATA_DIR
# (HOME as well: the last part goes without WOLFLITE_DATA_DIR)
T=$(mktemp -d); mkdir -p "$T/home" "$T/served"; mkdir -m 700 "$T/run"
export HOME=$T/home XDG_DATA_HOME=$T/home/share XDG_RUNTIME_DIR=$T/run WOLFLITE_DATA_DIR=$T/data
FAILS=0; PID=; OTHER=
ok()  { echo "PASS: $*"; }
bad() { echo "FAIL: $*"; FAILS=$((FAILS+1)); }
check() { local what=$1; shift; if "$@"; then ok "$what"; else bad "$what"; fi; }
privates() { pgrep -f -- "^$BIN --private [0-9]"; }
trap 'kill -CONT $PID 2>/dev/null; kill $PID $OTHER $(privates) 2>/dev/null; wait 2>/dev/null; rm -rf "$T"' EXIT

until_ok() { local n=$1; shift; for _ in $(seq 1 "$n"); do "$@" && return 0; sleep 0.5; done; return 1; }
shown() { xdotool search --onlyvisible --name "$1" >/dev/null 2>&1; }
remembers() { grep -q "$1" "$WOLFLITE_DATA_DIR/tabs.json" 2>/dev/null; }
# A process, and all that it started (the web engine's too)
family() { local c; echo "$1"; for c in $(pgrep -P "$1"); do family "$c"; done; }
# (WolfLite hides its memory from this user's other programs, and with that which sockets are its own.)
sockets() { if [ "$(id -u)" = 0 ]; then ss -ltnpH; else sudo -n ss -ltnpH; fi; }; export -f sockets
listening() { local p; for p in $(for r in "$@"; do family "$r"; done); do sockets | grep "pid=$p,"; done; }
count() { family "$1" | wc -l; }
# (one that has ended listens on nothing either: that is no proof)
silent() { local p; for p in "$@"; do kill -0 "$p" || return 1; done; [ -z "$(listening "$@")" ] || { listening "$@"; return 1; }; }
start() { "$BIN" "$@" > "$T/log" 2>&1 & PID=$!; }
stop() { kill $PID 2>/dev/null; wait $PID 2>/dev/null; }
# Another program with the port
occupy() {
  python3 -u -m http.server 8090 --bind "$1" --directory "$T/served" > "$T/other.log" 2>&1 & OTHER=$!
  until_ok 20 curl -s -o /dev/null http://127.0.0.1:8090/ || bad "the other program did not start"
}
free() { kill $OTHER 2>/dev/null; wait $OTHER 2>/dev/null; OTHER=; }

works() {
  local W=$1; start
  until_ok 40 shown '^WolfLite$' && ok "$W: a window is there" || { bad "$W: no window"; cat "$T/log"; return; }
  timeout 20 "$BIN" "https://handed-over.invalid/${W// /-}" > "$T/second.log" 2>&1
  check "$W: a second start ends well" [ $? = 0 ]
  check "$W: and its address is open in the first" until_ok 20 remembers "handed-over.invalid/${W// /-}"
  timeout 20 "$BIN" --private-window > /dev/null 2>&1
  until_ok 40 shown '^WolfLite \(private\)$' && ok "$W: a private window opens" || bad "$W: no private window"
  sleep 3
  # (the engine's processes are there, so there was something to look at)
  check "$W: $(count $PID) processes, and none listens on a port" silent $PID
  local P; P=$(privates)
  check "$W: nor any of the $(count "$P") of the private window" silent "$P"
  check "$W: nothing is written down about a port" [ ! -e "$WOLFLITE_DATA_DIR/port.json" ]
}

works "8090 free"
kill $(privates); stop
occupy 0.0.0.0
works "8090 taken"
import -window root "$SHOT" && ok "screenshot saved" || bad "screenshot"
check "8090 taken: the other program was not even asked" bash -c "[ \$(grep -c GET '$T/other.log') = 1 ]"
kill $(privates); stop; free
# This one could be an older WolfLite, going by where it listens
occupy 127.0.0.1
works "8090 taken on 127.0.0.1"
check "8090 taken on 127.0.0.1: the other program was told no address" bash -c "! grep -q handed-over '$T/other.log'"
kill $(privates)
until_ok 20 bash -c "! pgrep -f -- '^$BIN --private [0-9]' > /dev/null"

# One that runs and does not answer: no second one in the same data folder
kill -STOP $PID
"$BIN" https://lost.invalid/ > "$T/second.log" 2>&1 & SECOND=$!
check "it hangs: a second start says so" until_ok 60 shown "^WolfLite can't start"
grep -q "does not answer" "$T/second.log" && ok "it hangs: printed too" || { bad "it hangs: nothing printed"; cat "$T/second.log"; }
xdotool search --name "^WolfLite can't start" windowfocus key Escape 2>/dev/null
until_ok 10 bash -c "! kill -0 $SECOND 2>/dev/null"; kill $SECOND 2>/dev/null; wait $SECOND
check "it hangs: the second ends with an error" [ $? = 1 ]
kill -CONT $PID; stop; free

# The way in that the other tests use is not to be opened by accident
port_json() { mkdir -p "$1"; echo 18090 > "$1/port.json"; }
port_json "$WOLFLITE_DATA_DIR"
WOLFLITE_PORT=8190 start
check "WOLFLITE_PORT and port.json: a window is there" until_ok 40 shown '^WolfLite$'; sleep 3
check "WOLFLITE_PORT and port.json: no port" silent $PID; stop
rm "$WOLFLITE_DATA_DIR/port.json"
unset WOLFLITE_DATA_DIR
WOLFLITE_TEST_HTTP=8391 start
check "WOLFLITE_TEST_HTTP without WOLFLITE_DATA_DIR: a window is there" until_ok 40 shown '^WolfLite$'; sleep 3
[ "$(id -u)" = 0 ] || check "another program of this user can't read its memory" bash -c "! cat /proc/$PID/maps > /dev/null 2>&1"
check "WOLFLITE_TEST_HTTP without WOLFLITE_DATA_DIR: no port" silent $PID
check "and it says why" grep -q "WOLFLITE_TEST_HTTP is ignored" "$T/log"; stop
export WOLFLITE_DATA_DIR=$T/data
WOLFLITE_TEST_HTTP=8391 start
check "with both it is there (so this test would see one)" until_ok 40 bash -c "sockets | grep 'pid=$PID,' | grep -q '127.0.0.1:8391'"
stop

[ "$FAILS" -eq 0 ] && echo "PORT TEST OK" || { echo "PORT TEST FAILED ($FAILS)"; exit 1; }
