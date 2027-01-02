#!/bin/bash
# How fast are pages drawn on this PC, and with which of the engine's settings? One run, nobody has to touch anything:
#   bash onpc.sh PROGRAM [ROUNDS]        (PROGRAM: a built LiteWolf, for instance ~/Downloads/wolf-shell. 3 rounds take about 25 minutes:
# more than many screensavers wait, so touch the mouse now and then, between two windows.)
# In each round, in turns: Firefox, LiteWolf with each setting, and the bare engine. Windows open and close by themselves,
# all with throwaway profiles, signed out. The screen has to be on and unlocked: it stops when the screensaver starts, and
# shows what it has until then. Nothing is installed or changed; the working folder is deleted at the end. What stays is RESULT.
# HOVER=6 also tries that many of YouTube's hover previews in each. That moves the mouse, so leave it alone then.
# MENUS=1 also takes pictures of the toolbar's menus (menus-*.png beside RESULT).
# RESULT=FILE, ONLY="lw lw-soft" (just these).
here=$(cd "$(dirname "$0")" && pwd)
[ -x "${1:-}" ] || { echo "Which program? bash onpc.sh PROGRAM [ROUNDS]"; exit 2; }
program=$(realpath "$1"); rounds=${2:-3}
RESULT=${RESULT:-${TMPDIR:-/tmp}/litewolf-look/onpc.txt}
screen_on() {
  if command -v cinnamon-screensaver-command >/dev/null && ! cinnamon-screensaver-command --query 2>/dev/null | grep -q "is inactive"; then return 1; fi
  ! xset q 2>/dev/null | grep -q "Monitor is \(Off\|in \)"
}
screen_on || { echo "The screen is off or locked: nothing can be measured now."; exit 3; }
for c in python3 gcc xdotool dbus-daemon; do command -v $c >/dev/null || { echo "$c is missing."; exit 2; }; done
RESULT=$(realpath -m "$RESULT"); mkdir -p "$(dirname "$RESULT")" && WORK=$(mktemp -d "$(dirname "$RESULT")/onpc-XXXXXX") || exit 2
child=
trap '[ -n "$child" ] && kill $child 2>/dev/null && wait $child; cd /; rm -rf "${WORK:?}"' EXIT
trap 'exit 130' INT TERM HUP
cp "$here"/*.py "$here"/*.js "$here"/*.c "$WORK" && cd "$WORK" || exit 2
gcc -shared -fPIC -o shim.so shim.c -ldl $(pkg-config --cflags --libs webkit2gtk-4.1) && gcc -O1 -o bare bare.c $(pkg-config --cflags --libs webkit2gtk-4.1) || { echo "The bare window can't be built (libwebkit2gtk-4.1-dev?)"; exit 2; }
export GDK_BACKEND=x11 NO_AT_BRIDGE=1
unset ${!WEBKIT_@}
run() { timeout -k 15 150 "$@" 2>/dev/null & child=$!; wait $child; child=; }
# No card at all. Only to see what the card's way costs: not for use, WebKitGTK 2.52.6 crashes with it when YouTube plays a
# video. (And with HardwareAccelerationPolicy NEVER, such a page stays blank.)
SOFT=WEBKIT_DISABLE_DMABUF_RENDERER=1
CPUPAINT=WEBKIT_SKIA_ENABLE_CPU_RENDERING=1    # painted by the processor, put together by the card
NOTHREADS=WEBKIT_SKIA_GPU_PAINTING_THREADS=0   # painted by the card, without threads of its own for that
# The card named to the engine, which may not find it by itself: pages are then handed over in its own memory (GBM).
GBM=
for d in /sys/class/drm/renderD*; do [ "$(cat "$d/device/vendor" 2>/dev/null)" = 0x10de ] && GBM=WEBKIT_WEB_RENDER_DEVICE_FILE=/dev/dri/${d##*/} && break; done
VIDEO=VIDEO=aqz-KE-bpKQ
youtube=https://www.youtube.com/
one() { # NAME NUMBER
  [ -n "${ONLY:-}" ] && [[ " $ONLY " != *" $1 "* ]] && return
  screen_on || { echo "STOPPED: the screen went off or was locked."; return 1; }
  local lw="python3 litewolf.py $program" n=$1-$2
  echo "# $n  load $(cut -d' ' -f1 /proc/loadavg)  card $(nvidia-smi --query-gpu=utilization.gpu,pstate --format=csv,noheader 2>/dev/null)"
  case $1 in
    firefox) if command -v firefox >/dev/null && command -v node >/dev/null; then run node firefox.js 1 > firefox.txt; sed "s/^firefox /$n /" firefox.txt; else echo "(no Firefox or no node)"; fi;;
    lw) run $lw $n;;
    lw-soft) run $lw $n,$SOFT;;
    lw-cpupaint) run $lw $n,$CPUPAINT;;
    lw-nothreads) run $lw $n,$NOTHREADS;;
    lw-gbm) [ -n "$GBM" ] && run $lw $n,$GBM || echo "(no NVIDIA card found)";;
    lw-noscripts) run $lw $n,SHIM_OFF=all;;
    bare) run env SHIM_NAME=$n LD_PRELOAD="$WORK/shim.so" ./bare $n $youtube js=measure.js;;
    video) run $lw $n,$VIDEO;;
    video-cpupaint) run $lw $n,$VIDEO,$CPUPAINT;;
    video-gbm) [ -n "$GBM" ] && run $lw $n,$VIDEO,$GBM;;
  esac
  screen_on || { echo "# (the screen went off during this one: it doesn't count)"; sed -i "/^$n {/d; /^SHOWN $n /d" "$log"; return 1; }
}
log=$WORK/log.txt
export SHIM_SHOWN=$log
all() {
  echo "## what the engine says it does, as it is and with the card named to it"
  run ./bare gpu webkit://gpu text=1 | grep -A1 -i "^policy\|^renderer\|^platform$\|^vblank\|^gl_renderer\|^webgl" | grep -v "^--"
  [ -n "$GBM" ] && run env "$GBM" ./bare gpu webkit://gpu text=1 | grep -A1 -i "^renderer\|^platform$" | grep -v "^--"
  run python3 litewolf.py "$program" warm
  # (Without a history the home page is empty, and now and then YouTube doesn't keep one at the first try.)
  run python3 litewolf.py "$program" first > first.txt; sed 's/^first {/# first try: {/' first.txt
  grep -q '"items":0' first.txt && run python3 litewolf.py "$program" warm
  run ./bare warm x warm=1; run ./bare warm x warm=1
  for r in $(seq "$rounds"); do
    for c in firefox lw lw-cpupaint bare lw-gbm lw-soft lw-nothreads lw-noscripts; do one $c "$r" || return; done
  done
  for c in video video-cpupaint video-gbm; do one $c 1 || return; done
  [ -n "${HOVER:-}" ] && screen_on && run python3 litewolf.py "$program" lw,HOVER="$HOVER" lw-cpupaint,HOVER="$HOVER",$CPUPAINT && run python3 hover.py bare "$HOVER"
}
all >> "$log" 2>&1
if [ -n "${MENUS:-}" ] && command -v import montage >/dev/null && screen_on; then
  run python3 menus.py "$program" now "$(dirname "$RESULT")" >> "$log"
  run python3 menus.py "$program" cpupaint "$(dirname "$RESULT")" $CPUPAINT >> "$log"
  [ -n "$GBM" ] && run python3 menus.py "$program" gbm "$(dirname "$RESULT")" "$GBM" >> "$log"
fi
{ date; echo; python3 table.py "$log"; echo; grep "previews:\|\"video\":" "$log"; grep "^STOPPED\|^# (" "$log"; echo; echo "---- everything"; cat "$log"; } > "$RESULT"
sed '/^---- everything/,$d' "$RESULT"
echo "All of it: $RESULT"
