#!/usr/bin/env python3
"""Headless test of add-ons in the real program, with a small one of our own (test-addon/): its
background, its scripts in websites and frames, its window, what it keeps, and what it and websites
must not get at.

Run under `xvfb-run -a -s "-screen 0 1440x900x24" dbus-run-session --`, like smoke.sh:
    smoke-addons.py <path-to-wolf-shell> [<folder for screenshots>]
Needs xdotool and ImageMagick. Uses throwaway data folders."""
import http.server, json, os, shutil, socket, stat, subprocess, sys, tempfile, threading, time
from urllib.parse import quote, urlsplit
from urllib.request import ProxyHandler, build_opener

BIN = os.path.abspath(sys.argv[1])
SHOTS = os.path.abspath(sys.argv[2]) if len(sys.argv) > 2 else None
HERE = os.path.dirname(os.path.abspath(__file__))
ID = "6f0e0d4c-1111-4222-8333-444455556666"
direct = build_opener(ProxyHandler({}))
fails = 0


def check(what, ok, more=""):
    global fails
    fails += not ok
    print(("PASS: " if ok else "FAIL: ") + what + ("" if ok or more == "" else f"  ({more})"), flush=True)
    return ok


def until(f, seconds=15):
    end = time.time() + seconds
    while not (r := f()) and time.time() < end:
        time.sleep(0.1)
    return r


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


told = []  # what the add-on and the websites said


def said(what, seconds=15):
    r = until(lambda: [t for t in told if t["what"] == what], seconds)
    return r[-1]["v"] if r else None


SPY = """<script>
  window.secret = 'the page';
  const tell = (what, v) => navigator.sendBeacon('/told', JSON.stringify({ what: 'page ' + what + ' ' + location.pathname, v }));
  const load = (tag, src) => new Promise((f) => { const e = document.createElement(tag); e.onload = () => f(true); e.onerror = () => f(false); e.src = src; document.body.append(e); });
  const base = 'moz-extension://ADDON/', lines = Object.getOwnPropertyNames(window).filter((n) => /wl|addon/i.test(n) && n !== 'wlAsked');
  addEventListener('message', (e) => tell('message', [e.origin, e.data]));
  (async () => {
    const h = (window.webkit || {}).messageHandlers || {}, line = {};
    for (const n of ['wlAddonCADDONHEX', 'wlAddonPADDONHEX']) { try { line[n] = String(await h[n].postMessage(JSON.stringify({ t: 'hello', href: location.href, place: [], top: '' }))); } catch (e) { line[n] = 'none'; } }
    const get = async (p) => { try { return (await fetch(base + p)).status; } catch (e) { return 'no'; } };
    tell('spy', { browser: typeof browser, chrome: typeof chrome, line, fromMain: window.fromMain, lent: await load('img', base + 'lent.svg'), kept: await load('img', base + 'kept.svg'), manifest: await get('manifest.json'), background: await get('_generated_background_page.html') });
    if (location.pathname === '/one') for (const p of ['kept', 'popup', 'lent']) load('iframe', base + p + '.html');
  })();
</script>""".replace("ADDONHEX", ID.replace("-", "")).replace("ADDON", ID)


class Site(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *a): pass

    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("content-length") or 0)).decode()
        if self.path == "/told":
            told.append(json.loads(body))
        self.answer()

    def do_GET(self): self.answer()

    def answer(self):
        path = urlsplit(self.path).path
        frames = f'<iframe src="{OTHER}/inner" width=300 height=150></iframe>' if path in ("/one", "/strict") else ""
        out = (b"some data" if path == "/data" else f"<!doctype html><title>{path}</title><h1>{path}</h1>{frames}{SPY}".encode())
        rules = f"default-src 'none'; frame-src {OTHER}; connect-src 'self'; script-src 'nonce-x'; style-src 'none'" if path == "/strict" else None
        try:
            self.send_response(200)
            for k, v in {"Content-Type": "text/html; charset=utf-8", "Content-Length": str(len(out)), "Cache-Control": "no-store", "X-Answer": "42", **({"Content-Security-Policy": rules} if rules else {})}.items():
                self.send_header(k, v)
            self.end_headers()
            self.wfile.write(out)
        except OSError:
            self.close_connection = True


def site(host):
    s = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site)
    s.daemon_threads, s.handle_error = True, lambda *a: None
    threading.Thread(target=s.serve_forever, daemon=True).start()
    return f"http://{host}:{s.server_port}"


SITE, OTHER, FOREIGN = site("localhost"), site("localhost"), site("127.0.0.1")


