#!/usr/bin/env python3
"""flow.py <wolf-shell> [mode: 1 or off] [reg] [gate]: what you do in WolfLite, with its pages on wolf:// or not."""
import sys, json, os, subprocess, time
from lab import *
mode = sys.argv[2] if len(sys.argv) > 2 else "1"
reg, gate = (sys.argv[3:] + ["secure,isolated", ""])[:2] if len(sys.argv) > 3 else ("secure,isolated", "")
base = OWN if mode != "off" else f"http://127.0.0.1:{PORT}"
env = {"WOLFLITE_SCHEME": "" if mode == "off" else mode, "WOLFLITE_SCHEME_REG": reg, "WOLFLITE_SCHEME_GATE": gate}
probe = """(async()=>{const W='%s',me={page:location.pathname+location.search,kept:localStorage.getItem('lab')};localStorage.setItem('lab','kept');
const times=[];for(let i=0;i<100;i++){const t=performance.now();await fetch('/api/tabs').then(r=>r.json());times.push(performance.now()-t)}times.sort((a,b)=>a-b);
const n=performance.getEntriesByType('navigation')[0];
fetch(W+'/said',{method:'POST',body:JSON.stringify({...me,median:times[50],p95:times[95],loaded:n&&n.domContentLoadedEventEnd,dim:!!document.querySelector('[data-wl-dim]')})})})()""" % W
Site.pages["/one"] = "<title>one</title><body style='background:#fff'>one"; Site.pages["/link"] = "<title>link</title>"
Site.pages["/race"] = f"""<title>race</title><script>for(let i=0;i<40;i++)fetch('{OWN}/api/history/clear?way=race'+i,{{mode:'no-cors'}}).catch(()=>0)</script>"""
def check(what, ok, more=""): print(("PASS " if ok else "FAIL ") + what, more, f"(history {(a.api(chr(47)+'api/history') or {}).get('total')})" if 'a' in globals() else "")
def x(*a): subprocess.run(["xdotool", *map(str, a)]); time.sleep(0.4)
def win(): return subprocess.run(["xdotool", "search", "--onlyvisible", "--name", "^WolfLite"], capture_output=True, text=True).stdout.split()[-1]
def click(px, py, *b): x("mousemove", "--window", win(), px, py, "click", *(b or [1]))
print(f"===== {mode} [{reg}] [{gate}]")
a = App(env, probe=probe); time.sleep(5)
t = a.open(W + "/one"); check("a website loads", until(lambda: a.url(t) == W + "/one")); time.sleep(1)
nav = lambda u: a.api(f"/api/tabs/navigate?id={t}&url=" + urllib.parse.quote(u, safe=""))
title = lambda: next((q["title"] for q in a.tabs() if q["id"] == t), None)
nav(base + "/settings"); check("from a website to one of WolfLite's pages", until(lambda: title() == "WolfLite — settings"), title()); time.sleep(1)
act = lambda w: a.api("/api/tabs/action?action=" + w)
act("back"); check("back to the website", until(lambda: title() == "one"), a.url(t)); time.sleep(1)
act("fwd"); check("forward to WolfLite's page", until(lambda: title() == "WolfLite — settings" and a.url(t) == base + "/settings"), a.url(t)); time.sleep(1)
act("back"); until(lambda: title() == "one"); time.sleep(1); click(126, 62); check("the Home button on a website", until(lambda: a.url(t) == base + "/start"), a.url(t)); time.sleep(1)
nav(base + "/settings"); until(lambda: title() == "WolfLite — settings"); time.sleep(1)
act("reload"); time.sleep(1.5); check("reload", title() == "WolfLite — settings")
old = json.load(open(a.data + "/settings.json")).get("restore_tabs") if os.path.exists(a.data + "/settings.json") else False
click(931, 496); until(lambda: os.path.exists(a.data + "/settings.json")); time.sleep(1)
new = json.load(open(a.data + "/settings.json")).get("restore_tabs") if os.path.exists(a.data + "/settings.json") else None
check("a switch in Settings is saved (POST)", new != old, f"{old} -> {new}")
n = len(a.tabs()); click(930, 138, 2); check("middle click on a link in WolfLite's page: a new tab", until(lambda: len(a.tabs()) == n + 1, 3), a.url(t)); time.sleep(1)
n = len(a.tabs()); x("key", "ctrl+t"); check("Ctrl+T", until(lambda: len(a.tabs()) == n + 1, 4)); time.sleep(1.5)
x("type", "--delay", "40", W + "/one"); x("key", "Return"); check("typing an address on the start page", until(lambda: a.tabs()[-1]["title"] == "one", 5), a.tabs()[-1]["url"])
a.api("/api/dim/set?on=1&strength=60"); time.sleep(1)
s = a.open(base + "/about"); time.sleep(2); check("WolfLite's own pages aren't dimmed", not any(m.get("dim") for m in said if m["page"].startswith("/about")))
# the toolbar hears of a change: from the change to the toolbar asking anew
lat = []
for i in range(10):
    t0 = time.time(); q = len(a.seen()); a.api(f"/api/dim/set?on={i % 2}"); 
    if mode != "off" and until(lambda: len(a.seen()) > q, 3): lat.append((time.time() - t0) * 1000)
    time.sleep(0.3)
if lat: print("     a change until the toolbar asks again (polled by 100 ms): max %.0f ms" % max(lat))
polls = [r["ms"] for r in a.seen() if "/api/state" in r["uri"]]; print("     long polls answered:", len(polls), "longest", max(polls or [0]), "ms")
# From WolfLite's page to a website that asks at once
r1 = a.open(base + "/about"); time.sleep(2); a.api(f"/api/tabs/navigate?id={r1}&url=" + urllib.parse.quote(W + "/race", safe="")); time.sleep(2)
race = [r for r in a.seen() if "way=race" in r["uri"]]; check("no website is taken for the page before it", not [r for r in race if r["status"] == 200], f"{len(race)} got here")
# the toolbar's process dies
if mode != "off":
    kids = subprocess.run(["pgrep", "-P", str(a.p.pid), "-f", "WebKitWebProcess"], capture_output=True, text=True).stdout.split()
    print("     web processes:", len(kids)); os.kill(int(kids[0]), 9); q = len([r for r in a.seen() if "/chrome" in r["uri"] and "/api" not in r["uri"]])
    check("a toolbar whose process died comes back", until(lambda: len([r for r in a.seen() if r["uri"] == OWN + "/chrome"]) > 1, 25), [w for w in a.messages().splitlines() if w.startswith("WolfLite")][1:])
print("     pages:", *[f"{m['page']} DOM {m['loaded']:.0f} ms, request {m['median']:.2f}/{m['p95']:.2f} ms;" for m in said if m.get("loaded")])
print("     history:", [h["url"] for h in a.api("/api/history")["entries"]][:6] if "entries" in (a.api("/api/history") or {}) else str(a.api("/api/history"))[:200])
t0 = time.time(); a.stop(); print("     closed after %.1f s, exit %s" % (time.time() - t0, a.p.returncode)); print("     saved tabs:", [x["url"] for x in json.load(open(a.data + "/tabs.json"))["open"]])
crit = [l for l in a.messages().splitlines() if "CRITICAL" in l or "panick" in l or l.startswith("WolfLite:")]; print("     messages:", crit)
del said[:]
b = App(env, data=a.data, probe=probe); check("localStorage is there after a restart", until(lambda: any(m["kept"] == "kept" for m in said), 12), [(m["page"], m["kept"]) for m in said]); b.stop()
