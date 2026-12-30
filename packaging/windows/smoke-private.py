#!/usr/bin/env python3
"""Windows: add-ons in private windows. Only one that is allowed runs there, only for as long as it is
allowed, never in a window that hides your address, and none gets at another window's port.

    python smoke-private.py <path-to-wolf-shell.exe> [--before]

It uses a data folder and ports of its own. `--before`: for a WolfLite from before its port asked for a key
(0.4.2). Only the port is tried then, and it has to be open: that shows that this test would notice."""
import http.server, json, os, re, shutil, subprocess, sys, tempfile, threading, time, uuid
from urllib.parse import parse_qsl, quote, urlsplit
from urllib.request import ProxyHandler, Request, build_opener

BIN, BEFORE = os.path.abspath(sys.argv[1]), "--before" in sys.argv
direct = build_opener(ProxyHandler({}))
fails = 0


def check(what, ok, more=""):
    global fails
    fails += not ok
    print(("PASS: " if ok else "FAIL: ") + what + ("" if ok or more == "" else f"  ({more})"), flush=True)


def until(f, seconds=20):
    end = time.time() + seconds
    while not (r := f()) and time.time() < end:
        time.sleep(0.2)
    return r


# ---------------------------------------------------------------- a website, to which the add-ons report
said = []


class Site(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_OPTIONS(self): self.do_GET()

    def do_POST(self):
        said.append(json.loads(self.rfile.read(int(self.headers["content-length"]))))
        self.do_GET()

    def do_GET(self):
        site = self.headers.get("sec-fetch-site", "none sent")
        out = json.dumps({"tabs": "CONTROL", "site": site}) if self.path.startswith("/api/") else "<title>CONTROL</title>hello"
        self.send_response(200)
        for k, v in {"Content-Type": "text/html", "Content-Length": str(len(out)), "Access-Control-Allow-Origin": "*", "Access-Control-Allow-Headers": "*", "Cache-Control": "no-store"}.items():
            self.send_header(k, v)
        self.end_headers()
        self.wfile.write(out.encode())


server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site)
server.daemon_threads = True
threading.Thread(target=server.serve_forever, daemon=True).start()
W = f"http://127.0.0.1:{server.server_port}"

# On every page: says that it is there, keeps something, and changes the title. On a page of a WolfLite port: says
# what it can read. With ?probe=PORT: has its background ask that port, as it is and with other headers.
CONTENT = """
const key = document.documentElement.dataset.key;  // (what main.js, which ran in the page itself, saw)
const say = (o) => fetch("SITE/said", { method: "POST", body: JSON.stringify({ who: "NAME", at: location.href, ...o }) }).catch(() => {});
say({ here: true, key });
document.title = "NAME " + document.title;
chrome.storage.local.set({ last: location.href });
if (location.origin !== "SITE") setTimeout(async () => {
  const api = await fetch("/api/tabs").then(async (r) => r.status + " " + await r.text(), String);
  say({ read: document.title + " " + document.documentElement.innerText + " " + api });
}, 3000);
const port = new URLSearchParams(location.search).get("probe");
if (port) chrome.runtime.sendMessage(port, (asked) => say({ asked }));
"""
MAIN = "document.documentElement.dataset.key = typeof window.WL_KEY;"
BACKGROUND = """
const ask = async (port) => {
  const out = {};
  for (const how of ["plain", "removed", "rewritten"]) {
    const op = (header, value) => how === "removed" ? { header, operation: "remove" } : { header, operation: "set", value };
    await chrome.declarativeNetRequest.updateSessionRules({ removeRuleIds: [1], addRules: how === "plain" ? [] : [{ id: 1, action: { type: "modifyHeaders",
      requestHeaders: [op("origin", "http://127.0.0.1:" + port), op("sec-fetch-site", "same-origin")] }, condition: { urlFilter: "|http://127.0.0.1:" + port + "/", resourceTypes: ["xmlhttprequest"] } }] });
    for (const path of ["/api/tabs", "/api/history", "/api/bookmarks"]) out[how + path] = await fetch("http://127.0.0.1:" + port + path).then(async (r) => r.status + " " + await r.text(), String);
  }
  return out;
};
chrome.runtime.onMessage.addListener((port, from, reply) => { ask(port).then(reply, (e) => reply({ failed: String(e) })); return true; });
"""

