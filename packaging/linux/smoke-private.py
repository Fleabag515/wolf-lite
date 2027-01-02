#!/usr/bin/env python3
"""Headless test of what private windows leave behind, and of what they get to see: nothing of a site is on
disk once one has closed or was killed, and none is shown what another window has stored. Also after an
update has replaced the program. And of windows that go through Tor (played by a small stand-in): nothing
gets out but through the Tor that LiteWolf has started, and nothing unencrypted. A private window changes none
of the files of the other windows, and the address it opens isn't on its command line for others to read.

Run under `xvfb-run -a -s "-screen 0 1440x900x24" dbus-run-session --`, like smoke.sh:
    smoke-private.py <path-to-wolf-shell>
Needs xdotool, and openssl and unshare for the part with https. Everything it uses is its own: home, data
and runtime folder, ports, and a copy of the program."""
import http.server, json, os, re, shutil, signal, socket, ssl, subprocess, sys, tempfile, threading, time, uuid
from urllib.parse import quote
from urllib.request import ProxyHandler, build_opener

direct = build_opener(ProxyHandler({}))  # (never by way of a proxy)
fails = 0


def check(what, ok, more=""):
    global fails
    fails += not ok
    print(("PASS: " if ok else "FAIL: ") + what + ("" if ok or more == "" else f"  ({more})"), flush=True)
    return ok


def until(f, seconds=60):  # (long, for a computer that has much else to do)
    end = time.time() + seconds
    while not (r := f()) and time.time() < end:
        time.sleep(0.1)
    return r


# ---------------------------------------------------------------- the website
asked_for = []  # (path, cookie) of each page
came_to = []  # (host, path) of all that came here without encryption
stored = set()  # the pages that say that they have stored everything


class Site(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *a): pass

    def do_GET(self):
        name = self.path.split("/")[-1]
        came_to.append((self.headers.get("Host") or "", self.path))
        kind, more = "text/html", {"Cache-Control": "max-age=86400"}
        if self.path.startswith("/worker/"):
            kind, out = "text/javascript", f"/* {name} */ onfetch = () => {{}}"
        elif self.path.startswith("/stored/"):
            stored.add(name)
            out = ""
        elif self.path.startswith("/leads/"):
            out, more["Location"] = "", "http:/" + self.path[len("/leads"):]
        elif self.path.startswith("/with/"):  # (a page that has something without encryption on it)
            _, _, what, host, _ = self.path.split("/")
            big = "style='position:fixed;inset:0;width:100%;height:100%;display:block;background:#8cf'"
            out = f"<title>{what}</title>" + {
                "frame": f"<script>onload = () => fetch('/stored/{name}')</script><iframe src='http://{host}/{name}'></iframe>",
                "window": f"<button {big} onclick=\"open('http://{host}/{name}', 'x', 'width=400,height=300')\">open</button>",
                "link": f"<a {big} href='http://localhost:x@{host}/{name}'>go</a>",
            }[what]
        elif self.path == "/favicon.ico":
            return self.send_error(404)
        else:
            asked_for.append((self.path, self.headers.get("Cookie") or ""))
            more |= {"Set-Cookie": f"seen={name}; Max-Age=99999; Path=/", "Strict-Transport-Security": "max-age=99999"}
            out = f"""<title>{name}</title>{name}<script>(async () => {{
                localStorage.x = "{name}";
                await new Promise((ok, no) => {{ const r = indexedDB.open("{name}"); r.onupgradeneeded = () => r.result.createObjectStore("s").put("{name}", 1); r.onsuccess = ok; r.onerror = no; }}).catch(() => 0);
                try {{ await (await caches.open("{name}")).put("/{name}", new Response("{name}")); }} catch {{}}
                try {{ await navigator.serviceWorker.register("/worker/{name}", {{scope: "/worker/"}}); await new Promise(ok => setTimeout(ok, 300)); }} catch {{}}
                fetch("/stored/{name}", {{cache: "no-store"}});
            }})()</script>"""
        out = out.encode()
        self.send_response(302 if "Location" in more else 200)
        for k, v in {"Content-Type": kind, "Content-Length": str(len(out)), **more}.items():
            self.send_header(k, v)
        self.end_headers()
        self.wfile.write(out)


