#!/usr/bin/env python3
"""Headless test of the icons in tabs (wolf-shell/assets/icon.js, wl-demo/src/tab_icon.rs, setFav in
chrome.html): a tab shows the icon its page declares, a hostile page can do nothing with it, and
nothing of a private window's is left on disk or goes around Tor.

Run under `xvfb-run -a -s "-screen 0 1440x900x24" dbus-run-session --`, like smoke.sh:
    smoke-icons.py <path-to-wolf-shell> [<folder for screenshots>]
Needs xdotool and ImageMagick. Brings its own websites, a stand-in for Tor, and a home folder."""
import http.server, json, os, re, shutil, socket, ssl, struct, subprocess, sys, tempfile, threading, time, zlib
from urllib.parse import parse_qsl, quote, urlsplit
from urllib.request import ProxyHandler, build_opener

SHOTS = sys.argv[2] if len(sys.argv) > 2 else None
direct = build_opener(ProxyHandler({}))  # (never by way of a proxy)
fails = 0


def check(what, ok, more=""):
    global fails
    fails += not ok
    print(("PASS: " if ok else "FAIL: ") + what + ("" if ok or more == "" else f"  ({more})"), flush=True)


def until(f, seconds=10):
    end = time.time() + seconds
    while not (r := f()) and time.time() < end:
        time.sleep(0.1)
    return r


# ---------------------------------------------------------------- the websites
MARK = "MARK-of-a-page-nobody-may-find"


def png(size, rgb):
    row = b"\0" + bytes(rgb) * size
    part = lambda kind, data: struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    return b"\x89PNG\r\n\x1a\n" + part(b"IHDR", struct.pack(">IIBBBBB", size, size, 8, 2, 0, 0, 0)) + part(b"tEXt", b"Comment\0" + MARK.encode()) + part(b"IDAT", zlib.compress(row * size)) + part(b"IEND", b"")


RED, GREEN, BLUE, YELLOW, MAGENTA, CYAN = (255, 0, 0), (0, 255, 0), (0, 0, 255), (255, 255, 0), (255, 0, 255), (0, 255, 255)
SVG = '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><rect width="10" height="10" fill="#00f"/></svg>'
# A small file that takes minutes to draw: ten times ten times ...
BOMB = '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10" width="10" height="10"><defs><g id="a0"><rect width="9" height="9" fill="red" opacity=".5"/></g>' \
    + "".join(f'<g id="a{i}">' + f'<use href="#a{i - 1}"/>' * 10 + "</g>" for i in range(1, 8)) + '</defs><use href="#a7"/></svg>'
FILES = {"/green.png": png(48, GREEN), "/red16.png": png(16, RED), "/cyan32.png": png(32, CYAN), "/yellow256.png": png(256, YELLOW), "/favicon.ico": png(48, MAGENTA), "/huge.png": png(2100, RED),
         "/blue.svg": SVG.encode(), "/bomb.svg": BOMB.encode()}
endless = []  # (when a picture without an end began, and when LiteWolf had enough)
asked, came_from, cookies = [], set(), []  # (host, path) of every request, the ports of the other side, and which brought a cookie


class Site(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    pages = {}

    def log_message(self, *a): pass

    def do_GET(self):
        u, host = urlsplit(self.path), self.headers.get("host", "")
        asked.append((host, self.path))
        came_from.add(self.client_address[1])
        if self.headers.get("cookie"):
            cookies.append((host, self.path))
        if u.path == "/endless.png":
            return self.endless()
        code, more, kind = 200, {}, "text/html; charset=utf-8"
        if u.path == "/redirect":
            out, code, more = b"", 302, {"Location": dict(parse_qsl(u.query))["to"]}
        elif u.path == "/favicon.ico" and ".hop." in host:
            out, kind = FILES["/bomb.svg"], "image/svg+xml"
        elif u.path == "/favicon.ico" and host.startswith("leads-away."):
            out, code, more = b"", 302, {"Location": f"http://127.0.0.1:{OTHER}/red16.png?favicon"}
        elif u.path == "/favicon.ico" and host.startswith("none."):
            out, code = b"", 404
        elif u.path in FILES or u.path.startswith("/flip/"):
            out, kind = FILES.get(u.path) or FILES["/green.png"], "image/svg+xml" if u.path.endswith(".svg") else "image/png"
            more = {"Cache-Control": "max-age=9999", "Set-Cookie": "icon=1"}
        elif u.path in self.pages:
            out = f"<!doctype html><title>{u.path}</title><!-- {MARK} -->{self.pages[u.path]}".encode()
        else:
            out, code = b"no", 404
        self.send_response(code)
        for k, v in {"Content-Type": kind, "Content-Length": str(len(out) + (99 if u.path == "/slow" else 0)), "Cache-Control": "max-age=9999", **more}.items():
            self.send_header(k, v)
        self.end_headers()
        try:
            self.wfile.write(out)
            if u.path == "/slow":
                self.wfile.write(b" " * 90)
                time.sleep(12)
                self.wfile.write(b" " * 9)
        except OSError:
            self.close_connection = True  # (LiteWolf went on to something else)

    def endless(self):
        self.close_connection = True
        self.send_response(200)
        self.send_header("Content-Type", "image/png")
        self.end_headers()
        endless.append(time.time())
        try:
            self.wfile.write(FILES["/green.png"][:41])
            while time.time() < endless[0] + 40:
                self.wfile.write(b"\0" * 9999)
                time.sleep(0.1)
        except OSError:
            endless.append(time.time())


def serve(tls=None):
    s = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site)
    if tls:
        s.socket = tls.wrap_socket(s.socket, server_side=True, do_handshake_on_connect=False)
    s.daemon_threads = True
    threading.Thread(target=s.serve_forever, daemon=True).start()
    return s.server_port


