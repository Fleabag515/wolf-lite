#!/usr/bin/env python3
"""Headless test of what WolfLite does when the network, a website or an address misbehaves.

    smoke-fail-network.py <path-to-wolf-shell> [<folder for screenshots>] [<only groups of checks whose name has this>]
Needs Xvfb, dbus-daemon, xdotool, ImageMagick and openssl. It starts its own X display, message bus and
websites (127.0.0.2 and up; nothing leaves the machine), and gives every WolfLite a data folder and a home of
its own. WOLFLITE_TEST_HTTP is used to look inside.

One line per check: ok, FAIL, or known failing (see below). It ends with 0 unless a check FAILs."""
import atexit, base64, collections, glob, http.server, json, os, re, select, shutil, signal, socket, ssl, struct, subprocess, sys, tempfile, threading, time, traceback
from urllib.parse import parse_qs, quote, urlsplit
from urllib.request import ProxyHandler, build_opener

# ================================================================ KNOWN_FAILING
# What WolfLite does wrong today. The checks are the real ones: whoever mends one of these takes it off this
# list, and the test then holds it to that. (One that is listed and passes is reported, but is no failure.
# What is listed is also not waited for as long.)
KNOWN_FAILING = {name: why for names, why in {
    # Loading
    "hang-other-tab hang-own-page hang-closed-tab closed-while-loading stall-other-tab basic-other-tab much-endless much-endless-closed redirect-to-file-next own-odd-next":
        "new tabs load one after the other: one that hasn't finished holds up all that come after it",
    "hang-leave-first stall-leave":
        "a script sends the tab on, and none runs before the first page is there",
    "sandbox-reload sandbox-go sandbox-back no-back-back busy-go":
        "Back, Reload and the address bar are done by a script in the page, not by the engine",
    "reload-first reload-later":
        "Reload on the page about a failure opens about:blank, and the address is lost",
    "redirect-to-file-message redirect-to-file-message-first proxy-502":
        "nothing at all is said",
    "proxy-refuses-https":
        "not every time: often the tab stays empty, with nothing said",
    "failed-title":
        "the title of the page before stays",
    "failed-history":
        "it is noted as a visit",
    "died-message":
        "the last picture of the page stays, and nothing is said",
    "died-reload":
        "Reload is a script in a page that isn't there any more",
    "much-saved":
        "addresses are kept in history.json whatever their length",
    # Addresses
    "go-javascript go-javascript-text go-data go-file go-view-source go-blob go-unknown go-empty go-relative go-unknown-tab go-unreadable-0 go-unreadable-1 go-unreadable-2":
        "/api/tabs/navigate doesn't look at the address, and notes it before anything loads",
    "typed-http-letters typed-not-sent":
        "whatever begins with the letters http is taken for a whole address",
    "typed-localhost typed-ipv6 typed-umlaut typed-cyrillic typed-capitals typed-question":
        "the toolbar's rule for what is an address is too narrow, and the rest is sent to the search engine",
    "typed-local-http":
        "always https, and no second try",
    "tls-lock":
        "the lock only depends on the address beginning with https",
    "basic-address basic-not-saved lookalike-user":
        "what stands before the @ of an address is shown and saved",
    # Downloads
    "download-plain download-no-type":
        "what the engine can't show is only saved if the server says that it is an attachment; else nothing happens at all",
    "download-long-name":
        "names are cut at 180 letters, not at the 255 bytes a file system takes",
    "download-long-ending":
        "the ending is cut off",
    "download-link-tab":
        "the empty tab stays",
    "download-close":
        "the download is dropped without a word",
    # Windows, links and the command line
    "window-print window-later window-blob window-bloblink":
        "only http(s) and about: addresses are passed on to the new tab; the rest is dropped",
    "window-many":
        "there is no limit for windows of the same site",
    "link-mailto-opens link-tel-opens":
        "no address is ever given to another program",
    "link-mailto link-tel link-unknown link-view-source":
        "an error takes the place of the page",
    "start-file start-file-running":
        "files are ignored, though wolflite.desktop says that WolfLite opens text/html",
    "start-not-unicode-running start-first-not-unicode":
        "std::env::args() panics",
    "start-long-70k":
        "over 64 KB: it says that WolfLite does not answer",
    "ads-no-folder":
        "ads are not blocked, and only the log says so",
}.items() for name in names.split()}
# ==============================================================================

BIN = os.path.abspath(sys.argv[1])
SHOTS = sys.argv[2] if len(sys.argv) > 2 else None
ONLY = sys.argv[3] if len(sys.argv) > 3 else ""
OWN = "wolf://localhost"
SITE, HANG, OTHER = "127.0.0.2", "127.0.0.3", "127.0.0.4"  # (127.0.0.1 counts as WolfLite's own)
PORTS = range(*map(int, os.environ.get("SMOKE_PORTS", "22400-22499").split("-")))
NOBODY = "22499"  # WOLFLITE_PORT: where an older WolfLite would be looked for, and none is (not 8090, where one might run)
direct = build_opener(ProxyHandler({}))  # (never by way of a proxy)
T = tempfile.mkdtemp(prefix="wl-fail-network-")
count = collections.Counter()
mended = []
began = time.time()


def check(name, what, ok, more=""):
    ok = bool(ok)
    known = KNOWN_FAILING.get(name)
    if ok:
        count["ok"] += 1
        if known and not known.startswith("not every time"):
            mended.append(name)
    else:
        count["known" if known else "FAIL"] += 1
    word = "ok           " if ok else "known failing" if known else "FAIL         "
    print(f"{word} {name}: {what}" + ("" if ok else f"  -- {known or ''} ({str(more)[:200 if known else 600]})"), flush=True)
    return ok


def limit(name, seconds=10):
    """How long to wait for what a check wants to see: not long, if it isn't expected to come."""
    return min(seconds, 2.5) if name in KNOWN_FAILING else seconds


def until(f, seconds=10):
    end = time.time() + seconds
    while not (r := f()) and time.time() < end:
        time.sleep(0.1)
    return r


# ---------------------------------------------------------------- cleaning up, whatever happens
started = []


def spawn(*a, **k):
    """A program in a process group of its own, all of which is ended with this test."""
    p = subprocess.Popen(*a, start_new_session=True, **k)
    started.append(p)
    return p


def end(p):
    try:
        os.killpg(p.pid, signal.SIGKILL)
    except ProcessLookupError:
        pass
    if p.poll() is None:
        p.wait()


@atexit.register
def clean():
    for s in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(s, signal.SIG_IGN)  # (not twice)
    for p in reversed(started):
        end(p)
    shutil.rmtree(T, ignore_errors=True)


for s in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
    signal.signal(s, lambda n, _: sys.exit(128 + n))


# ---------------------------------------------------------------- the websites
asked = []  # (host asked for, path)
over = threading.Event()  # lets go of all that hangs


def times(path, host=None): return sum(p == path and (host is None or h.startswith(host)) for h, p in list(asked))


