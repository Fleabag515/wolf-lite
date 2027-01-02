#!/usr/bin/env python3
"""Headless test of the passwords in the real program: the vault's page, filling into websites, what
no website may get, the offer to save, and the import. All passwords in it are made up.

Run under `xvfb-run -a -s "-screen 0 1440x900x24" dbus-run-session --`, like smoke.sh:
    smoke-passwords.py <path-to-wolf-shell> <path-to-litewolf-vault> [<folder for screenshots>]
Needs xdotool and ImageMagick. Uses throwaway data folders; WOLFLITE_TEST_SCRIPT (see test_linux.rs)
does what you would do in the toolbar and in LiteWolf's own pages. Websites are only ever looked at
by their own scripts, which tell their server what they see."""
import base64, glob, http.server, json, os, shutil, socket, sqlite3, subprocess, sys, tempfile, threading, time
from urllib.parse import parse_qs, quote, urlsplit
from urllib.request import ProxyHandler, build_opener

BIN, SERVICE = os.path.abspath(sys.argv[1]), os.path.abspath(sys.argv[2])
SHOTS = os.path.abspath(sys.argv[3]) if len(sys.argv) > 3 and not sys.argv[3].startswith('-') else None
DARK = "--dark" in sys.argv  # (for pictures)
HERE = os.path.dirname(os.path.abspath(__file__))
MASTER = "four made up words"
SECRETS = ["Made-Up-One", "Made-Up-Typed", "Made-Up-Changed", "Made-Up-Steps", "Made-Up-App", "made-up-1", MASTER]
direct = build_opener(ProxyHandler({}))
fails = 0


def check(what, ok, more=""):
    global fails
    fails += not ok
    print(("PASS: " if ok else "FAIL: ") + what + ("" if ok or more == "" else f"  ({more})"), flush=True)
    return ok


def until(f, seconds=15):
    end = time.time() + seconds
    while not (r := f()) and time.time() < end:
        time.sleep(0.1)
    return r


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


# ---------------------------------------------------------------- the websites
told = []  # (path of the page, what it saw)

# Every page does what it can to see more than it should, and tells what it saw.
SPY = """<script>
  const tell = (what) => navigator.sendBeacon('/told', JSON.stringify({ page: location.pathname, ...what }));
  const seen = () => JSON.stringify([...document.querySelectorAll('input')].map((e) => e.value));
  let last = null;
  setInterval(() => { const now = seen(); if (now !== last) tell({ fields: JSON.parse(last = now) }); }, 20);
  addEventListener('input', (e) => tell({ event: e.target.name, fields: JSON.parse(seen()) }), true);
  setInterval(() => tell({ at: Object.fromEntries([...document.querySelectorAll('input')].map((e) => { const r = e.getBoundingClientRect(); return [e.name, [Math.round(r.x + r.width / 2), Math.round(r.y + r.height / 2)]]; })) }), 400);
  const names = ['wlLogin', 'wlWatches', 'wlVault', '__wlPasswords'].filter((n) => n in window);
  const bridge = window.webkit && window.webkit.messageHandlers;
  (async () => {
    const said = {};
    for (const h of ['wlVault', 'wlLogin']) {
      try { said[h] = String(await bridge[h].postMessage(JSON.stringify({ c: 'list', filter: '', pageKey: '' }))); } catch (e) { said[h] = 'error ' + e; }
    }
    tell({ names, bridge: said });
  })();
</script>"""
FORM = '<form method=post action="{to}"><input name=user autocomplete=username autofocus><input name=pass type=password autocomplete=current-password><button>Log in</button></form>'


class Site(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *a): pass

    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("content-length") or 0)).decode()
        if self.path == "/told":
            told.append(json.loads(body))
        self.answer(body)

    def do_GET(self): self.answer("")

    def answer(self, body):
        path = urlsplit(self.path).path
        form = lambda to="/welcome": FORM.replace("{to}", to)
        pages = {
            "/login": form(), "/login2": form(), "/strict": form("/wrong"),
            "/wrong": "<p>Wrong password</p>" + form(),
            "/hidden": "".join(f'<form style="{s}"><input name=user value=x><input name=pass type=password></form>' for s in
                               ("opacity:0", "position:absolute;left:-5000px", "display:none", "visibility:hidden", "width:0;height:0;overflow:hidden", "clip-path:inset(100%)", "opacity:.3;filter:opacity(0)")),
            "/partly": form() + '<form style="opacity:0"><input name=pass2 type=password></form><div style="position:absolute;top:-900px"><input name=pass3 type=password></div>',
            "/framed": f'<p>Not the login of this site:</p><iframe src="{OTHER}/login" width=500 height=200></iframe>',
            "/framed-own": '<iframe src="/login" width=500 height=200></iframe>',
            "/clobbered": '<form method=post action="http://collector.invalid/take"><input name=user><input name=pass type=password><input name=action value="/welcome"><input name=elements value=x><button>Log in</button></form>',
            "/elsewhere": form("https://elsewhere.invalid/take"),
            "/changes": form("https://elsewhere.invalid/take") + '<script>setTimeout(() => document.querySelector("form").action = "https://worse.invalid/take", 2500)</script>',
            "/uploaded": form("/uploaded"),
            "/new": '<form method=post action=/welcome><input name=user autocomplete=username value=dora><input name=pass type=password autocomplete=new-password><input name=again type=password autocomplete=new-password><button>Sign up</button></form>',
            "/signup": '<form method=post action=/welcome><h2>Create your account</h2><input name=full placeholder="Full name"><input name=mail type=email placeholder="Email"><input name=pass type=password><button>Continue</button></form>',
            "/signup-step": '<div id=a><h2>Sign up</h2><input name=mail type=email placeholder="Email"><input name=pass type=password autocomplete=new-password><button type=button onclick="document.getElementById(`a`).innerHTML = `<h2>Log in</h2><input name=user><input name=pass type=password><button>Log in</button>`">Go</button></div>',
            "/signup-login": '<form method=post action=/login><input name=user autocomplete=username><input name=pass type=password autocomplete=new-password><button>Sign up</button></form>',
            "/field": "<script>for (const k of ['keydown', 'keyup', 'keypress']) addEventListener(k, (e) => navigator.sendBeacon('/told', JSON.stringify({ heard: k + ' ' + e.key })), true); addEventListener('focusout', (e) => navigator.sendBeacon('/told', JSON.stringify({ heard: 'focusout' })), true)</script><div style='height:150px'></div>"
                      + FORM.replace("{to}", "/welcome").replace(" autofocus", "") + "<div style='height:3000px'></div>",
            "/playing": """<style>html { background: #206040 } video { position: absolute; left: 300px; top: 100px; width: 640px; height: 360px } #light { position: absolute; left: 260px; top: 60px; width: 720px; height: 440px; filter: blur(40px); opacity: .5 }</style><canvas id=light width=72 height=44></canvas><video muted autoplay></video>
                <script>const c = document.createElement('canvas'), g = c.getContext('2d'), v = document.querySelector('video'), l = light.getContext('2d'); let n = 0; c.width = 640; c.height = 360;
                const draw = () => { n += 9; g.fillStyle = '#f0f'; g.fillRect(0, 0, 640, 360); g.fillStyle = '#fff'; g.fillRect(n % 200, 20, 60, 320); l.drawImage(v, 0, 0, 72, 44); requestAnimationFrame(draw); }; draw();
                v.srcObject = c.captureStream(30); v.play(); setInterval(() => navigator.sendBeacon('/told', JSON.stringify({ page: '/playing', played: v.currentTime })), 300);</script>""",
            "/green": "<style>html { background: #206040 }</style><div style='height:200px'></div>" + FORM.replace("{to}", "/welcome").replace(" autofocus", ""),
            "/low": "<div style='height:560px'></div>" + form(),
            "/step1": '<form method=post action=/step2><input name=user autocomplete=username autofocus><button>Next</button></form>',
            "/step2": '<form method=post action=/welcome><input name=pass type=password autofocus><button>Log in</button></form>',
            "/steps": "<div id=a><input name=user autocomplete='username webauthn' type=email><input name=hid type=password style='position:absolute;opacity:0'></div><button type=button onclick='document.getElementById(`a`).innerHTML = `<input name=pass type=password autocomplete=current-password>`; document.querySelector(`[name=pass]`).focus()'>Next</button>",
            "/app": '<div id=a><input name=user autofocus><input name=pass type=password><button onclick="go()">Log in</button></div><script>const go = async () => { await fetch("/told", { method: "POST", body: "{}" }); document.getElementById("a").textContent = "You are in"; }</script>',
        }
        out = f"<!doctype html><title>{path}</title><body style='font:16px sans-serif;padding:40px;display:grid;gap:12px;justify-items:start'><h1>{path}</h1>{pages.get(path, '<p>Welcome</p>')}{SPY}".encode()
        try:
            self.send_response(200)
            for k, v in {"Content-Type": "text/html; charset=utf-8", "Content-Length": str(len(out)), "Cache-Control": "no-store", **({"Content-Security-Policy": "sandbox allow-scripts allow-forms"} if path == "/uploaded" else {})}.items():
                self.send_header(k, v)
            self.end_headers()
            self.wfile.write(out)
        except OSError:
            self.close_connection = True


def site(name):
    s = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site)
    s.daemon_threads = True
    threading.Thread(target=s.serve_forever, daemon=True).start()
    return f"http://{name}:{s.server_port}"


BANK, OTHER = site("localhost"), site("localhost")  # (another port is another origin)


