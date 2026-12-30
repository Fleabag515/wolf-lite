#!/usr/bin/env python3
"""Headless test of what WolfLite does when a file in its data folder is missing, damaged, of another
version, huge, a link, a folder, not writable, or cut off because WolfLite was killed: it has to start
(or say why not), keep running, lose nothing of yours and say what is wrong.

    smoke-fail-datafiles.py <path-to-wolf-shell> [<part of a check's name> ...]
Needs Xvfb, xdotool, dbus-daemon, strace and ss, and brings its own screen, session bus, website and
throwaway data folders. With names, only the parts that have these in their name run.

As root it goes on as `nobody` (root may write everything, so half of this could not be seen), and
only then can it try files that belong to somebody else.

"Told" means: the answer of /api/state, which is all that the toolbar shows, has a text that names the
file, or a window "WolfLite can't start" is there. A line on stderr is not enough: who starts WolfLite
from a menu never sees it."""
import glob, http.server, json, os, pathlib, random, re, resource, shutil, signal, socket, stat, subprocess, sys, tempfile, threading, time, traceback
from urllib.parse import quote
from urllib.request import ProxyHandler, build_opener

# ============================================================== KNOWN_FAILING ==============================
# What WolfLite gets wrong today. The checks are the real ones: they run, and are reported as "known failing",
# but do not make this script fail. Whoever fixes one takes it off this list.
KNOWN_FAILING = {
    **dict.fromkeys(("1-truncated", "1-missing", "1-empty", "1-shape", "1-folder"), "the files of all add-ons are deleted when their list can't be read"),
    "2-kept": "a private window writes its bookmark over a damaged bookmarks.json",
    **dict.fromkeys(("3-opener-closed", "3-opener-hangs"), "a private window writes the bookmarks as they were when it opened"),
    **dict.fromkeys(("4-range", "4-type", "4-null", "4-theme", "4-nested"), "one wrong setting resets all of them"),
    **dict.fromkeys(("5-history", "5-imported", "5-tabs", "5-bookmarks"), "one wrong entry drops the whole list"),
    **dict.fromkeys(("6-cleared", "6-turned-off"), "copies set aside and temporary files outlive 'Clear history'"),
    "7-deep": "folders may be nested deeper than the file can be read again",
    **dict.fromkeys(("8-bookmarks", "8-settings", "8-history"), "a file that is a link is replaced, and the real one left as it was"),
    **dict.fromkeys(("9-folder", "9-read-only"), "without a lock two run in one data folder, and take each other's bookmarks away"),
    **dict.fromkeys(("10-rolled-back", "10-address"), "closing a new version early, twice, counts as crashes"),
    "12-foreign": "files that another user put into /tmp/wl-demo are taken over",
    "13-killed": "an add-on is lost if WolfLite is killed while it is replaced",
    "14-left-over": "temporary files of a killed WolfLite stay for ever",
    **dict.fromkeys(("15-told", "16-told", "16-unreadable-told", "18-filters", "18-webview"), "only stderr says so"),
    "15-flood": "the same line every 1.5 seconds",
    **dict.fromkeys(("17-other-screen", "17-largest"), "the window can be bigger than the screen"),
    **dict.fromkeys(("19-settings", "19-bookmarks"), "saving drops what a newer version added"),
    **dict.fromkeys(("20-dim", "20-update", "20-bar"), "a setting that could not be saved is used all the same"),
    "21-told": "'Clear history' says ok when it could not",
    **dict.fromkeys(("22-file", "22-in-a-file", "22-foreign"), "only stderr says that nothing can be kept"),
    "24-term": "pages of the last minute are lost when the system ends WolfLite",
    "25-oldest": "the sixth damaged copy pushes out the first",
    "25-same-second": "a copy set aside replaces one from the same second",
    **dict.fromkeys(("27-binary-old", "27-folder-old"), "a marker that can't be read counts as none, and the version before is deleted"),
    "28-pipe": "it waits for ever, without a window",
    **dict.fromkeys(("29-expired", "29-cleared"), "the cache is never pruned, nor cleared with the history"),
}
# ===========================================================================================================

SCREEN = (1440, 900)
if len(sys.argv) < 2:
    sys.exit(__doc__)
BIN, ONLY = os.path.abspath(sys.argv[1]), sys.argv[2:]
if not os.access(BIN, os.X_OK):
    sys.exit(f"FAIL: there is no program {BIN}")
for tool in ("Xvfb", "xdotool", "dbus-daemon", "strace", "ss"):
    if not shutil.which(tool):
        sys.exit(f"FAIL: this needs {tool}")

began = time.time()
T = tempfile.mkdtemp(prefix="wl-datafiles-")
# (a copy: this test puts other versions next to the program, and only its own processes run from here)
os.mkdir(T + "/app")
shutil.copy(BIN, T + "/app/wolf-shell")
BIN = T + "/app/wolf-shell"
SOMEBODY_ELSE = os.geteuid() == 0
if SOMEBODY_ELSE:
    # Somebody else's files, for later: this script is `nobody` from here on.
    os.makedirs(T + "/foreign/wl-demo")
    os.mkdir(T + "/foreign-data", 0o755)
    for f, text in {"bookmarks": '[{"title":"Bank","url":"https://planted.invalid/","ts":1}]', "settings": '{"update_check":false,"exceptions":["planted.invalid"]}',
                    "imported-history": '[{"title":"p","url":"https://planted.invalid/","ts":1}]'}.items():
        open(f"{T}/foreign/wl-demo/{f}.json", "w").write(text)
        os.chmod(f"{T}/foreign/wl-demo/{f}.json", 0o644)
    os.chmod(T + "/foreign/wl-demo", 0o777)  # (what an attacker would do, so that it can be moved away)
    os.chmod(T + "/foreign", 0o777)
    for d in (T, T + "/app", BIN):
        os.chown(d, 65534, 65534)
    os.setgroups([])
    os.setgid(65534)
    os.setuid(65534)
os.mkdir(T + "/home")
os.mkdir(T + "/run", 0o700)

direct = build_opener(ProxyHandler({}))
counts = {"ok": 0, "FAIL": 0, "known failing": 0, "skipped": 0}
fixed, used = [], set()


def check(name, what, ok, more=""):
    """`name` is what KNOWN_FAILING goes by."""
    used.add(name)
    if ok:
        result = "ok"
        if name in KNOWN_FAILING:
            fixed.append(name)
    else:
        result = "known failing" if name in KNOWN_FAILING else "FAIL"
    counts[result] += 1
    print(f"{result}: {name}: {what}" + ("" if ok else f"  [{KNOWN_FAILING[name]}]" if name in KNOWN_FAILING else "") + ("" if ok or more == "" else f"  ({' '.join(str(more).split())[:400]})"), flush=True)


def skip(name, why):
    counts["skipped"] += 1
    print(f"skipped: {name}: {why}", flush=True)


