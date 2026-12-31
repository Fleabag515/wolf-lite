#!/usr/bin/env python3
"""Headless test of private windows: that nothing of them is left anywhere once they have closed, that
nothing of the other windows is changed by them, that page helpers work in them, and that one which hides
your address (Tor, played here by a small stand-in) sends nothing around that.

Run under `xvfb-run -a -s "-screen 0 1440x900x24" dbus-run-session --`, like smoke.sh:
    smoke-private.py <path-to-wolf-shell> [<folder for logs>]
Needs strace and ImageMagick. Everything it uses is its own: home, data and runtime folder, ports."""
import http.server, json, os, re, shutil, signal, socket, subprocess, sys, tempfile, threading, time, uuid
from urllib.request import ProxyHandler, build_opener

BIN = os.path.abspath(sys.argv[1])
LOGS = sys.argv[2] if len(sys.argv) > 2 else None
direct = build_opener(ProxyHandler({}))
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


# ---------------------------------------------------------------- the website, and a proxy that writes down who is asked for
AD, CONTROL = "ad.doubleclick.net", "control.invalid"
asked_for = []


class Site(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *a): pass

    def do_CONNECT(self):
        asked_for.append(self.path)
        self.send_error(502)

    def do_GET(self):
        asked_for.append(self.path)
        ours = self.path.split("/")[-1]
        picture = ours.startswith("pic")
        if self.path.startswith("http://") and "127.0.0.1" not in self.path and ".onion" not in self.path:
            return self.send_error(502)
        # (names to look up ahead of time: in the page, in its headers, and added by its script)
        ahead = f"dns-{uuid.uuid4().hex}.example.com"
        out = os.urandom(60000) if picture else f"""<title>loaded</title><link rel="dns-prefetch" href="//a.{ahead}"><link rel="preconnect" href="http://b.{ahead}"><body style="background:#fff">{ours * 300}
            <script>localStorage.x="{ours}";document.cookie="a={ours};max-age=9999";indexedDB.open("{ours}");
            document.head.append(Object.assign(document.createElement("link"), {{rel: "dns-prefetch", href: "//c.{ahead}"}}))</script>
            <img src="/pic-{ours}.png"><img src="http://{AD}/x.gif"><img src="http://{CONTROL}/x.gif">""".encode()
        self.send_response(200)
        if "/save/" in self.path:
            self.send_header("Content-Disposition", f'attachment; filename="{ours}.txt"')
        if not picture:
            self.send_header("Link", f"<http://d.{ahead}>; rel=dns-prefetch")
        for k, v in {"Content-Type": "image/png" if picture else "text/html", "Content-Length": str(len(out)), "Cache-Control": "max-age=86400"}.items():
            self.send_header(k, v)
        self.end_headers()
        self.wfile.write(out)


server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site)
server.daemon_threads = True
threading.Thread(target=server.serve_forever, daemon=True).start()
SITE = server.server_port

# Tor, as far as WolfLite and the engine can tell: names go to it unresolved, and only the .onion one leads anywhere.
TOR = f"""#!{sys.executable} -I
import socket, struct, sys, threading
port = int(sys.argv[sys.argv.index("--SocksPort") + 1].split(":")[1])
log = open(sys.argv[0] + ".log", "a", buffering=1)
def pipe(a, b):
    try:
        while d := a.recv(65536): b.sendall(d)
    except OSError: pass
    for s in (a, b):
        try: s.shutdown(socket.SHUT_RDWR)
        except OSError: pass
def serve(c):
    f = c.makefile("rb")
    f.read(f.read(2)[1]); c.sendall(b"\\5\\0")
    kind = f.read(4)[3]
    host = f.read(f.read(1)[0]).decode() if kind == 3 else "ADDRESS " + str(f.read(4 if kind == 1 else 16))
    f.read(2)
    log.write(host + "\\n")
    if not host.endswith(".onion"):
        c.sendall(b"\\5\\4\\0\\1" + bytes(6)); c.close(); return
    s = socket.create_connection(("127.0.0.1", {SITE}))
    c.sendall(b"\\5\\0\\0\\1" + bytes(6))
    threading.Thread(target=pipe, args=(s, c), daemon=True).start()
    pipe(c, s)
l = socket.create_server(("127.0.0.1", port))
print("Dec 24 15:53:16.000 [notice] Bootstrapped 100% (done): Done", flush=True)
while True: threading.Thread(target=serve, args=(l.accept()[0],), daemon=True).start()
"""

