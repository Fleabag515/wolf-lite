#!/usr/bin/env python3
"""What WolfLite does when its internal API and its own pages are given nonsense: bad, missing and huge
parameters, broken HTTP, damaged and hostile files, HTML in every name, hundreds of tabs and waiters.

    smoke-fail-api-robustness.py <path-to-wolf-shell> [<folder for screenshots>]
Under `xvfb-run -a -s "-screen 0 1440x900x24" dbus-run-session --` like smoke-scheme.py, or by itself: it
starts a display and a session bus if there are none. Needs xdotool, ImageMagick and Xvfb.
Each part has WolfLite started afresh, with a home and data folder of its own.
WL_TEST_PORTS=22600-22699 keeps it to those ports."""
import html, http.client, http.server, json, os, random, re, select, shutil, signal, socket, sqlite3, subprocess, sys, tempfile, threading, time
from urllib.parse import parse_qsl, quote, unquote_to_bytes, urlsplit

# ================================================================= KNOWN_FAILING
# Checks that WolfLite does not pass today. They are run and reported like the others, but do not make
# this script fail. Whoever mends one takes it off this list.
KNOWN_FAILING = {
    # On Linux wry (web_context.rs, WebViewUriLoader) lets only one new tab load at a time, and waits until that has
    # finished. A tab that is closed before, or never finishes, stops every tab after it for good.
    "tabs-closed-at-once", "tabs-keys-after", "tabs-beside-slow", "new-tab-control-character-after",
    # Bookmarks that can't be read back: folders deeper than serde_json's 128 levels
    "deep-folders", "deep-import",
    # A window that isn't there: the one used last is closed instead (window_of)
    "window-closed-twice", "window-close-unknown",
    # /api/tabs/navigate checks neither the address nor the tab
    "navigate-script", "bookmark-script-click", "navigate-bad-address", "navigate-unknown-tab", "sleeping-tab-address", "sleeping-tab-file",
    # Tabs from last time beyond 200 are dropped, and nothing says so
    "tabs-250-kept",
    # POST /api/settings replaces what isn't named by its default
    "settings-empty", "settings-partial", "settings-list", "settings-not-utf8",
    # Import: a damaged file is passed over in silence, or keeps the good one from being used
    "import-bookmarks-cut", "import-bookmarks-utf", "import-bookmarks-bom", "import-bookmarks-nested",
    "import-history-garbage", "import-history-empty", "import-history-other", "import-pipe",
    # ... and a great many: the time grows with the square of their number, and nothing else is answered meanwhile
    "import-many-toolbar",
    # Downloads: free_name counts 180 characters (a file system: 255 bytes), and cuts the ending off
    "download-japanese", "download-emoji", "download-long",
    # Addresses are kept whole, however long
    "flood-addresses-size", "flood-history-size",
    # Requests that make no sense, taken for others that do
    "last-tab-closed", "bookmark-move-nothing", "bookmark-move-nonsense", "bookmark-add-nonsense", "bookmark-highest-id",
    "bookmark-control-character", "new-tab-control-character", "switch-missing", "switch-nonsense",
    "own-page-unknown", "icon-symlink",
    # HTTP (Linux: only the tests; Windows: the port)
    "http-no-path", "http-not-utf8", "http-chunked", "http-bad-length", "http-cut-off",
}
# ===============================================================================

signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))  # (so that what was started is stopped)

BIN = os.path.abspath(sys.argv[1])
SHOTS = sys.argv[2] if len(sys.argv) > 2 else None
SOURCE = os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../rust/wl-demo/src/lib.rs")
OWN = "wolf://localhost"
NOW = int(time.time())
BEGAN = time.time()
T = tempfile.mkdtemp(prefix="wl-robust-")
passed, failed, known, mended, apps = [], [], [], [], []


def check(name, what, ok, more=""):
    ok = bool(ok)
    if ok and name in KNOWN_FAILING:
        mended.append(name)
    (passed if ok else known if name in KNOWN_FAILING else failed).append(name)
    say = "ok" if ok else "known failing" if name in KNOWN_FAILING else "FAIL"
    print(f"{say}: {name}: {what}" + ("" if ok else f"  ({str(more)[:400]})"), flush=True)


def until(f, seconds=10):
    end = time.time() + seconds
    while not (r := f()) and time.time() < end:
        time.sleep(0.1)
    return r


def stays(f, seconds):
    """Is it so all the time? (For what must not happen.)"""
    return not until(lambda: not f(), seconds)


used = set()


def free_port():
    lo, hi = map(int, os.environ.get("WL_TEST_PORTS", "0-0").split("-"))
    for p in (range(lo, hi + 1) if lo else [0] * 20):
        with socket.socket() as s:
            s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            try:
                s.bind(("127.0.0.1", p))
            except OSError:
                continue
            if (got := s.getsockname()[1]) not in used:
                used.add(got)
                return got
    raise SystemExit("no free port")


# ---------------------------------------------------------------- a website
# If this ever runs as HTML the title of the page says so, and on a page of WolfLite's own (the toolbar
# is one) a bookmark is made as well.
M = """"><img src=x onerror="document.title='PWNED';wlAsk('/api/bookmarks/add?title=PWNED&url=https://pwned.invalid/')"><script>document.title='PWNED'</script>"""
over = threading.Event()


class Site(http.server.BaseHTTPRequestHandler):
    pages = {
        "/control": f"<title>control</title><body><script>document.body.innerHTML = {json.dumps(M).replace('</', '<' + chr(92) + '/')}</script>",
        "/hostile-title": f"<title>{html.escape(M)}</title>hello",
        "/titles": "<title>t</title><script>let n = 0; setInterval(() => { document.title = 'title ' + n++ }, 0)</script>",
        "/addresses": "<title>a</title><script>let n = 0; setInterval(() => { try { if (n < 90) history.pushState(0, 0, '/x?' + 'a'.repeat(1e6) + n++) } catch (e) { document.title = 'stopped ' + e.name } }, 20)</script>",
        "/bridge": """<title>b</title><script>const say = s => webkit.messageHandlers.ipc.postMessage(s);
            for (let i = 0; i < 5000; i++) say(JSON.stringify({ i, p: '/api/youtube' }));
            for (let i = 0; i < 20; i++) say(JSON.stringify({ i, p: '/api/youtube?' + 'a'.repeat(1e6) }));
            for (const s of ['', '{', 'null', '[]', '{"i":1}', '{"i":"x","p":5}', '{"p":"/api/history/clear"}', '\\0', '\\ud800']) say(s);
            setTimeout(() => { document.title = 'all said' }, 0)</script>""",
    }

    def log_message(self, *a): pass

    def do_GET(self):
        u = urlsplit(self.path)
        q = dict(parse_qsl(u.query, keep_blank_values=True))
        color = re.fullmatch("/color/([0-9a-f]{6})", u.path)
        self.send_response(200)
        if u.path == "/download":
            self.send_header("Content-Type", "application/octet-stream")
            self.send_header("Content-Disposition", "attachment; filename*=UTF-8''" + quote(unquote_to_bytes(q["name"]), safe=""))
        else:
            self.send_header("Content-Type", "text/html; charset=utf-8")
        out = b"content" if u.path == "/download" else (f"<title>{color[1]}</title><body style='background:#{color[1]}'>" if color else self.pages.get(u.path, f"<title>site {u.path}</title>hello")).encode()
        if u.path == "/slow":  # (says that more is to come, and nothing more)
            self.send_header("Content-Length", "1000")
            self.end_headers()
            self.wfile.write(b"<title>slow</title>")
            self.wfile.flush()
            over.wait(60)
            return
        self.send_header("Content-Length", str(len(out)))
        self.end_headers()
        self.wfile.write(out)


class Server(http.server.ThreadingHTTPServer):
    daemon_threads = True
    request_queue_size = 256
    def handle_error(self, *a): pass


server = Server(("127.0.0.1", free_port()), Site)
threading.Thread(target=server.serve_forever, daemon=True).start()
W = f"http://127.0.0.1:{server.server_port}"