def until(f, seconds=10, every=0.05):
    end = time.time() + seconds
    while not (r := f()) and time.time() < end:
        time.sleep(every)
    return r


def stays(f, seconds):
    """That something does NOT happen can only be seen by looking for a while."""
    return not until(lambda: not f(), seconds)


# ---------------------------------------------------------------- processes
def mine():
    """All that this script started and what those started, also if they let go of their parent."""
    found, mark = [], f"SMOKE_RUN={T}".encode()
    for p in glob.glob("/proc/[0-9]*"):
        try:
            if mark in open(p + "/environ", "rb").read().split(b"\0") and int(p[6:]) != os.getpid():
                found.append(int(p[6:]))
        except OSError:
            pass
    return found


def shells():
    """The WolfLites among them, without the web engine's processes."""
    out = []
    for p in mine():
        try:
            if os.path.dirname(os.readlink(f"/proc/{p}/exe")).startswith(T) and not zombie(p):
                out.append(p)
        except OSError:
            pass
    return out


def zombie(pid):
    try:
        return open(f"/proc/{pid}/stat").read().rsplit(")", 1)[1].split()[0] in "ZX"
    except OSError:
        return True


def kill_all(but=()):
    for _ in range(3):  # (one may be about to start another)
        for p in set(mine()) - set(but):
            try:
                os.kill(p, signal.SIGKILL)
            except OSError:
                pass


env = {k: v for k, v in os.environ.items() if not k.startswith("WOLFLITE_") and not k.lower().endswith("_proxy") and k not in ("DISPLAY", "WAYLAND_DISPLAY", "XAUTHORITY", "TMPDIR")}
env |= {"SMOKE_RUN": T, "HOME": T + "/home", "XDG_DATA_HOME": T + "/home/share", "XDG_CONFIG_HOME": T + "/home/config", "XDG_CACHE_HOME": T + "/home/cache",
        "XDG_RUNTIME_DIR": T + "/run", "WEBKIT_DISABLE_SANDBOX_THISISSAFE": "1", "WEBKIT_DISABLE_DMABUF_RENDERER": "1", "LIBGL_ALWAYS_SOFTWARE": "1", "GDK_BACKEND": "x11",
        "WOLF_UPDATE_URL": "http://127.0.0.1:9/"}  # (nothing is there: no real update is looked for)

next_port = int(os.environ.get("SMOKE_PORT_BASE", "22200"))


def free_port():
    """(Below those that the system gives out by itself.)"""
    global next_port
    first = int(os.environ.get("SMOKE_PORT_BASE", "22200"))
    for _ in range(100):
        port, next_port = next_port, first + (next_port + 1 - first) % 100
        with socket.socket() as s:
            s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            try:
                s.bind(("127.0.0.1", port))
                return port
            except OSError:
                pass
    raise RuntimeError("no free port")


def ports_of(pid):
    out = subprocess.run(["ss", "-ltnpH"], capture_output=True, text=True).stdout
    return [int(m[1]) for l in out.splitlines() if f"pid={pid}," in l and (m := re.search(r"127\.0\.0\.1:(\d+)", l))]


def ask(port, path, timeout=8):
    try:
        return json.load(direct.open(f"http://127.0.0.1:{port}/api/{path}", timeout=timeout))
    except Exception:
        return {}


def x(*a):
    return subprocess.run(["xdotool", *map(str, a)], capture_output=True, text=True, env=env).stdout.split()


class DidNotStart(Exception):
    pass


class App:
    """A WolfLite. `wait`: it has to run, or the test ends here."""

    def __init__(self, data, *args, wait=True, program=None, own_port=True, **more):
        self.data, self.port, self.log = data, free_port(), []
        e = env | more
        if data is not None:
            e["WOLFLITE_DATA_DIR"] = str(data)
        if own_port:
            e["WOLFLITE_TEST_HTTP"] = str(self.port)
        # (Through a pipe: a limit on the size of files, or a full disk, is not to hit the log.)
        self.p = subprocess.Popen([*(program or [BIN]), *args], env=e, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL, text=True, errors="replace",
                                  preexec_fn=lambda: signal.signal(signal.SIGXFSZ, signal.SIG_IGN))
        threading.Thread(target=lambda: [self.log.append(l) for l in self.p.stdout], daemon=True).start()
        if wait:
            self.ready()

    pid = property(lambda self: self.p.pid)
    text = property(lambda self: "".join(self.log))

    def ready(self, seconds=30):
        if not until(lambda: self.up() or self.p.poll() is not None, seconds) or self.p.poll() is not None:
            raise DidNotStart(f"exit code {self.p.poll()}: {self.text[-600:]}")
        return self

    def up(self): return bool(self.api("tabs").get("tabs"))
    def api(self, path, timeout=8): return ask(self.port, path, timeout)
    def add(self, name): return self.api(f"bookmarks/add?title={name}&url=" + quote(f"https://{name}.invalid/", safe=""))
    def marks(self): return names(self.api("bookmarks").get("bookmarks", []))
    def window(self): return x("search", "--onlyvisible", "--pid", self.pid, "--name", "^WolfLite( .private.)?$")
    def alive(self): return self.p.poll() is None

    def told(self, *words, seconds=1.5):
        return bool(until(lambda: any(w in json.dumps(self.api("state")) for w in words), seconds, 0.2))

    def close(self, name):
        """As when you close its last window. It has to have run until then, and without a panic."""
        alive = self.alive()
        self.api("window/close")
        try:
            code = self.p.wait(15)
        except subprocess.TimeoutExpired:
            code = "it does not end"
        panics = [l for l in self.log if "panicked" in l]
        check(name, "it ran until it was closed, and ended well", alive and code == 0 and not panics, f"alive {alive}, exit code {code}, {panics or self.text[-300:]}")

    def kill(self, how=signal.SIGKILL):
        self.p.send_signal(how)
        return self.p.wait(15)


def names(tree):
    """Every bookmark's name ("a" for https://a.invalid/) of a tree of them."""
    out, todo = [], list(tree)
    while todo:
        b = todo.pop()
        todo += b.get("items") or []
        if m := re.match(r"https://([^/]+)\.invalid/", b.get("url") or ""):
            out.append(m[1])
    return sorted(out)


def refused(app):
    """It ended by itself with an error, after saying so in a window (which is closed here)."""
    win = until(lambda: x("search", "--onlyvisible", "--pid", app.pid, "--name", "^WolfLite can't start") or app.p.poll() is not None or app.up(), 15)
    if not isinstance(win, list) or not win:
        return False
    until(lambda: (x("windowfocus", win[0], "key", "Escape"), app.p.poll() is not None)[1], 10, 0.3)
    return app.p.poll() == 1


# ---------------------------------------------------------------- data folders
made = 0