# ---------------------------------------------------------------- WolfLite
T = tempfile.mkdtemp(prefix="wl-smoke-")
HOME, DATA, RUN = T + "/home", T + "/data", T + "/run"
for d in (HOME, DATA, DATA + "/tor/16.0.4"):
    os.makedirs(d)
os.mkdir(RUN, 0o700)
KEPT = {
    "history.json": [{"title": "Kept", "url": "https://kept.invalid/", "ts": 1790000000}],
    "imported-history.json": [{"title": "Older", "url": "https://older.invalid/", "ts": 1780000000}],
    "settings.json": {"dim_on": False, "dim_strength": 16, "start_menu": True},
    "tabs.json": {"open": [], "closed": [], "saved_at": 5},
    "sb-cache.json": {},
    "addons.json": [],
}
for name, what in KEPT.items():
    json.dump(what, open(f"{DATA}/{name}", "w"))
with open(DATA + "/tor/16.0.4/tor", "w") as f:
    f.write(TOR)
os.chmod(DATA + "/tor/16.0.4/tor", 0o755)

with socket.create_server(("127.0.0.1", 0)) as free:
    PORT = free.getsockname()[1]  # (for a window that isn't private; the others take any)
drop = ("WOLFLITE", "XDG_CACHE_HOME", "XDG_DATA_HOME", "XDG_DATA_DIRS", "XDG_CONFIG_HOME")
base = {k: v for k, v in os.environ.items() if not k.startswith(drop) and "proxy" not in k.lower()}
base |= {"HOME": HOME, "WOLFLITE_DATA_DIR": DATA, "XDG_RUNTIME_DIR": RUN, "WOLFLITE_TEST_HTTP": str(PORT), "WEBKIT_DISABLE_SANDBOX_THISISSAFE": "1",
         "WEBKIT_DISABLE_DMABUF_RENDERER": "1", "LIBGL_ALWAYS_SOFTWARE": "1", "GDK_BACKEND": "x11"}


def ours():
    """The processes of this test, and of nobody else: they have its data folder in their environment."""
    out = {}
    for p in filter(str.isdigit, os.listdir("/proc")):
        try:
            if f"WOLFLITE_DATA_DIR={DATA}\0".encode() in open(f"/proc/{p}/environ", "rb").read():
                out[int(p)] = open(f"/proc/{p}/cmdline", "rb").read().replace(b"\0", b" ").decode()
        except OSError:
            pass
    return {p: c for p, c in out.items() if c}


class Window:
    def __init__(self, *args, before=(), **more):
        self.log = tempfile.NamedTemporaryFile("w+", dir=T, delete=False)
        env = {k: v for k, v in (base | more).items() if v is not None}
        self.app = subprocess.Popen([*before, BIN, *args], env=env, stdout=self.log, stderr=subprocess.STDOUT)
        self.port = until(lambda: (m := re.search(r"FOR TESTS.*127\.0\.0\.1:(\d+)", open(self.log.name).read())) and m[1], 40)

    def api(self, path):
        try:
            return json.load(direct.open(f"http://127.0.0.1:{self.port}{path}", timeout=8))
        except Exception:
            return {}

    def loaded(self):
        return until(lambda: any(t["title"] == "loaded" for t in self.api("/api/tabs").get("tabs", [])), 40)

    def pid(self):
        return next((p for p, c in ours().items() if c.startswith(BIN + " --private")), 0)

    def close(self):
        self.api("/api/window/close")
        try:
            self.app.wait(20)
        except subprocess.TimeoutExpired:
            check("it closes", False)
            self.app.kill()
        # ... and what it started to delete its folder has ended, too
        check("nothing of it runs any more", until(lambda: not ours(), 20), ours())


def notes(path):
    """What is kept along with a file, such as the address it came from."""
    try:
        return {n: os.getxattr(path, n) for n in os.listxattr(path)}
    except OSError:
        return {}


def save(w, address, home=HOME):
    """Saves a file. Its name says nothing, its address does."""
    name = "file" + uuid.uuid4().hex[:8]
    w.api(f"/api/tabs/new?url={address}/save/{name}")
    path = f"{home}/Downloads/{name}.txt"
    until(lambda: os.path.isfile(path) and os.path.getsize(path), 20)
    return path


def shot():
    """How light the middle of the page is, from 0 to 1."""
    r = subprocess.run("import -window root png:- | convert png:- -crop 200x200+600+600 +repage -colorspace Gray -format '%[fx:maxima]' info:", shell=True, capture_output=True, text=True)
    return float(r.stdout or 0)