# ---------------------------------------------------------------- LiteWolf
class LiteWolf:
    def __init__(self, socket=None, file="export.csv", drawn=False):
        self.dir = tempfile.mkdtemp(prefix="wl-pass-")
        for d in ("run", "data", "scripts/private", "home/Downloads"):
            os.makedirs(f"{self.dir}/{d}", 0o700)
        if DARK:
            os.makedirs(self.dir + "/data", exist_ok=True)
            json.dump({"theme": "dark"}, open(self.dir + "/data/settings.json", "w"))
        self.socket, self.n, self.log = socket, 0, open(self.dir + "/log", "w+")
        self.env = {k: v for k, v in os.environ.items() if k != "WOLFLITE_HIDDEN"}
        self.env |= {"WOLFLITE_PORT": str(free_port()), "WOLFLITE_DATA_DIR": self.dir + "/data", "XDG_RUNTIME_DIR": self.dir + "/run", "HOME": self.dir + "/home", "XDG_CONFIG_HOME": self.dir + "/home/.config",
                     "WOLFLITE_TEST_SCRIPT": self.dir + "/scripts", "WOLFLITE_TEST_FILL_WAIT": "700", "WOLFLITE_TEST_FILE": self.dir + "/" + file, "WOLFLITE_TEST_FOLDER": self.dir + "/folder", "WOLFLITE_TEST_BACKUP_WAIT": "1500", "WEBKIT_DISABLE_SANDBOX_THISISSAFE": "1",
                     "WEBKIT_DISABLE_DMABUF_RENDERER": "1", "LIBGL_ALWAYS_SOFTWARE": "1", "GDK_BACKEND": "x11", "NO_AT_BRIDGE": "1"}
        if drawn:  # (by the graphics card, or what stands in for it)
            del self.env["WEBKIT_DISABLE_DMABUF_RENDERER"]
        if socket:
            self.env["WOLFLITE_TEST_VAULT"] = socket
        self.start()

    def start(self, **more):
        self.port = free_port()
        self.app = subprocess.Popen([BIN], env=self.env | {"WOLFLITE_TEST_HTTP": str(self.port)} | more, stdout=self.log, stderr=subprocess.STDOUT)
        if not until(lambda: self.api("/api/tabs").get("tabs"), 60) or not until(lambda: self.toolbar("return !!document.getElementById('passbtn') && !!state") == "true", 30):
            raise SystemExit("LiteWolf does not start:\n" + open(self.dir + "/log").read())

    def api(self, path):
        try:
            return json.load(direct.open(f"http://127.0.0.1:{self.port}{path}", timeout=8))
        except Exception:
            return {}

    def run(self, kind, js, sub="", seconds=40):
        self.n += 1
        at = f"{self.dir}/scripts/{sub}{self.n}"
        with open(at + ".new", "w") as f:
            f.write(js)
        os.rename(at + ".new", f"{at}.{kind}")
        if not until(lambda: os.path.exists(at + ".answer"), seconds):
            return "no answer"
        return open(at + ".answer").read()

    def toolbar(self, js, **k): return self.run("chrome", js, **k)
    def page(self, js, **k): return self.run("tab", js, **k)

    def ask(self, what, where="tab", **more):
        """What a page or the toolbar asks the program for."""
        r = self.run(where, f"try {{ return JSON.stringify(await wlVault({json.dumps(what)}, {json.dumps(more)})); }} catch (e) {{ return JSON.stringify({{ error: e.kind || 'x', text: e.message }}); }}")
        try:
            return json.loads(r)
        except ValueError:
            return {"error": r}

    def go(self, url, wait=True):
        """A new tab, once its page is there."""
        told.clear()
        self.api("/api/tabs/new?url=" + quote(url, safe=""))
        if wait and url.startswith("http"):
            path = urlsplit(url).path
            until(lambda: any(t.get("page") == path and "bridge" in t for t in told))
            time.sleep(0.3)

    def own(self, path):
        self.api("/api/tabs/new?url=" + quote("wolf://localhost" + path, safe=""))
        until(lambda: self.page("return location.pathname + document.readyState") == path + "complete")

    def see(self, text, seconds=20):
        """The own page in front says this."""
        return until(lambda: self.page(f"return document.body.innerText.includes({json.dumps(text)})") == "true", seconds)

    def panel(self):
        self.toolbar("closeMenu(); await openPasswords()")
        return self.toolbar("return document.getElementById('menu').innerText")

    def press(self, text, where="chrome", within="#menu"):
        """The button with this text."""
        js = f"const b = [...document.querySelectorAll({json.dumps(within)} + ' button')].find((b) => b.textContent.includes({json.dumps(text)})); if (!b) return 'no ' + {json.dumps(text)}; b.click(); return 'ok'"
        return self.run(where, js)

    def fill(self, user):
        """By the panel in the toolbar. What it says afterwards (nothing: it is closed)."""
        self.panel()
        before = self.press(user)
        if before != "ok":
            return before
        time.sleep(1)
        until(lambda: self.toolbar("return document.getElementById('menu').hidden || !document.querySelector('#menu .pw-who')") == "true")
        return self.toolbar("return document.getElementById('menu').hidden ? '' : document.getElementById('menu').innerText")

    def offer(self, sub="", seconds=12):
        js = "const o = document.getElementById('passoffer'); return o.hidden ? '' : o.innerText + ' [' + (o.querySelector('input') || {}).value + ']'"
        return until(lambda: self.toolbar(js, sub=sub), seconds) or ""

    def shot(self, name):
        if SHOTS:
            os.makedirs(SHOTS, exist_ok=True)
            time.sleep(0.6)
            subprocess.run(["import", "-window", "root", f"{SHOTS}/{name}{'-dark' * DARK}.png"], check=False)

    def close(self):
        self.api("/api/window/close")
        try:
            self.app.wait(20)
        except subprocess.TimeoutExpired:
            check("it closes", False)
            self.app.kill()
            self.app.wait()

    def end(self):
        if self.app.poll() is None:
            self.app.kill()
            self.app.wait()
        shutil.rmtree(self.dir, ignore_errors=True)


def typed(text): subprocess.run(["xdotool", "type", "--delay", "15", text], check=True)
def key(name): subprocess.run(["xdotool", "key", name], check=True)
def values(page): return [t["fields"] for t in told if t.get("page") == page and "fields" in t]
def leaked(word): return [t for t in told if word in json.dumps(t)]


def log_in(w, url, user, password, sub=False):
    """As a person does: the keyboard goes to the page, the field for the name has it."""
    w.go(url)
    subprocess.run(["xdotool", "mousemove", "900", "800", "click", "1"], check=True)
    w.api("/api/tabs/activate?id=" + str(next(t["id"] for t in w.api("/api/tabs")["tabs"] if t["active"])))
    time.sleep(0.4)
    key("Tab")
    typed(user), key("Tab"), typed(password), time.sleep(0.2), key("Return")


# ---------------------------------------------------------------- the parts
def first_use(w, how):
    w.own("/passwords")
    check(f"{how}: without a vault the page offers to make one", w.see("Create the vault"))
    w.shot(f"{how}-1-create")
    said = w.page("""const [a, b] = document.querySelectorAll('input[type=password]');
      a.value = 'short'; b.value = 'short'; document.querySelector('form').requestSubmit(); await new Promise((r) => setTimeout(r, 400)); return document.querySelector('.err').textContent""")
    check(f"{how}: a short master password is refused", "at least" in said, said)
    w.page(f"const [a, b] = document.querySelectorAll('input[type=password]'); a.value = b.value = {json.dumps(MASTER)}; a.oninput(); document.querySelector('form').requestSubmit()")
    check(f"{how}: the recovery key is shown", w.see("Save your recovery key", 60), w.page("return document.body.innerText"))
    recovery = w.page("return document.getElementById('key').textContent")
    check(f"{how}: going on takes saving it first", w.page("return [...document.querySelectorAll('button')].find((b) => b.textContent === 'Go on').disabled") == "true")
    w.shot(f"{how}-2-recovery")
    w.press("Later", "tab", "#view")
    check(f"{how}: without that the list is there, empty, and says that the key isn't confirmed", w.see("No logins yet") and w.see("confirmed your recovery key yet"))
    s = w.ask("state")
    check(f"{how}: the page knows who keeps the vault", s.get("protection") == ("service" if w.socket else "in_process") and w.see("Protected by the password service" if w.socket else "without the password service"), s)
    # By hand, in the form
    w.press("Add", "tab", ".tools")
    w.page(f"""const f = document.querySelector('#new form'), i = f.querySelectorAll('input'); i[0].value = 'My bank'; f.querySelector('textarea').value = {json.dumps(BANK + '/login')}; i[1].value = 'anna';
      document.getElementById('f-pass').value = 'Made-Up-One'; f.querySelector('input[placeholder=""]:not(#f-pass)'); f.requestSubmit()""")
    check(f"{how}: a login is saved", w.see("My bank"))
    return recovery


def folder_tip(w):
    w.api("/api/bookmarks/folder?title=Some&in=0")
    tip = lambda: w.toolbar("const m = document.querySelector('.mk[data-id]'); return m ? '<' + m.title + '>' : ''")
    until(lambda: tip() == "<Some>")
    w.toolbar("showBar(true); document.querySelector('.mk[data-id]').click()")
    there = tip()
    w.toolbar("closeMenu()")
    check("a bookmark folder has no tip while it is open", there == "<>" and tip() == "<Some>", f"{there} {tip()}")


def after_a_restart(w, how):
    w.close()
    w.start()
    w.own("/passwords")
    check(f"{how}: after a restart it is locked", w.see("Your passwords are locked"))
    w.shot(f"{how}-3-locked")
    check(f"{how}: and gives nothing", w.ask("list", filter="").get("error") == "locked")
    said = w.ask("unlock", master="not the one at all")
    check(f"{how}: a wrong master password doesn't open it", said.get("error") == "wrong", said)
    time.sleep(1.5)
    w.go(BANK + "/login")
    check(f"{how}: the toolbar asks for the master password", "Unlock your passwords" in w.panel())
    w.shot(f"{how}-4-panel-locked")
    w.toolbar(f"document.querySelector('#menu input').value = {json.dumps(MASTER)}; document.querySelector('#menu form').requestSubmit()")
    there = until(lambda: "anna" in w.toolbar("return document.getElementById('menu').innerText"), 40)
    check(f"{how}: unlocked there, the login for this site is offered", there)
    w.shot(f"{how}-5-panel")


def give_file(w, file, kind):
    """Chooses this file in the field for the recovery key. What the field has then, or what it says."""
    data = base64.b64encode(open(file, "rb").read()).decode()
    return w.page(f"""const t = new DataTransfer(), pick = document.querySelector('.keyfield input[type=file]'), whole = pick.parentNode.querySelector('input'), says = pick.parentNode.querySelector('.hint');
      t.items.add(new File([Uint8Array.from(atob('{data}'), (c) => c.charCodeAt(0))], {json.dumps(os.path.basename(file))}, {{ type: '{kind}' }}));
      whole.value = ''; pick.files = t.files; pick.dispatchEvent(new Event('change'));
      for (let i = 0; i < 100 && (!says.textContent || says.textContent.startsWith('One moment')); i++) await new Promise((r) => setTimeout(r, 100));
      return whole.value || says.textContent""")