def folder(**files):
    """A new data folder; bookmarks="..." is bookmarks.json."""
    global made
    made += 1
    d = pathlib.Path(f"{T}/data{made}")
    d.mkdir(mode=0o700)
    for n, text in files.items():
        put(d / (n.replace("_", "-") + ".json"), text)
    return d


def put(path, what):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(what if isinstance(what, bytes) else (what if isinstance(what, str) else json.dumps(what)).encode())


def mark(n, **more): return {"title": n, "url": f"https://{n}.invalid/", "ts": 1} | more
def corrupt(d, name): return sorted(d.glob(name + ".corrupt-*"))
def read(path): return path.read_text(errors="replace") if path.is_file() else ""
def in_file(d): return names(json.loads(read(d / "bookmarks.json") or "[]"))


def holding(d, text):
    """Files of the folder with this text in them (not the web engine's)."""
    return [str(f.relative_to(d)) for f in d.rglob("*") if f.is_file() and "webview" not in f.parts and text in read(f)]


def parses(path):
    try:
        json.loads(path.read_text())
        return True
    except ValueError:
        return False


# ================================================================ the tests
ADDON = {"key": "ff-1", "from": "firefox:x", "on": True, "name": "x", "version": "1"}


def test_1_addons():
    """The list of add-ons is damaged; the add-ons are not."""
    for kind, text in {"healthy": [ADDON], "truncated": '[{"key":"ff-1","name":"x', "missing": None, "empty": "", "shape": "{}", "folder": ...}.items():
        d = folder()
        put(d / "addons/ff-1/manifest.json", {"name": "x", "version": "1"})
        if text is ...:
            (d / "addons.json").mkdir()
        elif text is not None:
            put(d / "addons.json", text)
        a = App(d)
        check(f"1-{kind}", f"addons.json {kind}: the add-on's own files are still there", until(lambda: list(d.rglob("addons*/**/manifest.json")), 1))
        a.close(f"1-{kind}-runs")


def private_port(pid):
    return (until(lambda: ports_of(pid), 20) or [0])[0]


def test_2_private_first():
    """Damaged bookmarks, and only a private window is open."""
    before = '[{"title":"Important","url":"https://keep.invalid/","ts":1},{"title":"Al'
    d = folder(bookmarks=before)
    a = App(d, "--private-window", wait=False)
    a.port = private_port(a.pid)
    a.ready()
    answer = a.add("new")
    check("2-kept", "the damaged bookmarks are still somewhere", holding(d, "keep.invalid"), sorted(f.name for f in d.iterdir()))
    check("2-answer", "the new bookmark is kept, or it says why not", answer.get("error") or "new" in in_file(d), answer)
    a.close("2-runs")


def private_of(a):
    old = set(shells())
    a.api("window/private?tor=0")
    pid = (until(lambda: [p for p in shells() if p not in old and ports_of(p)], 20) or [0])[0]
    port = ports_of(pid)[0] if pid else 0
    if not port or not until(lambda: ask(port, "tabs").get("tabs"), 20):
        raise DidNotStart("no private window")
    return pid, port


def test_3_two_writers():
    """A private window that outlives the one it was opened from."""
    d = folder(bookmarks=[mark("a")])
    a = App(d)
    pid, q = private_of(a)
    # Both at once, while both run
    def many(port, who): return [ask(port, f"bookmarks/add?title={who}{i}&url=https%3A%2F%2F{who}{i}.invalid%2F") for i in range(15)]
    both = [threading.Thread(target=many, args=(p, w)) for p, w in ((a.port, "n"), (q, "p"))]
    [t.start() for t in both]
    [t.join() for t in both]
    want = {"a", *(f"{w}{i}" for w in "np" for i in range(15))}
    check("3-at-once", "30 bookmarks made in two windows at once: all are there", set(in_file(d)) == want, sorted(want - set(in_file(d))))
    a.add("b")
    a.close("3-runs")
    r = ask(q, "bookmarks/add?title=c&url=https%3A%2F%2Fc.invalid%2F")
    now = in_file(d)
    check("3-opener-closed", "a bookmark of the private window leaves those of the closed one", "c" in now and "b" in now and want <= set(now), f"{r}: {now}")
    ask(q, "window/close")
    until(lambda: zombie(pid), 10)

    d = folder(bookmarks=[mark("a")])
    a = App(d)
    pid, q = private_of(a)
    a.add("b")
    a.p.send_signal(signal.SIGSTOP)
    ask(q, "bookmarks/add?title=c&url=https%3A%2F%2Fc.invalid%2F", 12)
    now = in_file(d)
    a.kill()
    check("3-opener-hangs", "nor does it take any away while the other one hangs", {"a", "b"} <= set(now), now)


CHOICES = {"exceptions": ["keep.invalid"], "remember_tabs": False, "search_suggestions": False, "update_check": False}


def test_4_settings_value():
    """One setting has a value that it can't have."""
    for kind, wrong in {"none": {}, "range": {"dim_strength": 300}, "type": {"dim_strength": "16"}, "null": {"youtube": None}, "theme": {"theme": 5}, "nested": {"youtube": {"thumb_width": 70000}}}.items():
        d = folder(settings=CHOICES | wrong)
        a = App(d)
        s = a.api("settings")
        lost = [k for k, v in CHOICES.items() if s.get(k) != v]
        check(f"4-{kind}", f"settings.json with {wrong or 'nothing wrong'}: the other settings are as you chose", s and not lost, f"lost: {lost}")
        a.close(f"4-{kind}-runs")
    for whole in ("[]", "null", "42"):
        d = folder(settings=whole)
        a = App(d)
        check("4-whole", f"settings.json is {whole}: it starts, with the usual settings", a.api("settings").get("block_popups") is True)
        a.close("4-whole-runs")


def test_5_one_bad_entry():
    """One entry of a list is wrong."""
    good, url = {"title": "a", "url": "https://a.invalid/", "ts": 2}, "https://b.invalid/"
    d = folder(history=[good, {"title": "b", "url": url}], imported_history=[good | {"url": "https://i.invalid/"}, {"title": 7, "url": url, "ts": 1}],
               tabs={"open": [good, {"title": None, "url": url}], "saved_at": 1}, bookmarks=[good, {"title": None, "url": url}])
    a = App(d)
    history = [h["url"] for h in a.api("history").get("items", [])]
    check("5-history", "history.json: the good entries are there", "https://a.invalid/" in history, history)
    check("5-imported", "imported-history.json: the good entries are there", "https://i.invalid/" in history, history)
    check("5-tabs", "tabs.json: the good entries are there", "a.invalid" in json.dumps(a.api("tabs/closed")), a.api("tabs/closed"))
    check("5-bookmarks", "bookmarks.json: the good entries are there", "a" in a.marks(), a.marks())
    check("5-original", "and what was in the files is not lost", all(url in " ".join(read(f) for f in d.glob(n + ".json*")) for n in ("history", "imported-history", "bookmarks")))
    a.close("5-runs")


