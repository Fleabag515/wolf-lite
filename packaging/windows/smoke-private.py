#!/usr/bin/env python3
"""Windows: add-ons in private windows. Only one that is allowed runs there, only for as long as it is
allowed, never in a window that hides your address, and none gets at another window's port. Files saved
from private windows don't say where they came from.

    python smoke-private.py <path-to-wolf-shell.exe>

It uses a data folder and ports of its own, and saves small files in your Downloads folder, which it deletes.
The test website is http://localhost:PORT, never 127.0.0.1: the engine keeps add-ons away from all of
127.0.0.1, because WolfLite's own pages are there. When a check fails, what the engine has loaded, the
consoles of the pages and what WolfLite printed are shown under it."""
import base64, http.server, json, os, re, shutil, socket, struct, subprocess, sys, tempfile, threading, time, uuid
from urllib.parse import quote, urlsplit
from urllib.request import ProxyHandler, Request, build_opener

BIN = os.path.abspath(sys.argv[1])
direct = build_opener(ProxyHandler({}))
fails = looks = 0


def check(what, ok, more=""):
    global fails, looks
    fails += not ok
    print(("PASS: " if ok else "FAIL: ") + what + ("" if ok or more == "" else f"  ({str(more)[:1500]})"), flush=True)
    if not ok and looks < 8:
        looks += 1
        look()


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
        saved = "/file-" in self.path
        out = "a file" if saved else json.dumps({"tabs": "CONTROL", "site": site}) if self.path.startswith("/api/") else "<title>CONTROL</title>hello"
        self.send_response(200)
        if saved:
            self.send_header("Content-Disposition", f'attachment; filename="{self.path.split("/")[-1]}.txt"')
        for k, v in {"Content-Type": "text/plain" if saved else "text/html", "Content-Length": str(len(out)), "Access-Control-Allow-Origin": "*", "Access-Control-Allow-Headers": "*", "Cache-Control": "no-store"}.items():
            self.send_header(k, v)
        self.end_headers()
        self.wfile.write(out.encode())


server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site)
server.daemon_threads = True
threading.Thread(target=server.serve_forever, daemon=True).start()
W = f"http://localhost:{server.server_port}"
# A site on the internet, for the engine: files from there get a mark.
FAR = f"http://files.wolf.test:{server.server_port}"
# In the address of all that is opened in private windows, and nowhere else
TOKEN = "pv" + uuid.uuid4().hex

# On every page: says that it is there, keeps something, and changes the title. On a page of a WolfLite port: says
# what it can read. With ?probe=PORT: has its background ask that port, as it is and with other headers.
CONTENT = """
const key = document.documentElement.dataset.key;  // (what main.js, which ran in the page itself, saw)
const say = (o) => fetch("SITE/said", { method: "POST", body: JSON.stringify({ who: "NAME", at: location.href, ...o }) }).catch(() => {});
document.title = "NAME " + document.title;
chrome.storage.local.get("last", (d) => {  // (what it stored on another page before)
  // (said once that is stored: the window may be closed as soon as it is heard)
  chrome.storage.local.set({ last: location.href }, () => say({ here: true, key, before: d.last || "" }));
});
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
      requestHeaders: [op("origin", "http://127.0.0.1:" + port), op("sec-fetch-site", "same-origin")] }, condition: { urlFilter: ":" + port + "/", resourceTypes: ["xmlhttprequest"] } }] });
    for (const host of ["127.0.0.1", "localhost"]) for (const path of ["/api/tabs", "/api/history"]) out[how + " " + host + path] = await fetch("http://" + host + ":" + port + path).then(async (r) => r.status + " " + await r.text(), String);
  }
  return out;
};
chrome.runtime.onMessage.addListener((port, from, reply) => { ask(port).then(reply, (e) => reply({ failed: String(e) })); return true; });
"""

