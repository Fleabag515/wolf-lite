#!/usr/bin/env python3
"""Headless test of "Clear cookies and site data" (wl-demo/src/site_data.rs, wolf-shell/src/site_data.rs):
the button, and by itself when WolfLite closes, or at the next start if it was killed.

Run under `xvfb-run -a -s "-screen 0 1440x900x24" dbus-run-session --`, like smoke.sh:
    smoke-site-data.py <path-to-wolf-shell> [<folder for screenshots>]
Needs xdotool and ImageMagick. Uses throwaway folders, and WOLFLITE_TEST_HTTP to look inside. It opens
a private window: if other copies run at the same time, give it a binary of its own."""
import http.server, json, os, re, shutil, socket, signal, subprocess, sys, tempfile, threading, time
from urllib.parse import quote, urlsplit
from urllib.request import ProxyHandler, build_opener

BIN = os.path.abspath(sys.argv[1])
SHOTS = sys.argv[2] if len(sys.argv) > 2 else None
OWN = "wolf://localhost"
direct = build_opener(ProxyHandler({}))  # (never by way of a proxy)
fails = 0


def check(what, ok, more=""):
    global fails
    fails += not ok
    print(("PASS: " if ok else "FAIL: ") + what + ("" if ok or more == "" else f"  ({more})"), flush=True)


def until(f, seconds=20):
    end = time.time() + seconds
    while not (r := f()) and time.time() < end:
        time.sleep(0.1)
    return r


# ---------------------------------------------------------------- the website
asked_for = []  # (path, cookie)
said = []  # (path, what a page found there from before)
other_half = threading.Event()
beats = []  # when the small window said that it is there
KEEPS = """<!doctype html><title>keeps</title><body>a site<script src="/cached"></script><script>
const db = () => new Promise((yes, no) => { const r = indexedDB.open('kept', 1); r.onupgradeneeded = () => r.result.createObjectStore('s'); r.onsuccess = () => yes(r.result); r.onerror = no; });
const done = (r) => new Promise((yes, no) => { r.onsuccess = () => yes(r.result); r.onerror = no; });
(async () => {
  const d = await db(), found = [];
  for (const k of Object.keys(localStorage)) found.push('localStorage ' + k);
  for (const k of Object.keys(sessionStorage)) found.push('sessionStorage ' + k);
  if (await done(d.transaction('s').objectStore('s').get('a'))) found.push('indexedDB');
  if (isSecureContext && (await caches.keys()).length) found.push('caches');
  if (isSecureContext && (await navigator.serviceWorker.getRegistrations()).length) found.push('worker');
  localStorage.usual = sessionStorage.usual = 1;
  await done(d.transaction('s', 'readwrite').objectStore('s').put(1, 'a'));
  if (isSecureContext) {   // (http, but on this computer)
    await (await caches.open('c')).put('/x', new Response('x'));
    await navigator.serviceWorker.register('/worker.js');
    await navigator.serviceWorker.ready;
  }
  addEventListener('pagehide', () => { localStorage.late = 1; });
  setInterval(() => { localStorage.often = Date.now(); }, 20);
  await fetch('/said', { method: 'POST', body: JSON.stringify([location.pathname, found]) });
})().catch(e => fetch('/said', { method: 'POST', body: JSON.stringify([location.pathname, ['ERROR ' + e]]) }));
</script>"""
PAGES = {
    "/opener": "<title>opener</title><body onclick=\"window.open('/small', 'w', 'width=300,height=300')\" style='background:#ddd;height:90vh'>click",
    "/small": "<title>the small window</title><script>setInterval(() => fetch('/beat'), 200)</script>",
    # Is sent off as it closes, and the answer gives it its cookie again. (0.6 s and 2.5 s later: see do_GET.)
    "/rolls": "<title>rolls</title><script>addEventListener('pagehide', () => ['0.6', '2.5'].forEach(s => navigator.sendBeacon('/stats' + s, 'x')))</script>",
    "/stats0.6": "", "/stats2.5": "", "/stats6": "",
    # A website that wants to keep its cookie: an endless download nobody asked for, and a very late answer.
    "/clings": "<title>clings</title><iframe src='/file' hidden></iframe><script>addEventListener('pagehide', () => navigator.sendBeacon('/stats6', 'x'))</script>",
    "/late": "<title>late</title><script>fetch('/said', { method: 'POST', body: '[\"/late\", []]' })</script>",
    # Its worker outlives the page, and writes a number down as the names of databases without end.
    "/numbers": """<title>numbers</title><script>(async () => {
        const old = [...(await indexedDB.databases()).map(d => d.name), ...await caches.keys()], id = Math.random().toString(36).slice(2);
        await fetch('/said', { method: 'POST', body: JSON.stringify([location.pathname, { old, id }]) });
        await navigator.serviceWorker.register('/writes.js');
        (await navigator.serviceWorker.ready).active.postMessage(id);
        document.title = 'writing' })()</script>""",
    "/writes.js": """
        const pause = () => new Promise(r => setTimeout(r, 1));
        const db = (n) => new Promise(r => { const q = indexedDB.open(n); q.onsuccess = () => { q.result.close(); r(); }; q.onerror = q.onblocked = r; });
        const write = async (id, k) => { for (;;) try { await db(id + '_' + k); } catch { await pause(); } };
        onmessage = (e) => { for (let k = 0; k < 100; k++) e.waitUntil(write(e.data, k)); };""",
    "/fill": """<title>fill</title><script>(async () => {
        for (let c = 0; c < 30; c++) {
            const k = await caches.open('f' + c);
            await Promise.all([...Array(150)].map((_, i) => k.put('/f' + i, new Response(new Uint8Array(2000)))));
        }
        document.title = 'filled' })()</script>""",
    "/worker.js": "", "/cached": "/* a cached file */", "/beat": "", "/said": "",
}