def test_6_clear_history():
    """Clearing the history, with damaged and left-over copies of it around."""
    def secrets():
        bad = '[{"url":"https://secret.invalid/"'
        d = folder(history=bad, imported_history=bad, tabs=bad)
        put(d / "history.json.999.0.tmp", [mark("secret")])
        put(d / "tabs.json.999.1.tmp", bad)
        return d
    d = secrets()
    a = App(d)
    r = a.api("history/clear")
    check("6-answer", "the history is cleared", r.get("ok") is True, r)
    a.close("6-runs")
    check("6-cleared", "after 'Clear history' no file has an address in it", not holding(d, "secret.invalid"), holding(d, "secret.invalid"))
    d = secrets()
    (d / "imported-history.json").unlink()  # (what came from another browser is kept)
    a = App(d)
    a.api("tabs/setting/set?remember=0")
    a.close("6-off-runs")
    check("6-turned-off", "nor after turning off that tabs and history are kept", not holding(d, "secret.invalid"), holding(d, "secret.invalid"))
    # Healthy files
    d = folder(history=[mark("secret")], imported_history=[mark("secret")], tabs={"open": [mark("secret")], "saved_at": 1})
    a = App(d)
    a.api("history/clear")
    a.close("6-healthy-runs")
    check("6-healthy", "nor with healthy files", not holding(d, "secret.invalid"), holding(d, "secret.invalid"))


def test_7_deep_folders():
    """Folders in folders, 70 deep."""
    d, i, r = folder(), 0, {}
    a = App(d)
    for n in range(70):
        r = a.api(f"bookmarks/folder?title=f{n}&in={i}")
        if "id" not in r:
            break  # (it says that this is too deep: fine)
        i = r["id"]
    k = a.add("keep")
    a.close("7-runs")
    b = App(d)
    check("7-deep", "a bookmark is still there after a restart", k.get("ok") and "keep" in b.marks() and not corrupt(d, "bookmarks.json"), f"{b.marks()} {[f.name for f in corrupt(d, 'bookmarks.json')]}")
    b.close("7-again-runs")


def test_8_links():
    """The files are links to files elsewhere."""
    d, real = folder(), folder(bookmarks=[mark("a")], settings={"dim_on": False}, history=[mark("secret")])
    for n in ("bookmarks", "settings", "history"):
        (d / f"{n}.json").symlink_to(real / f"{n}.json")
    a = App(d)
    check("8-read", "it reads them", a.marks() == ["a"], a.marks())
    a.add("n")
    a.api("dim/set?on=1")
    a.api("history/clear")
    a.close("8-runs")
    check("8-bookmarks", "bookmarks.json is still a link, and the real file has the change", (d / "bookmarks.json").is_symlink() and "n" in in_file(real), in_file(real))
    check("8-settings", "settings.json too", (d / "settings.json").is_symlink() and '"dim_on": true' in read(real / "settings.json"))
    check("8-history", "'Clear history' clears the file that history.json links to", "secret" not in read(real / "history.json"))
    d = folder()
    (d / "bookmarks.json").symlink_to(d / "not-there" / "bookmarks.json")
    (d / "settings.json").symlink_to("settings.json")
    a = App(d)
    r = a.add("n")
    s = a.api("dim/set?on=1")
    check("8-dangling", "a link to nothing: a new bookmark is kept, or it says why not", r.get("error") or "n" in in_file(d), r)
    check("8-loop", "a link to itself: it says that settings can't be saved, or they are", s.get("error") or '"dim_on": true' in read(d / "settings.json"), s)
    a.close("8-odd-runs")


def test_9_lock():
    """running.lock can't be opened."""
    def folder_there(d): (d / "running.lock").mkdir()
    def read_only(d): put(d / "running.lock", ""), (d / "running.lock").chmod(0o444)
    for kind, spoil in {"folder": folder_there, "read-only": read_only}.items():
        d = folder()
        spoil(d)
        a = App(d, wait=False)
        if refused(a):
            check(f"9-{kind}", f"running.lock {kind}: it says that it can't start", True)
            continue
        a.ready()
        b = App(d, "https://second.invalid/", wait=False)
        until(lambda: not b.alive() or b.up(), 20)
        a.add("one")
        if b.alive():
            b.add("two")
        both = b.alive() and a.alive()
        check(f"9-{kind}", f"running.lock {kind}: no two run in one data folder", not both, f"both run; of two bookmarks these are left: {in_file(d)}")
        if not both:
            check(f"9-{kind}-second", "the second start hands over", b.p.wait(5) == 0 and "second.invalid" in json.dumps(a.api("tabs")), b.text)
        else:
            b.kill()
        a.close(f"9-{kind}-runs")
    d = folder()
    put(d / "running.lock", os.urandom(100))
    a = App(d)
    b = App(d, "https://second.invalid/", wait=False)
    check("9-content", "whatever is written in running.lock: the second start hands over", until(lambda: b.p.poll() is not None, 15) and b.p.poll() == 0 and "second.invalid" in json.dumps(a.api("tabs")), b.text)
    a.close("9-content-runs")


OLDER = b"the version before"  # (at the end of a program, where it changes nothing)
def replaced(home): return (home / "wolf-shell").read_bytes().endswith(OLDER)


def updated(marker, old=True):
    """A program just updated, with the one before next to it."""
    d = folder()
    home = d / "app"
    home.mkdir()
    shutil.copy(BIN, home / "wolf-shell")
    if old:
        put(home / "wolf-shell.old", pathlib.Path(BIN).read_bytes() + OLDER)
        (home / "wolf-shell.old").chmod(0o755)
    if marker is not None:
        put(d / "update-pending", marker) if marker is not ... else (d / "update-pending").mkdir()
    return d, home, [str(home / "wolf-shell")]


def test_10_update_closed_early():
    """A good new version is closed within 20 seconds, twice."""
    d, home, program = updated("starts=0\nfrom=0.0.1\nto=0.0.2\n")
    for _ in range(2):
        a = App(d, program=program)
        until(a.window, 10)
        a.close("10-runs")
    a = App(d, "https://open.invalid/", program=program, wait=False)
    until(lambda: not a.alive() or a.up(), 20)
    until(lambda: ask(a.port, "tabs").get("tabs"), 10)
    check("10-rolled-back", "it is not taken for a broken one and replaced by the version before", not replaced(home), sorted(f.name for f in home.iterdir()))
    check("10-address", "and the address it was started with opens", until(lambda: "open.invalid" in json.dumps(ask(a.port, "tabs")), 3), ask(a.port, "tabs"))