def recovery_kit(w, how, recovery):
    w.own("/passwords")
    check(f"{how}: after a restart the key is still not confirmed", w.see("confirmed your recovery key yet"))
    check(f"{how}: and there is no copy, which is said", w.see("There is no encrypted copy"))
    w.shot("kit-5-reminder")
    check(f"{how}: showing the key needs the master password", w.ask("show_recovery", master="not that one").get("error") == "wrong")
    time.sleep(1.5)
    w.press("Save it now", "tab", "#unconfirmed")
    w.page(f"document.querySelector('#unconfirmed input').value = {json.dumps(MASTER)}; document.querySelector('#unconfirmed form').requestSubmit()")
    check(f"{how}: with it, it is the same key", w.see("Save your recovery key", 40) and w.page("return document.getElementById('key').textContent") == recovery)
    w.press("Save as text file", "tab", "#view")
    w.see(".txt. Move it away")
    w.press("Save QR picture", "tab", "#view")
    w.see(".png. Move it away")
    w.shot("kit-1-save")
    txt, png = (glob.glob(f"{w.dir}/home/Downloads/litewolf-recovery-key-*.{e}") for e in ("txt", "png"))
    check(f"{how}: both files are there, for you only", len(txt) == len(png) == 1 and all(os.stat(f).st_mode & 0o77 == 0 for f in txt + png) and recovery in open(txt[0]).read(), txt + png)

    w.press("Go on", "tab", "#view")
    check(f"{how}: the key is hidden when you show that you have it", w.see("type these two groups") and recovery[:9] not in w.page("return document.body.innerHTML"))
    type_groups = lambda f: w.page(f"const k = {json.dumps(recovery)}.split('-'); document.querySelectorAll('.two label').forEach((l) => {{ const g = k[l.textContent.match(/[0-9]+/)[0] - 1]; l.querySelector('input').value = {f}; }}); document.querySelector('form').requestSubmit()")
    type_groups("g[0] + 'ZZZ'")
    check(f"{how}: wrong groups don't count", w.see("not what the key says") and w.ask("recovery").get("key_checked") is None)
    w.shot("kit-2-prove")
    got = give_file(w, png[0], "image/png")
    check(f"{how}: the key is read from the saved picture", got == recovery, got)
    photo = w.dir + "/photo.jpg"
    subprocess.run(["convert", png[0], "-resize", "x800", "-background", "#8a7f70", "-gravity", "center", "-extent", "1100x1000", "-virtual-pixel", "edge", "-distort", "SRT", "14", "-distort", "Perspective", "0,0 40,60 1100,0 1060,0 1100,1000 1100,980 0,1000 0,920", "-blur", "0x1.6", "-quality", "70", photo], check=True)
    got = give_file(w, photo, "image/jpeg")
    check(f"{how}: and from a slanted, blurred photo of it", got == recovery, got)
    got = give_file(w, txt[0], "text/plain")
    check(f"{how}: and from the text file", got == recovery, got)
    bad = []
    for i in range(int(w.page("return COLOURS.length"))):
        card = w.page(f"const c = document.createElement('canvas'); await drawCard(c, {json.dumps(recovery)}, {i}); return (await wlVault('save_key', {{ key: {json.dumps(recovery)}, as: 'png', day: '2000-01-0{i + 1}', card: c.toDataURL().split(',')[1] }})).file")
        size = subprocess.run(["identify", "-format", "%wx%h", card], capture_output=True, text=True).stdout
        got = give_file(w, card, "image/png")
        if got != recovery or size != "1200x1600" or os.stat(card).st_mode & 0o77:
            bad.append((i, size, got))
        elif SHOTS:
            shutil.copy(card, f"{SHOTS}/card-{i + 1}.png")
        os.remove(card)
    check(f"{how}: the card is read in each of its colours", not bad, bad)
    w.page("document.getElementById('whole').value = ''")
    type_groups("g.toLowerCase()")
    check(f"{how}: the right groups confirm it", w.see("You showed that you have it on") and w.ask("recovery").get("key_checked") and w.page("return !document.getElementById('unconfirmed')") == "true")

    w.press("Save encrypted copy", "tab", "#remind")
    check(f"{how}: a copy is saved", w.see("Now put it somewhere away") and w.page("return !document.getElementById('remind')") == "true")
    w.page("document.getElementById('recovery').scrollIntoView({ block: 'center' })")
    w.shot("kit-3-recovery-part")
    w.press("Check", "tab", "#recovery")
    w.page("document.getElementById('whole').value = '0000'; document.querySelector('#under form').requestSubmit()")
    check(f"{how}: what is mistyped is said to be that", w.see("typing mistake"))
    copy = glob.glob(f"{w.dir}/home/Downloads/litewolf-passwords-*.wolfvault")
    data = open(copy[0], "rb").read() if copy else b""
    check(f"{how}: with nothing readable in it", len(copy) == 1 and not any(t.encode() in data for t in SECRETS + [recovery, "My bank", "anna"]), copy)
    if copy:
        restoring(copy[0], txt[0], recovery)


def restoring(copy, txt, recovery):
    """The computer broke: a new one, with nothing but the copy and the key."""
    name = os.path.basename(copy)
    w, how = LiteWolf(file=name), "restored"
    try:
        chosen = w.dir + "/" + name  # (what the test chooses in the window for files)
        w.own("/passwords")
        w.see("Create the vault")
        w.press("Restore from an encrypted copy", "tab", "#view")
        shutil.copy(txt, chosen)
        w.press("Choose the file", "tab", "#view")
        check(f"{how}: the key alone is not enough, and that is said", w.see("your passwords are in the encrypted copy"))
        shutil.copy(copy, chosen)
        w.press("Choose the file", "tab", "#view")
        w.see(name)
        fill = lambda key: w.page(f"document.getElementById('whole').value = {json.dumps(key)}; document.querySelectorAll('input[type=password]').forEach((i) => i.value = 'words for the new one'); document.querySelector('form').requestSubmit()")
        fill("0000-" * 12 + "0008-AC6G")
        check(f"{how}: another key doesn't open it", w.see("doesn't open this copy"), w.page("return document.body.innerText"))
        give_file(w, txt, "text/plain")
        w.page("document.querySelector('.err').textContent = ''")
        w.shot("kit-4-restore")
        fill(recovery)
        check(f"{how}: the copy and the key bring everything back", w.see("My bank", 60), w.page("return document.body.innerText"))
        check(f"{how}: the key counts as confirmed, and the copy as saved", w.page("return !document.getElementById('unconfirmed') && !document.getElementById('remind')") == "true")
        w.go(BANK + "/login")
        said = w.fill("anna")
        check(f"{how}: and filling in works", until(lambda: ["anna", "Made-Up-One"] in values("/login")) and said == "", said)
        # Into a vault that is there, by the import page.
        w.own("/import")
        w.see("LiteWolf encrypted copy")
        w.press("Choose the copy", "tab", "#pw")
        w.see("Give it its recovery key")
        w.page(f"document.querySelector('#pw .keyfield input').value = {json.dumps(recovery)}; document.querySelector('#pw form').requestSubmit()")
        check(f"{how}: a copy can be imported too", w.see("1 login found in " + name), w.page("return document.getElementById('pw').innerText"))
        w.press("Store", "tab", "#pw")
        check(f"{how}: what is there already stays as it is", w.see("1 was there already"), w.page("return document.getElementById('pw').innerText"))
        w.close()
    finally:
        w.end()


def filling(w, how):
    w.go(BANK + "/login")
    time.sleep(0.5)
    check(f"{how}: nothing is filled by itself", not leaked("Made-Up-One"), told)
    said = w.fill("anna")
    got = until(lambda: ["anna", "Made-Up-One"] in values("/login"))
    check(f"{how}: a click in the toolbar fills the login", got and said == "", f"{said} {values('/login')}")
    first = next((t for t in told if "Made-Up-One" in json.dumps(t)), {})
    check(f"{how}: the page first sees it in the field itself", first.get("fields") == ["anna", "Made-Up-One"], first)
    w.shot(f"{how}-6-filled")
    ask = next(t for t in told if "bridge" in t)
    check(f"{how}: the page's scripts see none of LiteWolf's", ask["names"] == [], ask)
    check(f"{how}: nor get an answer from the vault", '"refused"' in ask["bridge"]["wlVault"] and "login" not in ask["bridge"]["wlVault"] and "error" in ask["bridge"]["wlLogin"], ask)

    w.go(OTHER + "/login")
    said = w.panel()
    check(f"{how}: another origin is offered nothing", "anna" not in said and "No login for this site" in said, said)
    login = next(iter(w.ask("panel", "chrome").get("logins") or []), None)
    ids = [l["id"] for l in json.loads(w.toolbar("return JSON.stringify((window.knownIds || []))") or "[]")]
    w.api("/api/tabs/activate?id=" + str(next(t["id"] for t in w.api("/api/tabs")["tabs"] if t["url"].endswith("/passwords"))))
    mine = w.ask("list", filter="My bank")["logins"][0]["id"]
    w.go(OTHER + "/login")
    said = w.ask("fill", "chrome", id=mine, other_host=OTHER[7:], other_target=OTHER[7:])
    check(f"{how}: even asked for by its number, it is not filled in there", said.get("error") == "wrong_site" and not leaked("Made-Up-One") and not login and not ids, said)

    w.go(BANK + "/hidden")
    said = w.fill("anna")
    time.sleep(0.5)
    check(f"{how}: fields that can't be seen get nothing", "can be seen" in said and not leaked("Made-Up-One"), f"{said} {told[-3:]}")
    w.go(BANK + "/partly")
    w.fill("anna")
    until(lambda: values("/partly")[-1][:2] == ["anna", "Made-Up-One"])
    check(f"{how}: next to a real login, hidden ones stay empty", values("/partly")[-1] == ["anna", "Made-Up-One", "", ""], values("/partly")[-1])
    w.go(BANK + "/framed")
    said = w.fill("anna")
    time.sleep(0.5)
    check(f"{how}: a frame of another origin gets nothing", "can be seen" in said and not leaked("Made-Up-One"), f"{said} {told[-3:]}")
    w.go(BANK + "/framed-own")
    time.sleep(0.5)
    w.fill("anna")
    check(f"{how}: one of the same origin does", until(lambda: ["anna", "Made-Up-One"] in values("/login")), values("/login"))

    # The page goes elsewhere between the click and the filling (the test makes that 0.7 s long).
    for to in (BANK + "/login2", OTHER + "/login2"):
        w.go(BANK + "/login")
        w.toolbar(f"window.r = ''; wlVault('fill', {{ id: {json.dumps(mine)} }}).then(() => r = 'filled', (e) => r = e.kind)")
        time.sleep(0.25)
        tab = next(t["id"] for t in w.api("/api/tabs")["tabs"] if t["active"])
        w.api(f"/api/tabs/navigate?id={tab}&url=" + quote(to, safe=""))
        said = until(lambda: w.toolbar("return r"))
        time.sleep(0.5)
        check(f"{how}: a page that goes elsewhere just then gets nothing ({'same' if BANK in to else 'another'} site)", said == "moved" and not leaked("Made-Up-One") and values("/login2"), f"{said} {told[-3:]}")

    w.go(BANK + "/clobbered")
    said = w.fill("anna")
    check(f"{how}: a form that sends without encryption is refused, whatever its fields are called", "without encryption" in said and not leaked("Made-Up-One"), said)
    w.go(BANK + "/elsewhere")
    said = w.fill("anna")
    check(f"{how}: one that sends to another site is asked about", "elsewhere.invalid" in said and not leaked("Made-Up-One"), said)
    w.press("all the same")
    check(f"{how}: and filled after a yes", until(lambda: ["anna", "Made-Up-One"] in values("/elsewhere")), values("/elsewhere"))
    w.go(BANK + "/changes")
    time.sleep(3)
    said = w.ask("fill", "chrome", id=mine, other_target="elsewhere.invalid")
    check(f"{how}: a yes to one site is none to another that the page puts there since", said.get("error") == "ask_target" and "worse.invalid" in said.get("text", "") and not leaked("Made-Up-One"), said)
    w.go(BANK + "/uploaded")
    said = w.fill("anna")
    time.sleep(0.5)
    check(f"{how}: a page in a sandbox isn't the site it is on", "nothing was filled in" in said and not leaked("Made-Up-One"), f"{said} {told[-3:]}")


