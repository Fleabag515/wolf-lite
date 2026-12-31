#!/usr/bin/env python3
"""Headless test of what happens when WolfLite's processes go wrong: started ten times at once or while
another one still starts, killed, told to end by a signal, hung, without a screen, with its web engine's
processes killed, and with a private or a Tor window that ends in every way there is.

    smoke-fail-processes.py <path-to-wolf-shell> [<name of a part>...]

It starts its own screen (Xvfb), session bus and website, and each part has its own data folder, so it
needs nothing around it (and does no harm to a WolfLite that runs). Needs Xvfb, dbus-daemon, xdotool,
ImageMagick and strace. Ports: any that are free, or those in SMOKE_PORTS=from-to.

Each check makes one thing fail and says what has to be true afterwards. Those that WolfLite is known
not to pass yet are in KNOWN_FAILING: they are run and reported, but don't make the test fail. Whoever
mends one takes it off that list."""
import fcntl, hashlib, http.server, json, os, re, shutil, signal, socket, stat, subprocess, sys, tempfile, threading, time
from urllib.parse import parse_qsl, quote, urlsplit
from urllib.request import ProxyHandler, build_opener

# ============================== KNOWN_FAILING ==============================
# The name of a check: what WolfLite does today instead.
KNOWN_FAILING = {
    "page's process killed: the tab says so, or loads again": "the last picture of the page stays, and nothing works in it",
    "page's process killed: another address can be opened in the tab": "NavigateTab runs a script in the dead page; the address bar shows the new address above the old page",
    "toolbar's process killed: within 4 seconds": "noticed after 7 missed checks of 1 s; only Windows is told at once",
    "started while another starts slowly: it ends with 0": "gives up after 8 s and says 'does not answer'",
    "started while another starts slowly: its address is opened": "the same; the address is lost",
    "its socket is deleted: the next start still ends with 0": "it never listens again, and every start fails until it is closed",
    "its socket is deleted: and its address is opened": "the same",
    "the screen goes away: nothing of the private window is left after that": "on Linux nothing cleans up after a private window that did not close by itself",
    "private, killed: after the next start nothing of it is left": "the same",
    "private, killed, on the disk: after the next start no cookie of it is left": "the same, and without XDG_RUNTIME_DIR that is on the disk",
    "private: closed, no trace of the pages is on the disk": "the engine's cache of private windows is in ~/.cache/wolf-shell and stays",
    "--instead: a page opened in the old one meanwhile is not lost": "whether it has only one tab is looked at when asked, not when closed",
}
# ===========================================================================

BIN = os.path.abspath(sys.argv[1])
ONLY = sys.argv[2:]
HERE = os.path.dirname(os.path.abspath(__file__))
T = tempfile.mkdtemp(prefix="wl-proc-")
direct = build_opener(ProxyHandler({}))  # (never by way of a proxy)
BEGAN = time.time()
results = {"ok": 0, "FAIL": 0, "known failing": 0}
seen, helpers, wolves = set(), [], []


class Broken(Exception):
    """A part can't go on. That is always a failure, whatever is in KNOWN_FAILING."""


def report(kind, what, more=""):
    results[kind] += 1
    more = " ".join(str(more).split())
    more = more if len(more) < 500 else more[:500] + " ..."
    print(f"{kind}: {what}" + (f"  ({more})" if more != "" else ""), flush=True)


def check(what, ok, more=""):
    assert what not in seen, f"two checks are called {what!r}"
    seen.add(what)
    if ok:
        report("ok", what, "it is in KNOWN_FAILING, and passes: take it off the list" if what in KNOWN_FAILING else "")
    elif what in KNOWN_FAILING:
        report("known failing", what, f"{KNOWN_FAILING[what]}; now: {more}" if more != "" else KNOWN_FAILING[what])
    else:
        report("FAIL", what, more)
    return bool(ok)


def need(what, ok):
    if not ok:
        raise Broken(what)
    return ok


def until(f, seconds=15, every=0.1):
    end = time.time() + seconds
    while not (r := f()) and time.time() < end:
        time.sleep(every)
    return r


def stays(f, seconds):
    """Is it true all the time? (For what must not happen: there is no event to wait for.)"""
    end = time.time() + seconds
    while time.time() < end:
        if not f():
            return False
        time.sleep(0.1)
    return True


given = iter(range(*(int(n) for n in os.environ["SMOKE_PORTS"].split("-")))) if "SMOKE_PORTS" in os.environ else None


def free_port():
    for p in given or iter(lambda: 0, 1):
        with socket.socket() as s:
            try:
                s.bind(("127.0.0.1", p))
                return s.getsockname()[1]
            except OSError:
                continue
    raise Broken("no free port in SMOKE_PORTS")


# ---------------------------------------------------------------- the website
MARK = "m4rk3r-of-the-private-page"
visits = []  # (path, cookie)
slow = threading.Event()


class Site(http.server.BaseHTTPRequestHandler):
    """/NAME is a page with that title, all magenta. ?cookie sets one, ?busy keeps storing things, ?fresh is not
    to be cached, and /slow… never ends."""
    protocol_version = "HTTP/1.1"

    def log_message(self, *a): pass

    def do_GET(self):
        u = urlsplit(self.path)
        name = u.path[1:]
        visits.append((name, self.headers.get("Cookie", "")))
        if name.startswith("slow"):
            slow.wait(60)
            self.close_connection = True
            return
        busy = """<script>let n=0;setInterval(()=>{n++;document.cookie='busy'+(n%30)+'='+n+';max-age=9999';localStorage.setItem('k'+(n%30),'x'.repeat(2000)+n);
            const r=indexedDB.open('db'+(n%5),1);r.onupgradeneeded=()=>r.result.createObjectStore('s');r.onsuccess=()=>{try{r.result.transaction('s','readwrite').objectStore('s').put('y'.repeat(5000),n)}catch(e){}r.result.close()}},40)</script>"""
        body = f"<title>{name}</title><style>html{{background:#f0f}}</style>{MARK}<img src='/pic-{name}'>{busy if 'busy' in u.query else ''}".encode()
        self.send_response(200)
        kind = "image/svg+xml" if name.startswith("pic-") else "text/html; charset=utf-8"
        if name.startswith("pic-"):
            body = f"<svg xmlns='http://www.w3.org/2000/svg' width='9' height='9'><desc>{MARK}</desc></svg>".encode()
        for k, v in {"Content-Type": kind, "Content-Length": str(len(body)), "Cache-Control": "no-store" if "fresh" in u.query else "max-age=3600"}.items():
            self.send_header(k, v)
        if "cookie" in u.query:
            self.send_header("Set-Cookie", f"who={MARK}; Max-Age=99999")
        self.end_headers()
        self.wfile.write(body)


class Server(http.server.ThreadingHTTPServer):
    daemon_threads = True
    def handle_error(self, *a): pass


def visited(name): return [v for v in visits if v[0] == name]


# ---------------------------------------------------------------- processes
def read(path):
    try:
        with open(path, "rb") as f:
            return f.read()
    except OSError:
        return b""