class LiteWolf:
    def __init__(self, on=True):
        self.dir = tempfile.mkdtemp(prefix="wl-addons-")
        for d in ("run", "data/addons", "home", "scripts"):
            os.makedirs(f"{self.dir}/{d}", 0o700)
        self.data = self.dir + "/data"
        if on is not None:
            json.dump({"try_addons": on}, open(self.data + "/settings.json", "w"))
        shutil.copytree(HERE + "/test-addon", self.data + "/addons/test")
        json.dump([{"key": "test", "from": "firefox:test", "guid": "", "on": True, "engine_id": ID, "name": "Test add-on", "version": "1.0", "popup": "popup.html"}], open(self.data + "/addons.json", "w"))
        os.makedirs(f"{self.data}/addon-data/{ID}")
        json.dump({"server": SITE, "other": FOREIGN}, open(f"{self.data}/addon-data/{ID}/local.json", "w"))
        self.log = open(self.dir + "/log", "w+")
        self.start()

    def start(self):
        env = {k: v for k, v in os.environ.items() if k not in ("WOLFLITE_HIDDEN", "http_proxy", "https_proxy", "HTTP_PROXY", "HTTPS_PROXY")}
        self.port = free_port()
        env |= {"WOLFLITE_PORT": str(free_port()), "WOLFLITE_TEST_HTTP": str(self.port), "WOLFLITE_DATA_DIR": self.data, "XDG_RUNTIME_DIR": self.dir + "/run", "HOME": self.dir + "/home", "XDG_CONFIG_HOME": self.dir + "/home/.config", "WOLFLITE_TEST_SCRIPT": self.dir + "/scripts",
                "WEBKIT_DISABLE_SANDBOX_THISISSAFE": "1", "WEBKIT_DISABLE_DMABUF_RENDERER": "1", "LIBGL_ALWAYS_SOFTWARE": "1", "GDK_BACKEND": "x11", "NO_AT_BRIDGE": "1"}
        self.app = subprocess.Popen([BIN], env=env, stdout=self.log, stderr=subprocess.STDOUT)
        if not until(lambda: self.api("/api/tabs").get("tabs"), 60):
            raise SystemExit("LiteWolf does not start:\n" + self.said())

    def said(self): return open(self.dir + "/log", errors="replace").read()

    def api(self, path):
        try:
            return json.load(direct.open(f"http://127.0.0.1:{self.port}{path}", timeout=8))
        except Exception:
            return {}

    def go(self, url): return self.api("/api/tabs/new?url=" + quote(url, safe="")).get("tab_id")

    def shot(self, name):
        if SHOTS:
            subprocess.run(["import", "-window", "root", f"{SHOTS}/{name}.png"], timeout=30)

    def run(self, kind, js):
        """In the toolbar ("chrome") or in one of LiteWolf's own pages ("tab")."""
        self.n = getattr(self, "n", 0) + 1
        at = f"{self.dir}/scripts/{self.n}"
        open(at + ".new", "w").write(js)
        os.rename(at + ".new", f"{at}.{kind}")
        return open(at + ".answer").read() if until(lambda: os.path.exists(at + ".answer"), 8) else "no answer"

    def click(self, kind, what):
        """With the mouse, on this element."""
        r = self.run(kind, f"const r = document.querySelector({json.dumps(what)}).getBoundingClientRect(); return JSON.stringify([r.x + r.width / 2, r.y + r.height / 2])")
        top = 0 if kind == "chrome" else int(self.run("chrome", "return chromeH()"))
        x, y = json.loads(r)
        subprocess.run(["xdotool", "mousemove", str(int(x)), str(int(y + top)), "sleep", "0.3", "click", "1"])

    def stop(self):
        self.app.terminate()
        try:
            self.app.wait(15)
        except subprocess.TimeoutExpired:
            self.app.kill()
            self.app.wait()


