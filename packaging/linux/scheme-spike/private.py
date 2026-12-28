#!/usr/bin/env python3
"""private.py <wolf-shell> [tor]: a private window with its pages on wolf://, and with tor one that goes through it."""
import sys, os, re, subprocess, time
from lab import *
import lab
tor = "tor" in sys.argv[2:]
Site.pages["/p"] = f"<title>hostile</title><img src='{OWN}/api/history/clear?way=img'><script>fetch('{OWN}/api/tabs?way=fetch',{{mode:'no-cors'}}).catch(()=>0);setTimeout(()=>location.href='{OWN}/settings?way=go',500)</script>"
probe = "fetch('%s/said',{method:'POST',body:JSON.stringify({page:location.pathname,priv:window.WL_PRIVATE,kept:localStorage.getItem('lab'),origin:location.origin})}).catch(()=>0);localStorage.setItem('lab','kept')" % W
a = App({"WOLFLITE_SCHEME_REG": "secure,isolated"}, probe=probe); time.sleep(3)
if tor:
    a.api("/api/tor/get"); print("Tor itself:", until(lambda: (lambda s: s and not s["busy"] and s)(a.api("/api/tor")), 60))
print("asked for:", a.api("/api/window/private?tor=%d" % tor))
kids = until(lambda: [l.split() for l in subprocess.run(["ps", "-eo", "pid,args"], capture_output=True, text=True).stdout.splitlines() if "--private" in l and BIN in l], 15)
print(kids); pid = kids[0][0]
port = until(lambda: (re.search(r"127\.0\.0\.1:(\d+).*pid=%s," % pid, subprocess.run(["ss", "-ltnpH"], capture_output=True, text=True).stdout) or [0, 0])[1], 20)
time.sleep(5); print("port", port)
P = lambda p: a.api(p, port)
print("tabs", P("/api/tabs")); print("tor", until(lambda: P("/api/tor")["ready"], 40 if tor else 0) or P("/api/tor"))
t = P("/api/tabs/new?url=" + urllib.parse.quote(W + "/p", safe="")); time.sleep(3)
P("/api/tabs/new?url=" + urllib.parse.quote(OWN + "/settings", safe="")); time.sleep(3)
print("tabs", [(x["title"], x["url"]) for x in P("/api/tabs")["tabs"]]); print("way=", [r["uri"] for r in a.seen() if "way=" in r["uri"]] or "none got there")
print("said", said); subprocess.run(["import", "-window", "root", "/tmp/wl-lab-private.png"])
print("statuses", sorted({(r["uri"].split("localhost")[1].split("?")[0].split("#")[0], r["status"]) for r in a.seen() if r["status"] != 200}))
dirs = [os.path.join(d, f) for d in [os.environ.get("XDG_RUNTIME_DIR") or a.data, a.data] if os.path.isdir(d) for f in os.listdir(d) if "private" in f]; print("folder while open:", dirs)
P("/api/window/close"); time.sleep(4); print("folder after:", [d for d in dirs if os.path.exists(d)]); a.stop(); print(a.messages()[-1500:])