def test_12_old_temp_folder():
    """Versions before kept their files in /tmp/wl-demo."""
    def run(tmp):
        home = folder()
        a = App(None, own_port=False, wait=False, TMPDIR=str(tmp), XDG_DATA_HOME=str(home))
        if not until(a.window, 30):
            raise DidNotStart(a.text)
        a.kill(signal.SIGTERM)
        return home / "wolflite"
    tmp = folder()
    put(tmp / "wl-demo/bookmarks.json", [mark("own")])
    (tmp / "wl-demo").chmod(0o755)
    check("12-own", "your own files from there are taken over", in_file(run(tmp)) == ["own"])
    if SOMEBODY_ELSE:
        d = run(pathlib.Path(T + "/foreign"))
        check("12-foreign", "those of somebody else are not", not holding(d, "planted.invalid"), holding(d, "planted.invalid"))
    else:
        skip("12-foreign", "files of another user can only be made by root")


def test_13_addon_update():
    """Killed while a newer version of an add-on is put in the place of the one before."""
    new = {"name": "x", "version": "2"}
    for kind in ("healthy", "killed"):
        d = folder(addons=[ADDON])
        for f in ("manifest.json", "wolflite-about.json"):
            put(d / "addons/ff-1.next" / f, new)
        put(d / ("addons/ff-1" if kind == "healthy" else "addons/.old-abc") / "manifest.json", {"name": "x", "version": "1"})
        a = App(d)
        check(f"13-{kind}", f"{kind}: the add-on is there after the next start", (d / "addons/ff-1/manifest.json").is_file(), sorted(f.name for f in (d / "addons").iterdir()))
        a.close(f"13-{kind}-runs")


def test_14_killed():
    """Killed while it writes."""
    d = folder(bookmarks=[mark("a")])
    put(d / "tabs.json.999.0.tmp", "{")
    put(d / "bookmarks.json.999.1.tmp", "[")
    a = App(d)
    a.close("14-left-over-runs")
    check("14-left-over", "temporary files that a killed WolfLite left are cleared away", not list(d.glob("*.tmp")), [f.name for f in d.glob("*.tmp")])

    # At the worst moment: the new file is written and not yet in its place. (-D: strace is not the parent, so the
    # process has the number of the shell, and that is in the names of the files.)
    for n, request in {"bookmarks": "bookmarks/add?title=b&url=https%3A%2F%2Fb.invalid%2F", "settings": "dim/set?on=1"}.items():
        d = folder(bookmarks=[mark("a")], settings={"exceptions": ["keep.invalid"]})
        paths = " ".join(f"-P {d}/{n}.json.$$.{i}.tmp" for i in range(30))
        a = App(d, program=["sh", "-c", f"exec strace -D -f -o /dev/null {paths} -e trace=fsync -e inject=fsync:signal=KILL {BIN}"])
        a.api(request)
        killed = until(lambda: a.p.poll() is not None, 10) and a.p.poll() == -signal.SIGKILL
        check(f"14-{n}", f"killed while it writes {n}.json: the file is as it was before", killed and list(d.glob(f"{n}.json.*.tmp")) and (in_file(d) == ["a"] and json.loads(read(d / "settings.json")) == {"exceptions": ["keep.invalid"]}), f"killed: {bool(killed)}, {sorted(f.name for f in d.iterdir())}")
    a = App(d)
    check("14-after", "and it starts with it", a.marks() == ["a"] and a.api("settings").get("exceptions") == ["keep.invalid"])
    a.close("14-after-runs")

    # At any moment, again and again
    d, said_yes, broken = folder(), {"a"}, []
    put(d / "bookmarks.json", [mark("a")])
    for n in range(6):
        a = App(d)
        def write():
            for i in range(10_000):
                if a.add(f"k{n}-{i}").get("ok") is not True:
                    return
                said_yes.add(f"k{n}-{i}")
                a.api(f"tabs/new?url=https%3A%2F%2Ft{i}.invalid%2F") if i % 10 == 0 else a.api(f"dim/set?strength={5 + i % 30}")
        w = threading.Thread(target=write)
        w.start()
        until(lambda: f"k{n}-3" in said_yes, 10)
        time.sleep(random.random() * 0.3)  # (not waiting for something: any moment will do)
        a.kill()
        w.join()
        broken += [f.name for f in d.glob("*.json") if not parses(f)]
    check("14-any-moment", "killed 6 times at any moment: every file is whole", not broken, broken)
    check("14-saved", f"and all {len(said_yes)} bookmarks that it said were saved are there", len(said_yes) > 18 and said_yes <= set(in_file(d)), len(said_yes - set(in_file(d))))


def test_15_cannot_write():
    """tabs.json and history.json can't be written; then nothing can; then the disk is full."""
    d = folder()
    (d / "tabs.json").mkdir()
    (d / "history.json").mkdir()
    a = App(d)
    a.api("tabs/new?url=" + quote(SITE + "/one", safe=""))
    a.api("tabs/new?url=https%3A%2F%2Fx.invalid%2F")
    complaints = lambda: len([l for l in a.log if "could not save" in l])
    check("15-says", "tabs.json is a folder: it notices", until(lambda: complaints() or a.told("tabs.json"), 10))
    check("15-told", "and tells you", a.told("tabs.json", "history.json"))
    check("15-flood", "and does not repeat it every second or two", stays(lambda: complaints() <= 4, 7), f"{complaints()} lines")
    check("15-folder", "the folder is left alone", (d / "tabs.json").is_dir())
    a.close("15-runs")

    d = folder(bookmarks=[mark("a")])
    a = App(d)
    d.chmod(0o500)
    r = a.add("b")
    check("15-read-only", "a data folder that became read-only: a bookmark is refused with an error", "save" in str(r.get("error")) and a.marks() == ["a"], r)
    d.chmod(0o700)
    check("15-again", "and works when it can be written again", a.add("b").get("ok") and in_file(d) == ["a", "b"], in_file(d))
    # A full disk: writing stops after 40 bytes of a file.
    most = resource.prlimit(a.pid, resource.RLIMIT_FSIZE)
    resource.prlimit(a.pid, resource.RLIMIT_FSIZE, (40, most[1]))
    r, s = a.add("c"), a.api("theme/set?to=dark")
    check("15-full", "a full disk: an error, and bookmarks.json is as it was", "save" in str(r.get("error")) and in_file(d) == ["a", "b"] == a.marks(), r)
    check("15-full-setting", "the same for a setting", s.get("error") and s.get("theme") == "system", s)
    check("15-full-left", "no half-written files are left", not list(d.glob("*.tmp")), [f.name for f in d.glob("*.tmp")])
    resource.prlimit(a.pid, resource.RLIMIT_FSIZE, most)
    check("15-full-again", "with room again it works", a.add("c").get("ok") and in_file(d) == ["a", "b", "c"], in_file(d))
    a.close("15-full-runs")