# ---------------------------------------------------------------- WolfLite
def put(path, what):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "wb") as f:
        f.write(what if isinstance(what, bytes) else (what if isinstance(what, str) else json.dumps(what)).encode())


class App:
    """WolfLite with folders of its own; `seed` maps files (data/..., home/...) to what is in them."""

    def __init__(self, name, seed=None, settings=None):
        self.name, self.dir = name, f"{T}/{name}"
        for d in ("data", "home/Downloads", "tmp", "run"):
            os.makedirs(f"{self.dir}/{d}", mode=0o700)
        put(self.data("settings.json"), {"update_check": False, **(settings or {})})
        for f, what in (seed or {}).items():
            put(f"{self.dir}/{f}", what)
        self.log, self.app = open(f"{self.dir}/log", "w+", errors="replace"), None
        apps.append(self)

    def data(self, f): return f"{self.dir}/data/{f}"
    def home(self, f): return f"{self.dir}/home/{f}"

    def start(self):
        self.port = free_port()
        env = {k: v for k, v in os.environ.items() if k != "WOLFLITE_HIDDEN" and not k.startswith("XDG_") and not k.lower().endswith("_proxy")}
        # (WOLFLITE_PORT: where it looks for a WolfLite of version 0.4.2 or earlier, to hand over to. Left out, that is
        # port 8090, and it would end at once if another test has one running there.)
        env |= {"WOLFLITE_PORT": str(free_port()), "WOLFLITE_DATA_DIR": f"{self.dir}/data", "HOME": f"{self.dir}/home", "TMPDIR": f"{self.dir}/tmp", "XDG_RUNTIME_DIR": f"{self.dir}/run",
                "WOLFLITE_TEST_HTTP": str(self.port), "WEBKIT_DISABLE_SANDBOX_THISISSAFE": "1", "WEBKIT_DISABLE_DMABUF_RENDERER": "1",
                "LIBGL_ALWAYS_SOFTWARE": "1", "GDK_BACKEND": "x11"}
        self.app = subprocess.Popen([BIN], env=env, stdout=self.log, stderr=subprocess.STDOUT, start_new_session=True)
        # The page in front has said its title: there is a window, and it works.
        up = until(lambda: self.app.poll() is not None or any(t["active"] and t["title"] for t in self.tabs()), 40)
        if not up or self.app.poll() is not None:
            raise RuntimeError(f"WolfLite did not start: exit code {self.app.poll()}, display {os.environ.get('DISPLAY')}, {open(self.dir + '/log').read()[-300:]!r}")
        return self

    def ask(self, path, body=None, seconds=8):
        """Status, kind and body of the answer; status 0: there was none."""
        c = http.client.HTTPConnection("127.0.0.1", self.port, timeout=seconds)
        try:
            c.request("GET" if body is None else "POST", path, body)
            r = c.getresponse()
            return r.status, r.headers.get("content-type", ""), r.read()
        except (OSError, http.client.HTTPException) as e:
            return 0, repr(e), b""
        finally:
            c.close()

    def api(self, path, body=None, seconds=8, **q):
        """The answer. {} if there is none, or it isn't JSON."""
        q = "&".join(f"{k.strip('_')}={quote(str(v), safe='')}" for k, v in q.items())
        try:
            return json.loads(self.ask(path + ("?" + q if q else ""), body, seconds)[2])
        except ValueError:
            return {}

    def tabs(self, **q): return self.api("/api/tabs", **q).get("tabs", [])
    def tab(self, i): return next(iter(self.tabs(id=i)), {})
    def titled(self, i, title, seconds=15): return until(lambda: self.tab(i).get("title") == title, seconds)
    def loaded(self, path, seconds=20):
        """Has this page of the website finished? It is in the history then. Until it has, closing its tab
        keeps those after it from loading (see KNOWN_FAILING), which would spoil whatever is checked next;
        tabs load in turn, so that all that were opened before it have finished as well."""
        return until(lambda: any(h["url"].startswith(W + path) for h in self.api("/api/history", limit=2000).get("items", [])), seconds)
    def open(self, url): return self.api("/api/tabs/new", url=url).get("tab_id")
    def shut(self, i): return self.api("/api/tabs/close", id=i)
    def tree(self): return self.api("/api/bookmarks").get("bookmarks")
    def marks(self): return [b for b in flat(self.tree() or []) if "items" not in b]
    def alive(self): return self.app.poll() is None
    def there(self, win): return self.api("/api/tabs", win=win).get("win") == win
    def pwned(self): return [t for t in self.tabs() if t["title"] == "PWNED"] + [b for b in self.marks() if b["title"] == "PWNED"]

    def status(self, key):
        """A number of the process: Threads, VmRSS (kB)."""
        try:
            return int(re.search(rf"^{key}:\s+(\d+)", open(f"/proc/{self.app.pid}/status").read(), re.M)[1])
        except (OSError, TypeError):
            return 0

    def page_processes(self):
        out = subprocess.run(["ps", "-o", "comm=", "-s", str(self.app.pid)], capture_output=True, text=True).stdout
        return out.count("WebKitWebProces")

    def healthy(self):
        """Last of each part."""
        t = time.time()
        answers = self.alive() and bool(self.tabs())
        self.log.flush()
        bad = [l.strip() for l in open(f"{self.dir}/log", errors="replace") if "CRITICAL" in l or "panicked" in l]
        check(f"{self.name}-healthy", "WolfLite still runs, answers and has nothing to complain about", answers and not bad, f"exit code {self.app.poll()}, {time.time() - t:.1f} s, {bad[:3]}")

    def close(self):
        """As its close button does."""
        self.api("/api/window/close")
        try:
            return self.app.wait(40)
        except subprocess.TimeoutExpired:
            return "did not close"

    def stop(self):
        if self.app:
            try:
                os.killpg(self.app.pid, signal.SIGKILL)  # (with the engine's processes)
            except ProcessLookupError:
                pass
            self.app.wait()
            self.app = None


def flat(tree):
    todo, out = list(tree), []
    while todo:
        b = todo.pop()
        out.append(b)
        todo += b.get("items") or []
    return out


def says(answer, word):
    """Does the answer, in a text of its own, speak of this?"""
    if isinstance(answer, dict): return any(says(v, word) for v in answer.values())
    if isinstance(answer, list): return any(says(v, word) for v in answer)
    return isinstance(answer, str) and word in answer.lower()


def x(*a): return subprocess.run(["xdotool", *map(str, a)], capture_output=True, text=True).stdout.split()
def click(px, py): x("mousemove", px, py, "click", 1)


def look(part, *how):
    return subprocess.run(["convert", "-", "-crop", part, "+repage", *how], input=subprocess.run(["import", "-window", "root", "png:-"], capture_output=True).stdout, capture_output=True).stdout


def color(): return look("1x1+640+600", "-depth", "8", "rgb:-").hex()
def varied(part): return float(look(part, "-colorspace", "Gray", "-format", "%[fx:standard_deviation]", "info:") or 0)


def shot(name):
    if SHOTS:
        subprocess.run(["import", "-window", "root", f"{SHOTS}/smoke-fail-api-robustness-{name}.png"])