def main():
    print("---- the background")
    w = LiteWolf()
    try:
        check("it is told that it was added", said("installed", 40) == "install", w.said()[-2000:])
        b = said("background") or {}
        base = f"moz-extension://{ID}"
        check("it has an origin of its own, and is its own background page", b.get("origin") == base and b.get("url") == base and b.get("same") is True, b)
        check("encryption and WebAssembly work, eval doesn't", b.get("secure") and b.get("subtle") and b.get("wasm") is True and "error" in str(b.get("eval")), b)
        check("it has a database and workers", [b.get("db"), b.get("worker")] == ["there", "worked object"], b)
        check("a site it has permission for answers it without having to agree", b.get("allowed") == ["42", "some data"], b.get("allowed"))
        check("another site doesn't", "error" in str(b.get("refused")), b.get("refused"))
        check("it can't read LiteWolf's pages or files, or open them", all("error" in str(b.get(k)) for k in ("own", "file", "opens", "opensFile")), b)
        check("it isn't told the address of LiteWolf's own pages", b.get("tabs") == [None], b.get("tabs"))
        check("its alarm goes off", said("alarm") == "soon")

        print("---- in a website")
        tab = w.go(SITE + "/one")
        c, spy = said("content /one", 20) or {}, said("page spy /one") or {}
        s = c.get("sender") or {}
        check("its script runs in a world of its own", c.get("chrome") is True and c.get("first") is True, c)
        check("it has only what is for scripts in websites", c.get("has") == "extension,i18n,runtime,storage" and c.get("session") == "none", c.get("has"))
        check("its background knows who is asking", s.get("url") == SITE + "/one" and s.get("frameId") == 0 and s.get("id") == ID and (s.get("tab") or {}).get("id") == tab, s)
        check("answers come: later, as a promise, or not at all", c.get("later") == {"later": True} and c.get("promise") == {"promised": 0} and c.get("nothing") is None, c)
        check("a port works both ways", (c.get("echo") or {}).get("echo") == {"n": 1} and c["echo"]["from"] == SITE + "/one", c.get("echo"))
        t = c.get("tab") or {}
        frames = t.get("frames") or []
        check("the background talks back to it", (t.get("back") or {}) == {"heard": 1, "at": "/one", "from": f"{base}/_generated_background_page.html"}, t.get("back"))
        check("the frame in the page is known, and whose it is", sorted((f["url"], f["parentFrameId"]) for f in frames if f["url"].startswith("http")) == sorted([(SITE + "/one", -1), (OTHER + "/inner", 0)]), frames)
        inner = (said("content /inner") or {}).get("sender") or {}
        check("... and it says so itself", inner.get("url") == OTHER + "/inner" and inner.get("frameId", 0) > 0 and (inner.get("tab") or {}).get("url") == SITE + "/one", inner)
        check("a script can be put into the page's own world", t.get("main") == ["the page", 7, "undefined"], t.get("main"))
        check("... into its own world", t.get("alone") == [True, "object"], t.get("alone"))
        check("... into frames, and into their own world", t.get("inFrames") == ["/inner", "/one"] and t.get("mainFrames") == ["the page", "the page"], [t.get("inFrames"), t.get("mainFrames")])
        check("and a style", t.get("css") == "rgb(1, 2, 3)", t.get("css"))
        check("it hears that the page came", said("completed") == [SITE + "/one", 200], said("completed"))

        print("---- what the website gets")
        check("nothing of browser.*, and no line to LiteWolf", [spy.get("browser"), spy.get("chrome")] == ["undefined", "undefined"] and all(v == "none" for v in (spy.get("line") or {"": ""}).values()), spy)
        check("the script that is meant for its world runs there, without any of that", spy.get("fromMain") == ["undefined", "/one"], spy.get("fromMain"))
        check("the files the add-on lends, and no others", [spy.get(k) for k in ("lent", "kept", "manifest", "background")] == [True, False, "no", "no"], spy)
        m = until(lambda: [x["v"] for x in told if x["what"] == "page message /one"]) or []
        check("a page of the add-on that it lends works in a frame", len(m) == 1 and m[0][0] == base and m[0][1].get("lent", [])[:3] == [base + "/lent.html", True, True], m)
        time.sleep(1)
        check("its other pages don't come up in a frame", not any("kept" in json.dumps(t) for t in told if t["what"].startswith("page message")) and not any(t["what"] == "popup" for t in told))

        print("---- a page with strict rules, and one the add-on has nothing to do with")
        told.clear()
        w.go(SITE + "/strict")
        t = (said("content /strict", 20) or {}).get("tab") or {}
        check("scripts and styles get in all the same", t.get("alone") == [True, "object"] and t.get("css") == "rgb(1, 2, 3)" and isinstance(t.get("main"), list) and t.get("main")[1:] == [7, "undefined"], t)
        check("also into frames", t.get("inFrames") == ["/inner", "/strict"], t)
        w.go(FOREIGN + "/plain")
        check("no script of it runs there", (said("page spy /plain") or {}).get("fromMain", "-") in ("-", None) and said("content /plain", 2) is None, said("page spy /plain", 1))
        check("... and none of its files are there", (said("page spy /plain") or {}).get("lent") is False)

        print("---- its window")
        told.clear()
        w.go(SITE + "/plain?leave")
        said("content /plain", 20)
        check("the script's port can be closed", said("port gone") == "p0", said("port gone", 1))
        print("   ", w.api("/api/addons/open?key=test&right=1000"))
        p = said("popup", 20) or {}
        check("it knows the tab in front, and that it isn't one itself", p.get("front") == SITE + "/plain?leave" and p.get("current") is None, p)
        check("it talks to the background and shares what is kept", p.get("promise") == {"later": True} and p.get("session") == {"s": 1} and (p.get("sender") or {}).get("url") == base + "/popup.html" and "tab" not in (p.get("sender") or {"tab": 1}), p)
        time.sleep(1.5)
        w.shot("test-addon-window")
        # (its right edge is at 1000, the toolbar is 84 high)
        mouse = lambda x, y: subprocess.run(["xdotool", "mousemove", str(x), str(y), "sleep", "0.3", "click", "1"])
        mouse(787, 192)
        check("its button can be clicked, and it can copy something", said("clicked") == "copied", said("clicked", 1))
        mouse(300, 500)
        time.sleep(1)
        told.clear()
        mouse(787, 192)
        check("a click elsewhere closes it", said("clicked", 2) is None)

        print("---- its background ends by itself")
        told.clear()
        kids = subprocess.run(["ps", "-o", "pid=,lstart=,args=", "--ppid", str(w.app.pid)], capture_output=True, text=True).stdout
        pages = [int(l.split()[0]) for l in kids.splitlines() if "WebKitWebProcess" in l]
        # (which of them it is isn't said: it is the one after the toolbar and the first tab)
        for pid in pages[2:]:
            os.kill(pid, 9)
        check("it is started again", (said("background", 20) or {}).get("count") == 2, told)

        print("---- what it keeps")
        time.sleep(1)  # (it is written down a moment later)
        w.stop()
        f = f"{w.data}/addon-data/{ID}/local.json"
        check("is there after a restart, in a file that only you can read", json.load(open(f)).get("runs") == 2 and stat.S_IMODE(os.stat(f).st_mode) == 0o600, oct(os.stat(f).st_mode))
        told.clear()
        w.start()
        check("it starts again, and isn't told that it was added", said("startup", 40) is True and (said("background") or {}).get("count") == 3 and not any(t["what"] == "installed" for t in told), told)
    finally:
        w.stop()
        if fails:
            print(w.said()[-6000:])
        shutil.rmtree(w.dir, ignore_errors=True)

    print("---- as long as it isn't switched on")
    told.clear()
    w = LiteWolf(on=None)
    try:
        w.go(SITE + "/one")
        spy = said("page spy /one", 20) or {}
        time.sleep(3)
        check("no add-on runs", spy.get("lent") is False and spy.get("fromMain") is None and not any(t["what"] in ("background", "installed") or t["what"].startswith("content") for t in told), told)
        check("the Add-ons page says it isn't there", w.api("/api/addons").get("supported") is False and w.api("/api/addons").get("try") is False, w.api("/api/addons"))

        print("---- switched on")
        w.go("https://a-tab.invalid/")  # (one on this computer isn't remembered)
        menu = lambda: w.run("chrome", "return document.getElementById('shelf').innerText")
        w.click("chrome", "#extbtn")
        check("the menu of the add-ons says that they are switched off", until(lambda: "Switched off" in menu() and "Switch them on" in menu(), 5), menu())
        w.shot("2-menu-switched-off")
        w.click("chrome", "#getaddons")
        says = lambda: w.run("tab", "return location.pathname + document.body.innerText")
        until(lambda: says().startswith("/addons") and w.run("tab", "return String(document.getElementById('try').hidden)") == "false")
        check("... and leads to their page", says().startswith("/addons") and "has to start again" not in says(), says())
        w.click("tab", "#try .slider")
        check("once they are on, it says that LiteWolf has to start again", until(lambda: "LiteWolf has to start again for that" in says(), 5), says())
        w.shot("2-start-again")
        w.click("chrome", "#extbtn")
        check("... and so does the menu", until(lambda: "start again" in menu(), 5), menu())
        w.click("chrome", "#extbtn")
        told.clear()
        w.click("tab", "#again-now")
        w.app.wait(30)
        again = until(lambda: w.api("/api/addons").get("supported"), 40)
        now = lambda: [(t["url"], t["active"]) for t in w.api("/api/tabs").get("tabs", [])]
        check("it starts again with its tabs, and the Add-ons page in front", again and any(u == "https://a-tab.invalid/" for u, _ in now()) and [u for u, a in now() if a] == ["wolf://localhost/addons"], now())
        check("... and add-ons run", said("background", 40) is not None, told)
        check("... and can be added there", until(lambda: "Yours" in says() and "has to start again" not in says(), 15), says())
        time.sleep(1)
        w.shot("2-after-the-start")
        w.api("/api/window/close")
        check("... and it closes as always", until(lambda: not w.api("/api/tabs"), 15))
    finally:
        w.stop()
        shutil.rmtree(w.dir, ignore_errors=True)
    print("FAILED" if fails else "ALL PASSED", fails or "")
    sys.exit(bool(fails))


main()