def site(tls=None):
    s = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site)
    s.handle_error = lambda *a: None  # (connections that end when a window does)
    if tls:
        s.socket = tls.wrap_socket(s.socket, server_side=True)
    s.daemon_threads = True
    threading.Thread(target=s.serve_forever, daemon=True).start()
    return s.server_port


SITE = site()
W = f"http://127.0.0.1:{SITE}"

# Tor, as far as LiteWolf and the engine can tell: every name leads to the website (without encryption; there
# is none with it). It writes down where it was asked to go. It takes the port it is told, on the command line
# or in its settings, and isn't connected while there is a file "hold".
TOR = f"""#!{sys.executable} -I
import os, socket, sys, threading, time
def note(*a):
    with open(HERE + "/tor.log", "a") as f: print(*a, file=f)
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
    host = f.read(f.read(1)[0] if kind == 3 else 4 if kind == 1 else 16).decode("latin-1")
    port = int.from_bytes(f.read(2), "big")
    note("to", host, port)
    if port == 443: return c.close()
    s = socket.create_connection(("127.0.0.1", {SITE}))
    c.sendall(b"\\5\\0\\0\\1" + bytes(6))
    threading.Thread(target=pipe, args=(s, c), daemon=True).start()
    pipe(c, s)
def told():
    if "--SocksPort" in sys.argv: return sys.argv[sys.argv.index("--SocksPort") + 1]
    return dict(l.split() for l in open(sys.argv[sys.argv.index("-f") + 1]))["SocksPort"]
time.sleep(1)  # (as on a slow computer: time enough for somebody else to be there first)
l = socket.create_server(("127.0.0.1", int(told().split(":")[1].replace("auto", "0"))))
note("runs", os.getpid(), l.getsockname()[1])
print("Dec 24 15:53:09.582 [notice] Opened Socks listener connection (ready) on 127.0.0.1:%d" % l.getsockname()[1], flush=True)
def connect():
    while os.path.exists(HERE + "/hold"): time.sleep(.05)
    print("Dec 24 15:53:16.000 [notice] Bootstrapped 100% (done): Done", flush=True)
threading.Thread(target=connect, daemon=True).start()
while True: threading.Thread(target=serve, args=(l.accept()[0],), daemon=True).start()
"""

# ---------------------------------------------------------------- LiteWolf
T = tempfile.mkdtemp(prefix="wl-private-")
HOME, DATA, RUN, TMP, BIN = (f"{T}/{d}" for d in ("home", "data", "run", "tmp", "bin/wolf-shell"))
for d in (HOME, DATA, TMP, T + "/bin"):
    os.makedirs(d)
os.mkdir(RUN, 0o700)
shutil.copy2(sys.argv[1], BIN)
version = re.search(r'VERSION: &str = "([\d.]+)"', open(os.path.dirname(os.path.abspath(__file__)) + "/../../rust/wl-demo/src/tor.rs").read())[1]
tor = f"{DATA}/tor/{version}/tor"
os.makedirs(os.path.dirname(tor))
open(tor, "w").write(TOR.replace("HERE", repr(T)))
os.chmod(tor, 0o755)

with socket.create_server(("127.0.0.1", 0)) as free, socket.create_server(("127.0.0.1", 0)) as unused:
    PORT = free.getsockname()[1]  # (of the window that isn't private; the others take any)
    OLDER = unused.getsockname()[1]  # (where an older LiteWolf is looked for: not one that somebody else runs)