def test_16_told():
    """Damaged files at start: are they kept, and do you hear of it?"""
    all_ = ("bookmarks", "settings", "history", "imported-history", "tabs", "addons")
    for kind, text in {"garbage": "{ bad", "truncated": '[{"title":"a","url":"https://a.inv', "binary": bytes(range(1, 256))}.items():
        d = folder()
        for n in all_:
            put(d / (n + ".json"), text)
        a = App(d)
        check(f"16-{kind}", f"six files with {kind} in them: a window is there", until(a.window, 15))
        want = text if isinstance(text, bytes) else text.encode()
        lost = [n for n in all_ if want not in [f.read_bytes() for f in d.glob(n + ".json*") if f.is_file()]]
        check(f"16-{kind}-kept", "what was in them is kept", not lost, lost)
        if kind == "garbage":
            check("16-told", "and it says so", a.told("bookmarks.json"))
        check(f"16-{kind}-works", "bookmarks and settings can be saved", a.add("n").get("ok") and a.api("dim/set?on=1").get("error") is None and in_file(d) == ["n"])
        a.close(f"16-{kind}-runs")
    d = folder(bookmarks=[mark("a")])
    (d / "bookmarks.json").chmod(0)
    a = App(d)
    r = a.add("n")
    check("16-unreadable", "bookmarks.json can't be read: a new bookmark is refused with an error", "bookmarks.json" in str(r.get("error")), r)
    check("16-unreadable-told", "and it says so at the start", a.told("bookmarks.json"))
    a.close("16-unreadable-runs")
    (d / "bookmarks.json").chmod(0o600)
    check("16-unreadable-kept", "and the file is as it was", in_file(d) == ["a"], in_file(d))


def test_17_window():
    """window.json has a size or place that is not on the screen."""
    def geometry(a):
        w = a.window()
        g = dict(l.split("=") for l in x("getwindowgeometry", "--shell", w[0]) if "=" in l) if w else {}
        return tuple(int(g[k]) for k in ("X", "Y", "WIDTH", "HEIGHT")) if "HEIGHT" in g else None
    def fits(g):
        return g and g[0] >= -20 and g[1] >= -20 and g[0] + g[2] <= SCREEN[0] + 20 and g[1] + g[3] <= SCREEN[1] + 20 and g[2] >= 300 and g[3] >= 200
    sizes = {"usual": [1000, 700], "other-screen": [3840, 2160], "largest": [2147483647, 2147483647], "negative": [-5, -5]}
    for kind, content in ({k: {"at": [0, 0], "size": v, "maximized": False} for k, v in sizes.items()} | {
            "off-screen": '{"at":[-99999,-99999],"size":[1000,700]}', "list": "[]", "text": '{"size":"big"}'}).items():
        d = folder(window=content)
        a = App(d, wait=False)
        until(lambda: a.window() or not a.alive(), 15)
        g = until(lambda: (lambda g: g if fits(g) else None)(geometry(a)), 2) or geometry(a)
        check(f"17-{kind}", f"window.json {kind}: the window is on the screen", a.alive() and fits(g), f"at x, y, width, height {g}; running: {a.alive()} {a.text[-200:]}")
        if a.alive():
            a.close(f"17-{kind}-runs")


def test_18_engine_folder():
    """The web engine's folder, or the one of the blocking rules, is a file."""
    d = folder()
    a = App(d)
    rules = lambda: list(d.glob("webview/filters/ContentRuleList*"))
    check("18-healthy", "the blocking rules are there", until(rules, 15))
    a.close("18-healthy-runs")
    d = folder()
    put(d / "webview/filters", "")
    a = App(d)
    until(lambda: "not blocked" in a.text or rules(), 10)
    check("18-filters", "webview/filters is a file: ads are blocked all the same, or it says that they are not", rules() or a.told("filters", "not blocked"))
    a.close("18-filters-runs")
    d = folder()
    put(d / "webview", "")
    a = App(d)
    check("18-window", "webview is a file: a window is there", until(a.window, 15))
    check("18-webview", "and it says that nothing is kept, or keeps it", (d / "webview").is_dir() or a.told("webview"))
    t = a.api("tabs/new?url=" + quote(SITE + "/one", safe="")).get("tab_id")
    check("18-page", "and a page loads", until(lambda: any(i["id"] == t and i["title"] == "page /one" for i in a.api("tabs").get("tabs", [])), 15), a.api("tabs"))
    a.close("18-webview-runs")


def test_18b_engine_files():
    """What websites keep (cookies, storage) is damaged."""
    d = folder(bookmarks=[mark("a")])
    def visit(path):
        a = App(d)
        t = a.api("tabs/new?url=" + quote(SITE + path, safe="")).get("tab_id")
        title = until(lambda: next((i["title"] for i in a.api("tabs").get("tabs", []) if i["id"] == t and i["title"].startswith("page")), None), 15)
        return a, title
    a, title = visit("/store")
    stored = lambda: [f for f in (d / "webview").rglob("*") if f.is_file() and "filters" not in f.parts]
    until(lambda: any("localstorage" in f.name for f in stored()), 5)
    a.close("18b-first-runs")
    n = len(stored())
    a, title = visit("/store")
    check("18b-kept", "what a website keeps is there after a restart", title == "page kept", title)
    a.close("18b-second-runs")
    for f in stored():
        f.chmod(0o600)
        f.write_bytes(os.urandom(3000))
    a, title = visit("/store")
    check("18b-damaged", f"{n} damaged files of the web engine: a website still loads", title in ("page new", "page kept"), title)
    check("18b-bookmarks", "and the bookmarks are there", a.marks() == ["a"])
    a.close("18b-damaged-runs")


def test_19_newer_version():
    """Files of a newer version, with things in them that this one doesn't know."""
    d = folder(settings={"dim_on": True, "theme": "sepia", "future_setting": {"a": 1}}, bookmarks=[mark("a", id=1, tags=["x"])], tabs={"open": [mark("t", group=1)], "groups": [1], "saved_at": 1})
    a = App(d)
    check("19-read", "what it knows is there", a.api("dim").get("on") is True and a.marks() == ["a"] and "t.invalid" in json.dumps(a.api("tabs/closed")))
    a.api("dim/set?strength=20")
    a.add("b")
    a.close("19-runs")
    check("19-saved", "changes are saved", in_file(d) == ["a", "b"] and '"dim_strength": 20' in read(d / "settings.json"))
    check("19-settings", "settings it doesn't know are still in some file afterwards", holding(d, "future_setting") and holding(d, "sepia"))
    check("19-bookmarks", "and so is what it doesn't know of a bookmark", holding(d, '"tags"'))


def test_20_setting_not_saved():
    """A setting can't be saved."""
    d = folder()
    (d / "settings.json").mkdir()
    a = App(d)
    was = a.api("settings")
    for name, request in {"theme": "theme/set?to=dark", "dim": "dim/set?on=1&strength=30", "update": "update/set?enabled=0", "bar": "bookmarks/bar?on=1", "suggestions": "suggest/setting/set?on=0", "tabs": "tabs/setting/set?remember=0"}.items():
        r = a.api(request)
        check(f"20-{name}-error", f"{request}: it says that it could not be saved", "could not save" in json.dumps(r), r)
        now = a.api("settings")
        check(f"20-{name}", "and does not act as if it was", now and now == was, {k: v for k, v in now.items() if v != was.get(k)})
        was = now
    check("20-folder", "the folder in its place is left alone", (d / "settings.json").is_dir())
    a.close("20-runs")