PORT, OTHER = serve(), serve()
W = f"http://127.0.0.1:{PORT}"
# (these names are this computer as well, but LiteWolf keeps such tabs)
named = lambda name: f"http://{name}.localhost:{PORT}"
link = lambda href, more="": f'<link rel="icon" href="{href}" {more}>'
P = Site.pages
P |= {
    "/png": link("/green.png"), "/shortcut": '<link rel="Shortcut Icon" href="/green.png">',
    "/several": link("/red16.png", 'sizes="16x16"') + link("/blue.svg", 'type="image/svg+xml" sizes="any"') + link("/yellow256.png", 'sizes="256x256"'),
    "/sizes": link("/red16.png", 'sizes="16x16"') + link("/cyan32.png", 'sizes="32x32"') + link("/yellow256.png", 'sizes="256x256"') + '<link rel="apple-touch-icon" href="/red16.png" sizes="32x32">',
    "/none": "<p>none", "/gone": link("/not-there.png"), "/next": link("/red16.png", 'sizes="16x16"') + link("/cyan32.png", 'sizes="32x32"') + link("/not-there.svg"), "/next-kind": link("data:image/avif;base64,AAAA", 'sizes="32x32"') + link("/yellow256.png"),
    "/body": link("/green.png") + "<p>x<script>setTimeout(()=>{const l=document.createElement('link');l.rel='icon';l.href='/blue.svg';document.body.append(l);setTimeout(()=>{l.href='/x.svg';l.href='/cyan32.png';document.querySelector('link').remove()},4000)},6000)</script>",
    "/head": link("/green.png") + "<script>setTimeout(()=>{const h=document.createElement('head');h.innerHTML='<link rel=icon href=/yellow256.png>';document.head.replaceWith(h)},4000)</script>",
    "/soon": link("/green.png", "id=i") + "<script>addEventListener('DOMContentLoaded',()=>setTimeout(()=>{i.href='/cyan32.png'},50))</script>",
    "/hop": "<script>setTimeout(()=>{const n=+location.hostname.match(/^h(\\d+)/)[1];location.href=location.href.replace(/h\\d+/,'h'+(n+1))},6000)</script>", "/huge": link("/huge.png"),
    "/swap": link("/green.png", "id=i") + "<script>setTimeout(()=>{i.href='/cyan32.png'},4000)</script>",
    "/app": link("/green.png", "id=i") + "<script>setTimeout(()=>{history.pushState(0,'','/app/next');i.remove();document.head.insertAdjacentHTML('beforeend','<link rel=icon href=/yellow256.png>')},4000)</script>",
    "/data": link("data:image/svg+xml," + quote(SVG), "id=i"),
    "/framing": link("/green.png") + f"<iframe src='http://localhost:{PORT}/framed'></iframe>",
    "/framed": link("/red16.png") + f"<script>setInterval(()=>{{for(const p of ['http://127.0.0.1:{PORT}','http://localhost:{PORT}',''])try{{webkit.messageHandlers.ipc.postMessage('wlicon'+p+'\\n'+p+'/red16.png')}}catch(e){{}}"
               "try{webkit.messageHandlers.wlIcon.postMessage('wlicon'+p+'\\n'+p+'/red16.png');new Image().src='/reached'}catch(e){}},200)</script>",
    **{f"/opener{n}": link("/green.png") + f"<div style='position:fixed;inset:0;background:#ddd' onclick=\"open('/pop?{n}','{n}','{how}width=300,height=300')\">click" for n, how in ((1, ""), (2, "noopener,"))},
    "/pop": link("/red16.png") + "<script>setTimeout(close,3000)</script>", "/plain": link("/green.png") + "<p>plain",
    "/flips": link("/green.png", "id=i") + "<script>let n=0;const t=setInterval(()=>{i.href='/flip/'+n++ +'.png'},10);setTimeout(()=>clearInterval(t),6000)</script>",
    **{f"/build{n}": link("/red16.png", "id=i") + f"<script>addEventListener('load',()=>setTimeout(()=>{{i.href='{to}'}},100))</script>" for n, to in enumerate(["/cyan32.png?%d" % n for n in range(9)] + ["/yellow256.png"])},
    "/endless": link("/endless.png"),
    "/slow": "<p>on its way", "/bomb": link("/bomb.svg"),
    "/long-address": "<script>history.replaceState(0,'','/?'+'x'.repeat(70000));for(let i=0;i<5;i++)webkit.messageHandlers.ipc.postMessage('x')</script>",
    "/no-text": "<script>let a=[];for(let i=0;i<200000;i++)a=[a];try{webkit.messageHandlers.ipc.postMessage(a)}catch(e){}try{webkit.messageHandlers.ipc.postMessage({toString:1})}catch(e){}</script>",
}
HOSTILE = {
    "javascript": "javascript:alert(1)", "file": "file:///etc/hostname", "blob": f"blob:{W}/0-0", "own": "wolf://localhost/wolf-mark.svg", "about": "about:blank",
    "other-port": f"http://127.0.0.1:{OTHER}/red16.png", "other-name": f"http://localhost:{OTHER}/red16.png", "ipv6": f"http://[::1]:{OTHER}/red16.png", "ipv4-in-ipv6": f"http://[::7f00:1]:{OTHER}/red16.png", "nat64": f"http://[64:ff9b::7f00:1]:{OTHER}/red16.png", "decimal": f"http://2130706433:{OTHER}/red16.png",
    "user": f"http://x@localhost:{OTHER}/red16.png", "html": "data:text/html,<p>x", "too-long": "data:image/png," + "A" * 102400,
    "quote": f'http://localhost:{OTHER}/"onload="x.png', "ad": "http://www.google-analytics.com/red16.png",
}
for name, address in HOSTILE.items():
    P["/bad-" + name] = "<script>const l=document.createElement('link');l.rel='icon';l.href=" + json.dumps(address).replace("<", "\\u003c") + ";document.head.append(l)</script>"

