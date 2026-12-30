#!/usr/bin/env python3
"""Headless test of what WolfLite does when it is started somewhere bad: no display, a data folder
that can't be written, a full disk, messages nobody can read, odd arguments, settings and limits.

    smoke-fail-startup.py <path-to-wolf-shell> [<only checks whose name has this in it> ...]
Starts everything it needs itself (a session bus, Xvfb) and ends it again; also fine under
`xvfb-run ... dbus-run-session --` like the others. Needs xvfb, dbus, xdotool, iproute2 (ss) and
util-linux (unshare, setpriv). With weston and gtk-launch (libgtk-3-bin) it tests a little more.

Full and read-only disks are small ones in memory, mounted where only this test sees them. It has
a network of its own too, with nothing in it: a WolfLite that answers on port 8090 here (another
test's) would be given what this one starts. Both take root or user namespaces; without either the
checks that need a disk are skipped, and it says so."""
import collections, hashlib, json, os, re, shlex, shutil, signal, socket, subprocess, sys, tempfile, threading, time
from pathlib import Path
from urllib.parse import quote
from urllib.request import ProxyHandler, build_opener

# ---------------------------------------------------------------- KNOWN_FAILING
# What WolfLite gets wrong today. These checks still run and are reported, but do not fail the
# test. Whoever fixes one takes it off this list; then it counts like the others.
KNOWN_FAILING = {
    # A message that can't be written ends the thread that says it (eprintln! panics)
    "stderr-full": "exit code 101, no window",
    "stderr-gone-saves-again": "the thread that saves has ended",
    "stderr-gone-close": "exit code 101, and the last changes are not saved",
    # main() reads its arguments with std::env::args()
    "args-not-utf8": "exit code 101, no window",
    "args-not-utf8-second": "exit code 101",
    # launch.rs, asked(): what it does not take is dropped without a word
    "args-file-first": "wolflite.desktop offers it for HTML files, but it opens none",
    "args-file-address": "ignored", "args-file-path": "ignored", "args-file-relative": "ignored",
    "args-no-scheme": "ignored", "args-space": "ignored", "args-about": "ignored",
    "args-several": "only the first is opened",
    "args-unknown-flag": "ignored",
    "args-misspelt-private": "opened in a normal window",
    "args-help": "starts the browser", "args-version": "starts the browser",
    "args-too-long": "says that WolfLite does not answer, and to log out",
    # The display is looked for last, by GTK, which ends the program
    "display-none-says": "only a GTK warning", "display-wrong-says": "only a GTK warning", "display-wayland-gone-says": "only a GTK warning",
    "display-none-leaves-nothing": "its socket stays",
    # A data folder that can't be written is only mentioned on stderr
    "data-is-file-shown": "not shown", "data-readonly-shown": "not shown", "data-forbidden-shown": "not shown",
    "data-readonly-second": "a second browser runs in the same data folder",
    "data-full-log": "a message every 1.5 s",
    "data-shared-mode": "set to 700 at each start",
    "data-not-utf8": "the web engine's files go to another folder",
    "home-relative-xdg": "used, below the current folder",
    "home-unset": "data goes to /tmp/wolflite", "home-unset-foreign": "used, whoever made it",
    "runtime-unset-private": "a private window's files are in the data folder",
    "runtime-unset-private-crash": "they stay there",
    "runtime-other": "says that WolfLite does not answer",
    "runtime-none-second": "a second browser runs in the same data folder",
    "env-port-bad-says": "no message",
    "port-silent": "5 s before there is a window",
    # wl-update, startup_check(): counts every start that does not last 20 s
    "update-no-display": "the update is undone", "update-closed": "the update is undone",
    # install.sh writes Exec= without quotes, with sed
    "install-space": "the menu entry starts nothing", "install-signs": "install.sh fails",
}

HERE = Path(__file__).resolve().parent
UID = os.geteuid()


# ---------------------------------------------------------------- outside: a place of its own
def ours(marker):
    """The processes that have this in their environment."""
    for p in Path("/proc").iterdir():
        if p.name.isdigit() and int(p.name) != os.getpid():
            try:
                if marker.encode() in (p / "environ").read_bytes().split(b"\0"):
                    yield int(p.name)
            except OSError:
                pass


def end_all(marker):
    for _ in range(50):
        left = list(ours(marker))
        if not left:
            return
        for pid in left:
            try:
                os.kill(pid, signal.SIGKILL)
            except OSError:
                pass
        time.sleep(0.05)


if "WL_FAIL_INSIDE" not in os.environ:
    if len(sys.argv) < 2 or not os.access(sys.argv[1], os.X_OK):
        sys.exit("usage: smoke-fail-startup.py <path-to-wolf-shell> [<only these checks> ...]")
    place = tempfile.mkdtemp(prefix="wl-fs-")
    shutil.copy(sys.argv[1], place + "/wolf-shell")
    alone = next((a for a in (["unshare", "-mn"], ["unshare", "-rmn"]) if subprocess.run(
        a + ["sh", "-c", 'ip link set lo up && mount -t tmpfs tmpfs "$0"', place], capture_output=True).returncode == 0), [])
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(1))
    code = 1
    try:
        code = subprocess.run(alone + ["dbus-run-session", "--", sys.executable, os.path.abspath(__file__), place, *sys.argv[2:]],
                              env=os.environ | {"WL_FAIL_INSIDE": place, "WL_FAIL_MOUNT": "1" if alone else ""}).returncode
    except KeyboardInterrupt:
        pass
    finally:
        end_all("WL_FAIL_INSIDE=" + place)
        shutil.rmtree(place, ignore_errors=True)
    sys.exit(code)

# ---------------------------------------------------------------- inside: helpers
T, ONLY = Path(sys.argv[1]), sys.argv[2:]
BIN = str(T / "wolf-shell")
MOUNT = bool(os.environ["WL_FAIL_MOUNT"])
direct = build_opener(ProxyHandler({}))  # (never by way of a proxy)
count = collections.Counter()
number = iter(range(1, 10000))