def test_21_history_stays():
    """The history can't be deleted."""
    d = folder(history=[mark("secret")], imported_history=[mark("secret")])
    a = App(d)
    d.chmod(0o500)
    r = a.api("history/clear")
    d.chmod(0o700)
    a.close("21-runs")
    check("21-told", "'Clear history' says so, or it did it after all", r.get("error") or r and not holding(d, "secret.invalid"), f"{r}, still there: {holding(d, 'secret.invalid')}")


def test_22_no_data_folder():
    """There can't be a data folder."""
    f = folder() / "a-file"
    put(f, "mine")
    kinds = {"file": f, "in-a-file": f / "sub"}
    if SOMEBODY_ELSE:
        kinds["foreign"] = pathlib.Path(T + "/foreign-data")
    else:
        skip("22-foreign", "a folder of another user can only be made by root")
    for kind, d in kinds.items():
        a = App(d, wait=False)
        said = refused(a) or a.up() and a.told(d.name)
        check(f"22-{kind}-alive", f"the data folder is {kind}: it runs, or ends with a message", a.up() or a.p.poll() == 1, f"exit code {a.p.poll()} {a.text[-300:]}")
        check(f"22-{kind}", "and says that nothing can be kept", said, a.text[:300])
        if a.alive():
            a.close(f"22-{kind}-runs")
    check("22-untouched", "the file is as it was", read(f) == "mine")


def test_23_huge():
    """50 MB of bookmarks, and of history."""
    n = 370_000
    rows = ",".join(f'{{"title":"t{i}{"x" * 80}","url":"https://h{i}.invalid/","ts":{i}}}' for i in range(n))
    for kind in ("bookmarks", "imported-history", "history"):
        d = folder()
        put(d / f"{kind}.json", f"[{rows}]")
        size = (d / f"{kind}.json").stat().st_size
        since = time.time()
        a = App(d)
        window = until(a.window, 20)
        took = time.time() - since
        check(f"23-{kind}", f"{size >> 20} MB of {kind}: the window is there within 15 s", window and took < 15, f"{took:.1f} s")
        since = time.time()
        r = a.api("suggest?q=h12345", 20)
        took = time.time() - since
        check(f"23-{kind}-suggest", "suggestions as you type take less than 2 s", "h12345.invalid" in json.dumps(r) and took < 2, f"{took:.1f} s")
        if kind == "bookmarks":
            since = time.time()
            r = a.api("bookmarks/add?title=n&url=https%3A%2F%2Fn.invalid%2F", 30)
            took = time.time() - since
            check("23-add", "a new bookmark takes less than 10 s", r.get("ok") and took < 10, f"{took:.1f} s")
        a.close(f"23-{kind}-runs")
        if kind != "history":  # (that one is meant to hold the last 1000 only)
            left = read(d / f"{kind}.json").count(".invalid/")
            check(f"23-{kind}-all", "all of it is still there", left == n + (kind == "bookmarks"), f"{left} of {n}")
        shutil.rmtree(d, ignore_errors=True)


def test_24_ended():
    """Ended by the system (log out, shut down) shortly after visiting pages; and killed."""
    for how in (signal.SIGTERM, signal.SIGKILL):
        d = folder()
        a = App(d)
        def visit(page):
            a.api("tabs/new?url=" + quote(SITE + page, safe=""))
            return until(lambda: any(h["url"] == SITE + page for h in a.api("history").get("items", [])), 15)
        # (The first page is written down at once, later ones once a minute.)
        seen = visit("/one") and until(lambda: "/one" in read(d / "history.json"), 15) and visit("/two") and visit("/three")
        check(f"24-{how.name}-visits", "three pages are visited, and the first is in history.json", seen, a.api("history"))
        if how == signal.SIGKILL:
            a.api("tabs/new?url=https%3A%2F%2Flater.invalid%2F")
            check("24-tabs", "a tab is written down within a few seconds", until(lambda: "later.invalid" in read(d / "tabs.json"), 6))
        a.kill(how)
        if how == signal.SIGTERM:
            check("24-term", "asked to end by the system, it first saves the pages just visited", "/three" in read(d / "history.json"), f"in the file: {re.findall('/(?:one|two|three)', read(d / 'history.json'))}")
        else:
            b = App(d)
            check("24-kill", "killed: the next start has the tabs and the history up to then", "later.invalid" in json.dumps(b.api("tabs/closed")) and "/one" in json.dumps(b.api("history")), b.api("tabs/closed"))
            b.close("24-kill-runs")


def test_25_many_damaged():
    """Damaged again and again."""
    d = folder(bookmarks="{ sixth")
    for i in range(1, 6):
        put(d / f"bookmarks.json.corrupt-170000000{i}", f"copy{i}")
    a = App(d)
    check("25-sixth", "a sixth damaged copy is kept", holding(d, "{ sixth"))
    check("25-oldest", "and the oldest, often the only full one, is still there", holding(d, "copy1"))
    a.close("25-runs")
    d, now = folder(bookmarks="{ again"), int(time.time())
    for i in range(4):
        put(d / f"bookmarks.json.corrupt-{now + i}", f"copy{i}")
    a = App(d)
    kept = [i for i in range(4) if holding(d, f"copy{i}")]
    check("25-same-second", "two damaged copies in one second: neither takes the place of the other", len(kept) == 4 and holding(d, "{ again"), f"left: {kept}")
    a.close("25-same-second-runs")


def test_26_port():
    """port.json, which only earlier versions wrote."""
    for i, text in enumerate(("{ bad", "70000", "-1", '"8090"', "", ...)):
        d = folder(bookmarks=[mark("a")])
        (d / "port.json").mkdir() if text is ... else put(d / "port.json", text)
        a = App(d)
        check("26-odd", f"port.json is {'a folder' if text is ... else repr(text)}: it starts, with your bookmarks", a.marks() == ["a"])
        check("26-copies", "at most one copy is set aside", len(corrupt(d, "port.json")) <= 1)
        a.close("26-odd-runs")
    asked_for.clear()
    d = folder(port=str(server.server_port))
    a = App(d, "https://private-matter.invalid/")
    check("26-other", "another program has that port: it is told nothing about you", set(asked_for) <= {"/api/update"}, asked_for)
    check("26-other-opens", "and the address opens here", "private-matter" in json.dumps(a.api("tabs")))
    a.close("26-other-runs")


