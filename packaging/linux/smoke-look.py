#!/usr/bin/env python3
"""Headless test of light and dark (wolf-shell/src/look_linux.rs): LiteWolf on "System" looks like the
desktop, whichever way that says so, and BriteWolf and NiteWolf are always light and always dark.

    xvfb-run -a -s "-screen 0 1440x900x24" smoke-look.py <path-to-wolf-shell> [<folder for screenshots>]
Needs dbus-daemon, glib-compile-schemas and ImageMagick. Brings its own bus for each case, a pretended portal, a website
and a home folder."""
import http.server, json, os, shutil, socket, struct, subprocess, sys, tempfile, threading, time
from urllib.request import ProxyHandler, build_opener

BIN, SHOTS = sys.argv[1], sys.argv[2] if len(sys.argv) > 2 else None
direct = build_opener(ProxyHandler({}))
fails = 0


def check(what, ok, more=""):
    global fails
    fails += not ok
    print(("PASS: " if ok else "FAIL: ") + what + ("" if ok else f"  ({more})"), flush=True)


def until(f, seconds=10):
    end = time.time() + seconds
    while not (r := f()) and time.time() < end:
        time.sleep(0.1)
    return r


# ---------------------------------------------------------------- a website with two looks
told = []


class Site(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass

    def do_GET(self):
        if self.path.startswith("/is/"):
            told.append(self.path[4:])
        out = b"""<!doctype html><title>two looks</title><style>@media (prefers-color-scheme: dark) { body { background: #000 } }</style>
<script>const m = matchMedia('(prefers-color-scheme: dark)'), say = () => fetch('/is/' + (m.matches ? 'dark' : 'light')); m.onchange = say; say()</script>"""
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.send_header("Content-Length", str(len(out)))
        self.end_headers()
        self.wfile.write(out)


server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site)
threading.Thread(target=server.serve_forever, daemon=True).start()


# ---------------------------------------------------------------- the pretended portal
def pad(b, n): return b + b"\0" * (-len(b) % n)
def string(s): return struct.pack("<I", len(s)) + s.encode() + b"\0"


class Portal:
    """Just enough of D-Bus: takes the portal's name, answers Read, sends SettingChanged."""
    NAME, PATH, SETTINGS = "org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop", "org.freedesktop.portal.Settings"

    def __init__(self, address, look):
        self.look, self.serial, self.asked = look, 0, 0
        self.s = socket.socket(socket.AF_UNIX)
        self.s.connect(address.split("path=")[1].split(",")[0])
        self.s.sendall(b"\0AUTH EXTERNAL " + str(os.getuid()).encode().hex().encode() + b"\r\n")
        assert self.s.recv(200).startswith(b"OK")
        self.s.sendall(b"BEGIN\r\n")
        bus = {1: "/org/freedesktop/DBus", 2: "org.freedesktop.DBus", 6: "org.freedesktop.DBus"}
        self.send(1, bus | {3: "Hello"})
        self.send(1, bus | {3: "RequestName"}, "su", pad(string(self.NAME), 4) + struct.pack("<I", 0))
        threading.Thread(target=self.listen, daemon=True).start()
        until(lambda: self.replies >= 2)

    replies = 0

    def send(self, kind, fields, sig="", body=b""):
        self.serial += 1
        out = b""
        for code, v in fields.items():
            out = pad(out, 8) + bytes([code])
            out = pad(out + b"\1u\0", 4) + struct.pack("<I", v) if code == 5 else pad(out + (b"\1o\0" if code == 1 else b"\1s\0"), 4) + string(v)
        if sig:
            out = pad(out, 8) + b"\x08\1g\0" + bytes([len(sig)]) + sig.encode() + b"\0"
        self.s.sendall(pad(struct.pack("<cBBBIII", b"l", kind, 0, 1, len(body), self.serial, len(out)) + out, 8) + body)

    def listen(self):
        f = self.s.makefile("rb")
        while len(head := f.read(16)) == 16:
            _, kind, _, _, size, serial, n = struct.unpack("<cBBBIII", head)
            raw, fields, i = f.read(n + -n % 8), {}, 0
            f.read(size)
            while i < n:
                i += -i % 8
                code, sig = raw[i], chr(raw[i + 2])
                i += 4
                if sig == "g":
                    i += raw[i] + 2
                elif sig == "u":
                    i += 4
                else:
                    long = struct.unpack_from("<I", raw, i)[0]
                    fields[code] = raw[i + 4:i + 4 + long].decode()
                    i += long + 5
            self.replies += kind == 2
            if kind == 1 and fields.get(3) == "Read" and fields.get(2) == self.SETTINGS:
                self.asked += 1
                self.send(2, {5: serial, 6: fields[7]}, "v", b"\1v\0\1u\0\0\0" + struct.pack("<I", self.look))
            elif kind == 1:
                self.send(3, {5: serial, 6: fields[7], 4: "org.freedesktop.DBus.Error.UnknownMethod"})

    def change(self, look):
        self.look = look
        body = pad(pad(string("org.freedesktop.appearance"), 4) + string("color-scheme") + b"\1u\0", 4) + struct.pack("<I", look)
        self.send(4, {1: self.PATH, 2: self.SETTINGS, 3: "SettingChanged"}, "ssv", body)


