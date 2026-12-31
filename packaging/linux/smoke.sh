#!/bin/bash
# Headless smoke test for CI: run under `xvfb-run` (and a session bus).
#   smoke.sh <path-to-wolf-shell> <screenshot.png>
# Starts the shell, drives it through its API (which only answers over HTTP because of
# WOLFLITE_TEST_HTTP) and reports every check
# (it does not stop at the first failure, so one run shows the whole picture).
# Needs xdotool, ImageMagick and python3.
# CI-only env tweaks are set here, not in the shipped binary.
set -u
BIN=$1; SHOT=$2; API=http://127.0.0.1:8090
export WEBKIT_DISABLE_SANDBOX_THISISSAFE=1 WEBKIT_DISABLE_DMABUF_RENDERER=1 LIBGL_ALWAYS_SOFTWARE=1 GDK_BACKEND=x11
unset WOLFLITE_PORT WOLFLITE_HIDDEN
T=$(mktemp -d); export WOLFLITE_DATA_DIR=$T/data WOLFLITE_TEST_HTTP=8090
trap 'rm -rf "$T"' EXIT
FAILS=0
ok()   { echo "PASS: $*"; }
bad()  { echo "FAIL: $*"; FAILS=$((FAILS+1)); }
tabs() { curl -s $API/api/tabs; }
wait_for() { # wait_for <seconds> <grep-pattern>: poll /api/tabs
  for i in $(seq 1 "$1"); do tabs | grep -q "$2" && return 0; sleep 1; done; return 1; }
front() { tabs | python3 -c 'import json,sys; print(next((t["url"]+" "+t["title"] for t in json.load(sys.stdin)["tabs"] if t["active"]),""))'; }
front_at() { # front_at <what> <address>: the tab in front gets there
  for i in $(seq 1 50); do [[ "$(front)" == "$2 "* ]] && { ok "$1"; return; }; sleep 0.5; done; bad "$1 (at $(front))"; }

"$BIN" > shell.log 2>&1 &
PID=$!
for i in $(seq 1 40); do curl -sf $API/api/tabs >/dev/null && break; sleep 0.5; done
curl -sf $API/api/tabs >/dev/null && ok "answers" || { bad "never answers"; cat shell.log; exit 1; }

# 1. A WolfLite page
curl -sf "$API/api/tabs/new?url=wolf://localhost/about" >/dev/null
wait_for 20 "WolfLite — about" && ok "own page there" || bad "own page not there"

# 2. An external https page: did it load at all (native load handler reports the URL)?
curl -sf "$API/api/tabs/new?url=https://example.com" >/dev/null
wait_for 25 '"url":"https://example.com' && ok "external page URL reported by the native load handler" || bad "external page never reported as loaded"
# 3. ...and its title?
wait_for 10 "Example Domain" && ok "external page title reported" || bad "external page title missing"

# 3b. A search goes to the search engine you chose, with exactly what you typed.
curl -s "$API/api/search/setting/set?engine=custom&custom=https%3A%2F%2Fexample.com%2F%3Fq%3D%25s" | grep -q '"error":null' && ok "a search engine of your own" || bad "a search engine of your own"
ID=$(curl -s "$API/api/tabs/new?url=https://example.com/?before" | grep -o '"tab_id":[0-9]*' | cut -d: -f2)
front_at "a site before the start page" "https://example.com/?before"
sleep 2  # (until its title is there, and its place in the tab's history)
curl -s "$API/api/tabs/navigate?id=$ID&url=wolf://localhost/start" >/dev/null
for i in $(seq 1 50); do [ "$(front)" = "wolf://localhost/start WolfLite start" ] && break; sleep 0.5; done; sleep 1
xdotool mousemove 800 346 click 1; sleep 0.5
xdotool type --delay 60 "wolf lite"; sleep 0.5; xdotool key Return
front_at "a search from the start page" "https://example.com/?q=wolf%20lite"
sleep 1; curl -s "$API/api/tabs/action?action=back" >/dev/null
front_at "back is the start page again" "wolf://localhost/start"
sleep 1; xdotool key ctrl+l; sleep 0.7
xdotool type --delay 60 "a&b #1 100% c++"; sleep 0.5; xdotool key Return
front_at "a search from the address bar" "https://example.com/?q=a%26b%20%231%20100%25%20c%2B%2B"
curl -s "$API/api/search/setting/set?engine=duckduckgo" >/dev/null