class NotReady(Exception):
    """The test could not get as far as what it wants to look at. Never a known failure."""


def check(name, what, ok, more=""):
    seen.add(name)
    if ok:
        kind = "ok" if name not in KNOWN_FAILING else "ok (NO LONGER FAILS: take it off KNOWN_FAILING)"
        count["ok"] += 1
    elif name in KNOWN_FAILING:
        kind = "known failing"
        count["known failing"] += 1
    else:
        kind = "FAIL"
        count["FAIL"] += 1
    print(f"{kind}: {name}: {what}" + ("" if ok or more == "" else f"  ({str(more).strip()[-300:]})"), flush=True)


def skip(name, why):
    seen.add(name)
    count["skipped"] += 1
    print(f"skipped: {name}: {why}", flush=True)


seen, sections = set(), []


def section(*names, mount=False):
    """A function that does these checks. All of them have to be reported by it."""
    def add(f):
        sections.append((f, names, mount))
        return f
    return add


def until(f, seconds=30):
    end = time.time() + seconds
    while not (r := f()) and time.time() < end:
        time.sleep(0.1)
    return r


def new_dir(what="d", mode=0o700):
    d = T / f"{what}{next(number)}"
    d.mkdir(mode=mode)
    d.chmod(mode)
    return d


def free_port():
    while True:
        port = 22100 + next(number) % 100
        with socket.socket() as s:
            try:
                s.bind(("127.0.0.1", port))
                return port
            except OSError:
                pass