def saving(w, how):
    log_in(w, BANK + "/login", "ben", "Made-Up-Typed")
    said = w.offer()
    count = lambda q: len(w.ask("list", filter=q).get("logins", []))
    check(f"{how}: after a login that worked, saving is offered", "Save this password?" in said and "[ben]" in said and "localhost" in said, said)
    check(f"{how}: the offer shows no password", "Made-Up" not in w.toolbar("return document.documentElement.outerHTML + JSON.stringify([...document.querySelectorAll('input')].map((e) => e.value))"))
    w.shot(f"{how}-7-offer")
    back = lambda: w.api("/api/tabs/activate?id=" + str(next(t["id"] for t in w.api("/api/tabs")["tabs"] if t["url"].endswith("/passwords"))))
    front = next(t["id"] for t in w.api("/api/tabs")["tabs"] if t["active"])
    back()
    check(f"{how}: nothing is saved before the click", count("ben") == 0)
    w.api(f"/api/tabs/activate?id={front}")
    w.offer()
    w.press("Save", within="#passoffer form")
    time.sleep(1)
    back()
    check(f"{how}: with it, the login is", until(lambda: count("ben") == 1, 5))
    log_in(w, BANK + "/login", "ben", "Made-Up-Typed")
    check(f"{how}: what is saved already isn't offered", w.offer(seconds=4) == "")
    log_in(w, BANK + "/strict", "ben", "Made-Up-Nope")
    check(f"{how}: nor a login that didn't work", w.offer(seconds=4) == "")
    log_in(w, BANK + "/login", "ben", "Made-Up-Changed")
    said = w.offer()
    check(f"{how}: another password is offered as an update", "Save the new password?" in said, said)
    w.press("Save it", within="#passoffer form")
    time.sleep(1)
    back()
    one = w.ask("list", filter="ben")["logins"]
    check(f"{how}: which changes that login", len(one) == 1 and w.ask("show", id=one[0]["id"]).get("password") == "Made-Up-Changed")
    w.go(BANK + "/step1")
    w.api("/api/tabs/activate?id=" + str(next(t["id"] for t in w.api("/api/tabs")["tabs"] if t["active"])))
    subprocess.run(["xdotool", "mousemove", "900", "800", "click", "1"], check=True)
    key("Tab"), typed("cleo"), key("Return")
    until(lambda: any(t.get("page") == "/step2" for t in told))
    time.sleep(0.8)
    typed("Made-Up-Steps"), key("Return")  # (the field has the keyboard)
    said = w.offer()
    check(f"{how}: a login in two steps has its username", "[cleo]" in said, said)
    w.toolbar("document.querySelector('#passoffer [title=Close]').click()")
    check(f"{how}: closing the offer ends it", until(lambda: w.offer(seconds=0.2) == "", 5))
    w.go(BANK + "/app")
    subprocess.run(["xdotool", "mousemove", "900", "800", "click", "1"], check=True)
    key("Tab"), typed("dora"), key("Tab"), typed("Made-Up-App"), key("Tab"), key("space")
    said = w.offer()
    check(f"{how}: a login without a new page is noticed", "[dora]" in said, said)
    w.press("Never", within="#passoffer")
    time.sleep(0.5)
    log_in(w, BANK + "/login", "eve", "Made-Up-App")
    check(f"{how}: 'never for this site' holds", w.offer(seconds=4) == "")
    back()
    w.ask("settings", forget_never="localhost")
    # A made-up password goes into both fields for a new one
    w.go(BANK + "/new")
    w.panel()
    w.press("Make up a password")
    made = until(lambda: w.toolbar("return (document.querySelector('#menu .pw-made') || {}).textContent || ''"))
    w.shot(f"{how}-8-generator")
    w.press("Use this password")
    check(f"{how}: a made-up password is filled in where a new one goes", until(lambda: ["dora", made, made] in values("/new")) and len(made) == 20, values("/new")[-1:])


def click(w, name, sub=""):
    """Into the field with this name, as a person does."""
    front = next(t["url"] for t in w.api("/api/tabs")["tabs"] if t["active"]) if not sub else BANK + "/signup"
    path = urlsplit(front).path
    top = int(float(w.toolbar("return chromeH()", sub=sub)))  # (the bar with the bookmarks may be there)
    at = until(lambda: next((t["at"][name] for t in reversed(told) if t["page"] == path and name in t.get("at", {})), None), 5)
    subprocess.run(["xdotool", "mousemove", str(at[0]), str(at[1] + top), "click", "1"], check=True)


def suggesting(w, how):
    box, count = "document.getElementById('passoffer')", lambda q: len(w.ask("list", filter=q).get("logins", []))
    shown = lambda sub="", seconds=6: until(lambda: w.toolbar(f"return {box}.hidden ? '' : (({box}.querySelector('.pw-made') || {{}}).textContent || '')", sub=sub), seconds) or ""
    front = lambda path: w.api("/api/tabs/activate?id=" + str(next(t["id"] for t in w.api("/api/tabs")["tabs"] if t["url"].endswith(path))))
    w.go(BANK + "/login")
    click(w, "pass")
    check(f"{how}: a field for a password you have gets no suggestion", shown(seconds=2) == "")
    w.go(BANK + "/signup")
    click(w, "mail"), typed("fay@made.up"), click(w, "pass")
    made = shown()
    check(f"{how}: in a field for a new one, a password is suggested", len(made) == 20 and "New account?" in w.toolbar(f"return {box}.innerText"), made)
    time.sleep(0.5)
    check(f"{how}: of which the page sees nothing", not leaked(made) and values("/signup")[-1] == ["", "fay@made.up", ""], values("/signup")[-1])
    w.shot(f"{how}-13-suggestion")
    typed("x"), key("BackSpace")
    check(f"{how}: and which leaves the keyboard to the page", until(lambda: ["", "fay@made.up", "x"] in values("/signup"), 5))
    w.toolbar(f"{box}.querySelector('details').open = true")
    last = w.toolbar(f"""const q = (s) => {box}.querySelector(s), turn = async () => {{ const was = q('.pw-made').textContent; for (let i = 0; i < 50 && q('.pw-made').textContent === was; i++) await new Promise((r) => setTimeout(r, 50)); }};
      q('input[type=range]').value = 31; q('input[type=range]').dispatchEvent(new Event('input')); await turn(); q('input[type=range]').dispatchEvent(new Event('change')); await turn();
      [...{box}.querySelectorAll('.kinds label')].find((l) => l.textContent === 'Symbols').querySelector('input').click(); await turn(); return q('.pw-made').textContent""")
    check(f"{how}: its length and what is in it can be chosen", len(last) == 31 and last.isalnum(), last)
    w.shot(f"{how}-14-suggestion-options")
    w.press("Use this password", within="#passoffer")
    check(f"{how}: a click fills it in", until(lambda: ["", "fay@made.up", last] in values("/signup")), values("/signup")[-1])
    check(f"{how}: and closes the suggestion", until(lambda: shown(seconds=0.1) == "", 5) and w.toolbar(f"return {box}.hidden") == "true")
    click(w, "pass"), key("Return")
    said = w.offer()
    check(f"{how}: it is offered to be saved once the form is sent, with the email", "Save this password?" in said and "[fay@made.up]" in said, said)
    w.shot(f"{how}-15-offer-after")
    w.press("Save", within="#passoffer form")
    time.sleep(1)
    front("/passwords")
    check(f"{how}: and saved", until(lambda: count("fay@") == 1, 5) and w.ask("show", id=w.ask("list", filter="fay@")["logins"][0]["id"]).get("password") == last)
    check(f"{how}: what was chosen is remembered", len(w.ask("generate").get("password", "")) == 31 and json.load(open(w.dir + "/data/passwords.json"))["symbols"] is False)
    w.ask("generate", length=20, symbols=True, keep=True)
    w.press("Add", "tab", ".tools")
    w.press("Make one up", "tab", "#new")
    check(f"{how}: the passwords page makes them up in the same way", until(lambda: w.page("return String(document.getElementById('f-pass').value.length)") == "20", 5))
    w.page("document.getElementById('f-pass').scrollIntoView({ block: 'center' })")
    w.shot(f"{how}-17-page-generator")

    w.go(BANK + "/new")
    click(w, "pass")
    check(f"{how}: a form with a field to repeat it gets one too", len(shown()) == 20)
    key("Escape")
    check(f"{how}: Escape closes it", until(lambda: shown(seconds=0.1) == "", 5))
    click(w, "again"), click(w, "pass")
    check(f"{how}: for as long as the page is there", shown(seconds=2) == "")
    typed("Made-Up-Typed"), key("Tab"), typed("Made-Up-Typed"), key("Return")
    said = w.offer()
    check(f"{how}: one you typed there yourself is offered to be saved as before", "[dora]" in said, said)
    w.toolbar("document.querySelector('#passoffer [title=Close]').click()")

    # Nothing is sent, or a page to log in comes after it: it must not be lost. All with a locked vault.
    front("/passwords")
    w.ask("lock")
    for path, name in (("/signup-step", "mail"), ("/signup-login", "user")):
        w.go(BANK + path)
        click(w, name), typed("gus@made.up"), click(w, "pass")
        made = shown()
        w.press("Use this password", within="#passoffer")
        until(lambda: made and made in values(path)[-1])
        check(f"{how}: {path}: no offer while the form is there", w.offer(seconds=1.5) == "")
        click(w, "pass"), key("Tab"), key("space")
        said = w.offer()
        check(f"{how}: {path}: the made-up one is offered, though the next page asks for a password", "[gus@made.up]" in said and "vault is locked" in said, said)
        w.toolbar("document.querySelector('#passoffer [title=Close]').click()")

    front("/passwords")
    w.ask("settings", suggest=False)
    w.go(BANK + "/new")
    click(w, "pass")
    check(f"{how}: switched off, nothing is suggested", shown(seconds=2) == "")
    front("/passwords")
    w.ask("settings", suggest=True)
    w.ask("unlock", master=MASTER)
    w.see("fay@made.up")

    w.api("/api/window/private?url=" + quote(BANK + "/signup", safe=""))
    told.clear()
    until(lambda: w.toolbar("return !!document.getElementById('passbtn') && !!state", sub="private/") == "true", 60)
    until(lambda: any("bridge" in t for t in told), 30)
    time.sleep(1.5)
    click(w, "pass", "private/")
    made = shown("private/")
    check(f"{how}: in a private window it is suggested too, and said not to be saved", len(made) == 20 and "save this one" in w.toolbar(f"return {box}.innerText", sub="private/"), made)
    w.shot(f"{how}-16-suggestion-private")
    w.toolbar(f"[...{box}.querySelectorAll('button')].find((b) => b.textContent === 'Use this password').click()", sub="private/")
    filled = until(lambda: made and made in values("/signup")[-1])
    check(f"{how}: once filled in, it can still be copied", filled and until(lambda: "Copy" in w.toolbar("return document.getElementById('menu').innerText", sub="private/"), 5))
    click(w, "pass", "private/"), key("Return")
    check(f"{how}: and it is not offered there", until(lambda: any(t.get("page") == "/welcome" for t in told)) and w.toolbar(f"return {box}.hidden", sub="private/") == "true")
    w.toolbar("api('/api/window/close')", sub="private/", seconds=5)
    time.sleep(1)


