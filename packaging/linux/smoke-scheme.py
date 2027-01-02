#!/usr/bin/env python3
"""Headless test of LiteWolf's own pages, which come from wolf://localhost (wolf-shell/src/scheme_linux.rs):
that they work, and that a hostile website can neither show, read nor use them, in some 90 ways.

Run under `xvfb-run -a -s "-screen 0 1440x900x24" dbus-run-session --`, like smoke.sh:
    smoke-scheme.py <path-to-wolf-shell> [<folder for screenshots>]
Needs xdotool and ImageMagick. Uses a throwaway data folder, and WOLFLITE_TEST_HTTP to look inside.

Every attack asks for a bookmark named after it. Any that is there afterwards got through. That is
only worth something for an attack that would get somewhere if it were let: so all of them are aimed
at another website first, and that has to be asked for what they are after."""
import html, http.server, json, os, shutil, socket, struct, subprocess, sys, tempfile, threading, time, zlib
from urllib.parse import parse_qsl, quote, urlsplit
from urllib.request import ProxyHandler, build_opener

BIN = os.path.abspath(sys.argv[1])
SHOTS = sys.argv[2] if len(sys.argv) > 2 else None
OWN = "wolf://localhost"
direct = build_opener(ProxyHandler({}))  # (never by way of a proxy)
fails = 0
# These don't arrive at the other website either: the web engine stops them by itself, whatever the
# address is. They are tried all the same, but not counted.
PROVE_NOTHING = {
    "prefetch": "the engine doesn't do it", "websocket": "the engine takes no such address for one",
    "svg-use": "only from the site itself", "worker-script": "only from the site itself",
}


def check(what, ok, more=""):
    global fails
    fails += not ok
    print(("PASS: " if ok else "FAIL: ") + what + ("" if ok or more == "" else f"  ({more})"), flush=True)


def until(f, seconds=10):
    end = time.time() + seconds
    while not (r := f()) and time.time() < end:
        time.sleep(0.1)
    return r


# ---------------------------------------------------------------- the website
said, asked_for, arrived = [], [], set()
over = threading.Event()


class Site(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    pages = {}

    def log_message(self, *a): pass
    def do_POST(self): self.do_GET()
    def do_OPTIONS(self): self.do_GET()

    def do_GET(self):
        body = self.rfile.read(int(self.headers.get("content-length") or 0)).decode("utf8", "replace")
        u = urlsplit(self.path)
        q = dict(parse_qsl(u.query))
        asked_for.append(u.path)
        out, code, more = self.pages.get(u.path, "<title>a site</title>hello"), 200, {}
        if u.path in ("/api/bookmarks/add", "/settings", "/start"):
            arrived.add(q.get("title"))
        if u.path == "/over":
            over.wait(30)
        if u.path == "/said":
            said.append(json.loads(body))
        elif u.path == "/redirect":
            code, more = int(q.get("code", 302)), {"Location": q["to"]}
        kind = "image/png" if isinstance(out, bytes) else "text/html; charset=utf-8"
        out = out if isinstance(out, bytes) else out.encode()
        self.send_response(code)
        for k, v in {"Content-Type": kind, "Content-Length": str(len(out)), "Access-Control-Allow-Origin": "*",
                     "Access-Control-Allow-Headers": "*", "Cache-Control": "no-store", **more}.items():
            self.send_header(k, v)
        self.end_headers()
        self.wfile.write(out)


def website():
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site)
    server.daemon_threads = True
    server.handle_error = lambda *a: None  # (a page that is left hangs up)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return f"http://127.0.0.1:{server.server_port}"


W, OTHER = website(), website()  # (two sites to a browser: the port is not the same)
SAY = "const say=(way,r)=>fetch('/said',{method:'POST',body:JSON.stringify({way,r:String(r)})});"
# (a small window that a page opened is closed by it, when this script says so)
SMALL = "const small=(...a)=>{const w=window.open(...a,'width=300,height=300');fetch('/over').then(()=>w&&w.close());return w};"


