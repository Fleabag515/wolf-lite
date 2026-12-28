#!/bin/bash
# Headless test of what WolfLite does when another program has its port (8090).
# Run under `xvfb-run` (and a session bus), like smoke.sh:
#   smoke-port.sh <path-to-wolf-shell> <screenshot.png>
# Needs xdotool, curl and python3. Uses a throwaway data folder.
set -u
BIN=$1; SHOT=$2
export WEBKIT_DISABLE_SANDBOX_THISISSAFE=1 WEBKIT_DISABLE_DMABUF_RENDERER=1 LIBGL_ALWAYS_SOFTWARE=1 GDK_BACKEND=x11
unset WOLFLITE_PORT WOLFLITE_HIDDEN
T=$(mktemp -d); export WOLFLITE_DATA_DIR=$T/data
FAILS=0; PID=; OTHER=
ok()  { echo "PASS: $*"; }
bad() { echo "FAIL: $*"; FAILS=$((FAILS+1)); }
trap 'kill $PID $OTHER 2>/dev/null; wait 2>/dev/null; rm -rf "$T"' EXIT

wolflite_on() { curl -s -m 3 "http://127.0.0.1:$1/api/update" | grep -q '"current"'; }
until_ok() { local n=$1; shift; for _ in $(seq 1 "$n"); do "$@" && return 0; sleep 0.5; done; return 1; }
titled() { curl -s "http://127.0.0.1:$1/api/tabs" | grep -q "$2"; }
shown() { xdotool search --onlyvisible --name "$1" >/dev/null 2>&1; }
start() { "$BIN" "$@" > "$T/log" 2>&1 & PID=$!; }
stop() { kill $PID 2>/dev/null; wait $PID 2>/dev/null; }
# Another program on all addresses, as llama-swap does it.
occupy() {
  python3 -u -m http.server 8090 --bind 0.0.0.0 --directory "$T" > "$T/other.log" 2>&1 & OTHER=$!
  until_ok 20 curl -s -o /dev/null http://127.0.0.1:8090/ || bad "the other program did not start"
}
free() { kill $OTHER 2>/dev/null; wait $OTHER 2>/dev/null; OTHER=; }
# WolfLite works on this port: a window, and a page of its own whose script reaches the server
works_on() {
  until_ok 80 wolflite_on "$1" && ok "$2: served on $1" || { bad "$2: not served on $1"; cat "$T/log"; return; }
  until_ok 40 shown WolfLite && ok "$2: a window is there" || bad "$2: no window"
  titled "$1" "http://127.0.0.1:$1/start" && ok "$2: the start page is open" || bad "$2: no start page"
  curl -s "http://127.0.0.1:$1/api/tabs/new?url=http://127.0.0.1:$1/about" >/dev/null
  until_ok 40 titled "$1" "WolfLite — about" && ok "$2: its pages load" || bad "$2: its pages don't load"
}
# Started again with an address: that opens in the WolfLite that runs, and nowhere else
hands_over_on() {
  timeout 20 "$BIN" "https://handed-over.invalid/$1" > "$T/second.log" 2>&1
  [ $? = 0 ] && until_ok 20 titled "$1" "handed-over.invalid/$1" && ok "$2: a second start hands over" || { bad "$2: a second start does not hand over"; cat "$T/second.log"; }
}

start; works_on 8090 "8090 free"; hands_over_on 8090 "8090 free"
[ ! -e "$WOLFLITE_DATA_DIR/port.json" ] && ok "8090 free: nothing written down" || bad "8090 free: port.json is there"
stop

occupy
start; works_on 18090 "8090 taken"; hands_over_on 18090 "8090 taken"
grep -qx 18090 "$WOLFLITE_DATA_DIR/port.json" && ok "8090 taken: the port is written down" || bad "8090 taken: port.json"
grep -q handed-over "$T/other.log" && bad "the other program was told an address" || ok "the other program was not told the address"
import -window root "$SHOT" && ok "screenshot saved" || bad "screenshot"

# The other program ends: the WolfLite that runs is still found
free
hands_over_on 18090 "8090 free again"
wolflite_on 8090 && bad "a second WolfLite is running on 8090" || ok "no second WolfLite"
stop
start; works_on 18090 "next start"
stop

# A port that was asked for, and is taken: it says so
occupy
WOLFLITE_PORT=8090 "$BIN" > "$T/log" 2>&1 & PID=$!
until_ok 40 shown "^WolfLite can't start" && ok "WOLFLITE_PORT taken: a message is shown" || bad "WOLFLITE_PORT taken: no message"
import -window root "${SHOT%.png}-message.png"
grep -q "can't use port 8090" "$T/log" && ok "WOLFLITE_PORT taken: printed too" || bad "WOLFLITE_PORT taken: nothing printed"
grep -q panicked "$T/log" && bad "it panicked"
xdotool search --name "^WolfLite can't start" windowfocus key Escape 2>/dev/null
until_ok 10 bash -c "! kill -0 $PID 2>/dev/null"; stop; [ $? = 1 ] && ok "WOLFLITE_PORT taken: ends with an error" || bad "WOLFLITE_PORT taken: wrong exit code"

[ "$FAILS" -eq 0 ] && echo "PORT TEST OK" || { echo "PORT TEST FAILED ($FAILS)"; exit 1; }