class Proc:
    def __init__(self, pid):
        self.pid = pid
        s = read(f"/proc/{pid}/stat").decode("utf8", "replace")
        self.name = s[s.find("(") + 1:s.rfind(")")]
        rest = s[s.rfind(")") + 2:].split()
        self.state, self.parent, self.since = (rest[0], int(rest[1]), rest[19]) if len(rest) > 19 else ("gone", 0, "")
        self.args = [a.decode("utf8", "replace") for a in read(f"/proc/{pid}/cmdline").split(b"\0")[:-1]]

    def __repr__(self): return f"{self.pid} {self.name} {self.state} {' '.join(self.args[1:4])}".strip()
    def runs(self): p = Proc(self.pid); return p.since == self.since and p.state not in ("Z", "X", "gone")


def pids(): return [int(p) for p in os.listdir("/proc") if p.isdigit()]


def end_all(where):
    """Kills whatever was started with its data under this folder, and says how many that were."""
    n = 0
    for p in pids():
        if p != os.getpid() and b"WOLFLITE_DATA_DIR=" + where.encode() in read(f"/proc/{p}/environ"):
            try:
                os.kill(p, signal.SIGKILL)
                n += 1
            except OSError:
                pass
    return n


def code_of(p, seconds=20):
    """How a process ended: its exit code, minus the signal that killed it, or None if it runs on."""
    try:
        return p.wait(seconds)
    except subprocess.TimeoutExpired:
        return None


class Wolf:
    """A data folder, and the WolfLite processes that use it."""

    def __init__(self, name, **env):
        self.name, self.dir, self.port, self.n = name, f"{T}/{name}", free_port(), 0
        self.data, self.run, self.home = (f"{self.dir}/{d}" for d in ("data", "run", "home"))
        for d in (self.data, self.home, self.run):
            os.makedirs(d, 0o700)
        clean = {k: v for k, v in os.environ.items() if not k.lower().endswith("_proxy") and not k.startswith(("WOLFLITE_", "XDG_"))}
        self.env = clean | {"WOLFLITE_DATA_DIR": self.data, "XDG_RUNTIME_DIR": self.run, "HOME": self.home, "XDG_CACHE_HOME": self.home + "/.cache",
                            "XDG_DATA_HOME": self.home + "/share", "XDG_CONFIG_HOME": self.home + "/config", "WOLFLITE_TEST_HTTP": str(self.port),
                            "WEBKIT_DISABLE_SANDBOX_THISISSAFE": "1", "WEBKIT_DISABLE_DMABUF_RENDERER": "1", "LIBGL_ALWAYS_SOFTWARE": "1", "GDK_BACKEND": "x11"} | env
        # An old WolfLite (without a channel) that somebody runs on port 8090 would be handed all that is
        # started here. With this it looks at a port that nobody has instead, and opens none.
        self.env["WOLFLITE_PORT"] = self.old_port = str(free_port())
        self.lock = f"{self.data}/running-{self.old_port}.lock"
        self.main = None
        wolves.append(self)

    def start(self, *args, before=(), without=(), **env):
        """One more start of the program."""
        self.n += 1
        e = {k: v for k, v in (self.env | env).items() if k not in without}
        with open(f"{self.dir}/log-{self.n}", "wb") as log:
            p = subprocess.Popen([*before, BIN, *args], env=e, stdin=subprocess.DEVNULL, stdout=log, stderr=log, start_new_session=True)
        p.log = f"{self.dir}/log-{self.n}"
        return p

    def begin(self, *args, seconds=60, **how):
        """Starts the one that stays, and waits for it."""
        self.main = self.start(*args, **how)
        need(f"WolfLite does not start: {self.said(self.main)}", until(lambda: self.main.poll() is not None or self.is_up(), seconds) and self.main.poll() is None)
        return self.main

    def is_up(self, port=None):
        """The toolbar's page is there and its script runs (it asks for things all the time), not only the server."""
        return bool(self.tabs(port)) and any(p.name.startswith("WebKitWebP") for p in self.procs())

    def said(self, p): return "\n".join(l for l in read(p.log).decode("utf8", "replace").splitlines() if l and "AT-SPI" not in l)[-600:]

    def api(self, path, port=None, seconds=8):
        try:
            return json.load(direct.open(f"http://127.0.0.1:{port or self.port}{path}", timeout=seconds))
        except Exception:
            return {}

    def tabs(self, port=None): return self.api("/api/tabs", port).get("tabs", [])
    def titles(self, port=None): return [t["title"] for t in self.tabs(port)]
    def tab(self, i, port=None): return next((t for t in self.tabs(port) if t["id"] == i), {})
    def new_tab(self, url, port=None): return self.api("/api/tabs/new?url=" + quote(url, safe=""), port).get("tab_id")
    def go(self, i, url, port=None): return self.api(f"/api/tabs/navigate?id={i}&url=" + quote(url, safe=""), port)

    def visit(self, name, port=None):
        """Opens a page of the website, and waits until it is there."""
        url = f"{W}/{name}"
        i = need("no new tab", self.new_tab(url, port))
        title = urlsplit(url).path[1:]
        need(f"{name} does not load", until(lambda: self.tab(i, port).get("title") == title, 30))
        return i

    def procs(self):
        """All that run on this data folder, the web engine's too, whoever started them. (Those that ended
        and that nobody asked about can't be told apart any more: see zombies.)"""
        ours = b"WOLFLITE_DATA_DIR=" + self.data.encode() + b"\0"
        return [Proc(p) for p in pids() if ours in read(f"/proc/{p}/environ")]

    def programs(self, *first):
        """(One that only just began to start another program still looks like its parent: that is not one.)"""
        return [p for p in self.procs() if p.args and p.args[0] == BIN and p.args[1:1 + len(first)] == list(first) and p.args != Proc(p.parent).args]
    def privates(self): return [p for p in self.programs() if p.args[1:2] in (["--private"], ["--private-window"])]
    def engine(self, kind, of): return [p for p in self.procs() if p.name.startswith("WebKit" + kind) and p.parent == of]

    def port_of(self, pid):
        """Where a private window can be asked: it takes any port."""
        out = subprocess.run(["ss", "-ltnpH"], capture_output=True, text=True).stdout
        return next((int(m[1]) for l in out.splitlines() if f"pid={pid}," in l and (m := re.search(r"127\.0\.0\.1:(\d+)", l))), None)

    def private(self, *args, before=1, ask=None):
        """Opens a private window: (its process, its port)."""
        there = {p.pid for p in self.privates()}
        if ask:
            self.api(ask)
        else:
            need("--private-window fails", code_of(self.start("--private-window", *args)) == 0)
        p = need("no private window", until(lambda: next((p for p in self.privates() if p.pid not in there), None), 30))
        port = need("the private window has no port", until(lambda: self.port_of(p.pid), 30))
        need("the private window does not answer", until(lambda: self.tabs(port) and self.engine("WebP", p.pid), 30))
        return p, port

    def channel(self):
        """What its socket is called; see Which::new in rust/wl-channel."""
        return "wolflite-" + hashlib.sha256(os.path.realpath(self.data).encode() + b"\0" + self.old_port.encode()).hexdigest()[:16]

    def sockets(self): return [f for f in (os.listdir(self.run + "/wolflite") if os.path.isdir(self.run + "/wolflite") else []) if f.endswith(".sock")]
    def file(self, name): return read(f"{self.data}/{name}").decode("utf8", "replace")

    def close(self, p=None, port=None):
        self.api("/api/window/close", port)
        return code_of(p or self.main)

    def left(self, of=None, seconds=8):
        """What still runs after some time to end."""
        rest = lambda: [p for p in self.procs() if of is None or p.pid in of and p.since == of[p.pid]]
        until(lambda: not rest(), seconds)
        return rest()

    def shown(self): return " ".join(" ".join(x("getwindowname", i)) for i in x("search", "--onlyvisible", "--name", "."))
    def past(self): return self.file("visits.json") + self.file("history.json")
    def family(self, pid):
        """A WolfLite and its web engine's processes. (Not the private windows that it opened.)"""
        return {p.pid: p.since for p in self.procs() if p.pid == pid or p.parent == pid and p.name.startswith("WebKit")}

    def containing(self, text):
        """The files that have this in them, or in their name."""
        found = []
        for top, _, files in os.walk(self.dir):
            for f in files:
                path = os.path.join(top, f)
                try:
                    if not f.startswith("log-") and stat.S_ISREG(os.lstat(path).st_mode) and (text.encode() in read(path) or text in f):
                        found.append(path[len(self.dir) + 1:])
                except FileNotFoundError:
                    pass  # (the engine deletes some while this looks)
        return found

    def private_folders(self): return [d for d in os.listdir(self.run) + os.listdir(self.data) if d.startswith("wolflite-private")]


