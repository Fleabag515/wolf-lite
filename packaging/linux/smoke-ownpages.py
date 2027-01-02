#!/usr/bin/env python3
"""Headless test of what LiteWolf's own pages keep for you: bookmarks, changed in several windows;
of the ways that lead to one of these pages; and of the addresses that they had before.

Run under `xvfb-run -a -s "-screen 0 1440x900x24" dbus-run-session --`, like smoke.sh:
    smoke-ownpages.py <path-to-wolf-shell>
Needs xdotool. Uses throwaway data folders, and WOLFLITE_TEST_HTTP to look inside.

A private window is a process of its own that uses the same bookmarks.json. Whatever becomes of
the window it was opened from, no change may be lost and none undone."""
import http.server, json, os, re, shutil, signal, socket, subprocess, sys, tempfile, threading, time
from urllib.parse import quote
from urllib.request import ProxyHandler, build_opener

BIN = os.path.abspath(sys.argv[1])
direct = build_opener(ProxyHandler({}))  # (never by way of a proxy)
fails = 0


def check(what, ok, more=""):
    global fails
    fails += not ok
    print(("PASS: " if ok else "FAIL: ") + what + ("" if ok or more == "" else f"  ({more})"), flush=True)


def until(f, seconds=30):
    end = time.time() + seconds
    while not (r := f()) and time.time() < end:
        time.sleep(0.1)
    return r


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def api(port, path):
    try:
        return json.load(direct.open(f"http://127.0.0.1:{port}{path}", timeout=20))
    except Exception:
        return {}


def runs(pid):
    """(One that has ended, and that nobody asked about yet, is a zombie.)"""
    try:
        return open(f"/proc/{pid}/stat").read().rsplit(")", 1)[1].split()[0] != "Z"
    except OSError:
        return False


def site(name): return f"https://{name}.invalid/"
def add(port, name): return api(port, f"/api/bookmarks/add?title={name}&url=" + quote(site(name), safe=""))


def names(port):
    """The bookmarks that a window shows."""
    return [b["title"] for b in api(port, "/api/bookmarks").get("bookmarks", [])]


def remove(port, name):
    it = next((b["id"] for b in api(port, "/api/bookmarks").get("bookmarks", []) if b["title"] == name), 0)
    return api(port, f"/api/bookmarks/remove?id={it}")


class LiteWolf:
    """One with a data folder of its own, and the private windows opened from it."""

    def __init__(self, **files):
        """`files`: what is in the data folder already, name=content for name.json."""
        self.dir = tempfile.mkdtemp(prefix="wl-own-")
        self.data = self.dir + "/data"
        os.mkdir(self.dir + "/run", 0o700)
        os.mkdir(self.data)
        for name, content in files.items():
            with open(f"{self.data}/{name}.json", "w") as f:
                json.dump(content, f)
        self.log = open(self.dir + "/log", "w+")
        self.privates = {}  # port: pid
        self.start()

    def start(self):
        self.port = free_port()
        env = {k: v for k, v in os.environ.items() if k not in ("WOLFLITE_PORT", "WOLFLITE_HIDDEN")}
        env |= {"WOLFLITE_DATA_DIR": self.data, "XDG_RUNTIME_DIR": self.dir + "/run", "WOLFLITE_TEST_HTTP": str(self.port), "WEBKIT_DISABLE_SANDBOX_THISISSAFE": "1",
                "WEBKIT_DISABLE_DMABUF_RENDERER": "1", "LIBGL_ALWAYS_SOFTWARE": "1", "GDK_BACKEND": "x11"}
        self.app = subprocess.Popen([BIN], env=env, stdout=self.log, stderr=subprocess.STDOUT)
        if not until(lambda: api(self.port, "/api/tabs").get("tabs"), 60):
            raise SystemExit("LiteWolf does not start:\n" + self.said())

    def said(self): return open(self.dir + "/log").read()

    def tested(self): return [int(p) for p in re.findall(r"FOR TESTS: .*http://127\.0\.0\.1:(\d+)", self.said())]

    def private(self):
        """Opens a private window; the port on which it can be looked at."""
        known = {self.port, *self.privates}
        api(self.port, "/api/window/private?tor=0")
        new = lambda: next((p for p in self.tested() if p not in known and api(p, "/api/tabs").get("tabs")), None)
        port = until(new, 60)
        if not port:
            raise SystemExit("no private window opens:\n" + self.said())
        who = subprocess.run(["ss", "-ltnpH", f"sport = :{port}"], capture_output=True, text=True).stdout
        self.privates[port] = int(re.search(r"pid=(\d+)", who)[1])
        return port

    def close(self):
        api(self.port, "/api/window/close")
        try:
            self.app.wait(30)
        except subprocess.TimeoutExpired:
            check("the main window closes", False)
            self.app.kill()
            self.app.wait()

    def file(self): return [b["title"] for b in json.load(open(self.data + "/bookmarks.json"))]

    def end(self):
        for port, pid in self.privates.items():
            api(port, "/api/window/close")
            if not until(lambda: not runs(pid), 15):
                os.kill(pid, signal.SIGKILL)
        for port in set(self.tested()) - {self.port, *self.privates}:
            api(port, "/api/window/close")  # (one that should not have opened)
        if self.app.poll() is None:
            self.app.send_signal(signal.SIGCONT)
            self.app.kill()
            self.app.wait()
        shutil.rmtree(self.dir, ignore_errors=True)