# ---------------------------------------------------------------- WolfLite
T = tempfile.mkdtemp(prefix="wl-private-")
DATA, KEY = os.path.join(T, "data"), uuid.uuid4().hex
LIST = os.path.join(DATA, "addons.json")
for name in ("yes", "no"):
    d = os.path.join(DATA, "addons", "ch-" + name)
    os.makedirs(d)
    m = {"manifest_version": 3, "name": name, "version": "1.0", "permissions": ["storage", "tabs", "declarativeNetRequest"], "host_permissions": ["<all_urls>"],
         "background": {"service_worker": "bg.js"}, "content_scripts": [{"matches": ["<all_urls>"], "js": ["main.js"], "run_at": "document_idle", "world": "MAIN"}, {"matches": ["<all_urls>"], "js": ["c.js"], "run_at": "document_idle"}]}
    json.dump(m, open(os.path.join(d, "manifest.json"), "w"))
    open(os.path.join(d, "bg.js"), "w").write(BACKGROUND)
    open(os.path.join(d, "main.js"), "w").write(MAIN)
    open(os.path.join(d, "c.js"), "w").write(CONTENT.replace("SITE", W).replace("NAME", name))
# ("private" is what 0.4.2 called it)
json.dump([{"key": "ch-" + n, "from": "chrome:" + n, "on": True, "engine_id": n, "version": "1.0", "name": n, **({"private_for": "1.0", "private": True} if n == "yes" else {})} for n in ("yes", "no")], open(LIST, "w"))
with http.server.HTTPServer(("127.0.0.1", 0), Site) as free:
    PORT = free.server_port
env = {k: v for k, v in os.environ.items() if not k.startswith("WOLFLITE")} | {"WOLFLITE_DATA_DIR": DATA, "WOLFLITE_PORT": str(PORT), "WOLFLITE_TEST_KEY": KEY}
windows = []


class Window:
    def __init__(self, *args):
        self.log = tempfile.NamedTemporaryFile("w+", dir=T, delete=False)
        self.app = subprocess.Popen([BIN, *args], env=env, stdout=self.log, stderr=subprocess.STDOUT)
        windows.append(self)
        self.port = until(lambda: (m := re.search(r"component server on 127\.0\.0\.1:(\d+)", open(self.log.name).read())) and int(m[1]), 60)
        if not self.port:
            print(open(self.log.name).read())
            sys.exit("WolfLite didn't start")

    def api(self, path):
        try:
            return json.load(direct.open(Request(f"http://127.0.0.1:{self.port}{path}", headers={"X-Wolf-Key": KEY}), timeout=40))
        except Exception as e:
            return {"failed": str(e)}

    def open(self, url): self.api("/api/tabs/new?url=" + quote(url, safe=""))
    def addons(self): return [a["key"] for a in self.api("/api/addons").get("addons", [])]

    def close(self):
        self.api("/api/window/close")
        try:
            self.app.wait(30)
        except subprocess.TimeoutExpired:
            check("it closes", False)
            self.app.kill()


def private(url="", *more): return Window("--private", str(PORT), url, *more)
def heard(who, path): return [s for s in said if s["who"] == who and urlsplit(s["at"]).path == path]


def probe(source, target, what):
    """What the add-on that runs in `source` gets out of the port of `target`."""
    secret = "secret" + uuid.uuid4().hex
    target.open(f"{W}/{secret}")
    until(lambda: any(secret in t["url"] for t in target.api("/api/tabs").get("tabs", [])))
    said.clear()
    for path in ("/chrome", "/start", "/api/tabs"):
        source.open(f"http://127.0.0.1:{target.port}{path}")
    source.open(f"{W}/ask?probe={target.port}")
    asked = until(lambda: next((s["asked"] for s in said if s.get("asked")), None), 40)
    until(lambda: len([s for s in said if "read" in s and f":{target.port}/" in s["at"]]) >= 2, 15)
    reads = [s for s in said if "read" in s]
    leaks = [s for s in said if s["at"].startswith(f"http://127.0.0.1:{target.port}/") and (secret in json.dumps(s) or s.get("key") == "string")] + [k for k, v in (asked or {}).items() if secret in v or v.startswith("200")]
    print(f"      {what}: {len(reads)} pages read; asked: {({k: v[:40] for k, v in (asked or {}).items()})}")
    check(f"{what}: the background did ask", bool(asked) and "failed" not in asked, asked)
    if BEFORE:
        check(f"{what}: this older WolfLite tells", bool(leaks))
    else:
        check(f"{what}: nothing is told", not leaks, str(leaks)[:400])


