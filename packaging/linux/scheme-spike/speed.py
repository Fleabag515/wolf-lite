#!/usr/bin/env python3
"""speed.py <wolf-shell>: pages and requests from wolf:// and from the port."""
import sys, time, statistics as st
from lab import *
probe = """(async()=>{await new Promise(r=>addEventListener('load',r));const n=performance.getEntriesByType('navigation')[0];const out={page:location.pathname,dom:n.domContentLoadedEventEnd,load:n.loadEventStart};
if(location.pathname==='/about'){const run=async(k,u)=>{const t=[];for(let i=0;i<k;i++){const s=performance.now();await fetch(u).then(r=>r.text());t.push(performance.now()-s)}return t.reduce((a,b)=>a+b)/k};out.small=await run(500,'/api/dim');out.big=await run(100,'/ui.css');
const s=performance.now();await Promise.all(Array.from({length:200},()=>fetch('/api/dim').then(r=>r.text())));out.together=performance.now()-s}
fetch('%s/said',{method:'POST',body:JSON.stringify(out)})})()""" % W
for scheme in ("", "1", "", "1"):
    del said[:]; a = App({"WOLFLITE_SCHEME": scheme, "WOLFLITE_SCHEME_LOG": "/dev/null"}, probe=probe); time.sleep(3); base = OWN if scheme else f"http://127.0.0.1:{PORT}"
    for i in range(8):
        for p in ("history", "settings"): a.open(f"{base}/{p}"); time.sleep(0.5)
    a.open(base + "/about"); until(lambda: any("small" in m for m in said), 20); time.sleep(1)
    s = lambda p, k: st.median(m[k] for m in said if m["page"] == p)
    m = next(m for m in said if "small" in m)
    print(f"{'wolf' if scheme else 'port':5} toolbar {s('/chrome','load'):.0f} ms, history {s('/history','load'):.0f}, settings {s('/settings','load'):.0f} | a request {m['small']:.2f} ms, ui.css {m['big']:.2f} ms, 200 at once {m['together']:.0f} ms")
    # 15 tabs at once, all of WolfLite's and all right?
    ids = [a.open(f"{base}/{p}") for p in ("history", "settings", "bookmarks") * 5]
    want = ["history", "settings", "bookmarks"] * 5
    ok = until(lambda: all(next((t["title"] for t in a.tabs() if t["id"] == i), "").endswith(w) for i, w in zip(ids, want)), 15); print("      15 tabs opened at once, each with its own page:", bool(ok)); a.stop()
    c = [l for l in a.messages().splitlines() if "CRITICAL" in l or "panick" in l]; print("      messages:", c)
