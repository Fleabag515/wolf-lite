#!/usr/bin/env python3
"""Headless test of what goes wrong around updating, installing and removing WolfLite: offers that are
damaged, forged or old, downloads that break, full disks, folders that can't be written, new versions
that don't start, and install.sh and the .deb.

    smoke-fail-update-packaging.py <path-to-wolf-shell>
Starts an X display (Xvfb) and a session bus of its own if there are none. Needs openssl,
xdotool, strace, ss, dpkg-deb, gio, desktop-file-validate and cc. Full disks and the .deb's password window need
mounts that only this test sees, and so root (for example in a container, or `sudo -E`); as another user
those checks are skipped, and said to be.

Offers are signed with a throwaway key. The program under test is a copy of the given one in which only the
public key (PUBLIC_KEY_HEX, 64 characters) is replaced by the throwaway one, which is what building it
with WOLFLITE_UPDATE_KEY would do. Checks that are not about genuine offers use the given program as it is.

One line per check: ok, FAIL, known failing (see KNOWN_FAILING), or skip. Exit code 1 if any says FAIL."""
import http.server, json, os, re, shutil, signal, socket, subprocess, sys, tempfile, threading, time, traceback
from pathlib import Path
from urllib.request import ProxyHandler, build_opener

# ================================================================================================
# KNOWN_FAILING: WolfLite does these wrong today. The checks say what should happen. Whoever repairs one
# takes it off this list; from then on it counts. (A check that wasn't reached fails all the same.)
KNOWN_FAILING = {
    "1": "a new version that exits at once is never taken back (only the new version itself counts its starts)",
    "2": "closing within 20 seconds counts as a failed start: the third takes a good update back",
    "3": "after the program was replaced, a private window's folder stays (starts '... (deleted)' --forget)",
    "4": "after the program was replaced, private windows don't open, without a word",
    "5": "after the program was replaced, Update fails with 'No such file or directory'",
    "6": "a failed check counts as a check: the next one is a day later",
    "7": "a program the system can't run stays in place; the old one is not put back",
    "8": "a download that hangs is waited for for 10 minutes",
    "9-version": "starts without a display count as failed starts of the new version",
    "10-says-so": "an offer that can't be verified looks like 'Up to date'",
    "13-redirect": "redirects to plain http are followed",
    "17-no-agent": "no way to ask for the password: the same message as when it is cancelled",
    "18": "a .deb whose version doesn't start leaves no WolfLite and no way back",
    "19": "the menu entry offers HTML files, but file:// addresses are dropped",
    "19-second": "the same when WolfLite runs already",
    "20-menu": "without WebKitGTK nothing at all shows when it is started from the menu",
    "21-arm": "install.sh installs a program for another processor",
    "21-damaged": "install.sh installs a file that is no program",
    "22-space": "install.sh: a space in the path breaks the menu entry",
    "22-and": "install.sh: an & in the path breaks the menu entry",
    "22-bar": "install.sh: a | in the path ends in a sed error, half installed",
    "23-leftovers": "uninstall leaves wolf-shell.old and wolf-shell.bad",
    "23-data": "uninstall doesn't say that bookmarks and history are kept",
    "23-menu": "uninstall doesn't refresh the menu",
    "23-nothing": "uninstall says 'removed' where there was nothing",
    "27-leftover": "half a download stays until the next click on Update",
    "27-swap": "killed while it replaces itself: an empty wolf-shell",
    "28-hung": "a version is taken for good after 20 seconds, whatever its windows did",
    "28-slow": "sometimes: the new version leaves everything to the old one, which then closes: nothing runs, no message",
}
# ================================================================================================

BIN = Path(sys.argv[1]).resolve()
REPO = Path(__file__).resolve().parents[2]
PORTS = range(*map(int, os.environ.get("WOLFLITE_TEST_PORTS", "22500-22600").split("-")))
T = Path(tempfile.mkdtemp(prefix="wl-update-"))
ROOT = os.geteuid() == 0
direct = build_opener(ProxyHandler({}))  # (never by way of a proxy)
BASE = {k: v for k, v in os.environ.items() if not re.search("proxy|^WOLF|^APPIMAGE$|^WAYLAND_DISPLAY$", k, re.I)}
BASE.update(WEBKIT_DISABLE_SANDBOX_THISISSAFE="1", WEBKIT_DISABLE_DMABUF_RENDERER="1", LIBGL_ALWAYS_SOFTWARE="1", GDK_BACKEND="x11",
            HOME=str(T / "home"), TMPDIR=str(T))  # (T in the environment is also how cleaning up finds what was started)
(T / "home").mkdir()

# ---------------------------------------------------------------- results
results, lock = {}, threading.Lock()


def say(line):
    with lock:
        print(line, flush=True)


def check(id, what, ok, more=""):
    ok = bool(ok)
    known = id in KNOWN_FAILING
    state = ("ok" if ok else "known failing" if known else "FAIL")
    results[id] = state
    now = "this time; it goes wrong only sometimes" if KNOWN_FAILING.get(id, "").startswith("sometimes") else "works now: take it off KNOWN_FAILING"
    note = "" if ok and not known else f"  ({now})" if ok else f"  ({str(more)[:400]})"
    say(f"{state}: [{id}] {what}{note}")
    return ok


def skip(id, why):
    results[id] = "skip"
    say(f"skip: [{id}] {why}")


def until(f, seconds=10, every=0.1):
    end = time.time() + seconds
    while not (r := f()) and time.time() < end:
        time.sleep(every)
    return r


def sh(*cmd, env=None, timeout=60, **more):
    return subprocess.run([str(c) for c in cmd], env=env or BASE, timeout=timeout, text=True, stdin=subprocess.DEVNULL,
                          stdout=subprocess.PIPE, stderr=subprocess.STDOUT, errors="replace", **more)


def put(program, to):
    """(By another process: a file that this one has open for writing could not be run, because the
    processes that other threads start have it open too for a moment.)"""
    if sh("install", "-m", "755", program, to).returncode:
        raise RuntimeError(f"cannot write {to}")


# ---------------------------------------------------------------- processes
def started(mark):
    """The processes that have `mark` in their environment: [(pid, command line)]"""
    mark, found = str(mark).encode(), []
    for p in Path("/proc").iterdir():
        if p.name.isdigit() and int(p.name) != os.getpid():
            try:
                if mark in (p / "environ").read_bytes() and (p / "stat").read_text().rsplit(")", 1)[1].split()[0] != "Z":
                    found.append((int(p.name), (p / "cmdline").read_bytes().decode(errors="replace").split("\0")))
            except OSError:
                pass
    return found


def kill(pids, how=signal.SIGKILL):
    for p in pids:
        try:
            os.kill(p, how)
        except OSError:
            pass