# ---------------------------------------------------------------- LiteWolf on a desktop of its own
class Desktop:
    def __init__(self, portal=None, scheme=None, theme=None, schemas=True, chosen=None):
        self.dir = d = tempfile.mkdtemp(prefix="wl-look-")
        for p in ("run", "data", "scripts/private", "home/.config/gtk-3.0", "home/.config/glib-2.0/settings"):
            os.makedirs(f"{d}/{p}", 0o700)
        if theme:
            open(d + "/home/.config/gtk-3.0/settings.ini", "w").write(f"[Settings]\ngtk-theme-name={theme}\n")
        if chosen:
            json.dump({"theme": chosen}, open(d + "/data/settings.json", "w"))
        if scheme:
            self.scheme(scheme)
        # A bus that starts no programs: a real portal would answer too.
        open(d + "/bus.conf", "w").write(f'<busconfig><type>session</type><listen>unix:path={d}/bus</listen><policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy></busconfig>')
        self.bus = subprocess.Popen(["dbus-daemon", "--nofork", "--config-file=" + d + "/bus.conf"], stderr=subprocess.DEVNULL)
        until(lambda: os.path.exists(d + "/bus"))
        address = f"unix:path={d}/bus"
        self.portal = None if portal is None else Portal(address, portal)
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            self.port = s.getsockname()[1]
        env = {k: v for k, v in os.environ.items() if k not in ("WOLFLITE_HIDDEN", "WOLFLITE_PORT", "GTK_THEME")}
        env |= {"DBUS_SESSION_BUS_ADDRESS": address, "GSETTINGS_BACKEND": "keyfile", "HOME": d + "/home", "XDG_CONFIG_HOME": d + "/home/.config", "XDG_RUNTIME_DIR": d + "/run",
                "WOLFLITE_DATA_DIR": d + "/data", "WOLFLITE_TEST_HTTP": str(self.port), "WOLFLITE_TEST_SCRIPT": d + "/scripts", "WEBKIT_DISABLE_SANDBOX_THISISSAFE": "1",
                "WEBKIT_DISABLE_DMABUF_RENDERER": "1", "LIBGL_ALWAYS_SOFTWARE": "1", "GDK_BACKEND": "x11", "NO_AT_BRIDGE": "1"}
        if not schemas:
            # (all but the one in question: WebKitGTK itself ends if there are none)
            to = d + "/nothing/glib-2.0/schemas"
            shutil.copytree("/usr/share/glib-2.0/schemas", to, ignore=shutil.ignore_patterns("gschemas.compiled", "org.gnome.desktop.interface.*"))
            subprocess.run(["glib-compile-schemas", to], check=True, stderr=subprocess.DEVNULL)
            env["XDG_DATA_DIRS"] = env["XDG_DATA_HOME"] = d + "/nothing"
        told.clear()
        self.n, self.log = 0, open(d + "/log", "w")
        self.app = subprocess.Popen([BIN], env=env, stdout=self.log, stderr=subprocess.STDOUT)
        if not until(lambda: self.api("/api/tabs").get("tabs"), 60):
            raise SystemExit("LiteWolf does not start:\n" + open(d + "/log").read())
        self.api(f"/api/tabs/new?url=http://127.0.0.1:{server.server_port}/")
        if not until(lambda: told, 30):
            print("the website was not loaded:", self.api("/api/tabs"), open(d + "/log").read()[-1500:])
        self.api("/api/tabs/new?url=wolf://localhost/settings")

    def scheme(self, to):
        open(self.dir + "/home/.config/glib-2.0/settings/keyfile", "w").write(f"[org/gnome/desktop/interface]\ncolor-scheme='{to}'\n")

    def api(self, path):
        try:
            return json.load(direct.open(f"http://127.0.0.1:{self.port}{path}", timeout=5))
        except (OSError, ValueError):
            return {}

    def script(self, where, js):
        self.n += 1
        folder, _, where = where.rpartition("/")
        f = f"{self.dir}/scripts/{folder}/{self.n}"
        open(f + ".new", "w").write(js)
        os.rename(f + ".new", f"{f}.{where}")
        until(lambda: os.path.exists(f + ".answer"), 5)
        return open(f + ".answer").read() if os.path.exists(f + ".answer") else ""

    def looks(self):
        js = "return matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light'"
        return [self.script("chrome", js), self.script("tab", "if (location.pathname !== '/settings') return 'not there'; " + js), told[-1] if told else ""]

    def is_(self, what, look):
        """The toolbar, LiteWolf's own page and the website."""
        own = until(lambda: all(look in l for l in self.looks()[:2]), 12)
        # (a page that isn't shown hears of it when it is shown again)
        site, settings = [t["id"] for t in self.api("/api/tabs")["tabs"]][-2:]
        self.api(f"/api/tabs/activate?id={site}")
        seen = until(lambda: self.looks()[2] == look, 8)
        check(f"{what}: {look}", own and seen, (own, self.looks()))
        self.api(f"/api/tabs/activate?id={settings}")
        until(lambda: "not there" not in self.looks()[1])

    def choose(self, name):
        return self.script("tab", f"const b = [...document.querySelectorAll('#theme button')].find(b => b.innerText.includes('{name}')); b.click(); return b.innerText")

    def shot(self, name):
        if SHOTS:
            os.makedirs(SHOTS, exist_ok=True)
            self.script("tab", "document.getElementById('theme').scrollIntoView({ block: 'center' })")
            time.sleep(1)
            subprocess.run(["import", "-window", "root", f"{SHOTS}/{name}.png"], check=False)

    def end(self):
        check("... and it still runs", self.app.poll() is None, self.app.returncode)
        self.api("/api/window/close")
        try:
            self.app.wait(15)
        except subprocess.TimeoutExpired:
            self.app.kill()
            self.app.wait()
        self.bus.kill()
        self.bus.wait()
        shutil.rmtree(self.dir, ignore_errors=True)