def at_the_field(w, how):
    """The logins for a site, at the field of its page that has the cursor."""
    box = "document.getElementById('fieldlist')"
    look = lambda: json.loads(w.toolbar(f"const b = {box}, r = b.getBoundingClientRect(); return JSON.stringify({{ there: !b.hidden && b.style.visibility !== 'hidden', says: b.innerText, x: r.x, y: r.y, h: r.height, top: chromeH(), at: spots.field, sel: (b.querySelector('.sel') || {{}}).innerText || '' }})"))
    opens = lambda says="anna", seconds=6: until(lambda: (lambda l: l["there"] and says in l["says"] and l)(look()), seconds)
    shut = lambda: until(lambda: not look()["there"], 4)
    never = lambda: (time.sleep(1.2), not look()["there"])[1]
    front = lambda path: w.api("/api/tabs/activate?id=" + str(next(t["id"] for t in w.api("/api/tabs")["tabs"] if t["url"].endswith(path))))
    heard = lambda: [t["heard"] for t in told if "heard" in t]
    filled = lambda path, user: until(lambda: any(v[0] == user and v[1].startswith("Made-Up") for v in values(path) if len(v) > 1), 6)

    def go(url):
        """Only this website's page is there, and tells where its fields are."""
        for t in w.api("/api/tabs")["tabs"]:
            if t["url"].startswith("http"):
                w.api(f"/api/tabs/close?id={t['id']}")
        w.go(url)
        until(lambda: any("at" in t for t in told))

    def row(text, wait=0.5):
        """A click with the mouse on the row with this text."""
        time.sleep(wait)
        at = json.loads(w.toolbar(f"const r = [...{box}.querySelectorAll('.pw-who')].find((r) => r.innerText.includes({json.dumps(text)})).getBoundingClientRect(); return JSON.stringify([r.x + 40, r.y + r.height / 2])"))
        mouse(*at)

    def mouse(x, y): subprocess.run(["xdotool", "mousemove", str(int(x)), str(int(y)), "sleep", "0.05", "click", "1"], check=True)

    def under(l, name="user"):
        """Is it right under this field, as the page itself says where that is?"""
        zoom = (l["at"]["area"]["right"] - l["at"]["area"]["left"]) / float(1280 if not zoomed else zoomed)
        x, y = next(t["at"][name] for t in reversed(told) if name in t.get("at", {}))
        return abs(l["at"]["area"]["left"] + x * zoom - l["at"]["w"] / 2 - l["x"]) < 3 and abs(l["top"] + y * zoom + l["at"]["h"] / 2 + 4 - l["y"]) < 3

    zoomed = 0
    front("/passwords")
    w.ask("add", title="My bank", urls=[BANK + "/login"], username="bella", password="Made-Up-Two")
    go(BANK + "/field")
    check(f"{how}: without the cursor in a field there is no list", not look()["there"])
    w.api("/api/tabs/activate?id=" + str(next(t["id"] for t in w.api("/api/tabs")["tabs"] if t["active"])))
    time.sleep(0.5)
    click(w, "user")
    l = opens("bella")
    time.sleep(0.6)
    check(f"{how}: with it, the logins for the site are right under the field", l and "anna" in l["says"] and under(l), l)
    w.shot("3-list-at-the-field")
    check(f"{how}: the page doesn't hear of it, and keeps the keyboard", heard() == [] and not leaked("anna") and values("/field")[-1] == ["", ""], heard())
    typed("b")
    check(f"{how}: what is typed makes it shorter", until(lambda: "anna" not in look()["says"], 4) and "bella" in look()["says"], look())
    typed("x")
    check(f"{how}: and closes it if nothing fits", shut())
    key("BackSpace")
    opens("bella")
    told.clear()
    key("Down")
    check(f"{how}: the arrow keys choose one", until(lambda: "bella" in look()["sel"], 4), look())
    time.sleep(0.5)
    key("Return")
    check(f"{how}: and Enter fills it in, without sending the form", filled("/field", "bella") and shut(), told[-3:])
    check(f"{how}: of these keys the page hears nothing", [h for h in heard() if "Down" in h or "Enter" in h] == [], heard())

    go(BANK + "/field")
    at = next(t["at"]["user"] for t in reversed(told) if "user" in t.get("at", {}))
    top = look()["top"]
    click(w, "user")
    l = opens()
    mouse(900, 700)
    shut()
    subprocess.run(["xdotool", "mousemove", str(at[0]), str(top + at[1]), "click", "1", "mousemove", str(int(l["x"] + 40)), str(int(l["y"] + 25)), "sleep", "0.12", "click", "1", "sleep", "0.05", "click", "1"], check=True)
    time.sleep(1)
    check(f"{how}: a click in its first moments does nothing", values("/field")[-1] == ["", ""] and look()["there"], (values("/field")[-1], look()))
    row("anna")
    check(f"{how}: a later one fills it in", filled("/field", "anna") and shut(), told[-3:])
    check(f"{how}: and it stays closed while the cursor is there", never())

    go(BANK + "/field")
    click(w, "pass")
    l = opens("bella")
    time.sleep(0.6)
    check(f"{how}: the field for the password has it too", l and under(l, "pass"), l)
    subprocess.run(["xdotool", "mousemove", "900", "600", "click", "5"], check=True)
    moved = until(lambda: (lambda n: n["there"] and n["y"] < l["y"] - 20 and n)(look()), 5)
    time.sleep(1.5)
    moved = look()
    check(f"{how}: it goes along when the page scrolls", moved["there"] and moved["y"] < l["y"] - 20 and under(moved, "pass"), (l["y"], moved, [t for t in told if "at" in t][-2:]))
    subprocess.run(["xdotool", "click", "--repeat", "8", "5"], check=True)
    check(f"{how}: and is never over the toolbar: out of sight is out of sight", shut())
    subprocess.run(["xdotool", "click", "--repeat", "12", "4"], check=True)
    check(f"{how}: it comes back with the field", opens("bella"))
    key("Escape")
    check(f"{how}: Escape closes it", shut())
    click(w, "user")
    check(f"{how}: for as long as the page is there", never())

    go(BANK + "/field")
    for _ in range(4): key("ctrl+plus")
    time.sleep(1)
    zoomed = 1280 / 1.1 ** 4
    told.clear()
    place = until(lambda: next((t["at"]["user"] for t in told if "user" in t.get("at", {})), None))
    mouse(place[0] * 1.1 ** 4, top + place[1] * 1.1 ** 4)
    l = opens()
    time.sleep(0.6)
    check(f"{how}: with a larger page it is at the field as well", l and under(l), l)
    w.shot("3-list-zoomed")
    zoomed = 0

    go(BANK + "/low")
    l = opens()
    check(f"{how}: with no room under the field it is above it, in the page", l and l["y"] + l["h"] <= l["at"]["y"] and l["y"] >= l["top"], l)
    w.shot("3-list-above")
    go(BANK + "/framed-own")
    l = opens(seconds=3)
    check(f"{how}: in a frame of the same site too", l and l["y"] > l["top"] + 60, l or look())
    w.shot("3-list-in-a-frame")
    go(OTHER + "/login")
    check(f"{how}: a site without a login gets none", never())
    go(BANK + "/signup")
    click(w, "mail")
    check(f"{how}: nor does a form for a new account", never())
    click(w, "pass")
    made = until(lambda: w.toolbar("const o = document.getElementById('passoffer'); return o.hidden ? '' : JSON.stringify([o.getBoundingClientRect().y, spots.fresh.y + spots.fresh.h + 4])"))
    check(f"{how}: there the suggested password is at the field", made and abs(json.loads(made)[0] - json.loads(made)[1]) < 2, made)
    time.sleep(0.5)
    w.shot("3-suggestion-at-the-field")

    go(BANK + "/step1")
    opens()
    row("bella")
    named = until(lambda: ["bella"] in values("/step1"), 6)
    key("Return")
    until(lambda: any(t.get("page") == "/step2" for t in told))
    l = opens("bella")
    check(f"{how}: a login in two steps: the name, and then the password, with that login first", named and l and l["says"].strip().startswith("bella"), l)
    w.shot("3-second-step")
    row("bella")
    check(f"{how}: which is filled in as well", until(lambda: ["Made-Up-Two"] in values("/step2"), 6), values("/step2"))

    go(BANK + "/steps")
    click(w, "user")
    opens()
    row("bella")
    until(lambda: values("/steps")[-1][0] == "bella", 6)
    key("Tab"), key("Tab"), key("space")  # (past the field that can't be seen)
    opens("bella")
    row("bella")
    check(f"{how}: also if the page stays the same one", until(lambda: ["Made-Up-Two"] in values("/steps"), 6), values("/steps"))

    go(BANK + "/login")
    opens()
    front("/passwords")
    w.toolbar("api('/api/tabs/split')")   # (the login, used before it, is in the right half)
    until(lambda: any(t["split"] == "right" for t in w.api("/api/tabs")["tabs"]))
    time.sleep(1)
    mouse(642 + 60, top + next(t["at"]["user"][1] for t in reversed(told) if "user" in t.get("at", {})))
    l = opens()
    check(f"{how}: in the right half of split view it is at its field there", l and l["x"] > 642, l or (look(), [(t["url"], t["active"], t["split"]) for t in w.api("/api/tabs")["tabs"]], [t for t in told if "at" in t][-2:]))
    w.shot("3-list-split")
    key("Escape")
    w.toolbar("api('/api/tabs/split')")

    front("/passwords")
    w.ask("lock")
    go(BANK + "/login")
    l = opens("Unlock to fill in your login")
    check(f"{how}: with a locked vault there is one row", l and "anna" not in l["says"], l)
    w.shot("3-list-locked")
    key("Down"), time.sleep(0.5), key("Return")
    asks = until(lambda: w.toolbar(f"return String({box}.querySelector('input') === document.activeElement && document.hasFocus())") == "true", 5)
    typed(MASTER)
    w.shot("3-list-unlock")
    key("Return")
    check(f"{how}: which asks for the master password right there", asks and opens("bella", 40), look())
    check(f"{how}: of which the page sees nothing", not leaked(MASTER) and values("/login")[-1] == ["", ""])
    row("anna")
    check(f"{how}: and then they are there", filled("/login", "anna"))

    front("/passwords")
    w.ask("settings", list=False)
    dot = lambda: w.toolbar("return String(document.getElementById('passbtn').classList.contains('there'))") == "true"
    check(f"{how}: on LiteWolf's own page the key has no dot", not dot())
    go(BANK + "/login")
    check(f"{how}: switched off, there is no list, and the key has a dot", never() and until(dot, 5))
    w.shot("3-key-with-a-dot")
    go(OTHER + "/login")
    check(f"{how}: but not on a site without a login", until(lambda: not dot(), 5))
    front("/passwords")
    w.ask("settings", list=True)
    w.ask("delete", id=w.ask("list", filter="bella")["logins"][0]["id"])