# ================================================================= the parts
def requests():
    a = App("requests").start()
    # ---- settings
    form = {"exceptions": ["a.invalid", "b.invalid"], "sb_skip_categories": ["sponsor"]}
    now = lambda: {k: v for k, v in a.api("/api/settings").items() if k in form}
    post = lambda body: a.api("/api/settings", body if isinstance(body, (str, bytes)) else json.dumps(body))
    post(form)
    check("settings-saved", "settings that are right are saved", now() == form, now())
    said = post({})
    check("settings-empty", "POST {} to the settings changes nothing", now() == form, f"answer {said}, now {now()}")
    post(form)
    said = post({"exceptions": ["c.invalid"]})
    check("settings-partial", "settings that aren't named stay", now() == {**form, "exceptions": ["c.invalid"]}, f"answer {said}, now {now()}")
    post(form)
    wrong = {str(b): r for b in ("null", "5", '{"exceptions":"x"}', '{"exceptions":[1]}', '{"exceptions":', "[" * 5000) if "error" not in (r := post(b))}
    check("settings-wrong", "settings of the wrong kind are refused, and change nothing", not wrong and now() == form, f"{wrong}, now {now()}")
    said = post([])
    check("settings-list", "a list instead of settings is refused, and changes nothing", "error" in said and now() == form, f"answer {said}, now {now()}")
    post(form)
    said = post(b'{"exceptions":["\xff.invalid"]}')
    check("settings-not-utf8", "settings that aren't UTF-8 are refused, not taken for a question", "error" in said and now() == form, f"answer {said}")

    # ---- switches
    whole = lambda: a.api("/api/settings")
    before = whole()
    changed = []
    for r in ("bookmarks/bar", "suggest/setting/set", "popups/set", "start-menu/set", "theme/set", "dim/set", "update/set", "tabs/setting/set"):
        a.api("/api/" + r)
        if (is_now := whole()) != before:
            changed.append(f"{r}: {[(k, before[k], v) for k, v in is_now.items() if v != before[k]]}")
            before = is_now
    check("switch-missing", "a switch that isn't told what to be stays as it is", before and not changed, changed)
    a.api("/api/bookmarks/bar?on=1")
    before, changed = whole(), []
    for r, q in (("bookmarks/bar", "on"), ("suggest/setting/set", "on"), ("popups/set", "on"), ("start-menu/set", "on"), ("tabs/setting/set", "remember"), ("theme/set", "to")):
        a.api(f"/api/{r}?{q}=abc")
        if (is_now := whole()) != before:
            changed.append(r)
            before = is_now
    check("switch-nonsense", "nor does it change if that is nonsense", before and not changed, changed)

    # ---- bookmarks
    f = a.api("/api/bookmarks/folder", title="F").get("id")
    b = a.api("/api/bookmarks/add", title="B", url="https://b.invalid/", in_=f).get("id")
    shape = lambda: json.dumps(a.tree())
    before = shape()
    check("bookmark-made", "a bookmark in a folder", f and b and '"items": [{' in before, before)
    for name, q in {"bookmark-move-nothing": "move", "bookmark-move-nonsense": f"move?id={b}&in=abc", "bookmark-add-nonsense": "add?title=x&url=https://x.invalid/&in=abc",
                    "bookmark-remove-nonsense": "remove?id=abc", "bookmark-edit-script": f"edit?id={b}&url=javascript:1", "bookmark-add-script": "add?title=x&url=javascript:1",
                    "bookmark-folder-no-name": "folder?title=%20", "bookmark-into-itself": f"move?id={f}&in={f}"}.items():
        said, is_now = a.api("/api/bookmarks/" + q), shape()
        check(name, f"bookmarks/{q} is refused, and changes nothing", "error" in said and is_now == before, f"answer {said}, {'nothing changed' if is_now == before else 'now ' + is_now}")
        before = is_now
    said = a.api("/api/bookmarks/add?title=n&url=wolf%3A%2F%2Flocalhost%2Fabout%00x")
    check("bookmark-control-character", "a bookmark's address has no control characters in it", "error" in said and not [m for m in a.marks() if "\0" in m["url"]], said)

    # ---- addresses
    kept = a.open(W + "/kept")
    a.titled(kept, "site /kept")
    bad = {u: r for u in ("", "nonsense", "file:///etc/passwd", "https //x", "https://a b.invalid/", "https://", "javascript:1", "data:text/html,x", "chrome-extension://a/b", "about:\n", "\0")
           if "error" not in (r := a.api("/api/tabs/new", url=u))}
    check("new-tab-bad-address", "no tab for what is no address", not bad, bad)
    odd = [a.open(u) for u in ("https://[::", "https://%25", "about:x", "https://long.invalid/" + "a" * 12000)]
    check("new-tab-odd-address", "odd addresses don't harm it", stays(lambda: a.tabs(), 1.5), odd)
    bad = {}
    for u in ("", "nonsense", "file:///etc/passwd", "https //x", "\1"):
        said = a.api("/api/tabs/navigate", id=kept, url=u)
        is_now = a.tab(kept).get("url")
        if "error" not in said or is_now != W + "/kept":
            bad[u] = (said, is_now)
            a.api("/api/tabs/navigate", id=kept, url=W + "/kept")
            a.titled(kept, "site /kept")
    check("navigate-bad-address", "a tab isn't sent to what is no address, and its address stays that of its page", not bad, bad)
    bad = {q: r for q in ("id=999999&", "id=abc&", "") if "error" not in (r := a.api(f"/api/tabs/navigate?{q}url=https://x.invalid/"))}
    check("navigate-unknown-tab", "sending a tab that isn't there is an error", not bad, bad)
    about = a.open(OWN + "/about")
    ready = a.titled(about, "WolfLite — about")
    said = a.api("/api/tabs/navigate", id=about, url="javascript:void(document.title='PWNED')")
    check("navigate-script", "javascript: never runs in one of its own pages", ready and stays(lambda: a.tab(about).get("title") != "PWNED", 2), f"answer {said}, {a.tab(about)}")
    lost = a.open(OWN + "/nowhere")
    check("own-page-unknown", "an own page that doesn't exist says so in its title", until(lambda: a.tab(lost).get("title") not in ("", "New Tab", None), 2.5), a.tab(lost))

    # ---- paths
    raw = lambda path, *headers: talk(a, "\r\n".join([f"GET {path} HTTP/1.1", *(headers or ["Host: 127.0.0.1"]), "Connection: close", "", ""]).encode())
    got = {p: r[:60] for p in ("/api", "/api/", "/api/nope", "/api/tabs/", "//api/tabs", "/%61pi/tabs", "/../../etc/passwd", "/..%2f..%2fetc/passwd", "/settings/../api/tabs", "/settings.html", "/nowhere", "/api/../settings", "/settings/")
           if not (r := raw(p)).startswith(b"HTTP/1.1 404 ") or b"root:" in r}
    check("paths-unknown", "unknown paths and tricks with them: 404", not got, got)
    check("paths-foreign-host", "another host's name: 403", raw("/api/history", "Host: evil.example").startswith(b"HTTP/1.1 403 "))
    check("paths-foreign-site", "a website: 403", raw("/api/history", "Host: 127.0.0.1", "Origin: https://evil.example", "Sec-Fetch-Site: cross-site").startswith(b"HTTP/1.1 403 "))
    check("paths-known", "(and a page that is there: 200)", raw("/settings").startswith(b"HTTP/1.1 200 "))

    # ---- HTTP
    post(form)
    body = json.dumps({"exceptions": ["broken.invalid"], "sb_skip_categories": []})
    refused = {}
    for what, sent, codes in (
        ("line-too-long", b"GET /api/tabs?x=" + b"a" * 17000 + b" HTTP/1.1\r\n\r\n", (414,)),
        ("header-too-long", b"GET /api/tabs HTTP/1.1\r\nX: " + b"a" * 17000 + b"\r\n\r\n", (431,)),
        ("headers-too-many", b"GET /api/tabs HTTP/1.1\r\n" + b"X: " + b"a" * 60 + b"\r\n" + (b"X: " + b"a" * 60 + b"\r\n") * 1100 + b"\r\n", (431,)),
        ("body-too-large", b"POST /api/settings HTTP/1.1\r\nContent-Length: 99999999999\r\n\r\n", (413,)),
    ):
        r = talk(a, sent)
        if not any(r.startswith(f"HTTP/1.1 {c} ".encode()) for c in codes): refused[what] = r[:80]
    check("http-limits", "what is too long or too much is refused", not refused, refused)
    r = talk(a, b"GET\r\n\r\n")
    check("http-no-path", "a request without a path is refused", r.startswith(b"HTTP/1.1 4"), r[:80])
    r = talk(a, b"GET /api/tabs?x=\xff HTTP/1.1\r\nConnection: close\r\n\r\n")
    check("http-not-utf8", "a request that isn't UTF-8 gets an answer", r.startswith(b"HTTP/1.1 "), r[:80])
    talk(a, b"\r\nGET /api/tabs HTTP/1.1\r\n\r\n", 1)
    talk(a, b"\0\1\2\3" * 500, 1)
    r = talk(a, f"POST /api/settings HTTP/1.1\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{len(body):x}\r\n{body}\r\n0\r\n\r\n".encode())
    check("http-chunked", "a body sent in pieces is taken or refused, not passed over", re.match(rb"HTTP/1.1 4|HTTP/1.1 501", r) or now()["exceptions"] == ["broken.invalid"], r[:200])
    bad = {}
    post(form)
    for n in ("-1", "abc"):
        r = talk(a, f"POST /api/settings HTTP/1.1\r\nContent-Length: {n}\r\nConnection: close\r\n\r\n{body}".encode())
        if not r.startswith(b"HTTP/1.1 4"): bad[n] = r[:80]
    check("http-bad-length", "a length that is no number is refused", not bad, bad)
    r = talk(a, f"POST /api/settings HTTP/1.1\r\nContent-Length: {len(body) + 50}\r\n\r\n{body}".encode(), hang_up=True)
    check("http-cut-off", "a body that was cut off changes nothing", now() == form, f"{r[:80]}, now {now()}")
    methods = {m: r[:60] for m in ("HEAD", "PUT", "DELETE", "OPTIONS", "NONSENSE") if not (r := talk(a, f"{m} /api/tabs HTTP/1.1\r\nConnection: close\r\n\r\n".encode())).startswith(b"HTTP/1.1 ")}
    check("http-methods", "other methods get an answer", not methods, methods)
    check("http-after", "and it answers as before", bool(a.tabs()))

    # ---- every request there is
    source = open(SOURCE, encoding="utf8").read()
    source = source[source.index("\nfn route("):]
    source = source[:source.index("\n}\n")]
    routes = sorted({r for line in source.splitlines() if re.match(r' {8}"/api/', line) for r in re.findall(r'"(/api/[a-z/-]+)"', line.split("=>")[0])})
    check("routes-found", "the list of requests", len(routes) > 50 and "/api/tabs/split" in routes, len(routes))
    # Not these: they end the window or open others, or ask the network
    leave = {"/api/window/" + r for r in ("close", "drag", "private", "new", "start", "minimize", "maximize")} | {
        "/api/tor/get", "/api/tor/start", "/api/update/check", "/api/update/apply", "/api/addons/search", "/api/addons/prepare", "/api/suggest/web"}
    params = ["id", "win", "url", "title", "in", "before", "index", "limit", "strength", "h", "x", "y", "w", "key", "token", "tab_id", "tok", "q", "page", "seen", "on", "profile", "action"]
    values = ["", "abc", "-1", "1.5", "0", "18446744073709551615", "18446744073709551616", "1e999", "%00", "%FF%FE", "%", "%zz", "A" * 8000]
    tries = {r: [""] + ["&".join(f"{p}={v}" for p in params) if len(v) < 100 else f"url={v}&title=x" for v in values] + ["&".join(f"{p}=abc&{p}=1" for p in params if p != "win")]
             + [f"{p}={v}" for p in params for v in ("abc",)] for r in routes if r not in leave}
    wrong, n, slowest = [], 0, 0
    c = http.client.HTTPConnection("127.0.0.1", a.port, timeout=6)
    for r, qs in tries.items():
        for q in qs:
            n += 1
            t = time.time()
            try:
                c.request("GET", r + "?" + q)
                answer = c.getresponse()
                body = answer.read()
                if answer.status not in (200, 400, 403, 404) or not body: wrong.append((r, q[:60], answer.status, len(body)))
                if "json" in answer.headers.get("content-type", ""): json.loads(body)
            except Exception as e:
                wrong.append((r, q[:60], repr(e)))
                c.close()
            slowest = max(slowest, time.time() - t)
        if not a.alive() or len(wrong) > 20:
            break
    c.close()
    check("routes-nonsense", f"{n} requests with nonsense: each gets a proper answer", not wrong and a.alive(), f"slowest {slowest:.1f} s, {wrong[:4]}")

    a.healthy()
    a.stop()


