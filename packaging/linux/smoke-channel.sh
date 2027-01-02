#!/bin/bash
# Headless test of how LiteWolf's processes find and ask each other (rust/wl-channel): a second
# start, private windows, one that takes the place of another, and a LiteWolf that was killed,
# is busy, hangs, was started from another environment, or can't have a lock or a socket, and
# what a start does if other programs have the ports of an older version. And
# whether a version that an update installed is kept or replaced by the one before.
# Run under `xvfb-run` (and a session bus), like smoke.sh:
#   smoke-channel.sh <path-to-wolf-shell> [<path-to-an-older-wolf-shell>]
# Needs curl, python3, strace, xdotool and ss. Uses a throwaway data folder. What each of them does is
# looked at over HTTP, which is only there because of WOLFLITE_TEST_HTTP.
set -u
BIN=$1; OLD=${2:-}
export WEBKIT_DISABLE_SANDBOX_THISISSAFE=1 WEBKIT_DISABLE_DMABUF_RENDERER=1 LIBGL_ALWAYS_SOFTWARE=1 GDK_BACKEND=x11
unset WOLFLITE_PORT WOLFLITE_HIDDEN
T=$(mktemp -d); export WOLFLITE_DATA_DIR=$T/data XDG_RUNTIME_DIR=$T/run WOLFLITE_TEST_HTTP=8090
mkdir -m 700 "$XDG_RUNTIME_DIR"
SOCKETS=$XDG_RUNTIME_DIR/wolflite
FAILS=0; PID=; OTHER=; WEB=
ok()  { echo "PASS: $*"; }
bad() { echo "FAIL: $*"; FAILS=$((FAILS+1)); }
check() { local what=$1; shift; if "$@"; then ok "$what"; else bad "$what"; fi; }
privates() { pgrep -f -- "^($BIN|${OLD:-$BIN}) --private [0-9]"; }
WAY=() # what is put where sockets go
trap 'kill -9 $PID $OTHER $WEB $(privates) 2>/dev/null; wait 2>/dev/null; rmdir "${WAY[@]}" 2>/dev/null; rm -rf "$T"' EXIT

until_ok() { local n=$1; shift; for _ in $(seq 1 "$n"); do "$@" && return 0; sleep 0.5; done; return 1; }
wolflite_on() { curl -s -m 3 "http://127.0.0.1:$1/api/update" | grep -q '"current"'; }
has() { curl -s -m 5 "http://127.0.0.1:$1$2" | grep -q "$3"; }
port_of() { ss -ltnpH | grep "pid=$1," | grep -o '127.0.0.1:[0-9]*' | cut -d: -f2; }
shown() { xdotool search --onlyvisible --name "$1" > /dev/null 2>&1; }
has_port() { [ -n "$(port_of "$1")" ]; }
# (one that has ended, and that nobody asked about yet, has no command line)
ended() { [ -z "$(tr -d '\0' 2>/dev/null < "/proc/$1/cmdline")" ]; }
one_private() { [ "$(privates | wc -l)" = 1 ]; }
no_private() { ! privates > /dev/null; }
sockets() { [ "$(ls "$SOCKETS" 2>/dev/null | grep -c 'sock$')" = "$1" ]; }
start() { "$BIN" "$@" > "$T/log" 2>&1 & PID=$!; }
stop() { kill -9 $PID 2>/dev/null; wait $PID 2>/dev/null; }
# Closes the message why a start failed, and waits until that start has ended. (On a slow computer
# the message may not listen to the keyboard yet when it is on the screen.)
close_message() {
  for _ in $(seq 1 30); do
    xdotool search --name "^LiteWolf can't start" windowfocus key Escape 2>/dev/null
    until_ok 1 ended "$1" && return 0
  done
  return 1
}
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

  # A private window, and what it asks the one it was opened from
  timeout 20 "$BIN" --private-window https://private.invalid/ > /dev/null 2>&1
  until_ok 40 one_private && ok "$W: a private window opens" || { bad "$W: no private window"; return; }
  local A Q; A=$(privates); until_ok 40 has_port "$A"; Q=$(port_of "$A")
  check "$W: with the address" until_ok 40 has "$Q" /api/tabs private.invalid
  check "$W: that only it knows" bash -c "! curl -s http://127.0.0.1:$P/api/tabs | grep -q private.invalid"
  check "$W: a bookmark made in it" has "$Q" "/api/bookmarks/add?title=Kept&url=https%3A%2F%2Fkept.invalid%2F$P" '"ok":true'
  check "$W: is there in the one it was opened from" has "$P" "/api/bookmarks/check?url=https%3A%2F%2Fkept.invalid%2F$P" '"bookmarked":true'

  # Another private window takes its place
  curl -s "http://127.0.0.1:$Q/api/window/close" > /dev/null; until_ok 20 no_private
  timeout 20 "$BIN" --private-window > /dev/null 2>&1; until_ok 40 one_private; A=$(privates)
  until_ok 40 has_port "$A"; Q=$(port_of "$A")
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