# 4. Web-page protections (wave 1): a "web page" (cross-site headers) must be refused here too.
#    (What a real website can do is in smoke-scheme.py.)
X='-H Origin:https://evil.example -H Sec-Fetch-Site:cross-site'
[ "$(curl -s -o /dev/null -w '%{http_code}' $X $API/api/history)" = 403 ] && ok "cross-site page cannot read history" || bad "cross-site history readable"
[ "$(curl -s -o /dev/null -w '%{http_code}' $X $API/api/next-nav)" = 403 ] && ok "navigation queue closed to pages" || bad "next-nav open"
[ "$(curl -s -o /dev/null -w '%{http_code}' $X "$API/api/report-title?tab_id=1&title=X")" = 403 ] && ok "a page cannot rename a tab without its secret" || bad "tab rename allowed"
curl -sI $API/settings | tr -d '\r' | grep -qi '^x-frame-options: DENY' && ok "pages cannot be framed" || bad "framing allowed"
curl -sf "$API/api/tabs/split?id=1" | grep -q '"ok":true' && ok "split view" || bad "split view"
curl -sf "$API/api/dim/set?on=1&strength=20" | grep -q '"level":20' && ok "dim api" || bad "dim api"
curl -sf $API/api/import/scan >/dev/null && ok "import scan" || bad "import scan"
curl -sf $API/api/update | grep -q '"current"' && ok "update api" || bad "update api"
curl -sf $API/api/smartscreen | grep -q '"running":false.*"supported":false' && ok "no SmartScreen on Linux" || bad "SmartScreen on Linux"
curl -sf "$API/api/smartscreen/set?on=1" | grep -q '"error":"only' && ! grep -qs '"smartscreen": true' "$WOLFLITE_DATA_DIR/settings.json" && ok "and it can't be switched on" || bad "SmartScreen switched on"
for p in "smartscreen/set?on=1" restart; do
  [ "$(curl -s -o /dev/null -w '%{http_code}' $X "$API/api/$p")" = 403 ] && ok "$p closed to pages" || bad "$p open to pages"; done
sleep 2
kill -0 $PID 2>/dev/null && ok "shell still running" || bad "shell exited early"

echo "--- tabs:"; tabs; echo
import -window root "$SHOT" && ok "screenshot saved" || bad "screenshot"

# 5. "Restart now" (offered on Windows only): this one ends, and a new one has the tabs.
curl -s $API/api/restart | grep -q '"restarting":true' && ok "restart accepted" || bad "restart refused"
for i in $(seq 1 40); do kill -0 $PID 2>/dev/null || break; sleep 0.5; done
kill -0 $PID 2>/dev/null && { bad "still there after a restart"; kill $PID; } || ok "it ended"
wait $PID 2>/dev/null
for i in $(seq 1 80); do curl -sf $API/api/tabs >/dev/null && break; sleep 0.5; done
wait_for 25 '"url":"https://example.com' && ok "a new one has the tabs" || bad "no tabs after a restart"
curl -s $API/api/update | grep -q '"updated":false' && ok "and doesn't speak of an update" || bad "speaks of an update"
NEW=$(pgrep -f -- "^$BIN --after-update")
curl -s $API/api/window/close >/dev/null
for i in $(seq 1 20); do [ -n "$NEW" ] && kill -0 $NEW 2>/dev/null || break; sleep 0.5; done
[ -n "$NEW" ] && kill $NEW 2>/dev/null
[ "$FAILS" -eq 0 ] && echo "SMOKE OK" || { echo "SMOKE FAILED ($FAILS)"; exit 1; }