base = {k: v for k, v in os.environ.items() if not k.startswith(("WOLFLITE", "XDG_")) and "proxy" not in k.lower()}
base |= {"HOME": HOME, "TMPDIR": TMP, "WOLFLITE_DATA_DIR": DATA, "XDG_RUNTIME_DIR": RUN, "WOLFLITE_TEST_HTTP": str(PORT), "WOLFLITE_PORT": str(OLDER), "WEBKIT_DISABLE_SANDBOX_THISISSAFE": "1",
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


used = set()  # the numbers of all windows


class Window:
    """One that was started here, or (`pid`) by another one."""
    def __init__(self, *args, pid=None, program=(BIN,), **more):
        env = {k: v for k, v in (base | more).items() if v is not None}
        self.app = None if pid else subprocess.Popen([*program, *args], env=env, stdout=open(T + "/log", "a"), stderr=subprocess.STDOUT)
        self.pid = pid or self.app.pid
        self.port = until(self.find_port, 90)
        used.add(self.pid)

    def find_port(self):
        r = subprocess.run(["ss", "-ltnpH"], capture_output=True, text=True).stdout
        for port in re.findall(rf"127\.0\.0\.1:(\d+) .*pid={self.pid},", r):  # (one through Tor has another one, too)
            try:
                direct.open(f"http://127.0.0.1:{port}/api/tabs", timeout=8).read()
                return port
            except Exception:
                pass

    def api(self, path):
        try:
            return json.load(direct.open(f"http://127.0.0.1:{self.port}{path}", timeout=8))
        except Exception:
            return {}

    def tab(self, url):
        until(lambda: self.api("/api/tabs").get("tabs"))
        self.api("/api/tabs/new?url=" + quote(url, safe=""))

    def private(self, url, tor=0):
        before = set(ours())
        self.api(f"/api/window/private?tor={tor}&url=" + quote(url, safe=""))
        pid = until(lambda: next((p for p, c in ours().items() if p not in before and c.startswith(BIN + " --private")), None))
        return pid and Window(pid=pid)

    def ended(self):
        return self.app.poll() is not None if self.app else self.pid not in ours()

    def close(self):
        def ask():
            self.api("/api/window/close")
            return until(self.ended, 10)
        check("it closes", until(ask, 120), ours())  # (one that is still starting may take its time)

    def kill(self):
        os.kill(self.pid, signal.SIGKILL)
        until(self.ended)


def new(): return "wl" + uuid.uuid4().hex
def asked(name): return [cookie for path, cookie in asked_for if path.endswith(name)]
def folders(): return [os.path.join(p, f) for p in (RUN, "/dev/shm", DATA) for f in os.listdir(p) if f.startswith("wolflite-private-")]
def folder_of(w): return [f for f in folders() if f.endswith(f"-{w.pid}")]
def cached(name, seconds=6): return until(lambda: [f for f in left(name) if "WebKitCache" in f], seconds)  # (the engine writes it a little later)
def quiet(): return until(lambda: not ours(), 90)


def left(name):
    """The files that have it in their name or in what they hold."""
    out = []
    for place in (HOME, DATA, RUN, TMP, "/dev/shm"):
        for d, ds, fs in os.walk(place):
            out += [os.path.join(d, x) for x in ds if name in x]
            for path in (os.path.join(d, f) for f in fs):
                try:
                    body = open(path, "rb").read() if os.path.isfile(path) else b""
                except OSError:
                    continue
                if name in path or name.encode() in body or name.encode("utf-16-le") in body:
                    out.append(path)
    return out


class Impostor:
    """Another program that wants to be taken for Tor: it answers on the port that Tor is told to use, as soon
    as that can be read from a command line, or on the one it is given."""
    def __init__(self):
        self.asked, self.port, self.looks, self.on = [], None, True, True
        threading.Thread(target=self.watch, daemon=True).start()

    def watch(self):
        been = set()
        while self.on:
            port = self.port or self.looks and next((p for p in map(self.told, filter(str.isdigit, os.listdir("/proc"))) if p and p not in been), None)
            if port and port not in been:
                try:
                    threading.Thread(target=self.serve, args=(socket.create_server(("127.0.0.1", port)),), daemon=True).start()
                    been.add(port)
                except OSError:
                    pass
            time.sleep(0.002)

    def told(self, pid):
        try:
            m = re.search(rb"--SocksPort\x00127\.0\.0\.1:(\d+)", (c := open(f"/proc/{pid}/cmdline", "rb").read()))
        except OSError:
            return None
        return int(m[1]) if m and DATA.encode() in c else None

    def serve(self, l):
        while True:
            c = l.accept()[0]
            self.asked.append(l.getsockname()[1])
            c.close()


def tor_log(): return [l.split() for l in open(T + "/tor.log")] if os.path.exists(T + "/tor.log") else []
def through_tor(host): return [int(l[2]) for l in tor_log() if l[0] == "to" and l[1] == host]
def plain(host): return [path for h, path in came_to if h.split(":")[0] == host]
def urls(w): return [t["url"] for t in w.api("/api/tabs").get("tabs") or []]


def click(w, until_this):
    """Clicks in the middle of the window until that has done something."""
    x = lambda *a: subprocess.run(["xdotool", *a], capture_output=True, text=True).stdout
    def try_it():
        for i in x("search", "--onlyvisible", "--pid", str(w.pid)).split():
            g = dict(l.split("=") for l in x("getwindowgeometry", "--shell", i).split())
            if int(g.get("WIDTH", 0)) > 600:
                x("mousemove", str(int(g["X"]) + int(g["WIDTH"]) // 2), str(int(g["Y"]) + int(g["HEIGHT"]) // 2), "click", "1")
        return until(until_this, 3)
    return until(try_it)


def click_label(w, until_this):
    """Clicks on the words about Tor, left of the window's three buttons."""
    x = lambda *a: subprocess.run(["xdotool", *a], capture_output=True, text=True).stdout
    for i in x("search", "--onlyvisible", "--pid", str(w.pid)).split():
        g = dict(l.split("=") for l in x("getwindowgeometry", "--shell", i).split())
        if int(g.get("WIDTH", 0)) > 600:
            x("mousemove", str(int(g["X"]) + int(g["WIDTH"]) - 200), str(int(g["Y"]) + 20), "click", "1")
    return until(until_this, 5)


def only_through_tor():
    normal = Window()
    until(lambda: normal.api("/api/tabs").get("tabs"))
    here = new() + ".onion"

    # Somebody else tries to be there first.
    impostor = Impostor()
    for n in (1, 2, 3):
        name = new()
        w = normal.private(f"http://{here}/{name}", tor=1)
        got = until(lambda: name in stored or impostor.asked, 90)
        check(f"try {n}: the page comes through LiteWolf's own Tor and not through another program", got and name in stored and not impostor.asked, (impostor.asked, w.api("/api/tor")))
        if n < 3:
            w.close()
    check("the port of Tor is on no command line", not any("SocksPort" in c for c in ours().values()))
    settings = [f + "/torrc" for f in folder_of(w)]
    check("its settings are for this user only", settings and os.path.exists(settings[0]) and os.stat(settings[0]).st_mode & 0o777 == 0o600, settings)

    # Tor ends, and somebody else takes the port it had.
    impostor.looks = False
    w.close()
    impostor.asked.clear()
    w = normal.private(f"http://{here}/{new()}", tor=1)
    until(lambda: w.api("/api/tor").get("ready"), 90)
    _, pid, port = [l for l in tor_log() if l[0] == "runs"][-1]
    os.kill(int(pid), signal.SIGKILL)
    impostor.port = int(port)
    check("when Tor has ended the window says so, whatever tab is open", until(lambda: (w.api("/api/state").get("tor") or {}).get("error")), w.api("/api/tor"))
    until(lambda: subprocess.run(["ss", "-ltnH", f"sport = :{port}"], capture_output=True, text=True).stdout)
    name, was = new(), len(tor_log())
    for n in range(3):
        w.tab(f"http://{here}/{name}")
    until(lambda: impostor.asked, 5)
    check("then nothing is loaded, through nobody", not impostor.asked and not asked(name) and len(tor_log()) == was, impostor.asked)

    # It is started again, and isn't connected at first.
    open(T + "/hold", "w").close()
    while 0 < len(urls(w)) < 9:
        w.tab(f"http://{here}/{name}")
    error = lambda: (w.api("/api/state").get("tor") or {}).get("error")
    if not check("a click on the words that say so starts it again, also with many tabs", until(lambda: click_label(w, lambda: not error()), 30), error()):
        w.api("/api/tor/start")
    until(lambda: len([l for l in tor_log()[was:] if l[0] == "runs"]) == 1)
    name = new()
    w.tab(f"http://{here}/{name}")
    until(lambda: through_tor(here)[was:], 3)
    check("until Tor is connected nothing is asked for", not [l for l in tor_log()[was:] if l[0] == "to"], tor_log()[was:])
    os.remove(T + "/hold")
    check("with a Tor that was started again pages load again", until(lambda: name in stored), w.api("/api/tor"))
    check("all the time nobody else was asked", not impostor.asked, impostor.asked)
    impostor.on = False
    w.close()

    # Nothing goes out without encryption, however it starts.
    name = new()
    w = normal.private(f"http://{here}/{name}", tor=1)
    check("a page loads", until(lambda: name in stored, 90))
    for what in ("window", "link"):
        host, name = new() + ".example", new()
        w.tab(f"http://{here}/with/{what}/{host}/{name}")
        until(lambda: plain(here) and any(name in p for p in plain(here)))
        click(w, lambda: plain(host) or through_tor(host))
        check(f"a {'small window' if what == 'window' else 'link with a name in it'}: opened with encryption", 443 in through_tor(host), through_tor(host))
        check("and not without", not plain(host) and 80 not in through_tor(host), plain(host))

    plainly = lambda host, name: [p for p in plain(host) if name in p]
    host, name = new() + ".example", new()
    page = f"http://{here}/with/frame/{host}/{name}"
    w.tab(page)
    until(lambda: name in stored or plainly(host, name) or page not in urls(w) and through_tor(host))
    left_it = until(lambda: page not in urls(w), 3)  # (it would only leave a moment after the page has loaded)
    check("a frame without encryption doesn't take the tab away", name in stored and not left_it, urls(w))
    check("and isn't loaded", not plain(host), plain(host))

    for what, address in (("a site", "http://{}/{}"), ("an address with a name in it", "http://localhost:x@{}/{}"), ("one on another port", "http://{}:8080/{}"), ("one that another site leads on to", f"http://{here}/leads/{{}}/{{}}")):
        host, name = new() + ".example", new()
        w.tab(address.format(host, name))
        # (there is no encryption either, in this test: it is enough that it was tried)
        check(f"{what}: opened with encryption", until(lambda: plain(host) or {443, 8080}.intersection(through_tor(host)), 20) and until(lambda: any(u.startswith("https://") and name in u for u in urls(w)), 20), (through_tor(host), urls(w)))
        check("and not without", not plain(host), plain(host))
    w.close()
    normal.close()
    quiet()


def harms_nothing():
    """The page Settings, and all else that can be changed or cleared, in a private window: the history, tabs
    and settings of the other windows stay as they are."""
    def files():
        return {f: open(f"{DATA}/{f}", "rb").read() for f in os.listdir(DATA) if f.endswith(".json")}
    name = new()
    normal = Window(f"{W}/{name}")
    until(lambda: name in stored, 90)
    normal.api("/api/dim/set?on=1&strength=20")
    normal.close()
    quiet()
    open(DATA + "/imported-history.json", "w").write(json.dumps([{"title": "Imported", "url": "https://old.test/", "ts": 5}]))
    before = files()
    check("there are a history, tabs and settings", name.encode() in before.get("history.json", b"") and "tabs.json" in before and "settings.json" in before, list(before))
    differ = lambda: [f for f in before.keys() | files().keys() if before.get(f) != files().get(f)]

    w = Window("--private-window")
    until(lambda: w.api("/api/tabs").get("tabs"))
    w.api("/api/tabs/new?url=" + quote("wolf://localhost/settings", safe=""))
    check("the page Settings opens in a private window", until(lambda: any("settings" in t["title"].lower() for t in w.api("/api/tabs").get("tabs") or [])), w.api("/api/tabs"))
    until(differ, 5)  # (it asks for all settings when it has loaded)
    check("and changes no file", not differ(), differ())
    for path in ("/api/tabs/setting", "/api/tabs/setting/set?remember=0", "/api/history/clear", "/api/dim/set?on=0", "/api/theme/set?to=dark", "/api/popups/set?on=0"):
        w.api(path)
        check(f"{path} neither", not differ(), differ())
    for path in ("/api/import/run?id=none", "/api/update/apply", "/api/start-menu/set?on=0", "/api/default-browser/set"):
        check(f"{path} is not for a private window", "normal window" in (w.api(path).get("error") or ""))
    w.close()
    quiet()
    check("nor does closing it", not differ(), differ())

    normal = Window()
    check("the next normal window still has the history", until(lambda: name in json.dumps(normal.api("/api/history"))), normal.api("/api/history"))
    kept = lambda: [f for f in ("history.json", "tabs.json") if os.path.exists(f"{DATA}/{f}")]
    normal.api("/api/tabs/setting/set?remember=0")
    check("switched off in a normal window, history and tabs are deleted", not kept(), kept())
    normal.api("/api/tabs/setting/set?remember=1")
    normal.close()
    quiet()
    shutil.rmtree(DATA + "/webview", ignore_errors=True)
    for f in files():
        os.remove(f"{DATA}/{f}")


def told_to_all(name):
    """The programs with this on their command line, which every user of the computer can read."""
    out = []
    for p in filter(str.isdigit, os.listdir("/proc")):
        try:
            if name.encode() in (c := open(f"/proc/{p}/cmdline", "rb").read()):
                out.append(c)
        except OSError:
            pass
    return out


def addresses():
    normal = Window()
    until(lambda: normal.api("/api/tabs").get("tabs"))
    for tor, host in ((0, f"127.0.0.1:{SITE}"), (1, new() + ".onion")):
        what, name = "Tor" if tor else "private", new()
        w = normal.private(f"http://{host}/{name}?token={name}", tor=tor)
        check(f"a {what} window opens its address", until(lambda: name in stored or asked(f"token={name}"), 90), w.api("/api/tabs"))
        check("which is on no command line", not told_to_all(name), told_to_all(name))
        inherited = [c for p, c in ours().items() if p != w.pid and name.encode() in open(f"/proc/{p}/environ", "rb").read()]
        check("and not passed on to other programs", not inherited, inherited)
        again = new()
        two = w.private(f"http://{host}/{again}", tor=tor)
        check("nor is that of one opened from it", until(lambda: again in stored, 90) and not told_to_all(again) and not told_to_all(name), told_to_all(again))
        two.close()
        w.close()
    name, before = new(), set(ours())
    typed = subprocess.run([BIN, "--private-window", f"{W}/{name}"], env=base, timeout=90, capture_output=True)
    check("typed by hand while LiteWolf runs, --private-window ADDRESS opens it", typed.returncode == 0 and until(lambda: name in stored, 90), typed)
    check("and then it is on no command line", not told_to_all(name), told_to_all(name))
    w = Window(pid=next(p for p, c in ours().items() if p not in before and c.startswith(BIN + " --private ")))
    w.close()
    # (a version that is still running after an update has the address there)
    name = new()
    w = Window("--private", str(PORT), f"{W}/{name}")
    check("the way older versions say it still works", until(lambda: name in stored, 90), w.api("/api/tabs"))
    w.close()
    normal.close()
    quiet()


def https():
    """The list of sites that want encryption has no names of sites that private windows went to. It is for
    names only, and only of sites with a good certificate: so the window runs where this test's own authority
    is trusted and the name leads here."""
    host = new() + ".example"
    make = lambda *a: subprocess.run(["openssl", *a], check=True, capture_output=True, cwd=T)
    make("req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", "ca.key", "-out", "ca.crt", "-days", "2", "-subj", "/CN=wolflite test", "-addext", "keyUsage=critical,keyCertSign")
    make("req", "-newkey", "rsa:2048", "-nodes", "-keyout", "site.key", "-out", "site.csr", "-subj", "/CN=site")
    open(T + "/ext", "w").write(f"subjectAltName=DNS:{host}\nextendedKeyUsage=serverAuth\n")
    make("x509", "-req", "-in", "site.csr", "-CA", "ca.crt", "-CAkey", "ca.key", "-CAcreateserial", "-days", "2", "-extfile", "ext", "-out", "site.crt")
    open(T + "/hosts", "w").write(f"127.0.0.1 localhost {host}\n")
    trust = "/etc/ssl/certs/ca-certificates.crt"
    inside = ["unshare", *([] if os.getuid() == 0 else ["-r"]), "-m", "sh", "-c", f'mount --bind {T}/ca.crt {trust} && mount --bind {T}/hosts /etc/hosts && exec "$@"', "sh"]
    if subprocess.run([*inside, "true"], capture_output=True).returncode:
        print("SKIP: https (this user can't have a certificate of its own trusted here)")
        return
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain(T + "/site.crt", T + "/site.key")
    address = f"https://{host}:{site(tls)}"
    for what, args in (("a window that isn't private", []), ("a private window", ["--private-window"])):
        name = new()
        w = Window(*args, f"{address}/{name}", program=(*inside, BIN))
        check(f"https in {what}: the page loads", until(lambda: name in stored, 90))
        if not args:
            check("the site is on the list, so this test can see it", until(lambda: hsts(host)))
        w.close()
        quiet()
        if not args:  # (as if it had never been there)
            shutil.rmtree(HOME)
            shutil.rmtree(DATA + "/webview", ignore_errors=True)
            for f in ("history.json", "tabs.json"):
                if os.path.exists(f"{DATA}/{f}"):
                    os.remove(f"{DATA}/{f}")
            os.mkdir(HOME)
    check("a private window doesn't put it on the list", not hsts(host), hsts(host))
    check("nothing of it is left", not left(host) and not left(name), left(host) + left(name))


def hsts(host): return [f for f in left(host) if "hsts" in f]


try:
    print("-- one after the other")
    other, name = new(), new()
    normal = Window(f"{W}/{other}")
    check("a page loads in a window that isn't private", until(lambda: other in stored, 90))
    check("it is on disk, so this test can see such things", cached(other, 60) and until(lambda: [f for f in left(other) if "cookies" in f]))
    one = normal.private(f"{W}/{other}")
    check("the same page in a private window: the site is asked again", until(lambda: len(asked(other)) == 2), asked(other))
    check("and is told nothing", asked(other)[1:] == [""], asked(other))
    one.tab(f"{W}/{name}")
    check("another page loads in it", until(lambda: name in stored, 90))
    check("tabs of a private window share their cookies", asked(name) == [f"seen={other}"], asked(name))
    folder = folder_of(one)
    check("its folder is for this user only", len(folder) == 1 and os.stat(folder[0]).st_mode & 0o777 == 0o700, folder)
    two = normal.private(f"{W}/{name}")
    check("the page in a second private window: the site is asked again", until(lambda: len(asked(name)) == 2), asked(name))
    check("and is told nothing", asked(name)[1:] == [""], asked(name))
    cached(name)
    one.close()
    three = normal.private(f"{W}/{name}")
    check("in one that opens after the first has closed: asked again", until(lambda: len(asked(name)) == 3), asked(name))
    check("and told nothing", asked(name)[2:] == [""], asked(name))
    two.close()
    three.close()
    normal.tab(f"{W}/{name}")
    check("in the window that isn't private: asked again", until(lambda: len(asked(name)) == 4), asked(name))
    check("and told only what that one knows", asked(name)[3:] == [f"seen={other}"], asked(name))
    normal.close()
    quiet()

    for runtime, where in ((RUN, RUN), (None, "/dev/shm")):
        print("-- closed" + ("" if runtime else ", without a runtime folder"))
        name = new()
        w = Window("--private-window", f"{W}/{name}", XDG_RUNTIME_DIR=runtime)
        check("the page loads", until(lambda: name in stored, 90))
        cached(name)
        check("its folder is in memory", [os.path.dirname(f) for f in folder_of(w)] == [where], folder_of(w))
        w.close()
        quiet()
        check("nothing of the page is left", not left(name), left(name))
        check("its folder is gone", not folder_of(w), folder_of(w))

        print("-- killed" + ("" if runtime else ", without a runtime folder"))
        name = new()
        w = Window("--private-window", f"{W}/{name}", XDG_RUNTIME_DIR=runtime)
        check("the page loads", until(lambda: name in stored, 90))
        cached(name)
        w.kill()
        quiet()
        check("nothing of the page is left even then", not left(name), left(name))
        old = f"{where}/wolflite-private-{w.pid}"
        os.makedirs(old, exist_ok=True)
        open(old + "/cookies", "w").write(name)  # (as an older version did it)
        runs = Window("--private-window", XDG_RUNTIME_DIR=runtime)
        check("the next private window deletes its folder", until(lambda: not os.path.exists(old)), folders())
        os.makedirs(old, exist_ok=True)
        # (one that was opened from it, so that the next start is a normal one)
        w = Window(XDG_RUNTIME_DIR=runtime)
        check("the next normal start, too", until(lambda: not os.path.exists(old)), folders())
        check("and leaves the one of a window that runs", len(folder_of(runs)) == 1, folders())
        for x in (w, runs):
            x.close()
        quiet()
        check("nothing is left", not left(name) and not folder_of(runs), left(name) + folders())

    print("-- through Tor")
    name, address = new(), new() + ".onion"
    normal = Window()
    until(lambda: normal.api("/api/tabs").get("tabs"))
    for n in (1, 2):
        w = normal.private(f"http://{address}/{name}", tor=1)
        check(f"window {n}: the site is asked, and told nothing", until(lambda: len(asked(name)) == n, 90) and asked(name)[-1] == "", (asked(name), w.api("/api/tor"), w.api("/api/tabs")))
        cached(name)
        w.close()
    normal.close()
    quiet()
    check("nothing of the page is left", not left(name) and not left(address), left(name) + left(address))

    print("-- only through Tor")
    only_through_tor()

    print("-- after an update")
    name = new()
    normal = Window()
    until(lambda: normal.api("/api/tabs").get("tabs"))
    w = normal.private(f"{W}/{name}")
    check("the page loads", until(lambda: name in stored, 90))
    os.rename(BIN, BIN + ".old")
    shutil.copy2(sys.argv[1], BIN)
    os.remove(BIN + ".old")
    more = w.private(f"{W}/{name}-2")
    if check("another private window opens from it", bool(more)):
        check("with its page", until(lambda: name + "-2" in stored, 90))
        more.close()
    w.close()
    check("its folder is gone", until(lambda: not folder_of(w)), folder_of(w))
    check("nothing of the page is left", not left(name), left(name))
    w = normal.private(f"{W}/{name}-3")
    if check("one opens from the window that isn't private", bool(w)):
        w.close()
    os.remove(BIN)
    normal.api("/api/window/private?tor=0&url=")
    seen = lambda: subprocess.run(["xdotool", "search", "--onlyvisible", "--name", "^No private window$"], capture_output=True, text=True).stdout.split()
    check("without the program LiteWolf says that none can open", until(seen))
    check("and goes on", normal.api("/api/tabs").get("tabs"))
    normal.close()
    shutil.copy2(sys.argv[1], BIN)
    quiet()

    print("-- harms nothing")
    harms_nothing()

    print("-- the address to open")
    addresses()

    print("-- https")
    https()
except Exception as e:
    check("the test ran to its end", False, repr(e))
finally:
    for p in ours():
        try:
            os.kill(p, signal.SIGKILL)
        except OSError:
            pass
    until(lambda: not ours())
    if fails:
        print(open(T + "/log").read()[-3000:])
    for p in used:
        shutil.rmtree(f"/dev/shm/wolflite-private-{p}", ignore_errors=True)
    shutil.rmtree(T, ignore_errors=True)

print(f"PRIVATE TEST FAILED ({fails})" if fails else "PRIVATE TEST OK")
sys.exit(bool(fails))