def talk(a, sent, seconds=5, hang_up=False):
    """Bytes as they are; what comes back."""
    out = b""
    with socket.create_connection(("127.0.0.1", a.port), timeout=seconds) as s:
        try:
            s.sendall(sent)
            if hang_up: s.shutdown(socket.SHUT_WR)
            while part := s.recv(65536):
                out += part
                if not hang_up and b"\r\n\r\n" in out and b"Connection: close" not in sent: break
        except OSError:
            pass
    return out


def windows():
    a = App("last-tab").start()
    a.open(W + "/last")
    a.loaded("/last")
    for t in a.tabs(): a.shut(t["id"])
    check("last-tab-closed", "a window whose last tab was closed gets a new one, or closes", until(lambda: a.app.poll() is not None or a.tabs(), 3), "an empty window")
    if a.alive():
        for q in ("tabs/action?action=reload", "popups/open", "tabs/split?id=1", "tabs/action?action=back"): a.api("/api/" + q)
        i = a.open(OWN + "/about")
        check("after-last-tab", "and works", a.titled(i, "WolfLite — about"), a.tabs())
    a.stop()
    for name, what, which in (("window-closed-twice", "closing a window that has just closed leaves the others alone", None), ("window-close-unknown", "closing a window that never was closes nothing", ("999", "abc"))):
        a = App(name).start()
        if not which:
            w = a.api("/api/window/new").get("win")
            made = until(lambda: a.there(w) and any(t["title"] == "WolfLite start" for t in a.tabs(win=w)))
            a.api("/api/window/close", win=w)
            gone = until(lambda: not a.there(w))
            check("window-closes", "a second window opens and closes", made and gone and a.alive(), (w, made, gone))
            which = (w,)
        said = [a.api("/api/window/close", win=w) for w in which]
        check(name, what, stays(lambda: a.alive() and a.there(1), 3), f"answers {said}, exit code {a.app.poll()}")
        a.stop()


def at_once():
    """Tabs that are gone again before they have begun, and what is opened after that."""
    works = lambda a, n: a.titled(a.open(f"{W}/{n}"), f"site /{n}", 30 if n == "before" else 8) and (n != "before" or a.loaded("/before"))
    a = App("odd-address").start()
    first = works(a, "before")
    bad = {u: r for u in ("wolf://localhost/about\0x", "wolf://localhost/about\nx", "wolf://localhost/about\tx", "wolf://localhost/about x") if "error" not in (r := a.api("/api/tabs/new", url=u))}
    check("new-tab-control-character", "no tab for an own page with control characters or spaces in its address", first and not bad, bad)
    check("new-tab-control-character-after", "and tabs opened after that show their pages", works(a, "after"), a.tabs())
    a.healthy()
    a.stop()
    a = App("beside-slow").start()
    first = works(a, "before")
    a.open(W + "/slow")
    check("tabs-beside-slow", "a page that takes its time doesn't keep the next tab from showing its own", first and works(a, "after"), a.tabs())
    a.healthy()
    a.stop()
    a = App("closed-at-once").start()
    first, r = works(a, "before"), random.Random(7)
    for i in range(20):
        t = a.open(W + ("/slow" if i % 2 else "/gone"))
        time.sleep(r.random() * 0.1)
        a.shut(t)
    check("tabs-closed-loading", "20 tabs closed while they load: those from before are left", first and a.alive() and len(a.tabs()) == 2, a.tabs())
    check("tabs-closed-at-once", "and the next one shows its page", first and works(a, "after"), a.tabs())
    a.healthy()
    a.stop()
    a = App("keys").start()
    first = works(a, "before")
    x("key", "--delay", "80", *["ctrl+t", "ctrl+w"] * 5)
    settled = until(lambda: len(t := a.tabs()) == 2 and sum(x["active"] for x in t) == 1 and stays(lambda: len(a.tabs()) == 2, 1), 10)
    check("tabs-keys", "Ctrl+T and Ctrl+W, five times quickly: the tabs are those from before", first and settled, a.tabs())
    check("tabs-keys-after", "and the next tab shows its page", works(a, "after"), a.tabs())
    a.healthy()
    a.stop()