# ---------------------------------------------------------------- LiteWolf
T = tempfile.mkdtemp(prefix="wl-icons-")
NAME = f"wolf-icons-{os.getpid()}"
BIN = f"{T}/{NAME}"
ENGINE = "wolf-shell"  # what the web engine's own folders are called; up to 0.4.3 it was the name of the file
shutil.copy(sys.argv[1], BIN)
DATA = T + "/data"
for d in ("home", "cache", "data", "tmp"):
    os.mkdir(f"{T}/{d}")
os.mkdir(T + "/run", 0o700)
json.dump({"remember_tabs": True, "restore_tabs": True, "update_check": False}, open(DATA + "/settings.json", "w"))
env = {k: v for k, v in os.environ.items() if k not in ("WOLFLITE_PORT", "WOLFLITE_HIDDEN") and "proxy" not in k.lower()}
env |= {"HOME": T + "/home", "XDG_CACHE_HOME": T + "/cache", "XDG_RUNTIME_DIR": T + "/run", "TMPDIR": T + "/tmp", "WOLFLITE_DATA_DIR": DATA, "WEBKIT_DISABLE_SANDBOX_THISISSAFE": "1",
        "WEBKIT_DISABLE_DMABUF_RENDERER": "1", "LIBGL_ALWAYS_SOFTWARE": "1", "GDK_BACKEND": "x11"}
env["XDG_DATA_HOME"] = T + "/home/share"

# An encrypted website. For LiteWolf only, its certificate is among those the system trusts.
TRUSTED = "/etc/ssl/certs/ca-certificates.crt"
subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "9", "-subj", "/CN=test", "-addext", "subjectAltName=DNS:secure.localhost,DNS:leads-away.localhost",
                "-keyout", T + "/key.pem", "-out", T + "/cert.pem"], check=True, capture_output=True)
tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
tls.load_cert_chain(T + "/cert.pem", T + "/key.pem")
SECURE = serve(tls)
with open(T + "/trusted.pem", "w") as f:
    f.write(open(TRUSTED).read() + open(T + "/cert.pem").read())