class Site(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *a): pass
    def do_POST(self): self.do_GET()

    def do_GET(self):
        body = self.rfile.read(int(self.headers.get("content-length") or 0)).decode()
        path = urlsplit(self.path).path
        if path == "/beat":
            beats.append(time.time())
        elif path == "/said":
            said.append(json.loads(body))
        else:
            asked_for.append((path, self.headers.get("cookie") or ""))
        if path == "/slow":  # (an answer that never comes)
            time.sleep(60)
            return
        if path == "/file":  # (the second half once it may)
            self.send_response(200)
            self.send_header("Content-Disposition", "attachment; filename=half.bin")
            self.send_header("Content-Length", "200000")
            self.end_headers()
            self.wfile.write(b"x" * 100000)
            self.wfile.flush()
            other_half.wait(60)
            self.wfile.write(b"x" * 100000)
            return
        if path.startswith("/stats"):
            time.sleep(float(path[6:]))
        if path == "/late":
            time.sleep(4)
        out = PAGES.get(path, KEEPS).encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/javascript" if path in ("/worker.js", "/writes.js", "/cached") else "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(out)))
        self.send_header("Cache-Control", "max-age=9999" if path == "/cached" else "no-store")
        if path in ("/rolls", "/clings") or "rolls=1" in (self.headers.get("cookie") or ""):
            self.send_header("Set-Cookie", "rolls=1; Max-Age=86400; HttpOnly")
        if path not in PAGES:
            self.send_header("Set-Cookie", "smokesid=secret; Max-Age=86400; HttpOnly")
        self.end_headers()
        self.wfile.write(out)


server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site)
server.daemon_threads = True
server.handle_error = lambda *a: None  # (the browser hung up)
threading.Thread(target=server.serve_forever, daemon=True).start()
W = f"http://127.0.0.1:{server.server_port}"
AWAY = "http://keeps.test"  # the same site by way of a proxy: tabs on this computer aren't kept for the next start
def requests(path): return [c for p, c in asked_for if p == path]
def found(path): return [f for p, f in said if p == path]


# ---------------------------------------------------------------- WolfLite
def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


