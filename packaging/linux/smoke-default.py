#!/usr/bin/env python3
"""Headless test of the button "Make LiteWolf my default browser" in Settings (wolf-shell/src/
default_browser.rs): what the page says, what is written, and that links then open in LiteWolf.

Run under `xvfb-run -a -s "-screen 0 1440x900x24" dbus-run-session --`, like smoke.sh:
    smoke-default.py <path-to-wolf-shell> [<folder for screenshots>]
Needs gio (libglib2.0-bin) and ImageMagick. The home folder, and so what is the default browser, is a
throwaway one."""
import configparser, json, os, shutil, socket, subprocess, sys, tempfile, time
from urllib.request import ProxyHandler, build_opener

BIN, SHOTS = os.path.abspath(sys.argv[1]), sys.argv[2] if len(sys.argv) > 2 else None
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


D = tempfile.mkdtemp(prefix="wl-default-")
CONFIG, APPS = D + "/home/.config", D + "/home/.local/share/applications"
for p in ("run", "data", "scripts", "bin", "home/.config", "home/.local/share/applications"):
    os.makedirs(f"{D}/{p}", 0o700)
KINDS = ["x-scheme-handler/http", "x-scheme-handler/https", "text/html"]


def write(path, text, mode=0o644):
    with open(path, "w") as f:
        f.write(text)
    os.chmod(path, mode)


def entry(name, program):
    write(f"{APPS}/{name}.desktop", f"[Desktop Entry]\nType=Application\nName={name}\nExec={program} %u\nMimeType={';'.join(KINDS)};\n")


def mimeapps(app, name="mimeapps.list"):
    write(f"{CONFIG}/{name}", "[Default Applications]\ntext/plain=editor.desktop\n" + "".join(f"{k}={app}.desktop\n" for k in KINDS) + "\n[Added Associations]\nimage/png=viewer.desktop;\n")


def written():
    c = configparser.RawConfigParser(delimiters="=", strict=False)
    c.read(CONFIG + "/mimeapps.list")
    return {s: {k: v.rstrip(";") for k, v in c[s].items()} for s in c.sections()}


class LiteWolf:
    def __init__(self, desktop="X-Cinnamon"):
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            self.port = s.getsockname()[1]
        self.env = {k: v for k, v in os.environ.items() if k not in ("WOLFLITE_HIDDEN", "WOLFLITE_PORT", "XDG_CONFIG_DIRS")}
        self.env |= {"HOME": D + "/home", "XDG_CONFIG_HOME": CONFIG, "XDG_DATA_HOME": D + "/home/.local/share", "XDG_RUNTIME_DIR": D + "/run", "XDG_CURRENT_DESKTOP": desktop, "PATH": D + "/bin:" + os.environ["PATH"],
                     "WOLFLITE_DATA_DIR": D + "/data", "WOLFLITE_TEST_HTTP": str(self.port), "WOLFLITE_TEST_SCRIPT": D + "/scripts", "WEBKIT_DISABLE_SANDBOX_THISISSAFE": "1",
                     "WEBKIT_DISABLE_DMABUF_RENDERER": "1", "LIBGL_ALWAYS_SOFTWARE": "1", "GDK_BACKEND": "x11", "NO_AT_BRIDGE": "1"}
        self.n, self.log = 0, open(D + "/log", "w")
        self.app = subprocess.Popen([BIN], env=self.env, stdout=self.log, stderr=subprocess.STDOUT)
        if not until(lambda: self.api("/api/tabs").get("tabs"), 60):
            raise SystemExit("LiteWolf does not start:\n" + open(D + "/log").read())
        self.api("/api/tabs/new?url=wolf://localhost/settings")

    def api(self, path):
        try:
            return json.load(direct.open(f"http://127.0.0.1:{self.port}{path}", timeout=15))
        except (OSError, ValueError):
            return {}

    def script(self, js):
        self.n += 1
        f = f"{D}/scripts/{self.n}"
        write(f + ".new", js)
        os.rename(f + ".new", f + ".tab")
        until(lambda: os.path.exists(f + ".answer"), 5)
        return open(f + ".answer").read() if os.path.exists(f + ".answer") else ""

    def row(self):
        """What the row in Settings says, and its button."""
        said = self.script("const t = id => document.getElementById(id); return t('def-title') && !t('def-meta').textContent.startsWith('Checking') ? [t('def-title').textContent, t('def-meta').textContent, t('def-make').hidden ? '' : t('def-make').textContent].join('|') : ''")
        return said if "|" in said else ""

    def says(self, what, *parts, button):
        fits = lambda r: all(p in r for p in parts) and r.endswith("|" + ("Make LiteWolf my default browser" if button else ""))
        check(what, until(lambda: fits(self.row())), self.row())

    def opened_again(self):
        self.script("location.reload()")
        time.sleep(1)

    def click(self): self.script("document.getElementById('def-make').click()")
    def has(self, url): return until(lambda: any(t["url"] == url for t in self.api("/api/tabs").get("tabs", [])), 20)

    def shot(self, name):
        if SHOTS:
            os.makedirs(SHOTS, exist_ok=True)
            for theme in ("light", "dark"):
                self.api("/api/theme/set?to=" + theme)
                time.sleep(1)
                subprocess.run(["import", "-window", "root", f"{SHOTS}/{name}-{theme}.png"], check=False)

    def end(self):
        self.api("/api/window/close")
        try:
            self.app.wait(15)
        except subprocess.TimeoutExpired:
            self.app.kill()
            self.app.wait()