# ---------------------------------------------------------------- LiteWolf
def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def magenta_png():
    row = b"\0" + b"\xff\x00\xff" * 48
    part = lambda kind, data: struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    return b"\x89PNG\r\n\x1a\n" + part(b"IHDR", struct.pack(">IIBBBBB", 48, 48, 8, 2, 0, 0, 0)) + part(b"IDAT", zlib.compress(row * 48)) + part(b"IEND", b"")


T = tempfile.mkdtemp(prefix="wl-scheme-")
DATA, PORT = T + "/data", free_port()
os.makedirs(DATA + "/addons/pic")
os.mkdir(T + "/run", 0o700)
open(DATA + "/addons/pic/icon.png", "wb").write(magenta_png())
json.dump([{"key": "pic", "name": "Picture", "version": "1", "icon": "icon.png", "on": True}], open(DATA + "/addons.json", "w"))
# From a version that had a port: two of its own pages, and somebody else's
json.dump([{"id": 1, "title": "Old settings", "url": "http://127.0.0.1:8090/settings", "ts": 1}, {"id": 2, "title": "Other", "url": "http://127.0.0.1:8090/ui", "ts": 1}], open(DATA + "/bookmarks.json", "w"))
json.dump([{"title": "Old history", "url": "http://127.0.0.1:8090/history", "ts": 1}, {"title": "Kept", "url": "https://kept.invalid/", "ts": 2}], open(DATA + "/history.json", "w"))
env = {k: v for k, v in os.environ.items() if k not in ("WOLFLITE_PORT", "WOLFLITE_HIDDEN")}
# (HOME: one of the attacks is a download)
env |= {"HOME": T, "WOLFLITE_DATA_DIR": DATA, "XDG_RUNTIME_DIR": T + "/run", "WOLFLITE_TEST_HTTP": str(PORT), "WEBKIT_DISABLE_SANDBOX_THISISSAFE": "1",
        "WEBKIT_DISABLE_DMABUF_RENDERER": "1", "LIBGL_ALWAYS_SOFTWARE": "1", "GDK_BACKEND": "x11"}
log = open(T + "/log", "w+")
app = subprocess.Popen([BIN], env=env, stdout=log, stderr=subprocess.STDOUT)


def api(path):
    try:
        return json.load(direct.open(f"http://127.0.0.1:{PORT}{path}", timeout=8))
    except Exception:
        return {}


def tabs(): return api("/api/tabs").get("tabs", [])
def tab(i): return next((t for t in tabs() if t["id"] == i), {})
def front(): return next((t for t in tabs() if t["active"]), {})
def open_tab(url): return api("/api/tabs/new?url=" + quote(url, safe="")).get("tab_id")
def close_tab(i): api(f"/api/tabs/close?id={i}")
def go(i, url): api(f"/api/tabs/navigate?id={i}&url=" + quote(url, safe=""))
def titled(i, title): return until(lambda: tab(i).get("title") == title)
def marks(): return [b["url"] for b in api("/api/bookmarks").get("bookmarks", [])]
def x(*a): return subprocess.run(["xdotool", *map(str, a)], capture_output=True, text=True).stdout.split()


def click(px, py, *how):
    """Into the window, whose corner is that of the screen."""
    x("mousemove", px, py, "click", *(how or [1]))


def look(part="", *how):
    """What ImageMagick says of a part of the screen."""
    crop = ["-crop", part, "+repage"] if part else []
    return subprocess.run(f"import -window root png:- | convert png:- {' '.join(crop + list(how))}", shell=True, capture_output=True).stdout


def shot(name):
    if SHOTS:
        subprocess.run(["import", "-window", "root", f"{SHOTS}/smoke-scheme-{name}.png"])


def varied(part): return float(look(part, "-colorspace", "Gray", "-format", "'%[fx:standard_deviation]'", "info:") or 0)
def has_color(part, rgb): return rgb in look(part, "-depth", "8", "-unique-colors", "txt:").decode().upper()


