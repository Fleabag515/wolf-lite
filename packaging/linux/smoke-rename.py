#!/usr/bin/env python3
"""Headless test of the update from WolfLite, as LiteWolf was called up to 0.4.3: the package
takes the place of the old one, and the data arrives (rust/wl-demo/src/place.rs).

As root, on a computer that is thrown away, under `xvfb-run -a dbus-run-session --`:
    smoke-rename.py <wolflite .deb of 0.4.3> <litewolf .deb>
Needs xdotool. Installs and removes both packages."""
import glob, http.server, json, os, shutil, signal, subprocess, sys, tempfile, threading, time
from urllib.parse import quote
from urllib.request import ProxyHandler, build_opener

OLD, NEW = map(os.path.abspath, sys.argv[1:3])
direct = build_opener(ProxyHandler({}))
T = tempfile.mkdtemp(prefix="wl-rename-")
SHARE = T + "/share"
fails, started = 0, []


def check(what, ok, more=""):
    global fails
    fails += not ok
    print(("PASS: " if ok else "FAIL: ") + what + ("" if ok or more == "" else f"  ({more})"), flush=True)


def until(f, seconds=40):
    end = time.time() + seconds
    while not (r := f()) and time.time() < end:
        time.sleep(0.1)
    return r


class Site(http.server.BaseHTTPRequestHandler):
    """A website that knows you by a cookie once you were there."""
    seen = []

    def log_message(self, *a): pass

    def do_GET(self):
        Site.seen.append((self.path, self.headers.get("Cookie") or ""))
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        if self.path == "/login":
            self.send_header("Set-Cookie", "login=fleet-wolf; Max-Age=864000; Path=/")
        self.end_headers()
        self.wfile.write(b"<title>The site</title>Hello")


web = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site)
threading.Thread(target=web.serve_forever, daemon=True).start()
SITE = f"http://localhost:{web.server_port}"
asked = lambda path: [c for p, c in Site.seen if p == path]


def start(*args, by="/usr/bin/wolf-shell", port=None, data=None):
    """As a person does it; or, with `port`, so that it can be looked at."""
    env = {k: v for k, v in os.environ.items() if not k.startswith("WOLFLITE_")}
    env |= {"HOME": T, "XDG_DATA_HOME": SHARE, "XDG_CACHE_HOME": T + "/cache", "XDG_RUNTIME_DIR": T + "/run", "WEBKIT_DISABLE_SANDBOX_THISISSAFE": "1",
            "WEBKIT_DISABLE_DMABUF_RENDERER": "1", "LIBGL_ALWAYS_SOFTWARE": "1", "GDK_BACKEND": "x11", "no_proxy": "localhost,127.0.0.1"}
    if port:
        env |= {"WOLFLITE_TEST_HTTP": str(port), "WOLFLITE_DATA_DIR": data, "XDG_DATA_HOME": T + "/elsewhere"}
    p = subprocess.Popen([by, *args], env=env, stdout=open(T + "/log", "a"), stderr=subprocess.STDOUT)
    started.append(p)
    return p


def api(port, path):
    try:
        return json.load(direct.open(f"http://127.0.0.1:{port}{path}", timeout=20))
    except Exception:
        return {}


def end(p):
    p.send_signal(signal.SIGTERM)
    p.wait(30)


def window(name): return subprocess.run(["xdotool", "search", "--onlyvisible", "--name", name], capture_output=True, text=True).stdout.split()


def look(what, port, data):
    """What is in this data folder, as LiteWolf shows it."""
    p = start(port=port, data=data)
    check(f"{what}: it starts", until(lambda: api(port, "/api/tabs").get("tabs"), 60))
    marks = [b["title"] for b in api(port, "/api/bookmarks").get("bookmarks", [])]
    check(f"{what}: the bookmark is there", marks == ["Kept"], marks)
    past = json.dumps(api(port, "/api/history")) + open(data + "/history.json").read()
    check(f"{what}: the history is there", SITE + "/login" in past, past[:300])
    check(f"{what}: the setting is as it was", api(port, "/api/settings").get("theme", json.load(open(data + "/settings.json")).get("theme")) == "dark")
    api(port, "/api/tabs/new?url=" + quote(SITE + "/again", safe=""))
    check(f"{what}: the site still knows you", until(lambda: asked("/again")) and "login=fleet-wolf" in asked("/again")[0], asked("/again"))
    api(port, "/api/window/close")
    p.wait(30)


def install(deb):
    return subprocess.run(["apt-get", "install", "-y", "--allow-downgrades", deb], capture_output=True, text=True, env=os.environ | {"DEBIAN_FRONTEND": "noninteractive"})


def packages():
    out = subprocess.run(["dpkg-query", "-W", "-f=${Package} ${db:Status-Abbrev}\n", "wolflite-shell", "litewolf"], capture_output=True, text=True).stdout
    return [l.split()[0] for l in out.splitlines() if l.split()[1] == "ii"]