class Site(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    timeout = 60

    def log_message(self, *a): pass

    def send_error(self, code, *a, **k):
        if code == 414:  # (longer than Python's server takes, but it was asked for)
            asked.append(("", "/too-long"))
        super().send_error(code, *a, **k)

    def give(self, body, code=200, kind="text/html; charset=utf-8", **more):
        body = body if isinstance(body, bytes) else body.encode()
        self.send_response(code)
        for k, v in {"Content-Type": kind, "Content-Length": str(len(body)), "Cache-Control": "no-store", **{k.replace("_", "-"): v for k, v in more.items()}}.items():
            self.send_header(k, v)
        self.end_headers()
        self.wfile.write(body)

    def raw(self, *parts):
        """Said as it is; a number is a pause. The connection is closed after it."""
        self.close_connection = True
        for p in parts:
            if isinstance(p, bytes):
                self.wfile.write(p)
                self.wfile.flush()
            else:
                over.wait(p)

    def reset(self):
        """Ends the connection the hard way."""
        self.close_connection = True
        self.connection.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
        os.close(self.connection.detach())

    def do_GET(self):
        path = self.path
        u = urlsplit(path)
        host = self.headers.get("Host", "")
        asked.append((u.hostname or host, u.path) if u.netloc else (host, path))
        f = PAGES.get(u.path)
        try:
            if callable(f):
                f(self)
            elif f is not None:
                self.give(f)
            else:
                self.give(f"<title>page {u.path.strip('/')}</title><p>hello")
        except (OSError, ValueError):
            self.close_connection = True


PAGES = {}


class Server(http.server.ThreadingHTTPServer):
    daemon_threads = True
    request_queue_size = 50
    def handle_error(self, *a): pass


def serve(host, handler=Site, tls=None):
    """A server on a free port; (server, port)."""
    for port in [*PORTS, 0]:
        try:
            s = Server((host, port), handler, bind_and_activate=True)
            break
        except OSError:
            pass
    if tls:
        s.socket = tls.wrap_socket(s.socket, server_side=True, do_handshake_on_connect=False)
    threading.Thread(target=s.serve_forever, daemon=True).start()
    return s, s.server_port


def free_port(host="127.0.0.1"):
    for port in [*PORTS, 0]:
        with socket.socket() as s:
            try:
                s.bind((host, port))
                return s.getsockname()[1]
            except OSError:
                pass


# ---------------------------------------------------------------- the screen and WolfLite
def display():
    """An X display of its own (a free number, which Xvfb chooses), and a message bus."""
    r, w = os.pipe()
    spawn(["Xvfb", "-displayfd", str(w), "-screen", "0", "1440x900x24", "-nolisten", "tcp"], pass_fds=[w], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    os.close(w)
    number = b""
    while not number.endswith(b"\n"):  # (it may come in pieces)
        more = select.select([r], [], [], 30)[0] and os.read(r, 20)
        if not more:
            sys.exit("FAIL: no X display")
        number += more
    os.environ["DISPLAY"] = ":" + number.decode().strip()
    os.close(r)
    bus = spawn(["dbus-daemon", "--session", "--nofork", "--print-address=1"], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
    os.environ["DBUS_SESSION_BUS_ADDRESS"] = bus.stdout.readline().strip()


def x(*a): return subprocess.run(["xdotool", *map(str, a)], capture_output=True, text=True).stdout.split()


def look(part="", *how):
    """What ImageMagick says of a part of the screen."""
    crop = ["-crop", part, "+repage"] if part else []
    return subprocess.run(f"import -window root png:- | convert png:- {' '.join(crop + list(how))}", shell=True, capture_output=True).stdout



class Wolf:
    def __init__(self, *args, data=None, home=None, wait=True, run=(), **more):
        self.data = data or tempfile.mkdtemp(prefix="data-", dir=T)
        self.home = home or tempfile.mkdtemp(prefix="home-", dir=T)
        own = tempfile.mkdtemp(prefix="run-", dir=T)
        self.port = free_port()
        self.env = {k: v for k, v in os.environ.items() if k != "WOLFLITE_HIDDEN" and not k.lower().endswith("_proxy") and not k.startswith("XDG_")}
        self.env |= {"HOME": self.home, "WOLFLITE_DATA_DIR": self.data, "XDG_RUNTIME_DIR": own, "WEBKIT_DISABLE_SANDBOX_THISISSAFE": "1", "WEBKIT_DISABLE_DMABUF_RENDERER": "1",
                     "LIBGL_ALWAYS_SOFTWARE": "1", "GDK_BACKEND": "x11", "NO_AT_BRIDGE": "1", "GTK_USE_PORTAL": "0", "LC_ALL": "C.UTF-8", "WOLFLITE_PORT": NOBODY, "WOLFLITE_TEST_HTTP": str(self.port), **more}
        self.log = os.path.join(self.home, "..", os.path.basename(self.home) + ".log")
        self.p = spawn([*run, BIN, *args], env=self.env, stdout=open(self.log, "w"), stderr=subprocess.STDOUT)
        if wait and not until(lambda: self.tabs() or self.p.poll() is not None, 40) or wait and self.p.poll() is not None:
            raise RuntimeError(f"WolfLite did not start (exit code {self.p.poll()}): " + self.said())

    def said(self): return open(self.log, errors="replace").read()[-1500:]

    def another(self, *args, seconds=20):
        """Started again while it runs: how that one ended (None: not at all)."""
        p = spawn([BIN, *args], env={k: v for k, v in self.env.items() if k != "WOLFLITE_TEST_HTTP"}, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        try:
            p.wait(seconds)
            return p.returncode
        except subprocess.TimeoutExpired:
            end(p)
            return None

    def api(self, path, timeout=8):
        try:
            return json.load(direct.open(f"http://127.0.0.1:{self.port}{path}", timeout=timeout))
        except Exception:
            return {}

    def tabs(self): return self.api("/api/tabs").get("tabs", [])
    def tab(self, i): return next(iter(self.api(f"/api/tabs?id={i}").get("tabs", [])), {})
    def front(self): return next((t for t in self.tabs() if t["active"]), {})
    def new(self, url): return self.api("/api/tabs/new?url=" + quote(url, safe=""))
    def open(self, url): return self.new(url).get("tab_id", 0)
    def close(self, i): return self.api(f"/api/tabs/close?id={i}")
    def go(self, i, url): return self.api(f"/api/tabs/navigate?id={i}&url=" + quote(url, safe=""))
    def act(self, what): return self.api("/api/tabs/action?action=" + what)
    def titled(self, i, title, seconds=10): return bool(until(lambda: self.tab(i).get("title") == title, seconds))
    def history(self): return [h["url"] for h in self.api("/api/history").get("items", [])]
    def alive(self): return self.p.poll() is None and bool(self.tabs())

    def page(self, name, seconds=10):
        """A new tab with an ordinary page that has loaded; its number (0: it did not)."""
        i = self.open(f"{W}/{name}")
        return i if self.titled(i, f"page {name}", seconds) else 0

    def shot(self, name):
        if SHOTS:
            subprocess.run(["import", "-window", "root", f"{SHOTS}/fail-network-{name}.png"])

    def quit(self, name):
        """Closes it, and says whether all was well with it to the end."""
        ok = self.alive()
        for n in range(1, 9):  # (all of its windows)
            self.api(f"/api/window/close?win={n}", 3) if self.p.poll() is None else 0
        try:
            self.p.wait(15)
        except subprocess.TimeoutExpired:
            pass
        code, said = self.p.poll(), open(self.log, errors="replace").read()
        end(self.p)
        bad = [l for l in said.splitlines() if "panicked" in l or "CRITICAL" in l]
        return check(name, "WolfLite never crashed, and closes with 0", ok and code == 0 and not bad, f"alive: {ok}, exit code: {code}, {bad[:3]}")


groups = []


def group(f):
    groups.append(f)
    return f


def picture(): return look("1200x300+0+90", "rgb:-")


def still(part=picture):
    """The picture once it has stopped changing."""
    last = [None]
    def same():
        was, last[0] = last[0], part()
        time.sleep(.3)
        return was == last[0] and was
    return until(same)


GOOD = []


def good(w):
    """An ordinary page in front, in a new tab, all drawn: what comes next can't be taken for what was there
    before. (its tab, its picture)"""
    i = w.page("good")
    if not GOOD:
        until(shown)
        GOOD.append(still())
    until(lambda: picture() == GOOD[0])
    return i, GOOD[0]


def shown(before=b""):
    """Does the page's part of the window say something, that is not what was there before?"""
    now = picture()
    return len(set(zip(now[::3], now[1::3], now[2::3]))) > 1 and now != before


def next_tab(w, seconds=15):
    """An ordinary page in another tab, which has to load whatever happened. The tab is closed again."""
    i = w.page("after", seconds)
    if i:
        w.close(i)
    return bool(i)


def click(): x("mousemove", 640, 500, "click", 1)


def click_grey():
    """On what is to be clicked in a page, once it is drawn (it is grey)."""
    until(lambda: look("1x1+640+500", "-depth", "8", "rgb:-") == b"\xdd\xdd\xdd")
    time.sleep(.3)
    click()


def type_address(text):
    bar = lambda: look("800x36+170+45", "rgb:-")
    click()
    idle = still(bar)
    x("key", "ctrl+l")
    until(lambda: bar() != idle)
    time.sleep(.4)  # (from here on the cursor blinks: there is nothing to compare)
    x("type", "--delay", "15" if text.isascii() else "80", text)  # (a letter that no key has takes a while)
    time.sleep(.5)
    x("key", "Return")


# ---------------------------------------------------------------- servers that never answer
def hang(r): over.wait(90)


HEAD = b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n"
PAGES |= {
    "/hang": hang, "/soon": lambda r: (over.wait(1), r.give("<title>SOON</title>x")),
    "/stall": lambda r: r.raw(HEAD + b"Content-Length: 100000\r\n\r\n<title>STALL</title><p>half", 90),
}


@group
def a_server_that_never_answers():
    w = Wolf()
    w.page("first")
    n = times("/hang")
    i = w.open(H + "/hang")
    until(lambda: times("/hang") > n)
    check("hang-other-tab", "a site that never answers doesn't keep the next tab from loading", w.page("ok", limit("hang-other-tab")), w.tabs())
    j = w.open(OWN + "/about")
    check("hang-own-page", "nor one of WolfLite's own pages", w.titled(j, "WolfLite — about", limit("hang-own-page")), w.tab(j))
    w.close(i)
    check("hang-closed-tab", "once that tab is closed, new ones load", w.page("later", limit("hang-closed-tab")), w.tabs())
    w.quit("hang-end")

    w = Wolf()
    w.page("first")
    i = w.open(H + "/soon")
    until(lambda: times("/soon"))
    w.close(i)
    check("closed-while-loading", "a tab that is closed while it still loads doesn't keep the next from loading", w.page("ok", limit("closed-while-loading")), w.tabs())
    w.quit("closed-end")

    w = Wolf()
    i = w.open(H + "/hang")
    until(lambda: times("/hang") > n + 1)
    w.go(i, W + "/escape")
    check("hang-leave-first", "a new address in a tab whose first page never answers", w.titled(i, "page escape", limit("hang-leave-first")), w.tab(i))
    w.quit("hang-leave-end")

    w = Wolf()
    i = w.page("start")
    w.go(i, H + "/hang")
    until(lambda: times("/hang") > n + 2)
    w.go(i, W + "/escape2")
    check("hang-leave-later", "and in one that showed a page before", w.titled(i, "page escape2"), w.tab(i))
    still()  # (all that came before is over)
    time.sleep(.5)
    i = w.open(H + "/stall")
    until(lambda: times("/stall"))
    check("stall-other-tab", "a page that stops halfway doesn't keep the next tab from loading", w.page("ok2", limit("stall-other-tab")), w.tabs())
    w.go(i, W + "/escape3")
    check("stall-leave", "and can be left", w.titled(i, "page escape3", limit("stall-leave")), w.tab(i))
    w.quit("stall-end")


# ---------------------------------------------------------------- pages that can't be loaded
def redirect(to): return lambda r: r.give("", 302, Location=to)


PAGES |= {
    "/loop": redirect("/loop"), "/to-file": redirect("file:///etc/passwd"), "/to-data": redirect("data:text/html,<title>D</title>x"), "/to-js": redirect("javascript:document.title='RAN'"),
    "/cut": lambda r: r.raw(HEAD + b"Content-Length: 100000\r\n\r\n<title>PART</title><p>half"),
    "/cut-chunked": lambda r: r.raw(HEAD + b"Transfer-Encoding: chunked\r\n\r\n1a\r\n<title>PART</title><p>half\r\n"),
    "/reset": lambda r: (r.raw(HEAD + b"Content-Length: 100000\r\n\r\n<title>PART</title><p>half", .2), r.reset()),
    "/204": lambda r: r.give("", 204),
    "/nonsense": lambda r: r.raw(b"\x00\xff\x01 not http at all \r\n\r\n"),
    "/file": lambda r: r.give("data", kind="application/zip", Content_Disposition="attachment; filename=f.zip"),
}


@group
def pages_that_fail():
    w = Wolf()
    down = free_port(SITE)
    fails = {"refused": f"http://{SITE}:{down}/back", "dns": "http://nowhere.invalid/", "redirect-loop": W + "/loop", "redirect-to-file": W + "/to-file", "redirect-to-data": W + "/to-data",
             "redirect-to-javascript": W + "/to-js", "cut-short": W + "/cut", "cut-chunked": W + "/cut-chunked", "reset-midway": W + "/reset", "nonsense": W + "/nonsense"}
    for name, url in fails.items():
        i, before = good(w)
        w.go(i, url)
        # (one that is sent on to something else may say that address)
        right = lambda t: t.get("url", "").startswith(url) or name.startswith("redirect-to")
        told = until(lambda: shown(before), limit(name + "-message"))
        t = w.tab(i)
        check(name + "-message", "from a page: something is said, and the address is the one that failed", told and right(t) and t.get("title") not in ("RAN", "D"), t)
        if name == "dns":
            w.shot("dns")
            check("failed-title", "a page that failed doesn't have the title of the one before", t.get("title") != "page good", t)
        good(w)
        i = w.open(url)
        told = until(lambda: shown(before), limit(name + "-message-first"))
        t = w.tab(i)
        check(name + "-message-first", "the same as the first page of a tab", told and right(t) and t.get("title") not in ("RAN", "D"), t)
        if not check(name + "-next", "and the next tab loads", next_tab(w, limit(name + "-next"))):
            w.quit(name + "-end")
            w = Wolf()
    check("redirect-count", "a redirect loop is given up in time", 2 < times("/loop") < 60, times("/loop"))
    i, before = good(w)
    w.go(i, "http://nowhere2.invalid/")
    until(lambda: shown(before))
    time.sleep(.3)
    went = [u for u in w.history() if "nowhere2" in u]
    check("failed-history", "a site that could not be reached is not in the history", not went, went)

    i, before = good(w)
    w.go(i, fails["refused"])
    until(lambda: shown(before))
    good(w)
    j = w.open(fails["refused"])
    until(lambda: shown(before))
    srv = Server((SITE, down), Site)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    w.act("reload")
    check("reload-first", "Reload tries a first page again once the site is back", w.titled(j, "page back", limit("reload-first")), w.tab(j))
    w.api(f"/api/tabs/activate?id={i}")
    until(lambda: w.front().get("id") == i)
    w.act("reload")
    check("reload-later", "and one that failed later", w.titled(i, "page back", limit("reload-later")), w.tab(i))
    w.quit("fail-end")


@group
def the_address_shown():
    w = Wolf()
    for name, path in (("no-content", "/204"), ("download", "/file")):
        i = w.page("a")
        n = times(path)
        w.go(i, W + path)
        until(lambda: times(path) > n)
        check(f"address-{name}", "the page stays, and so does its address", until(lambda: w.tab(i).get("url") == W + "/a", 5), w.tab(i))
    i, pic = good(w)
    opened = []
    for name, url in {"javascript": "javascript:document.title='RAN'", "javascript-text": "javascript:'<title>RAN</title>x'", "data": "data:text/html,<title>D</title>x", "file": "file:///etc/passwd", "view-source": f"view-source:{W}/a",
                      "blob": f"blob:{W}/1234", "unknown": "foo:bar", "empty": "", "relative": "example.invalid"}.items():
        r = w.go(i, url)
        until(lambda: w.tab(i).get("url") == W + "/good" and w.tab(i).get("title") != "page good", 1)  # (what should not come)
        t = w.tab(i)
        same = t.get("url") == W + "/good" and t.get("title") == "page good" and picture() == pic
        check(f"go-{name}", "not a web address: refused, and page and address stay", "error" in r and same, (r, t))
        opened += "error" not in w.new(url) and [name] or []
        if not same:
            w.close(i)
            i, pic = good(w)
    check("new-not-web", "none of these opens a new tab", not opened, opened)
    check("go-unknown-tab", "an address for a tab that isn't there is refused", "error" in w.go(987654, W + "/a"))
    for n, url in enumerate(("http://[::1", "http://a..b:99999/", "https://%zz/", "about:nonsense")):
        i, pic = good(w)
        r = w.go(i, url)
        ok = until(lambda: w.tab(i).get("url") == W + "/good" or shown(pic), limit(f"go-unreadable-{n}"))
        check(f"go-unreadable-{n}", f"{url}: an error, or the page and its address stay", "error" in r or ok and w.tab(i).get("url") == W + "/good" or shown(pic), (r, w.tab(i)))
        w.close(i)
        good(w)
        r = w.new(url)
        check(f"new-unreadable-{n}", f"{url} in a new tab: an error, there or in the page", "error" in r or until(lambda: shown(pic)), r)
        check(f"new-unreadable-{n}-next", "and the next tab loads", next_tab(w))
    w.quit("address-end")


@group
def pages_that_hold_on():
    """The browser's own buttons work whatever the page does."""
    PAGES["/sandbox"] = lambda r: r.give("<title>SANDBOX</title>x", Content_Security_Policy="default-src 'none'; sandbox")
    PAGES["/no-back"] = "<title>NOBACK</title><script>history.back=()=>{};History.prototype.back=()=>{};History.prototype.go=()=>{}</script>x"
    PAGES["/busy"] = "<title>BUSY</title>x<script>onload=()=>setTimeout(()=>{fetch('/is-busy');setTimeout(()=>{const t=Date.now();while(Date.now()-t<30000);},300)},300)</script>"
    w = Wolf()
    i = w.page("a")
    for name, path in (("sandbox", "/sandbox"), ("no-back", "/no-back")):
        w.go(i, W + path)
        w.titled(i, path[1:].replace("-", "").upper())
        if name == "sandbox":
            n = times(path)
            w.act("reload")
            check("sandbox-reload", "Reload works on a page that may not run scripts", until(lambda: times(path) > n, limit("sandbox-reload")))
            w.go(i, W + "/next")
            check("sandbox-go", "so does the address bar", w.titled(i, "page next", limit("sandbox-go")), w.tab(i))
            w.close(i)
            i = w.page("a")
            w.go(i, W + path)
            w.titled(i, "SANDBOX")
        w.act("back")
        check(name + "-back", "and Back" if name == "sandbox" else "Back works though the page has replaced history.back", w.titled(i, "page a", limit(name + "-back")), w.tab(i))
        w.close(i)
        i = w.page("a")
    w.go(i, H + "/busy")
    until(lambda: times("/is-busy"))
    time.sleep(.6)
    w.go(i, W + "/next")
    check("busy-go", "a page that is busy for ever can be left for another site", w.titled(i, "page next", limit("busy-go")), w.tab(i))
    check("busy-next", "and other tabs load", next_tab(w))
    w.close(i)
    w.quit("hold-end")


# ---------------------------------------------------------------- what is typed
@group
def addresses_typed():
    # (Everything goes to our own server, as a proxy: nothing is really looked up.)
    w = Wolf(http_proxy=W, https_proxy=W, no_proxy=SITE)
    PAGES["/dir/page"] = "<title>DIR</title>x"
    i = w.open(W + "/dir/page")
    w.titled(i, "DIR")
    went = True
    for name, text, want in (("http-letters", "httpbin.org", r"https?://httpbin\.org(/|$)"), ("localhost", "localhost:3000", r"https?://localhost:3000(/|$)"), ("ipv6", "[::1]:8080", r"https?://\[::1\]:8080(/|$)"),
                             ("umlaut", "münchen.de", r"https?://(münchen|xn--mnchen-3ya)\.de(/|$)"), ("cyrillic", "пример.рф", r"https?://(пример\.рф|xn--e1afmkfd\.xn--p1ai)(/|$)"), ("capitals", "HTTP://EXAMPLE.COM/x", r"(?i)http://example\.com/x"),
                             ("question", "example.com?q=1", r"https?://example\.com/?\?q=1")):
        was = w.tab(i).get("url", "")
        type_address(text)
        until(lambda: w.tab(i).get("url") != was, 5)
        now = w.tab(i).get("url", "")
        went = went and now != was
        check("typed-" + name, f"{text}, typed as an address, opens that", re.match(want, now), now)
        w.close(i)
        i = w.open(W + "/dir/page")
        w.titled(i, "DIR")
    wrong = [p for h, p in asked if p.startswith("/dir/") and p != "/dir/page"]
    check("typed-not-sent", "and is not asked of the site that was open", went and not wrong, (went, wrong))
    type_address(f"{SITE}:{PORT}/local")
    check("typed-local-http", "an address in the local network without https opens by http", w.titled(i, "page local", limit("typed-local-http")), w.tab(i))
    w.quit("typed-end")


# ---------------------------------------------------------------- certificates
def certificates():
    """An authority and what it signed, and a hosts file: {name: context}."""
    d = tempfile.mkdtemp(prefix="tls-", dir=T)
    open(d + "/ca.conf", "w").write("[ca]\ndefault_ca=x\n[x]\ndatabase=index\nserial=serial\nnew_certs_dir=.\ndefault_md=sha256\npolicy=p\ncopy_extensions=copy\nunique_subject=no\nx509_extensions=e\n"
                                    "[p]\ncommonName=supplied\n[e]\nbasicConstraints=CA:FALSE\n[req]\ndistinguished_name=n\n[n]\n")
    open(d + "/index", "w").close()
    open(d + "/serial", "w").write("1000")
    run = lambda c: subprocess.run("openssl " + c, shell=True, cwd=d, check=True, capture_output=True)
    run("req -config ca.conf -x509 -newkey rsa:2048 -nodes -keyout ca.key -out ca.pem -days 2 -subj '/CN=WolfLite test' -addext basicConstraints=critical,CA:TRUE -addext keyUsage=critical,keyCertSign,cRLSign")
    day = lambda n: time.strftime("%Y%m%d%H%M%SZ", time.gmtime(time.time() + n * 86400))
    made = {}
    for name, host, start, stop in (("good", "secure.test", -2, 30), ("expired", "secure.test", -30, -2), ("not-yet", "secure.test", 20, 30), ("wrong-host", "other.test", -2, 30), ("self-signed", "secure.test", 0, 1)):
        if name == "self-signed":
            run(f"req -config ca.conf -x509 -newkey rsa:2048 -nodes -keyout {name}.key -out {name}.pem -days 1 -subj /CN={host} -addext subjectAltName=DNS:{host},IP:{SITE}")
        else:
            run(f"req -config ca.conf -newkey rsa:2048 -nodes -keyout {name}.key -out {name}.csr -subj /CN={host} -addext subjectAltName=DNS:{host}")
            run(f"ca -batch -config ca.conf -keyfile ca.key -cert ca.pem -in {name}.csr -out {name}.pem -startdate {day(start)} -enddate {day(stop)}")
        made[name] = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        made[name].load_cert_chain(f"{d}/{name}.pem", f"{d}/{name}.key")
    open(d + "/hosts", "w").write(f"127.0.0.1 localhost\n{SITE} secure.test\n{OTHER} insecure.test\n")
    # What only this WolfLite sees: our authority is trusted, and our names lead to us
    sees = f"mount --bind {d}/ca.pem /etc/ssl/certs/ca-certificates.crt && mount --bind {d}/hosts /etc/hosts && exec \"$@\""
    return made, next(([*u, "sh", "-c", sees, "sh"] for u in (["unshare", "-m"], ["unshare", "-rm"]) if not subprocess.run([*u, "sh", "-c", sees, "sh", "true"], capture_output=True).returncode), None)


LOCK = "20x24+166+61"  # where the lock is


@group
def certificates_and_mixed_content():
    made, private = certificates()
    PAGES["/secret"] = "<title>SECRET</title>secret"
    ports = {name: serve(SITE, tls=c)[1] for name, c in made.items()}
    http = f"http://insecure.test:{serve(OTHER)[1]}"
    w = Wolf(run=private or [])
    host, trusted = ("secure.test", b"") if private else (SITE, b"")
    if private:
        w.page("plain")
        plain = still(lambda: look(LOCK, "rgb:-"))
        i = w.open(f"https://secure.test:{ports['good']}/secret")
        check("tls-good", "a good certificate: the page opens (or the rest would prove nothing)", w.titled(i, "SECRET"), w.tab(i))
        lock = lambda: look(LOCK, "rgb:-")
        until(lambda: lock() != plain)
        trusted = still(lock)
        w.shot("tls-good")
    else:
        skip("tls-good, -expired, -not-yet, -wrong-host, -lock, mixed-content", "needs a mount namespace of its own (unshare -m), for a test authority")
    for name in ("self-signed", "expired", "not-yet", "wrong-host") if private else ("self-signed",):
        url = f"https://{host}:{ports[name]}/secret-{name}"
        PAGES[urlsplit(url).path] = PAGES["/secret"]
        i, before = good(w)
        w.go(i, url)
        told = until(lambda: shown(before))
        good(w)
        j = w.open(url)
        told = told and until(lambda: shown(before))
        got = times(urlsplit(url).path)
        check("tls-" + name, "refused with a message, and nothing is asked for or shown", told and not got and "SECRET" not in (w.tab(i).get("title"), w.tab(j).get("title")), (told, got, w.tab(i), w.tab(j)))
        time.sleep(.4)
        if trusted and name == "self-signed":
            w.shot("tls-refused")
            check("tls-lock", "the address bar doesn't show the lock of a secure connection then", trusted and not until(lambda: lock() == trusted, 2))
        check(f"tls-{name}-next", "and the next tab loads", next_tab(w))
    if private:
        PAGES["/mixed"] = f"<title>MIXED</title><script src='{http}/mixed-script'></script><iframe src='{http}/mixed-frame'></iframe><script>fetch('{http}/mixed-fetch').catch(()=>0)</script><img src='/mixed-done'>"
        PAGES["/mixed-image"] = f"<title>MIXEDIMAGE</title><img src='{http}/mixed-picture' onload=\"document.title='LOADED'\" onerror=\"document.title='BLOCKED'\">"
        PAGES["/mixed-picture"] = lambda r: r.give(b"GIF89a\1\0\1\0\x80\0\0\0\0\0\xff\xff\xff!\xf9\4\1\0\0\0\0,\0\0\0\0\1\0\1\0\0\2\2D\1\0;", kind="image/gif")
        i = w.open(f"https://secure.test:{ports['good']}/mixed")
        ran = w.titled(i, "MIXED") and until(lambda: times("/mixed-done"))
        time.sleep(1)
        got = [p for _, p in asked if p in ("/mixed-script", "/mixed-frame", "/mixed-fetch")]
        check("mixed-active", "a secure page can't load scripts, frames and data by http", ran and not got, (ran, got))
        i = w.open(f"https://secure.test:{ports['good']}/mixed-image")
        end_ = until(lambda: w.tab(i).get("title") in ("LOADED", "BLOCKED") and w.tab(i)["title"])
        time.sleep(.5)
        check("mixed-lock", "with a picture that came by http, the address bar doesn't show the lock", end_ == "BLOCKED" or end_ == "LOADED" and trusted and not until(lambda: lock() == trusted, 2), end_)
    w.quit("tls-end")


# ---------------------------------------------------------------- passwords
@group
def passwords():
    right = "Basic " + base64.b64encode(b"user:geheim").decode()
    PAGES["/basic"] = lambda r: r.give("<title>INSIDE</title>x") if r.headers.get("Authorization") == right else r.give("<title>DENIED</title>denied", 401, WWW_Authenticate='Basic realm="x"')
    ports = [serve(OTHER)[1] for _ in range(3)]  # (a port each: the engine remembers a password)

    def dialog(w, port):
        i = w.page("a")
        time.sleep(.3)
        light = look("1x1+30+700", "rgb:-")
        w.go(i, f"http://{OTHER}:{port}/basic")
        return i, until(lambda: look("1x1+30+700", "rgb:-") != light, 6)  # (the page goes dark behind it)
    w = Wolf()
    i, there = dialog(w, ports[0])
    w.shot("password")
    check("basic-asks", "a site with a password: WolfLite asks for it", there)
    x("mousemove", 650, 455, "click", 1)
    x("type", "--delay", "20", "user")
    x("key", "Tab")
    x("type", "--delay", "20", "geheim")
    x("key", "Return")
    check("basic-right", "the right one opens the page", w.titled(i, "INSIDE", 6), w.tab(i))
    i, there = dialog(w, ports[1])
    time.sleep(.3)
    x("mousemove", 580, 580, "click", 1)
    check("basic-cancel", "Cancel shows what the site says without it", there and w.titled(i, "DENIED", 6), w.tab(i))
    i = w.open(f"http://user:geheim@{OTHER}:{ports[2]}/basic")
    until(lambda: w.tab(i).get("title") in ("INSIDE", "DENIED"), 5)
    check("basic-address", "a password in an address is not shown", "geheim" not in json.dumps([w.tabs(), w.api("/api/history")]), w.tab(i))
    w.go(i, W + "/a")
    w.titled(i, "page a", 5)
    i = w.open(f"http://user:geheim@{OTHER}:{ports[2]}/basic")
    time.sleep(1)
    w.quit("basic-end")
    kept = [f for f in glob.glob(w.data + "/*.json") if "geheim" in open(f, errors="replace").read()]
    check("basic-not-saved", "nor kept in WolfLite's files", os.path.exists(w.data) and not kept, kept)

    w = Wolf()
    i = w.open(f"http://{OTHER}:{ports[1]}/basic")
    until(lambda: times("/basic", f"{OTHER}:{ports[1]}") > 1, 3)
    check("basic-other-tab", "a tab that waits for a password doesn't keep others from loading", w.page("b", limit("basic-other-tab")), w.tabs())
    end(w.p)


# ---------------------------------------------------------------- downloads
def attachment(name, body=b"data", kind="application/octet-stream"):
    return lambda r: r.give(body, kind=kind, **({"Content_Disposition": "attachment; " + name} if name else {}))


BIG = b"HTTP/1.1 200 OK\r\nContent-Type: application/zip\r\nContent-Disposition: attachment; filename=%s.zip\r\nContent-Length: 10000000\r\n\r\n"


@group
def downloads():
    PAGES.update({
        "/d/long": attachment("filename*=UTF-8''" + quote("あ" * 120 + ".pdf")), "/d/long-ascii": attachment("filename=" + "a" * 300 + ".pdf"), "/d/up": attachment('filename="../../up.txt"'),
        "/d/dot": attachment('filename="."', b"dot"), "/d/hidden": attachment('filename="..%2f..%2fslash.txt"'), "/d/none": attachment("", b"\0\1\2none"), "/d/pack.zip": attachment("", b"PK\3\4none", "application/zip"), "/d/empty": attachment("filename=empty.txt", b""),
        "/d/tar": lambda r: (over.wait(.7), attachment("filename=a.tar.gz", r.path.encode())(r)),
        "/d/cut": lambda r: r.raw(BIG % b"cut", b"x" * 1000000, .5), "/d/reset": lambda r: (r.raw(BIG % b"reset", b"x" * 1000000, .5), r.reset()), "/d/slow": lambda r: r.raw(BIG % b"slow", *[b"x" * 50000, .5] * 160),
        "/blank-link": "<title>LINK</title><a target=_blank href=/d/linked style='position:fixed;inset:0;font-size:90px;background:#ddd'>file</a>", "/d/linked": attachment("filename=linked.txt"),
    })
    w = Wolf()
    folder = w.home + "/Downloads"
    files = lambda: {f: os.path.getsize(f"{folder}/{f}") for f in os.listdir(folder)} if os.path.isdir(folder) else {}
    i = w.page("a")

    def fetch(path, seconds=8):
        """What came of it, once it is there."""
        had = files()
        w.go(i, W + path)
        until(lambda: times(path))
        until(lambda: any(not f.endswith(".wkdownload") for f in files().keys() - had.keys()), seconds)
        return sorted(files().keys() - had.keys())
    new = fetch("/d/long", limit("download-long-name"))
    check("download-long-name", "a long Japanese name: saved, and it still ends in .pdf", len(new) == 1 and new[0].endswith(".pdf"), new)
    new = fetch("/d/long-ascii")
    check("download-long-ending", "a name of 300 letters: shortened, and it still ends in .pdf", len(new) == 1 and new[0].endswith(".pdf"), [n[-20:] for n in new])
    new = [fetch(p) for p in ("/d/up", "/d/dot", "/d/hidden", "/d/empty")]
    check("download-odd-names", "../../, a dot, an empty file: all saved, in the folder", all(len(n) == 1 for n in new) and not glob.glob(T + "/up.txt") and set(os.listdir(w.home)) & {"up.txt", "slash.txt"} == set(), new)
    new = fetch("/d/pack.zip", limit("download-plain"))
    check("download-plain", "a .zip that the server sends without saying that it is a download: saved, not dropped without a word", new == ["pack.zip"], new)
    new = fetch("/d/none", limit("download-no-type"))
    check("download-no-type", "nor is one whose kind isn't known", len(new) == 1, new)
    had = files()
    w.go(i, W + "/d/tar?1")
    w.open(W + "/d/tar?2")
    until(lambda: len(files()) - len(had) == 2 and not any(f.endswith(".wkdownload") for f in files()), 6)
    got = {f: open(f"{folder}/{f}").read() for f in files().keys() - had.keys()}
    check("download-same-name", "two of the same name at once: both are saved, neither replaced", sorted(got.values()) == ["/d/tar?1", "/d/tar?2"] and all(f.endswith(".tar.gz") for f in got), got)

    j = w.open(W + "/blank-link")
    w.titled(j, "LINK")
    n = len(w.tabs())
    click_grey()
    until(lambda: "linked.txt" in files(), 5)
    check("download-link-saved", "a link to a file that wants a tab of its own: saved", "linked.txt" in files(), files())
    check("download-link-tab", "and no empty tab is left", until(lambda: len(w.tabs()) == n, limit("download-link-tab")), w.tabs()[-1:])

    for name in ("cut", "reset"):
        until(lambda: not said_below(), 15)  # (the line about the one before is there for 10 s)
        w.go(i, W + "/d/" + name)
        until(lambda: times("/d/" + name))
        w.api(f"/api/tabs/activate?id={i}")
        told = until(said_below, 6)
        left = lambda: [f for f in files() if f.startswith(name)]
        until(lambda: not left(), 3)
        w.shot("download-" + name)
        left = left()
        check(f"download-{name}", "one that breaks off: it is said, and no half file is left", told and not left, (told, left))
    check("download-next", "and the next tab loads", next_tab(w))
    n = len(w.tabs())
    w.go(i, W + "/d/slow")
    until(lambda: [f for f in files() if f.startswith("slow")], 5)
    w.api("/api/window/close")
    until(lambda: w.p.poll() is not None, 3)
    asks = w.p.poll() is None or files().get("slow.zip") == 10000000
    check("download-close", "closing the window during a download asks first, or lets it finish", asks, (w.p.poll(), files().get("slow.zip.wkdownload")))
    check("download-close-half", "no half file has the name of the whole one", files().get("slow.zip") in (None, 10000000), files())
    end(w.p)

    home = tempfile.mkdtemp(prefix="home-", dir=T)
    open(home + "/Downloads", "w").write("a file, not a folder")
    w = Wolf(home=home)
    i = w.page("a")
    w.go(i, W + "/d/up")
    check("download-no-folder", "a folder that can't be written to: it is said", until(said_below, limit("download-no-folder")))
    check("download-no-folder-file", "and what is in its place is left alone", open(home + "/Downloads").read() == "a file, not a folder")
    w.quit("download-end")


def said_below():
    """Is there a line about a download? (Something not white in the corner)"""
    return float(look("300x30+960+795", "-colorspace", "Gray", "-format", "'%[fx:standard_deviation]'", "info:") or 0) > 0.01


# ---------------------------------------------------------------- windows and links
@group
def windows_and_links():
    all_over = "style='position:fixed;inset:0;background:#ddd;font-size:90px'"
    PAGES.update({
        "/w/print": f"<title>p</title><div {all_over} onclick=\"const w=window.open('');w&&w.document.write('<title>PRINT</title>x')\">x</div>",
        "/w/later": f"<title>p</title><div {all_over} onclick=\"const w=window.open('');setTimeout(()=>w.location='/w/target',800)\">x</div>",
        "/w/target": "<title>TARGET</title>x",
        "/w/blob": f"<title>p</title><div {all_over} onclick=\"window.open(URL.createObjectURL(new Blob(['<title>BLOB</title>x'],{{type:'text/html'}})))\">x</div>",
        "/w/bloblink": f"<title>p</title><a id=a target=_blank {all_over}>x</a><script>a.href=URL.createObjectURL(new Blob(['<title>BLOBLINK</title>x'],{{type:'text/html'}}))</script>",
        "/w/plain": f"<title>p</title><div {all_over} onclick=\"window.open('/w/target')\">x</div>",
        "/w/many": f"<title>p</title><div {all_over} onclick=\"for(let i=0;i<10;i++)window.open('/w/target')\">x</div>",
    })
    home = tempfile.mkdtemp(prefix="home-", dir=T)
    os.makedirs(home + "/.local/share/applications")
    os.makedirs(home + "/.config")
    open(home + "/handler", "w").write(f"#!/bin/sh\necho \"$1\" >> {home}/handled\n")
    os.chmod(home + "/handler", 0o755)
    open(home + "/.local/share/applications/mail.desktop", "w").write(f"[Desktop Entry]\nType=Application\nName=Mail\nExec={home}/handler %u\nMimeType=x-scheme-handler/mailto;x-scheme-handler/tel;\n")
    open(home + "/.config/mimeapps.list", "w").write("[Default Applications]\nx-scheme-handler/mailto=mail.desktop\nx-scheme-handler/tel=mail.desktop\n")
    w = Wolf(home=home)

    def clicked(path, title="p"):
        i = w.open(W + path)
        w.titled(i, title)
        click_grey()
        return i
    for name, title, what in (("plain", "TARGET", "a script's window.open"), ("print", "PRINT", "an empty window that a script writes into"), ("later", "TARGET", "an empty window that is sent somewhere later"),
                              ("blob", "BLOB", "a window with what the page made itself (blob:)"), ("bloblink", "BLOBLINK", "a link to that")):
        n = {t["id"] for t in w.tabs()}
        i = clicked("/w/" + name)
        there = lambda: [t for t in w.tabs() if t["title"] == title and t["id"] not in n] or x("search", "--onlyvisible", "--name", f"^{title}$")
        check("window-" + name, f"{what}: it opens, in a tab or window", until(there, limit("window-" + name)), w.tabs()[-2:])
        for t in w.tabs():
            if t["id"] not in n: w.close(t["id"])
    for name, href in {"mailto": "mailto:someone@example.invalid", "tel": "tel:123", "unknown": "foobar:x", "file": "file:///etc/passwd", "view-source": f"view-source:{W}/a", "data": "data:text/html,<title>D</title>x"}.items():
        PAGES[f"/l/{name}"] = f"<title>p</title><a href='{href}' style='position:fixed;left:0;right:0;bottom:0;top:200px;background:#ddd'>x</a><h1>The page {name}"
        i = w.open(f"{W}/l/{name}")
        w.titled(i, "p")
        until(lambda: look("1x1+640+500", "-depth", "8", "rgb:-") == b"\xdd\xdd\xdd")
        pic = look("1200x150+0+100", "rgb:-")
        click_grey()
        if name in ("mailto", "tel"):
            check(f"link-{name}-opens", "goes to the program for it", until(lambda: os.path.exists(home + "/handled") and href in open(home + "/handled").read(), limit(f"link-{name}-opens")))
        else:
            time.sleep(1)
        w.shot("link-" + name)
        check(f"link-{name}", f"a link to {name}: the page it is in is not lost", w.tab(i).get("url") == f"{W}/l/{name}" and look("1200x150+0+100", "rgb:-") == pic, w.tab(i))
    check("link-next", "and the next tab loads", next_tab(w))
    n = len(w.tabs()) + 1
    clicked("/w/many")
    until(lambda: len(w.tabs()) - n > 4, 2)
    time.sleep(.5)
    check("window-many", "a click that opens ten windows gets a few at most", len(w.tabs()) - n <= 4, len(w.tabs()) - n)
    w.quit("window-end")


# ---------------------------------------------------------------- the command line
@group
def the_command_line():
    local = T + "/local.html"
    open(local, "w").write("<title>LOCAL</title>x")
    w = Wolf("file://" + local)
    check("start-file", "an HTML file as the first start opens", until(lambda: any(t["title"] == "LOCAL" for t in w.tabs()), limit("start-file")), w.tabs())
    code = w.another(local)
    check("start-file-running", "and while it runs", code == 0 and until(lambda: any(t["title"] == "LOCAL" for n in (1, 2, 3) for t in w.api(f"/api/tabs?win={n}").get("tabs", [])), limit("start-file-running")), code)
    everywhere = lambda: [t for n in range(1, 9) for t in w.api(f"/api/tabs?win={n}").get("tabs", [])]
    code = w.another(b"http://127.0.0.2:%d/\xff" % PORT)
    check("start-not-unicode-running", "an address that isn't Unicode, while it runs", code == 0, code)
    code = w.another(OWN + "/api/history/clear", OWN + "/settings")
    check("start-own-page", "wolf: from outside opens nothing of WolfLite's", code == 0 and not any("settings" in t["url"] or "/api/" in t["url"] for t in everywhere()), (code, everywhere()))
    for name, size in (("30k", 30000), ("70k", 70000)):
        n = len(asked)
        code = w.another(f"{W}/long?q=" + "a" * size, seconds=limit("start-long-" + name))
        check("start-long-" + name, f"an address of {name} from another program opens", code == 0 and until(lambda: any(p == "/too-long" or p.startswith("/long") and len(p) > size for _, p in asked[n:])), code)
    w.quit("start-end")
    too_long = times("/too-long")
    for name, arg, ok in (("not-unicode", b"\xff", lambda w: until(lambda: w.front().get("title") == "WolfLite start")), ("unreadable", "http://[::1", lambda w: next_tab(w)), ("long", f"{W}/long70?q=" + "a" * 70000, lambda w: until(lambda: times("/too-long") > too_long)),
                          ("wolf", OWN + "/api/history/clear", lambda w: until(lambda: w.front().get("title") == "WolfLite start"))):
        w = Wolf(arg, wait=False)
        up = until(lambda: w.tabs() or w.p.poll() is not None, 20) and w.p.poll() is None
        check("start-first-" + name, "as the first start: WolfLite starts and is of use", up and ok(w), (w.p.poll(), w.said()[-300:]))
        end(w.p)


@group
def odd_and_lookalike_addresses():
    begin = lambda: Wolf(http_proxy=W, https_proxy=W, no_proxy=SITE)
    w = begin()
    w.page("visited")
    had = w.history()
    j = w.page("from")
    for url in (OWN + "/api/history/clear", "WOLF://localhost/api/history/clear", "wolf://localhost/../api/history/clear", "wolf://localhost/./api/history/clear", "wolf://localhost//api/history/clear", "wolf://localhost/%61pi/history/clear",
                "wolf://localhost/x/..%2fapi/history/clear", "wolf://evil/api/history/clear", "wolf:/api/history/clear", "wolf://localhost\\api/history/clear", "wolf://localhost:80/api/history/clear", "wolf://user@localhost/api/history/clear"):
        w.go(j, url)
        w.new(url)
        time.sleep(.2)
    check("own-odd", "no spelling of a wolf: address does anything under /api/", had and set(had) <= set(w.history()), (had, w.history()[-3:]))
    w.quit("own-odd-end")
    w = begin()
    w.page("visited")
    w.new("wolf://localhost/../nothing")
    check("own-odd-next", "nor keeps the next tab from loading", next_tab(w, limit("own-odd-next")), w.tabs()[-1:])
    w.quit("own-odd-next-end")
    w = begin()
    good(w)
    r = w.new(OWN + "/nothing-here")
    check("own-not-found", "a page of its own that isn't there: refused, or said", "error" in r or until(lambda: shown(GOOD[0]), limit("own-not-found")), r)
    check("own-not-found-next", "and the next tab loads", next_tab(w, limit("own-not-found-next")), w.tabs()[-1:])
    w.quit("own-not-found-end")
    w = begin()
    for name, url, host in (("cyrillic", "http://раypal.com/", "xn--ypal-43d9g.com"), ("whole-name", "http://аррӏе.com/", "xn--80ak6aa92e.com")):
        i = w.open(url)
        until(lambda: w.tab(i).get("title", "").startswith("page"), 5)
        check("lookalike-" + name, "a name that only looks like another is shown in its xn-- form", host in w.tab(i).get("url", ""), w.tab(i))
    i2 = w.open(f"http://www.paypal.com@{SITE}:{PORT}/user-part")
    w.titled(i2, "page user-part")
    check("lookalike-user", "nor is a name that only stands before the real one shown", "paypal" not in w.tab(i2).get("url", "paypal"), w.tab(i2))
    r = w.new(f"http://{SITE}:{PORT}/\u202egnp.exe")
    t = until(lambda: (lambda t: t.get("title", "").startswith("page") and t)(w.tab(r.get("tab_id", 0))), 5) or w.tab(r.get("tab_id", 0))
    check("lookalike-backwards", "a sign that turns text around is not shown as it is", "error" in r or t and "\u202e" not in t["url"], t)
    w.quit("odd-end")


# ---------------------------------------------------------------- proxies, and the ad-block rules
@group
def proxies():
    dead = f"http://127.0.0.1:{free_port()}"
    w = Wolf(http_proxy=dead, https_proxy=dead, no_proxy="")
    check("proxy-own", "with a proxy that refuses, WolfLite's own pages work", until(lambda: w.front().get("title") == "WolfLite start"), w.tabs())
    for s in ("http", "https"):
        w.titled(w.open(OWN + "/about"), "WolfLite — about")
        own = still()
        i = w.open(f"{s}://example.invalid/")
        check(f"proxy-refuses-{s}", "a site: something is said, and the address stays", until(lambda: shown(own), limit(f"proxy-refuses-{s}")) and w.tab(i).get("url") == f"{s}://example.invalid/", w.tab(i))
    w.quit("proxy-end")
    for code in (502, 407):
        class Refuses(Site):
            def do_GET(self): self.give(f"<title>PROXY {code}</title>no", code, **({"Proxy_Authenticate": 'Basic realm="p"'} if code == 407 else {}))
            def do_CONNECT(self): self.do_GET()
        p = f"http://{OTHER}:{serve(OTHER, Refuses)[1]}"
        w = Wolf(http_proxy=p, https_proxy=p, no_proxy="")
        until(lambda: w.front().get("title") == "WolfLite start")
        own = still()
        w.open("https://example.invalid/")
        check(f"proxy-{code}", f"one that answers {code}: something is said", until(lambda: shown(own), limit(f"proxy-{code}")))
        w.quit(f"proxy-{code}-end")


@group
def the_ad_block_rules():
    PAGES["/ads"] = "<title>ADS</title><img src=http://ad.doubleclick.net/x.gif><script src=http://ad.doubleclick.net/x.js></script><img src=http://fine.test/fine.gif>"
    PAGES["/ads-later"] = "<title>ADS</title><script>setTimeout(()=>{for(const h of ['ad.doubleclick.net','fine.test'])new Image().src='http://'+h+'/later.gif'},300)</script>"
    ads = lambda: sum("doubleclick" in h for h, _ in asked)
    fine = lambda: sum("fine.test" in h for h, _ in asked)
    proxy = {"http_proxy": W, "https_proxy": W, "no_proxy": ""}

    def blocks(w):
        """(did the page run, was the ad asked for)"""
        until(lambda: glob.glob(w.data + "/webview/filters/*"), 10)
        w.page("a")
        a, f = ads(), fine()
        w.open("http://site.test/ads-later")
        ran = until(lambda: fine() > f, 8)
        time.sleep(.5)
        return bool(ran), ads() - a
    a, f = ads(), fine()
    w = Wolf("http://site.test/ads", **proxy)
    until(lambda: fine() > f)
    time.sleep(.5)
    check("ads-first-page", "ads are blocked on the very first page already", fine() > f and ads() == a, (fine() - f, ads() - a))
    r = blocks(w)
    check("ads-blocked", "and later", r == (True, 0), r)
    w.quit("ads-end")
    kept = [f for f in glob.glob(w.data + "/webview/filters/**", recursive=True) if os.path.isfile(f)]
    for f in kept:
        open(f, "wb").write(os.urandom(5000))
    w = Wolf(data=w.data, **proxy)
    time.sleep(1)
    r = blocks(w)
    check("ads-corrupt", "compiled rules that are damaged are made anew", kept and r == (True, 0), (kept, r))
    w.quit("ads-corrupt-end")
    shutil.rmtree(w.data + "/webview/filters")
    open(w.data + "/webview/filters", "w").write("in the way")
    w = Wolf(data=w.data, **proxy)
    r = blocks(w)
    check("ads-no-folder", "with a file in the way of their folder, ads are still blocked", r == (True, 0), (r, w.said()[-200:]))
    w.quit("ads-no-folder-end")


# ---------------------------------------------------------------- too much of everything
@group
def too_much():
    def endless(r):
        r.raw(HEAD + b"Connection: close\r\n\r\n<title>ENDLESS</title>")
        while not over.wait(.05): r.wfile.write(b"<p>more" * 500)

    def headers(r):
        r.raw(HEAD + b"".join(b"X-%d: %s\r\n" % (n, b"y" * 100) for n in range(10000)) + b"Content-Length: 25\r\n\r\n<title>HEADERS</title>many")
    PAGES.update({
        "/m/endless": endless, "/m/headers": headers, "/m/header": lambda r: r.raw(HEAD + b"X: " + b"y" * 1000000 + b"\r\nContent-Length: 20\r\n\r\n<title>HEADER</title>"),
        "/m/big": lambda r: r.give("<title>BIG</title>" + "<p>" + "text " * 6000000), "/m/title": lambda r: r.give("<title>" + "T" * 5000000 + "</title>x"),
        "/m/push": "<title>PUSH</title><script>let n=0;const t=setInterval(()=>{history.pushState(0,'','/m/push?'+n+'b'.repeat(500000));document.title='P'+n;if(++n>30){clearInterval(t);document.title='PUSHED'}},30)</script>",
    })
    w = Wolf()

    def quick():
        t = time.time()
        return w.tabs() and time.time() - t < 2
    for name in ("header", "headers", "big", "title"):
        i = w.open(W + "/m/" + name)
        until(lambda: w.tab(i).get("title") not in ("", "New Tab") or shown(), 10)
        check("much-" + name, {"header": "a header of 1 MB", "headers": "10,000 headers", "big": "a page of 30 MB", "title": "a title of 5 MB"}[name] + ": the toolbar goes on, and so do other tabs", quick() and len(w.tab(i).get("title", "")) <= 200 and next_tab(w, 15), w.tab(i).get("title", "")[:300])
        w.close(i)
    i = w.open(W + "/m/push")
    check("much-pushstate", "a page that keeps changing its long address: the toolbar goes on", w.titled(i, "PUSHED", 20) and quick(), w.tab(i).get("title"))
    w.close(i)
    i = w.open(W + "/m/endless")
    w.titled(i, "ENDLESS")
    check("much-endless", "a page without end: the next tab loads all the same", next_tab(w, limit("much-endless")))
    w.close(i)
    check("much-endless-closed", "and once it is closed", next_tab(w, limit("much-endless-closed")))
    w.quit("much-end")
    size = {os.path.basename(f): os.path.getsize(f) for f in glob.glob(w.data + "/*.json")}
    check("much-saved", "WolfLite's files stay small after all that", size and max(size.values()) < 2_000_000, size)


@group
def a_page_whose_process_dies():
    w = Wolf()
    w.page("other")

    def web():
        """The web processes of this WolfLite."""
        of = {}
        for f in glob.glob("/proc/[0-9]*/stat"):
            try:
                s = open(f).read()
                of[int(f.split("/")[2])] = (s[s.index("(") + 1:s.rindex(")")], int(s[s.rindex(")"):].split()[3]))
            except OSError:
                pass
        return {p for p, (name, session) in of.items() if name.startswith("WebKitWebProc") and session == w.p.pid}
    PAGES["/who"] = "<title>WHO</title><script>onload=()=>{const t=Date.now();while(Date.now()-t<1500);document.title='DONE'}</script>x"
    before = web()
    used = lambda p: sum(map(int, open(f"/proc/{p}/stat").read().rsplit(")", 1)[1].split()[11:13]))
    was = {p: used(p) for p in before}
    i = w.open(H + "/who")
    w.titled(i, "DONE")
    time.sleep(.3)
    # (the one that was busy is the one with the page in it)
    pid = max(web(), key=lambda p: used(p) - was.get(p, 0))
    n = times("/who")
    pic = picture()
    os.kill(pid, signal.SIGKILL)
    gone = until(lambda: pid not in web(), 5)
    time.sleep(.7)  # (what was shown goes away)
    told = until(lambda: shown(pic), limit("died-message"))
    w.shot("process-died")
    check("died-message", "the process of a page dies: the tab says so", gone and told, (gone, told))
    check("died-other", "other tabs go on", w.alive() and next_tab(w))
    w.api(f"/api/tabs/activate?id={i}")
    w.act("reload")
    check("died-reload", "Reload brings it back", until(lambda: times("/who") > n, limit("died-reload")), w.tab(i))
    w.quit("died-end")


# ================================================================ all of it
def skip(name, why):
    count["skipped"] += 1
    print(f"skipped       {name}: {why}", flush=True)


def one(names):
    """The groups with these names, in this process."""
    global PORT, W, H
    try:
        display()
        PORT = serve(SITE)[1]
        W, H = f"http://{SITE}:{PORT}", f"http://{HANG}:{serve(HANG)[1]}"
        for g in names:
            t = time.time()
            try:
                globals()[g]()
            except Exception:
                check(g, "the test itself ran to its end", False, traceback.format_exc()[-590:])
            for p in started[2:]:  # (not the display and the bus)
                end(p)
            print(f"              ({g}: {time.time() - t:.0f} s)", flush=True)
    finally:
        over.set()


def all_of_them():
    """Two at a time, each with a display and ports of its own."""
    waiting, lock = [g.__name__ for g in groups], threading.Lock()

    def work(ports):
        while waiting:
            with lock:
                g = waiting.pop(0)
            p = subprocess.Popen([sys.executable, os.path.abspath(__file__), BIN, SHOTS or "", g], env={**os.environ, "SMOKE_PORTS": ports, "SMOKE_PART": "1"}, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
            parts.append(p)
            try:
                out = p.communicate(timeout=150)[0]
            except subprocess.TimeoutExpired:
                p.terminate()
                out = p.communicate()[0]
                check(g, "the test itself ran to its end in time", False)
            with lock:
                *lines, last = out.splitlines() or [""]
                print(*lines, sep="\n", flush=True)
                try:
                    said = json.loads(last)
                except ValueError:
                    said = None
                    check(g, "the test itself ran to its end", False, last)
                if said:
                    count.update(said["count"])
                    mended.extend(said["mended"])
    workers = [threading.Thread(target=work, args=[p], daemon=True) for p in ("22400-22449", "22449-22499")]
    for t in workers: t.start()
    for t in workers:
        while t.is_alive(): t.join(1)  # (so that a signal gets through)


parts = []


@atexit.register
def end_parts():
    for s in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(s, signal.SIG_IGN)
    for p in parts:
        if p.poll() is None: p.terminate()  # (they clean up after themselves)
    for p in parts:
        try:
            p.wait(15)
        except subprocess.TimeoutExpired:
            p.kill()


for tool in ("Xvfb", "dbus-daemon", "xdotool", "import", "convert", "openssl", BIN):
    if not shutil.which(tool):
        sys.exit(f"FAIL: {tool} is missing")
if ONLY:
    one([g.__name__ for g in groups if ONLY in g.__name__])
else:
    all_of_them()
if "SMOKE_PART" in os.environ:
    print(json.dumps({"count": count, "mended": mended}))
    sys.exit()
if mended:
    print("No longer failing, so take them off KNOWN_FAILING: " + ", ".join(mended))
total = count["ok"] + count["known"] + count["FAIL"]
print(f"{total} checks: {count['ok']} ok, {count['known']} known failing, {count['FAIL']} failed, {count['skipped']} skipped, in {time.time() - began:.0f} s")
print("FAIL-NETWORK TEST " + ("OK" if not count["FAIL"] and count["ok"] else "FAILED"))
sys.exit(0 if not count["FAIL"] and count["ok"] else 1)