def snapshot():
    return {os.path.join(d, f): open(os.path.join(d, f), "rb").read() for d, _, fs in os.walk(DATA) for f in fs if not f.endswith((".log", ".sock"))}


def left(token):
    """Files that have the token in their name or in what they hold, and lists of encrypted sites."""
    out = []
    for place in (HOME, DATA, RUN, "/dev/shm"):
        for d, ds, fs in os.walk(place):
            out += [os.path.join(d, x) for x in ds if token in x]
            for f in fs:
                path = os.path.join(d, f)
                try:
                    body = open(path, "rb").read() if os.path.isfile(path) else b""
                except OSError:
                    continue
                if token in path or token.encode() in body or token in str(notes(path)) or token.encode("utf-16-le") in body or f == "hsts-storage.sqlite" and place != "/dev/shm":
                    out.append(path)
    return out


def folders():
    return [os.path.join(p, f) for p in (RUN, "/dev/shm", tempfile.gettempdir(), DATA) for f in os.listdir(p) if f.startswith("wolflite-private-") and os.stat(os.path.join(p, f)).st_uid == os.getuid()]


def nothing_left(token, before, theirs=()):
    check("nothing of the page is left", not (l := left(token)), l)
    now = snapshot()
    changed = sorted(os.path.relpath(p, DATA) for p in now.keys() | before.keys() if now.get(p) != before.get(p))
    print("      changed in the data folder:", ", ".join(changed) or "nothing")
    check("what belongs to the other windows is as it was", all(c in theirs for c in changed), changed)
    print("      written in the home folder:", ", ".join(os.path.relpath(os.path.join(d, f), HOME) for d, _, fs in os.walk(HOME) for f in fs) or "nothing")


def use(w, folder):
    """What you may do in it."""
    pid = w.pid()
    mine = f"{folder}/wolflite-private-{pid}"
    check("its folder is for you only", os.path.isdir(mine) and os.stat(mine).st_mode & 0o777 == 0o700, folders())
    cached = lambda: [f for d, _, fs in os.walk(mine + "/cache") for f in fs]
    check("the engine's cache is in there", until(cached))
    # (the variables that led it there aren't passed on)
    check("programs it starts look for their files where they always do", not [c for c in ours() if mine + "/data" in open(f"/proc/{c}/environ").read()])
    time.sleep(1)
    light = shot()
    check("the page is white", light > 0.97, light)
    w.api("/api/dim/set?on=1&strength=30")
    check("dimming works", until(lambda: 0.5 < shot() < 0.85, 5), shot())
    w.api("/api/tabs/setting/set?remember=0")
    check("clearing its history", w.api("/api/history/clear").get("ok") is True)