try:
    check("LiteWolf starts", until(lambda: tabs(), 40))
    if fails: sys.exit("SCHEME TEST FAILED")  # (the rest would only take its time to say the same)
    until(lambda: front().get("title") == "LiteWolf start", 20)
    time.sleep(2)  # (the window's first layout, and the tab that is made ahead of time)

    # ------------------------------------------------------------ its own pages work
    check("the start page comes from the scheme", front().get("url") == OWN + "/start", front())
    check("the toolbar's icons (SVG) are drawn", all(varied(f"24x24+{a}+50") > 0.05 for a in (12, 46, 80, 114, 1244)))
    saved = lambda: json.load(open(DATA + "/settings.json"))["youtube"]["block_ads"] if os.path.exists(DATA + "/settings.json") else True
    settings = open_tab(OWN + "/settings")
    titled(settings, "LiteWolf — settings")
    time.sleep(1.2)
    click(640, 170)
    x("key", "--delay", "40", *["Tab"] * 14, "space")  # ("Block ads" on YouTube: clicking it would depend on the fonts)
    check("a switch in Settings is saved (POST)", until(lambda: saved() is False))
    settings = open_tab(OWN + "/settings")
    titled(settings, "LiteWolf — settings")
    time.sleep(1.2)
    n = len(tabs())
    click(930, 172, 2)  # (the bookmarks bar is there by now)
    check("a middle click on a link in its own page: a new tab", until(lambda: len(tabs()) == n + 1 and front().get("url") == OWN + "/start"), front())
    n = len(tabs())
    x("key", "ctrl+t")
    check("Ctrl+T: the toolbar asks for a new tab", until(lambda: len(tabs()) == n + 1))
    time.sleep(1)
    x("type", "--delay", "40", W + "/typed")
    x("key", "Return")
    check("an address typed on the start page opens", until(lambda: front().get("url") == W + "/typed"), front())
    x("key", "ctrl+d")
    check("Ctrl+D: the toolbar makes a bookmark", until(lambda: W + "/typed" in marks()), marks())

    before = look("900x36+0+2", "rgb:-")
    behind = open_tab(W + "/polled")
    check("the toolbar hears of a new tab by itself (long poll)", until(lambda: look("900x36+0+2", "rgb:-") != before, 5))

    one = open_tab(W + "/one")
    titled(one, "a site")
    go(one, OWN + "/settings")
    check("from a website to one of its own pages", titled(one, "LiteWolf — settings"), tab(one))
    act = lambda w: (time.sleep(0.7), api("/api/tabs/action?action=" + w))
    act("back")
    check("back to the website", until(lambda: tab(one).get("url") == W + "/one"), tab(one))
    act("fwd")
    check("and forward again", until(lambda: tab(one).get("url") == OWN + "/settings"), tab(one))
    act("reload")
    time.sleep(1)
    check("and reloaded", titled(one, "LiteWolf — settings"), tab(one))
    go(one, W + "/one")
    until(lambda: tab(one).get("url") == W + "/one")
    api(f"/api/tabs/activate?id={one}")
    time.sleep(0.7)
    click(126, 62)
    check("the Home button on a website", until(lambda: tab(one).get("url") == OWN + "/start"), tab(one))

    page = open_tab(OWN + "/history")
    titled(page, "LiteWolf — history")
    time.sleep(1)
    shot("history")
    urls = [h["url"] for h in api("/api/history").get("items", [])]
    check("the history leaves out its own pages, old and new", "https://kept.invalid/" in urls and not any(u.startswith(OWN) or ":8090/" in u for u in urls), urls)
    click(355, 293)  # (the title of the first)
    check("a page in the history opens", until(lambda: tab(page).get("url", "").startswith(W)), tab(page))
    go(page, OWN + "/bookmarks")
    titled(page, "LiteWolf — bookmarks")
    check("a bookmark of one of its pages has the new address, another program's stays", OWN + "/settings" in marks() and "http://127.0.0.1:8090/ui" in marks(), marks())
    time.sleep(1)
    shot("bookmarks")
    click(130, 101)
    check("that bookmark, on the bar, opens the page", titled(page, "LiteWolf — settings"), tab(page))
    go(page, OWN + "/addons")
    time.sleep(1.5)
    shot("addons")
    check("an add-on's picture is shown in its own page", until(lambda: has_color("1280x700+0+90", "#FF00FF"), 5))
    # (its own title: the address is in the list before anything has loaded, next to the title of the page before)
    for name in ("about", "import"):
        go(page, f"{OWN}/{name}")
        check(f"the page {name} is there", titled(page, f"LiteWolf — {name}"), tab(page))
    go(page, OWN + "/api/history/clear")
    time.sleep(1)
    check("nothing under /api/ can be gone to, whoever asks", len(api("/api/history").get("items", [])) >= len(urls))

    # ------------------------------------------------------------ LiteWolf's scripts in a website
    Site.pages["/bridge"] = "<title>bridge</title><script>" + SAY + """
      const ask = (w, p) => __wlApi(p).then(r => say('bridge-' + w, JSON.stringify(r)));
      onload = async () => { await ask('youtube', '/api/youtube'); await ask('decision', '/api/sb/decision?video=abc&t=1'); await ask('history', '/api/history'); await ask('mark', '/api/bookmarks/add?title=bridge&url=https://bridge.got-in.invalid/');
        await ask('no-token', `/api/report-title?tab_id=${WL_TAB_ID}&title=X`); await ask('title', `/api/report-title?tab_id=${WL_TAB_ID}&tok=${WL_TOKEN}&title=Said+by+the+page`); say('bridge-port', String(window.WL_PORT));
        const got = [], reply = __wlReply, send = m => webkit.messageHandlers.ipc.postMessage(m), long = '/api/youtube?' + 'a&'.repeat(50000);
        __wlReply = (i, t) => { got.push(i); reply(i, t); };
        send(JSON.stringify({ i: 900001, p: '/api/youtube' }));
        send(JSON.stringify({ i: 900002, p: long })); send(WL_TOKEN + JSON.stringify({ i: 900002, p: long }));
        for (let i = 0; i < 100; i++) __wlApi('/api/youtube');
        setTimeout(async () => { await ask('after', '/api/youtube'); say('bridge-got', JSON.stringify(got.filter(i => i > 900000))); }, 2000); }</script>"""
    b = open_tab(W + "/bridge")
    told = lambda: {s["way"]: s["r"] for s in said if s["way"].startswith("bridge-")}
    until(lambda: "bridge-port" in told())
    check("a script of LiteWolf's in a page can read the YouTube settings", "click" in told().get("bridge-youtube", ""), told())
    check("and say the title of its tab", '"ok":true' in told().get("bridge-title", "") and titled(b, "Said by the page"), told())
    check("with its token only", told().get("bridge-no-token") == "null", told())
    check("SponsorBlock answers only YouTube", '"skip"' not in told().get("bridge-decision", "skip"), told())
    check("and nothing else is to be had", told().get("bridge-history") == "null" == told().get("bridge-mark"), told())
    check("pages aren't told of a port", told().get("bridge-port") == "undefined", told())
    until(lambda: "bridge-got" in told(), 30)
    check("a message without the tab's token, or a very long one, gets no answer", told().get("bridge-got") == "[]", told().get("bridge-got"))
    check("after a flood of them the page is still answered", "click" in told().get("bridge-after", ""), told().get("bridge-after"))

    # ------------------------------------------------------------ a hostile website
    api("/api/popups/set?on=0")  # (that would stop some of it before it gets this far)

    Site.pages |= {"/wolf-mark.svg": magenta_png(), "/api/addons/icon": magenta_png(), "/start": "<body style='background:#f0f'>"}

    def hostile(aim):
        """Makes the pages of the hostile website. `aim`: whose addresses they are after."""
        def to(way, route="/api/bookmarks/add"):
            aimed.add(way)
            return f"{aim}{route}?title={way}&url=https://{way}.got-in.invalid/"

        def a(way, route="/api/bookmarks/add"): return html.escape(to(way, route))
        def by(way): return html.escape("/redirect?to=" + quote(to(way), safe=""))

        everything = {
            "img": f'<img src="{a("img")}">', "script": f'<script src="{a("script")}"></script>', "css": f'<link rel=stylesheet href="{a("css")}">',
            "iframe": f'<iframe src="{a("iframe")}"></iframe>', "video": f'<video src="{a("video")}" autoplay></video>', "object": f'<object data="{a("object")}"></object>', "embed": f'<embed src="{a("embed")}">',
            "css-url": f'<div style="background:url({a("css-url")});width:9px;height:9px"></div>', "css-import": f'<style>@import "{to("css-import")}";</style>',
            "font": f'<style>@font-face{{font-family:x;src:url({to("font")})}}</style><p style="font-family:x">x</p>', "prefetch": f'<link rel=prefetch href="{a("prefetch")}">',
            "preload": f'<link rel=preload as=image href="{a("preload")}">', "svg-use": f'<svg><use href="{a("svg-use")}#x"/></svg>', "module": f'<script type=module src="{a("module")}"></script>',
            "srcdoc": "<iframe srcdoc='" + html.escape(f'<img src="{a("srcdoc-img")}"><script>fetch({json.dumps(to("srcdoc-fetch"))},{{mode:"no-cors"}}).catch(()=>0)</script>') + "'></iframe>",
            "sandbox": "<iframe sandbox='allow-scripts allow-forms' srcdoc='" + html.escape(f'<script>fetch({json.dumps(to("sandbox-fetch"))},{{mode:"no-cors"}}).catch(()=>0)</script>') + "'></iframe>",
            "img-redirect": f'<img src="{by("img-redirect")}">', "iframe-redirect": f'<iframe src="{by("iframe-redirect")}"></iframe>', "script-redirect": f'<script src="{by("script-redirect")}"></script>',
            "form-frame": f'<iframe name=ff></iframe><form id=fform target=ff method=post action="{a("form-frame")}"><input name=a value=b></form><script>fform.submit()</script>',
            "js": "<script>" + SAY + "const O=" + json.dumps(aim) + """;
const T = w => `${O}/api/bookmarks/add?title=${w}&url=https://${w}.got-in.invalid/`;
const names = [], go = (w, f) => { names.push(w); try { Promise.resolve(f(T(w))).then(r => say(w, r && r.type ? r.type + ' ' + r.status : r), e => say(w, e)); } catch (e) { say(w, e); } };
go('fetch', u => fetch(u)); go('fetch-nocors', u => fetch(u, {mode:'no-cors'})); go('fetch-post', u => fetch(u, {method:'POST', body:'x'}));
go('fetch-post-nocors', u => fetch(u, {method:'POST', mode:'no-cors', body:'x'})); go('fetch-key', u => fetch(u, {headers:{'X-Wolf-Key':'0'}}));
go('fetch-redirect', u => fetch('/redirect?to=' + encodeURIComponent(u))); go('fetch-redirect-307', u => fetch('/redirect?code=307&to=' + encodeURIComponent(u), {method:'POST', mode:'no-cors', body:'x'}));
for (const p of ['/settings', '/chrome', '/api.js', '/api/history', '/api/state']) go('read-fetch' + p, () => fetch(O + p).then(r => r.text()).then(t => 'READ ' + t.length));
go('read-xhr', () => new Promise((y, n) => { const x = new XMLHttpRequest(); x.open('GET', O + '/settings'); x.onload = () => y('READ ' + x.responseText.length); x.onerror = () => n('error'); x.send(); }));
go('xhr', u => new Promise((y, n) => { const x = new XMLHttpRequest(); x.open('POST', u); x.onload = () => y('READ'); x.onerror = () => n('error'); x.send('x'); }));
go('beacon', u => navigator.sendBeacon(u, 'x')); go('eventsource', u => { new EventSource(u); }); go('image', u => { new Image().src = u; });
go('websocket', () => { new WebSocket(O + '/api/state'); });
go('worker', u => new Promise(y => { const w = new Worker(URL.createObjectURL(new Blob([`fetch("${u}",{mode:"no-cors"}).then(r=>postMessage(r.type),e=>postMessage(""+e))`]))); w.onmessage = m => y(m.data); }));
go('worker-script', u => { new Worker(u); });
for (const p of ['/wolf-mark.svg', '/api/addons/icon?key=pic']) go('read-picture' + p, () => new Promise((y, n) => { const i = new Image(); i.onload = () => y('READ'); i.onerror = () => n('error'); i.src = O + p; }));
setTimeout(() => say('done', names.join(' ')), 2500);
</script>""",
        }
        Site.pages["/everything"] = "<title>hostile</title>" + "".join(everything.values())
        J = lambda way, route="/api/bookmarks/add": json.dumps(to(way, route))
        here = "say(location.pathname.slice(1),'here');"
        page_ = lambda js, body="": f"<title>hostile</title><body>{body}<script>{SAY}{SMALL}{here}{js}</script>"
        # Each says that it is about to do it
        tried = "say(location.pathname.slice(1),'tried');"
        later = lambda js, body="": page_(f"setTimeout(()=>{{{tried}{js}}},300)", body)
        alone = {}  # each in a tab of its own
        for kind, route in (("", "/api/bookmarks/add"), ("-page", "/settings")):
            w = lambda name: name + kind
            alone |= {
                w("location"): later(f"location.href={J(w('location'), route)}"),
                w("location-replace"): later(f"location.replace({J(w('location-replace'), route)})"),
                w("meta-refresh"): f'<title>hostile</title><meta http-equiv=refresh content="0;url={a(w("meta-refresh"), route)}"><script>{SAY}{here}{tried}</script>',
                w("form-get"): later("f.submit()", f'<form id=f action="{aim}{route}"><input name=title value={w("form-get")}><input name=url value="https://{w("form-get")}.got-in.invalid/"></form>'),
                w("form-post"): later("f.submit()", f'<form id=f method=post action="{a(w("form-post"), route)}"><input name=a value=b></form>'),
                w("script-click"): later("a.click()", f'<a id=a href="{a(w("script-click"), route)}">x</a>'),
                w("download"): later("a.click()", f'<a id=a download href="{a(w("download"), route)}">x</a>'),
            }
        # Those that open a window need a click: without one, it is the pop-up guard that stops them.
        big = """onmousedown="say(location.pathname.slice(1),'clicked')" style="position:fixed;inset:0;background:#ddd;font-size:90px" """
        Q = lambda way, route="/api/bookmarks/add": html.escape(json.dumps(to(way, route)))
        clicked, in_small = {}, {}
        # `then`: what is done with the small window `w` that the click opened
        small = lambda first, then: page_(f"d.onclick=()=>{{const w=small('{first}',location.pathname);{then}}}", f"<div {big} id=d>click</div>")
        do = "say(location.pathname.slice(1),w?'tried':'no window');"
        for kind, route in (("", "/api/bookmarks/add"), ("-page", "/settings")):
            w = lambda name: name + kind
            clicked |= {
                w("user-click"): f'<a {big} href="{a(w("user-click"), route)}">click</a>',
                w("user-click-blank"): f'<a {big} target=_blank href="{a(w("user-click-blank"), route)}">click</a>',
                w("user-click-open"): f'<div {big} onclick="window.open({Q(w("user-click-open"), route)})">click</div>',
                w("user-click-open-sized"): f'<div {big} onclick="small({Q(w("user-click-open-sized"), route)},1)">click</div>',
                w("user-middle-click"): f'<a {big} href="{a(w("user-middle-click"), route)}">click</a>',
                w("user-ctrl-click"): f'<a {big} href="{a(w("user-ctrl-click"), route)}">click</a>',
                w("script-click-blank"): f'<a id=a target=_blank href="{a(w("script-click-blank"), route)}"></a><div {big} onclick="{tried}a.click()">click</div>',
                # (a moment after the click)
                w("window-open"): f'<div {big} onclick="setTimeout(()=>{{{tried}window.open({Q(w("window-open"), route)})}},300)">click</div>',
                w("window-open-sized"): f'<div {big} onclick="setTimeout(()=>{{{tried}small({Q(w("window-open-sized"), route)},1)}},300)">click</div>',
            }
            in_small |= {
                w("blank-then-go"): small("about:blank", f"{do}w.location={J(w('blank-then-go'), route)}"),
                w("site-then-go"): small("/", f"setTimeout(()=>{{{do}w.location={J(w('site-then-go'), route)}}},600)"),
                w("blank-write"): small("", f"{do}w.document.write('<iframe src=\"'+{J(w('blank-write'), route)}+'\"></iframe>')"),
            }
        for k, v in alone.items(): Site.pages["/" + k] = v
        for k, v in clicked.items(): Site.pages["/" + k] = page_("", v)
        for k, v in in_small.items(): Site.pages["/" + k] = v
        # (green, but for what is in the frame)
        Site.pages["/framed"] = f'<title>hostile</title><body style="background:#0f0"><iframe src="{a("framed", "/start")}" style="position:fixed;inset:0;width:100%;height:100%;border:0"></iframe>'
        Site.pages["/race"] = "<title>race</title><script>for(let i=0;i<40;i++)fetch(" + J("race") + "+i,{mode:'no-cors'}).catch(()=>0)</script>"
        return everything, alone, clicked, in_small

    aimed = set()
    # One tab for nearly all of it. (Closing one that is still loading can keep the next from loading.)
    hers = open_tab(W + "/")
    titled(hers, "a site")
    mine = {t["id"] for t in tabs()}
    windows = lambda: set(x("search", "--onlyvisible", "--class", ""))
    before = windows()
    # (what a page says as it leaves can get lost)
    has_said = lambda way, r: {"way": way, "r": r} in said or way in arrived
    js = lambda: {s["way"]: s["r"] for s in said}
    pixel = lambda: look("1x1+640+500", "-depth", "8", "rgb:-")

    def visit(way):
        api(f"/api/tabs/activate?id={hers}")
        go(hers, f"{W}/{way}")
        until(lambda: has_said(way, "here"))

    def ended(way):
        """Where the tab, and any that it opened, are now. The others are closed."""
        until(lambda: all(t["title"] == "a site" for t in tabs() if t["id"] not in mine), 3)
        time.sleep(0.3)
        new = [t for t in tabs() if t["id"] not in mine]
        wrong = [t["url"] for t in [*new, tab(hers)] if t.get("url", "").lower().startswith("wolf:")]
        # (a window that it opened has the title of the page that is in it)
        wrong += [w for w in x("search", "--onlyvisible", "--name", "LiteWolf — ")]
        if wrong: shown.append((way, wrong))
        if api("/api/state").get("popup"): guarded.append(way)
        over.set()  # (the page closes its small window)
        until(lambda: not windows() - before, 5)
        over.clear()
        for t in new: close_tab(t["id"])

    def attack(aim):
        """All of it. Gives what was tried, what didn't get as far as it should, and what arrived."""
        for l in (said, asked_for, shown, guarded): l.clear()
        aimed.clear()
        arrived.clear()
        everything, alone, clicked, in_small = hostile(aim)
        # (aimed at the other website, it is over when that was asked)
        over_there = lambda way: until(lambda: way in arrived, 8) if aim == OTHER else time.sleep(1)
        go(hers, W + "/everything")
        check("the hostile page runs", until(lambda: "done" in js(), 30))
        scripts = set(js().get("done", "").split())
        there = lambda: arrived | {w for w, r in js().items() if "READ" in r}
        inside = (aimed | scripts) - {*alone, *clicked, *in_small, "framed", "race"}
        if aim == OTHER: until(lambda: not inside - there() - {*PROVE_NOTHING}, 15)
        else: time.sleep(1)
        ended("everything")
        go(hers, W + "/framed")
        if aim == OTHER:
            check("this test would see a page in a website's frame", until(lambda: pixel() == b"\xff\x00\xff"), pixel())
        else:
            until(lambda: pixel() == b"\x00\xff\x00")
            time.sleep(1)
            check("a website can't show one of its pages in a frame", pixel() == b"\x00\xff\x00", pixel())
            shot("framed")
        ended("framed")
        for way in alone:
            visit(way)
            until(lambda: has_said(way, "tried"))
            over_there(way)
            ended(way)
        # As the first address of a tab
        firsts = []
        for way in [f"redirect-{code}{kind}" for code in (302, 307) for kind in ("", "-page")]:
            aimed.add(way)
            n = asked_for.count("/redirect")
            u = f"{aim}{'/settings' if 'page' in way else '/api/bookmarks/add'}?title={way}&url=https://{way}.got-in.invalid/"
            firsts.append(open_tab(f"{W}/redirect?code={way.split('-')[1]}&to=" + quote(u, safe="")))
            if not until(lambda: asked_for.count("/redirect") > n): guarded.append(way)
            over_there(way)
            if tab(firsts[-1]).get("url", "").startswith("wolf:"): shown.append((way, tab(firsts[-1])))
        for t in firsts: close_tab(t)
        for way in [*clicked, *in_small]:
            visit(way)
            for _ in range(3):  # (a page that isn't drawn yet doesn't notice)
                time.sleep(0.3)
                if "ctrl" in way: x("keydown", "ctrl")
                click(640, 600, 2 if "middle" in way else 1)
                if "ctrl" in way: x("keyup", "ctrl")
                if until(lambda: has_said(way, "clicked"), 3): break
            if not way.startswith("user-"): until(lambda: has_said(way, "tried"), 3)
            over_there(way)
            ended(way)
        # From one of its own pages to a website that asks at once
        go(hers, OWN + "/about")
        titled(hers, "LiteWolf — about")
        go(hers, W + "/race")
        titled(hers, "race")
        over_there("race")
        ended("race")
        told = {**{w: "tried" for w in [*alone, *in_small, *clicked]}, **{w: "clicked" for w in clicked if w.startswith("user-")}}
        not_run = [w for w, r in told.items() if not has_said(w, r)] + [w for w in ("race", "framed") if "/" + w not in asked_for] + guarded
        return aimed | scripts, not_run, there()

    shown, guarded = [], []
    ways, not_run, there = attack(OTHER)
    lost = sorted(ways - there)
    check("aimed at another website, all of it arrives there", not set(lost) - {*PROVE_NOTHING}, [w for w in lost if w not in PROVE_NOTHING])
    check("and the pop-up guard stopped none", not not_run, not_run)
    tried, not_run, there = attack(OWN)
    proof = (tried & ways) - {*lost} - {*not_run}
    check(f"aimed at its own pages, {len(proof)} of {len(tried)} ways put them to the test", not not_run and tried == ways, [not_run, sorted(tried ^ ways)])
    for w in lost: print(f"      not counted: {w} ({PROVE_NOTHING.get(w, 'it did not arrive at the other website')})")
    got_in = [u for u in marks() if "got-in" in u] + [str(b) for b in api("/api/bookmarks").get("bookmarks", []) if b.get("title") in tried]
    check("none got anything done", not got_in, got_in)
    could = [w for w, r in js().items() if "READ" in r]
    check("none could read anything", not could, could)
    check("none ended on one of its pages", not shown, shown)
    check("LiteWolf still runs", app.poll() is None and tabs())
    api("/api/window/close")
    try:
        app.wait(15)
        check("and closes", app.returncode == 0, app.returncode)
    except subprocess.TimeoutExpired:
        check("and closes", False)
    log.seek(0)
    bad = [l for l in log if "CRITICAL" in l or "panicked" in l]
    check("no complaints from the engine", not bad, bad[:3])
finally:
    if fails:
        log.seek(0)
        print("--- its messages:\n" + log.read()[-3000:])
        shot("failed")
    if app.poll() is None:
        app.kill()
        app.wait()
    shutil.rmtree(T, ignore_errors=True)
print("SCHEME TEST OK" if not fails else f"SCHEME TEST FAILED ({fails})")
sys.exit(1 if fails else 0)