def closed_opener():
    w = LiteWolf()
    try:
        add(w.port, "first"), add(w.port, "unwanted")
        one, two = w.private(), w.private()
        add(one, "asked")
        check("a bookmark made in a private window is in the main one", "asked" in names(w.port), names(w.port))
        add(w.port, "later")
        check("the private window shows what the main one added since", "later" in names(one), names(one))
        remove(w.port, "unwanted")
        w.close()

        check("main window closed: a private window saves a bookmark", add(one, "alone").get("ok") is True)
        have = w.file()
        check("what the main window had added meanwhile is still there", "later" in have and "asked" in have and "first" in have, have)
        check("and what it had removed stays away", "unwanted" not in have, have)
        check("the bookmark itself is there", "alone" in have, have)
        check("the other private window shows it", "alone" in names(two), names(two))

        # Two processes at the same time, 20 each
        def twenty(port, who):
            for i in range(20):
                add(port, f"{who}{i}")
        both = [threading.Thread(target=twenty, args=a) for a in ((one, "a"), (two, "b"))]
        for t in both: t.start()
        for t in both: t.join()
        have = w.file()
        lost = [n for n in [f"{who}{i}" for who in "ab" for i in range(20)] if n not in have]
        check("two processes add 20 bookmarks each at the same time: all 40 are there", not lost, f"{len(lost)} lost: {lost}")
        check("none is there twice, and the others stay", len(have) == len(set(have)) and {"first", "asked", "later", "alone"} <= set(have), have)

        w.start()
        check("started again, LiteWolf shows all of them", names(w.port) == have, names(w.port))
    finally:
        w.end()


def slow_opener():
    w = LiteWolf()
    try:
        add(w.port, "first")
        p = w.private()
        add(w.port, "second")
        # It runs, but does not answer
        w.app.send_signal(signal.SIGSTOP)
        done = add(p, "waited"), api(p, "/api/bookmarks/folder?title=Folder")
        have = w.file()
        w.app.send_signal(signal.SIGCONT)
        check("the main window does not answer: the private one saves the bookmark", all(d.get("ok") is True for d in done), done)
        check("and leaves the others", {"first", "second", "waited", "Folder"} <= set(have), have)
        check("the main window shows it once it goes on", until(lambda: "waited" in names(w.port)), names(w.port))
        add(w.port, "after")
        have = w.file()
        check("and does not write over it", {"first", "second", "waited", "after"} <= set(have), have)
        check("nothing was done twice", len(have) == len(set(have)), have)

        # A process that takes no part in this (an older version's private window) writes the file
        there = json.load(open(w.data + "/bookmarks.json"))
        there.insert(0, {"id": 900, "title": "older", "url": site("older"), "ts": 1})
        json.dump(there, open(w.data + "/new", "w"))
        os.rename(w.data + "/new", w.data + "/bookmarks.json")
        add(w.port, "newest")
        have = w.file()
        check("a bookmark that an older version wrote is not written over", {"older", "newest", "after"} <= set(have), have)
        check("the main window still runs", w.app.poll() is None)
        w.close()
        check("no complaints", "panicked" not in w.said())
    finally:
        w.end()


