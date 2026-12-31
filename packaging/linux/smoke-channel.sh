#!/bin/bash
# Headless test of how WolfLite's processes find and ask each other (rust/wl-channel): a second
# start, private windows, one that takes the place of another, and a WolfLite that was killed.
# Run under `xvfb-run` (and a session bus), like smoke.sh:
#   smoke-channel.sh <path-to-wolf-shell> [<path-to-an-older-wolf-shell>]
# Needs curl, python3, strace and ss. Uses a throwaway data folder. What each of them does is
# looked at over HTTP, which is only there because of WOLFLITE_TEST_HTTP.
set -u
BIN=$1; OLD=${2:-}
export WEBKIT_DISABLE_SANDBOX_THISISSAFE=1 WEBKIT_DISABLE_DMABUF_RENDERER=1 LIBGL_ALWAYS_SOFTWARE=1 GDK_BACKEND=x11
unset WOLFLITE_PORT WOLFLITE_HIDDEN
T=$(mktemp -d); export WOLFLITE_DATA_DIR=$T/data XDG_RUNTIME_DIR=$T/run WOLFLITE_TEST_HTTP=8090
mkdir -m 700 "$XDG_RUNTIME_DIR"
SOCKETS=$XDG_RUNTIME_DIR/wolflite
FAILS=0; PID=; OTHER=
ok()  { echo "PASS: $*"; }
bad() { echo "FAIL: $*"; FAILS=$((FAILS+1)); }
check() { local what=$1; shift; if "$@"; then ok "$what"; else bad "$what"; fi; }
privates() { pgrep -f -- "^($BIN|${OLD:-$BIN}) --private [0-9]"; }
trap 'kill $PID $OTHER $(privates) 2>/dev/null; wait 2>/dev/null; rm -rf "$T"' EXIT

until_ok() { local n=$1; shift; for _ in $(seq 1 "$n"); do "$@" && return 0; sleep 0.5; done; return 1; }
wolflite_on() { curl -s -m 3 "http://127.0.0.1:$1/api/update" | grep -q '"current"'; }
has() { curl -s -m 5 "http://127.0.0.1:$1$2" | grep -q "$3"; }
port_of() { ss -ltnpH | grep "pid=$1," | grep -o '127.0.0.1:[0-9]*' | cut -d: -f2; }
# (one that has ended, and that nobody asked about yet, has no command line)
ended() { [ -z "$(tr -d '\0' 2>/dev/null < "/proc/$1/cmdline")" ]; }
one_private() { [ "$(privates | wc -l)" = 1 ]; }
no_private() { ! privates > /dev/null; }
sockets() { [ "$(ls "$SOCKETS" 2>/dev/null | grep -c 'sock$')" = "$1" ]; }
start() { "$BIN" "$@" > "$T/log" 2>&1 & PID=$!; }
stop() { kill -9 $PID 2>/dev/null; wait $PID 2>/dev/null; }
# (kill -9 leaves everything as it is; this ends as it does when you close the last window)
close() { curl -s "http://127.0.0.1:$1/api/window/close" > /dev/null; until_ok 20 ended $PID; }