open(T + "/trusting.py", "w").write(f"""import ctypes, os, sys
if ctypes.CDLL(None, use_errno=True).mount({(T + "/trusted.pem").encode()}, {TRUSTED.encode()}, None, 4096, None):
    sys.exit(os.strerror(ctypes.get_errno()))
os.execv(sys.argv[1], sys.argv[1:])
""")
TRUSTING = ["unshare", *([] if os.geteuid() == 0 else ["--map-current-user", "--keep-caps"]), "--mount", sys.executable, T + "/trusting.py"]
cannot = subprocess.run([*TRUSTING, "/bin/true"], capture_output=True, text=True).stderr
if cannot:
    TRUSTING = []


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class App:
    def __init__(self, *args):
        self.log = open(T + "/log", "w+")
        self.port = free_port()
        # (WOLFLITE_PORT: so that it doesn't look for an earlier version on 8090 and hand over to that)
        self.p = subprocess.Popen([*TRUSTING, BIN, *args], env=env | {"WOLFLITE_TEST_HTTP": str(self.port), "WOLFLITE_PORT": str(free_port())}, stdout=self.log, stderr=subprocess.STDOUT)
        if "--private" in args:  # (that takes any port, and says which)
            until(lambda: re.search(r"http://127\.0\.0\.1:(\d+)", self.said()), 40)
            self.port = int((re.search(r"http://127\.0\.0\.1:(\d+)", self.said()) or [0, 1])[1])
        self.up = until(lambda: self.tabs(), 40)
        time.sleep(3)  # (the window's first layout, and the tab that is made ahead of time)

    def said(self):
        with open(T + "/log") as f:
            return f.read()

    def api(self, path):
        try:
            return json.load(direct.open(f"http://127.0.0.1:{self.port}{path}", timeout=8))
        except Exception:
            return {}

    def tabs(self): return self.api("/api/tabs").get("tabs", [])
    def tab(self, i): return next((t for t in self.tabs() if t["id"] == i), {})
    def open(self, url): return self.api("/api/tabs/new?url=" + quote(url, safe="")).get("tab_id")
    def close(self, i): self.api(f"/api/tabs/close?id={i}")
    def go(self, i, url): self.api(f"/api/tabs/navigate?id={i}&url=" + quote(url, safe=""))
    def icons(self, i): return self.api(f"/api/tabs/icon?id={i}").get("icons")

    def end(self):
        self.api("/api/window/close")
        try:
            self.p.wait(15)
        except subprocess.TimeoutExpired:
            self.p.kill()
            self.p.wait()


def x(*a): return subprocess.run(["xdotool", *map(str, a)], capture_output=True, text=True).stdout.split()
def look(part, *how): return subprocess.run(f"import -window root png:- | convert png:- -crop {part} +repage {' '.join(how)}", shell=True, capture_output=True).stdout


def shot(name):
    if SHOTS:
        subprocess.run(f"import -window root png:- | convert png:- -crop 720x44+0+0 +repage -filter point -resize 400% '{SHOTS}/smoke-icons-{name}.png'", shell=True)