def damaged_pages():
    """HTML and script in everything its own pages and the toolbar show."""
    tab = lambda n, **more: {"title": M, "url": f"https://{n}.invalid/{M}", "ts": NOW, **more}
    bad_name = 'odd"><p'
    icons = {"pic": "../../secret.png", "abs": "/etc/passwd.png", "link": "l.png", "big": "big.png", "svg": "s.svg"}
    svg = "<svg xmlns='http://www.w3.org/2000/svg'><title>an svg</title><script>document.title='PWNED'</script></svg>"
    a = App("hostile", {
        "data/history.json": [{"title": "zebra " + M, "url": f"https://h{i}.invalid/{M}", "ts": NOW - i} for i in range(20)] + [{"title": "js", "url": "javascript:document.title='PWNED'", "ts": NOW}],
        "data/bookmarks.json": [{"id": 1, "title": "Settings", "url": "javascript:void(document.title='PWNED')", "ts": 1}, {"id": 2, "title": "Settings", "url": OWN + "/settings", "ts": 1}]
            + [{"id": 10 + i, "title": M, "url": f"https://b{i}.invalid/{M}", "ts": 1} for i in range(12)]
            + [{"id": 50, "title": M, "url": "", "ts": 1, "items": [{"id": 51, "title": M, "url": "https://in.invalid/" + M, "ts": 1}]}],
        "data/tabs.json": {"open": [tab("open")], "last": [tab("last")], "closed": [tab("closed"), tab("closed2")], "saved_at": NOW,
                           "watched": [{"id": "abcdefghijk", "title": M, "channel": M, "t": 60, "dur": 600, "ts": NOW}]},
        "data/addons.json": [{"key": k, "name": M, "version": M, "description": M, "asks": [M], "from": "firefox:x", "icon": i, "on": True} for k, i in icons.items()] + [{"key": "../x", "name": "x", "version": "1", "icon": "secret.png", "on": True}],
        "data/secret.png": b"SECRET", "data/x/secret.png": b"SECRET", "data/addons/pic/a": "", "data/addons/abs/a": "", "data/addons/link/a": "", "data/addons/big/big.png": b"\0" * 5_000_000, "data/addons/svg/s.svg": svg,
        "home/.config/google-chrome/Local State": {"profile": {"info_cache": {"Default": {"name": M}, "Profile 1": {"name": M}}}},
        "home/.config/google-chrome/Default/Bookmarks": chromium([(M, "https://c1.invalid/")]),
        "home/.config/google-chrome/Profile 1/Bookmarks": chromium([(M, "https://c2.invalid/")]),
        "home/.mozilla/firefox/profiles.ini": f"[Profile0]\nName={M}\nIsRelative=1\nPath={bad_name}\n[Profile1]\nName=out\nIsRelative=1\nPath=../../outside\n",
    }, {"search_suggestions": False})
    os.symlink("../../secret.png", a.data("addons/link/l.png"))
    firefox(a.home(f".mozilla/firefox/{bad_name}/places.sqlite"), [(M, "https://f1.invalid/", "toolbar")])
    firefox(a.home("outside/places.sqlite"), [("out", "https://outside.invalid/", "toolbar")])
    a.start()
    seen = lambda: a.pwned()

    i = a.open(W + "/control")
    check("html-control", "(the marker does run where HTML is let in)", a.titled(i, "PWNED"), a.tab(i))
    a.api("/api/tabs/navigate", id=i, url=W + "/harmless")
    until(lambda: not a.pwned())
    # Each of its pages, with a look at a part of it that is empty unless the hostile rows are there.
    for page, title, part in (("start", "WolfLite start", "600x240+300+570"), ("history", "WolfLite — history", "600x240+300+570"), ("bookmarks", "WolfLite — bookmarks", "600x240+300+570"),
                              ("import", "WolfLite — import", "40x16+312+486"), ("addons", "WolfLite — add-ons", "600x240+300+320")):
        i = a.open(f"{OWN}/{page}")
        until(lambda: a.tab(i).get("title") in (title, "PWNED"), 15)
        full = until(lambda: varied(part) > 0.06, 10)
        check("html-" + page, f"/{page} shows HTML in names and addresses as text", full and stays(lambda: not seen(), 1.5) and a.tab(i).get("title") == title, f"shown: {full}, {seen()}, {a.tab(i)}")
        shot(page)
    i = a.open(W + "/hostile-title")
    got = until(lambda: a.tab(i).get("title", "").startswith('"><img'), 15)
    check("html-toolbar", "the toolbar shows a page's title and the bookmarks as text", got and stays(lambda: not seen(), 1.5), (seen(), a.tab(i)))
    x("key", "ctrl+l")
    panel = lambda part: look(part, "rgb:-")
    before = panel("500x80+200+100")
    x("type", "--delay", "30", "zebra")
    found = a.api("/api/suggest?q=zebra").get("pages") and until(lambda: panel("500x80+200+100") != before, 5)
    check("html-suggestions", "and so do the address bar's suggestions", found and stays(lambda: not seen(), 2), (found, seen()))
    shot("suggestions")
    x("key", "Escape")
    i = a.open(OWN + "/start")
    ready = until(lambda: varied("600x240+300+570") > 0.06)  # (by its title one can't tell: it was made ahead of time)
    x("type", "--delay", "30", "zebra")
    found = until(lambda: varied("500x24+390+480") > 0.06, 5)
    check("html-start-suggestions", "and those on the start page", ready and found and stays(lambda: not seen(), 2), (ready, found, seen()))
    shot("start-suggestions")

    # ---- a javascript: bookmark, from a bad file, on the bar
    i = a.open(OWN + "/about")
    ready = a.titled(i, "WolfLite — about")
    until(lambda: varied("60x20+20+91") > 0.01)
    click(50, 101)
    check("bookmark-script-click", "a javascript: bookmark does not run in one of its own pages", ready and stays(lambda: not seen(), 2), seen())
    a.api("/api/bookmarks/remove?id=1")
    a.api("/api/tabs/navigate", id=i, url=OWN + "/about")
    a.titled(i, "WolfLite — about")
    works = until(lambda: click(50, 101) or until(lambda: a.tab(i).get("url") == OWN + "/settings", 2), 10)
    check("bookmark-click", "(a click at that place does open a bookmark)", works, a.tab(i))

    # ---- pictures of add-ons
    icon = lambda q: a.ask("/api/addons/icon" + q)
    leaked = {q: r[:2] for q in ("?key=pic", "?key=abs", "?key=../x", "?key=..%2Fx", "?key=..%2F..%2Fsettings.json", "?key=%2e%2e", "?key=", "?key=nope%00", "?token=../x", "?key=..&token=..", "") if (r := icon(q))[0] != 404}
    check("icon-traversal", "no picture from outside an add-on's folder", not leaked, leaked)
    check("icon-symlink", "nor by a symlink in it", icon("?key=link")[0] == 404, icon("?key=link"))
    check("icon-too-big", "nor one that is too big", icon("?key=big")[0] == 404, icon("?key=big")[:2])
    good = icon("?key=svg")
    i = a.open(OWN + "/api/addons/icon?key=svg")
    check("icon-svg", "a picture with a script in it is given out, but its script doesn't run", b"an svg" in good[2] and stays(lambda: not seen(), 2), (good, seen()))

    # ---- profiles with such names
    scan = a.api("/api/import/scan").get("sources", [])
    paths = {(s["id"], p["id"]) for s in scan for p in s["profiles"]}
    check("import-odd-names", "profiles with such names are found, those outside the browser's folder aren't", ("firefox", bad_name) in paths and len(paths) == 3, paths)
    said = [a.api("/api/import/run", id=s, profile=p, bookmarks=1) for s, p in sorted(paths)]
    check("import-odd-run", "and imported", {"https://c1.invalid/", "https://c2.invalid/", "https://f1.invalid/"} <= {m["url"] for m in a.marks()}, said)
    a.healthy()
    a.stop()


def chromium(marks):
    return {"roots": {"bookmark_bar": {"type": "folder", "children": [{"type": "url", "name": t, "url": u, "date_added": "13300000000000000"} for t, u in marks]}}}