def wrong_then_right(w, how):
    """A wrong master password at the field, in the key's menu and on LiteWolf's own pages. Here the page is
    drawn as it usually is (the other parts switch that off), and has to stay in sight around the panel."""
    box = "document.getElementById('fieldlist')"
    front = lambda path: w.api("/api/tabs/activate?id=" + str(next(t["id"] for t in w.api("/api/tabs")["tabs"] if t["url"].endswith(path))))
    look = lambda at=box + ".querySelector('form')": json.loads(w.toolbar(f"const f = {at}; return JSON.stringify(f ? {{ says: f.querySelector('.pw-warn').textContent, off: f.querySelector('[type=submit]').disabled, text: f.querySelector('input').value, cursor: f.querySelector('input') === document.activeElement }} : {{}})"))

    def around(what, seconds=0.5):
        """Right of the panel, from the toolbar down, and at the very bottom there is nothing but the page; for so long."""
        seen, end = set(), time.time() + seconds
        while not seen or time.time() < end:
            seen.add(subprocess.run(["import", "-window", "root", "-crop", f"500x400+700+{top + 8}", "+repage", "-depth", "8", "-format", "%k %[hex:p{0,0}]", "info:"], capture_output=True, text=True).stdout.strip()[:8])
            seen.add(subprocess.run(["import", "-window", "root", "-crop", f"{width}x3+0+{height - 3}", "+repage", "-depth", "8", "-format", "%k %[hex:p{0,0}]", "info:"], capture_output=True, text=True).stdout.strip()[:8])
        check(f"{how}: the page is in sight around it: {what}", seen == {"1 206040"}, seen)

    def window():
        """The largest there is (a tip at the mouse is one too)."""
        ids = subprocess.run(["xdotool", "search", "--onlyvisible", "--name", "."], capture_output=True, text=True).stdout.split()
        said = [subprocess.run(["xdotool", "getwindowgeometry", "--shell", i], capture_output=True, text=True).stdout for i in ids]
        return max(([int(t.split(f"{k}=")[1].split()[0]) for k in ("WINDOW", "WIDTH", "HEIGHT")] for t in said if "HEIGHT=" in t), key=lambda g: g[1] * g[2])

    def opened():
        w.toolbar("fieldRows()[0].click()")
        return until(lambda: w.toolbar(f"return String({box}.querySelector('input') === document.activeElement && document.hasFocus())") == "true", 5)

    w.ask("lock")
    w.go(BANK + "/green")
    top = int(float(w.toolbar("return chromeH()")))
    wid, width, height = window()
    front("/green")
    time.sleep(0.5)
    click(w, "user")
    until(lambda: "Unlock to fill" in w.toolbar(f"return {box}.innerText"))
    around("the row to unlock")
    opened()
    around("the panel to unlock")
    for n, wait in ((1, 1), (2, 2), (3, 4)):
        typed("not that one"), key("Return")
        first = until(lambda: (lambda l: l.get("off") and "try again in" in l["says"] and l)(look()), 10) or look()
        check(f"{how}: wrong password {n}: it says how long to wait, the button is off, the field is empty and has the cursor", first.get("off") and first["text"] == "" and first["cursor"], first)
        if n == 3:
            w.shot("unlock-wrong")
            typed("x"), key("Return")
            less = until(lambda: "in 2 seconds" in look()["says"], 4)
            check(f"{how}: it counts down, and Enter does nothing meanwhile", less and look()["text"] == "x", look())
            key("BackSpace")
        around(f"after wrong password {n}", wait + 1.5)
        last = until(lambda: (lambda l: not l["off"] and l)(look()), 8) or look()
        check(f"{how}: then the message is plain and the button works", last["says"] == "That is not the master password." and not last["off"], last)
    for (width, height), what in (((width + 60, height - 90), "the window has another size"), ((width, height), "and the one before")):
        subprocess.run(["xdotool", "windowsize", str(wid), str(width), str(height)], check=True)
        time.sleep(0.8)
        around(what)
    w.toolbar(f"{box}.querySelector('input').focus()")
    typed(MASTER), key("Return")
    check(f"{how}: the right password opens it", until(lambda: "anna" in w.toolbar(f"return {box}.innerText"), 20))
    around("the list of logins")
    key("Escape")
    until(lambda: w.toolbar(f"return {box}.hidden") == "true", 5)
    around("closed with Escape")

    front("/passwords")
    w.ask("lock")
    w.go(BANK + "/green")
    front("/green")
    time.sleep(0.5)
    click(w, "user")
    until(lambda: "Unlock to fill" in w.toolbar(f"return {box}.innerText"))
    opened()
    subprocess.run(["xdotool", "mousemove", "900", "700", "click", "1"], check=True)
    check(f"{how}: a click on the page closes the panel", until(lambda: w.toolbar(f"return {box}.hidden") == "true", 5))
    around("closed with a click")

    # The same in the other places
    for where, form, run, ready in (("the key's menu", "document.querySelector('#menu form')", w.toolbar, lambda: w.panel()),
                                    ("the passwords page", "document.querySelector('#view form')", w.page, lambda: (front("/passwords"), w.see("Your passwords are locked"))),
                                    ("the import page", "document.querySelector('#pw form')", w.page, lambda: (w.own("/import"), w.see("Unlock your vault first")))):
        ready()
        said = json.loads(run(f"""const f = {form}, go = f.querySelector('[type=submit]'), seen = [], all = () => f.innerText;
          f.querySelector('input').value = 'not that one'; f.requestSubmit();
          for (let i = 0; i < 100 && !(seen.length && !go.disabled); i++) {{ await new Promise((r) => setTimeout(r, 50)); const t = (all().match(/in [0-9]+ second/) || [])[0]; if (t && go.disabled && !seen.includes(t)) seen.push(t); }}
          const after = all(); f.querySelector('input').value = {json.dumps(MASTER)}; f.requestSubmit(); return JSON.stringify([seen, after])"""))
        front("/passwords") if "page" not in where else None
        open_ = until(lambda: w.ask("state").get("state") == "unlocked", 20)
        check(f"{how}: {where}: it counts down there too, and the right password opens it", said[0] == ["in 1 second"] and "not the master password." in said[1] and "try again" not in said[1] and open_, said)
        w.ask("lock")
    w.close()