try:
    for name, runtime, folder in [("", RUN, RUN), (" without a runtime folder", None, "/dev/shm")]:
        print(f"-- a private window{name}")
        token, before = "wl" + uuid.uuid4().hex, snapshot()
        w = Window("--private-window", f"http://127.0.0.1:{SITE}/{token}", XDG_RUNTIME_DIR=runtime)
        check("the page loads", w.loaded(), open(w.log.name).read()[-600:])
        check("the page is found where it should be, so this test can see it", until(lambda: left(token), 5))
        use(w, folder)
        file = save(w, f"http://127.0.0.1:{SITE}/{token}")
        w.close()  # (at once: what the engine notes last has to go as well)
        check("a file that was saved stays, and doesn't say where it came from", os.path.isfile(file) and not notes(file), notes(file))
        nothing_left(token, before, theirs=["running.lock"])  # (empty: only one WolfLite at a time)
        check("its folder is gone", not [f for f in folders() if f.startswith(folder) and not os.path.exists("/proc/" + f.rsplit("-", 1)[1])], folders())

    print("-- one that crashes")
    token = "wl" + uuid.uuid4().hex
    w = Window("--private-window", f"http://127.0.0.1:{SITE}/{token}")
    check("the page loads", w.loaded())
    mine = f"{RUN}/wolflite-private-{w.pid()}"
    w.app.kill()
    w.app.wait()
    until(lambda: not ours())
    check("leaves its folder behind", os.path.isdir(mine))
    os.mkdir(T + "/home-normal")  # (what a window that isn't private keeps would look like a trace)
    w = Window(HOME=T + "/home-normal")
    check("the next start deletes it", until(lambda: not os.path.exists(mine), 10))
    until(lambda: w.api("/api/tabs"), 20)
    file = save(w, f"http://127.0.0.1:{SITE}/not-private", T + "/home-normal")
    check("a file saved in a normal window does say it, so this test can see it", until(lambda: b"/not-private/" in b"".join(notes(file).values()), 5), notes(file))
    w.close()

    print("-- one that is told to end, as at logout")
    token = "wl" + uuid.uuid4().hex
    w = Window("--private-window", f"http://127.0.0.1:{SITE}/{token}")
    check("the page loads", w.loaded())
    pid = w.pid()
    os.kill(pid, signal.SIGTERM)
    check("it ends", until(lambda: not ours(), 20), ours())
    check("its folder is gone", not os.path.exists(f"{RUN}/wolflite-private-{pid}") and not left(token), left(token))

    print("-- a runtime folder that isn't there")
    w = Window("--private-window", f"http://127.0.0.1:{SITE}/{token}", XDG_RUNTIME_DIR=T + "/not-there")
    check("it opens all the same", w.loaded(), open(w.log.name).read()[-600:])
    check("with its folder in memory", os.path.isdir(f"/dev/shm/wolflite-private-{w.pid()}"), folders())
    w.close()

    print("-- ads")
    asked_for.clear()
    proxy = f"http://127.0.0.1:{SITE}"
    w = Window("--private-window", f"http://127.0.0.1:{SITE}/wl-ads", http_proxy=proxy, no_proxy="127.0.0.1")
    check("the page loads", w.loaded())
    if until(lambda: any(CONTROL in a for a in asked_for), 8):
        time.sleep(2)
        check("an ad network is never asked", not [a for a in asked_for if AD in a], asked_for)
    else:
        print("SKIP: the engine doesn't take the proxy from the environment here; the Tor window below shows the same")
    w.close()

    print("-- a window that hides your address")
    token, before = "wl" + uuid.uuid4().hex, snapshot()
    trace, socks = T + "/trace", DATA + "/tor/16.0.4/tor.log"
    w = Window("--private", "1", f"http://{token}.onion/{token}", "--tor", before=("strace", "-f", "-qq", "-e", "trace=connect,sendto,sendmsg,sendmmsg", "-o", trace))
    names = lambda: open(socks).read().split() if os.path.exists(socks) else []
    check("the page loads through Tor", w.loaded(), (names(), open(w.log.name).read()[-600:]))
    check("it says that it hides your address", w.api("/api/tor").get("on") is True and w.api("/api/addons").get("tor") is True)
    check("no add-ons", w.api("/api/addons").get("addons") == [])
    check("Tor is asked for a site by its name", until(lambda: CONTROL in names()) and token + ".onion" in names(), names())
    use(w, RUN)
    for n in range(3):
        w.api(f"/api/tabs/new?url=http://{token}.onion/{token}-{n}")
    check("more tabs load", until(lambda: len([t for t in w.api("/api/tabs").get("tabs", []) if t["title"] == "loaded"]) == 4, 40))
    check("Tor is asked for a site to connect to ahead of time", until(lambda: any(n.startswith("b.dns-") for n in names()), 10), names())
    file = save(w, f"http://{token}.onion/{token}")
    w.api("/api/update/check")
    w.api("/api/suggest/web?q=wolf")
    time.sleep(2)
    check("Tor isn't asked for an ad network", AD not in names(), names())
    w.close()
    calls = [l for l in open(trace, errors="replace") if "AF_INET" in l]
    away = [l.strip() for l in calls if not re.search(r'inet_addr\("127\.0\.0\.1"\)|inet_pton\(AF_INET6, "::1"', l) or re.search(r"port=htons\(53\)", l)]
    away += [l.strip() for l in open(trace, errors="replace") if "systemd/resolve" in l]  # (another way to a name server)
    check("connections are seen, so this test can see them", len(calls) > 0)
    check("none goes anywhere but to this computer, and none to a name server", not away, away[:6])
    os.remove(socks)
    check("a file that was saved stays, and doesn't say where it came from", os.path.isfile(file) and not notes(file), notes(file))
    nothing_left(token, before)
finally:
    for p in ours():
        try:
            os.kill(p, signal.SIGKILL)
        except OSError:
            pass
    if LOGS:
        for f in os.listdir(T):
            if f.startswith("tmp") or f == "trace":
                shutil.copy(f"{T}/{f}", f"{LOGS}/smoke-private-{f}")
    time.sleep(0.5)
    for f in folders():
        if not os.path.exists("/proc/" + f.rsplit("-", 1)[1]):
            shutil.rmtree(f, ignore_errors=True)
    shutil.rmtree(T, ignore_errors=True)

print("PRIVATE WINDOW TEST FAILED" if fails else "PRIVATE WINDOW TEST OK", f"({fails})" if fails else "")
sys.exit(bool(fails))