all_on() {
  local P=$1 W=$2
  until_ok 80 wolflite_on "$P" && ok "$W: runs, on $P" || { bad "$W: does not run on $P"; cat "$T/log"; return; }
  check "$W: it has one socket, for this user only" [ "$(stat -c %a "$SOCKETS" "$SOCKETS"/*.sock | tr '\n' ' ')" = "700 600 " ]

  # A second start with an address
  timeout 20 strace -f -e trace=connect -o "$T/trace" "$BIN" "https://second.invalid/$P" > "$T/second.log" 2>&1
  check "$W: a second start ends well" [ $? = 0 ]
  check "$W: its address is open in the first" until_ok 10 has "$P" /api/tabs "second.invalid/$P"
  check "$W: it used the socket" grep -q 'AF_UNIX.*wolflite-.*= 0' "$T/trace"
  check "$W: and no port" bash -c "! grep -q 'AF_INET' '$T/trace'"
  # ... and with 5 at once
  local all=(); for i in 1 2 3 4 5; do timeout 20 "$BIN" "https://five.invalid/$P-$i" > /dev/null 2>&1 & all+=($!); done
  local done=0; for p in "${all[@]}"; do wait "$p" && done=$((done+1)); done
  check "$W: five starts at once all end well" [ $done = 5 ]
  check "$W: each address is open once" [ "$(curl -s "http://127.0.0.1:$P/api/tabs" | grep -o "\"url\":\"https://five.invalid/$P-[1-5]" | sort -u | wc -l)" = 5 ]

  # How big a site is, which a private window neither knows nor writes down
  curl -s "http://127.0.0.1:$P/api/tabs/new?url=https%3A%2F%2Fzoomed.invalid%2F" > /dev/null
  check "$W: a site is zoomed" has "$P" "/api/zoom/step?by=1" '"here":110'
  check "$W: and written down" until_ok 10 grep -qs zoomed.invalid "$WOLFLITE_DATA_DIR/zoom.json"
  cp "$WOLFLITE_DATA_DIR/zoom.json" "$T/zoom.before"

  # A private window, and what it asks the one it was opened from
  check "$W: a search engine is chosen" has "$P" "/api/search/setting/set?engine=brave" '"engine":"brave"'
  timeout 20 "$BIN" --private-window https://private.invalid/ > /dev/null 2>&1
  until_ok 40 one_private && ok "$W: a private window opens" || { bad "$W: no private window"; return; }
  local A Q; A=$(privates); until_ok 40 test -n "$(port_of "$A")"; sleep 1; Q=$(port_of "$A")
  check "$W: with the address" until_ok 40 has "$Q" /api/tabs private.invalid
  check "$W: that only it knows" bash -c "! curl -s http://127.0.0.1:$P/api/tabs | grep -q private.invalid"
  check "$W: SmartScreen is not for it to choose" has "$Q" "/api/smartscreen/set?on=1" 'chosen in a normal window'
  check "$W: it has the search engine you chose" has "$Q" /api/search/setting '"engine":"brave"'
  check "$W: another one chosen in it" has "$Q" "/api/search/setting/set?engine=google" '"engine":"google"'
  check "$W: counts there" has "$Q" /api/search/setting '"engine":"google"'
  check "$W: but not in the one it was opened from" has "$P" /api/search/setting '"engine":"brave"'
  check "$W: and isn't saved" grep -q '"search_engine": "brave"' "$WOLFLITE_DATA_DIR/settings.json"
  check "$W: a site is zoomed in it" has "$Q" "/api/zoom/step?by=1" '"here":110'
  curl -s "http://127.0.0.1:$Q/api/tabs/new?url=https%3A%2F%2Fzoomed.invalid%2F" > /dev/null
  check "$W: one zoomed outside of it is at 100% there" has "$Q" /api/zoom '"here":100'
  check "$W: and not on its list" bash -c "! curl -s http://127.0.0.1:$Q/api/zoom | grep -q zoomed.invalid"
  sleep 3
  check "$W: its zoom isn't written down" cmp -s "$WOLFLITE_DATA_DIR/zoom.json" "$T/zoom.before"
  check "$W: nor known outside of it" bash -c "! curl -s http://127.0.0.1:$P/api/zoom | grep -q private.invalid"
  check "$W: a bookmark made in it" has "$Q" "/api/bookmarks/add?title=Kept&url=https%3A%2F%2Fkept.invalid%2F$P" '"ok":true'
  check "$W: is there in the one it was opened from" has "$P" "/api/bookmarks/check?url=https%3A%2F%2Fkept.invalid%2F$P" '"bookmarked":true'

  # Another private window takes its place
  curl -s "http://127.0.0.1:$Q/api/window/close" > /dev/null; until_ok 20 no_private
  timeout 20 "$BIN" --private-window > /dev/null 2>&1; until_ok 40 one_private; A=$(privates)
  until_ok 40 bash -c "ss -ltnpH | grep -q 'pid=$A,'"; Q=$(port_of "$A")
  until_ok 40 has "$Q" /api/tabs '"id"'
  check "$W: a private window is asked for another in its place" has "$Q" "/api/window/private?instead=1&tor=0" '"instead":true'
  check "$W: the old one closes" until_ok 60 ended "$A"
  check "$W: the new one stays" one_private
  A=$(privates); Q=$(port_of "$A")
  check "$W: it still knows where it was opened from" has "$Q" "/api/bookmarks/add?title=Two&url=https%3A%2F%2Ftwo.invalid%2F$P" '"ok":true'
  check "$W: and that one has the bookmark" has "$P" "/api/bookmarks/check?url=https%3A%2F%2Ftwo.invalid%2F$P" '"bookmarked":true'
  curl -s "http://127.0.0.1:$Q/api/window/close" > /dev/null
  check "$W: the private window closes" until_ok 20 no_private

  # Killed, and started again
  stop
  check "$W: killed, its socket is still there" sockets 1
  start
  check "$W: it starts again" until_ok 80 wolflite_on "$P"
  check "$W: the zoomed site is remembered" has "$P" /api/zoom zoomed.invalid
  check "$W: until it is forgotten" bash -c "! curl -s 'http://127.0.0.1:$P/api/zoom/forget?site=zoomed.invalid' | grep -q zoomed.invalid"
  timeout 20 "$BIN" "https://again.invalid/$P" > /dev/null 2>&1
  check "$W: and is found again" until_ok 10 has "$P" /api/tabs "again.invalid/$P"
  # Closed and started in the same moment: the new one waits, and runs
  local before=$PID
  curl -s "http://127.0.0.1:$P/api/window/close" > /dev/null
  start; until_ok 60 ended "$before"
  until_ok 60 wolflite_on "$P" && ! ended $PID && ok "$W: started while it closes, it runs" || { bad "$W: started while it closes, it does not run"; cat "$T/log"; }
  check "$W: it closes" close "$P"
  check "$W: nothing is left of it" sockets 0
}

start; all_on 8090 "alone"

if [ -n "$OLD" ]; then
  # An older WolfLite, which has a port and no channel, runs when this one is started. (The other
  # way the older one finds nothing, and runs next to it: see docs/HANDOFF.md.)
  WOLFLITE_TEST_HTTP=8391
  "$OLD" > "$T/log" 2>&1 & PID=$!; OLDER=$PID
  until_ok 80 wolflite_on 8090 || bad "the older one does not start"
  timeout 30 "$BIN" https://new-to-old.invalid/ > "$T/second.log" 2>&1
  check "older one runs: a start of this one ends well" [ $? = 0 ]
  check "older one runs: it opens the address" until_ok 10 has 8090 /api/tabs new-to-old.invalid
  # Updating from it: it is closing when this one starts
  start --after-update
  sleep 3; check "after an update: it waits for the older one to end" bash -c "! curl -s -o /dev/null http://127.0.0.1:8391/"
  kill -9 $OLDER; wait $OLDER 2>/dev/null
  check "after an update: and then runs" until_ok 40 wolflite_on 8391
  check "it closes" close 8391
fi

# Another program on all addresses, as llama-swap does it.
python3 -u -m http.server 8090 --bind 0.0.0.0 --directory "$T/run" > "$T/other.log" 2>&1 & OTHER=$!
until_ok 20 curl -s -o /dev/null http://127.0.0.1:8090/ || bad "the other program did not start"
WOLFLITE_TEST_HTTP=18090
start; all_on 18090 "8090 taken"
check "the other program was told nothing" bash -c "! grep -q 'invalid\|/api/' '$T/other.log'"

[ "$FAILS" -eq 0 ] && echo "CHANNEL TEST OK" || { echo "CHANNEL TEST FAILED ($FAILS)"; exit 1; }