def playing(w, how):
    """A video with a blurred light behind it, while the toolbar has things to draw."""
    w.go(BANK + "/playing", wait=False)
    top = int(float(w.toolbar("return chromeH()")))
    played = lambda: [t["played"] for t in told if "played" in t][-1:] or [0]
    check(f"{how}: a video plays", until(lambda: played()[0] > 1, 20), told[-3:])
    me = next(t["id"] for t in w.api("/api/tabs")["tabs"] if t["active"])

    def look(what, seconds=4):
        """A strip through the video, from above its upper edge to below its lower one."""
        seen, begun, end = {}, played()[0], time.time() + seconds
        while time.time() < end:
            subprocess.run(["xdotool", "mousemove", str(100 + int(time.time() * 900) % 900), str(20 + int(time.time() * 7) % 2 * 42)])
            raw = subprocess.run(["import", "-window", "root", "-crop", f"1x380+800+{top + 90}", "+repage", "-depth", "8", "rgb:-"], capture_output=True).stdout
            video = [raw[i] > 200 and raw[i + 1] < 60 and raw[i + 2] > 200 for i in range(0, len(raw), 3)]
            at = (video.index(True) if True in video else -1, sum(video))
            seen[at] = seen.get(at, 0) + 1
        check(f"{how}: the video is whole and in its place: {what}", all(abs(a - 10) < 3 and abs(h - 360) < 3 for a, h in seen) and played()[0] > begun + 1, seen)

    look("the mouse goes over the toolbar")
    w.api("/api/tabs/new?url=" + quote("http://192.0.2.1/", safe=""))  # (never answers)
    w.api(f"/api/tabs/activate?id={me}")
    time.sleep(0.5)
    look("another tab is loading")
    w.toolbar("$('dimmore').click()")
    time.sleep(0.5)
    look("a panel is open")
    w.toolbar("$('dimmore').click()")
    subprocess.run(["xdotool", "mousemove", "900", "700"], check=True)


def unlocking():
    w = LiteWolf(drawn=True)
    try:
        first_use(w, "unlock")
        playing(w, "playing")
        w.api("/api/tabs/activate?id=" + str(next(t["id"] for t in w.api("/api/tabs")["tabs"] if t["url"].endswith("/passwords"))))
        wrong_then_right(w, "unlock")
    finally:
        w.end()


def private(w, how):
    w.api("/api/window/private?url=" + quote(BANK + "/login", safe=""))
    told.clear()
    there = until(lambda: w.toolbar("return !!document.getElementById('passbtn') && !!state", sub="private/") == "true", 60)
    until(lambda: any("bridge" in t for t in told), 30)
    time.sleep(1.5)
    check(f"{how}: a private window is locked for itself", there and w.toolbar("return (await wlVault('panel')).state", sub="private/") == "locked")
    subprocess.run(["xdotool", "mousemove", "900", "800", "click", "1"], check=True)
    key("Tab"), typed("priv"), key("Tab"), typed("Made-Up-Private"), key("Return")
    sent = until(lambda: any(t.get("page") == "/welcome" for t in told))
    check(f"{how}: and never offers to save", sent and w.offer(sub="private/", seconds=5) == "", told[-2:])
    w.shot(f"{how}-9-private")
    w.toolbar("api('/api/window/close')", sub="private/", seconds=5)


def importing(w, how):
    fixture = json.load(open(HERE + "/../../rust/wl-import/tests/real.json"))["firefox"]["162 primary"]
    home = w.dir + "/home/.mozilla/firefox"
    os.makedirs(home + "/p.default")
    open(home + "/profiles.ini", "w").write("[Profile0]\nName=default\nIsRelative=1\nPath=p.default\n")
    db = sqlite3.connect(home + "/p.default/key4.db")
    db.executescript("CREATE TABLE metaData (id PRIMARY KEY, item1, item2); CREATE TABLE nssPrivate (id PRIMARY KEY, a11, a102);")
    b = lambda k: bytes.fromhex(fixture[k])
    db.execute("INSERT INTO metaData VALUES ('password', ?, ?)", (b("salt"), b("check")))
    db.execute("INSERT INTO nssPrivate VALUES (1, ?, ?)", (b("key"), b("key_name")))
    db.commit(), db.close()
    json.dump({"logins": fixture["logins"]}, open(home + "/p.default/logins.json", "w"))
    db = sqlite3.connect(home + "/p.default/places.sqlite")  # (by which a profile is known)
    db.executescript("CREATE TABLE moz_places (id INTEGER PRIMARY KEY, url, title, last_visit_date); CREATE TABLE moz_bookmarks (id INTEGER PRIMARY KEY, type, fk, parent, position, title, dateAdded, guid);")
    db.commit(), db.close()

    w.own("/import")
    check(f"{how}: the import page finds the other browser", w.see("The passwords saved in this browser"))
    w.shot(f"{how}-10-import")
    w.press("Look for passwords", "tab", "#pw")
    check(f"{how}: it asks for that browser's primary password", w.see("primary password"))
    w.page("document.querySelector('#pw input').value = 'open sesame'; document.querySelector('#pw form').requestSubmit()")
    check(f"{how}: and says how many there are, before storing any", w.see("2 logins found in Firefox. Nothing is stored yet"), w.page("return document.getElementById('pw').innerText"))
    w.press("Store", "tab", "#pw")
    check(f"{how}: the logins of Firefox are in the vault", w.see("2 logins added"))

    open(w.dir + "/export.csv", "w").write('type,name,url,email,username,password,note,totp,createTime,modifyTime,vault\n'
        'login,One,https://one.test,,ann,Made-Up-Changed,,,1700000000,1700000001,Personal\n'
        f'login,Shop,"https://shop.test, https://www.shop.test",zoe@shop.test,,Made-Up-One,a note,GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ,1700000000,1700000001,Personal\nnote,A note,,,,,text,,1,1,Personal\n')
    w.press("Import from somewhere else", "tab", "#pw")
    w.press("Choose a file", "tab", "#pw")
    check(f"{how}: a file of Proton Pass is read", w.see("2 logins found in export.csv"), w.page("return document.getElementById('pw').innerText"))
    w.press("Store", "tab", "#pw")
    check(f"{how}: one of them is there with another password, and you are asked", w.see("1 login is in your vault with another password") and w.see("1 login added"), w.page("return document.getElementById('pw').innerText"))
    w.shot(f"{how}-11-import-conflict")
    w.press("Keep both", "tab", "#pw")
    w.see("Delete the file")
    w.press("Delete the file", "tab", "#pw")
    check(f"{how}: the file is deleted when you say so", w.see("The file is deleted") and not os.path.exists(w.dir + "/export.csv"))
    w.own("/passwords")
    w.see("Shop")
    shop = w.ask("list", filter="shop")["logins"][0]
    got = w.ask("details", id=shop["id"])
    check(f"{how}: with its address, note and one-time codes", shop["username"] == "zoe@shop.test" and len(shop["urls"]) == 2 and got.get("notes") == "a note" and len((got.get("code") or {}).get("text", "")) == 6, f"{shop} {got}")
    check(f"{how}: and both of the other", len(w.ask("list", filter="one.test")["logins"]) == 2)


def many_more(w, how):
    """There is a copy, but it is of before this import."""
    check(f"{how}: there is a copy from before", bool(w.ask("recovery").get("copied")))
    open(w.dir + "/export.csv", "w").write("name,url,username,password\n" + "".join(f"More {i},https://more{i}.test,ann,Made-Up-App\n" for i in range(12)))
    w.own("/import")
    w.see("Choose a file")
    w.press("Choose a file", "tab", "#pw")
    w.see("12 logins found")
    w.press("Store", "tab", "#pw")
    check(f"{how}: after an import, a backup folder is suggested, or a copy", w.see("12 logins added") and w.see("Choose a backup folder") and w.see("Save a single copy"))
    w.shot("kit-6-after-import")
    w.page("document.querySelector('a[href=\"/passwords#recovery\"]').click()")
    check(f"{how}: and the older copy is said to be too old", w.see("Your last encrypted copy is from") and w.see("changes since."), w.page("return document.body.innerText"))
    w.page("scrollTo(0, 0)")
    w.shot("kit-7-reminder-old-copy")


def backing_up(w, how, recovery):
    """Backup sync: into a folder by itself, into the second one while the first is away, and back."""
    first, second = (w.dir + "/" + d for d in ("stick", "cloud"))
    name, before = "litewolf-backup.wolfvault", "litewolf-backup-previous.wolfvault"
    os.mkdir(first), os.mkdir(second)
    choose = lambda folder: open(w.dir + "/folder", "w").write(folder)
    there = lambda folder: sorted(os.listdir(folder))
    data = lambda folder: open(f"{folder}/{name}", "rb").read() if name in os.listdir(folder) else b""
    says = lambda text: until(lambda: text in w.page("return (document.getElementById('sync-says') || {}).innerText || ''"), 15)
    at = lambda: w.page("document.getElementById('backup').scrollIntoView({ block: 'center' })")
    logins = lambda: w.ask("recovery")["logins"]

    def press(text, label=""):
        w.page(f"[...document.querySelectorAll('#backup button')].find((b) => {json.dumps(label)} ? b.getAttribute('aria-label') === {json.dumps(label)} : b.textContent === {json.dumps(text)}).click()")

    at()
    w.shot("sync-1-before")
    open(first + "/" + name, "wb").write(b"something else")  # (not ours: it stays)
    choose(first)
    press("Choose a folder")
    check(f"{how}: a backup folder gets one at once, next to what isn't ours", says("Saved today") and says("litewolf-backup-2.wolfvault") and there(first) == ["litewolf-backup-2.wolfvault", name] and data(first) == b"something else", there(first))
    shutil.rmtree(first), os.mkdir(first)
    w.ask("add", title="New one", urls=["https://new.test"], username="ann", password="Made-Up-App")
    check(f"{how}: a change is backed up by itself", until(lambda: there(first) == [name], 15), there(first))
    check(f"{how}: with nothing readable in it, and for you only", os.stat(f"{first}/{name}").st_mode & 0o77 == 0 and not any(t.encode() in data(first) for t in SECRETS + [recovery, "New one", "ann"]))
    check(f"{how}: no reminder any more", w.page("return !document.getElementById('remind')") == "true")
    choose(second)
    press("", "Choose a second folder")
    until(lambda: w.page("return String(document.querySelectorAll('#backup .list-row').length)") == "5", 5)
    at()
    w.shot("sync-2-on")
    old = data(first)
    os.rename(first, first + "-away")
    w.ask("add", title="New two", urls=["https://two.test"], username="ann", password="Made-Up-App")
    check(f"{how}: while the folder is away, the second one gets it, and that is said", until(lambda: there(second) == [name], 15) and says("The first folder isn\u2019t there. Saved to the second folder"), w.page("return document.getElementById('sync-says').innerText"))
    check(f"{how}: and the first one isn't made", not os.path.exists(first))
    at()
    w.shot("sync-3-second")
    os.rename(first + "-away", first)
    check(f"{how}: once it is back, it gets the newest too, and keeps the one before", until(lambda: there(first) == [before, name], 15) and open(f"{first}/{before}", "rb").read() == old and says("Saved today"), there(first))
    kept = [data(first), data(second)]
    for d in (first, second):
        os.rename(d, d + "-away")
    w.ask("add", title="New three", urls=["https://three.test"], username="ann", password="Made-Up-App")
    check(f"{how}: with both away, the page says since when", says("Not saved since"), w.page("return document.getElementById('sync-says').innerText"))
    at()
    w.shot("sync-4-failed")
    press("Back up now")
    for d in (first, second):
        os.rename(d + "-away", d)
    until(lambda: data(first) != kept[0], 15)
    w.ask("backup_every", every="off")
    newest = data(first)
    w.ask("update", id=w.ask("list", filter="New three")["logins"][0]["id"], notes="later")
    time.sleep(3)
    check(f"{how}: switched off, it does nothing by itself", data(first) == newest and data(second) == kept[1])
    press("Back up now")
    check(f"{how}: but by hand", until(lambda: data(first) != newest, 15))

    # Everything is lost but this folder and the key.
    choose("")
    n, chosen = logins(), "restore.wolfvault"
    b = LiteWolf(file=chosen)
    try:
        b.own("/passwords")
        b.see("Create the vault")
        shutil.copy(f"{first}/{name}", b.dir + "/" + chosen)
        b.press("Restore from an encrypted copy", "tab", "#view")
        b.press("Choose the file", "tab", "#view")
        b.see(chosen)
        b.page(f"document.getElementById('whole').value = {json.dumps(recovery)}; document.querySelectorAll('input[type=password]').forEach((i) => i.value = 'words for the new one'); document.querySelector('form').requestSubmit()")
        check(f"{how}: the backup and the key bring all back on a new computer", b.see("New three", 60) and b.ask("recovery").get("logins") == n, b.ask("recovery"))
        open(b.dir + "/folder", "w").write(first)
        b.page("document.querySelector('#backup button').click()")
        check(f"{how}: which goes on in the same folder, with the same file", until(lambda: open(f"{first}/{before}", "rb").read() == open(b.dir + "/" + chosen, "rb").read(), 15) and there(first) == [before, name], there(first))
        b.page("document.querySelector('#backup a').click()")
        check(f"{how}: 'Restore from a backup' leads to the import with the copy", b.see("Choose your backup") and b.page("return location.pathname") == "/import")
        b.shot("sync-5-restore")
        b.close()
    finally:
        b.end()
    w.ask("backup_every", every="change")