NOT, IS = "LiteWolf is not your default browser", "LiteWolf is your default browser"
write(D + "/bin/other-browser", "#!/bin/sh\n", 0o755)
entry("other", D + "/bin/other-browser")
mimeapps("other")
before = written()

w = LiteWolf()
w.says("not installed: it says what to do", NOT, "has to be installed", button=False)
w.shot("not-installed")
check("nothing is written unasked", written() == before, written())

entry("litewolf", BIN)
w.opened_again()
w.says("another browser is the default", NOT, button=True)
w.shot("not-default")
check("still nothing is written", written() == before, written())
w.click()
w.says("the button makes LiteWolf the default", IS, button=False)
w.shot("default")
now = written()
want = {k: "litewolf.desktop" for k in KINDS}
check("the three kinds are LiteWolf's, and other defaults stay", now["Default Applications"] == {"text/plain": "editor.desktop"} | want, now)
# (GIO also lists it among the programs that can open them.)
added = now.get("Added Associations", {})
check("so do other associations", added.get("image/png") == "viewer.desktop" and set(added) <= {"image/png", *KINDS} and set(now) == set(before), now)
check("no other file was written", not [f for f in os.listdir(CONFIG) if f.endswith("mimeapps.list") and f != "mimeapps.list"], os.listdir(CONFIG))
w.opened_again()
w.says("it is read again when the page opens", IS, button=False)

# As another program opens a link, and as a file manager opens a page.
page = D + "/home/my page.html"
write(page, "<!doctype html><title>A page of mine</title>hello")
for what, url in [("http://127.0.0.1:9/a?b=c", "http://127.0.0.1:9/a?b=c"), (page, "file://" + page.replace(" ", "%20"))]:
    subprocess.run(["gio", "open", what], env=w.env, timeout=30)
    check(f"{url.split(':')[0]}: opens in a tab of the LiteWolf that runs", w.has(url), w.api("/api/tabs"))
check("the page that is a file is shown", until(lambda: any(t["title"] == "A page of mine" for t in w.api("/api/tabs").get("tabs", []))), w.api("/api/tabs"))
n = len(w.api("/api/tabs")["tabs"])
w.api("/api/tabs/new?url=file:///etc/x.html")
check("only what it is started with may be a file", len(w.api("/api/tabs")["tabs"]) == n)
w.api("/api/tabs/new?url=wolf://localhost/settings")

# Chosen while LiteWolf was called WolfLite
mimeapps("wolflite")
os.symlink(BIN, D + "/bin/wolf-shell")
for program, text, button in [(D + "/bin/wolf-shell", IS, False), (D + "/bin/other-browser", NOT, True)]:
    entry("wolflite", program)
    time.sleep(1)
    w.opened_again()
    w.says(f"the old entry, which starts {os.path.basename(program)}", text, button=button)

# A list for this desktop alone goes before the one that is written
mimeapps("other", "x-cinnamon-mimeapps.list")
time.sleep(1)
w.opened_again()
w.click()
w.says("it says so if it did not take", NOT, "did not accept it", "Default Apps", button=True)
w.shot("refused")
w.end()

# KDE has a setting of its own (with a pretended kreadconfig and kwriteconfig)
write(D + "/kde", "other.desktop\n")
write(D + "/bin/kreadconfig6", f"#!/bin/sh\ncat {D}/kde\n", 0o755)
write(D + "/bin/kwriteconfig6", f'#!/bin/sh\n[ "$*" = "--file kdeglobals --group General --key BrowserApplication litewolf.desktop" ] && echo litewolf.desktop > {D}/kde\n', 0o755)
mimeapps("litewolf")
w = LiteWolf("KDE")
w.says("KDE's own setting names another browser", NOT, button=True)
w.click()
w.says("the button changes that too", IS, button=False)
w.end()

shutil.rmtree(D, ignore_errors=True)
print("SMOKE TEST " + (f"FAILED ({fails})" if fails else "OK"))
sys.exit(bool(fails))