class Site(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass

    def do_GET(self):
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.end_headers()
        self.wfile.write(b"<title>a site</title>hello")


def x(*a): subprocess.run(["xdotool", *map(str, a)], capture_output=True)


def ways_in():
    """A link, a bookmark, a typed address: each opens the page it names."""
    OWN = "wolf://localhost"
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    web = f"http://127.0.0.1:{server.server_port}/"
    # (from a version that had a port)
    w = LiteWolf(bookmarks=[{"id": 1, "title": "Old settings", "url": "http://127.0.0.1:8090/settings", "ts": 1}])
    tabs = lambda: api(w.port, "/api/tabs").get("tabs", [])
    front = lambda: next((t for t in tabs() if t["active"]), {})
    titles = {"start": "LiteWolf start", "": "a site"}

    def opened(url, name, **how):
        """Is a page at this address in front, and is it really there?"""
        title = titles.get(name, "LiteWolf \u2014 " + name)
        return until(lambda: front().get("url") == url and front().get("title") == title, **how)

    def new(url, name):
        """In a new tab. (A moment more, until it is drawn and takes clicks.)"""
        api(w.port, "/api/tabs/new?url=" + quote(url, safe=""))
        ok = opened(url, name)
        time.sleep(1)
        return ok

    def click(px, py, button=1): x("mousemove", px, py, "click", button)

    def write(text):
        x("type", "--delay", "30", text)
        x("key", "Return")

    def leads(do, done):
        """`do` opens a page and clicks or types something there. On a slow computer that can come
        too early, so it is done up to three times."""
        for _ in range(3):
            do()
            if until(done, 10):
                return True

    def in_address_bar(text):
        new(web, "")
        x("key", "ctrl+l")
        time.sleep(0.5)
        write(text)

    def in_link_menu(down):
        """The one for "Settings" on the History page: Open Link, Open Link in New Window, Copy Link Location."""
        x("key", "Escape")
        new(OWN + "/history", "history")
        click(950, 172, 3)
        time.sleep(1)
        x("key", "--delay", "200", *["Down"] * down, "Return")
        time.sleep(0.5)

    def paste_copied():
        in_link_menu(3)
        new(web, "")
        x("key", "ctrl+l")
        time.sleep(0.5)
        x("key", "ctrl+v")
        time.sleep(0.5)
        x("key", "Return")

    def rename():
        """The menu of the bookmark on the bar: Open in new tab, (Open in private window,) Edit, Remove."""
        x("key", "Escape")
        new(web, "")
        click(60, 101, 3)
        time.sleep(1)
        click(220, 156)
        time.sleep(1)
        write("Renamed")

    SETTINGS = OWN + "/settings"
    settings = lambda: opened(SETTINGS, "settings", seconds=0)
    try:
        check("the start page is there", opened(OWN + "/start", "start"), front())
        check("a bookmark of one of its own pages is on the start page, and opens it", leads(lambda: (new(OWN + "/start", "start"), click(165, 595)), settings), front())
        check("a click on it on the Bookmarks page opens it", leads(lambda: (new(OWN + "/bookmarks", "bookmarks"), click(366, 309)), settings), front())
        left = lambda: any(t["url"] == OWN + "/bookmarks" for t in tabs())
        check("a middle click opens it in a new tab", leads(lambda: (new(OWN + "/bookmarks", "bookmarks"), click(366, 309, 2)), lambda: settings() and left()), front())

        check("its address, typed in the address bar, opens it", leads(lambda: in_address_bar("wolf://LOCALHOST/settings"), settings), front())
        check("typed on the start page too", leads(lambda: (new(OWN + "/start", "start"), write("wolf://localhost/about")), lambda: opened(OWN + "/about", "about", seconds=0)), front())
        check("anything else under wolf:// is searched for", leads(lambda: in_address_bar("wolf://localhost/api/history"), lambda: front().get("url", "").startswith("https://duckduckgo.com/?q=wolf")), front())

        check("Open Link in New Window: one of its own pages opens in a tab", leads(lambda: in_link_menu(2), settings), front())
        check("that menu has no Download Linked File; what Copy Link Location copied opens when pasted", leads(paste_copied, settings), front())
        check("a bookmark of one of its own pages isn't offered for a private window (Edit comes next)", leads(rename, lambda: names(w.port) == ["Renamed"]), names(w.port))

        # Characters that the engine writes in another way
        new(web, "")
        i = front()["id"]
        api(w.port, f"/api/tabs/navigate?id={i}&url=" + quote(OWN + "/start?q=a b", safe=""))
        check("an address with a space opens from a website", opened(OWN + "/start?q=a%20b", "start"), front())
        api(w.port, "/api/tabs/new?url=" + quote(OWN + "/start?q=w\u00f6lfe", safe=""))
        check("and one with an umlaut in a new tab", opened(OWN + "/start?q=w%C3%B6lfe", "start"), front())
        check("a website opens after that", new(web, ""), front())
        w.close()
        check("no complaints", "panicked" not in w.said() and "CRITICAL" not in w.said(), w.said()[-500:])
    finally:
        w.end()
        server.shutdown()


def old_addresses():
    """An earlier version had its own pages at a port. What it saved is moved once; after that,
    such an address is another program's. (Here there is one at the port that was written down.)"""
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    program = f"http://127.0.0.1:{server.server_port}"
    w = LiteWolf(port=server.server_port,
                 bookmarks=[{"id": 1, "title": "Old", "url": "http://127.0.0.1:8090/settings#dim", "ts": 1}, {"id": 2, "title": "Not a page", "url": "http://127.0.0.1:8090/ui", "ts": 1}],
                 history=[{"title": "old", "url": program + "/history", "ts": 2}, {"title": "site", "url": site("visited"), "ts": 1}])
    urls = lambda: {b["title"]: b["url"] for b in api(w.port, "/api/bookmarks").get("bookmarks", [])}
    visited = lambda: [h["url"] for h in api(w.port, "/api/history").get("items", [])]
    marked = lambda url: api(w.port, "/api/bookmarks/check?url=" + quote(url, safe="")).get("bookmarked")
    mine = {"Mine": "http://127.0.0.1:8090/about", "Mine too": program + "/settings"}
    try:
        first = {"Old": "wolf://localhost/settings#dim", "Not a page": "http://127.0.0.1:8090/ui"}
        check("a bookmark of an own page that an earlier version saved has the new address", urls() == first, urls())
        check("and the history leaves the page out", visited() == [site("visited")], visited())
        for title, url in mine.items():
            api(w.port, f"/api/bookmarks/add?title={quote(title)}&url=" + quote(url, safe=""))
        api(w.port, "/api/tabs/new?url=" + quote(program + "/settings", safe=""))
        check("the same address opens another program's page", until(lambda: any(t["url"] == program + "/settings" and t["title"] == "a site" for t in api(w.port, "/api/tabs").get("tabs", []))))
        check("which is in the history", until(lambda: program + "/settings" in visited(), 5), visited())
        for again in ("second", "third"):
            w.close()
            w.start()
            check(f"{again} start: that program's bookmarks have kept their addresses", urls() == first | mine, urls())
            check("and are known by them", all(marked(u) for u in mine.values()))
            check("its page is still in the history", program + "/settings" in visited(), visited())
            add(w.port, again)  # (which writes the file)
            first[again] = site(again)
        check("the file has them too", {b["title"]: b["url"] for b in json.load(open(w.data + "/bookmarks.json"))} == first | mine)
        w.close()
        check("no complaints", "panicked" not in w.said() and "old addresses" not in w.said(), w.said()[-500:])
    finally:
        w.end()
        server.shutdown()


closed_opener()
slow_opener()
ways_in()
old_addresses()
print("OWN PAGES TEST OK" if not fails else f"OWN PAGES TEST FAILED ({fails})")
sys.exit(1 if fails else 0)
