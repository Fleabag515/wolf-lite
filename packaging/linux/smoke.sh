#!/bin/bash
# Headless smoke test for CI: run under `xvfb-run` (and a session bus).
#   smoke.sh <path-to-wolf-shell> <screenshot.png>
# Starts the shell, drives it through its local API and reports every check
# (it does not stop at the first failure, so one run shows the whole picture).
# CI-only env tweaks are set here, not in the shipped binary.
set -u
BIN=$1; SHOT=$2; API=http://127.0.0.1:8090
export WEBKIT_DISABLE_SANDBOX_THISISSAFE=1 WEBKIT_DISABLE_DMABUF_RENDERER=1 LIBGL_ALWAYS_SOFTWARE=1 GDK_BACKEND=x11
FAILS=0
ok()   { echo "PASS: $*"; }
bad()  { echo "FAIL: $*"; FAILS=$((FAILS+1)); }
tabs() { curl -s $API/api/tabs; }
wait_for() { # wait_for <seconds> <grep-pattern>: poll /api/tabs
  for i in $(seq 1 "$1"); do tabs | grep -q "$2" && return 0; sleep 1; done; return 1; }

"$BIN" > shell.log 2>&1 &
PID=$!
for i in $(seq 1 40); do curl -sf $API/api/tabs >/dev/null && break; sleep 0.5; done
curl -sf $API/api/tabs >/dev/null && ok "component server up" || { bad "component server never came up"; cat shell.log; exit 1; }

# 1. A WolfLite page (script in page -> local server, same origin as the server)
curl -sf "$API/api/tabs/new?url=http://127.0.0.1:8090/about" >/dev/null
wait_for 20 "WolfLite — about" && ok "local page title reported (page script -> server)" || bad "local page title not reported"

# 2. An external https page: did it load at all (native load handler reports the URL)?
curl -sf "$API/api/tabs/new?url=https://example.com" >/dev/null
wait_for 25 '"url":"https://example.com' && ok "external page URL reported by the native load handler" || bad "external page never reported as loaded"
# 3. ...and does the in-page script reach the local server from an https page?
wait_for 10 "Example Domain" && ok "external page title reported (https page -> local server)" || bad "external page title missing: https page cannot reach http://127.0.0.1 (mixed content?)"

# 4. Web-page protections (wave 1): a "web page" (cross-site headers) must be refused
X='-H Origin:https://evil.example -H Sec-Fetch-Site:cross-site'
[ "$(curl -s -o /dev/null -w '%{http_code}' $X $API/api/history)" = 403 ] && ok "cross-site page cannot read history" || bad "cross-site history readable"
[ "$(curl -s -o /dev/null -w '%{http_code}' $X $API/api/next-nav)" = 403 ] && ok "navigation queue closed to pages" || bad "next-nav open"
[ "$(curl -s -o /dev/null -w '%{http_code}' $X "$API/api/report-title?tab_id=1&title=X")" = 403 ] && ok "a page cannot rename a tab without its secret" || bad "tab rename allowed"
curl -sI $API/settings | tr -d '' | grep -qi '^x-frame-options: DENY' && ok "pages cannot be framed" || bad "framing allowed"
curl -sf "$API/api/tabs/split?id=1" | grep -q '"ok":true' && ok "split view" || bad "split view"
curl -sf "$API/api/dim/set?on=1&strength=20" | grep -q '"level":20' && ok "dim api" || bad "dim api"
curl -sf $API/api/import/scan >/dev/null && ok "import scan" || bad "import scan"
curl -sf $API/api/update | grep -q '"current"' && ok "update api" || bad "update api"
sleep 2
kill -0 $PID 2>/dev/null && ok "shell still running" || bad "shell exited early"

echo "--- tabs:"; tabs; echo
import -window root "$SHOT" && ok "screenshot saved" || bad "screenshot"
kill $PID 2>/dev/null
[ "$FAILS" -eq 0 ] && echo "SMOKE OK" || { echo "SMOKE FAILED ($FAILS)"; exit 1; }