def sha(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def mounted(what, options):
    d = new_dir(what)
    subprocess.run(["mount", "-t", "tmpfs", "-o", options, "tmpfs", d], check=True)
    return d


def fill(d):
    """Leaves no byte free there. Returns the file that takes it all."""
    f = d / "fill"
    with open(f, "ab", buffering=0) as out:
        for size in (65536, 4096, 1):
            try:
                while True:
                    out.write(b"\0" * size)
            except OSError:
                pass
    if os.statvfs(d).f_bavail:
        raise NotReady("could not fill the disk")
    return f


class App:
    """One start of WolfLite. `env` changes its environment (None: not set). Its data folder is
    a new one that does not exist yet, unless given."""

    def __init__(self, *args, data=None, run=None, env=(), hook=True, wrap=(), binary=BIN, stderr=None, **popen):
        self.data = Path(data) if data else T / f"data{next(number)}" / "wolflite"
        self.port = free_port() if hook else None
        self.run = run or new_dir("run")
        self.log = T / f"log{next(number)}"
        e = {"PATH": os.environ["PATH"], "HOME": str(T / "home"), "LANG": "C.UTF-8", "DISPLAY": DISPLAY, "GDK_BACKEND": "x11",
             "DBUS_SESSION_BUS_ADDRESS": os.environ["DBUS_SESSION_BUS_ADDRESS"], "WL_FAIL_INSIDE": str(T), "WL_FAIL_APP": str(T),
             "WEBKIT_DISABLE_SANDBOX_THISISSAFE": "1", "WEBKIT_DISABLE_DMABUF_RENDERER": "1", "LIBGL_ALWAYS_SOFTWARE": "1",
             "XDG_RUNTIME_DIR": str(self.run), "WOLFLITE_DATA_DIR": str(self.data), "WOLFLITE_TEST_HTTP": str(self.port) if hook else None}
        e |= dict(env)
        e = {k: v for k, v in e.items() if v is not None}
        with open(self.log, "wb") as log:
            popen = {"stdin": subprocess.DEVNULL, "stdout": log, "stderr": stderr or log, "start_new_session": True} | popen
            self.p = subprocess.Popen([*wrap, binary, *args], env=e, **popen)
        self.pid = self.p.pid

    def said(self): return self.log.read_text("utf8", "replace")
    def told(self):
        """Its own words to whoever started it, without what is only there for tests."""
        return "\n".join(l for l in self.said().splitlines() if "WolfLite" in l and "FOR TESTS" not in l and "panicked" not in l)
    def panicked(self): return "panicked at" in self.said()
    def ended(self): return self.p.poll() is not None

    def api(self, path, patience=8):
        try:
            with direct.open(f"http://127.0.0.1:{self.port}{path}", timeout=patience) as r:
                return json.load(r)
        except Exception:
            return {}

    def tabs(self): return [t["url"][:200] for t in self.api("/api/tabs").get("tabs", [])]
    def has_tab(self, part, seconds=10): return until(lambda: any(part in u for u in self.tabs()), seconds)
    def bookmark(self, url, title="T"): return self.api(f"/api/bookmarks/add?title={quote(title)}&url={quote(url, safe='')}")

    def titles(self):
        """Of its windows that can be seen."""
        ids = subprocess.run(["xdotool", "search", "--all", "--onlyvisible", "--pid", str(self.pid), "--name", "."],
                             env=os.environ | {"DISPLAY": DISPLAY}, capture_output=True, text=True).stdout.split()
        return [subprocess.run(["xdotool", "getwindowname", i], env=os.environ | {"DISPLAY": DISPLAY}, capture_output=True, text=True).stdout.strip() for i in ids]
    def windows(self): return len([t for t in self.titles() if t in ("WolfLite", "WolfLite (private)")])
    def dialog(self): return next((t for t in self.titles() if t not in ("", "WolfLite", "WolfLite (private)")), None)

    def answers(self): return "tabs" in self.api("/api/tabs", 3)
    def runs(self, seconds=40):
        """Has it got as far as a window (and answers)? Not if it ended."""
        until(lambda: self.ended() or (not self.port or self.answers()) and self.windows(), seconds)
        return not self.ended() and (not self.port or self.answers()) and self.windows() > 0
    def up(self):
        if not self.runs():
            raise NotReady(f"WolfLite did not start: exit code {self.p.poll()}: {self.said()[-600:]}")
        return self

    def ends(self, seconds=25):
        """Waits until it ended or shows a dialog, which nobody will close. Its exit code, or None."""
        until(lambda: self.ended() or self.dialog(), seconds)
        return self.p.poll()
    def close(self):
        """As it does when the last window is closed. Its exit code, or None if it does not end."""
        self.api("/api/window/close")
        until(self.ended, 20)
        return self.p.poll()
    def kill(self):
        self.p.kill()
        self.p.wait()
    def how(self): return f"exit code {self.p.poll()}, dialog {self.dialog()!r}, said: {self.said()[-300:]!r}"


def second(first, *args, **more):
    """WolfLite once more, for the same data folder: as a menu or another program starts it."""
    return App(*args, data=first.data, run=more.pop("run", first.run), hook=False, **more)


def good_data(d):
    """What somebody has who used it before."""
    d.mkdir(parents=True, exist_ok=True)
    json.dump([{"id": 1, "title": "Kept", "url": "https://kept.invalid/", "ts": 1}], open(d / "bookmarks.json", "w"))
    json.dump({"dim_strength": 33, "update_check": False}, open(d / "settings.json", "w"))
    return {n: sha(d / n) for n in ("bookmarks.json", "settings.json")}


def same_data(d, before):
    return all((d / n).exists() and sha(d / n) == s for n, s in before.items())


def left_over(d):
    return [str(f.relative_to(d)) for f in d.rglob("*") if f.name.endswith(".tmp") or ".corrupt-" in f.name]


# ---------------------------------------------------------------- messages nobody can read
@section("stderr-full", "stderr-full-data")
def stderr_full():
    data = new_dir("data")
    (data / "settings.json").write_text("{ not json")  # (so that there is something to say)
    with open("/dev/full", "w") as full:
        a = App(data=data, hook=False, stderr=full)
    check("stderr-full", "its messages go to a full disk, and it has one at the start: it still opens", a.runs(), a.how())
    kept = [f.name for f in data.glob("settings.json.corrupt-*") if f.read_bytes() == b"{ not json"]
    check("stderr-full-data", "... and the settings it could not read are set aside, not lost", kept, os.listdir(data))


@section("stderr-gone-full-disk", "stderr-gone-close", "stderr-gone-saves-again", mount=True)
def stderr_gone():
    disk = mounted("full", "size=12m")
    read, write = os.pipe()
    a = App(data=disk / "data", stderr=write)
    os.close(write)
    heard = b""
    while b"FOR TESTS" not in heard and (more := os.read(read, 4096)):
        heard += more
    a.up()
    os.close(read)  # the terminal is closed, or `head` has seen enough
    room = fill(disk)
    a.api("/api/tabs/new?url=https://one.invalid/")
    # it tries to save every 1.5 s, and can't say that it doesn't work
    until(lambda: a.ended() or not a.answers(), 5)
    check("stderr-gone-full-disk", "nobody reads its messages any more, and the disk is full: it goes on", a.answers() and a.has_tab("one.invalid"), a.how())
    room.unlink()
    a.api("/api/tabs/new?url=https://two.invalid/")
    saved = until(lambda: any(b"two.invalid" in f.read_bytes() for f in (disk / "data").glob("*.json")), 8)
    check("stderr-gone-saves-again", "... once there is room, it saves the open tabs", saved)
    code = a.close()
    check("stderr-gone-close", "... and it closes as always", code == 0, a.how())


# ---------------------------------------------------------------- arguments
@section("args-not-utf8", "args-not-utf8-second")
def not_utf8():
    a = App(b"/tmp/caf\xe9.html")
    check("args-not-utf8", "a file name that is not UTF-8: it opens", a.runs(), a.how())
    a.kill()
    a = App().up()
    b = second(a, b"https://odd.invalid/\xff")
    check("args-not-utf8-second", "an address that is not UTF-8, when it runs already: no crash", b.ends() == 0 and not b.panicked(), b.how())


def opened_or_told(first, arg, expect, **more):
    """Started once more with this: either it opens, or whoever asked hears why not."""
    b = second(first, arg, **more)
    b.ends()
    return b.ended() and first.has_tab(expect, 2) or b.told() or b.dialog(), b


@section("args-file-first", "args-file-address", "args-file-path", "args-file-relative", "args-no-scheme", "args-space", "args-capitals", "args-about",
         "args-long", "args-too-long", "args-several", "args-unknown-flag", "args-misspelt-private")
def arguments():
    page = T / "my page.html"
    page.write_text("<title>LOCALFILE</title>hi")
    offers = "text/html" in (HERE / "wolflite.desktop").read_text()
    a = App(page.as_uri())
    a.up()
    opened = a.has_tab("my%20page.html", 3)
    check("args-file-first", "its menu entry offers it for HTML files only if it opens them" if offers else "a file it does not open is not ignored without a word",
          opened or not offers and (a.told() or a.dialog()), f"tabs: {a.tabs()}, menu entry offers text/html: {offers}")
    for name, arg, expect, more in [
            ("args-file-address", page.as_uri(), "my%20page.html", {}),
            ("args-file-path", str(page), "my%20page.html", {}),
            ("args-file-relative", page.name, "my%20page.html", {"cwd": T}),
            ("args-no-scheme", "plain.invalid", "https://plain.invalid", {}),
            ("args-space", "https://space.invalid/a b", "space.invalid/a%20b", {}),
            ("args-capitals", "HTTPS://CAPITALS.INVALID/", "apitals.invalid", {}),
            ("args-about", "about:blank", "about:blank", {})]:
        done, b = opened_or_told(a, arg, expect, **more)
        shown = arg.replace(str(T), "...")
        check(name, f"started with {shown!r}, when it runs already: it opens that, or says why not", done, f"exit code {b.p.poll()}, said nothing, tabs: {a.tabs()[-3:]}")

    b = second(a, "https://long.invalid/" + "a" * 60000)
    check("args-long", "an address of 60,000 characters is opened", b.ends() == 0 and a.has_tab("long.invalid/aaa"), b.how())
    b = second(a, "https://toolong.invalid/" + "a" * 70000)
    code = b.ends()
    check("args-too-long", "one of 70,000 is opened, or it is called too long (not: WolfLite does not answer)",
          code == 0 and a.has_tab("toolong.invalid") or "too long" in b.told().lower() and "does not answer" not in b.told(), b.how())
    b.kill()

    b = second(a, "https://several-1.invalid/", "https://several-2.invalid/", "https://several-3.invalid/")
    b.ends()
    check("args-several", "of three addresses all three are opened", a.has_tab("several-1.") and all(a.has_tab(f"several-{i}.", 2) for i in (2, 3)), a.tabs()[-3:])

    b = second(a, "--no-such-flag")
    b.ends()
    check("args-unknown-flag", "a flag it does not know is mentioned", "no-such-flag" in b.said() or b.dialog(), b.how())
    b = second(a, "--privat-window", "https://secret.invalid/")
    b.ends()
    check("args-misspelt-private", "--privat-window (misspelt) does not open the address in a window that isn't private",
          b.ended() and a.answers() and not a.has_tab("secret.invalid", 2), "it is among the normal tabs")


@section("args-help", "args-version", "args-internal")
def flags():
    for flag, expect in ("--help", "--private-window"), ("--version", r"\d+\.\d+\.\d+"):
        a = App(flag, hook=False, env={"DISPLAY": None}, stdout=(out := open(T / "out", "w+")))
        code = a.ends(10)
        out.seek(0)
        check("args-" + flag[2:], f"{flag} prints what it says and ends with 0, without a display", code == 0 and re.search(expect, out.read()), a.how())
    # those WolfLite gives itself, with nothing or nonsense after them
    a = App("--forget")
    wrong = [] if a.ends(10) == 0 and not a.panicked() else [("--forget", a.how())]
    a = App("--at", "1,2", "--instead", "x", "--opener-channel", "../../x", "--private")
    if not until(lambda: a.ended() or a.windows(), 40) or a.ended() or a.panicked():
        wrong.append(("--private", a.how()))
    check("args-internal", "its own flags, used wrongly by hand, do no harm", not wrong, wrong)


# ---------------------------------------------------------------- the display
def no_display(name, env, seconds=15):
    a = App(hook=False, env=env)
    code = a.ends(seconds)
    check(name + "-ends", "it ends soon, with an exit code that says it failed", code not in (None, 0), a.how())
    words = [l for l in a.told().splitlines() if re.search("display|desktop|screen", l, re.I)]
    check(name + "-says", "it says in its own words that it needs a display, without a Rust panic", words and not a.panicked(), a.how())
    return a


@section("display-none-ends", "display-none-says", "display-none-leaves-nothing", "display-none-next", "display-wrong-ends", "display-wrong-says",
         "display-wayland-gone-ends", "display-wayland-gone-says")
def displays():
    data = new_dir("data") / "d"
    before = good_data(data)
    a = App(hook=False, data=data, env={"DISPLAY": None, "GDK_BACKEND": None})
    code = a.ends(15)
    left = [f.name for f in a.run.rglob("*.sock")]
    check("display-none-leaves-nothing", "it leaves no socket behind", code and not left, left or a.how())
    no_display("display-none", {"DISPLAY": None, "GDK_BACKEND": None})
    b = App(data=data, run=a.run).up()
    check("display-none-next", "the next start, with a display, works, and all data is there",
          b.bookmark("https://next.invalid/").get("ok") and "kept.invalid" in (data / "bookmarks.json").read_text() and same_data(data, {"settings.json": before["settings.json"]}))
    b.kill()
    no_display("display-wrong", {"DISPLAY": ":987", "GDK_BACKEND": None})
    no_display("display-wayland-gone", {"DISPLAY": None, "WAYLAND_DISPLAY": "nothing-there", "GDK_BACKEND": "wayland"})


@section("display-wayland-gone-x11")
def wayland_gone():
    a = App(env={"GDK_BACKEND": None, "WAYLAND_DISPLAY": "wayland-gone"})
    check("display-wayland-gone-x11", "WAYLAND_DISPLAY points to nothing, but there is X11: it uses that", a.runs(), a.how())


@section("display-wayland")
def wayland():
    if not shutil.which("weston"):
        return skip("display-wayland", "no weston")
    run = new_dir("run")
    w = subprocess.Popen(["weston", "--backend=headless", "--socket=wl-test", "--idle-time=0"], env=os.environ | {"XDG_RUNTIME_DIR": str(run), "WL_FAIL_APP": str(T)},
                         stdout=open(T / "weston", "w"), stderr=subprocess.STDOUT)
    if not until(lambda: (run / "wl-test").exists() or w.poll() is not None, 15) or w.poll() is not None:
        raise NotReady("weston did not start: " + (T / "weston").read_text()[-300:])
    a = App("https://wayland.invalid/", run=run, env={"DISPLAY": None, "GDK_BACKEND": None, "WAYLAND_DISPLAY": "wl-test"})
    if not until(lambda: a.ended() or a.answers(), 40) or a.ended():
        check("display-wayland", "it starts where there is only Wayland", False, a.how())
        return
    b = second(a, "https://wayland-2.invalid/", env={"DISPLAY": None, "GDK_BACKEND": None, "WAYLAND_DISPLAY": "wl-test"})
    ok = b.ends() == 0 and a.has_tab("wayland-2.invalid")
    check("display-wayland", "where there is only Wayland it runs, opens another address, and closes", ok and a.close() == 0, a.how())


@section("display-silent", "display-silent-after")
def silent_display():
    with socket.socket() as x:
        x.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        port = free_port()
        x.bind(("127.0.0.1", port))
        x.listen(8)
        a = App(hook=False, env={"DISPLAY": f"127.0.0.1:{port - 6000}"})
        x.settimeout(20)
        try:
            c, _ = x.accept()
        except TimeoutError:
            raise NotReady("it did not ask for its display: " + a.how())
        began = time.time()
        b = second(a, "https://second.invalid/")
        b.ends(30)
        check("display-silent", "one hangs because its display does not answer: a second start says so, within 25 s",
              not a.ended() and "does not answer" in b.told() and b.dialog() and time.time() - began < 25, b.how())
        b.kill()
        a.kill()
        c.close()
    a = App(data=a.data, run=a.run)
    check("display-silent-after", "after that one was killed it starts", a.runs(), a.how())


# ---------------------------------------------------------------- the data folder
def on_screen(a, folder):
    """Is the folder it can't use named where the user sees it? A dialog, or its own pages
    (which show what /api/state says)."""
    return a.dialog() or str(folder) in json.dumps(a.api("/api/state"))


def unusable(name, what, folder, **more):
    a = App(data=folder, **more)
    if not until(lambda: a.ended() or a.dialog() or a.answers() and a.windows(), 40) or a.panicked():
        check(name, f"{what}: it opens, or says why not", False, a.how())
        return a
    check(name, f"{what}: it opens, or says why not", (a.dialog() or not a.ended()) and not a.panicked(), a.how())
    if a.answers():
        answer = a.bookmark("https://t.invalid/")
        check(name + "-bookmark", "... a bookmark that can't be kept is refused", answer.get("error"), answer)
    else:
        check(name + "-bookmark", "... (no window, so no bookmark is lost)", a.dialog())
    check(name + "-shown", "... and the user sees that nothing is kept there", on_screen(a, folder), "only on stderr: " + a.told()[:300])
    return a


@section("data-is-file", "data-is-file-bookmark", "data-is-file-shown", "data-is-file-kept")
def data_is_file():
    f = T / "plainfile"
    f.write_text("mine")
    a = unusable("data-is-file", "the data folder is a plain file", f)
    check("data-is-file-kept", "... and that file is left alone", (a.dialog() or a.windows()) and f.is_file() and f.read_text() == "mine")


@section("data-readonly", "data-readonly-bookmark", "data-readonly-shown", "data-readonly-second", mount=True)
def data_readonly():
    a = unusable("data-readonly", "the data folder is on a read-only disk", mounted("ro", "ro,size=1m"))
    b = second(a, "https://second.invalid/")
    until(lambda: b.ended() or b.titles(), 30)
    check("data-readonly-second", "... and a second start gives its address to the first, as always", b.p.poll() == 0 and a.has_tab("second.invalid"),
          f"{b.windows()} window of its own; {b.how()}")


@section("data-forbidden", "data-forbidden-bookmark", "data-forbidden-shown")
def data_forbidden():
    d = new_dir("forbidden", 0o500)
    # (root may write anywhere, unless that is taken away)
    unusable("data-forbidden", "the data folder may not be written", d / "data", wrap=["setpriv", "--bounding-set=-dac_override,-dac_read_search"] if UID == 0 else [])


@section("data-full-starts", "data-full-refused", "data-full-kept", "data-full-tmp", "data-full-log", "data-full-again", mount=True)
def data_full():
    disk = mounted("full", "size=12m")
    before = good_data(disk / "data")
    room = fill(disk)
    a = App(data=disk / "data")
    ok = a.runs()
    check("data-full-starts", "the disk is full: it starts", ok, a.how())
    if not ok:
        raise NotReady("it did not start")
    answers = [a.bookmark("https://lost.invalid/"), a.api("/api/dim/set?on=1&strength=20")]
    check("data-full-refused", "... changes that can't be saved say so", all(x.get("error") or x.get("save_error") for x in answers), answers)
    a.api("/api/tabs/new?url=https://one.invalid/")
    often = lambda: max(collections.Counter(re.sub(r"\d+", "N", l) for l in a.told().splitlines()).values(), default=0)
    until(lambda: often() > 3, 8)
    check("data-full-log", "... it does not write the same message every 1.5 s (into a log on the same disk, perhaps)", often() <= 3, f"{often()} times: {a.told()[-150:]}")
    check("data-full-kept", "... all that was there is as it was", same_data(disk / "data", before))
    check("data-full-tmp", "... no half-written file stays", not left_over(disk / "data"), left_over(disk / "data"))
    room.unlink()
    a.bookmark("https://again.invalid/")
    saved = until(lambda: b"one.invalid" in b"".join(f.read_bytes() for f in (disk / "data").glob("*.json") if f.name != "bookmarks.json"), 8)
    marks = (disk / "data/bookmarks.json").read_text()
    check("data-full-again", "... and with room again it saves: tabs, a new bookmark, the old one", saved and "again.invalid" in marks and "kept.invalid" in marks)


@section("data-odd-names", "data-shared-mode", "data-not-utf8", "data-relative")
def data_names():
    d = new_dir("Übung data ", 0o755)
    (d / "other").write_text("mine")
    a = App(data=d).up()
    check("data-odd-names", "a folder with spaces and an Ü, that holds other things: all works and those stay",
          a.bookmark("https://t.invalid/").get("ok") and (d / "bookmarks.json").exists() and (d / "other").read_text() == "mine")
    check("data-shared-mode", "... and who may enter a folder it did not make is not changed", d.stat().st_mode & 0o777 == 0o755, oct(d.stat().st_mode & 0o777))
    a.kill()
    d = new_dir("odd")
    a = App(hook=False, env={"WOLFLITE_DATA_DIR": os.fsencode(d) + b"/caf\xe9"}).up()  # (the way in for tests needs UTF-8)
    if not until(lambda: list(d.glob("*/webview")), 10):
        raise NotReady("no web engine folder: " + a.how())
    check("data-not-utf8", "a folder whose name is not UTF-8: everything is in that one", os.listdir(os.fsencode(d)) == [b"caf\xe9"], os.listdir(os.fsencode(d)))
    d = new_dir("cwd")
    a = App(env={"WOLFLITE_DATA_DIR": "my data"}, cwd=d).up()
    ok = a.bookmark("https://t.invalid/").get("ok")
    check("data-relative", "a relative folder: everything is in that one", ok and os.listdir(d) == ["my data"] and (d / "my data/bookmarks.json").exists() and a.close() == 0, os.listdir(d))


@section("home-relative-xdg")
def relative_xdg():
    d, home = new_dir("cwd"), new_dir("home")
    a = App(hook=False, cwd=d, env={"WOLFLITE_DATA_DIR": None, "XDG_DATA_HOME": "relative", "HOME": str(home)}).up()
    check("home-relative-xdg", "a relative XDG_DATA_HOME is ignored, as the XDG rules say", (home / ".local/share/wolflite").is_dir() and not os.listdir(d), os.listdir(d))


@section("home-unset", "home-unset-foreign", mount=True)
def home_unset():
    # The home folder the user database has, for this start only: one of the test's own.
    home, tmp = new_dir("pwhome"), new_dir("tmp", 0o1777)
    passwd = T / "passwd"
    passwd.write_text(re.sub(rf"(?m)^([^:]*:[^:]*:{UID}:[^:]*:[^:]*:)[^:]*", rf"\g<1>{home}", Path("/etc/passwd").read_text()))
    passwd.chmod(0o644)
    theirs = tmp / "wolflite"
    theirs.mkdir(mode=0o755)
    (theirs / "bookmarks.json").write_text('[{"id":1,"title":"Planted","url":"https://planted.invalid/","ts":1}]')
    foreign = True
    try:
        for f in theirs, theirs / "bookmarks.json":
            os.chown(f, 65534, 65534)
    except OSError:
        foreign = False  # (in a user namespace there is only one user)
    before = sorted(os.listdir(theirs)), theirs.stat().st_mode
    a = App(hook=False, wrap=["unshare", "-m", "sh", "-c", 'mount --bind "$0" /etc/passwd && exec "$@"', passwd],
            env={"WOLFLITE_DATA_DIR": None, "HOME": None, "TMPDIR": str(tmp)})
    until(lambda: a.ended() or a.titles(), 40)
    if a.ended() and not a.told():
        raise NotReady(a.how())
    until(lambda: (theirs / "webview").exists(), 3)
    after = sorted(os.listdir(theirs)), theirs.stat().st_mode
    check("home-unset", "HOME is not set: it finds the home folder all the same, or says that it has no place (not: keeps data in /tmp)",
          (home / ".local/share/wolflite").exists() or a.dialog() or a.ended(), f"it uses {theirs}")
    if foreign:
        check("home-unset-foreign", "... and uses no folder in /tmp that somebody else prepared", after == before, f"{before} became {after}")
    else:
        skip("home-unset-foreign", "takes real root")


# ---------------------------------------------------------------- the runtime folder
@section("runtime-unset-private", "runtime-unset-private-crash", "runtime-missing-private")
def private_without_runtime():
    a = App("--private-window", "https://private.invalid/", env={"XDG_RUNTIME_DIR": None})
    private_up(a)
    until(lambda: list(a.data.glob("*private*")), 2)
    on_disk = [str(f.relative_to(a.data)) for d in a.data.glob("*private*") for f in d.rglob("*") if f.is_file()]
    check("runtime-unset-private", "no XDG_RUNTIME_DIR: what a private window has is not written to the data folder", not on_disk, on_disk[:4])
    a.kill()
    b = App(data=a.data, env={"XDG_RUNTIME_DIR": None}).up()
    left = lambda: [str(f.relative_to(a.data)) for d in a.data.glob("*private*") for f in d.rglob("*") if f.is_file()]
    until(lambda: not left(), 5)
    check("runtime-unset-private-crash", "... and if it crashed, the next start removes it", b.answers() and not left(), left()[:4])
    b.kill()
    a = App("--private-window", "https://private.invalid/", env={"XDG_RUNTIME_DIR": str(T / "nothing-there")})
    private_up(a)
    check("runtime-missing-private", "XDG_RUNTIME_DIR does not exist: a private window works", a.has_tab("private.invalid") and a.close() == 0, a.how())


def private_up(a):
    """(A private window takes any free port, and says which.)"""
    port = until(lambda: a.ended() or re.search(r"FOR TESTS.*:(\d+)", a.said()), 40)
    if port in (True, None, False):
        raise NotReady(a.how())
    a.port = port[1]
    if not a.runs():
        raise NotReady(a.how())


@section("runtime-other", "runtime-unset-first")
def runtime_differs():
    for name, what, first, then in [
            ("runtime-unset-first", "the first was started without XDG_RUNTIME_DIR, the second with it", None, str(new_dir("run"))),
            ("runtime-other", "the first was started with an XDG_RUNTIME_DIR, the second without (cron, su)", str(new_dir("run")), None)]:
        a = App(env={"XDG_RUNTIME_DIR": first}).up()
        b = second(a, "https://second.invalid/", env={"XDG_RUNTIME_DIR": then})
        code = b.ends(20)
        check(name, what + ": it hands over its address", code == 0 and a.has_tab("second.invalid"), b.how())
        a.kill()
        b.kill()


@section("runtime-none", "runtime-none-second", mount=True)
def no_channel():
    TMP_CHANNEL.chmod(0o755)  # like one that somebody else made there first
    try:
        a = App(env={"XDG_RUNTIME_DIR": None})
        check("runtime-none", "there is no folder for its socket at all: it runs", a.runs(), a.how())
        if a.ended():
            raise NotReady(a.how())
        b = second(a, "https://second.invalid/", env={"XDG_RUNTIME_DIR": None})
        until(lambda: b.ended() or b.titles(), 30)
        check("runtime-none-second", "... and a second start finds it or says what is wrong; two never use the same data folder",
              not b.windows() and (b.ended() or b.dialog()) and (a.has_tab("second.invalid", 2) or b.told()), f"{b.windows()} window of its own; {b.how()}")
    finally:
        TMP_CHANNEL.chmod(0o700)


# ---------------------------------------------------------------- settings in the environment
@section("env-test-http-bad", "env-test-http-window", "env-test-http-taken", "env-test-http-after")
def test_http():
    wrong = []
    for v in "abc", "80", "1023", "70000", "-1", "22100 ":
        a = App(env={"WOLFLITE_TEST_HTTP": v, "DISPLAY": None})  # (it says so before it looks for one)
        if a.ends(15) is None or "is ignored" not in a.said() or "FOR TESTS" in a.said():
            wrong.append((v, a.how()))
    check("env-test-http-bad", "a WOLFLITE_TEST_HTTP that is no port, or a system one, is ignored, and it says so", not wrong, wrong)
    a = App(hook=False, env={"WOLFLITE_TEST_HTTP": "abc"}).up()
    listens = [l for l in subprocess.run(["ss", "-ltnpH"], capture_output=True, text=True).stdout.splitlines() if f"pid={a.pid}," in l]
    check("env-test-http-window", "... it opens all the same, and no port", a.windows() and "is ignored" in a.said() and not listens, listens)
    a.kill()
    with socket.socket() as s:
        s.bind(("127.0.0.1", free_port()))
        s.listen()
        a = App(env={"WOLFLITE_TEST_HTTP": str(s.getsockname()[1])})
        check("env-test-http-taken", "one that is taken: a message, and exit code 1", a.ends() == 1 and str(s.getsockname()[1]) in a.told(), a.how())
    a = App(data=a.data, run=a.run)
    check("env-test-http-after", "... and later it starts", a.runs(), a.how())


@section("env-port-bad", "env-port-bad-says")
def bad_port():
    a = App().up()
    b = second(a, "https://port.invalid/", env={"WOLFLITE_PORT": "abc"})
    check("env-port-bad", "WOLFLITE_PORT=abc: treated as if it were not set", b.ends() == 0 and a.has_tab("port.invalid"), b.how())
    check("env-port-bad-says", "... and it says that this is no port", "WOLFLITE_PORT" in b.said(), "said nothing")


@section("port-silent")
def silent_port():
    data = new_dir("data")
    with socket.socket() as s:
        s.bind(("127.0.0.1", free_port()))
        s.listen(16)  # takes connections, never answers
        (data / "port.json").write_text(str(s.getsockname()[1]))
        # The normal time, just before: the machine may be busy.
        began = time.time()
        App().up().kill()
        usual = time.time() - began
        began = time.time()
        a = App(data=data).up()
        took = time.time() - began
        check("port-silent", "a program that never answers has the port an older WolfLite used: that does not hold it up", took < usual + 4, f"{took:.1f} s instead of {usual:.1f} s")


# ---------------------------------------------------------------- after an update
@section("update-no-display", "update-closed", "update-crashes")
def updates():
    def installed():
        d = new_dir("app")
        shutil.copy(BIN, d / "wolf-shell")
        (d / "wolf-shell.old").write_bytes(Path(BIN).read_bytes() + b"the old one")
        os.chmod(d / "wolf-shell.old", 0o755)
        data = new_dir("data")
        (data / "update-pending").write_text("starts=0\nfrom=0.0.1\nto=0.0.2\n")
        return d / "wolf-shell", data
    new = sha(BIN)

    exe, data = installed()
    for _ in range(3):
        a = App(data=data, binary=exe, hook=False, env={"DISPLAY": None})
        if not a.ends(15):  # (None: it runs; 0: it says that all is well)
            if exe.exists() and sha(exe) != new:
                break
            raise NotReady(a.how())
    check("update-no-display", "an update, then three starts without a display: the new version stays", sha(exe) == new, "the old one was put back")
    end_all(f"WL_FAIL_APP={T}")

    exe, data = installed()
    for _ in range(3):
        a = App(data=data, binary=exe)
        # (one that puts the old one back has that answer in its place)
        if not until(lambda: a.answers(), 40):
            raise NotReady(a.how())
        a.api("/api/window/close")
        if not until(lambda: a.ended() and not a.answers(), 20):
            raise NotReady("it did not close")
    check("update-closed", "an update, then opened and closed three times within 20 s: the new version stays", sha(exe) == new, "the old one was put back")
    end_all(f"WL_FAIL_APP={T}")

    exe, data = installed()
    for _ in range(2):
        a = App(data=data, binary=exe).up()
        a.kill()
    App(data=data, binary=exe)
    check("update-crashes", "an update that crashes on each start: the third one brings the old version back",
          until(lambda: exe.exists() and sha(exe) != new, 20), os.listdir(exe.parent))


# ---------------------------------------------------------------- limits, menu, language
@section("files-256", "files-256-closes", "files-few", "files-few-kept")
def open_files():
    limit = lambda n: ["sh", "-c", f'ulimit -n {n}; exec "$@"', "sh"]
    a = App(wrap=limit(256))
    ok = a.runs()
    for i in range(5):
        a.api("/api/tabs/new?url=wolf://localhost/about")
    check("files-256", "only 256 open files: it works, with six tabs", ok and len(a.tabs()) == 6 and a.bookmark("https://t.invalid/").get("ok"), a.how())
    check("files-256-closes", "... and closes", ok and a.close() == 0, a.how())
    wrong, damaged = [], []
    for n in 64, 24, 10:
        data = new_dir("data") / "d"
        before = good_data(data)
        a = App(data=data, wrap=limit(n))
        until(lambda: a.ended() or a.titles() and a.answers(), 25)
        if a.ended() and (a.p.returncode == 0 or not a.said().strip()) or not a.ended() and not a.titles():
            wrong.append((n, a.how()))
        a.kill()
        if "WolfLite" not in a.said() or not same_data(data, before) or left_over(data):
            damaged.append((n, os.listdir(data)))
    check("files-few", "with 64, 24 or 10 it runs, or ends with a message and an exit code (it does not hang)", not wrong, wrong)
    check("files-few-kept", "... and does no harm to its files", not damaged, damaged)


@section("menu-closed", "menu-closed-clean")
def no_terminal():
    before = set(os.listdir("/"))
    a = App("https://menu.invalid/", cwd="/", env={"HOME": str(T / "not/there")}, wrap=["sh", "-c", 'exec "$@" <&- >&- 2>&-', "sh"])
    ok = a.runs() and a.has_tab("menu.invalid")
    check("menu-closed", "no stdin, stdout or stderr, no home folder: it opens the address, and closes", ok and a.close() == 0, a.how())
    check("menu-closed-clean", "... and leaves nothing in the folder it was started from", ok and set(os.listdir("/")) == before, set(os.listdir("/")) - before)


@section("menu-launch")
def menu():
    if not shutil.which("gtk-launch"):
        return skip("menu-launch", "no gtk-launch")
    a, share = App().up(), new_dir("share")
    (share / "applications").mkdir()
    (share / "applications/wolflite.desktop").write_text((HERE / "wolflite.desktop").read_text().replace("Exec=wolf-shell", f"Exec={BIN}"))
    b = second(a, "wolflite", "https://launched.invalid/", binary="gtk-launch", env={"XDG_DATA_HOME": str(share)})
    b.ends()
    check("menu-launch", "its menu entry, started as a desktop does it, opens the address", a.has_tab("launched.invalid"), b.how())


@section("install-space", "install-signs")
def install():
    tar, stubs = new_dir("tar"), new_dir("stubs")
    for name, src in ("bin/wolf-shell", BIN), ("share/applications/wolflite.desktop", HERE / "wolflite.desktop"), ("install.sh", HERE / "install.sh"):
        (tar / name).parent.mkdir(parents=True, exist_ok=True)
        shutil.copy(src, tar / name)
    (tar / "share/icons/hicolor/scalable/apps").mkdir(parents=True)
    (tar / "share/icons/hicolor/scalable/apps/wolflite.svg").write_text("<svg/>")
    for s in "apt-get", "sudo":  # (it must not install anything here)
        (stubs / s).write_text("#!/bin/sh\nexit 0\n")
        (stubs / s).chmod(0o755)
    for name, folder in ("install-space", "my home"), ("install-signs", "a&b|c"):
        prefix = new_dir("prefix") / folder
        r = subprocess.run(["sh", tar / "install.sh"], stdin=subprocess.DEVNULL, capture_output=True, text=True,
                           env=os.environ | {"PREFIX": str(prefix), "HOME": str(T / "home"), "PATH": f"{stubs}:{os.environ['PATH']}"})
        if not (prefix / "bin/wolf-shell").exists():
            raise NotReady("install.sh: " + r.stdout + r.stderr)
        line = next(l for l in (prefix / "share/applications/wolflite.desktop").read_text().splitlines() if l.startswith("Exec="))[5:]
        try:
            starts = shlex.split(line)[0]  # (quoted as in a shell)
        except ValueError:
            starts = None
        check(name, f"installed into a folder called {folder!r}: the menu entry starts it", r.returncode == 0 and starts == str(prefix / "bin/wolf-shell"),
              f"exit code {r.returncode}, Exec={line.replace(str(T), '...')} {r.stderr[-150:]}")


@section("locale")
def locales():
    data, wrong = T / "Größe" / "d", []
    for n, l in enumerate(("xx_YY.nonsense", "C", "tr_TR.UTF-8")):
        a = App(data=data, env={"LC_ALL": l, "LANG": None}).up()
        a.bookmark(f"https://title{n}.invalid/", f"Übung İ {n}")
        titles = [m.get("title") for m in json.loads((data / "bookmarks.json").read_text())]
        if sorted(titles) != [f"Übung İ {i}" for i in range(n + 1)] or a.close() != 0:
            wrong.append((l, titles, a.how()))
    check("locale", "with an unknown language, C, and Turkish it starts, and text stays as it was", not wrong, wrong)


# ---------------------------------------------------------------- all of it
names = [n for _, all_of, _ in sections for n in all_of]
if gone := set(KNOWN_FAILING) - set(names):
    sys.exit(f"KNOWN_FAILING has checks that do not exist: {gone}")

began = time.time()
TMP_CHANNEL = T / "tmp-channel"
if MOUNT:
    # The folder it falls back to in /tmp: one of the test's own, seen by nobody else.
    there = Path(f"/tmp/wolflite-{UID}")
    there.mkdir(mode=0o700, exist_ok=True)
    TMP_CHANNEL.mkdir(mode=0o700)
    subprocess.run(["mount", "--bind", TMP_CHANNEL, there], check=True)
    subprocess.run(["ip", "link", "set", "lo", "up"], check=True)
(T / "home").mkdir()
r, w = os.pipe()
# (-noreset: otherwise it starts over when the last window closes, and turns away who comes then)
xvfb = subprocess.Popen(["Xvfb", "-noreset", "-displayfd", str(w), "-screen", "0", "1440x900x24", "-nolisten", "tcp"], pass_fds=[w], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
os.close(w)
DISPLAY = ":" + os.read(r, 20).decode().strip()
if DISPLAY == ":":
    sys.exit("FAIL: Xvfb did not start")

for f, all_of, mount in sections:
    if ONLY and not any(o in n for o in ONLY for n in all_of):
        continue
    if mount and not MOUNT:
        for n in all_of:
            skip(n, "no disk can be mounted here (takes root or user namespaces)")
        continue
    at = time.time()
    try:
        with socket.socket() as s:
            if s.connect_ex(("127.0.0.1", 8090)) == 0:
                raise NotReady("something listens on 127.0.0.1:8090; if that is a WolfLite, it gets what is started here")
        f()
        why = "it was not reported"
    except NotReady as e:
        why = f"could not be tested: {e}"
    except Exception as e:
        why = f"the test itself failed: {e!r} at line {e.__traceback__.tb_next.tb_lineno}"
    for n in all_of:
        if n not in seen:
            count["FAIL"] += 1
            print(f"FAIL: {n}: {why}", flush=True)
    end_all(f"WL_FAIL_APP={T}")
    if os.environ.get("WL_FAIL_TIMES"):
        print(f"      ({f.__name__}: {time.time() - at:.1f} s)", flush=True)

xvfb.terminate()
xvfb.wait()
print(f"{sum(count.values())} checks in {time.time() - began:.0f} s: " + ", ".join(f"{count[k]} {k}" for k in ("ok", "known failing", "skipped", "FAIL")))
print("STARTUP FAILURE TEST " + ("FAILED" if count["FAIL"] else "OK"))
sys.exit(1 if count["FAIL"] else 0)