# ---------------------------------------------------------------- the screen
def screen():
    """A new X server: (its process, its name)."""
    r, w = os.pipe()
    p = subprocess.Popen(["Xvfb", "-displayfd", str(w), "-screen", "0", "1280x800x24", "-nolisten", "tcp"], pass_fds=[w], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    os.close(w)
    helpers.append(p)
    with os.fdopen(r) as f:
        n = f.readline().strip()
    return p, ":" + need("Xvfb does not start", n)


def ask_to_close(window):
    """What a window manager sends when you press Alt+F4 or its button. (There is none here.)"""
    import ctypes
    X = ctypes.CDLL("libX11.so.6")
    X.XOpenDisplay.restype, X.XInternAtom.restype = ctypes.c_void_p, ctypes.c_ulong
    d = ctypes.c_void_p(X.XOpenDisplay(None))
    class Message(ctypes.Structure):
        _fields_ = [("type", ctypes.c_int), ("serial", ctypes.c_ulong), ("sent", ctypes.c_int), ("display", ctypes.c_void_p), ("window", ctypes.c_ulong),
                    ("kind", ctypes.c_ulong), ("format", ctypes.c_int), ("data", ctypes.c_long * 5), ("rest", ctypes.c_long * 24)]
    atom = lambda name: X.XInternAtom(d, name, 0)
    m = Message(type=33, window=int(window), kind=atom(b"WM_PROTOCOLS"), format=32)
    m.data[0] = atom(b"WM_DELETE_WINDOW")
    X.XSendEvent(d, ctypes.c_ulong(int(window)), 0, ctypes.c_long(0), ctypes.byref(m))
    X.XCloseDisplay(d)


def x(*a): return subprocess.run(["xdotool", *map(str, a)], capture_output=True, text=True).stdout.split()


def colors(part):
    """How many pixels of this part of the screen have the website's colour, from 0 to 1, and how varied it is."""
    out = subprocess.run(f"import -window root -crop {part} +repage png:- | convert png:- -depth 8 txt:-", shell=True, capture_output=True, text=True).stdout
    all = re.findall(r"#[0-9A-F]{6}", out)
    return (all.count("#FF00FF") / len(all), len(set(all))) if all else (0, 0)


PAGE, PAGE_ALL, BAR = "60x60+700+500", "900x500+100+150", "700x70+0+0"
def page_is_drawn(): return colors(PAGE)[0] > 0.9


parts = {}
def part(f): parts[f.__name__] = f; return f


# ---------------------------------------------------------------- closing as one should
@part
def closed():
    w = Wolf("closed")
    app = w.begin()
    w.visit("one?busy"); w.visit("two")
    w.api("/api/window/new")
    two = lambda: len(x("search", "--onlyvisible", "--name", "^WolfLite$"))
    check("closed: a second window opens", until(lambda: two() == 2), two())
    w.close(p=subprocess.Popen(["true"]))
    check("closed: one of two windows, and WolfLite stays", until(lambda: two() == 1) and stays(lambda: app.poll() is None, 1), two())
    family = w.family(app.pid)
    check("closed: there are engine processes to look for", len(family) > 2, family)
    code = w.close()
    check("closed: exit code 0", code == 0, code)
    check("closed: no process is left", not (l := w.left()), l)
    check("closed: no socket is left", not w.sockets(), w.sockets())
    check("closed: no half-written file is left", not [f for f in os.listdir(w.data) if f.endswith(".tmp")])
    check("closed: the visits are written down", f"{W}/two" in w.past())
    # As a window manager asks for it (Alt+F4)
    w.begin()
    ask_to_close(need("no window", until(lambda: x("search", "--onlyvisible", "--name", "^WolfLite$")))[0])
    code = code_of(w.main)
    check("closed by the window manager: exit code 0", code == 0, code)
    check("closed by the window manager: no process is left", not (l := w.left()), l)


def signalled(name, number, group=False):
    w = Wolf("signal-" + name)
    app = w.begin()
    w.visit("first-" + name)
    need("the first visit is not written down", until(lambda: "first-" + name in w.past(), 20))
    w.visit("second-" + name)
    need("the tabs are not written down", until(lambda: "second-" + name in w.file("tabs.json"), 10))
    family = w.family(app.pid)
    need("no engine processes", len(family) > 2)
    late = f"{W}/late-{name}"
    tab = need("no new tab", w.new_tab(late))
    # (Not while its engine process is being started: if the signal is for all, as Ctrl+C in a terminal is, that
    # one dies at once, and WebKit then ends the whole program itself: "Spawned process died immediately".)
    need("the new tab does not load", until(lambda: w.tab(tab).get("title") == "late-" + name, 15, 0.02))
    (os.killpg if group else os.kill)(app.pid, number)
    code = code_of(app, 15)
    check(f"{name}: it ends", code is not None)
    # (0, or what a shell and a service manager take for "ended by that signal")
    check(f"{name}: with 0 or that signal's code", code in (0, 128 + number, -number), code)
    check(f"{name}: no process is left", not (l := w.left(family)), l)
    check(f"{name}: a tab opened just before is not lost", late in w.file("tabs.json"))
    check(f"{name}: its socket is gone", not w.sockets(), w.sockets())
    w.begin()
    past = json.dumps(w.api("/api/history"))
    check(f"{name}: the last visits are not lost", "first-" + name in past and "second-" + name in past)
    code = w.close()
    check(f"{name}: started again, it runs and closes", code == 0, code)


@part
def sigterm(): signalled("SIGTERM", signal.SIGTERM)
@part
def sigint(): signalled("SIGINT", signal.SIGINT, group=True)
@part
def sighup(): signalled("SIGHUP", signal.SIGHUP, group=True)


# ---------------------------------------------------------------- killed
@part
def killed():
    w = Wolf("killed")
    app = w.begin()
    w.visit("k-one"); w.visit("k-two"); w.visit("k-three")
    p, port = w.private(W + "/k-private")
    need("the tabs are not written down", until(lambda: "k-three" in w.file("tabs.json"), 10))
    family = w.family(app.pid)
    os.killpg(app.pid, signal.SIGKILL)
    app.wait()
    check("kill -9: none of its engine processes is left", not (l := w.left(family)), l)
    check("kill -9: the private window stays", stays(p.runs, 1) and w.tabs(port))
    check("kill -9: its socket was left (so there is a stale one)", len(w.sockets()) == 2, w.sockets())
    w.begin()
    last = json.dumps(w.api("/api/tabs/closed").get("last"))
    check("kill -9: started again, the tabs are offered", all(n in last for n in ("k-one", "k-two", "k-three")), last)
    check("kill -9: no file was damaged", not [f for f in os.listdir(w.data) if "corrupt" in f])
    code = code_of(w.start("http://again.invalid/"))
    check("kill -9: started again, the next start finds it", code == 0 and until(lambda: any("again.invalid" in t["url"] for t in w.tabs())), code)
    w.api("/api/bookmarks/add?title=Kept&url=https%3A%2F%2Fkept.invalid%2F", port)
    check("kill -9: a bookmark made in the private window gets to the new one", until(lambda: "kept.invalid" in json.dumps(w.api("/api/bookmarks")), 5))
    w.api("/api/window/close", port)
    check("kill -9: the private window closes", until(lambda: not p.runs()))
    code = w.close()
    check("kill -9: and so does the new one", code == 0, code)


@part
def while_saving():
    """Killed between writing a file and putting it in its place."""
    w = Wolf("while-saving")
    app = w.begin()
    w.visit("s-one")
    need("the tabs are not written down", until(lambda: "s-one" in w.file("tabs.json"), 10))
    code = w.close()
    need("does not close", code == 0)
    app = w.begin(before=["strace", "-f", "-qq", "-o", "/dev/null", "-e", "trace=rename,renameat,renameat2",
                          "-e", "inject=rename,renameat,renameat2:delay_enter=20000000"])
    half = lambda: [f for f in os.listdir(w.data) if f.startswith("tabs.json.") and f.endswith(".tmp")]
    need("it was not caught writing", until(half, 15))
    for p in w.programs():  # (before strace, or that would let it go on)
        os.kill(p.pid, signal.SIGKILL)
    end_all(w.dir)
    app.wait()
    was = half()
    need("nothing half-written is left to look at", was)
    check("killed while saving: the file is whole", "last" in json.loads(w.file("tabs.json") or "0"), w.file("tabs.json")[:80])
    w.begin()
    check("killed while saving: the tabs from before are offered", "s-one" in json.dumps(w.api("/api/tabs/closed")))
    w.close()
    check("killed while saving: the half-written file goes away", not [f for f in half() if f in was], half())


# ---------------------------------------------------------------- the web engine's processes
@part
def engine():
    w = Wolf("engine")
    app = w.begin()
    w.visit("cookies?cookie")
    pages = lambda: {p.pid for p in w.engine("WebP", app.pid)}
    need("the engine's processes come and go", until(lambda: (n := pages()) and stays(lambda: pages() == n, 1.5), 20))
    before = pages()
    name = "crash-front"
    front = w.visit(name + "?fresh")
    need("the page is not drawn", until(page_is_drawn))
    page = [p for p in w.engine("WebP", app.pid) if p.pid not in before]
    need("the page's process can't be told", page)
    # (one that came later is that of the next new tab, which is made ahead of time)
    page.sort(key=lambda p: int(p.since))
    asked = len(visited(name))
    os.kill(page[0].pid, signal.SIGKILL)
    until(lambda: not page[0].runs())
    check("page's process killed: WolfLite stays", stays(lambda: app.poll() is None, 1) and w.tabs())
    # It may load by itself, or say something: anything but an empty page with the old title.
    said = until(lambda: len(visited(name)) > asked or w.tab(front).get("title") != name or not page_is_drawn() and colors(PAGE_ALL)[1] > 3, 6)
    check("page's process killed: the tab says so, or loads again", said, f"title {w.tab(front).get('title')!r}, colours {colors(PAGE_ALL)}")
    w.go(front, f"{W}/{name}-again?fresh")
    check("page's process killed: another address can be opened in the tab", until(lambda: w.tab(front).get("title") == name + "-again", 6), w.tab(front))
    asked = len(visited(name) + visited(name + "-again"))
    x("mousemove", 640, 500, "key", "F5")
    check("page's process killed: reloading brings it back", until(lambda: len(visited(name) + visited(name + "-again")) > asked and page_is_drawn(), 15))
    w.go(front, f"{W}/{name}-later")
    check("page's process killed: and then the tab is as before", until(lambda: w.tab(front).get("title") == name + "-later", 15), w.tab(front))

    net = need("no network process", w.engine("Net", app.pid))
    waiting = w.new_tab(W + "/slow-one")
    need("the slow page is not asked for", until(lambda: visited("slow-one")))
    for p in net:
        os.kill(p.pid, signal.SIGKILL)
    check("network process killed: WolfLite stays", stays(lambda: app.poll() is None, 1) and w.tabs())
    w.go(waiting, W + "/after-network")
    check("network process killed: the next page loads", until(lambda: w.tab(waiting).get("title") == "after-network", 20), w.tab(waiting))
    check("network process killed: with the cookies", any(MARK in c for _, c in visited("after-network")), visited("after-network"))
    now = w.engine("Net", app.pid)
    check("network process killed: there is one new one", len(now) == 1 and now[0].pid != net[0].pid, now)

    # The toolbar is a page too, in a process of its own: the oldest.
    bar = min(w.engine("WebP", app.pid), key=lambda p: int(p.since))
    os.kill(bar.pid, signal.SIGKILL)
    since = time.time()
    noticed = until(lambda: b"the toolbar was gone" in read(app.log), 25)
    need(f"it was not the toolbar's process that was killed: {bar}", noticed)
    back = until(lambda: colors(BAR)[1] > 20, 15)
    took = time.time() - since
    check("toolbar's process killed: the toolbar comes back", back, colors(BAR))
    check("toolbar's process killed: within 4 seconds", back and took < 4, f"{took:.0f} s")
    tabs = len(w.tabs())
    x("mousemove", 640, 500, "click", 1, "key", "ctrl+t")
    check("toolbar's process killed: WolfLite can be used", until(lambda: len(w.tabs()) > tabs, 5), w.titles())
    code = w.close()
    check("engine processes killed: it still closes with 0", code == 0, code)
    check("engine processes killed: none is left", not (l := w.left()), l)
    slow.set()


# ---------------------------------------------------------------- starts that meet
@part
def ten_at_once():
    w = Wolf("ten")
    all = [w.start(f"http://ten.invalid/{i}-") for i in range(10)]
    need("none of them runs", until(lambda: w.is_up(), 60))
    until(lambda: sum(p.poll() is None for p in all) <= 1, 40)
    codes = [p.poll() for p in all]
    check("ten starts at once: one stays, nine end with 0", sorted(codes, key=str) == [0] * 9 + [None], codes)
    count = lambda: [sum(f"ten.invalid/{i}-" in t["url"] for t in w.tabs()) for i in range(10)]
    check("ten starts at once: each address is open once", until(lambda: count() == [1] * 10), count())
    check("ten starts at once: one socket, one lock", len(w.sockets()) == 1, w.sockets())
    w.main = next(p for p in all if p.poll() is None)
    code = w.close()
    check("ten starts at once: the one closes", code == 0, code)


class SlowScreen:
    """Passes on to an X server, but only some time after it was first asked: WolfLite takes that long to start."""

    def __init__(self, display, seconds):
        self.to, self.ready = f"/tmp/.X11-unix/X{display[1:]}", threading.Event()
        for n in range(500, 1500):
            self.path = f"/tmp/.X11-unix/X{n}"
            self.l = socket.socket(socket.AF_UNIX)
            try:
                self.l.bind(self.path)
                break
            except OSError:
                self.l.close()
        self.name, self.asked = f":{n}", threading.Event()
        self.l.listen(50)
        self.seconds = seconds
        threading.Thread(target=self.serve, daemon=True).start()

    def serve(self):
        while True:
            try:
                c, _ = self.l.accept()
            except OSError:
                return
            if not self.asked.is_set():
                self.asked.set()
                threading.Timer(self.seconds, self.ready.set).start()
            threading.Thread(target=self.pass_on, args=(c,), daemon=True).start()

    def pass_on(self, c):
        self.ready.wait()
        s = socket.socket(socket.AF_UNIX)
        s.connect(self.to)
        def one_way(a, b):
            try:
                while True:
                    data, fds, _, _ = socket.recv_fds(a, 65536, 16)
                    if not data:
                        break
                    socket.send_fds(b, [data], fds) if fds else b.sendall(data)
                    for f in fds:
                        os.close(f)
            except OSError:
                pass
            for e in (a, b):
                try:
                    e.shutdown(socket.SHUT_RDWR)
                except OSError:
                    pass
        threading.Thread(target=one_way, args=(c, s), daemon=True).start()
        one_way(s, c)

    def close(self):
        self.l.close()
        os.unlink(self.path)


@part
def slow_start():
    """Started again while the first one still starts, which takes 14 seconds."""
    w = Wolf("slow-start")
    slow_screen = SlowScreen(os.environ["DISPLAY"], 14)
    try:
        first = w.start(DISPLAY=slow_screen.name)
        need("the first does not get as far as the screen", slow_screen.asked.wait(20))
        second = w.start("http://meanwhile.invalid/")
        early = code_of(second, 12.5)  # (with a window that says "can't start", if it gives up)
        said = w.said(second)
        w.main = first
        need("the first does not start in the end", until(lambda: w.is_up() and "WolfLite" in w.shown(), 40))
        for d in x("search", "--name", "^WolfLite can't start"):
            x("windowfocus", d, "key", "Escape")
        code = code_of(second, 10) if early is None else early
        check("started while another starts slowly: it ends with 0", code == 0, f"{code}, {said}")
        check("started while another starts slowly: its address is opened", until(lambda: any("meanwhile.invalid" in t["url"] for t in w.tabs()), 3), [t["url"] for t in w.tabs()])
        code = w.close()
        check("started slowly: it closes with 0", code == 0, code)
    finally:
        slow_screen.close()


@part
def private_and_normal():
    """The first start is of a private window, and a normal one comes at a bad moment."""
    w = Wolf("both")
    # (its socket, it removes 3 seconds late: that is where the second one gets in)
    sock = f"{w.run}/wolflite/{w.channel()}.sock"
    first = w.start("--private-window", before=["strace", "-f", "-qq", "-o", "/dev/null", "-e", "trace=unlink,unlinkat",
                                               "-P", sock, "-e", "inject=unlink,unlinkat:delay_enter=3000000"])
    lock = need("no lock", until(lambda: os.path.exists(w.lock) and w.lock, 20))
    def is_free():
        with open(lock, "w") as f:
            try:
                fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
                return True
            except OSError:
                return False
    need("the private one keeps the lock", until(is_free, 15, 0.02))
    w.begin()
    need("the private one does not start", until(lambda: len(w.sockets()) != 1 or first.poll() is not None or w.privates() and w.port_of(w.privates()[0].pid), 30))
    until(lambda: w.privates() and w.port_of(w.privates()[0].pid), 20)
    second = w.start("http://race.invalid/", without=["DISPLAY"])
    code = code_of(second, 20)
    check("private and normal start in the same moment: the normal one is found later", code == 0 and until(lambda: any("race.invalid" in t["url"] for t in w.tabs()), 5), f"{code}, sockets {w.sockets()}")


@part
def socket_gone():
    w = Wolf("socket-gone")
    app = w.begin()
    need("no socket", w.sockets())
    shutil.rmtree(w.run + "/wolflite")
    p = w.start("http://gone.invalid/", without=["DISPLAY"])
    code = code_of(p, 25)
    check("its socket is deleted: the next start still ends with 0", code == 0, f"{code}, {w.said(p)}")
    check("its socket is deleted: and its address is opened", until(lambda: any("gone.invalid" in t["url"] for t in w.tabs()), 3))
    check("its socket is deleted: WolfLite runs on", app.poll() is None and w.tabs())
    code = w.close()
    check("its socket is deleted: it closes with 0", code == 0, code)


@part
def hung():
    w = Wolf("hung")
    app = w.begin()
    os.kill(app.pid, signal.SIGSTOP)
    since = time.time()
    # With a screen (it says so in a window), without one, and a private window.
    many = [w.start("http://late.invalid/1"), w.start("http://late.invalid/2", without=["DISPLAY"]), w.start("--private-window", without=["DISPLAY"])]
    dialog = until(lambda: x("search", "--onlyvisible", "--name", "^WolfLite can't start"), 25)
    took = time.time() - since
    check("the first one hangs: the next says so in a window", dialog)
    check("the first one hangs: within 20 seconds", took < 20, f"{took:.0f} s")
    if dialog:
        x("windowfocus", dialog[0], "key", "Escape")
    codes = [code_of(p, 15) for p in many]
    check("the first one hangs: the others end with 1", codes == [1, 1, 1], codes)
    check("the first one hangs: and say why", all("does not answer" in w.said(p) for p in many), [w.said(p) for p in many])
    os.kill(app.pid, signal.SIGCONT)
    need("it does not go on", until(lambda: w.tabs(), 20))
    check("it goes on: nothing that was refused happens late", stays(lambda: "late.invalid" not in json.dumps(w.tabs()) and not w.privates(), 3), w.titles())
    code = code_of(w.start("http://now.invalid/"))
    check("it goes on: the next start finds it", code == 0 and until(lambda: "now.invalid" in json.dumps(w.tabs()), 5), code)
    code = w.close()
    check("it goes on: it closes with 0", code == 0, code)


# ---------------------------------------------------------------- where it can't start
@part
def no_screen():
    w = Wolf("no-screen")
    for what, how in (("no screen", {"without": ["DISPLAY", "WAYLAND_DISPLAY"]}), ("a wrong screen", {"DISPLAY": ":9999"})):
        p = w.start(**how)
        code = code_of(p)
        check(f"{what}: it ends with 1", code == 1, code)
        check(f"{what}: and says so, without a panic", "panicked" not in w.said(p) and re.search("screen|display|graphical", w.said(p), re.I), w.said(p))
    # The port of the tests, taken
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0)); s.listen()
        p = w.start(WOLFLITE_TEST_HTTP=str(s.getsockname()[1]))
        code = code_of(p)
        check("the port of the tests is taken: it ends with 1 and says so", code == 1 and "WOLFLITE_TEST_HTTP" in w.said(p), f"{code}, {w.said(p)}")
    # What only WolfLite itself passes on
    for args in (["--forget"], ["--forget", "notanumber"]):
        os.makedirs(w.run + "/wolflite-private-1", exist_ok=True)
        code = code_of(w.start(*args))
        check(f"{' '.join(args)}: ends with 0 and deletes nobody's folder", code == 0 and os.path.isdir(w.run + "/wolflite-private-1") and os.path.isdir(w.data), code)
    os.rmdir(w.run + "/wolflite-private-1")
    w.begin()
    check("after all that, it starts", w.tabs())
    p = w.start("http://over-ssh.invalid/", without=["DISPLAY"])
    code = code_of(p)
    check("no screen, but one runs: that one opens the address", code == 0 and until(lambda: "over-ssh.invalid" in json.dumps(w.tabs()), 5), code)
    w.close()


