"""Do YouTube's hover previews start? Moves this screen's own mouse over the cards of the home page and counts.
In LiteWolf: litewolf.py PROGRAM NAME,HOVER=8 (that many cards). In the bare window: hover.py NAME CARDS.
For each card: how many ms after the mouse came the preview played ("-": not within 5 s).
"refused": YouTube answered that it wants a sign-in (it does that to data centres); the number is when the page asked."""
import json, os, re, signal, subprocess, sys, time
H = os.path.dirname(os.path.abspath(__file__))
def x(*a): return subprocess.run(["xdotool", *map(str, a)], capture_output=True, text=True).stdout
def run(name, title, window, top, count):
    """title() gives the page's title, where hover.js puts what it sees."""
    left, above = (int(re.search(k + r"=(-?\d+)", x("getwindowgeometry", "--shell", window))[1]) for k in "XY")
    def look():
        for _ in range(60):
            m = re.match(r"HV(.*)~$", title() or "", re.S)
            if m: return json.loads(m[1])
            time.sleep(0.1)
        return {}
    def until(f, s):
        end = time.time() + s
        while time.time() < end:
            s = look()
            if s and f(s): return s
            time.sleep(0.05)
    def go(p, q):  # as a hand does it: in steps
        for i in range(1, 13): x("mousemove", left + p[0] + (q[0] - p[0]) * i // 12, above + top + p[1] + (q[1] - p[1]) * i // 12); time.sleep(0.012)
    s = until(lambda s: len(s["cards"]) >= 2, 45)
    if not s: return print(name, "no cards", flush=True)
    time.sleep(4)
    tally = {"played": 0, "refused": 0}
    aside, res, at = (700, 20), [], (700, 20)
    x("mousemove", left + aside[0], above + top + aside[1])
    for i in range(count):
        cards = look().get("cards") or []
        if not cards: res.append("?"); continue
        c = cards[i % len(cards)]
        now = look()["now"]; go(at, c); at = c; t = look()["now"]
        after = lambda s, what: next((int(e.split(":")[1]) - now for e in s.get("ev", []) if e.startswith(what) and int(e.split(":")[1]) >= now), None)
        until(lambda s: after(s, "playing:") or after(s, "answer-LOGIN"), 5)
        for k in range(20): x("mousemove", left + c[0] + k % 3, above + top + c[1] + k % 2); time.sleep(0.07)  # (a hand is never quite still)
        seen = look()
        played, asked = after(seen, "playing:"), after(seen, "asked:")
        tally["played"] += played is not None; tally["refused"] += after(seen, "answer-LOGIN") is not None
        res.append(str(played) if played is not None else f"refused({asked})" if after(seen, "answer-LOGIN") else f"asked({asked})" if asked else "-")
        if played is not None and not seen.get("on"): res[-1] += "(stopped again)"
        if abs(int(str(seen.get("mouse")).split(",")[0]) - c[0]) > 3 if "," in str(seen.get("mouse")) else True: res[-1] += f"(mouse at {seen.get('mouse')})"
        if os.environ.get("HOVER_SAY"): print("  ", c, res[-1], seen.get("ev"), flush=True)
        if os.environ.get("HOVER_SHOT"): subprocess.run(["import", "-window", "root", f"{H}/hover-{name}-{i}.png"])
        go(at, aside); at = aside; time.sleep(1)
    print(name, "previews:", tally["played"], "of", len(res) - tally["refused"], "that YouTube allowed:", *res, flush=True)
if __name__ == "__main__":
    signal.signal(signal.SIGTERM, lambda *a: sys.exit(1))
    p = subprocess.Popen([H + "/bare", sys.argv[1], "https://www.youtube.com/", "js=" + H + "/hover.js", "show=1", "secs=200", "dir=" + H + "/bare-data"], stderr=subprocess.DEVNULL)
    try:
        time.sleep(3)
        w = x("search", "--pid", p.pid, "--onlyvisible", "--name", ".").split()[-1]
        run(sys.argv[1], lambda: x("getwindowname", w).strip(), w, 0, int(sys.argv[2]))
    finally: p.terminate()