helpers = []


def clean_up():
    for _ in range(5):
        left = [p for p, _ in started(T)]
        if not left:
            break
        kill(left, signal.SIGCONT)
        kill(left)
        time.sleep(0.2)
    for h in helpers:
        h.kill()
        h.wait()
    sh("chmod", "-R", "u+rwX", T, env=os.environ)
    shutil.rmtree(T, ignore_errors=True)


used_ports = set()


def free_port():
    with lock:
        for p in PORTS:
            if p not in used_ports:
                with socket.socket() as s:
                    try:
                        s.bind(("127.0.0.1", p))
                    except OSError:
                        continue
                used_ports.add(p)
                return p
    raise SystemExit("no free port in WOLFLITE_TEST_PORTS")


def display():
    """An X display: its name"""
    r, w = os.pipe()
    x = subprocess.Popen(["Xvfb", "-displayfd", str(w), "-screen", "0", "1280x800x24", "-nolisten", "tcp"], pass_fds=[w],
                         stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    helpers.append(x)
    os.close(w)
    with os.fdopen(r) as f:
        n = f.readline().strip()
    if not n:
        raise SystemExit("Xvfb does not start")
    return ":" + n


# ---------------------------------------------------------------- the update server
class Site(http.server.BaseHTTPRequestHandler):
    pages, asked = {}, []  # path -> bytes, or a function that answers

    def log_message(self, *a): pass

    def do_GET(self):
        here = f"{self.server.server_address[0]}{self.path}"
        Site.asked.append(here)
        page = Site.pages.get(here, Site.pages.get(self.path))
        try:
            if callable(page):
                page(self)
            elif page is None:
                self.send_error(404)
            else:
                self.head(len(page))
                self.wfile.write(page)
        except OSError:
            pass  # (whoever asked has gone)

    def head(self, size=None, code=200, **more):
        self.send_response(code)
        for k, v in {**({} if size is None else {"Content-Length": str(size)}), **more}.items():
            self.send_header(k, v)
        self.end_headers()


def site(host):
    s = http.server.ThreadingHTTPServer((host, free_port()), Site)
    s.daemon_threads = True
    s.handle_error = lambda *a: None
    threading.Thread(target=s.serve_forever, daemon=True).start()
    return f"http://{host}:{s.server_port}"


def asked(path):
    return [a for a in Site.asked if a.endswith(path)]


def redirect(to):
    return lambda h: h.head(0, 302, Location=to)


# ---------------------------------------------------------------- signing
def make_key():
    sh("openssl", "genpkey", "-algorithm", "ed25519", "-out", T / "key.pem")
    return subprocess.run(["openssl", "pkey", "-in", T / "key.pem", "-pubout", "-outform", "DER"], capture_output=True, check=True).stdout[-32:].hex()


def sign(text):
    with tempfile.NamedTemporaryFile(dir=T) as f:
        f.write(text.encode())
        f.flush()
        return subprocess.run(["openssl", "pkeyutl", "-sign", "-rawin", "-inkey", T / "key.pem", "-in", f.name], capture_output=True, check=True).stdout.hex()


def sha(data):
    import hashlib
    return hashlib.sha256(data if isinstance(data, bytes) else Path(data).read_bytes()).hexdigest() if isinstance(data, bytes) or Path(data).is_file() else "(no file)"


def offer(body, url, version="9.9.9", os_="linux", size=None, notes="What changed", **change):
    """A manifest, properly signed. `change`: what is altered in the file's entry afterwards."""
    a = {"os": os_, "arch": os.uname().machine, "url": url, "sha256": sha(body), "size": len(body) if size is None else size}
    a["sig"] = sign("wolflite-update-v1|wolf-shell|{}|{os}|{arch}|{sha256}|{size}|{url}".format(version, **a))
    return {"product": "wolf-shell", "version": version, "notes": notes, "notes_sig": sign(f"wolflite-notes-v1|wolf-shell|{version}|{notes}"), "assets": [{**a, **change}]}


# ---------------------------------------------------------------- WolfLite
class App:
    """An installed WolfLite with a data folder of its own. (After an update another process, but the same App.)"""

    def __init__(self, name, program, manifest=None, wrap=(), env={}, inst=None):
        self.name, self.wrap = name, list(wrap)
        self.dir = T / name
        self.inst, self.data, self.run = inst or self.dir / "inst", self.dir / "data", self.dir / "run"
        for d in (self.inst, self.data):
            d.mkdir(parents=True, exist_ok=True)
        self.run.mkdir(mode=0o700)
        self.exe = self.inst / "wolf-shell"
        if program:
            put(program, self.exe)
        self.port = free_port()
        self.manifest = manifest or f"/{name}/latest.json"
        self.url = self.manifest if "://" in self.manifest else SITE + self.manifest
        self.env = {**BASE, "XDG_RUNTIME_DIR": str(self.run), "WOLFLITE_DATA_DIR": str(self.data), "WOLFLITE_TEST_HTTP": str(self.port), "WOLF_UPDATE_URL": self.url,
                    # (Else it looks for a WolfLite from before there was a channel on port 8090, and leaves
                    # everything to one that another test runs there. Nobody has this port.)
                    "WOLFLITE_PORT": str(free_port()), **env}
        self.log = open(self.dir / "log", "a+")

    def spawn(self, *args, exe=None):
        self.proc = subprocess.Popen([*map(str, self.wrap), str(exe or self.exe), *args], env=self.env, stdin=subprocess.DEVNULL, stdout=self.log, stderr=self.log, start_new_session=True)
        return self.proc

    def start(self, *args, **kw):
        self.spawn(*args, **kw)
        if not until(self.answers, 45):
            raise RuntimeError(f"{self.name}: WolfLite does not start (exit code {self.proc.poll()}, processes {self.all()}): {self.said()[-600:]}")
        return self

    def said(self):
        return (self.dir / "log").read_text(errors="replace")

    def api(self, path, timeout=20, port=None):
        try:
            with direct.open(f"http://127.0.0.1:{port or self.port}{path}", timeout=timeout) as r:
                return json.loads(r.read())
        except (OSError, ValueError) as e:
            return {"no answer": str(e)}

    def answers(self):
        """Does it run, with a tab?"""
        return bool(self.api("/api/tabs", 3).get("tabs"))

    def tabs(self):
        return [t.get("url", "") for t in self.api("/api/tabs").get("tabs", [])]

    def all(self):
        return started(f"WOLFLITE_DATA_DIR={self.data}\0")

    def pids(self, kind=""):
        """Its windows' processes; kind="--private": those of private windows"""
        return [p for p, c in self.all() if c[0].endswith("/wolf-shell") and "--forget" not in c and ("--private" in c) == (kind == "--private")]

    def serves(self, manifest):
        Site.pages[self.manifest] = manifest if callable(manifest) or isinstance(manifest, bytes) else json.dumps(manifest).encode()

    def offered(self):
        return self.api("/api/update/check", 30)

    def get(self, body, serve=None, **kw):
        """Offers `body` and installs it: the answer"""
        path = f"/{self.name}/new"
        Site.pages[path] = body if serve is None else serve
        self.serves(offer(body, SITE + path, **kw))
        if not self.offered().get("available"):
            raise RuntimeError(f"{self.name}: a genuine update isn't offered: {self.api('/api/update')}")
        return self.api("/api/update/apply", 100)

    def close(self):
        self.api("/api/window/close")
        return until(lambda: not self.pids(), 15)

    def end(self):
        left = [p for p, _ in self.all()]
        kill(left, signal.SIGCONT)
        kill(left)
        if getattr(self, "proc", None):
            self.proc.wait()

    def probation(self):
        """As it is right after an update: the version before next to it"""
        old = self.inst / "wolf-shell.old"
        put(self.exe, old)
        sh("truncate", "-s", "+1", old)
        (self.data / "update-pending").write_text("starts=0\nfrom=0.0.1\nto=0.0.2\n")


def replaced(exe):
    """What a package manager and install.sh do: another file with the same name"""
    put(exe, f"{exe}.new")
    os.rename(f"{exe}.new", exe)


# Root may write everywhere, unless it does without that.
AS_USER = ["setpriv", "--bounding-set=-dac_override,-dac_read_search,-fowner"] if ROOT else []


def with_mounts(mounts):
    return ["unshare", "-m", "sh", "-ec", mounts + '\nexec "$@"', "sh"]


EXITS = b"#!/bin/sh\necho 'error while loading shared libraries: libx.so' >&2\nexit 127\n"


# ================================================================ the checks
def offers():
    a = App("offers", KEYED, wrap=AS_USER).start()
    orig, new, path = sha(a.exe), KEYED.read_bytes() + b"\0", "/offers/new"
    good = offer(new, SITE + path)
    Site.pages[path] = new
    a.api("/api/bookmarks/add?title=Kept&url=https%3A%2F%2Fkept.invalid%2F")
    a.api("/api/tabs/new?url=https%3A%2F%2Ftab.invalid%2F")

    def refused(m):
        """What is wrong about how it is refused, or nothing"""
        a.serves(m)
        n = len(asked(path))
        s, r = a.offered(), a.api("/api/update/apply")
        wrong = [w for w, bad in {"offered": s.get("available", 1) is not None, "applied": r.get("error") != "no update available",
                                  "downloaded": len(asked(path)) > n, "does not answer": not a.answers()}.items() if bad]
        return wrong and (wrong, s, r)

    # Garbage
    wrong = {}
    for what, body in {"a login page": b"<html>login</html>", "half of it": b'{"product":', "nothing": b"", "noise": os.urandom(1_000_000),
                       "brackets": b"[" * 100_000, "another file": b'{"a":1}'}.items():
        if w := refused(body) or (not a.api("/api/update").get("error") and "no error"):
            wrong[what] = w
    check("11", "garbage instead of update information: an error, no offer, and it runs on", not wrong, wrong)

    # Forged
    wrong, silent = {}, []
    for what, m in {"no signature": offer(new, SITE + path, sig=""), "odd": offer(new, SITE + path, sig="abc"), "not hex": offer(new, SITE + path, sig="\u00e9" * 64),
                    "zeros": offer(new, SITE + path, sig="0" * 128), "other file": offer(new, SITE + path, sha256=sha(b"x")),
                    "other size": offer(new, SITE + path, size=5) | {"assets": [{**good["assets"][0], "size": 5}]}}.items():
        if w := refused(m):
            wrong[what] = w
        if not a.api("/api/update").get("error"):
            silent.append(what)
    check("10", "a forged or damaged signature: not offered, not downloaded", not wrong, wrong)
    check("10-says-so", "... and it says that the update could not be verified, not that all is well", not silent, f"error is null for: {silent}")
    a.serves({**good, "notes": "Call this number"})
    s = a.offered()
    check("10-notes", "a 'what changed' text that isn't signed is not shown", s.get("available") and s["available"]["notes"] == "", s)

    # Older ones
    now = a.api("/api/update")["current"]
    wrong = {v: w for v in ("0.0.9", "0.4", now, now + "-beta", "abc", "") if (w := refused(offer(new, SITE + path, version=v)))}
    if w := refused({**offer(new, SITE + path, version="0.0.9"), "version": "9.9.9"}):
        wrong["0.0.9 called 9.9.9"] = w
    check("12", "genuine offers of older versions, of this one, and an old one under a new number: refused", not wrong, wrong)

    # Not encrypted. (127.0.0.2 stands for another computer: only 127.0.0.1 counts as this one.)
    w = refused(offer(new, OTHER + path))
    check("13-file", "a genuine offer with a plain http address: refused, nobody asked", not w and not [x for x in Site.asked if x == "127.0.0.2" + path], w)
    Site.pages["127.0.0.2/far.json"] = json.dumps(good).encode()
    a.serves(redirect(OTHER + "/far.json"))
    a.offered()
    first = asked("/far.json")
    Site.pages["127.0.0.2/far"] = b"x" * len(new)
    a.get(new, serve=redirect(OTHER + "/far"))
    second = asked("/far")
    check("13-redirect", "a redirect to plain http on another computer is not followed", not first and not second, f"asked there: {first + second}")

    # Huge
    def endless(start):
        def f(h):
            h.head()
            h.wfile.write(start)
            while True:
                h.wfile.write(b"a" * 65536)
        return f
    memory = lambda: int(re.search(r"VmHWM:\s+(\d+)", Path(f"/proc/{a.pids()[0]}/status").read_text())[1]) // 1024
    before, t = memory(), time.time()
    a.serves(endless(b'{"notes":"'))
    s = a.offered()
    t, grown = time.time() - t, memory() - before
    check("26", "update information without end: it stops early, with an error", s.get("error") and t < 20 and grown < 100 and a.answers(), f"{t:.0f} s, {grown} MB, {s}")
    w = refused(offer(new, SITE + path, size=600_000_000))
    check("26-file", "a file of 600 MB is not offered", not w, w)

    # A folder it may not write to
    a.inst.chmod(0o555)
    try:
        n = len(asked(path))
        r = a.get(new)
        check("16", "a folder it can't write to: it says what to do, before it downloads", "releases" in r.get("error", "") and len(asked(path)) == n and sha(a.exe) == orig and a.answers(), r)
    finally:
        a.inst.chmod(0o755)

    # Downloads that go wrong
    def cut(h):
        h.head(len(new))
        h.wfile.write(new[:len(new) // 2])

    def bad_byte(h):
        h.head(len(new))
        h.wfile.write(b"\1" + new[1:])
    for id, what, serve, says in (("14-changed", "one byte is wrong", bad_byte, "checksum"), ("14-cut", "the connection ends half way", cut, "download"),
                                  ("14-short", "a shorter file", new[:1000], "shorter"), ("14-long", "a longer file", new + b"x", "larger"),
                                  ("14-endless", "a file without end", endless(b""), "larger")):
        r = a.get(new, serve=serve)
        left = list((a.data / "updates").glob("*"))
        check(id, f"download, {what}: it says so, and nothing has changed", says in r.get("error", "") and not left and sha(a.exe) == orig and os.listdir(a.inst) == ["wolf-shell"]
              and a.answers() and a.api("/api/update").get("busy") is False, (r, left, os.listdir(a.inst)))

    # And one that works
    before = a.pids()
    r = a.get(new)
    ok = until(lambda: a.pids() and not set(before) & set(a.pids()) and a.answers(), 30)
    check("14-then-good", "after all that a good update still works, and starts the new version", r.get("ok") and ok and sha(a.exe) == sha(new), (r, a.said()[-300:]))
    tabs = until(lambda: "https://tab.invalid/" in a.tabs(), 10)
    marks = a.api("/api/bookmarks/check?url=https%3A%2F%2Fkept.invalid%2F")
    check("14-data", "tabs and bookmarks are there after the update", tabs and marks.get("bookmarked"), (a.tabs(), marks))
    check("14-settles", "a version that runs well settles: the old one is deleted", until(lambda: os.listdir(a.inst) == ["wolf-shell"] and not (a.data / "update-pending").exists(), 40), os.listdir(a.inst))
    check("14-closes", "and it closes", a.close(), a.pids())
    check("14-quiet", "no panic in its messages", "panicked" not in a.said(), a.said()[-400:])
    a.end()


def stalled():
    a = App("stalled", KEYED).start()
    new, path = KEYED.read_bytes() + b"\0", "/stalled/new"
    sent, gone = threading.Event(), threading.Event()

    def stall(h):
        h.head(len(new))
        h.wfile.write(new[:100_000])
        h.wfile.flush()
        sent.set()
        gone.wait(120)
    Site.pages[path] = stall
    a.serves(offer(new, SITE + path))
    a.offered()
    said = []
    threading.Thread(target=lambda: said.append(a.api("/api/update/apply", 150)), daemon=True).start()
    began = sent.wait(15)
    usable = until(lambda: a.api("/api/update").get("progress", 0) > 0, 5) and "tab_id" in a.api("/api/tabs/new?url=about:blank") and a.answers()
    check("8-usable", "while a download hangs, WolfLite can be used", began and usable, a.api("/api/update"))
    check("8", "a download that hangs is given up within 45 seconds, with a message", until(lambda: said, 45) and "error" in said[0], said or f"still busy: {a.api('/api/update')}")
    if said:  # (once that works: another one, to be killed in)
        sent.clear()
        threading.Thread(target=lambda: a.api("/api/update/apply", 150), daemon=True).start()
        sent.wait(15)
    partial = until(lambda: list((a.data / "updates").glob("*")), 5)
    a.end()
    gone.set()
    a.serves({**offer(new, SITE + path), "version": "0.0.1"})
    a.start()
    check("27", "killed during a download, it starts again and is whole", partial and sha(a.exe) == sha(KEYED), (partial, sha(a.exe)))
    check("27-leftover", "... and the half of a file is gone soon after", until(lambda: not list((a.data / "updates").glob("*")), 5), os.listdir(a.data / "updates"))

    # Killed (or the power fails) at the moment the new program is written to its place
    Site.pages[path] = new
    a.serves(offer(new, SITE + path))
    a.offered()
    pid = a.pids()[0]
    tr = subprocess.Popen(["strace", "-f", "-o", "/dev/null", "-e", "trace=copy_file_range,sendfile", "-e", "inject=copy_file_range,sendfile:signal=KILL:when=1", "-p", str(pid)],
                          env=BASE, stdout=subprocess.DEVNULL, stderr=open(a.dir / "strace", "w"))
    if not until(lambda: "attached" in (a.dir / "strace").read_text(), 10):
        raise RuntimeError("strace: " + (a.dir / "strace").read_text())
    a.api("/api/update/apply", 30)
    until(lambda: pid not in a.pids(), 15)
    tr.kill()
    tr.wait()
    check("27-swap", "killed while it replaces itself, there is still a whole program", sha(a.exe) in (sha(KEYED), sha(new)),
          {f.name: f.stat().st_size for f in a.inst.iterdir()})
    a.end()


def new_one_exits():
    a = App("exits", KEYED).start()
    orig, before = sha(a.exe), a.pids()
    r = a.get(EXITS)
    # (it may stay open, or come back by itself, or be put back when it is started again)
    back = until(lambda: sha(a.exe) == orig and a.answers(), 12, 0.5)
    codes = []
    while not back and len(codes) < 3:
        p = a.spawn()
        until(lambda: p.poll() is not None or a.answers(), 20)
        codes.append(p.poll())
        back = sha(a.exe) == orig and until(a.answers, 10)
    check("1", "the new version exits at once: the user has a browser again, at the third start at the latest", back,
          f"apply said {r}; the old one (pid {before}) quit; three starts gave {codes}; in the folder: {os.listdir(a.inst)}")
    a.end()


def new_one_is_no_program():
    a = App("noise", KEYED).start()
    orig = sha(a.exe)
    r = a.get(os.urandom(100_000))
    check("7", "the system can't run the new version: a message, and the old one is put back", r.get("error") and sha(a.exe) == orig and a.answers(), (r, {f.name: f.stat().st_size for f in a.inst.iterdir()}))
    r = a.api("/api/update/apply", 60)
    check("7-again", "... and trying again does not lose the good copy", orig in [sha(f) for f in a.inst.iterdir()], (r, {f.name: f.stat().st_size for f in a.inst.iterdir()}))
    a.end()

    # The file was replaced under it (install.sh run again), then Update
    a = App("replaced", KEYED).start()
    replaced(a.exe)
    new, before = KEYED.read_bytes() + b"\0", a.pids()
    r = a.get(new)
    done = r.get("ok") and until(lambda: sha(a.exe) == sha(new) and not set(before) & set(a.pids()) and a.answers(), 30)
    check("5", "replaced while it runs, then Update: it is installed, or a message says to restart WolfLite", done or re.search("restart|start WolfLite again|close WolfLite", r.get("error", ""), re.I), r)
    check("5-whole", "... and the program is whole", sha(a.exe) in (orig, sha(new)), os.listdir(a.inst))
    a.end()


def short_visits():
    a = App("visits", BIN)
    a.probation()
    good = sha(a.exe)
    for n in (1, 2, 3):
        a.start()
        if not a.close():
            raise RuntimeError("it does not close")
    check("2", "opened and closed normally three times after an update: the new version stays", sha(a.exe) == good, f"after start {n}: {os.listdir(a.inst)}")
    a.end()

    a = App("nodisplay", BIN)
    a.env.pop("DISPLAY", None)

    def attempt():
        p = a.spawn()
        until(lambda: p.poll() is not None, 20)
        code = p.poll()
        a.end()
        return code
    code, said = attempt(), a.said()
    check("9", "without a display: exit code 1 and a message about it, no panic", code == 1 and "panicked" not in said and "display" in said, (code, said[-300:]))
    a.probation()
    good, codes = sha(a.exe), [attempt() for _ in range(3)]
    check("9-version", "... and three such starts after an update don't take a good version back", sha(a.exe) == good, (codes, os.listdir(a.inst)))


def private_windows():
    a = App("private", BIN).start()
    a.serves(offer(b"x", SITE + "/private/new"))
    s = a.offered()
    check("10-other-key", "an offer signed with somebody else's key: refused by the program as it is", s.get("available", 1) is None and asked("/private/latest.json"), s)
    folders = lambda: [f.name for f in a.run.glob("wolflite-private-*")]

    def open_one():
        before = a.pids("--private")
        a.api("/api/window/private?tor=0")
        return until(lambda: [p for p in a.pids("--private") if p not in before], 15)

    def port(pid):
        m = re.search(rf"127\.0\.0\.1:(\d+) .*pid={pid},", sh("ss", "-ltnpH").stdout)
        return m and m[1]

    def close(pid):
        p = until(lambda: port(pid), 20)
        until(lambda: a.api("/api/tabs", port=p).get("tabs"), 20)
        had = until(folders, 10)
        a.api("/api/window/close", port=p)
        return had and until(lambda: pid not in a.pids("--private"), 15)

    one = open_one()
    check("3-control", "a private window's folder is deleted when it closes", one and close(one[0]) and until(lambda: not folders(), 10), folders())
    two = open_one()
    if not two:
        raise RuntimeError("no private window")
    until(lambda: port(two[0]), 20)
    replaced(a.exe)
    r = a.api("/api/window/private?tor=0")
    three = until(lambda: [p for p in a.pids("--private") if p not in two], 10)
    check("4", "the program was replaced while it runs (apt, install.sh): a private window still opens, or it says why not", three or r.get("error"), (r, a.said()[-250:]))
    for p in three or []:
        close(p)
    closed = close(two[0])
    check("3", "... and what a private window kept is deleted when it closes", closed and until(lambda: not folders(), 8), f"left: {folders()}, closed: {closed}")
    a.end()


def hung():
    """The new version starts, but its web engine hangs: no window can be used"""
    a = App("hung", BIN)
    a.probation()
    a.spawn("--after-update")
    began, frozen = time.time(), set()
    while time.time() < began + 24:
        web = {p for p, c in a.all() if "WebKitWebProcess" in c[0]} - frozen
        kill(web, signal.SIGSTOP)
        frozen |= web
        time.sleep(0.05 if time.time() < began + 6 else 0.5)
    if not frozen or not a.pids():
        raise RuntimeError(f"nothing to freeze: {a.said()[-300:]}")
    check("28-hung", "a new version whose windows never worked is not taken for a good one", (a.data / "update-pending").exists() and (a.inst / "wolf-shell.old").exists(), os.listdir(a.inst))
    a.end()


def slow_to_close():
    """The old version takes longer to close than the new one waits"""
    new = KEYED.read_bytes() + b"\0"

    def successor(pid):
        for f in Path(f"/proc/{pid}/task").glob("*/children"):
            try:
                for kid in f.read_text().split():
                    if b"--after-update" in Path(f"/proc/{kid}/cmdline").read_bytes():
                        return int(kid)
            except OSError:
                pass

    for n in range(4):
        a = App(f"slow{n}", KEYED).start()
        old = a.pids()[0]
        threading.Thread(target=lambda: a.get(new), daemon=True).start()
        fresh = until(lambda: successor(old), 30, 0.001)
        kill([old], signal.SIGSTOP)
        time.sleep(0.5)
        if fresh and {old, fresh} <= set(a.pids()):
            break
        a.end()  # (it had closed already)
    else:
        raise RuntimeError("the old version could not be held up")
    window = lambda: sh("xdotool", "search", "--onlyvisible", "--name", "^WolfLite can't start$").stdout.strip()
    until(lambda: window() or a.pids() == [old], 17.5, 0.5)  # (it waits for 15 seconds, and then asks the old one)
    kill([old], signal.SIGCONT)
    until(lambda: old not in a.pids(), 15)
    until(lambda: a.answers() or window(), 12, 0.5)
    now, message = a.pids(), window()
    check("28-slow", "the old version takes 18 seconds to close: one WolfLite runs in the end, or a message shows", len(now) == 1 and a.answers() or message, f"running: {now}, message: {message}, {a.said()[-300:]}")
    a.end()


# Time runs 1800 times as fast while a thread sleeps for 20 seconds or more; the clock agrees.
FAST = r"""
#define _GNU_SOURCE
#include <dlfcn.h>
#include <time.h>
static _Atomic long ahead;
int clock_gettime(clockid_t c, struct timespec *t) {
  static int (*real)(clockid_t, struct timespec *);
  if (!real) real = dlsym(RTLD_NEXT, "clock_gettime");
  int r = real(c, t);
  if (c == CLOCK_REALTIME) t->tv_sec += ahead;
  return r;
}
int clock_nanosleep(clockid_t c, int flags, const struct timespec *t, struct timespec *left) {
  static int (*real)(clockid_t, int, const struct timespec *, struct timespec *);
  if (!real) real = dlsym(RTLD_NEXT, "clock_nanosleep");
  if (flags || t->tv_sec < 20) return real(c, flags, t, left);
  struct timespec s = { t->tv_sec / 1800, t->tv_sec % 1800 * 555555L };
  int r = real(c, 0, &s, left);
  ahead += t->tv_sec - s.tv_sec;
  return r;
}
int nanosleep(const struct timespec *t, struct timespec *left) { return clock_nanosleep(CLOCK_REALTIME, 0, t, left); }
"""


def offline():
    (T / "fast.c").write_text(FAST)
    r = sh("cc", "-shared", "-fPIC", "-o", T / "fast.so", T / "fast.c")
    if r.returncode:
        raise RuntimeError("cc: " + r.stdout)
    port = free_port()  # nobody is there
    a = App("offline", BIN, manifest=f"http://127.0.0.1:{port}/later.json", env={"LD_PRELOAD": str(T / "fast.so")}).start()
    s = until(lambda: (u := a.api("/api/update")).get("error") and u, 15)
    check("6-calm", "offline at the first check for updates: it runs on and remembers why", s and s["available"] is None and a.answers(), a.api("/api/update"))
    Site.pages["/later.json"] = b"{}"
    late = http.server.ThreadingHTTPServer(("127.0.0.1", port), Site)
    threading.Thread(target=late.serve_forever, daemon=True).start()
    began = time.time()  # (an hour takes 2 seconds)
    check("6", "... and checks again within about 4 hours once the network is back", until(lambda: asked("/later.json"), 9), "not asked again")
    a.end()
    late.shutdown()


def full_disk():
    ids = ("15-data", "15-bookmarks", "15-folder", "15-starts")
    if not ROOT:
        for i in ids:
            skip(i, "a full disk needs a mount, and so root")
        return
    big = os.urandom(6_000_000)
    size = KEYED.stat().st_size
    inst, data = T / "full/inst", T / "full/data"
    a = App("full", None, wrap=with_mounts(f"mount -t tmpfs -o size=200m tmpfs {data}; mount -t tmpfs -o size={(size + 1_500_000) // 1024}k tmpfs {inst}; cp {KEYED} {inst}/wolf-shell")).start()
    within = Path(f"/proc/{a.pids()[0]}/root")
    inst, data = Path(f"{within}{inst}"), Path(f"{within}{data}")
    a.api("/api/bookmarks/add?title=Kept&url=https%3A%2F%2Fkept.invalid%2F")
    fill = data / "fill"
    with open(fill, "wb") as f:
        st = os.statvfs(data)
        f.write(b"\0" * (st.f_bavail * st.f_frsize - 2_000_000))
    r = a.get(big)
    check("15-data", "the disk gets full during the download: it says so, nothing is left of it, and it runs on",
          "space" in r.get("error", "") and not list((data / "updates").glob("*")) and sha(inst / "wolf-shell") == sha(KEYED) and a.answers(), (r, os.listdir(data / "updates")))
    with open(fill, "ab") as f:  # to the last byte
        try:
            while True:
                f.write(b"\0" * 4096)
                f.flush()
        except OSError:
            pass
        try:
            f.close()
        except OSError:
            pass
    a.api("/api/bookmarks/add?title=Full&url=https%3A%2F%2Ffull.invalid%2F")
    try:
        marks = json.dumps(json.loads((data / "bookmarks.json").read_text()))
    except ValueError as e:
        marks = str(e)
    check("15-bookmarks", "a bookmark made on a full disk does not cost the others", "kept.invalid" in marks, marks)
    fill.unlink()
    r = a.get(big)
    check("15-folder", "no room for the new version next to the old: it says so, and the old one is back",
          "space" in r.get("error", "") and os.listdir(inst) == ["wolf-shell"] and sha(inst / "wolf-shell") == sha(KEYED) and a.answers(), (r, os.listdir(inst)))
    # (a second process in the same mounts)
    p = subprocess.run(["nsenter", "-m", "-t", str(a.pids()[0]), str(a.exe), "https://second.invalid/"], env=a.env, timeout=30, capture_output=True, text=True)
    check("15-starts", "... and it can be started", p.returncode == 0 and until(lambda: "https://second.invalid/" in a.tabs(), 10), (p.returncode, p.stderr[-300:]))
    a.end()


def by_deb():
    ids = ("17-cancelled", "17-no-agent", "17-fails", "17-tidy", "18")
    if not ROOT or not Path("/usr/bin/apt-get").exists():
        for i in ids:
            skip(i, "a WolfLite in /usr with a pretended password window needs mounts (root) and apt")
        return
    # It lives in /usr/games, which it can't write to, and the system's pkexec is a pretended one.
    tools, how = T / "deb/tools", T / "deb/how"
    a = App("deb", KEYED, wrap=[*with_mounts(f"mount --bind {T}/deb/inst /usr/games; mount -t overlay overlay -o lowerdir={tools}:/usr/bin /usr/bin"), *AS_USER])
    tools.mkdir()
    (tools / "pkexec").write_text(f"""#!/bin/sh
echo "$@" >> {T}/deb/asked
[ -s "$4" ] || echo "no package" >> {T}/deb/asked
code=$(cat {how})
if [ $code = 0 ]; then chmod 755 /usr/games; cp "$4" /usr/games/new; chmod 755 /usr/games/new; mv -f /usr/games/new /usr/games/wolf-shell; chmod 555 /usr/games; fi
exit $code
""")
    (tools / "pkexec").chmod(0o755)
    a.inst.chmod(0o555)
    try:
        a.start(exe="/usr/games/wolf-shell")
        said, left = {}, []
        for code in (126, 127, 100):
            how.write_text(str(code))
            said[code] = a.get(EXITS, os_="linux-deb").get("error", "")
            left += (a.data / "updates").glob("*")
        calls = (T / "deb/asked").read_text()
        if calls.count("/usr/bin/apt-get install -y /") != 3 or "no package" in calls:
            raise RuntimeError(f"the password window was not asked for as expected: {calls}")
        check("17-cancelled", "the password window is cancelled: it says that nothing has changed", "nothing was changed" in said[126] and a.answers(), said[126])
        check("17-no-agent", "the system can't ask for a password: it says how to update by hand", re.search("releases|by hand|download", said[127], re.I), said[127])
        check("17-fails", "apt fails: a message that helps", "try again" in said[100] and a.answers(), said[100])
        check("17-tidy", "the downloaded packages are deleted, the program is unchanged", not left and sha(a.exe) == sha(KEYED), left)
        how.write_text("0")
        r = a.get(EXITS, os_="linux-deb")
        time.sleep(0.5)
        check("18", "a .deb with a version that does not start: the old one stays open, or comes back", until(lambda: not a.pids(), 5) == False and a.answers(), f"{r}; nothing runs, and there is no copy of the old version")
    finally:
        a.inst.chmod(0o755)
        a.end()


def package(version, program):
    """Packs it as shell-linux.yml does: the folder that has the .deb and .tar.gz"""
    yml = (REPO / ".github/workflows/shell-linux.yml").read_text().split("- name: Package (.tar.gz + .deb)\n", 1)[1]
    lines = yml.split("run: |\n", 1)[1].split("\n")
    indent = len(lines[0]) - len(lines[0].lstrip())
    step = []
    for l in lines:
        if l.strip() and len(l) - len(l.lstrip()) < indent:
            break
        step.append(l[indent:])
    d = T / f"package-{version}"
    (d / "rust").mkdir(parents=True)
    (d / "out").mkdir()
    (d / "rust/Cargo.toml").write_text(f'version = "{version}"\n')
    for n in ("packaging", "docs"):
        (d / n).symlink_to(REPO / n)
    r = sh("bash", "-ec", "\n".join(step).replace("/tmp/wolf-shell.stripped", str(program)), cwd=d)
    if r.returncode:
        raise RuntimeError("packing: " + r.stdout)
    return d / "out"


def deb_package():
    root = T / "debroot"
    db = root / "var/lib/dpkg"

    def fresh(*has):
        """An empty system, for dpkg only"""
        shutil.rmtree(root, ignore_errors=True)
        for n in ("info", "updates"):
            (db / n).mkdir(parents=True)
        (db / "status").write_text("".join(f"Package: {p}\nStatus: install ok installed\nArchitecture: amd64\nMaintainer: a <a@localhost>\nVersion: 9\nDescription: a\n\n" for p in has))
        for p in has:
            (db / f"info/{p}.list").touch()
    dpkg = lambda *a: sh("dpkg", f"--root={root}", "--force-not-root", *a)
    old, new = (package(v, BIN) / "wolflite-linux-x86_64.deb" for v in ("9.0.1", "9.0.2"))

    fresh()
    r = dpkg("-i", old)
    check("20-dpkg", "the .deb without what it needs: dpkg says which package is missing", r.returncode and "libwebkit2gtk-4.1-0" in r.stdout and "libgtk-3-0" in r.stdout, r.stdout)

    fresh("libwebkit2gtk-4.1-0", "libgtk-3-0")
    r = dpkg("-i", old)
    entry = root / "usr/share/applications/wolflite.desktop"
    v = sh("desktop-file-validate", entry)
    check("24-install", "the .deb installs, with a menu entry that is valid", r.returncode == 0 and (root / "usr/bin/wolf-shell").is_file() and v.returncode == 0 and not v.stdout.strip(), r.stdout + v.stdout)

    # A page from the file manager, with what the menu entry offers
    page = T / "a page.html"
    page.write_text("<title>Local file</title>hi")
    promised = "text/html" in re.search("^MimeType=(.*)", entry.read_text(), re.M)[1]
    a = App("file", None, manifest=OTHER + "/plain.json", inst=root / "usr/bin")
    a.start(page.as_uri())
    here = lambda: [u for u in a.tabs() if "page.html" in u]
    check("19", "a page opened from the file manager is shown (or HTML files are not offered)", not promised or until(here, 8), (a.tabs(), entry.name + " offers text/html"))
    p = sh(a.exe, str(page), env=a.env)
    check("19-second", "... also when WolfLite runs already, and by its plain path", p.returncode == 0 and (not promised or until(here, 5)), (p.returncode, a.tabs()))
    s = a.offered()
    check("13", "update information from a plain http address: refused, nobody asked", "https" in (s.get("error") or "") and not asked("/plain.json"), s)

    a.api("/api/bookmarks/add?title=Kept&url=https%3A%2F%2Fkept.invalid%2F")
    r = dpkg("-i", new)
    v = dpkg("-V", "wolflite-shell")
    check("24-upgrade", "upgraded while it runs: it runs on", r.returncode == 0 and v.returncode == 0 and "wolf-shell" not in v.stdout and a.answers(), r.stdout + v.stdout)
    a.close()
    a.end()
    a.start()
    check("24-data", "the upgraded one starts, and has the bookmarks", a.api("/api/bookmarks/check?url=https%3A%2F%2Fkept.invalid%2F").get("bookmarked"), a.said()[-300:])
    a.close()
    a.end()
    back = dpkg("-i", old)
    r = dpkg("-r", "wolflite-shell")
    p = dpkg("-P", "wolflite-shell")
    left = [f for f in (root / "usr").rglob("*") if not f.is_dir()] if (root / "usr").exists() else []
    check("24-remove", "an older .deb over it, remove and purge: nothing is left but your data", [back.returncode, r.returncode, p.returncode] == [0] * 3 and not left and (a.data / "bookmarks.json").is_file(), (back.stdout, r.stdout, p.stdout, left))


def by_script():
    """install.sh. No WolfLite runs here: where one would be started, `env` takes its place, which says that it ran."""
    out = package("9.0.0", BIN)
    fake = T / "fake"
    fake.mkdir()
    for n, text in {"apt-get": "exit 0", "sudo": "exit 1", "dpkg-query": "echo install ok installed", "update-desktop-database": f"echo $@ >> {T}/refreshed"}.items():
        (fake / n).write_text(f"#!/bin/sh\n{text}\n")
        (fake / n).chmod(0o755)
    env = {**BASE, "PATH": f"{fake}:{BASE['PATH']}"}

    def unpacked(name, program):
        d = T / name
        d.mkdir()
        sh("tar", "-xzf", out / "wolflite-linux-x86_64.tar.gz", "-C", d)
        d /= "wolflite-linux-x86_64"
        if program is not None:
            (d / "program").write_bytes(program)
            put(d / "program", d / "bin/wolf-shell")
        return d / "install.sh"

    def run(script, home, *args):
        home.mkdir(exist_ok=True)
        return sh("sh", script, *args, env={**env, "HOME": str(home), "PREFIX": f"{home}/.local"})
    files = lambda home: sorted(str(f.relative_to(home)) for f in home.rglob("*") if not f.is_dir())

    # Not for this computer
    arm = bytearray(BIN.read_bytes())
    arm[18] = 0xB7 if arm[18] != 0xB7 else 0x3E
    gone = BIN.read_bytes().replace(b"libwebkit2gtk-4.1.so.0", b"libwebkit2gtk-0.0.so.0")
    for id, what, program in (("21-arm", "a program for another processor", bytes(arm)), ("21-damaged", "a damaged program", b"not a program\n"), ("20-script", "without WebKitGTK", gone)):
        home = T / f"home-{id}"
        r = run(unpacked(id, program), home)
        check(id, f"install.sh, {what}: it says why not, and installs nothing", r.returncode == 1 and len(r.stdout) > 20 and not files(home), (r.returncode, r.stdout, files(home)))

    # WebKitGTK is gone later
    (T / "gone.bin").write_bytes(gone)
    put(T / "gone.bin", T / "gone")
    r = sh(T / "gone", timeout=20)
    check("20-terminal", "without WebKitGTK, from a terminal: exit code 127 and the name of what is missing", r.returncode == 127 and "libwebkit2gtk-0.0.so.0" in r.stdout, (r.returncode, r.stdout))
    home, script = T / "home-menu", unpacked("menu", None)
    r = run(script, home)
    entry = home / ".local/share/applications/wolflite.desktop"
    v = sh("desktop-file-validate", entry)
    check("24-script", "install.sh installs, with a menu entry that is valid", r.returncode == 0 and sha(home / ".local/bin/wolf-shell") == sha(BIN) and v.returncode == 0, r.stdout + v.stdout)
    put(T / "gone", home / ".local/bin/wolf-shell")
    screen = {**env, "DISPLAY": display(), "HOME": str(home)}
    sh("gio", "launch", entry, env=screen)
    windows = until(lambda: sh("xdotool", "search", "--onlyvisible", "--name", ".+", env=screen).stdout.strip(), 4)
    check("20-menu", "... and from the menu: something shows", windows, "no window at all")

    # Unusual folders
    stand_in = Path(shutil.which("env")).read_bytes()
    script = unpacked("folders", stand_in)
    for id, name in (("22-space", "my home"), ("22-and", "a&b"), ("22-bar", "a|b")):
        home = T / name
        r = run(script, home)
        entry = home / ".local/share/applications/wolflite.desktop"
        ran = r.returncode == 0 and "DID_IT_RUN=yes" in sh("gio", "launch", entry, env={**env, "DID_IT_RUN": "yes"}).stdout
        plain = r.returncode and "sed:" not in r.stdout and not files(home)
        line = re.search("^Exec=.*", entry.read_text(), re.M)[0] if entry.exists() else "no entry"
        check(id, f"install.sh in a folder called '{name}': the menu entry starts it, or it says that it can't", ran or plain, (r.returncode, r.stdout[-200:], line))

    # Uninstalling
    script, home = unpacked("remove", None), T / "home-remove"
    run(script, home)
    for n in ("old", "bad"):  # as an update on probation leaves them
        (home / f".local/bin/wolf-shell.{n}").touch()
    data = home / ".local/share/wolflite/bookmarks.json"
    data.parent.mkdir()
    data.write_text("[]")
    (T / "refreshed").unlink(missing_ok=True)
    r = run(script, home, "--uninstall")
    left = [f for f in files(home) if "share/wolflite/" not in f]
    check("23", "uninstall: the program and menu entry are gone, your data is not", r.returncode == 0 and data.is_file() and not [f for f in left if not f.endswith((".old", ".bad"))], (r.stdout, left))
    check("23-leftovers", "uninstall: nothing of an update is left either", not left, left)
    check("23-data", "uninstall says that bookmarks and history are kept", re.search("bookmark|history|data", r.stdout, re.I), r.stdout)
    check("23-menu", "uninstall refreshes the menu", (T / "refreshed").exists(), "update-desktop-database was not run")
    r = run(script, home, "--uninstall")
    check("23-nothing", "uninstall where there is nothing: it doesn't say that it removed WolfLite", "WolfLite removed" not in r.stdout, r.stdout)


# ================================================================ all of them
# With the checks each has to come to. Two WolfLites at a time; what needs none runs beside them.
GROUPS = [
    (stalled, "8-usable 8 27 27-leftover 27-swap"),
    (offers, "11 10 10-says-so 10-notes 12 13-file 13-redirect 26 26-file 16 14-changed 14-cut 14-short 14-long 14-endless 14-then-good 14-data 14-settles 14-closes 14-quiet"),
    (slow_to_close, "28-slow"),
    (hung, "28-hung"),
    (new_one_exits, "1"),
    (new_one_is_no_program, "7 7-again 5 5-whole"),
    (deb_package, "20-dpkg 24-install 19 19-second 13 24-upgrade 24-data 24-remove"),
    (private_windows, "10-other-key 3-control 4 3"),
    (short_visits, "2 9 9-version"),
    (offline, "6-calm 6"),
    (full_disk, "15-data 15-bookmarks 15-folder 15-starts"),
    (by_deb, "17-cancelled 17-no-agent 17-fails 17-tidy 18"),
]
APART = [(by_script, "21-arm 21-damaged 20-script 20-terminal 24-script 20-menu 22-space 22-and 22-bar 23 23-leftovers 23-data 23-menu 23-nothing")]
ALL = GROUPS + APART
if only := os.environ.get("ONLY"):  # (while working on one: ONLY="offers hung")
    GROUPS, APART = ([g for g in l if g[0].__name__ in only.split()] for l in (GROUPS, APART))


def work(queue):
    while True:
        with lock:
            if not queue:
                return
            group, ids = queue.pop(0)
        t, why = time.time(), ""
        try:
            group()
        except Exception as e:
            why = f"{type(e).__name__}: {e} (line {traceback.extract_tb(e.__traceback__)[-1].lineno})"
        for id in ids.split():
            if id not in results:
                results[id] = "FAIL"
                say(f"FAIL: [{id}] not reached: {why[:900]}")
        if os.environ.get("ONLY") or why:
            say(f"# {group.__name__}: {time.time() - t:.0f} s {why[:900]}")


def stop(*_):
    raise KeyboardInterrupt


signal.signal(signal.SIGTERM, stop)
began = time.time()
try:
    if missing := [t for t in "Xvfb dbus-daemon openssl xdotool strace ss setpriv unshare dpkg dpkg-deb gio desktop-file-validate cc".split() if not shutil.which(t)]:
        raise SystemExit(f"FAIL: these programs are needed: {missing}")
    if not os.environ.get("DISPLAY"):
        BASE["DISPLAY"] = display()
    if not os.environ.get("DBUS_SESSION_BUS_ADDRESS"):
        bus = subprocess.Popen(["dbus-daemon", "--session", "--nofork", "--print-address=1"], env=BASE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
        helpers.append(bus)
        BASE["DBUS_SESSION_BUS_ADDRESS"] = bus.stdout.readline().strip()
    SITE, OTHER = site("127.0.0.1"), site("127.0.0.2")
    KEYED = T / "keyed"
    genuine = re.search(r'None => "([0-9a-f]{64})"', (REPO / "rust/wl-update/src/lib.rs").read_text())[1].encode()
    program = BIN.read_bytes()
    if program.count(genuine) != 1:
        raise SystemExit("FAIL: the program does not have the public key of rust/wl-update/src/lib.rs in it once")
    KEYED.write_bytes(program.replace(genuine, make_key().encode()))
    KEYED.chmod(0o755)
    threads = [threading.Thread(target=work, args=(q,), daemon=True) for q in (GROUPS, GROUPS, APART)]
    [t.start() for t in threads]
    [t.join() for t in threads]
finally:
    clean_up()
count = lambda s: list(results.values()).count(s)
print(f"{len(results)} checks: {count('ok')} ok, {count('known failing')} known failing, {count('skip')} skipped, {count('FAIL')} FAIL, in {time.time() - began:.0f} s")
unknown = set(KNOWN_FAILING) - {i for _, ids in ALL for i in ids.split()}
print("UPDATE AND PACKAGING TEST " + ("FAILED" if count("FAIL") or unknown or not results else "OK"), *unknown)
sys.exit(1 if count("FAIL") or unknown or not results else 0)