@part
def screen_gone():
    """The session ends without a word to the programs in it."""
    xvfb, name = screen()
    w = Wolf("screen-gone", DISPLAY=name)
    app = w.begin()
    w.visit("screen-one")
    p, port = w.private(W + "/screen-private?cookie")
    need("the private page is not there", until(lambda: "screen-private" in w.titles(port)))
    need("the tabs are not written down", until(lambda: "screen-one" in w.file("tabs.json"), 10))
    xvfb.kill(); xvfb.wait()
    code = code_of(app, 20)
    check("the screen goes away: WolfLite ends, and not by a crash", code is not None and code >= 0 and code != 101, code)
    check("the screen goes away: the private window too", until(lambda: not p.runs(), 10))
    check("the screen goes away: no process is left", not (l := w.left(seconds=12)), l)
    w.begin(DISPLAY=os.environ["DISPLAY"])
    check("the screen goes away: the tabs are offered at the next start", "screen-one" in json.dumps(w.api("/api/tabs/closed")))
    check("the screen goes away: nothing of the private window is left after that", until(lambda: not w.private_folders(), 5), w.private_folders())
    w.close()


@part
def no_lock():
    """The lock can't be made. (It then locks the data folder.)"""
    w = Wolf("no-lock")
    os.mkdir(w.lock)
    first = w.start()
    until(lambda: first.poll() is not None or w.is_up(), 40)
    check("no lock can be had: it runs, or says why not", first.poll() is None and w.tabs() or first.poll() == 1 and w.said(first), first.poll())
    if first.poll() is None:
        port = free_port()
        second = w.start("http://no-lock.invalid/", WOLFLITE_TEST_HTTP=str(port))
        both = until(lambda: second.poll() is not None or w.tabs(port), 30) and second.poll() is None
        check("no lock can be had: no two use the same data folder", not both, "two run at once")
        check("no lock can be had: the second one hands over", second.poll() == 0 and until(lambda: any("no-lock.invalid" in t["url"] for t in w.tabs()), 3), second.poll())