# A start that has a hard time to reach the one that runs
hard() {
  local P=$1 NEXT WEBPORT
  start; until_ok 80 wolflite_on "$P" || { bad "it does not run on $P"; cat "$T/log"; return; }

  # The print dialog, which any page can open, keeps the thread of the window busy.
  mkdir "$T/www"; echo '<title>p</title><script>setTimeout(()=>print(),500)</script>' > "$T/www/p.html"
  python3 -u -m http.server 0 --bind 127.0.0.1 --directory "$T/www" > "$T/web.log" 2>&1 & WEB=$!
  until_ok 20 grep -q ' port [0-9]' "$T/web.log"; WEBPORT=$(grep -o ' port [0-9]*' "$T/web.log" | tr -dc 0-9)
  timeout 20 "$BIN" "http://127.0.0.1:$WEBPORT/p.html" > /dev/null 2>&1
  check "print dialog: it is open" until_ok 60 shown '^Print'
  timeout 20 "$BIN" "http://127.0.0.1:$WEBPORT/later.html" > "$T/second.log" 2>&1
  check "print dialog: a start ends well" [ $? = 0 ]
  check "print dialog: and says nothing of an error" bash -c "! grep -q \"LiteWolf can't\" '$T/second.log'"
  check "print dialog: its address has a tab" until_ok 10 has "$P" /api/tabs later.html
  check "print dialog: it is still open" shown '^Print'
  for _ in $(seq 1 15); do
    xdotool search --onlyvisible --name '^Print' windowfocus key Escape 2>/dev/null
    sleep 1; shown '^Print' || break
  done
  check "print dialog: after it, the address is loaded" until_ok 60 grep -q 'GET /later.html' "$T/web.log"

  timeout 20 "$BIN" "https://long.invalid/$(head -c 100000 /dev/zero | tr '\0' a)z" > /dev/null 2>&1
  check "a very long address: a start ends well" [ $? = 0 ]
  check "a very long address: it is open" until_ok 10 has "$P" /api/tabs 'long.invalid/a*z'

  timeout 20 env -u XDG_RUNTIME_DIR "$BIN" "https://bare.invalid/" > /dev/null 2>&1
  check "a start that knows no XDG_RUNTIME_DIR ends well" [ $? = 0 ]
  check "and its address is open" until_ok 10 has "$P" /api/tabs bare.invalid
  check "where the socket is, only this user can read" [ "$(stat -c %a "$WOLFLITE_DATA_DIR/running.socket" 2>/dev/null)" = 600 ]

  # A private window that was there first, and knows no XDG_RUNTIME_DIR
  check "it closes" close "$P"
  local ALONE Q
  env -u XDG_RUNTIME_DIR "$BIN" --private-window > "$T/alone.log" 2>&1 & ALONE=$!; OTHER="$OTHER $ALONE"
  until_ok 80 bash -c "ss -ltnpH | grep -q 'pid=$ALONE,'"; Q=$(port_of $ALONE)
  start; until_ok 80 wolflite_on "$P" || { bad "it does not run next to a private window"; cat "$T/log"; }
  check "private window from before: a bookmark made in it" has "$Q" "/api/bookmarks/add?title=Before&url=https%3A%2F%2Fbefore.invalid%2F" '"ok":true'
  check "private window from before: is there in the LiteWolf that was started since" has "$P" "/api/bookmarks/check?url=https%3A%2F%2Fbefore.invalid%2F" '"bookmarked":true'
  kill -9 $ALONE; wait $ALONE 2>/dev/null

  # One that hangs, and ends only when the next start has waited for a while
  kill -STOP $PID
  "$BIN" "https://after.invalid/" > "$T/second.log" 2>&1 & NEXT=$!
  sleep 7; stop; PID=$NEXT
  check "one that hung has ended: the next start runs" until_ok 60 wolflite_on "$P"
  check "and its address is open" until_ok 10 has "$P" /api/tabs after.invalid
  check "it closes" close "$P"
  stop
}

