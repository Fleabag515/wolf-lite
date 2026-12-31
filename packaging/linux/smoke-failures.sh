#!/usr/bin/env bash
# Runs all smoke-fail-*.py (what WolfLite does when something goes wrong) and sums up.
#   smoke-failures.sh <path-to-wolf-shell> [folder for the logs]
# AS_ROOT="update-packaging" runs those by sudo: without root it skips what needs a full disk or a .deb.
# JOBS=N runs that many at a time (2). ONLY="network startup" runs some of them.
# Each brings its own screen, session bus, ports and data folders. What is known to go wrong
# today is in KNOWN_FAILING at the top of each script: it is reported, and doesn't fail this.
set -u
BIN=$(realpath "${1:?usage: smoke-failures.sh <path-to-wolf-shell> [folder for the logs]}")
HERE=$(cd "$(dirname "$0")" && pwd)
if [ -n "${2:-}" ]; then LOGS=$2; mkdir -p "$LOGS"; else LOGS=$(mktemp -d); trap 'rm -rf "$LOGS"' EXIT; fi
trap 'kill $(jobs -p) 2>/dev/null; wait; exit 1' INT TERM

# (the ones that take longest first)
ORDER="processes network api-robustness update-packaging startup datafiles"
for f in "$HERE"/smoke-fail-*.py; do
  n=$(basename "$f" .py); n=${n#smoke-fail-}
  case " $ORDER " in *" $n "*) ;; *) ORDER="$ORDER $n" ;; esac
done

run() {
  local began=$SECONDS by=()
  case " ${AS_ROOT:-} " in *" $1 "*) by=(sudo -E) ;; esac
  # (told to end, `timeout` tells the test, which then ends what it started)
  "${by[@]}" timeout -k 30 600 python3 "$HERE/smoke-fail-$1.py" "$BIN" > "$LOGS/fail-$1.log" 2>&1 &
  trap "kill $!; wait $!; exit 1" TERM
  wait $!
  echo "$? $((SECONDS - began))" > "$LOGS/fail-$1.code"
}
for n in ${ONLY:-$ORDER}; do
  while [ "$(jobs -rp | wc -l)" -ge "${JOBS:-2}" ]; do wait -n; done
  run "$n" &
done
wait

bad=0 sum_ok=0 sum_known=0 sum_fail=0 sum_skipped=0
for n in ${ONLY:-$ORDER}; do
  log=$LOGS/fail-$n.log
  read -r code took < "$LOGS/fail-$n.code"; rm -f "$LOGS/fail-$n.code"
  count() { grep -cE "^$1(:| )" "$log"; }
  ok=$(count ok) known=$(count "known failing") fail=$(count FAIL) skipped=$(count skipped)
  sum_ok=$((sum_ok + ok)) sum_known=$((sum_known + known)) sum_fail=$((sum_fail + fail)) sum_skipped=$((sum_skipped + skipped))
  echo "== $n: $ok ok, $known known failing, $fail FAIL, $skipped skipped, exit code $code, $took s"
  if [ "$code" != 0 ] || [ "$ok" = 0 ]; then
    bad=$((bad + 1))
    grep -vE "^(ok|known failing)(:| )" "$log" | cut -c1-1500
  else
    grep -E "KNOWN_FAILING" "$log" | cut -c1-300 # (what is mended by now)
  fi
done
echo "All together: $sum_ok ok, $sum_known known failing, $sum_fail FAIL, $sum_skipped skipped, in $SECONDS s"
if [ "$bad" = 0 ]; then echo "FAILURES TEST OK"; else echo "FAILURES TEST FAILED ($bad)"; exit 1; fi