# ---------------------------------------------------------------- private windows
@part
def private():
    w = Wolf("private")
    app = w.begin()
    p, port = w.private(W + "/secret-page?cookie&busy")
    need("the private page is not there", until(lambda: "secret-page" in w.titles(port), 30))
    check("private: its cookie is there while it is open (so this test would find one)", until(lambda: w.containing(MARK), 10))
    # (what goes on the disk goes there some time later; nothing may, so this waits in vain once it is right)
    until(lambda: [f for f in w.containing(MARK) if not f.startswith("run/")], 8)
    # A second one is on its own
    q, qport = w.private(W + "/other-secret")
    need("the second private page is not there", until(lambda: "other-secret" in w.titles(qport), 30))
    check("private: a second one does not have its cookies", not any(MARK in c for _, c in visited("other-secret")))
    for one, at in ((p, port), (q, qport)):
        w.api("/api/window/close", at)
        until(lambda: not one.runs())
    check("private: they close", not p.runs() and not q.runs())
    check("private: the main one stays", app.poll() is None and w.tabs())
    folders = lambda: w.private_folders()
    check("private: their folders go", until(lambda: not folders(), 12), folders())
    check("private: and do not come back", stays(lambda: not folders(), 2), folders())
    check("private: no helper is left", until(lambda: not [h for h in w.programs() if h.args[1] == "--forget"] if w.programs("--forget") else True, 12))
    traces = sorted({t for s in (MARK, "secret-page") for t in w.containing(s)})
    check("private: closed, no trace of the pages is on the disk", not traces, traces[:3])
    dead = lambda: [z for z in map(Proc, pids()) if z.parent == app.pid and z.state == "Z"]
    check("private: closed, no zombie is left", until(lambda: not dead(), 3), dead())

    # Ended in other ways
    for name, number in (("SIGTERM", signal.SIGTERM), ("kill -9", signal.SIGKILL)):
        p, port = w.private(W + f"/crash-{number}?cookie")
        need("the private page is not there", until(lambda: f"crash-{number}" in w.titles(port), 30))
        family = w.family(p.pid)
        os.kill(p.pid, number)
        check(f"private, {name}: it ends", until(lambda: not p.runs()))
        check(f"private, {name}: no engine process is left", not (l := w.left(family)), l)
    code = w.close()
    check("private: the main one closes with 0", code == 0, code)
    w.begin()
    p, port = w.private()
    w.api("/api/window/close", port)
    until(lambda: not p.runs())
    check("private, killed: after the next start nothing of it is left", until(lambda: not folders(), 8), folders())
    w.close()