# ---------------------------------------------------------------- WolfLite
T = tempfile.mkdtemp(prefix="wl-private-")
DATA, KEY = os.path.join(T, "data"), uuid.uuid4().hex
LIST = os.path.join(DATA, "addons.json")
# "yes" is allowed in private windows, "no" isn't, and "opt" says so but may not be: it can ask for downloads later.
NAMES = ("yes", "no", "opt")
for name in NAMES:
    d = os.path.join(DATA, "addons", "ch-" + name)
    os.makedirs(d)
    m = {"manifest_version": 3, "name": name, "version": "1.0", "permissions": ["storage", "tabs", "declarativeNetRequest"], "host_permissions": ["<all_urls>"],
         "background": {"service_worker": "bg.js"}, "content_scripts": [{"matches": ["<all_urls>"], "js": ["main.js"], "run_at": "document_idle", "world": "MAIN"}, {"matches": ["<all_urls>"], "js": ["c.js"], "run_at": "document_idle"}]}
    if name == "opt":
        m["optional_permissions"] = ["downloads"]
    for file, text in {"manifest.json": json.dumps(m), "bg.js": BACKGROUND, "main.js": MAIN, "c.js": CONTENT.replace("SITE", W).replace("NAME", name)}.items():
        with open(os.path.join(d, file), "w") as f:
            f.write(text)
with open(LIST, "w") as f:  # ("private" is what 0.4.2 called it)
    json.dump([{"key": "ch-" + n, "from": "chrome:" + n, "on": True, "engine_id": n, "version": "1.0", "name": n, **({"private_for": "1.0", "private": True} if n != "no" else {})} for n in NAMES], f)


def free_ports(n):
    """The first of so many in a row"""
    while True:
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            p = s.getsockname()[1]
        try:
            for x in range(p, p + n):
                with socket.socket() as s:
                    s.bind(("127.0.0.1", x))
            return p
        except OSError:
            pass


PORT, TOOLS = free_ports(1), free_ports(3)
env = {k: v for k, v in os.environ.items() if not k.startswith("WOLFLITE")} | {"WOLFLITE_DATA_DIR": DATA, "WOLFLITE_PORT": str(PORT), "WOLFLITE_TEST_KEY": KEY, "WOLFLITE_DEVTOOLS_PORT": str(TOOLS),
    "WOLFLITE_ENGINE_ARGS": '--host-resolver-rules="MAP *.wolf.test 127.0.0.1"'}
# (a window that hides your address looks nothing up: there the test's site is let through on purpose, and only that)
TOR_ENV = {"WOLFLITE_ENGINE_ARGS": '--proxy-bypass-list="*.onion" --host-resolver-rules="MAP localhost 127.0.0.1,MAP *.onion 127.0.0.1,MAP * ~NOTFOUND,EXCLUDE 127.0.0.1"'}
windows = []


class Window:
    def __init__(self, *args, **more):
        self.name, self.tools = " ".join(args) or "the normal one", TOOLS + ("--private" in args) + ("--tor" in args)
        self.log = tempfile.NamedTemporaryFile("w+", dir=T, delete=False)
        self.app = subprocess.Popen([BIN, *args], env=env | more, stdout=self.log, stderr=subprocess.STDOUT)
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

    def targets(self):
        """What the engine runs: pages, and the backgrounds of add-ons. (Of the first window in its folder.)"""
        try:
            return json.load(direct.open(f"http://127.0.0.1:{self.tools}/json/list", timeout=5))
        except Exception as e:
            return [{"type": "failed", "url": str(e)}]

    def close(self):
        self.api("/api/window/close")
        try:
            self.app.wait(30)
        except subprocess.TimeoutExpired:
            check("it closes", False)
            self.app.kill()


def private(url="", *more, **env): return Window("--private", str(PORT), url, *more, **env)
def page(name): return f"{W}/{TOKEN}-{name}"
def path(name): return f"/{TOKEN}-{name}"
def heard(who, at): return [s for s in said if s["who"] == who and urlsplit(s["at"]).path == at]