def boxes(rgb, part="1100x40+0+0"):
    """Where in the tab strip this colour is: the box around it, or None."""
    w = int(part.split("x")[0])
    px = look(part, "-depth", "8", "rgb:-")
    at = [(i // 3 % w, i // 3 // w) for i in range(0, len(px), 3) if all(abs(px[i + c] - rgb[c]) < 12 for c in range(3))]
    return at and (min(p[0] for p in at), min(p[1] for p in at), max(p[0] for p in at) + 1, max(p[1] for p in at) + 1)


SPOT = "16x16+0+0"  # where the icon of the second tab is


def shown():
    """The colour of that icon; "" if it has none: the globe or the wolf."""
    px = look(SPOT, "-depth", "8", "rgb:-")
    r, g, b = px[24 * 16 + 24:24 * 16 + 27] or (0, 0, 0)
    return {k: n for n, k in {"red": (1, 0, 0), "green": (0, 1, 0), "blue": (0, 0, 1), "yellow": (1, 1, 0), "magenta": (1, 0, 1), "cyan": (0, 1, 1)}.items()}.get(
        tuple(int(c > (max(r, g, b) + min(r, g, b)) / 2) for c in (r, g, b)), "") if max(r, g, b) - min(r, g, b) > 90 else ""


def grey_wolf():
    """Is the wolf in one colour there? (Where its cheek is, the globe is empty.)"""
    px = look(SPOT, "-depth", "8", "rgb:-")
    cheek, outside = px[3 * (6 * 16 + 4):][:3], px[3 * (15 * 16):][:3]
    return shown() == "" and len(cheek) == 3 and max(cheek) - min(cheek) < 40 and abs(cheek[1] - outside[1]) > 60


def sites_list():
    """Where WebKit writes down which sites want encryption (HSTS), for all windows."""
    return [os.path.join(d, f) for d, _, fs in os.walk(T + "/home") for f in fs if f.startswith("hsts")]


def left_behind(*where):
    r = subprocess.run(["grep", "-rlaE", f"{MARK}|marked-onion|/declared-in-private", *(f"{T}/{d}" for d in where)], capture_output=True, text=True)
    return r.stdout.split()


app = None
try:
    # ------------------------------------------------------------ what earlier versions left in the cache
    old = [f"{T}/cache/{NAME}/{d}/x" for d in ("WebKitCache", "CacheStorage")]
    kept = f"{T}/cache/{NAME}/other"
    for f in [*old, kept]:
        os.makedirs(os.path.dirname(f), exist_ok=True)
        open(f, "w").write("x")
    hsts = f"{T}/home/share/{NAME}/hsts-storage.sqlite"
    os.makedirs(os.path.dirname(hsts))
    open(hsts, "w").write(MARK)
    app = App()
    check("LiteWolf starts", app.up)
    check("... and so is the list of sites they shared, and there is a new one", until(lambda: os.path.exists(f"{T}/home/share/{ENGINE}/hsts-storage.sqlite"), 5) and not left_behind("home"), sites_list())
    check("the cache that private windows once shared is removed", not any(map(os.path.exists, old)) and os.path.exists(kept))

    # ------------------------------------------------------------ the declared icon is shown
    t = app.open(W + "/none")
    box = until(lambda: boxes(MAGENTA), 15) or (0, 0, 0, 0)
    check("none declared: /favicon.ico, 16 by 16", box[2] - box[0] == 16 == box[3] - box[1], box)
    SPOT = f"16x16+{box[0]}+{box[1]}"
    shot("favicon")
    showing = lambda url, color, seconds=12: (app.go(t, url), until(lambda: app.tab(t).get("url") == url, 5), until(lambda: shown() == color, seconds))[-1]
    for path, color, what in [("/png", "green", "a declared PNG"), ("/several", "blue", "of several, the SVG (with a viewBox only)"), ("/shortcut", "green", '"shortcut icon"'), ("/sizes", "cyan", "without an SVG the one of 32 px"),
                              ("/data", "blue", "a data: address"), ("/gone", "magenta", "a declared one that isn't there: /favicon.ico"),
                              ("/next", "cyan", "the best isn't there: the next best"), ("/next-kind", "yellow", "one of a kind that isn't accepted: the next best"), ("/huge", "magenta", "one that is too big: the same")]:
        check(what, showing(W + path, color), (shown(), app.icons(t)))
        shot(path[1:])
    showing(W + "/png", "green")
    check("nothing there at all: the wolf, in one colour", showing(named("none") + "/gone", "") and (named("none").split("//")[1], "/favicon.ico") in asked, shown())
    time.sleep(1)
    check("... and it stays", until(grey_wolf, 5) and boxes(MAGENTA) is not None)
    shot("wolf")
    app.go(t, "wolf://localhost/about")
    check("... and not on LiteWolf's own pages", until(lambda: app.tab(t).get("url") == "wolf://localhost/about", 5) and until(lambda: not grey_wolf(), 5))
    check("a page's icon before it changes", showing(W + "/swap", "green", 3.5), shown())
    check("... and after", until(lambda: shown() == "cyan", 12), (shown(), app.icons(t)))
    check("an app that goes to another view", showing(W + "/app", "green", 3.5) and until(lambda: app.tab(t).get("url") == W + "/app/next" and shown() == "yellow", 12), (shown(), app.tab(t)))
    check("one that is added to the body later", showing(named("body") + "/body", "green", 5) and until(lambda: shown() == "blue", 10), (shown(), app.icons(t)))
    check("... and then changed", until(lambda: shown() == "cyan", 10), (shown(), app.icons(t)))
    check("one in a head that is put in place of the first", showing(named("head") + "/head", "green", 3.5) and until(lambda: shown() == "yellow", 10), (shown(), app.icons(t)))
    late = []
    for n in range(4):
        app.go(t, named(f"soon{n}") + "/soon")
        until(lambda: app.tab(t).get("url") == named(f"soon{n}") + "/soon", 8)
        late.append(bool(until(lambda: shown() == "cyan", 3)))
    check("an icon that a script swaps right after loading is there within 3 s", all(late), late)
    showing(W + "/app", "green")
    until(lambda: shown() == "yellow", 12)
    showing(W + "/png", "green")
    app.api("/api/tabs/action?action=back")
    check("going back to it", until(lambda: shown() == "yellow", 12), (shown(), app.icons(t)))

    # ------------------------------------------------------------ and nothing else gets anywhere
    accepted = []
    for name in HOSTILE:
        here = named(name)  # (each is a site of its own, as one can only change its icon so often)
        showing(here + "/png", "green")
        app.go(t, f"{here}/bad-{name}")
        until(lambda: app.tab(t).get("url", "").endswith("bad-" + name), 5)
        if not until(lambda: app.icons(t) == [here + "/favicon.ico"] and shown() == "magenta", 5):
            accepted.append((name, app.icons(t)))
    check(f"{len(HOSTILE)} kinds of addresses are refused", not accepted, accepted)
    check("... and nothing was asked for there", not [a for a in asked if str(OTHER) in a[0]], asked[-9:])

    # (A plain one's may lead to another program on this computer, as any picture in it may.)
    leads = lambda to: "/redirect?to=" + quote(to, safe="")
    P["/leads-plain"] = link(leads(f"http://127.0.0.1:{OTHER}/cyan32.png?plain"))
    check("an icon that redirects", showing(named("leads") + "/leads-plain", "cyan"), (shown(), asked[-3:]))
    if cannot:
        print("NOT TESTED: icons of encrypted websites. No certificate can be trusted here: " + cannot.strip())
    else:
        S = f"https://secure.localhost:{SECURE}"
        P["/leads-on"] = link(leads(f"{S}/green.png"))
        P["/leads-down"] = link(leads(f"http://127.0.0.1:{OTHER}/red16.png?declared"))
        check("an encrypted website's icon that redirects to an encrypted one", showing(S + "/leads-on", "green"), (shown(), app.tab(t), asked[-3:]))
        shot("encrypted")
        check("... to an unencrypted one: /favicon.ico instead", showing(S + "/leads-down", "magenta"), (shown(), asked[-3:]))
        away = f"leads-away.localhost:{SECURE}"
        check("... and if that redirects to one as well: none", showing(f"https://{away}/leads-down", "") and until(lambda: (away, "/favicon.ico") in asked, 5), (shown(), asked[-3:]))
        time.sleep(2)
        check("... and nothing unencrypted was asked for", len([p for h, p in asked if h == away and p.startswith("/redirect")]) == 1 and not [a for a in asked if str(OTHER) in a[0] and "plain" not in a[1]], [a for a in asked if str(OTHER) in a[0]])

    showing(W + "/framing", "green")
    time.sleep(3)
    check("a frame can't set the icon", app.icons(t)[0] == W + "/green.png" and shown() == "green" and any(p == "/framed" for _, p in asked), app.icons(t))
    check("... nor reach the way there", not any(p == "/reached" for _, p in asked))

    for n in (1, 2):  # (the second has no opener)
        page = f"{named('opener')}/opener{n}"
        showing(page, "green")
        time.sleep(1)
        x("mousemove", 640, 600, "click", 1)
        there = until(lambda: any(p == f"/pop?{n}" for _, p in asked), 8)
        time.sleep(2)
        shot(f"window-{n}")
        check(f"a window that the page opens ({n}) doesn't set the icon", there and app.tab(t).get("url") == page and app.icons(t)[0] == named("opener") + "/green.png", (there, app.icons(t), app.tab(t)))
        until(lambda: not x("search", "--onlyvisible", "--name", "^/pop$"), 5)
    showing(W + "/none", "magenta")
    before = len([1 for _, p in asked if p.startswith("/flip/")])
    app.go(t, W + "/flips")
    time.sleep(3)
    first = app.tabs()[0]["id"]
    x("mousemove", 90, box[1] + 8, "click", 1)
    check("a page that changes its icon 100 times a second: tabs can still be clicked", until(lambda: app.tab(first).get("active"), 3), app.tabs())
    time.sleep(5)
    n = len([1 for _, p in asked if p.startswith("/flip/")]) - before
    # (the page itself loads none of them)
    check("... only a few of them are loaded, and the last one in the end", 1 <= n <= 5 and until(lambda: re.search(r"/flip/\d+\.png", app.icons(t)[0]), 5), (n, app.icons(t)))
    app.api(f"/api/tabs/activate?id={t}")

    for n in range(10):  # (each changes its icon once: more often than is allowed)
        app.go(t, named("builds") + f"/build{n}")
        until(lambda: app.tab(t).get("url", "").endswith(f"/build{n}"), 5)
        time.sleep(1)
    check("going quickly through pages that change their icons: it is that of the last one in the end", until(lambda: shown() == "yellow", 15), (shown(), app.icons(t)))
    showing(named("endless") + "/endless", "magenta", 25)
    check("a picture that never ends: after 10 s it is given up, for /favicon.ico", shown() == "magenta" and until(lambda: len(endless) > 1, 5) and endless[1] - endless[0] < 15, (shown(), endless))

    showing(W + "/png", "green")
    app.go(t, named("none") + "/slow")
    # (until something of the other site is there, the tab shows the page before it, and says so)
    going = until(lambda: (app.tab(t).get("going_to") or "").endswith("/slow"), 5)
    fits = lambda: shown() == ("" if app.tab(t).get("url", "").endswith("/slow") else "green")
    check("another site is still loading: the icon is that of the page that is there", going and until(fits, 1.5), (shown(), app.tab(t)))

    # (nothing but the toolbar's icons is ever given one here)
    check("icons neither send nor leave cookies", not cookies, cookies)

    # ------------------------------------------------------------ odd pages can't end LiteWolf
    for path, what in [("/long-address", "a page with an address of 70,000 characters"), ("/no-text", "messages that have no text")]:
        o = app.open(W + path)
        until(lambda: any(p == path for _, p in asked), 8)
        time.sleep(2)
        check(what + ": LiteWolf is still there", app.p.poll() is None and app.tabs(), app.p.returncode)
        app.close(o)

    # ------------------------------------------------------------ tabs from last time
    app.go(t, named("two") + "/png")
    until(lambda: (app.icons(t) or [""])[0].endswith("two.localhost:%d/green.png" % PORT))
    d = app.open(named("three") + "/data")
    until(lambda: (app.icons(d) or [""])[0].startswith("data:"))
    app.open(named("four") + "/none")
    time.sleep(4)
    app.end()
    text = open(DATA + "/tabs.json").read()
    check("an icon's address is written down, a whole picture isn't", "two.localhost:%d/green.png" % PORT in text and "data:" not in text, text)
    for f in old:
        os.makedirs(os.path.dirname(f), exist_ok=True)
        open(f, "w").write("x")
    asked.clear()
    app = App()
    check("the cache is only cleared once", all(map(os.path.exists, old)))
    # (it is paler than that of the others)
    faded_green = lambda: (px := look("1x1+72+22", "-depth", "8", "rgb:-")) and px[1] > px[0] + 80 and px[1] > px[2] + 80
    asleep = next((a for a in app.tabs() if a["url"].startswith(named("two"))), {})
    check("a tab from last time, not loaded, has its icon", asleep.get("asleep") and until(faded_green, 8), (asleep, asked))
    check("... without loading its page", not any(h.startswith("two.") and p == "/png" for h, p in asked), asked)
    shot("asleep")

    # ------------------------------------------------------------ a picture that takes minutes to draw
    n = app.open(named("bomb") + "/bomb")
    until(lambda: any(p == "/bomb.svg" for _, p in asked), 15)
    first = app.tabs()[0]["id"]

    def click_works():
        x("mousemove", 90, box[1] + 8, "click", 1)
        return until(lambda: app.tab(first).get("active"), 2)

    time.sleep(2)
    check("an icon that takes minutes to draw: the toolbar works again within a minute", until(click_works, 60))
    lost = app.said().count("toolbar was gone")
    time.sleep(12)
    check("... and stays", click_works() and app.said().count("toolbar was gone") == lost, (lost, app.said()[-500:]))
    check("... without that icon", app.icons(n) == [] or not lost, (app.icons(n), lost))
    print(f"      (the toolbar was replaced {lost} times)")
    shot("bomb")
    # ... and again under ever new names: at most one more time, then there are no icons for a while
    app.close(n)
    n = app.open(f"http://h0.hop.localhost:{PORT}/hop")
    until(lambda: any(h.startswith("h0.hop") and p == "/favicon.ico" for h, p in asked), 15)
    time.sleep(45)
    lost = app.said().count("toolbar was gone")
    works = []
    for _ in range(8):
        app.api(f"/api/tabs/activate?id={n}")
        time.sleep(4)
        works.append(bool(click_works()))
    check("a page that goes from name to name with such an icon: the toolbar keeps working", all(works) and app.said().count("toolbar was gone") == lost, (works, lost, app.said()[-500:]))
    hops = {h for h, p in asked if ".hop." in h and p == "/hop"}
    check("... while it does", len(hops) >= 8 and app.icons(n) == [], (len(hops), app.icons(n)))
    print(f"      (the toolbar was replaced {lost} times in all)")
    app.end()

    # ------------------------------------------------------------ private windows leave nothing behind
    def closed(what):
        app.end()
        until(lambda: not left_behind("run"), 12)
        for _ in range(2):
            time.sleep(3)
            left = left_behind("home", "cache", "data", "run", "tmp")
            if left: break
        check(what + ": nothing is left after it closed", not left, left)
        check("... and it wrote no list of sites where other windows have theirs", not sites_list(), sites_list())

    for f in (DATA + "/tabs.json", DATA + "/history.json"):
        if os.path.exists(f): os.remove(f)
    for d in (*(f"{T}/{at}/{n}" for at in ("cache", "home/share") for n in (NAME, ENGINE)), DATA + "/webview"):
        shutil.rmtree(d, ignore_errors=True)
    os.makedirs(T + "/run/wolflite-private-4194999/cache")  # (of one that crashed: no process has that number)
    P["/declared-in-private"] = link("/green.png?/declared-in-private")
    asked.clear()
    app = App("--private", "0", named("two") + "/declared-in-private")
    check("a private window shows the icon", until(lambda: any(p.startswith("/green.png") for _, p in asked) and boxes(GREEN), 15), asked)
    time.sleep(2)
    check("... and writes nothing outside the folder in memory", not left_behind("home", "cache", "data", "tmp"), left_behind("home", "cache", "data", "tmp"))
    check("the folder of a private window that crashed is gone", not os.path.exists(T + "/run/wolflite-private-4194999"))
    closed("a private window")

    # ------------------------------------------------------------ everything goes through Tor
    version = re.search(r'const VERSION: &str = "([^"]+)"', open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../rust/wl-demo/src/tor.rs")).read())[1]
    os.makedirs(f"{DATA}/tor/{version}")
    socks = T + "/socks.log"
    open(f"{DATA}/tor/{version}/tor", "w").write(f"""#!{sys.executable}
import sys, socket, threading
log = open({socks!r}, "a", buffering=1)
def pump(a, b):
    try:
        while d := a.recv(65536): b.sendall(d)
    except OSError: pass
    try: b.shutdown(1)
    except OSError: pass
def one(c):
    c.recv(c.recv(2)[1]); c.sendall(b"\\5\\0"); h = c.recv(4)
    host = c.recv(c.recv(1)[0]).decode() if h[3] == 3 else socket.inet_ntoa(c.recv(4)) if h[3] == 1 else "v6"
    c.recv(2)
    o = socket.create_connection(("127.0.0.1", {PORT}))
    log.write(f"{{host}} {{o.getsockname()[1]}}\\n")
    c.sendall(b"\\5\\0\\0\\1" + b"\\0" * 6)
    threading.Thread(target=pump, args=(c, o), daemon=True).start(); pump(o, c)
s = socket.socket(); s.setsockopt(1, 2, 1); s.bind(("127.0.0.1", 0)); s.listen(50)
print("Opened Socks listener connection (ready) on 127.0.0.1:%d" % s.getsockname()[1], flush=True)
print("Bootstrapped 100% (done): Done", flush=True)
while True: threading.Thread(target=one, args=(s.accept()[0],), daemon=True).start()
""")
    os.chmod(f"{DATA}/tor/{version}/tor", 0o755)
    ONION = {"declared": "http://marked-onion-b.onion/green.png", "loopback": f"{W}/red16.png?tor", "near": "http://192.168.1.1/red16.png", "clear": "http://clear.test/red16.png",
             "redirect": "http://marked-onion-b.onion/redirect?to=" + quote("http://clear-too.test/red16.png", safe=""), "redirect-onion": "http://marked-onion-b.onion/redirect?to=" + quote("http://marked-onion-c.onion/cyan32.png", safe="")}
    for name, address in ONION.items():
        P["/tor-" + name] = link(address)
    asked.clear()
    came_from.clear()
    app = App("--private", "0", "http://marked-onion-a.onion/tor-declared", "--tor")
    went = lambda: [l.split() for l in open(socks)] if os.path.exists(socks) else []
    hosts = lambda: {h for h, _ in went()}
    check("in a Tor window: the icon on another .onion site is shown", until(lambda: boxes(GREEN), 30), (asked, went()))
    t = app.tabs()[-1]["id"]
    check("... and both were asked for through Tor", {"marked-onion-a.onion", "marked-onion-b.onion"} <= hosts(), hosts())
    shot("tor")
    drawn = lambda a: float(look(f"24x24+{a}+50", "-colorspace", "Gray", "-format", "'%[fx:standard_deviation]'", "info:") or 0) > 0.03
    check("the toolbar's own pictures are still drawn", all(map(drawn, (12, 46, 80, 114))))
    for name in ("loopback", "near", "clear", "redirect"):
        app.go(t, "http://marked-onion-a.onion/tor-" + name)
        until(lambda: ("marked-onion-a.onion", "/tor-" + name) in asked, 8)
        ok = until(lambda: boxes(MAGENTA), 10)
        check(f"an icon by way of {name}: /favicon.ico instead", ok, (app.icons(t), asked[-4:]))
        app.go(t, "http://marked-onion-a.onion/tor-redirect-onion")
        if not until(lambda: boxes(CYAN), 10):
            check("one that leads on to another .onion site is shown", False, asked[-4:])
    check("a redirect was followed as far as that is allowed", any("clear-too" in p for _, p in asked) and "marked-onion-c.onion" in hosts(), hosts())
    check("nothing unencrypted, or near, was asked for", not hosts() & {"clear.test", "clear-too.test", "192.168.1.1", "127.0.0.1"} and not any("?tor" in p for _, p in asked), hosts())
    ports = {int(p) for _, p in went()}
    check("the websites saw nothing that didn't come through Tor", came_from and came_from <= ports, came_from - ports)
    os.rename(socks, T + "/log-of-tor")
    os.remove(T + "/log-of-tor")
    closed("a Tor window")
finally:
    if fails and app:
        print("--- its messages:\n" + app.said()[-3000:])
        if SHOTS: subprocess.run(["import", "-window", "root", f"{SHOTS}/smoke-icons-failed.png"])
    if app and app.p.poll() is None:
        app.p.kill()
        app.p.wait()
    shutil.rmtree(T, ignore_errors=True)
print("ICONS TEST OK" if not fails else f"ICONS TEST FAILED ({fails})")
sys.exit(1 if fails else 0)