@part
def without_runtime_dir():
    """As from cron or su. The socket is in /tmp/wolflite-UID then. Others may be using that, so this one sees a
    folder of the test's own there, where that can be arranged."""
    w = Wolf("no-runtime-dir")
    os.makedirs(f"{w.dir}/tmp", 0o700)
    def own(unshare, uid): return [*unshare, "sh", "-c", 'mkdir -p -m 700 "$2" && mount --bind "$1" "$2" && shift 2 && exec "$@"', "sh", f"{w.dir}/tmp", f"/tmp/wolflite-{uid}"]
    ways = own(["unshare", "-m"], os.getuid()), own(["unshare", "-rm"], 0)
    before = next((c for c in ways if subprocess.run([*c, "true"], capture_output=True).returncode == 0), [])
    first = w.start("--private-window", W + "/on-disk?cookie", without=["XDG_RUNTIME_DIR"], before=before)
    port = need("no private window", until(lambda: first.poll() is None and w.port_of(first.pid), 40))
    need("the private page is not there", until(lambda: "on-disk" in w.titles(port), 30))
    first.kill(); first.wait()
    need("something is left", w.left() == [])
    for d in (f"/run/user/{os.getuid()}/wolflite", f"/tmp/wolflite-{os.getuid()}"):
        for f in os.listdir(d) if os.path.isdir(d) else []:
            if f.startswith(w.channel()):
                os.unlink(f"{d}/{f}")
    w.begin()
    check("private, killed, on the disk: after the next start no cookie of it is left", until(lambda: not [f for f in w.containing(MARK) if "private" in f], 6), [f for f in w.containing(MARK) if "private" in f][:3])
    w.close()