def console(address):
    """What a page or a background has written to its console."""
    at, out = urlsplit(address), []
    try:
        with socket.create_connection((at.hostname, at.port), 3) as s:
            s.sendall(f"GET {at.path} HTTP/1.1\r\nHost: {at.netloc}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {base64.b64encode(os.urandom(16)).decode()}\r\nSec-WebSocket-Version: 13\r\n\r\n".encode())
            f = s.makefile("rb")
            while f.readline().strip():
                pass
            for n, method in enumerate(("Runtime.enable", "Log.enable")):
                body = json.dumps({"id": n, "method": method}).encode()
                s.sendall(bytes([0x81, 0x80 | len(body)]) + bytes(4) + body)
            s.settimeout(1)
            while len(out) < 12:
                size = f.read(2)[1]
                size = size if size < 126 else struct.unpack(">H", f.read(2))[0] if size == 126 else struct.unpack(">Q", f.read(8))[0]
                m = json.loads(f.read(size))
                p = m.get("params", {})
                if m.get("method") == "Runtime.consoleAPICalled":
                    out.append(" ".join(str(a.get("value", a.get("description"))) for a in p["args"]))
                elif m.get("method") == "Runtime.exceptionThrown":
                    out.append(json.dumps(p["exceptionDetails"])[:300])
                elif m.get("method") == "Log.entryAdded":
                    out.append(p["entry"]["text"] + " " + p["entry"].get("url", ""))
    except Exception as e:
        if not isinstance(e, TimeoutError):
            out.append(f"({e!r})")
    return out


def look():
    """Everything that may say why a check failed."""
    for w in windows:
        if w.app.poll() is None:
            print(f"   .. {w.name}, port {w.port}: add-ons {w.addons()}, tabs {[(t['url'], t['title']) for t in w.api('/api/tabs').get('tabs', [])]}")
            for t in w.targets():
                print(f"        the engine runs {t.get('type')} {t.get('url')}")
                for line in console(t["webSocketDebuggerUrl"]) if "webSocketDebuggerUrl" in t and "/chrome" not in t["url"] else []:
                    print(f"          console: {line[:300]}")
        else:
            print(f"   .. {w.name}: ended with {w.app.returncode}")
        with open(w.log.name, errors="replace") as f:
            print("        it printed: " + f.read()[-800:].strip().replace("\n", "\n          "))
    for folder in ("webview", "private", "private-beside"):
        for file in ("Preferences", "Secure Preferences"):
            try:
                with open(os.path.join(DATA, folder, "EBWebView", "Default", file), encoding="utf-8") as f:
                    known = json.load(f).get("extensions", {}).get("settings", {})
                print(f"   .. add-ons in {folder}/{file}: { {i: e.get('path') for i, e in known.items()} }")
            except Exception:
                pass
    print(f"   .. in the data folder: {sorted(os.listdir(DATA))}")
    print(f"   .. heard last: {said[-6:]}", flush=True)


def backgrounds(w): return {urlsplit(t["url"]).netloc for t in w.targets() if t["url"].startswith("chrome-extension://")}


def works(w, name):
    """The allowed add-on runs in this private window. (Pages that were there before it was loaded don't have it.)"""
    def seen():
        w.open(page(name))
        return until(lambda: heard("yes", path(name)), 4)
    return until(seen, 40)


def probe(source, target, what):
    """What the add-on that runs in `source` gets out of the port of `target`."""
    secret = "secret" + uuid.uuid4().hex
    target.open(f"{W}/{TOKEN}-{secret}" if target is not normal else f"{W}/{secret}")
    until(lambda: any(secret in t["url"] for t in target.api("/api/tabs").get("tabs", [])))
    said.clear()
    ours = [f"http://{host}:{target.port}/" for host in ("127.0.0.1", "localhost")]
    for base in ours:
        for at in ("chrome", "start", "api/tabs"):
            source.open(base + at)
    source.open(f"{W}/{'' if source is normal else TOKEN}ask?probe={target.port}")
    asked = until(lambda: next((s["asked"] for s in said if s.get("asked")), None), 40)
    there = lambda: [s for s in said if "read" in s and s["at"].startswith(ours[1])]
    until(lambda: len(there()) >= 3, 15)
    time.sleep(1)
    leaks = [s for s in said if s["at"].startswith(tuple(ours)) and (secret in json.dumps(s) or s.get("key") == "string")] + [f"{k}: {v[:80]}" for k, v in (asked or {}).items() if secret in v or v.startswith("200")]
    print(f"      {what}: {len(there())} pages read; asked: {({k: v[:30] for k, v in (asked or {}).items()})}")
    check(f"{what}: the background did ask, in {len(asked or {})} ways", bool(asked) and len(asked) == 12, asked)
    check(f"{what}: it runs on the pages there under the name localhost", len(there()) >= 3, there())
    check(f"{what}: it doesn't under 127.0.0.1", not [s for s in said if s["at"].startswith(ours[0])], said)
    check(f"{what}: nothing is told", not leaks, leaks)