try:
    os.makedirs(T + "/run", 0o700)
    os.mkdir(SHARE)
    done = install(OLD)
    check("0.4.3 is installed", packages() == ["wolflite-shell"], done.stdout + done.stderr)

    # Its data. (A program that is looked at has to have another folder than the usual one.)
    first = T + "/first"
    p = start(port=18431, data=first)
    until(lambda: api(18431, "/api/tabs").get("tabs"), 60)
    api(18431, "/api/bookmarks/add?title=Kept&url=" + quote("https://kept.invalid/", safe=""))
    # (0.4.3 itself doesn't always load a tab that is opened right after its start: once more then.)
    for _ in range(5):
        api(18431, "/api/tabs/new?url=" + quote(SITE + "/login", safe=""))
        if until(lambda: asked("/login"), 12):
            break
    known = until(lambda: os.path.exists(first + "/webview/cookies") and "fleet-wolf" in open(first + "/webview/cookies").read())
    time.sleep(1)
    api(18431, "/api/window/close")
    p.wait(30)
    check("0.4.3 has a history and a login to carry over", known and os.path.exists(first + "/history.json") and "/login" in open(first + "/history.json").read(), Site.seen)
    settings = json.load(open(first + "/settings.json")) if os.path.exists(first + "/settings.json") else {}
    json.dump(settings | {"theme": "dark"}, open(first + "/settings.json", "w"))
    os.rename(first, SHARE + "/wolflite")

    # It is open while the package is replaced, as its own updater and apt do it.
    old = start()
    check("0.4.3 is open", until(lambda: window("WolfLite")))
    done = install(NEW)
    check("apt takes the new package in its place", done.returncode == 0 and packages() == ["litewolf"], done.stdout + done.stderr)
    check("the command, its old name, the menu entries and the icon are there", all(map(os.path.exists, ["/usr/bin/litewolf", "/usr/bin/wolf-shell", "/usr/share/applications/litewolf.desktop",
          "/usr/share/applications/wolflite.desktop", "/usr/share/icons/hicolor/scalable/apps/litewolf.svg"])) and not os.path.exists("/usr/share/icons/hicolor/scalable/apps/wolflite.svg"))
    second = start(SITE + "/handed-over")
    check("a start while the old one is open is taken over by that one", until(lambda: asked("/handed-over")) and until(lambda: second.poll() is not None) and second.poll() == 0)
    check("and its folder stays as it is", os.path.isdir(SHARE + "/wolflite") and not os.path.islink(SHARE + "/wolflite") and not os.path.exists(SHARE + "/litewolf"))

    # What the updater of 0.4.3 does then: it starts the program by the old name, and ends.
    new = start("--after-update")
    time.sleep(3)
    check("after an update the new one waits for the old one", not os.path.exists(SHARE + "/litewolf") and not window("LiteWolf"))
    end(old)
    check("once that has ended, the new one opens", until(lambda: window("LiteWolf")))
    moved = os.path.isdir(SHARE + "/litewolf") and not os.path.islink(SHARE + "/litewolf") and os.path.islink(SHARE + "/wolflite")
    check("the folder has the new name, and the old name leads there", moved, os.listdir(SHARE))
    check("it has what was in it", all(os.path.exists(f"{SHARE}/litewolf/{f}") for f in ["bookmarks.json", "settings.json", "history.json", "webview/cookies"]))
    wm = subprocess.run(["xdotool", "search", "--onlyvisible", "--classname", "^wolf-shell$"], capture_output=True, text=True).stdout.split()
    check("its windows belong to the menu entry", wm and "StartupWMClass=wolf-shell\n" in open("/usr/share/applications/litewolf.desktop").read())
    check("the web engine's own folder keeps its name", not glob.glob(SHARE + "/litewolf/hsts*") and "WebKitCache" in " ".join(os.listdir(T + "/cache/wolf-shell")), os.listdir(T + "/cache"))
    again = start(SITE + "/handed-over-again", by="/usr/bin/litewolf")
    check("a second start by the new name finds the first", until(lambda: asked("/handed-over-again")) and until(lambda: again.poll() is not None) and again.poll() == 0)
    end(new)
    look("after the update", 18432, SHARE + "/litewolf")
    Site.seen.clear()
    look("by the old name, as an older version finds it", 18433, SHARE + "/wolflite")

    subprocess.run(["apt-get", "purge", "-y", "litewolf"], capture_output=True)
    check("removing it leaves your data alone", packages() == [] and not os.path.lexists("/usr/bin/wolf-shell") and os.path.exists(SHARE + "/litewolf/bookmarks.json"))
finally:
    for p in started:
        if p.poll() is None:
            p.kill()
            p.wait()
    subprocess.run(["apt-get", "purge", "-y", "litewolf", "wolflite-shell"], capture_output=True)
    if fails:
        print(open(T + "/log").read()[-3000:])
    shutil.rmtree(T, ignore_errors=True)
print("SMOKE OK" if not fails else f"{fails} FAILED")
sys.exit(bool(fails))