# Where there can be no lock, or no socket, there still are no two on the same data
# without anybody being told. (Not on 8090: one there is also found as an older LiteWolf is, by
# its port, and that would hide what is missing.)
odd() {
  local P=$1 LOCK=$WOLFLITE_DATA_DIR/running.lock NAME D SECOND A Q
  stop; rm -rf "$SOCKETS"
  # The socket goes before the lock does: else the next LiteWolf may lose its own.
  strace -D -f -y -e trace=unlink,unlinkat,close -o "$T/trace" "$BIN" --private-window > "$T/log" 2>&1 & PID=$!
  local gone='unlink.*wolflite-[0-9a-f]*\.sock".* = 0' free='close([0-9]*<[^>]*running\.lock>'
  check "a private window with nothing else running lets go of both" until_ok 60 bash -c "grep -q '$gone' '$T/trace' && grep -q '$free' '$T/trace'"
  check "and of the socket first" [ "$(grep -o "$gone\|$free" "$T/trace" | head -1 | cut -c1-6)" = unlink ]
  NAME=$(grep -o 'wolflite-[0-9a-f]*\.sock' "$T/trace" | head -1)
  stop; rm -rf "$SOCKETS"

  # Something else is where the socket would be
  for D in "$XDG_RUNTIME_DIR" "/run/user/$(id -u)" /tmp; do
    [ -O "$D" ] || [ "$D" = /tmp ] || continue
    [ "$D" = /tmp ] && D=/tmp/wolflite-$(id -u) || D=$D/wolflite
    mkdir -m 700 "$D" 2>/dev/null; mkdir "$D/$NAME" && WAY+=("$D/$NAME")
  done
  start
  check "no socket: it runs" until_ok 80 wolflite_on "$P"
  check "no socket: and says so" grep -q "no channel for other windows" "$T/log"
  "$BIN" "https://unreachable.invalid/" > "$T/second.log" 2>&1 & SECOND=$!
  check "no socket: a second start says that it is open already" until_ok 60 shown "^LiteWolf can't start"
  check "no socket: and to close it" grep -q "Close the LiteWolf that is open" "$T/second.log"
  close_message $SECOND; kill $SECOND 2>/dev/null; wait $SECOND
  check "no socket: it ends with an error" [ $? = 1 ]
  check "no socket: the first still runs" wolflite_on "$P"
  # A private window can't ask it to keep a bookmark, and must not write the same file behind its back
  curl -s "http://127.0.0.1:$P/api/window/private?tor=0" > /dev/null; until_ok 40 one_private; A=$(privates)
  until_ok 40 bash -c "ss -ltnpH | grep -q 'pid=$A,'"; Q=$(port_of "$A")
  until_ok 40 has "$Q" /api/tabs '"id"'
  check "no socket: a private window says that a bookmark can't be kept" has "$Q" "/api/bookmarks/add?title=Lost&url=https%3A%2F%2Flost.invalid%2F" '"error":"The other LiteWolf'
  curl -s "http://127.0.0.1:$P/api/bookmarks/add?title=Mine&url=https%3A%2F%2Fmine.invalid%2F" > /dev/null
  check "no socket: and does not show it either" has "$Q" "/api/bookmarks/check?url=https%3A%2F%2Flost.invalid%2F" '"bookmarked":false'
  curl -s "http://127.0.0.1:$Q/api/window/close" > /dev/null; until_ok 20 no_private
  check "no socket: it closes" close "$P"
  # The same with a version on probation: it is open and well, so starts that can't reach it are
  # nothing to judge it by.
  printf 'starts=0\nfrom=0.0.1\nto=9.9.9\n' > "$WOLFLITE_DATA_DIR/update-pending"
  start; until_ok 80 wolflite_on "$P"
  "$BIN" "https://unreachable.invalid/" > "$T/second.log" 2>&1 & SECOND=$!
  until_ok 60 shown "^LiteWolf can't start"
  check "no socket: a start that can't reach a new version does not count against it" grep -qx starts=1 "$WOLFLITE_DATA_DIR/update-pending"
  kill -9 $SECOND; wait $SECOND 2>/dev/null
  check "no socket: the new version closes" close "$P"
  rm -f "$WOLFLITE_DATA_DIR/update-pending"

  # ... and nothing can be locked
  rm -f "$LOCK"; mkdir "$LOCK"
  start
  check "no lock and no socket: it runs" until_ok 80 wolflite_on "$P"
  check "no lock and no socket: and says so" grep -q "no lock and no channel" "$T/log"
  check "no lock and no socket: it closes" close "$P"
  rmdir "${WAY[@]}"; WAY=()

  start
  check "no lock: it runs" until_ok 80 wolflite_on "$P"
  check "no lock: and says so" grep -q "no lock, only a channel" "$T/log"
  timeout 20 "$BIN" "https://unlocked.invalid/" > /dev/null 2>&1
  check "no lock: a second start ends well" [ $? = 0 ]
  check "no lock: its address is open in the first" until_ok 10 has "$P" /api/tabs unlocked.invalid
  stop
  check "no lock: killed, its socket is still there" sockets 1
  start
  check "no lock: it starts again" until_ok 80 wolflite_on "$P"
  timeout 20 "$BIN" "https://unlocked-again.invalid/" > /dev/null 2>&1
  check "no lock: and is found again" until_ok 10 has "$P" /api/tabs unlocked-again.invalid
  check "no lock: it closes" close "$P"
  check "no lock: nothing is left of it" sockets 0
  stop; rmdir "$LOCK"
}
# After an update: is the new version judged by whether its window stays open, and the previous
# one kept until then? The previous version is a script here, which says what it was started with.
updated() {
  local P=$1 NEW=$BIN MARK=$WOLFLITE_DATA_DIR/update-pending HOLD FIRST NOW BEFORE
  local BIN=$T/app/wolf-shell
  stop; mkdir -p "$T/app" "$WOLFLITE_DATA_DIR"; cp "$NEW" "$BIN"
  install_it() { printf 'starts=0\nfrom=0.0.1\nto=9.9.9\n' > "$MARK"; printf '#!/bin/sh\necho "$@" > "%s"\n' "$T/previous" > "$BIN.old"; chmod +x "$BIN.old"; }
  kept() { cmp -s "$NEW" "$BIN" && [ -e "$BIN.old" ] && [ -e "$MARK" ]; }
  proven() { cmp -s "$NEW" "$BIN" && [ ! -e "$BIN.old" ] && [ ! -e "$MARK" ]; }
  counted() { grep -qx "starts=$1" "$MARK" 2>/dev/null; }
  # As a LiteWolf that has the lock, and does not answer
  hold() {
    python3 -c 'import fcntl,sys,time; f=open(sys.argv[1],"w"); fcntl.flock(f,fcntl.LOCK_EX); print("held",flush=True); time.sleep(600)' "$WOLFLITE_DATA_DIR/running.lock" > "$T/hold" & HOLD=$!
    OTHER="$OTHER $HOLD"; until_ok 20 grep -q held "$T/hold"
  }
  let_go() { kill $HOLD; wait $HOLD 2>/dev/null; }

  # Closed at once, again and again: it did not fail
  install_it
  for i in 1 2 3 4; do
    start; until_ok 80 wolflite_on "$P" || { bad "updated, start $i: does not run"; cat "$T/log"; break; }
    close "$P"
  done
  check "updated: closing it early four times does not bring back the previous version" kept
  check "updated: and none of them counts" counted 0
  # It crashes
  start; until_ok 80 wolflite_on "$P"; check "updated: a start counts while it runs" counted 1
  stop; start; until_ok 80 wolflite_on "$P"; stop
  check "updated: two crashes, and the previous version is still there" kept
  timeout 30 "$BIN" https://third.invalid/ > "$T/log" 2>&1
  check "updated: the third start brings back the previous version" until_ok 20 test -s "$T/previous"
  check "updated: and gives it the address" grep -qx -- '--after-update https://third.invalid/' "$T/previous"

  # It crashes before it is known whether another one runs (where it locks, or makes its socket)
  crash() { timeout 30 strace -f -qq -o /dev/null -e trace="$1" -e inject="$1:signal=KILL" "$BIN" https://crashed.invalid/ > "$T/log" 2>&1; }
  for at in flock bind; do
    rm -f "$T/previous"; cp -f "$NEW" "$BIN"; install_it
    crash $at; crash $at
    check "crash at the start ($at): twice, and the previous version is still there" kept
    crash $at
    check "crash at the start ($at): the third start brings back the previous version" until_ok 20 test -s "$T/previous"
    check "crash at the start ($at): and gives it the address" grep -qx -- '--after-update https://crashed.invalid/' "$T/previous"
    check "crash at the start ($at): no note is left" bash -c "! ls '$WOLFLITE_DATA_DIR' | grep -q update-"
  done
  # ... but not while it runs
  rm -f "$T/previous"; cp -f "$NEW" "$BIN"; install_it
  start; until_ok 80 wolflite_on "$P"
  for i in 1 2 3 4; do timeout 20 "$BIN" "https://beside.invalid/$i" > /dev/null 2>&1; done
  check "updated: starts that the new one takes over don't count" counted 1
  for i in 1 2 3; do crash flock; done
  check "updated: crashes next to the new one don't replace it while it runs" kept
  check "updated: and it is proven after a while" until_ok 80 proven
  check "updated: it closes" close "$P"

  # It can't start
  rm -f "$T/previous"; cp -f "$NEW" "$BIN"; install_it; hold
  for i in 1 2; do
    start
    check "can't start, $i: it says so" until_ok 60 shown "^LiteWolf can't start"
    check "can't start, $i: that counts" counted $i
    stop
  done
  check "can't start: the previous version is still there" kept
  start
  check "can't start: the third time brings back the previous version" until_ok 60 test -s "$T/previous"
  stop
  # ... because the version before the update does not end
  rm -f "$T/previous"; cp -f "$NEW" "$BIN"; install_it
  start --after-update
  check "the old one never ends: a message says so" until_ok 160 shown "^LiteWolf can't start"
  check "the old one never ends: the previous version is still there" kept
  check "the old one never ends: the message is about that" grep -q "from before the update is still open" "$T/log"
  stop; let_go

  # The version before the update still answers for longer than usual, and then ends
  # (this very program, with another version written into it)
  start; until_ok 80 wolflite_on "$P"
  NOW=$(curl -s "http://127.0.0.1:$P/api/update" | grep -o '"current":"[^"]*"' | cut -d'"' -f4); close "$P"
  BEFORE=$(echo "$NOW" | tr 0-9 0)
  LC_ALL=C sed "s/$(echo "$NOW" | sed 's/\./\\./g')/$BEFORE/g" "$NEW" > "$T/app/before"; chmod +x "$T/app/before"
  rm -f "$MARK"
  "$T/app/before" > "$T/log" 2>&1 & FIRST=$!; OTHER="$OTHER $FIRST"
  until_ok 80 has "$P" /api/update "\"current\":\"$BEFORE\"" || { bad "the version before does not run as $BEFORE"; cat "$T/log"; }
  install_it
  WOLFLITE_TEST_HTTP=$((P+1)) "$BIN" --after-update > "$T/log" 2>&1 & PID=$!
  sleep 20
  check "the old one is slow to end: the new one waits" bash -c "kill -0 $PID && ! curl -s -o /dev/null http://127.0.0.1:$((P+1))/"
  check "the old one is slow to end: nothing was handed over to it" bash -c "[ \$(curl -s http://127.0.0.1:$P/api/tabs | grep -o '\"id\":' | wc -l) = 1 ]"
  curl -s "http://127.0.0.1:$P/api/window/close" > /dev/null
  check "the old one is slow to end: then the new one runs" until_ok 60 wolflite_on $((P+1))
  check "the new one runs: the previous version is still there" kept
  # Started by hand before the update got to it: the same version, so there is nothing to wait for
  timeout 12 env WOLFLITE_TEST_HTTP=$((P+2)) "$BIN" --after-update > "$T/second.log" 2>&1
  check "the new one runs already: it is not waited for" [ $? = 0 ]
  check "the new one stays open: it is proven, and the previous version is gone" until_ok 80 proven
  curl -s "http://127.0.0.1:$((P+1))/api/window/close" > /dev/null # (the start by hand opened one more window)
  check "it closes" close $((P+1))
  stop; kill -9 $FIRST 2>/dev/null; wait $FIRST 2>/dev/null
}

# Other programs have the ports of an older LiteWolf, and never say a word: no start may even ask.
neighbours() {
  local P=$1 SILENT
  # (with another LiteWolf about, it is right to ask)
  pgrep -u "$(id -u)" '^wolf-shell' > /dev/null && { echo "SKIPPED: silent neighbours: this user runs another LiteWolf"; return; }
  python3 -u -c '
import socket, threading
def one(s, port):
    all = []
    while True: all.append(s.accept()); print("asked on", port, flush=True)
both = [(socket.create_server(("127.0.0.1", port)), port) for port in (8090, 18090)]
print("listens", flush=True)
for b in both: threading.Thread(target=one, args=b).start()' > "$T/silent.log" 2>&1 & SILENT=$!; OTHER="$OTHER $SILENT"
  until_ok 20 grep -q listens "$T/silent.log" || bad "the silent neighbours did not start"
  for how in "" --after-update; do
    start $how
    check "silent neighbours: it runs ($how)" until_ok 100 wolflite_on "$P"
    # (or has one been started since?)
    if grep -q asked "$T/silent.log" && pgrep -u "$(id -u)" '^wolf-shell' | grep -qvx $PID; then
      echo "SKIPPED: silent neighbours ($how): this user runs another LiteWolf now"; close "$P"; stop; break
    fi
    check "silent neighbours: and did not ask them ($how)" bash -c "! grep -q asked '$T/silent.log'"
    check "silent neighbours: it closes ($how)" close "$P"
    stop
  done
  kill -9 $SILENT; wait $SILENT 2>/dev/null
}
start; all_on 8090 "alone"
hard 8090
WOLFLITE_TEST_HTTP=8391; odd 8391
updated 8391
neighbours 8391
WOLFLITE_TEST_HTTP=8090

if [ -n "$OLD" ]; then
  # An older LiteWolf, which has a port and no channel, runs when this one is started. (The other
  # way the older one finds nothing, and runs next to it: see docs/HANDOFF.md.)
  WOLFLITE_TEST_HTTP=8391
  "$OLD" > "$T/log" 2>&1 & PID=$!; OLDER=$PID
  until_ok 80 wolflite_on 8090 || bad "the older one does not start"
  timeout 30 "$BIN" https://new-to-old.invalid/ > "$T/second.log" 2>&1
  check "older one runs: a start of this one ends well" [ $? = 0 ]
  check "older one runs: it opens the address" until_ok 10 has 8090 /api/tabs new-to-old.invalid
  # ... also if its program has been given another name
  kill -9 $OLDER; wait $OLDER 2>/dev/null; mkdir -p "$T/app"; cp "$OLD" "$T/app/browser"
  "$T/app/browser" > "$T/log" 2>&1 & PID=$!; OLDER=$PID
  until_ok 80 wolflite_on 8090 || bad "the older one does not start under another name"
  timeout 30 "$BIN" https://other-name.invalid/ > "$T/second.log" 2>&1
  check "older one runs, called something else: it opens the address" until_ok 10 has 8090 /api/tabs other-name.invalid
  # Updating from it: it is closing when this one starts
  start --after-update
  sleep 3; check "after an update: it waits for the older one to end" bash -c "! curl -s -o /dev/null http://127.0.0.1:8391/"
  kill -9 $OLDER; wait $OLDER 2>/dev/null
  check "after an update: and then runs" until_ok 40 wolflite_on 8391
  check "it closes" close 8391
else
  echo "SKIPPED: everything with an older LiteWolf (none was given as the second argument)"
fi

# It is started once more while the first is still on its way to its first window, which takes
# longer than anybody waits for an answer. That is not one that hangs.
mkdir "$T/site"; echo '<title>Slow start page</title>' > "$T/site/page"
(cd "$T/site" && exec python3 -c 'import http.server as h; H = h.SimpleHTTPRequestHandler; H.extensions_map[""] = "text/html"; h.ThreadingHTTPServer(("127.0.0.1", 8393), H).serve_forever()') > /dev/null 2>&1 & OTHER=$!
export WOLFLITE_TEST_HTTP=8392 WOLFLITE_PORT=8190
WOLFLITE_SLOW_START=20 start
until_ok 30 wolflite_on 8392 || { bad "slow start: it does not run"; cat "$T/log"; }
timeout 15 "$BIN" http://127.0.0.1:8393/page > "$T/second.log" 2>&1
check "slow start: a second start ends well" [ $? = 0 ]
check "slow start: the first had no window yet" bash -c "! curl -s http://127.0.0.1:8392/api/tabs | grep -q 'Slow start page'"
check "slow start: the page is open once it has one" until_ok 80 has 8392 /api/tabs 'Slow start page'
check "slow start: it closes" close 8392
# Closed before it has a window, and started again: the address must not go down with it
WOLFLITE_SLOW_START=8 start
until_ok 30 wolflite_on 8392 || { bad "closed early: it does not run"; cat "$T/log"; }
curl -s http://127.0.0.1:8392/api/window/close > /dev/null
timeout 15 "$BIN" http://127.0.0.1:8393/page > "$T/second.log" 2>&1
check "closed early: a second start ends well" [ $? = 0 ]
check "closed early: its page is open" until_ok 80 has 8392 /api/tabs 'Slow start page'
check "closed early: closed once more, it ends" close 8392
kill $OTHER; wait $OTHER 2>/dev/null
unset WOLFLITE_PORT

# Another program on all addresses, as llama-swap does it.
python3 -u -m http.server 8090 --bind 0.0.0.0 --directory "$T/run" > "$T/other.log" 2>&1 & OTHER=$!
until_ok 20 curl -s -o /dev/null http://127.0.0.1:8090/ || bad "the other program did not start"
WOLFLITE_TEST_HTTP=18090
start; all_on 18090 "8090 taken"
check "the other program was told nothing" bash -c "! grep -q 'invalid\|/api/' '$T/other.log'"

[ "$FAILS" -eq 0 ] && echo "CHANNEL TEST OK" || { echo "CHANNEL TEST FAILED ($FAILS)"; exit 1; }