DOWNLOADS = os.path.join(os.environ["USERPROFILE"], "Downloads")
def saved(w, at, name):
    """Saves a file, and returns where it is once it is there."""
    w.open(f"{at}/file-{name}")
    file = os.path.join(DOWNLOADS, f"file-{name}.txt")
    until(lambda: os.path.exists(file), 30)
    return file
def notes(file):
    """All that is kept along with a file: the names and contents of its other streams."""
    names = subprocess.run(["powershell", "-NoProfile", "-Command", f"(Get-Item -LiteralPath '{file}' -Stream *).Stream"], capture_output=True, text=True).stdout.split()
    out = {}
    for n in names:
        if n != ":$DATA":
            with open(f"{file}:{n}", errors="replace") as f:
                out[n] = f.read()
    return out
def forgets(w, at, name, what):
    name = f"{TOKEN}-{name}"
    file = saved(w, at, name)
    if not os.path.exists(file):
        return check(f"{what}: a file is saved", False, os.listdir(DOWNLOADS))
    has_address = lambda: any("url" in v.lower() or "http" in v or TOKEN in v for v in notes(file).values())
    until(lambda: not has_address(), 8)
    time.sleep(1)
    check(f"{what}: the file doesn't say where it came from", not has_address(), notes(file))
    return file


def kept_by(i): return [os.path.join(d, x) for d, ds, _ in os.walk(STORE) for x in ds if i in x]