@part
def instead():
    w = Wolf("instead")
    w.main = None
    a = w.start("--private-window")
    port = need("no private window", until(lambda: a.poll() is None and w.port_of(a.pid), 40))
    need("the private window does not answer", until(lambda: w.tabs(port), 30))
    ask = "/api/window/private?instead=1&tor=0"
    others = lambda: [p for p in w.programs("--private") if p.pid != a.pid]
    # The new one dies at once
    need("not taken", w.api(ask, port).get("instead"))
    b = need("no new one", until(others, 20, 0.02))[0]
    os.kill(b.pid, signal.SIGKILL)
    check("--instead: the new one is killed at once, and the old one stays", stays(lambda: a.poll() is None, 3) and w.tabs(port))
    # A page is opened in the old one meanwhile
    need("not taken", w.api(ask, port).get("instead"))
    w.new_tab(W + "/opened-meanwhile", port)
    b = need("no new one", until(others, 20))[0]
    bport = need("the new one has no port", until(lambda: w.port_of(b.pid), 30))
    need("the new one does not start", until(lambda: w.tabs(bport) and w.engine("WebP", b.pid), 30))
    until(lambda: a.poll() is not None, 6)
    kept = lambda: a.poll() is None and "opened-meanwhile" in json.dumps(w.tabs(port)) or "opened-meanwhile" in json.dumps(w.tabs(bport))
    check("--instead: a page opened in the old one meanwhile is not lost", kept(), f"the old one ended with {a.poll()}")
    # Of the two that may be there now, the new one goes on
    if a.poll() is None:
        w.api("/api/window/close", port)
    check("--instead: the old one ends with 0", code_of(a) == 0, a.poll())
    # The old one is gone before the new one is there
    ask_b = {p.pid for p in w.privates()}
    need("not taken", w.api(ask, bport).get("instead"))
    c = need("no new one", until(lambda: [p for p in w.privates() if p.pid not in ask_b], 20, 0.02))[0]
    was = f"{c}, {c.args}, of {c.parent}"
    time.sleep(.15)  # (killed in the very moment it starts the new one, that sometimes ends too; why isn't known)
    os.kill(b.pid, signal.SIGKILL)
    cport = until(lambda: w.port_of(c.pid), 30)
    check("--instead: the old one is killed first, and the new one runs", cport and until(lambda: w.tabs(cport) and w.engine("WebP", c.pid), 30) and stays(c.runs, 2), f"{was}; port {cport}, runs {c.runs()}; of these {w.privates()}")
    w.api("/api/window/close", cport)
    check("--instead: that one closes, and nothing is left", not (l := w.left(seconds=20)), l)


# ---------------------------------------------------------------- Tor
FAKE_TOR = r'''#!/usr/bin/python3
"""Not Tor: says it is ready, and passes everything on to this computer, whatever is asked for."""
import os, socket, struct, sys, threading, time
here = os.path.dirname(os.path.abspath(__file__))
def note(*a):
    with open(here + "/log", "a") as f: f.write(" ".join(map(str, a)) + "\n")
a = sys.argv
owner, port = int(a[a.index("__OwningControllerProcess") + 1]), int(a[a.index("--SocksPort") + 1].split(":")[1])
note("started", os.getpid(), "owner", owner)
how = open(here + "/how").read()
if how == "ends": sys.exit(1)
def exactly(s, n):
    b = b""
    while len(b) < n:
        more = s.recv(n - len(b))
        if not more: raise OSError
        b += more
    return b
def serve(c):
    try:
        exactly(c, exactly(c, 2)[1]); c.sendall(b"\5\0")
        kind = exactly(c, 4)[3]
        host = socket.inet_ntoa(exactly(c, 4)) if kind == 1 else exactly(c, exactly(c, 1)[0]).decode() if kind == 3 else exactly(c, 16).hex()
        p = struct.unpack(">H", exactly(c, 2))[0]
        note("asked", host, p)
        s = socket.create_connection(("127.0.0.1", p)); c.sendall(b"\5\0\0\1\0\0\0\0\0\0")
        def pipe(x, y):
            try:
                while (d := x.recv(65536)): y.sendall(d)
            except OSError: pass
            for e in (x, y):
                try: e.shutdown(2)
                except OSError: pass
        threading.Thread(target=pipe, args=(s, c), daemon=True).start(); pipe(c, s)
    except OSError: pass
l = socket.create_server(("127.0.0.1", port), backlog=50)
print("[notice] Bootstrapped 100% (done): Done", flush=True)
def go():
    while True: threading.Thread(target=serve, args=(l.accept()[0],), daemon=True).start()
threading.Thread(target=go, daemon=True).start()
while True:  # (Tor asks this too, every 15 s; and gets "yes" for a zombie)
    try: os.kill(owner, 0)
    except OSError: break
    time.sleep(15)
'''


def tor_version():
    try:
        return re.search(r'const VERSION: &str = "([^"]+)"', open(HERE + "/../../rust/wl-demo/src/tor.rs").read())[1]
    except (OSError, TypeError):
        return "16.0.4"