try:
    # Once in a normal window: the engine gets them, and what it calls them is written down.
    normal = Window()
    until(lambda: normal.api("/api/tabs").get("tabs"), 40)
    ids = lambda: {a["key"]: a["engine_id"] for a in json.load(open(LIST))}
    if not until(lambda: all(len(i) == 32 for i in ids().values()), 60):
        print("::warning::NOT TESTED: the engine on this machine doesn't load add-ons, so what they do in private windows has to be tried by hand")
        sys.exit(0)
    normal.open(W + "/normal")
    check("both run in a normal window", until(lambda: heard("yes", "/normal") and heard("no", "/normal"), 40), said)
    check("the probe sees what is in the page itself", any(s.get("key") == "undefined" for s in said), said)
    said.clear()
    normal.open(f"{W}/ask?probe={server.server_port}")
    control = until(lambda: next((s["asked"] for s in said if s.get("asked")), None), 40) or {}
    check("the probe reads what it is let read, with the headers it wants", "CONTROL" in control.get("plain/api/tabs", "") and "same-origin" in control.get("rewritten/api/tabs", "") and "none sent" in control.get("removed/api/tabs", ""), control)

    a = private(W + "/a")
    if not BEFORE:
        check("W1: a private window has only the allowed one", until(lambda: a.addons() == ["ch-yes"]), a.addons())
        until(lambda: a.api("/api/tabs").get("tabs"))
        time.sleep(5)  # (they load after the toolbar)
        a.api("/api/tabs/action?action=reload")
        check("W2: the allowed one works there", until(lambda: heard("yes", "/a"), 30))
        time.sleep(3)
        check("W1: the other one doesn't", not heard("no", "/a"), said)
        a.close()
        gone = until(lambda: not os.path.exists(os.path.join(DATA, "private")), 40)
        check("W4: the engine's folder is gone", gone)
        store = os.path.join(DATA, "private-addons")
        kept = [f for _, ds, _ in os.walk(store) for f in ds if any(i in f for i in ids().values())]
        check("W4: only the allowed one's own data is kept", kept and all(ids()["ch-yes"] in f for f in kept), kept)

        # Of two private windows only the first has add-ons: the engine can keep them away from the pages of one.
        a = private(W + "/a1")
        until(lambda: a.addons() == ["ch-yes"])
        until(lambda: a.api("/api/tabs").get("tabs"))
        time.sleep(5)
        b = private(W + "/b1")
        check("W3: a second private window opens", until(lambda: any(t["url"].endswith("/b1") and t["title"].endswith("CONTROL") for t in b.api("/api/tabs").get("tabs", [])), 40), b.api("/api/tabs"))
        c = private(W + "/c1")
        check("W3: and a third", until(lambda: any(t["url"].endswith("/c1") and t["title"].endswith("CONTROL") for t in c.api("/api/tabs").get("tabs", [])), 40), c.api("/api/tabs"))
        c.close()
        a.open(W + "/a2")
        b.open(W + "/b2")
        check("W3: the first one has the add-on", until(lambda: heard("yes", "/a2"), 30))
        time.sleep(3)
        check("W3: the second one has none", b.addons() == [] and not heard("yes", "/b1") and not heard("yes", "/b2"), said)
        said.clear()
        a.open(f"http://127.0.0.1:{a.port}/start")
        probe(a, b, "W5: from a private window, another private one's port")
        check("W5: and it runs on none of its own window's pages", not [s for s in said if s["at"].startswith(f"http://127.0.0.1:{a.port}/")], said)
        check("W3: switched off in the normal window", normal.api("/api/addons/private?key=ch-yes&on=0").get("ok") is True)
        check("W3: gone from the toolbar", until(lambda: a.addons() == [], 20), a.addons())
        time.sleep(3)
        said.clear()
        for w in (a, b):
            w.api("/api/tabs/action?action=reload")
            w.open(W + "/after")
        time.sleep(6)
        check("W3: and silent", not heard("yes", "/after") and not heard("yes", "/a2") and not heard("yes", "/b2"), said)
        check("W3: what it stored is gone", not os.path.exists(os.path.join(store, "Local Extension Settings", ids()["ch-yes"])))
        a.close(), b.close()
        check("W4: nothing is left of two of them", until(lambda: not [f for f in os.listdir(DATA) if f in ("private", "private-beside", "private-addons.lock")], 40), os.listdir(DATA))
        check("allowed again", normal.api("/api/addons/private?key=ch-yes&on=1").get("ok") is True)
        a = private(W + "/a3")
        until(lambda: a.addons() == ["ch-yes"])
        time.sleep(5)

    probe(normal, a, "W5: from a normal window, a private one's port")
    if not BEFORE:
        probe(a, normal, "W5: from a private window, the normal one's port")
        tor = private(W + "/tor", "--tor")
        until(lambda: tor.api("/api/tabs").get("tabs"))
        check("W7: no add-ons in a window that hides your address", tor.addons() == [] and tor.api("/api/addons").get("tor") is True)
        time.sleep(6)
        tor.api("/api/tabs/action?action=reload")
        time.sleep(4)
        check("W7: and none runs there", not heard("yes", "/tor") and not heard("no", "/tor"), said)
        probe(normal, tor, "W5: from a normal window, the port of one that hides your address")
        tor.close()
    a.close()
    normal.close()
finally:
    for w in windows:
        if w.app.poll() is None:
            subprocess.run(["taskkill", "/T", "/F", "/PID", str(w.app.pid)], capture_output=True)
    time.sleep(2)
    shutil.rmtree(T, ignore_errors=True)

print("ADD-ONS IN PRIVATE WINDOWS TEST " + (f"FAILED ({fails})" if fails else "OK"))
sys.exit(bool(fails))