def test_27_update_marker():
    """update-pending is damaged."""
    for kind, marker, old in (("empty", "", True), ("text", "starts=abc", True), ("largest", "starts=4294967295\nto=0.0.2\n", True), ("binary", b"\xff\xfe\x00\x80" * 25, True), ("folder", ..., True), ("no-old", "starts=2\nto=0.0.2\n", False)):
        d, home, program = updated(marker, old)
        a = App(d, program=program)
        check(f"27-{kind}", f"update-pending {kind}: it starts, and the program is not replaced", until(a.window, 15) and not replaced(home))
        if old:
            check(f"27-{kind}-old", "the version before is kept: the new one may be on probation", (home / "wolf-shell.old").exists())
        a.close(f"27-{kind}-runs")


def test_28_pipe():
    """A named pipe in the place of a file: reading it never ends."""
    d = folder()
    os.mkfifo(d / "settings.json")
    a = App(d, wait=False)
    check("28-pipe", "settings.json is a pipe: it starts, or says why not", until(a.up, 6) or refused_now(a), "it hangs before there is a window")
    check("28-left", "and leaves it alone", stat.S_ISFIFO(os.stat(d / "settings.json").st_mode))
    a.kill()


def refused_now(a): return bool(x("search", "--onlyvisible", "--pid", a.pid, "--name", "^WolfLite can't start"))


def test_29_sponsorblock_cache():
    """The cache of SponsorBlock."""
    for text in ("{ bad", "[]", "", ...):
        d = folder()
        (d / "sb-cache.json").mkdir() if text is ... else put(d / "sb-cache.json", text)
        a = App(d)
        check("29-odd", f"sb-cache.json is {'a folder' if text is ... else repr(text)}: it starts with an empty one", a.api("stats").get("sb_cache_prefixes") == 0, a.api("stats"))
        a.close("29-odd-runs")
    d = folder(sb_cache={"entries": {"abcd": {"fetched_at_unix": 1, "videos": []}, "ef01": {"fetched_at_unix": int(time.time()), "videos": []}}})
    a = App(d)
    had = a.api("stats").get("sb_cache_prefixes")
    check("29-expired", "what expired long ago is dropped", had == 1, f"{had} entries")
    a.api("history/clear")
    a.close("29-runs")
    check("29-cleared", "'Clear history' clears it too: it tells what videos you watched", had and not holding(d, "ef01"), read(d / "sb-cache.json"))


def test_30_healthy():
    """Nothing is wrong."""
    files = ("bookmarks", "settings", "history", "imported-history", "tabs", "addons", "window", "port", "sb-cache")
    for kind, text in {"missing": None, "empty": "", "blank": " \n"}.items():
        d = folder()
        for n in files if text is not None else ():
            put(d / (n + ".json"), text)
        a = App(d)
        a.close(f"30-{kind}-runs")
        check(f"30-{kind}", f"files {kind}: nothing is set aside", not list(d.glob("*.corrupt-*")), [f.name for f in d.glob("*.corrupt-*")])
    bom = b"\xef\xbb\xbf"
    d = folder(bookmarks=bom + json.dumps([mark("a")]).encode(), settings=bom + b'{"dim_on":true}')
    link = pathlib.Path(T + "/link")
    link.symlink_to(d)
    a = App(d)
    check("30-bom", "files with a byte-order mark are read", a.marks() == ["a"] and a.api("dim").get("on") is True and not list(d.glob("*.corrupt-*")))
    b = App(link, "https://link.invalid/", wait=False)
    check("30-link", "a second start by way of a link to the data folder hands over", until(lambda: b.p.poll() is not None, 15) and b.p.poll() == 0 and "link.invalid" in json.dumps(a.api("tabs")), b.text)
    check("30-mode", "the data folder is for you only", stat.S_IMODE(d.stat().st_mode) == 0o700)
    a.close("30-runs")
    a = App(d)
    check("30-again", "started again, all is there", a.marks() == ["a"] and "link.invalid" in json.dumps(a.api("tabs/closed")))
    a.close("30-again-runs")


# ---------------------------------------------------------------- the website, the screen, and off
asked_for = []


class Site(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass

    def do_GET(self):
        asked_for.append(self.path)
        out = f"<title>page {self.path}</title>hello"
        if self.path == "/store":
            out = "<script>document.title='page '+(localStorage.kept?'kept':'new');localStorage.kept=1</script>"
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.send_header("Content-Length", str(len(out)))
        self.end_headers()
        self.wfile.write(out.encode())


def stop(*_):
    raise KeyboardInterrupt


signal.signal(signal.SIGTERM, stop)
helpers = []
try:
    server = http.server.ThreadingHTTPServer(("127.0.0.1", free_port()), Site)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    SITE = f"http://127.0.0.1:{server.server_port}"
    r, w = os.pipe()
    helpers.append(subprocess.Popen(["Xvfb", "-displayfd", str(w), "-screen", "0", f"{SCREEN[0]}x{SCREEN[1]}x24", "-nolisten", "tcp", "-noreset"], env=env, pass_fds=[w], stderr=subprocess.DEVNULL))
    os.close(w)
    screen = os.fdopen(r).readline().strip()
    if not screen:
        raise RuntimeError("Xvfb does not start")
    env["DISPLAY"] = ":" + screen
    helpers.append(subprocess.Popen(["dbus-daemon", "--session", "--nofork", "--print-address"], env=env, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True))
    env["DBUS_SESSION_BUS_ADDRESS"] = helpers[1].stdout.readline().strip()
    for name, test in [(n, f) for n, f in globals().items() if n.startswith("test_") and (not ONLY or any(o in n for o in ONLY))]:
        since = time.time()
        print(f"--- {test.__doc__.strip()}", flush=True)
        if any(h.poll() is not None for h in helpers):
            check(name, "the screen and the session bus that this test brings are there", False, [h.poll() for h in helpers])
            break
        try:
            test()
        except DidNotStart as e:
            check(name, "WolfLite starts", False, e)
        except Exception:
            check(name, "the test runs to its end", False, traceback.format_exc()[-700:])
        finally:
            kill_all(but=[h.pid for h in helpers])
        if os.environ.get("SMOKE_TIMES"):
            print(f"    {time.time() - since:.1f} s")
finally:
    kill_all()
    for h in helpers:
        h.wait()
    subprocess.run(["chmod", "-R", "u+rwX", T], stderr=subprocess.DEVNULL)
    shutil.rmtree(T, ignore_errors=True)

if fixed:
    print("Works now, so take it off KNOWN_FAILING: " + ", ".join(sorted(set(fixed))))
if not ONLY and (unknown := set(KNOWN_FAILING) - used):
    print("In KNOWN_FAILING, but there is no such check: " + ", ".join(sorted(unknown)))
print(f"{sum(counts.values())} checks in {time.time() - began:.0f} s: " + ", ".join(f"{n} {k}" for k, n in counts.items()))
print("DATAFILES TEST OK" if not counts["FAIL"] else f"DATAFILES TEST FAILED ({counts['FAIL']})")
sys.exit(1 if counts["FAIL"] else 0)