@part
def tor():
    w = Wolf("tor")
    w.begin()
    home = f"{w.data}/tor/{tor_version()}"
    # Not there
    p, port = w.private(ask="/api/window/private?tor=1")
    state = lambda: w.api("/api/tor", port)
    check("Tor is missing: the window says so", until(lambda: state().get("on") and state().get("error"), 10), state())
    i = w.new_tab(HERE_TOO + "/without-tor", port)
    check("Tor is missing: nothing is asked for without it", stays(lambda: not visited("without-tor"), 3), visited("without-tor"))
    w.api("/api/window/close", port)
    check("Tor is missing: the window closes", until(lambda: not p.runs()))
    # Ends at once
    os.makedirs(home)
    with open(home + "/tor", "w") as f:
        f.write(FAKE_TOR)
    os.chmod(home + "/tor", 0o755)
    how = lambda s: open(home + "/how", "w").write(s)
    log = lambda: read(home + "/log").decode().splitlines()
    fakes = lambda: [int(l.split()[1]) for l in log() if l.startswith("started")]
    alive = lambda pid: any(home + "/tor" in a for a in Proc(pid).args) and Proc(pid).state != "Z"
    how("ends")
    p, port = w.private(ask="/api/window/private?tor=1")
    check("Tor ends at once: the window says so", until(lambda: state().get("error") and fakes(), 10), state())
    # Trying again
    how("works")
    w.api("/api/tor/start", port)
    check("Tor ends at once: trying again works", until(lambda: state().get("ready"), 15), state())
    check("Tor: it was told whose it is", log()[-1].split()[-1] == str(p.pid) or any(l.split()[-1] == str(p.pid) for l in log() if "owner" in l), log())
    through = lambda name: any(l.startswith("asked") for l in log()[mark:]) and until(lambda: visited(name), 1)
    onion = f"http://site.onion:{SITE_PORT}"
    mark = len(log())
    i = w.new_tab(onion + "/through-tor", port)
    need("nothing loads through the stand-in for Tor", until(lambda: w.tab(i, port).get("title") == "through-tor", 20))
    check("Tor: a page comes through it", f"asked site.onion {SITE_PORT}" in log()[mark:], log()[mark:])
    # The network process is killed: does the next one go through Tor?
    net = need("no network process", w.engine("Net", p.pid))
    for n in net:
        os.kill(n.pid, signal.SIGKILL)
    until(lambda: not any(n.runs() for n in net))
    mark = len(log())
    for _ in range(2):  # (sent on in the very moment of the crash, the page may not hear of it)
        w.go(i, f"{HERE_TOO}/after-crash", port)
        if until(lambda: visited("after-crash"), 10):
            break
    check("Tor window, network process killed: the next page loads", visited("after-crash"))
    check("Tor window, network process killed: and only through Tor", len([l for l in log()[mark:] if l == f"asked 127.0.0.1 {SITE_PORT}"]) >= 1, log()[mark:])
    check("Tor window, network process killed: the window stays", p.runs() and w.tabs(port))
    # Tor dies
    os.kill(fakes()[-1], signal.SIGKILL)
    check("Tor dies: the window knows", until(lambda: state().get("error") and not state().get("ready"), 10), state())
    w.go(i, f"{HERE_TOO}/tor-is-dead", port)
    j = w.new_tab(f"{HERE_TOO}/tor-is-dead-2", port)
    check("Tor dies: nothing is asked for without it", stays(lambda: not visited("tor-is-dead") and not visited("tor-is-dead-2"), 3))
    check("Tor dies: the window stays", p.runs() and w.tabs(port))
    w.api("/api/tor/start", port)
    check("Tor dies: trying again works", until(lambda: state().get("ready"), 15), state())
    w.go(j, f"{HERE_TOO}/tor-is-back", port)
    check("Tor dies: and pages load again", until(lambda: w.tab(j, port).get("title") == "tor-is-back", 20), w.tab(j, port))
    # The window closes
    mine = fakes()[-1]
    need("the stand-in for Tor does not run", alive(mine))
    w.api("/api/window/close", port)
    until(lambda: not p.runs())
    check("Tor window closed: its Tor ends at once", not p.runs() and until(lambda: not alive(mine), 1))
    check("Tor window closed: its folder goes", until(lambda: not w.private_folders(), 12), w.private_folders())
    # ... and is killed (Tor itself sees to that, if it was told right)
    p, port = w.private(ask="/api/window/private?tor=1")
    need("no Tor", until(lambda: state().get("ready"), 15))
    mine = fakes()[-1]
    os.kill(p.pid, signal.SIGKILL)
    check("Tor window killed: its Tor ends", until(lambda: not alive(mine), 20))
    w.close()


# ---------------------------------------------------------------- all of it
def stop_everything(*_):
    for w in wolves:
        end_all(w.dir)
    end_all(T)
    for h in helpers:
        if h.poll() is None:
            h.kill()
        h.wait()
    shutil.rmtree(T, ignore_errors=True)


for s in (signal.SIGTERM, signal.SIGHUP):
    signal.signal(s, lambda *_: sys.exit(1))
unknown = [n for n in ONLY if n not in parts]
if unknown or not os.access(BIN, os.X_OK):
    sys.exit(f"no such part: {unknown}; there are {', '.join(parts)}" if unknown else f"{BIN} is no program")
try:
    os.environ["DISPLAY"] = screen()[1]
    os.environ.pop("WAYLAND_DISPLAY", None)
    bus = subprocess.Popen(["dbus-daemon", "--session", "--nofork", "--print-address"], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
    helpers.append(bus)
    os.environ["DBUS_SESSION_BUS_ADDRESS"] = need("no session bus", bus.stdout.readline().strip())
    SITE_PORT = free_port()
    # (127.0.0.2, because WolfLite does not write down tabs with a page of 127.0.0.1; and that for the Tor
    # window, which opens no other unencrypted address)
    for address in ("127.0.0.1", "127.0.0.2"):
        threading.Thread(target=Server((address, SITE_PORT), Site).serve_forever, daemon=True).start()
    W, HERE_TOO = f"http://127.0.0.2:{SITE_PORT}", f"http://127.0.0.1:{SITE_PORT}"
    for name, run in parts.items():
        if ONLY and name not in ONLY:
            continue
        since, n = time.time(), len(wolves)
        try:
            run()
        except Exception as e:
            line = e.__traceback__
            while line.tb_next and line.tb_next.tb_frame.f_code.co_filename == __file__ and line.tb_next.tb_frame.f_code.co_name not in ("need", "check"):
                line = line.tb_next
            report("FAIL", f"{name}: it could not be tried to the end", f"line {line.tb_lineno}: {type(e).__name__}: {e}")
            for w in wolves[n:]:
                for f in sorted(f for f in os.listdir(w.dir) if f.startswith("log-")):
                    print(f"  {w.name} {f}: " + read(f"{w.dir}/{f}").decode("utf8", "replace")[-400:].strip().replace("\n", "\n    "))
        for w in wolves[n:]:
            panics = [f for f in os.listdir(w.dir) if f.startswith("log-") and b"panicked" in read(f"{w.dir}/{f}")]
            if name != "no_screen":  # (looked at there)
                check(f"{w.name}: no panic", not panics, [read(f"{w.dir}/{f}")[-300:] for f in panics])
            end_all(w.dir)
        print(f"-- {name}: {time.time() - since:.0f} s", flush=True)
finally:
    stop_everything()
print(f"{results['ok']} ok, {results['known failing']} known failing, {results['FAIL']} FAIL, in {time.time() - BEGAN:.0f} s")
print("PROCESSES TEST FAILED" if results["FAIL"] else "PROCESSES TEST OK")
sys.exit(1 if results["FAIL"] else 0)