def the_rest(w, how, recovery):
    w.page("[...document.querySelectorAll('button.list-row')].find((b) => b.textContent.includes('Shop')).click()")
    w.see("One-time code")
    w.shot(f"{how}-12-list")
    shop = w.ask("list", filter="shop")["logins"][0]["id"]
    w.ask("copy", id=shop)
    def clip():
        if not shutil.which("xclip"):
            return None
        try:
            return subprocess.run(["xclip", "-o", "-selection", "clipboard"], capture_output=True, text=True, timeout=3).stdout
        except subprocess.TimeoutExpired:
            return "no answer"  # (xclip waits for ever if the clipboard is cleared just while it asks)

    if clip() is not None:
        check(f"{how}: copied to the clipboard", clip() == "Made-Up-One")
        check(f"{how}: and off it after half a minute", until(lambda: clip() == "", 36))
    said = w.ask("export", master=MASTER)
    file = said.get("file", "")
    check(f"{how}: an export is a file that only you can read", os.path.isfile(file) and os.stat(file).st_mode & 0o77 == 0 and "Made-Up-Changed" in open(file).read(), said)
    if file:
        os.remove(file)
    check(f"{how}: it needs the master password", w.ask("export", master="not that one").get("error") in ("wrong", "wait"))
    time.sleep(1.5)
    w.ask("lock")
    check(f"{how}: locked, the page shows that", w.see("Your passwords are locked"))
    w.page(f"showRecovery(); document.getElementById('whole').value = {json.dumps(recovery)}; document.querySelectorAll('form input[type=password]').forEach((i) => i.value = 'another made up one'); document.querySelector('form').requestSubmit()")
    check(f"{how}: the recovery key opens it", w.see("My bank", 60), w.page("return document.body.innerText"))
    # Another own page may not ask, and nothing of it is reachable over HTTP
    w.own("/settings")
    check(f"{how}: other pages of LiteWolf may not ask", w.ask("list", filter="").get("error") == "refused")
    check(f"{how}: nor is there a way over HTTP", all(not w.api(p) for p in ("/api/vault", "/api/passwords", "/api/passwords/list")))
    w.close()
    log, here = open(w.dir + "/log").read(), []
    for f in glob.glob(w.dir + "/data/**", recursive=True) + [w.dir + "/log"]:
        if os.path.isfile(f) and "/webview/" not in f:
            data = open(f, "rb").read()
            here += [(f, s) for s in SECRETS + [recovery] if s.encode() in data]
    check(f"{how}: no password is in a file or in what it printed", not here, here)
    check(f"{how}: nothing went wrong on the way", "panicked" not in log and "CRITICAL" not in log, [l for l in log.splitlines() if "panicked" in l or "CRITICAL" in l][:3])


def damaged(w, how):
    """(the_rest closed it)"""
    with open(w.dir + "/data/vault/vault", "r+b") as f:
        f.seek(-20, 2)
        f.write(b"\0" * 20)
    w.start()
    w.own("/passwords")
    w.see("Your passwords are locked")
    w.page("document.getElementById('master').value = 'another made up one'; document.querySelector('form').requestSubmit()")
    check(f"{how}: a damaged vault is said to be that", w.see("The file with your passwords is damaged", 40), w.page("return document.body.innerText"))
    w.shot("kit-8-damaged")
    w.press("Restore from an encrypted copy", "tab", "form")
    check(f"{how}: a copy can be restored there too", w.see("You need two things"))
    w.press("Back", "tab", "form")
    w.see("The file with your passwords is damaged")
    w.press("Use the one before", "tab", "form")
    w.see("Your passwords are locked")
    w.page("document.getElementById('master').value = 'another made up one'; document.querySelector('form').requestSubmit()")
    check(f"{how}: and the one before it opens", w.see("My bank", 40), w.page("return document.body.innerText"))
    w.ask("settings", lock_minutes=1)
    w.page("""const id = (await wlVault('list', { filter: 'shop' })).logins[0].id; setInterval(() => wlVault('code', { id }).catch(() => {}), 5000)""")
    check(f"{how}: it locks when it isn't used, also while a one-time code is shown", w.ask("state").get("state") == "unlocked" and until(lambda: w.ask("state").get("state") == "locked", 80))
    w.close()


def move_to_the_service(socket):
    w = LiteWolf()
    try:
        first_use(w, "before")
        w.close()
        w.socket = w.env["WOLFLITE_TEST_VAULT"] = socket
        w.start()
        w.own("/passwords")
        check("move: a vault from before the service is noticed", w.see("There is an older vault of yours"))
        w.press("Move it", "tab", "#move")
        w.page(f"const i = document.querySelectorAll('#move input'); i[0].value = {json.dumps(MASTER)}; i[1].value = i[2].value = 'words for the service'; document.querySelector('#move form').requestSubmit()")
        check("move: the new vault gives its recovery key", w.see("Save your recovery key", 60), w.page("return document.body.innerText"))
        all = w.ask("list", filter="")["logins"]
        check("move: everything is there, and the old one is gone", [l["title"] for l in all] == ["My bank"] and w.ask("show", id=all[0]["id"]).get("password") == "Made-Up-One" and not os.path.exists(w.dir + "/data/vault"), all)
        w.close()
    finally:
        w.end()


def in_process():
    w = LiteWolf()
    try:
        recovery = first_use(w, "alone")
        folder_tip(w)
        after_a_restart(w, "alone")
        recovery_kit(w, "alone", recovery)
        filling(w, "alone")
        saving(w, "alone")
        suggesting(w, "alone")
        at_the_field(w, "alone")
        private(w, "alone")
        importing(w, "alone")
        many_more(w, "alone")
        backing_up(w, "alone", recovery)
        the_rest(w, "alone", recovery)
        damaged(w, "alone")
    finally:
        w.end()


def with_the_service():
    d = tempfile.mkdtemp(prefix="wl-svc-")
    os.mkdir(d + "/state", 0o700)

    def run():
        with open(d + "/device", "w") as f:  # (it takes the file away once it has read it)
            f.write("key\n" + "5a" * 32 + "\n")
        os.chmod(d + "/device", 0o600)
        return subprocess.Popen([SERVICE, "--socket", d + "/socket", "--state", d + "/state", "--device", d + "/device"])

    service = run()
    until(lambda: os.path.exists(d + "/socket"))
    move_to_the_service(d + "/socket")
    service.terminate(), service.wait()
    shutil.rmtree(d + "/state"), os.mkdir(d + "/state", 0o700)
    if os.path.exists(d + "/socket"):
        os.remove(d + "/socket")
    service = run()
    until(lambda: os.path.exists(d + "/socket"))
    w = LiteWolf(d + "/socket")
    try:
        first_use(w, "service")
        check("service: nothing of the vault is in LiteWolf's own folder", not os.path.exists(w.dir + "/data/vault"))
        after_a_restart(w, "service")
        filling(w, "service")
        # It goes away: that is said, and no other vault is made.
        service.terminate()
        service.wait()
        w.own("/passwords")
        said = w.ask("list", filter="")
        check("service: when it is gone, nothing is shown", said.get("error") in ("locked", "no_service"), said)
        check("service: and the page says so", w.see("doesn't answer", 30), w.page("return document.body.innerText"))
        w.shot("service-7-gone")
        check("service: no weaker vault is made instead", not os.path.exists(w.dir + "/data/vault"))
        w.close()
    finally:
        w.end()
        if service.poll() is None:
            service.kill()
        shutil.rmtree(d, ignore_errors=True)


for part in (unlocking,) if "--unlock" in sys.argv else (in_process, unlocking, with_the_service)[2 * ("--service" in sys.argv):]:
    try:
        part()
    except Exception as e:
        import traceback
        traceback.print_exc()
        check(f"{part.__name__} runs to its end", False, e)
print("SMOKE FAILED" if fails else "SMOKE OK", fails)
sys.exit(bool(fails))