T = tempfile.mkdtemp(prefix="wl-site-data-")
DATA = T + "/data"
MARKER = DATA + "/site-data-cleared"
for d in ("run", "cache", "home"):
    os.mkdir(f"{T}/{d}", 0o700)
messages = []


class App:
    def __init__(self, *args, wait=True):
        self.port = free_port()
        env = {k: v for k, v in os.environ.items() if k not in ("WOLFLITE_PORT", "WOLFLITE_HIDDEN")}
        env |= {"WOLFLITE_DATA_DIR": DATA, "HOME": T + "/home", "XDG_RUNTIME_DIR": T + "/run", "XDG_CACHE_HOME": T + "/cache", "http_proxy": W, "no_proxy": "127.0.0.1", "WOLFLITE_TEST_HTTP": str(self.port),
                "WEBKIT_DISABLE_SANDBOX_THISISSAFE": "1", "WEBKIT_DISABLE_DMABUF_RENDERER": "1", "LIBGL_ALWAYS_SOFTWARE": "1", "GDK_BACKEND": "x11"}
        messages.append(f"{T}/log{len(messages)}")
        self.log = messages[-1]
        start = lambda: subprocess.Popen([BIN, *args], env=env, stdout=open(self.log, "w"), stderr=subprocess.STDOUT)
        self.p = start()
        for _ in range(24 if wait and not args else 0):
            if until(lambda: self.tabs() or self.p.poll() is not None, 60) and self.p.poll() != 0:
                break
            # An earlier WolfLite of someone else has port 8090, and it handed over to that one.
            time.sleep(5)
            self.p = start()
        if "--private-window" in args:  # (takes any port, and says which)
            m = until(lambda: re.search(r"FOR TESTS.*127\.0\.0\.1:(\d+)", self.said()), 30)
            self.port = int(m[1]) if m else 0
        if wait:
            check("WolfLite starts", until(self.tabs, 60), self.said())
            time.sleep(1.5)  # (the window's first layout)

    def said(self): return open(self.log).read()

    def api(self, path, patience=15):
        try:
            return json.load(direct.open(f"http://127.0.0.1:{self.port}{path}", timeout=patience))
        except Exception:
            return {}

    def tabs(self): return self.api("/api/tabs").get("tabs", [])
    def tab(self, i): return next((t for t in self.tabs() if t["id"] == i), {})
    def open(self, url): return self.api("/api/tabs/new?url=" + quote(url, safe="")).get("tab_id")
    def clear(self): return self.api("/api/site-data/clear", 60)

    def visit(self, path, at=W):
        """In a new tab, until all is stored."""
        n = len(found(path))
        i = self.open(at + path)
        check(f"{path} is loaded", until(lambda: len(found(path)) > n, 30), said[-3:])
        return i

    def end(self):
        self.api("/api/window/close")
        try:
            self.p.wait(15)
        except subprocess.TimeoutExpired:
            pass
        return self.p.returncode


def x(*a): return subprocess.run(["xdotool", *map(str, a)], capture_output=True, text=True).stdout.split()


def shot(name):
    if SHOTS:
        subprocess.run(["import", "-window", "root", f"{SHOTS}/smoke-site-data-{name}.png"])


def on_disk():
    """Does the engine's cookie file know the site?"""
    try:
        return "smokesid" in open(DATA + "/webview/cookies", errors="replace").read()
    except OSError:
        return False


def colours_of_the_toolbar():
    """Hardly any if it is empty."""
    r = subprocess.run("import -window root -crop 1280x80+0+0 +repage -format %k info:", shell=True, capture_output=True, text=True)
    return int(r.stdout or 0)


def files():
    """All that is on the disk."""
    all = [os.path.join(d, f) for r in ("data", "cache", "home") for d, _, fs in os.walk(f"{T}/{r}") for f in fs]
    return {f: os.stat(f).st_mtime for f in all}


def in_settings(a, tabs, *keys):
    """Goes to a control of Settings with the keyboard. (To click it would depend on the fonts.)"""
    i = a.open(OWN + "/settings#site-data")  # (Tab goes on from there, whatever comes before it)
    until(lambda: a.tab(i).get("title") == "WolfLite — settings")
    time.sleep(1.5)
    x("key", "--delay", 40, *["Tab"] * tabs, *keys)
    return i