def chrome_history(path, rows, table=True):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    if os.path.exists(path): os.remove(path)
    db = sqlite3.connect(path)
    db.execute("CREATE TABLE urls(url TEXT, title TEXT, last_visit_time INTEGER, hidden INTEGER)" if table else "CREATE TABLE other(x)")
    if table: db.executemany("INSERT INTO urls VALUES(?, 'h', 13300000000000000, 0)", [(u,) for u in rows])
    db.commit()
    db.close()


def firefox(path, marks, depth=0):
    """places.sqlite. With a depth, all are in folders in one another."""
    os.makedirs(os.path.dirname(path), exist_ok=True)
    db = sqlite3.connect(path)
    db.executescript("""CREATE TABLE moz_places(id INTEGER PRIMARY KEY, url TEXT, title TEXT, last_visit_date INTEGER);
        CREATE TABLE moz_bookmarks(id INTEGER PRIMARY KEY, type INTEGER, fk INTEGER, parent INTEGER, position INTEGER, title TEXT, dateAdded INTEGER, guid TEXT);
        INSERT INTO moz_bookmarks VALUES(1,2,NULL,0,0,'','0','root________'),(2,2,NULL,1,0,'toolbar',0,'toolbar_____');""")
    for d in range(depth): db.execute("INSERT INTO moz_bookmarks VALUES(?,2,NULL,?,0,?,0,?)", (d + 3, d + 2, f"d{d}", f"deep{d}"))
    for i, (title, url, _) in enumerate(marks):
        db.execute("INSERT INTO moz_places VALUES(?,?,?,1700000000000000)", (i + 1, url, title))
        db.execute("INSERT INTO moz_bookmarks VALUES(?,1,?,?,0,?,1700000000000000,?)", (1000 + i, i + 1, depth + 2, title, f"mark{i}"))
    db.commit()
    db.close()