MINT = "Mint-Y-Dark-Purple"
d = Desktop(portal=1)
d.is_("the portal says dark", "dark")
check("the portal was asked", d.portal.asked > 0)
d.shot("settings-system-dark")
d.portal.change(2)
d.is_("it changes to light while LiteWolf runs", "light")
d.portal.change(1)
d.is_("... and back", "dark")
d.choose("BriteWolf")
d.is_("BriteWolf on a dark desktop", "light")
d.shot("settings-britewolf")
d.choose("System")
d.is_("System again", "dark")
d.choose("NiteWolf")
d.is_("NiteWolf", "dark")
d.shot("settings-nitewolf")
d.portal.change(2)
time.sleep(1)
d.is_("... stays when the desktop turns light", "dark")
d.choose("System")
d.is_("System on the desktop that is light now", "light")
d.api("/api/window/private")
private = lambda: d.script("private/chrome", "return matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light'")
check("a private window: light", until(lambda: "light" in private(), 40), private())
d.portal.change(1)
check("... and dark when the desktop is", until(lambda: "dark" in private()), private())
d.script("private/chrome", "api('/api/window/close')")
d.end()

d = Desktop(portal=2, theme=MINT)
d.is_("the portal says light, and the theme's name is dark", "light")
d.end()

d = Desktop(portal=0, scheme="prefer-dark")
d.is_("the portal has no preference, gsettings says dark", "dark")
d.scheme("prefer-light")
d.is_("gsettings changes to light", "light")
d.end()

d = Desktop(theme=MINT, schemas=False)
d.is_(f"no portal, no gsettings, the theme {MINT}", "dark")
d.choose("BriteWolf")
d.is_("BriteWolf there", "light")
d.choose("NiteWolf")
d.is_("NiteWolf there", "dark")
d.choose("System")
d.is_("System there", "dark")
d.end()

d = Desktop()
d.is_("nobody says anything", "light")
d.choose("NiteWolf")
d.is_("NiteWolf there", "dark")
d.choose("System")
d.is_("System there", "light")
d.end()

print("LOOK OK" if not fails else f"LOOK FAILED ({fails})")
sys.exit(bool(fails))