STORE = os.path.join(DATA, "private-addons")
try:
    # Once in a normal window: the engine gets them, and what it calls them is written down.
    normal = Window()
    until(lambda: normal.api("/api/tabs").get("tabs"), 40)
    ids = lambda: {a["key"]: a["engine_id"] for a in json.load(open(LIST))}
    check("the engine takes the add-ons (without that nothing here means anything)", until(lambda: all(len(i) == 32 for i in ids().values()), 60), ids())
    YES, NO, OPT = (ids()["ch-" + n] for n in NAMES)
    check("all run in a normal window", until(lambda: normal.open(W + "/normal") or until(lambda: all(heard(n, "/normal") for n in NAMES), 5), 40), said)
    check("their backgrounds are seen, so this test can see them", until(lambda: backgrounds(normal) >= {YES, NO, OPT}), backgrounds(normal))
    check("the probe sees what is in the page itself", any(s.get("key") == "undefined" for s in said), said)
    said.clear()
    normal.open(f"{W}/ask?probe={server.server_port}")
    control = until(lambda: next((s["asked"] for s in said if s.get("asked")), None), 40) or {}
    got = lambda how: control.get(f"{how} localhost/api/tabs", "")
    check("the probe reads what it is let read, with the headers it wants", "CONTROL" in got("plain") and "same-origin" in got("rewritten") and "none sent" in got("removed"), control)
    check("the engine lets no add-on hide from 127.0.0.1 who is asking", all('"cross-site"' in v for k, v in control.items() if " 127." in k), control)

    listed = {a["key"]: a for a in normal.api("/api/addons").get("addons", [])}
    check("one that can ask for downloads later can't be allowed", bool(listed["ch-opt"].get("private_no")) and "error" in normal.api("/api/addons/private?key=ch-opt&on=1"), listed)
    check("the others can", not listed["ch-yes"].get("private_no") and not listed["ch-no"].get("private_no"), listed)

    a = private(page("a"))
    check("W1: a private window has only the allowed one", until(lambda: a.addons() == ["ch-yes"]), a.addons())
    check("W2: the allowed one works there", works(a, "a"))
    check("W2: it doesn't know what it stored in other windows", all(TOKEN in s["before"] or not s["before"] for s in heard("yes", path("a")) if "before" in s), said)
    time.sleep(3)
    check("W1: the others don't", not [s for s in said if TOKEN in s["at"] and s["who"] != "yes"], said)
    check("W1: nor do their backgrounds", backgrounds(a) <= {YES} and backgrounds(a), a.targets())
    a.close()
    check("W4: the engine's folder is gone", until(lambda: not os.path.exists(os.path.join(DATA, "private")), 75))
    check("W4: only the allowed one's own data is kept", kept_by(YES) and not kept_by(NO) and not kept_by(OPT), list(os.walk(STORE)))

    # Of two private windows only the first has add-ons.
    a = private(page("a1"))
    until(lambda: a.addons() == ["ch-yes"])
    check("W3: the add-on works in the next one", works(a, "a1"))
    first = [s["before"] for s in heard("yes", path("a1")) if "before" in s]
    check("W4: and still has what it stored in the one before", bool(first) and first[0].endswith(path("a")), first)
    b = private(page("b1"))
    check("W3: a second private window opens", until(lambda: any(t["url"].endswith("-b1") and t["title"].endswith("CONTROL") for t in b.api("/api/tabs").get("tabs", [])), 40), b.api("/api/tabs"))
    c = private(page("c1"))
    check("W3: and a third", until(lambda: any(t["url"].endswith("-c1") and t["title"].endswith("CONTROL") for t in c.api("/api/tabs").get("tabs", [])), 40), c.api("/api/tabs"))
    c.close()
    a.open(page("a2"))
    b.open(page("b2"))
    check("W3: the first one has the add-on", until(lambda: heard("yes", path("a2")), 30))
    time.sleep(3)
    check("W3: the second one has none", b.addons() == [] and not [s for s in said if s["at"].endswith(("-b1", "-b2", "-c1"))], said)

    file = saved(normal, FAR, "normal-" + uuid.uuid4().hex)
    check("D: a file saved in a normal window says where it came from, so this test can see it", until(lambda: "files.wolf.test" in str(notes(file)), 10), notes(file))
    mark = dict(l.split("=", 1) for l in notes(file).get("Zone.Identifier", "").splitlines() if "=" in l).get("ZoneId")
    os.remove(file)
    files = [forgets(a, FAR, "with", "D: a private window with add-ons"), forgets(b, FAR, "without", "D: one without")]
    check("D: they are still marked as from the internet", mark == "3" and all("ZoneId=3" in notes(f).get("Zone.Identifier", "") for f in files if f), (mark, [notes(f) for f in files if f]))

    said.clear()
    a.open(f"http://127.0.0.1:{a.port}/start")
    probe(a, b, "W5: from a private window, another private one's port")
    check("W5: and it runs on none of its own window's pages", not [s for s in said if s["at"].startswith(f"http://127.0.0.1:{a.port}/")], said)
    check("W3: switched off in the normal window", normal.api("/api/addons/private?key=ch-yes&on=0").get("ok") is True)
    check("W3: gone from the toolbar", until(lambda: a.addons() == [], 20), a.addons())
    check("W3: and from the engine", until(lambda: not backgrounds(a), 10), a.targets())
    time.sleep(3)
    said.clear()
    for w in (a, b):
        w.api("/api/tabs/action?action=reload")
        w.open(page("after"))
    time.sleep(6)
    check("W3: and silent", not said, said)
    check("W3: what it stored is gone", not kept_by(YES), kept_by(YES))
    a.close(), b.close()
    check("W4: nothing is left of two of them", until(lambda: not [f for f in os.listdir(DATA) if f in ("private", "private-beside", "private-addons.lock")], 75), os.listdir(DATA))
    check("W3: also not later", not kept_by(YES), kept_by(YES))
    check("allowed again", normal.api("/api/addons/private?key=ch-yes&on=1").get("ok") is True)
    a = private(page("a3"))
    until(lambda: a.addons() == ["ch-yes"])
    check("it works again", works(a, "a3"))
    first = [s["before"] for s in heard("yes", path("a3")) if "before" in s]
    check("W3: and has forgotten what it stored before", first and first[0] == "", first)

    probe(normal, a, "W5: from a normal window, a private one's port")
    probe(a, normal, "W5: from a private window, the normal one's port")

    said.clear()
    tor = private(page("tor"), "--tor", **TOR_ENV)
    until(lambda: tor.api("/api/tabs").get("tabs"))
    check("W7: no add-ons in a window that hides your address", tor.addons() == [] and tor.api("/api/addons").get("tor") is True)
    time.sleep(6)
    tor.open(page("tor2"))
    check("W7: the page is there", until(lambda: any(t["url"].endswith("-tor2") and "CONTROL" in t["title"] for t in tor.api("/api/tabs").get("tabs", [])), 30), tor.api("/api/tabs"))
    time.sleep(3)
    check("W7: and none runs in it", not [s for s in said if "-tor" in s["at"]] and not backgrounds(tor), (said, tor.targets()))
    forgets(tor, W.replace("localhost", "files.onion"), "tor", "D: a window that hides your address")
    probe(normal, tor, "W5: from a normal window, the port of one that hides your address")
    tor.close()

    # One opens at the moment in which another has just closed: what tidies up after that must not take its folder.
    for n in range(4):
        before = page(f"r{n}")
        check(f"R: the add-on works in window {n}", works(a, f"r{n}"))
        a.close()
        tidy = [subprocess.Popen([BIN, "--forget", "0"], env=env) for _ in range(4)]
        time.sleep(0.15 * n)
        a = private(page(f"s{n}"))
        until(lambda: a.addons() == ["ch-yes"])
        check(f"R: a window that opens just then has the add-on, {n}", works(a, f"s{n}"))
        first = [s["before"] for s in heard("yes", path(f"s{n}")) if "before" in s]
        check(f"R: and it has what it stored, {n}", bool(first) and first[0] == before, (first, before))
        inside = os.path.join(DATA, "private")
        try:
            with open(os.path.join(inside, "EBWebView", "Local State"), encoding="utf-8") as f:
                dns = json.load(f).get("dns_over_https", {})
        except Exception as e:
            dns = {"failed": repr(e)}
        check(f"R: its engine looks names up encrypted, {n}", dns.get("mode") == "secure", dns)
        check(f"R: its folder says that add-ons run there, {n}", os.path.exists(os.path.join(inside, "with-addons")), os.listdir(inside))
        for t in tidy:
            t.kill()

    # Windows that have no channel to each other (a named pipe) ask each other's ports, and need the key for that.
    b = private(page("replaced"), WOLFLITE_OPENER_KEY=KEY)
    b.api("/api/bookmarks/add?title=Kept&url=https%3A%2F%2Fkept.invalid%2F")
    check("K: a bookmark reaches the window with the bookmarks", until(lambda: "kept.invalid" in json.dumps(normal.api("/api/bookmarks")), 5), normal.api("/api/bookmarks"))
    c = private(page("replaces"), "--instead", str(b.port), WOLFLITE_REPLACED_KEY=KEY)
    check("K: a window that takes the place of another has it close", until(lambda: b.app.poll() is not None, 40))
    c.close()

    a.close()
    normal.close()
    check("W4: nothing is left of any of them", until(lambda: not [f for f in os.listdir(DATA) if f.startswith("private") and f != "private-addons"], 75), os.listdir(DATA))
    traces = []
    for d, _, fs in os.walk(DATA):
        for f in fs:
            if not d.startswith(STORE):
                with open(os.path.join(d, f), "rb") as g:
                    body = g.read()
                if TOKEN.encode() in body or TOKEN.encode("utf-16-le") in body:
                    traces.append(os.path.join(d, f))
    check("W4: nothing in the data folder knows what was open there, except what the allowed add-on stored", not traces, traces)
    for f in files:
        if f:
            check("D: nor do the files that were saved", TOKEN not in str(notes(f)), notes(f))
finally:
    for w in windows:
        if w.app.poll() is None:
            subprocess.run(["taskkill", "/T", "/F", "/PID", str(w.app.pid)], capture_output=True)
    time.sleep(2)
    shutil.rmtree(T, ignore_errors=True)
    for f in os.listdir(DOWNLOADS):
        if TOKEN in f:
            os.remove(os.path.join(DOWNLOADS, f))

print("ADD-ONS IN PRIVATE WINDOWS TEST " + (f"FAILED ({fails})" if fails else "OK"))
sys.exit(bool(fails))