def imports():
    a = App("import").start()
    dir = a.home(".config/google-chrome/Default/")
    good = lambda name, title="t": json.dumps(chromium([(title, f"https://{name}{i}.invalid/") for i in range(3)])).encode()
    nested = b'{"type":"url","name":"n","url":"https://nested0.invalid/"}'
    for i in range(200): nested = b'{"type":"folder","name":"f%d","children":[' % i + nested + b"]}"
    run = lambda **q: a.api("/api/import/run", seconds=120, **{"id": "chrome", "profile": "Default", "bookmarks": 1, "history": 1, **q})
    have = lambda name: sum(m["url"].startswith(f"https://{name}") for m in a.marks())
    visited = lambda name: any(h["url"] == f"https://{name}.invalid/" for h in a.api("/api/history").get("items", []))
    for name, what, file in (("cut", "cut off", b'{"roots":{"bookmark_bar":{"children":['), ("utf", "not quite UTF-8", good("utf", "XX").replace(b"XX", b"\xff")), ("bom", "after a byte-order mark", b"\xef\xbb\xbf" + good("bom")),
                             ("nested", "in 200 folders in one another", b'{"roots":{"bookmark_bar":{"type":"folder","children":[' + nested + b"]}}}")):
        put(dir + "Bookmarks", file)
        chrome_history(dir + "History", [f"https://visit-{name}.invalid/"])
        said = run()
        check(f"import-bookmarks-{name}", f"bookmarks that are {what}: they are imported, or it says that they can't be read; the history comes", (have(name) or says(said, "bookmark")) and visited("visit-" + name),
              f"answer {said}, bookmarks {have(name)}, history {visited('visit-' + name)}")
    for name, what in (("garbage", "garbage"), ("empty", "empty"), ("other", "another database")):
        put(dir + "Bookmarks", good(name))
        put(dir + "History", {"garbage": bytes(random.Random(1).randbytes(5000)), "empty": b"", "other": b""}[name])
        if name == "other": chrome_history(dir + "History", [], table=False)
        said = run()
        check(f"import-history-{name}", f"a history that is {what}: the bookmarks come, and it says that the history can't be read", have(name) == 3 and says(said, "history"), f"answer {said}, {have(name)} of 3 bookmarks")
    check("import-temp-files", "no copies are left behind", not os.listdir(a.dir + "/tmp"), os.listdir(a.dir + "/tmp"))
    check("import-unknown", "a browser or profile that isn't there is an error", all("error" in run(**q) for q in ({"id": "nope"}, {"profile": "../../x"}, {"profile": ""})))

    # ---- a great many
    n = 60_000
    os.remove(dir + "History")
    put(dir + "Bookmarks", {"roots": {"bookmark_bar": {"type": "folder", "children": [{"type": "folder", "name": f"folder {f}", "children": [
        {"type": "url", "name": f"b{i}", "url": f"https://many{f}-{i}.invalid/"} for i in range(n // 200)]} for f in range(200)]}}})
    done, t = [], time.time()
    th = threading.Thread(target=lambda: done.append((run(history=0), time.time() - t)), daemon=True)
    th.start()
    slowest = 0
    while th.is_alive():
        t1 = time.time()
        a.ask("/api/state", seconds=60)
        a.ask("/api/suggest?q=a", seconds=60)
        slowest = max(slowest, time.time() - t1)
        th.join(0.1)
    check("import-many", f"{n} bookmarks are imported", done[0][0].get("bookmarks_added") == n and have("many") == n, f"{done}, have {have('many')}")
    check("import-many-toolbar", "and the toolbar gets its answers meanwhile", slowest < 2, f"slowest {slowest:.1f} s of {done[0][1]:.1f}")
    print(f"  ({n} bookmarks took {done[0][1]:.1f} s, the slowest answer meanwhile {slowest:.1f} s)")
    i = a.open(OWN + "/bookmarks")
    check("import-many-page", "the page of bookmarks opens with them", a.titled(i, "WolfLite — bookmarks", 20), a.tab(i))
    a.shut(i)

    # ---- traps
    ff = a.home(".mozilla/firefox/")
    put(ff + "profiles.ini", "[Profile0]\nName=p\nIsRelative=1\nPath=p\n")
    os.makedirs(ff + "p")
    db = sqlite3.connect(ff + "p/places.sqlite")
    db.executescript("""CREATE TABLE moz_places(id INTEGER PRIMARY KEY, url TEXT, title TEXT, last_visit_date INTEGER); INSERT INTO moz_places VALUES(1,'https://endless.invalid/','e',1);
        CREATE VIEW moz_bookmarks AS WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<1000000) SELECT i AS id, 1 AS type, 1 AS fk, 0 AS parent, i AS position, 'x' AS title, 0 AS dateAdded, '' AS guid FROM n;""")
    db.close()
    t = time.time()
    scan = a.ask("/api/import/scan", seconds=60)
    check("import-endless-database", "a database that pretends to have a million bookmarks doesn't hold it up", scan[0] == 200 and time.time() - t < 8, f"{time.time() - t:.1f} s, {scan[:2]}")
    shutil.rmtree(a.home(".mozilla"))
    os.remove(dir + "Bookmarks")
    os.mkfifo(dir + "Bookmarks")
    before = a.status("Threads")
    scan = a.ask("/api/import/scan", seconds=6)
    check("import-pipe", "a pipe in place of the bookmarks doesn't hold it up", scan[0] == 200, scan)
    try:
        os.close(os.open(dir + "Bookmarks", os.O_WRONLY | os.O_NONBLOCK))  # (lets go whoever reads it)
    except OSError:
        pass
    a.healthy()
    a.stop()


def deep():
    """Folders in folders, further than a JSON reader goes, and then a restart."""
    a = App("deep").start()
    a.api("/api/bookmarks/add?title=Keep&url=https://keep.invalid/")
    within, made, refused = 0, 0, None
    for i in range(70):
        said = a.api("/api/bookmarks/folder", title=f"f{i}", in_=within)
        if "error" in said or not said.get("id"):
            refused = said
            break
        within, made = said["id"], made + 1
    closed = a.close()
    a.start()
    names = {b["title"] for b in flat(a.tree() or [])}
    files = [f for f in os.listdir(a.data("")) if f.startswith("bookmarks")]
    check("deep-folders", "bookmarks in deep folders are there after a restart (or a folder too deep is refused)", closed == 0 and made > 5 and names == {"Keep", *(f"f{i}" for i in range(made))} and (made == 70 or says(refused, "")),
          f"{made} folders made, then {refused}; closed with {closed}; {len(names)} left; files {files}")
    a.stop()
    a = App("deep-import")
    put(a.home(".mozilla/firefox/profiles.ini"), "[Profile0]\nName=p\nIsRelative=1\nPath=p\n")
    firefox(a.home(".mozilla/firefox/p/places.sqlite"), [("Deep", "https://deep.invalid/", "")], depth=90)
    a.start()
    a.api("/api/bookmarks/add?title=Keep&url=https://keep.invalid/")
    said = a.api("/api/import/run?id=firefox&profile=p&bookmarks=1")
    there = sorted(m["title"] for m in a.marks())
    closed = a.close()
    a.start()
    after = sorted(m["title"] for m in a.marks())
    check("deep-import", "and so are those that came from Firefox", closed == 0 and "Keep" in there and ("Deep" in there or "error" in said) and after == there, f"answer {said}, before {there}, after {after}")
    a.stop()


def many_tabs():
    saved = lambda n: {"open": [{"title": f"T{i}", "url": f"https://t{i}.invalid/"} for i in range(n)], "active": 0, "saved_at": NOW}
    a = App("tabs-250", {"data/tabs.json": saved(250), "data/bookmarks.json": [{"id": 2**64 - 1, "title": "Highest", "url": "https://highest.invalid/", "ts": 1}]}).start()
    ids = [a.api("/api/bookmarks/add", title=f"n{i}", url=f"https://n{i}.invalid/").get("id") for i in range(3)]
    everyone = [m["id"] for m in a.marks()]
    check("bookmark-highest-id", "new bookmarks get a number of their own, whatever is in the file", len(set(everyone)) == 4 and all(ids), everyone)
    c = a.api("/api/tabs/closed")
    n = len({t["url"] for t in c.get("last", []) + c.get("closed", [])})
    check("tabs-250-kept", "250 tabs from last time: none is lost", n == 250, f"{n} of 250 are left")
    # Nothing changes in this one: an answer after about 25 s. It is asked for at the end.
    quiet = []
    def wait_long():
        mark, end = a.api("/api/state").get("mark"), time.time() + 60
        while time.time() < end:
            t = time.time()
            now = a.api("/api/state", seen=mark, seconds=40).get("mark")
            quiet.append((round(time.time() - t, 1), now == mark))
            if now == mark: return  # (else something did change, such as the page that is made ready for the next tab)
            mark = now
    waiter = threading.Thread(target=wait_long, daemon=True)
    waiter.start()
    yield  # (the other parts go on meanwhile)
    waiter.join(100)
    check("poll-quiet", "a long poll without news is answered after about 25 s", quiet and quiet[-1][1] and 20 < quiet[-1][0] < 35, quiet)
    a.healthy()
    a.stop()


def restored_tabs():
    a = App("tabs-200", {"data/tabs.json": {"open": [{"title": f"T{i}", "url": f"https://t{i}.invalid/"} for i in range(200)], "active": 0, "saved_at": NOW}}, {"restore_tabs": True}).start()
    tabs = [t["id"] for t in a.tabs()]
    check("tabs-200", "200 tabs from last time are opened", len(tabs) == 200, len(tabs))
    a.titled(a.open(W + "/ready"), "site /ready", 30)  # (the tab in front has given up its address by now)
    put(a.home("secret.html"), "<title>SECRET FILE</title>")
    said = a.api("/api/tabs/navigate", id=tabs[150], url="file://" + a.home("secret.html"))
    a.api("/api/tabs/activate", id=tabs[150])
    check("sleeping-tab-file", "a tab that isn't loaded yet can't be made to open a file", stays(lambda: a.tab(tabs[150]).get("title") != "SECRET FILE", 3), a.tab(tabs[150]))
    check("sleeping-tab-address", "and keeps its address", a.tab(tabs[150]).get("url") == "https://t150.invalid/", f"answer {said}, {a.tab(tabs[150])}")
    slowest = 0
    for i in range(20, 60, 4):
        t = time.time()
        a.api("/api/tabs/activate", id=tabs[i])
        a.api("/api/state")
        slowest = max(slowest, time.time() - t)
    check("tabs-200-wake", "switching among them is quick", a.alive() and slowest < 3 and [t["id"] for t in a.tabs() if t["active"]] == [tabs[56]], f"slowest {slowest:.1f} s")

    # ---- the long poll
    mark = until(lambda: (m := a.api("/api/state").get("mark")) and stays(lambda: a.api("/api/state").get("mark") == m, 1.5) and m, 20)
    threads = a.status("Threads")
    def wait(n):
        out = []
        for _ in range(n):
            s = socket.create_connection(("127.0.0.1", a.port), timeout=8)
            s.sendall(f"GET /api/state?seen={mark} HTTP/1.1\r\nConnection: close\r\n\r\n".encode())
            out.append(s)
        return out
    waiting = wait(300)
    all_in = until(lambda: a.status("Threads") >= threads + 290)
    t = time.time()
    a.tabs()
    check("poll-300-others", "300 long polls: other requests are answered within 2 s", all_in and time.time() - t < 2, f"{time.time() - t:.1f} s, {a.status('Threads')} threads")
    early = len(select.select(waiting, [], [], 0)[0])
    a.api("/api/bookmarks/add?title=News&url=https://news.invalid/")
    t, left, wrong = time.time(), {s: b"" for s in waiting}, 0
    while left and time.time() - t < 15:
        for s in select.select(list(left), [], [], 0.5)[0]:
            try:
                part = s.recv(1 << 20)
            except OSError:
                part = b""
            left[s] += part
            if not part:
                wrong += not left[s].startswith(b"HTTP/1.1 200 ")
                del left[s]
                s.close()
    check("poll-300", "and all 300 hear the news within 10 s", early == 0 and not left and not wrong and time.time() - t < 10, f"{early} too early, {len(left)} without, {wrong} wrong, {time.time() - t:.1f} s")
    print(f"  (300 answers took {time.time() - t:.1f} s)")
    mark = until(lambda: (m := a.api("/api/state").get("mark")) and stays(lambda: a.api("/api/state").get("mark") == m, 1) and m, 20)
    for s in wait(300): s.close()
    a.api("/api/bookmarks/add?title=News2&url=https://news2.invalid/")
    check("poll-hung-up", "300 that hang up leave nothing behind", until(lambda: a.status("Threads") <= threads + 10, 20), f"{threads} threads before, {a.status('Threads')} after")
    check("poll-nonsense", "a mark that makes no sense is answered at once", a.api("/api/state", seen="x" * 8000, seconds=4).get("mark"))
    a.healthy()
    a.stop()


def load():
    a = App("load").start()
    # ---- downloads
    folder = a.home("Downloads")
    there = lambda: sorted(f for f in os.listdir(folder) if not f.endswith(".wkdownload"))
    def fetched(name):
        before = set(there())
        a.open(f"{W}/download?name=" + quote(quote(name, safe=""), safe=""))
        got = until(lambda: next((f for f in there() if f not in before and open(f"{folder}/{f}", "rb").read() == b"content"), None), 6)
        shot("download")
        return got
    got = fetched("plain.txt")
    check("download-plain", "a download is saved", got == "plain.txt", got)
    for name, what, sent, right in (
        ("download-japanese", "180 Japanese characters", "日" * 180 + ".txt", lambda g: g.startswith("日") and g.endswith(".txt")),
        ("download-emoji", "200 emoji", "🐺" * 200 + ".txt", lambda g: g.endswith(".txt")),
        ("download-long", "300 letters", "a" * 300 + ".txt", lambda g: g.startswith("aaa") and g.endswith(".txt")),
        ("download-html", "HTML", "<img src=x onerror=alert(1)>.txt", lambda g: g.endswith(".txt")),
        ("download-path", "a path", "../../x.txt", lambda g: "x.txt" in g),
        ("download-control", "a control character", "c\x01\nd.txt", lambda g: g.endswith("d.txt") and g.isprintable()),
        ("download-right-to-left", "a character that turns the text around, to hide the ending", "cv\u202etxt.exe", lambda g: "\u202e" not in g),
    ):
        got = fetched(sent)
        check(name, f"a name with {what}: saved under a proper name", got and right(got), f"saved as {got!r}")
    out = [f for f in os.listdir(a.dir + "/home") if "x.txt" in f] + [f for f in os.listdir(a.dir) if "x.txt" in f]
    check("download-outside", "nothing is saved outside the folder", not out, out)

    # ---- tabs that come and go
    colors = {a.open(f"{W}/color/{c}"): c for c in ("ff0000", "00ff00", "0000ff", "ffff00")}
    ready = all(a.titled(i, c) for i, c in colors.items()) and a.loaded("/color/ffff00")
    def storm(seed):
        r = random.Random(seed)
        for n in range(20):
            what = r.randrange(6)
            if what == 0:
                i = a.open(f"{W}/gone-{seed}-{n}")
                a.loaded(f"/gone-{seed}-{n}")
                a.shut(i)
            elif what == 1: a.api("/api/tabs/split", id=r.choice(list(colors)))
            elif what == 2: a.api("/api/tabs/move", id=r.choice(list(colors)), win=1, index=r.randrange(6))
            else: a.api("/api/tabs/activate", id=r.choice(list(colors)))
    threads = [threading.Thread(target=storm, args=(s,)) for s in range(5)]
    for t in threads: t.start()
    for t in threads: t.join()
    if s := [t["id"] for t in a.tabs() if t.get("split")]: a.api("/api/tabs/split", id=s[0])
    front = [t for t in a.tabs() if t["active"]]
    check("tabs-storm-list", "five at once open, close, move, split and switch: one tab is in front, all are there", ready and len(front) == 1 and set(colors) <= {t["id"] for t in a.tabs()}, a.tabs())
    want = colors.get(front[0]["id"]) if front else None
    if want is None and front:  # (the start page: go to one, so that there is something to see)
        a.api("/api/tabs/activate", id=next(iter(colors)))
        want = colors[next(iter(colors))]
    check("tabs-storm-shown", "and it is the one that is shown", until(lambda: color() == want, 5), f"in front {want}, on the screen {color()}")
    keep = a.open(W + "/color/00ffff")
    for t in a.tabs():
        if t["id"] != keep: a.shut(t["id"])
    check("tabs-gone", "the engine's processes go with their tabs", until(lambda: a.page_processes() <= 5, 12), f"{a.page_processes()} for {len(a.tabs())} tab")
    check("tabs-after", "and what is left works", a.titled(keep, "00ffff") and until(lambda: color() == "00ffff", 5), (a.tabs(), color()))

    # ---- a website that never stops
    def flood(page, seconds, begun):
        """The slowest answer, the largest one, and how much more memory it took (MB)."""
        rss, i, slow, size = a.status("VmRSS"), a.open(W + page), 0, 0
        ran = until(lambda: begun(a.tab(i)), 12)
        end = time.time() + seconds
        while time.time() < end and a.alive():
            t = time.time()
            size = max(size, len(a.ask("/api/state", seconds=20)[2]))
            slow = max(slow, time.time() - t)
            time.sleep(0.1)
        more = (a.status("VmRSS") - rss) // 1024
        a.loaded(page)
        a.shut(i)
        return ran, round(slow, 1), size, more
    ran, slow, size, more = flood("/titles", 4, lambda t: t.get("title", "").startswith("title "))
    check("flood-titles", "a page that keeps changing its title: the toolbar still gets its answers", ran and slow < 6 and a.alive(), f"ran {ran}, slowest {slow} s")
    threads = a.status("Threads")
    ran, slow, size, more = flood("/bridge", 4, lambda t: t.get("title") == "all said")
    check("flood-bridge", "5000 messages at once from a page, some of them huge or nonsense: likewise", ran and slow < 6 and a.alive() and until(lambda: a.status("Threads") <= threads + 10, 15), f"ran {ran}, slowest {slow} s, {threads} threads before, {a.status('Threads')} after")
    a.healthy()
    a.stop()
    a = App("long-addresses").start()
    ran, slow, size, more = flood("/addresses", 5, lambda t: "/x?" in t.get("url", ""))
    print(f"  (addresses of 1 MB: slowest {slow} s, state {size} bytes, {more} MB more)")
    check("flood-addresses", "a page with addresses of 1 MB: likewise", ran and slow < 6 and a.alive(), f"ran {ran}, slowest {slow} s")
    check("flood-addresses-size", "and they aren't kept in full (answers under 500 kB, less than 100 MB of memory)", ran and size < 500_000 and more < 100, f"state {size} bytes, {more} MB more")
    i = a.open(W + "/color/123456")
    check("flood-after", "afterwards all is well", a.titled(i, "123456") and until(lambda: color() == "123456", 5), (a.tab(i), color()))
    a.healthy()
    closed = a.close()
    size = os.path.getsize(a.data("history.json")) if os.path.exists(a.data("history.json")) else 0
    check("flood-closes", "it closes, and exits with 0", closed == 0, closed)
    check("flood-history-size", "the history on disk is under 5 MB", size < 5_000_000, size)


# ================================================================= all of it
helpers = []


def helper(*command):
    """A display or session bus: started, it writes where it is to the file that takes the place of FD."""
    r, w = os.pipe()
    helpers.append(subprocess.Popen([c.replace("FD", str(w)) for c in command], pass_fds=[w], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL))
    os.close(w)
    with os.fdopen(r) as f:
        if not (where := f.readline().strip()):
            raise SystemExit(f"{command[0]} did not start")
    return where


try:
    if not os.environ.get("DISPLAY"):
        os.environ["DISPLAY"] = ":" + helper("Xvfb", "-displayfd", "FD", "-screen", "0", "1440x900x24", "-noreset")
    if not os.environ.get("DBUS_SESSION_BUS_ADDRESS"):
        os.environ["DBUS_SESSION_BUS_ADDRESS"] = helper("dbus-daemon", "--session", "--nofork", "--print-address=FD")
    only = os.environ.get("WL_TEST_PARTS", "").split(",") if os.environ.get("WL_TEST_PARTS") else None

    def part(f, *a):
        """One of them failing altogether doesn't keep the others from running."""
        t = time.time()
        try:
            return f(*a)
        except Exception as e:
            at = e.__traceback__
            while at.tb_next: at = at.tb_next
            check(getattr(f, "__name__", "part") + "-ran", "the whole part was run", False, f"{type(e).__name__}: {e}, line {at.tb_lineno}")
            shot("failed")
        finally:
            print(f"  ({getattr(f, '__name__', '')}: {time.time() - t:.0f} s)", flush=True)

    todo = [f for f in (many_tabs, deep, imports, requests, windows, at_once, damaged_pages, restored_tabs, load) if not only or f.__name__ in only]
    beside = []  # (runs on in the background, idle)
    for f in todo:
        others = [a for a in apps if a not in beside]
        for a in others: a.stop()
        if f is many_tabs:
            g = f()
            part(lambda: next(g))
            beside.append(apps[-1])
        else:
            part(f)
        if beside and (f is requests or f is todo[-1]):
            part(lambda: next(g, None))
            beside.clear()
finally:
    over.set()
    for a in apps:
        if a.app and (failed or a.app.poll() not in (0, None)):
            a.log.flush()
            print(f"--- messages of {a.name}:\n" + open(f"{a.dir}/log", errors="replace").read()[-1500:])
        a.stop()
    for h in helpers:
        h.terminate()
        h.wait()
    server.shutdown()
    shutil.rmtree(T, ignore_errors=True)
for name in mended: print(f"NOTE: {name} is on the list KNOWN_FAILING and passed: take it off if it is mended")
missing = [] if only else [n for n in KNOWN_FAILING if n not in known + mended]
if missing: print(f"FAIL: known failing, but not run: {missing}")
print(f"{len(passed) + len(known) + len(failed)} checks: {len(passed)} ok, {len(known)} known failing, {len(failed)} failed, in {time.time() - BEGAN:.0f} s")
print("API ROBUSTNESS TEST OK" if not failed and not missing else "API ROBUSTNESS TEST FAILED")
sys.exit(1 if failed or missing else 0)
