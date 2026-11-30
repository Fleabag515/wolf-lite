#!/bin/bash
# Headless smoke test for CI: run under `xvfb-run` (and a session bus).
#   smoke.sh <path-to-wolf-shell> <screenshot.png>
# Starts the shell, drives it through its local API, checks it renders a page and
# stays alive, and saves a screenshot. CI-only env tweaks are set here, not shipped.
set -u
BIN=$1; SHOT=$2; API=http://127.0.0.1:8090
export WEBKIT_DISABLE_SANDBOX_THISISSAFE=1 WEBKIT_DISABLE_DMABUF_RENDERER=1 LIBGL_ALWAYS_SOFTWARE=1 GDK_BACKEND=x11
fail() { echo "SMOKE FAIL: $*"; kill $PID 2>/dev/null; exit 1; }

"$BIN" > shell.log 2>&1 &
PID=$!
for i in $(seq 1 40); do curl -sf $API/api/tabs >/dev/null && break; sleep 0.5; done
curl -sf $API/api/tabs >/dev/null || { cat shell.log; fail "component server never came up"; }
echo "server up"

curl -sf "$API/api/tabs/new?url=https://example.com" >/dev/null || fail "new tab"
for i in $(seq 1 30); do
  curl -s $API/api/tabs | grep -q "Example Domain" && break; sleep 1
done
curl -s $API/api/tabs | grep -q "Example Domain" || { cat shell.log; fail "second tab never loaded example.com"; }
echo "page loaded in a second tab"

curl -sf "$API/api/tabs/split?id=1" | grep -q '"ok":true' || fail "split view"
curl -sf "$API/api/dim/set?on=1&strength=20" | grep -q '"level":20' || fail "dim api"
curl -sf $API/api/import/scan >/dev/null || fail "import scan"
curl -sf $API/api/update | grep -q '"current"' || fail "update api"
sleep 2
kill -0 $PID 2>/dev/null || { cat shell.log; fail "shell exited early"; }
import -window root "$SHOT" || fail "screenshot"
kill $PID 2>/dev/null
echo "SMOKE OK"