THE_BUTTON, THE_SWITCH = 1, 2
ALL = ["localStorage usual", "localStorage late", "localStorage often", "indexedDB", "caches", "worker"]
app = None
try:
    app = a = App()
    # ------------------------------------------------------------ the button
    first = a.visit("/one")
    time.sleep(1)  # (it goes on writing)
    a.api(f"/api/tabs/close?id={first}")
    until(on_disk, 30)
    one = a.visit("/one")
    check("a site knows you again: by its cookie", requests("/one")[-1] == "smokesid=secret", requests("/one"))
    check("and all it has stored", set(ALL) <= set(found("/one")[-1]), found("/one")[-1])
    check("and a file is taken from the cache", len(requests("/cached")) == 1, len(requests("/cached")))

    behind = a.visit("/behind")  # a site behind one of WolfLite's own pages
    a.api(f"/api/tabs/navigate?id={behind}&url=" + quote(OWN + "/about", safe=""))
    check("a tab goes from a site to an own page", until(lambda: a.tab(behind).get("url") == OWN + "/about"), a.tab(behind))
    slow = a.open(W + "/slow")
    until(lambda: requests("/slow"))
    opener = a.open(W + "/opener")
    until(lambda: a.tab(opener).get("title") == "opener")
    time.sleep(1)
    x("mousemove", 640, 500, "click", 1)
    check("a site opens a small window", until(lambda: beats))
    a.api("/api/bookmarks/add?url=https%3A%2F%2Fmark.invalid%2F&title=Mark")
    a.api("/api/dim/set?strength=33")
    a.api("/api/bookmarks/last?in=7")
    a.api("/api/update/later?version=99.0.0")
    a.api(f"/api/tabs/activate?id={one}")
    time.sleep(0.5)
    kept = lambda: (a.api("/api/bookmarks"), a.api("/api/dim"), a.api("/api/update").get("later"), {h["url"] for h in a.api("/api/history").get("items", [])})
    before, n = kept(), len(found("/one"))
    answers = []
    both = [threading.Thread(target=lambda: answers.append(a.clear())) for _ in range(2)]
    for t in both: t.start()
    for t in both: t.join()
    check("of two at once, one clears and the other is refused", sorted(map(str, answers)) == sorted(map(str, [{"ok": True}, {"error": "they are being cleared already"}])), answers)
    check("the site you see is loaded again", until(lambda: len(found("/one")) > n, 30), found("/one"))
    check("without a cookie", requests("/one")[-1] == "", requests("/one"))
    check("and it finds nothing from before", found("/one")[-1] == [], found("/one")[-1])
    check("nor is there anything left in the cache", len(requests("/cached")) == 2, len(requests("/cached")))
    # (it has set a new one by now)
    check("bookmarks, settings and history stay", kept() == before, (kept(), before))
    state = {t["id"]: (t["asleep"], t["url"]) for t in a.tabs()}
    check("tabs in the background wait, with their address", state.get(slow) == (True, W + "/slow") and state.get(opener) == (True, W + "/opener"), state)
    check("the one in front and own pages don't", state.get(one) == (False, W + "/one") and state.get(behind) == (False, OWN + "/about"), state)
    time.sleep(1)
    check("the small window is gone", time.time() - beats[-1] > 0.8 and not x("search", "--name", "the small window"), x("search", "--name", "the small window"))
    a.api(f"/api/tabs/activate?id={slow}")
    check("a tab that waited loads when you go to it", until(lambda: len(requests("/slow")) == 2), requests("/slow"))
    n = len(requests("/behind"))
    a.api(f"/api/tabs/activate?id={behind}")
    time.sleep(0.7)
    a.api("/api/tabs/action?action=back")
    check("back from an own page: the site is asked for anew", until(lambda: len(requests("/behind")) > n), requests("/behind"))
    n = len(a.tabs())
    x("key", "ctrl+t")
    check("the toolbar still works (Ctrl+T)", until(lambda: len(a.tabs()) == n + 1))

    a.api(f"/api/tabs/activate?id={one}")
    a.clear()
    until(lambda: found("/one")[-1] == [])
    for t in a.tabs():
        if t["url"].startswith(W):
            a.api(f"/api/tabs/close?id={t['id']}")
    check("with no site open, all is cleared", a.clear() == {"ok": True})
    check("the engine's cookie file doesn't know the site any more", until(lambda: not on_disk()))

    # ------------------------------------------------------------ what comes in late
    def rolls():
        i = a.open(W + "/rolls")
        until(lambda: a.tab(i).get("title") == "rolls")
        time.sleep(0.5)
        front = a.open(OWN + "/about")
        until(lambda: a.tab(front).get("title", "").startswith("WolfLite"))
        n = len(requests("/stats0.6"))
        return i, front, n

    def signed_out(what, i, front, n):
        sent = until(lambda: len(requests("/stats0.6")) > n)
        time.sleep(4)
        a.api(f"/api/tabs/activate?id={i}")  # (it was put to sleep, so it is asked for anew)
        until(lambda: len(requests("/rolls")) > n2)
        check(what, sent and "rolls=1" in requests("/stats0.6")[-1] and requests("/rolls")[-1] == "", (requests("/stats0.6"), requests("/rolls")))
        for t in (i, front):
            a.api(f"/api/tabs/close?id={t}")
        a.clear()

    r = rolls()
    n2 = len(requests("/rolls"))
    check("a page that sends something as it closes: cleared", a.clear() == {"ok": True})
    signed_out("the answer that comes later brings no cookie back", *r)
    i = a.open(W + "/clings")
    downloads = lambda: os.listdir(T + "/home/Downloads") if os.path.isdir(T + "/home/Downloads") else []
    check("a website starts a download by itself", until(lambda: requests("/file") and downloads()), requests("/file"))
    front = a.open(OWN + "/about")
    time.sleep(1)
    check("while something is downloaded: cleared", a.clear() == {"ok": True})
    check("it sent something as it closed", until(lambda: requests("/stats6")) and "rolls=1" in requests("/stats6")[-1], requests("/stats6"))
    check("the download was stopped, as the question says, and no half file is left", until(lambda: not downloads()), downloads())
    time.sleep(7)
    a.api(f"/api/tabs/activate?id={i}")
    check("the very late answer brings no cookie back", until(lambda: len(requests("/clings")) == 2) and requests("/clings")[-1] == "", requests("/clings"))
    for t in (i, front):
        a.api(f"/api/tabs/close?id={t}")
    other_half.set()
    a.clear()
    n = len(found("/after"))
    a.visit("/after")
    until(on_disk, 30)
    check("afterwards sites can set cookies again", on_disk())
    a.clear()

    # ------------------------------------------------------------ a worker that goes on writing
    def number(a):
        """Which one the site gave you this time, and what it found from before."""
        n = len(found("/numbers"))
        i = next((t["id"] for t in a.tabs() if t["url"] == W + "/numbers"), None)
        a.api(f"/api/tabs/activate?id={i}") if i else a.open(W + "/numbers")
        until(lambda: len(found("/numbers")) > n, 30)
        until(lambda: any(t["title"] == "writing" for t in a.tabs()))
        time.sleep(1.5)
        return found("/numbers")[-1] if len(found("/numbers")) > n else {"id": "?", "old": ["the page didn't load"]}

    number(a)
    back = []
    for _ in range(8):
        front = a.open(OWN + "/about")
        time.sleep(0.7)
        cleared = a.clear()
        time.sleep(0.3)
        back += number(a)["old"] + ([] if cleared == {"ok": True} else [cleared])
        a.api(f"/api/tabs/close?id={front}")
    check("a worker that writes while it is cleared leaves nothing (8 times)", not back, back)
    for t in a.tabs():
        if t["url"] == W + "/numbers":
            a.api(f"/api/tabs/close?id={t['id']}")
    a.clear()

    # ------------------------------------------------------------ an engine that takes too long
    i = a.open(W + "/late")
    until(lambda: found("/late"))
    engine = int(subprocess.run(["pgrep", "-P", str(a.p.pid), "WebKitNetwork"], capture_output=True, text=True).stdout.split()[0])
    os.kill(engine, signal.SIGSTOP)
    try:
        cleared = a.clear()
    finally:
        os.kill(engine, signal.SIGCONT)
    check("if the engine doesn't answer, it says so", cleared == {"error": "it took too long"}, cleared)
    check("then the page you see loads again, to its end", until(lambda: len(found("/late")) == 2) and len(requests("/late")) == 2, (found("/late"), requests("/late")))
    a.visit("/after-that")
    check("and sites can set cookies", until(on_disk, 30))
    a.api(f"/api/tabs/close?id={i}")
    check("the next time it works", a.clear() == {"ok": True})

    # (Nobody can take that from the engine: see 8c in docs/HANDOFF.md.)
    page = direct.open(f"http://127.0.0.1:{a.port}/settings", timeout=15).read().decode()
    check("Settings says what stays signed in, before and after", page.count("Sites that asked for your password in a small box of the browser stay signed in until WolfLite closes") == 2)

    # ------------------------------------------------------------ with the keyboard, in Settings
    a.visit("/typed")
    in_settings(a, THE_BUTTON, "space")
    time.sleep(1)
    shot("question")
    x("key", "Return")
    check("the button in Settings asks, and then clears", until(lambda: next(t["asleep"] for t in a.tabs() if t["url"] == W + "/typed")), a.tabs())
    time.sleep(1.5)
    shot("settings")
    in_settings(a, THE_SWITCH, "space")
    check("the switch in Settings is saved", until(lambda: a.api("/api/site-data").get("on_close") is True and json.load(open(DATA + "/settings.json"))["clear_on_close"]), a.api("/api/site-data"))
    a.open(OWN + "/history")
    time.sleep(1.5)
    shot("history")

    # ------------------------------------------------------------ when it closes
    def ends(what, clean):
        code, said = app.end(), app.said()
        check(f"{what}: it ends", code == 0, code)
        check(f"{what}: " + ("cleared, and noted as clean" if clean else "nothing is cleared"), os.path.exists(MARKER) == clean and "were not cleared" not in said and on_disk() != clean, (os.path.exists(MARKER), said[-300:]))

    a.api("/api/tabs/setting/set?restore=1")
    a.visit("/closing", AWAY)
    waiting = a.open(AWAY + "/slow?2")
    until(lambda: len(requests("/slow")) > 2)
    a.api(f"/api/tabs/activate?id={next(t['id'] for t in a.tabs() if t['url'] == AWAY + '/closing')}")
    check("the cookie is on the disk", until(on_disk, 30))
    i = a.open(AWAY + "/rolls")
    until(lambda: a.tab(i).get("title") == "rolls")
    a.api(f"/api/tabs/activate?id={next(t['id'] for t in a.tabs() if t['url'] == AWAY + '/closing')}")
    time.sleep(0.5)
    ends("closing with the switch on", True)
    check("nothing that a page sent at the end is there", "rolls" not in open(DATA + "/webview/cookies", errors="replace").read())
    n = len(found("/closing"))
    app = a = App()
    check("tabs from last time come back", until(lambda: len(found("/closing")) > n, 30), a.tabs())
    check("also one that was still loading", any(t["url"] == AWAY + "/slow?2" for t in a.tabs()), a.tabs())
    check("signed out", requests("/closing")[-1] == "" and found("/closing")[-1] == [], (requests("/closing"), found("/closing")[-1]))
    check("and it isn't clean any more", not os.path.exists(MARKER))

    check("the cookie is on the disk", until(on_disk, 30))
    i = a.open(W + "/fill")
    check("thousands of files are stored", until(lambda: a.tab(i).get("title") == "filled", 120))
    a.api(f"/api/tabs/close?id={i}")
    a.api(f"/api/tabs/activate?id={next(t['id'] for t in a.tabs() if t['url'] == AWAY + '/closing')}")
    time.sleep(2)
    a.p.kill()
    a.p.wait()
    check("killed: nothing says that it is clean", not os.path.exists(MARKER) and on_disk())
    time.sleep(1)
    n = len(found("/closing"))
    app = a = App()
    # (if it were empty, WolfLite would find out only after about 7 s)
    check("the toolbar is there soon, though the start had to clear", until(lambda: colours_of_the_toolbar() > 50, 3) and "toolbar was gone" not in a.said(), (colours_of_the_toolbar(), a.said()))
    check("the next start clears before a site loads", until(lambda: len(found("/closing")) > n, 30) and requests("/closing")[-1] == "" and found("/closing")[-1] == [], (requests("/closing"), found("/closing")[-1]))
    check("without a complaint", a.api("/api/site-data").get("failed", "?") is None and "were not cleared" not in a.said(), a.said())

    # The same worker, as WolfLite closes.
    number(a)
    back = []
    for _ in range(6):
        code, clean = a.end(), os.path.exists(MARKER)
        app = a = App()
        for t in a.tabs():
            if t["url"] == W + "/numbers":
                a.api(f"/api/tabs/close?id={t['id']}")
        back += number(a)["old"] + ([] if (code, clean) == (0, True) else [(code, clean)])
    check("closing: a worker that goes on writing leaves nothing (6 times)", not back, back)

    # Started once more while it is still clearing.
    a.api("/api/window/close")
    app = second = App(wait=False)
    check("a second start right after closing waits, and runs", until(second.tabs, 40) and second.p.poll() is None, second.said())
    check("while the first has ended", a.p.wait(15) == 0)
    a = second
    until(lambda: a.tabs())
    time.sleep(2)

    a.api("/api/site-data/set?on_close=0")
    a.visit("/stays", AWAY)
    check("the cookie is on the disk", until(on_disk, 30))
    ends("closing with the switch off", False)
    n = len(requests("/stays"))
    app = a = App()
    check("and the site knows you", until(lambda: len(requests("/stays")) > n, 30) and "smokesid=secret" in requests("/stays")[-1], requests("/stays"))
    a.api("/api/site-data/set?on_close=1")
    a.api("/api/tabs/setting/set?restore=0")
    ends("closing with the switch on again", True)

    # ------------------------------------------------------------ a private window
    app = a = App("--private-window")
    d = a.api("/api/site-data")
    check("a private window has nothing to clear, and says so", d.get("supported") is False and d.get("on_close") is False and "private window" in (d.get("why") or ""), d)
    check("there it is refused", all(a.api("/api/site-data/" + p).get("error") == d.get("why") for p in ("clear", "set?on_close=0")))
    a.open(OWN + "/settings#site-data")
    time.sleep(2.5)
    shot("private")
    os.remove(MARKER)
    before = files()
    a.visit("/secret")
    time.sleep(1)
    check("and closing it", a.end() == 0)
    left = until(lambda: not [f for f in os.listdir(T + "/run") if f.startswith("wolflite-private")], 15)
    changed = [f.replace(T, "") for f, t in files().items() if before.get(f) != t]
    check("it leaves nothing behind, also no cached files", left and not changed, (os.listdir(T + "/run"), changed))
    check("notes nothing", not os.path.exists(MARKER) and json.load(open(DATA + "/settings.json"))["clear_on_close"] is True)

    bad = [l for m in messages for l in open(m) if "CRITICAL" in l or "panicked" in l]
    check("no complaints from the engine", not bad, bad[:3])
finally:
    if app and app.p.poll() is None:
        if fails:
            shot("failed")
        app.p.kill()
        app.p.wait()
    if fails:
        for m in messages:
            print(f"--- {os.path.basename(m)}:\n" + open(m).read()[-1500:])
    shutil.rmtree(T, ignore_errors=True)
print("SITE DATA TEST OK" if not fails else f"SITE DATA TEST FAILED ({fails})")
sys.exit(1 if fails else 0)
