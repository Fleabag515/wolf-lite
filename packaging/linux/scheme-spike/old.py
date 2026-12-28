#!/usr/bin/env python3
"""old.py <wolf-shell>: what earlier versions saved with http://127.0.0.1:PORT, and many tabs and speed."""
import sys, os, subprocess, time, statistics as st
from lab import *
T = f"http://127.0.0.1:{PORT}"
d = tempfile.mkdtemp(prefix="wl-lab-old-"); now = int(time.time())
tab = lambda u, f=False: {"url": u, "title": u, "ts": now, "front": f, "win": 1}
json.dump({"open": [tab(T + "/settings"), tab(W + "/kept", True), tab(T + "/start")], "active": 1, "closed": [tab(T + "/history"), tab(W + "/closed")], "saved_at": now}, open(d + "/tabs.json", "w"))
json.dump([{"id": 1, "title": "Settings", "url": T + "/settings", "ts": now}, {"id": 2, "title": "Site", "url": W + "/", "ts": now}], open(d + "/bookmarks.json", "w"))
json.dump([{"title": "Settings", "url": T + "/settings", "ts": now}, {"title": "Site", "url": W + "/", "ts": now}], open(d + "/history.json", "w"))
json.dump({"restore_tabs": True, "remember_tabs": True}, open(d + "/settings.json", "w"))
for scheme in ("", "1"):
    a = App({"WOLFLITE_SCHEME": scheme}, data=shutil.copytree(d, tempfile.mkdtemp(prefix="wl-lab-old2-") + "/d")); time.sleep(4)
    print(f"== scheme={scheme or 'off'}"); print("tabs  ", [t["url"] for t in a.tabs()]); print("closed", a.api("/api/tabs/closed")); print("marks ", [b["url"] for b in a.api("/api/bookmarks").get("items", [])] or a.api("/api/bookmarks"))
    print("hist  ", [h["url"] for h in a.api("/api/history")["items"]]); print("adds a bookmark of an own page:", a.api("/api/bookmarks/add?title=x&url=" + urllib.parse.quote((OWN if scheme else T) + "/about", safe="")))
    t = a.open(T + "/settings"); time.sleep(2); print("an old address opened:", [(x["title"], x["url"]) for x in a.tabs() if x["id"] == t])
    print("suggest:", [s.get("url") for s in (a.api("/api/suggest?q=sett") or {}).get("items", [])]); a.stop()
print(a.messages()[-600:])
