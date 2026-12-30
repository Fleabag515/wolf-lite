#!/usr/bin/env python3
"""Headless test of what WolfLite's own pages keep for you: bookmarks, changed in several windows.

Run under `xvfb-run -a -s "-screen 0 1440x900x24" dbus-run-session --`, like smoke.sh:
    smoke-ownpages.py <path-to-wolf-shell>
Uses throwaway data folders, and WOLFLITE_TEST_HTTP to look inside.

A private window is a process of its own that uses the same bookmarks.json. Whatever becomes of
the window it was opened from, no change may be lost and none undone."""
import json, os, re, shutil, signal, socket, subprocess, sys, tempfile, threading, time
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


class WolfLite:
    """One with a data folder of its own, and the private windows opened from it."""

    def __init__(self):
        self.dir = tempfile.mkdtemp(prefix="wl-own-")
        self.data = self.dir + "/data"
        os.mkdir(self.dir + "/run", 0o700)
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
            raise SystemExit("WolfLite does not start:\n" + self.said())

    def said(self): return open(self.dir + "/log").read()

    def private(self):
        """Opens a private window; the port on which it can be looked at."""
        known = {self.port, *self.privates}
        api(self.port, "/api/window/private?tor=0")
        new = lambda: next((p for p in map(int, re.findall(r"FOR TESTS: .*http://127\.0\.0\.1:(\d+)", self.said())) if p not in known and api(p, "/api/tabs").get("tabs")), None)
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
        if self.app.poll() is None:
            self.app.send_signal(signal.SIGCONT)
            self.app.kill()
            self.app.wait()
        shutil.rmtree(self.dir, ignore_errors=True)


def closed_opener():
    w = WolfLite()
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
        check("started again, WolfLite shows all of them", names(w.port) == have, names(w.port))
    finally:
        w.end()


def slow_opener():
    w = WolfLite()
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


closed_opener()
slow_opener()
print("OWN PAGES TEST OK" if not fails else f"OWN PAGES TEST FAILED ({fails})")
sys.exit(1 if fails else 0)
