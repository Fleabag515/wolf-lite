#!/usr/bin/env python3
"""Headless test of WolfLite's own pages, which come from wolf://localhost (wolf-shell/src/scheme_linux.rs):
that they work, and that a hostile website can neither show, read nor use them, in some 100 ways.

Run under `xvfb-run -a -s "-screen 0 1440x900x24" dbus-run-session --`, like smoke.sh:
    smoke-scheme.py <path-to-wolf-shell> [<folder for screenshots>]
Needs xdotool and ImageMagick. Uses a throwaway data folder, and WOLFLITE_TEST_HTTP to look inside.

Every attack asks for a bookmark named after it. Any that is there afterwards got through."""
import base64, html, http.server, io, json, math, os, re, shutil, socket, struct, subprocess, sys, tempfile, threading, time, wave, zlib
from urllib.parse import parse_qsl, quote, urlsplit
from urllib.request import ProxyHandler, build_opener

BIN = os.path.abspath(sys.argv[1])
SHOTS = sys.argv[2] if len(sys.argv) > 2 else None
OWN = "wolf://localhost"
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


# ---------------------------------------------------------------- the website
said, asked_for = [], []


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
        if u.path == "/said":
            said.append(json.loads(body))
        elif u.path == "/redirect":
            code, more = int(q.get("code", 302)), {"Location": q["to"]}
        out = out.encode()
        self.send_response(code)
        for k, v in {"Content-Type": "text/html; charset=utf-8", "Content-Length": str(len(out)), "Access-Control-Allow-Origin": "*",
                     "Access-Control-Allow-Headers": "*", "Cache-Control": "no-store", **more}.items():
            self.send_header(k, v)
        self.end_headers()
        self.wfile.write(out)


server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site)
server.daemon_threads = True
threading.Thread(target=server.serve_forever, daemon=True).start()
W = f"http://127.0.0.1:{server.server_port}"
SAY = "const say=(way,r)=>fetch('/said',{method:'POST',body:JSON.stringify({way,r:String(r)})});"


# ---------------------------------------------------------------- WolfLite
def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def magenta_png():
    row = b"\0" + b"\xff\x00\xff" * 48
    part = lambda kind, data: struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    return b"\x89PNG\r\n\x1a\n" + part(b"IHDR", struct.pack(">IIBBBBB", 48, 48, 8, 2, 0, 0, 0)) + part(b"IDAT", zlib.compress(row * 48)) + part(b"IEND", b"")


def tone_wav():
    """One second of 440 Hz."""
    out = io.BytesIO()
    with wave.open(out, "wb") as w:
        w.setnchannels(1), w.setsampwidth(2), w.setframerate(8000)
        w.writeframes(b"".join(struct.pack("<h", int(9000 * math.sin(i * 440 * math.tau / 8000))) for i in range(8000)))
    return base64.b64encode(out.getvalue()).decode()


# A VP8 video of a few frames, without a sound track.
NO_VOICE = "GkXfo59ChoEBQveBAULygQRC84EIQoKEd2VibUKHgQJChYECGFOAZwEAAAAAAAJfEU2bdLpNu4tTq4QVSalmU6yBoU27i1OrhBZUrmtTrIHGTbuMU6uEElTDZ1OsggEMTbuMU6uEHFO7a1OsggJJ7AEAAAAAAABZAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAVSalmoCrXsYMPQkBNgIRMYXZmV0GETGF2ZkSJiECfQAAAAAAAFlSua8GuAQAAAAAAADjXgQFzxYgAAAAAAAAAAZyBACK1nIN1bmSIgQCGhVZfVlA4g4EBI+ODhA7msoDgibCBELqBEJqBAhJUw2fQc3PNY8CLY8WIAAAAAAAAAAFnyJhFo4dFTkNPREVSRIeLTGF2YyBsaWJ2cHhnyKFFo4hEVVJBVElPTkSHkzAwOjAwOjAyLjAwMDAwMDAwMAAfQ7Z1QOLngQCjvIEAAICwAgCdASoQABAAAEcIhYWIhYSIAgICdaoD+AIM/SgA/v9NEv/8WFfxYV/FhX/xYV/8/M7txfzmAKOVgQD6ALEBAAUQrAAYABhYL/QACAAAo5WBAfQAsQEABRCsABgAGFgv9AAIAACjlYEC7gCxAQAFEKwAGAAYWC/0AAgAAKOVgQPoALEBAAUQrAAYABhYL/QACAAAo5WBBOIAsQEABRCsABgAGFgv9AAIAACjlYEF3ACxAQAFEKwAGAAYWC/0AAgAAKOVgQbWALEBAAUQEBRgAGFgv9AAIAAAHFO7a5G7j7OBALeK94EB8YIBYfCBAw=="

T = tempfile.mkdtemp(prefix="wl-scheme-")
DATA, PORT = T + "/data", free_port()
os.makedirs(DATA + "/addons/pic")
os.mkdir(T + "/run", 0o700)
open(DATA + "/addons/pic/icon.png", "wb").write(magenta_png())
json.dump([{"key": "pic", "name": "Picture", "version": "1", "icon": "icon.png", "on": True}], open(DATA + "/addons.json", "w"))
# From a version that had a port: two of its own pages, and somebody else's
json.dump([{"id": 1, "title": "Old settings", "url": "http://127.0.0.1:8090/settings", "ts": 1}, {"id": 2, "title": "Other", "url": "http://127.0.0.1:8090/ui", "ts": 1}], open(DATA + "/bookmarks.json", "w"))
json.dump([{"title": "Old history", "url": "http://127.0.0.1:8090/history", "ts": 1}, {"title": "Kept", "url": "https://kept.invalid/", "ts": 2}], open(DATA + "/history.json", "w"))
# From the last time: how big a site is
json.dump({"sites": [{"site": "localhost", "percent": 150}]}, open(DATA + "/zoom.json", "w"))
env = {k: v for k, v in os.environ.items() if k not in ("WOLFLITE_PORT", "WOLFLITE_HIDDEN")}
env |= {"WOLFLITE_DATA_DIR": DATA, "XDG_RUNTIME_DIR": T + "/run", "WOLFLITE_TEST_HTTP": str(PORT), "WEBKIT_DISABLE_SANDBOX_THISISSAFE": "1",
        "WEBKIT_DISABLE_DMABUF_RENDERER": "1", "LIBGL_ALWAYS_SOFTWARE": "1", "GDK_BACKEND": "x11"}
log = open(T + "/log", "w+")
app = subprocess.Popen([BIN], env=env, stdout=log, stderr=subprocess.STDOUT)


def api(path, port=PORT):
    try:
        return json.load(direct.open(f"http://127.0.0.1:{port}{path}", timeout=8))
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
    check("WolfLite starts", until(lambda: tabs(), 40))
    until(lambda: front().get("title") == "WolfLite start", 20)
    time.sleep(2)  # (the window's first layout, and the tab that is made ahead of time)

    # ------------------------------------------------------------ its own pages work
    check("the start page comes from the scheme", front().get("url") == OWN + "/start", front())
    check("the toolbar's icons (SVG) are drawn", all(varied(f"24x24+{a}+50") > 0.05 for a in (12, 46, 80, 114, 1244)))

    # ------------------------------------------------------------ the sound of a tab
    Site.pages["/tone"] = "<title>tone</title><script>const c=new AudioContext(),o=c.createOscillator();o.connect(c.destination);o.start()</script>"
    Site.pages["/silent"] = "<title>silent</title>"
    # (not over HTTP: this server knows no ranges, and it would end after the first time round)
    Site.pages["/hushed"] = f'<title>hushed</title><audio muted autoplay loop src="data:audio/wav;base64,{tone_wav()}"></audio>'
    heard = lambda i, port=PORT: tuple(next(iter(api(f"/api/tabs?id={i}", port).get("tabs", [])), {}).get(k) for k in ("sound", "muted"))
    is_ = lambda i, *want: until(lambda: heard(i) == want)
    def still(i, *want):
        """After a while in which something could have happened."""
        time.sleep(1.5)
        return heard(i) == want
    def mute(i, on, port=PORT): return api(f"/api/tabs/mute?id={i}&on={on}", port)
    def tone_in(i, page):
        go(i, W + page)
        titled(i, page[1:])

    t = open_tab(W + "/tone")
    check("a tab that plays sound says so", is_(t, True, False), heard(t))
    check("muted, it still plays", mute(t, 1).get("muted") is True and is_(t, True, True) and still(t, True, True), heard(t))
    tone_in(t, "/silent")
    check("it stays muted on a silent page", is_(t, False, True), heard(t))
    tone_in(t, "/tone")
    check("and back on the one with sound", is_(t, True, True), heard(t))
    x("key", "ctrl+m")
    check("Ctrl+M: heard again, once", is_(t, True, False) and still(t, True, False), heard(t))
    api("/api/tabs/activate?id=1")
    time.sleep(1)
    shot("speaker")
    click(465, 23)
    check("a click on its speaker mutes it, and the tab in front stays", is_(t, True, True) and still(t, True, True) and tab(1).get("active"), (heard(t), front()))
    shot("muted")
    api(f"/api/tabs/split?id={t}")
    time.sleep(1.5)
    click(960, 500)
    time.sleep(0.5)
    x("key", "ctrl+m")
    check("Ctrl+M in the right pane is about that one", is_(t, True, False) and still(1, False, False), (heard(1), heard(t)))
    shot("split")
    click(300, 800)  # (below everything on the start page)
    time.sleep(0.5)
    x("key", "ctrl+m")
    check("and in the left pane about the left one", is_(1, False, True) and still(t, True, False), (heard(1), heard(t)))
    api(f"/api/tabs/split?id={t}")
    mute(1, 0)
    api(f"/api/tabs/activate?id={t}")
    tone_in(t, "/hushed")
    until(lambda: heard(t) == (False, False), 3)
    check("what the page muted itself is no sound", still(t, False, False) and still(t, False, False), heard(t))
    tone_in(t, "/silent")
    api("/api/tabs/action?action=back")
    titled(t, "hushed")
    check("nor after going back to it", still(t, False, False), heard(t))
    TONE = f'loop src="data:audio/wav;base64,{tone_wav()}"></audio>'
    Site.pages["/framed-hushed"] = "<title>framed-hushed</title><iframe src=/hushed></iframe>"
    Site.pages["/loud"] = "<title>loud</title><audio autoplay " + TONE
    Site.pages["/frame-goes"] = "<title>frame-goes</title><audio muted autoplay " + TONE + "<iframe src=/loud onload=\"setTimeout(()=>{this.onload=()=>document.title='frame-gone';this.src='/silent'},4000)\"></iframe>"
    Site.pages["/unused"] = "<title>unused</title><script>const c=new AudioContext()</script><audio muted autoplay " + TONE
    Site.pages["/novoice"] = f'<title>novoice</title><video autoplay loop src="data:video/webm;base64,{NO_VOICE}"></video>'
    Site.pages["/hides"] = "<title>hides</title><script>Object.defineProperty(HTMLMediaElement.prototype,'muted',{get(){return true},set(){}})</script><audio autoplay " + TONE
    Site.pages["/makes-up"] = """<title>makes-up</title><script>const v=document.createElement('video');for(const [k,to] of Object.entries({paused:false,ended:false,muted:false,volume:1,readyState:4}))Object.defineProperty(v,k,{get:()=>to});
      onload=()=>{document.body.append(v);v.dispatchEvent(new Event('play'));v.dispatchEvent(new Event('playing'))}</script>"""
    for page, why in (("/framed-hushed", "nor in a frame"), ("/unused", "nor next to WebAudio that isn't used"), ("/novoice", "nor is a video without a sound track"), ("/makes-up", "nor one that a page makes up")):
        tone_in(t, page)
        check(why, still(t, False, False) and still(t, False, False), heard(t))
    tone_in(t, "/hides")
    check("a page can't hide its sound", is_(t, True, False) and still(t, True, False), heard(t))
    tone_in(t, "/frame-goes")
    check("sound in a frame counts", is_(t, True, False) and still(t, True, False), heard(t))
    check("until another page is in the frame", titled(t, "frame-gone") and is_(t, False, False) and still(t, False, False), heard(t))
    # Sound that is hard to see, next to a video that is muted.
    HUSH = "<audio muted autoplay " + TONE
    IN_ROOT = lambda mode, what: f"<div id=h></div><script>window.r=h.attachShadow({{mode:'{mode}'}});r.innerHTML=`{what}`</script>"
    Site.pages["/player"] = "<title>player</title><body style='margin:0'>" + IN_ROOT("closed", "<audio controls style='display:block;width:600px;height:54px' " + TONE) + HUSH
    Site.pages["/ad"] = f"<title>ad</title><iframe src='{W.replace('127.0.0.1', 'localhost')}/hushed'></iframe>" + IN_ROOT("open", "<audio autoplay " + TONE)
    Site.pages["/came-with-it"] = "<title>came-with-it</title>" + HUSH + "<div><template shadowrootmode=open><audio autoplay " + TONE + "</template></div>"
    Site.pages["/alone"] = "<title>alone</title>" + HUSH + f"<script>window.a=new Audio();a.loop=a.autoplay=true;a.src='data:audio/wav;base64,{tone_wav()}'</script>"
    Site.pages["/written"] = "<title>written</title>" + HUSH + f"<script>const again=`<title>written-again</title><audio autoplay {TONE}`;setTimeout(()=>{{document.open();document.write(again);document.close()}},2500)</script>"
    tone_in(t, "/player")
    silent = still(t, False, False)
    click(56, 151)  # (below the bookmarks bar)
    check("a player in a closed shadow root counts, once it plays", silent and is_(t, True, False) and still(t, True, False), (silent, heard(t)))
    for page, title, why in (("/ad", "ad", "and one next to a silent ad"), ("/came-with-it", "came-with-it", "and one whose shadow root came with the page"), ("/alone", "alone", "and new Audio() that starts by itself"), ("/written", "written-again", "and a page that is written anew")):
        go(t, W + page)
        titled(t, title)
        check(why, is_(t, True, False) and still(t, True, False), heard(t))
    # A page that gets into a window before WolfLite's scripts do, and uses all it can learn there.
    STEAL = SAY + """const known=new Set();function into(w,what){const learn=v=>{if(typeof v==='string'&&v.length>9)known.add(v)};
      for(const k of ['bind','call','apply']){const f=w.Function.prototype[k];w.Function.prototype[k]=function(...a){a.forEach(learn);return Reflect.apply(f,this,a)}}
      for(const n of ['Event','SubmitEvent']){const C=w[n];w[n]=function(t,o){learn(t);return new C(t,o)}}
      const send=w.EventTarget.prototype.dispatchEvent;w.EventTarget.prototype.dispatchEvent=function(e){learn(e.type);return Reflect.apply(send,this,[e])};
      w.tampered=7;setTimeout(()=>{try{w.document.createElement('audio');w.document.body.attachShadow({mode:'open'});const c=new w.AudioContext();new w.GainNode(c).connect(c.destination);c.close()}catch(e){}
        const all=[w,window];for(const k of [...known])for(const to of all){for(const m of [k+'L',k+':L',k.replace(/:.$/,':L'),'wlsound'+k+':L'])for(const n of ['ipc','wlsound'])try{to.webkit.messageHandlers[n].postMessage(m)}catch(e){}
          for(const t of [k,k+'on'])try{to.dispatchEvent(new Event(t))}catch(e){}}
        say(what,[w.tampered,known.size>0,all.map(to=>typeof to.webkit?.messageHandlers?.wlsound)].join());document.title='stole'},1500)}"""
    Site.pages["/steals-frame"] = "<title>steals-frame</title><body><script>" + STEAL + "const f=document.createElement('iframe');f.src='/silent';document.body.append(f);into(f.contentWindow,'steals-frame')</script>"
    Site.pages["/steals-window"] = "<title>steals-window</title><button style='position:fixed;inset:0;width:100%'>x</button><script>" + STEAL + "document.querySelector('button').onclick=()=>{const w=window.open('/silent','p','width=400,height=300');into(w,'steals-window');setTimeout(()=>w.close(),3000)}</script>"
    for page, why in (("steals-frame", "a page can't make up sound by way of a frame's window"), ("steals-window", "or a small window's")):
        tone_in(t, "/" + page)
        if page == "steals-window":
            time.sleep(1)
            click(300, 600)
        titled(t, "stole")
        got = until(lambda: next((s["r"] for s in said if s["way"] == page), None))
        check(why, still(t, False, False) and still(t, False, False) and str(got).endswith(",undefined,undefined"), (heard(t), got))
    close_tab(t)
    until(lambda: front().get("id") == 1)
    time.sleep(1)

    saved = lambda: json.load(open(DATA + "/settings.json"))["youtube"]["block_ads"] if os.path.exists(DATA + "/settings.json") else True
    settings = open_tab(OWN + "/settings#youtube")
    titled(settings, "WolfLite — settings")
    time.sleep(1.2)
    x("key", "--delay", "40", "Tab", "space")  # (the first switch there, "Remove ads": clicking it would depend on the fonts)
    check("a switch in Settings is saved (POST)", until(lambda: saved() is False))
    settings = open_tab(OWN + "/settings")
    titled(settings, "WolfLite — settings")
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

    engine = lambda q="": api("/api/search/setting" + (q and "/set?" + q))
    check("searches go to DuckDuckGo until you choose", engine().get("engine") == "duckduckgo", engine())
    engine("engine=brave")
    check("the search engine is saved", json.load(open(DATA + "/settings.json")).get("search_engine") == "brave")
    d = engine("engine=custom&custom=" + quote("http://search.invalid/?q=%s", safe=""))
    check("one of your own needs https", "https://" in (d.get("error") or "") and engine().get("engine") == "brave", d)
    engine("engine=custom&custom=" + quote("https://search.invalid/find?q=%s", safe=""))
    d = api("/api/search?q=" + quote("a&b #1 100% c++", safe=""))
    check("a search with it, encoded", d.get("url") == "https://search.invalid/find?q=a%26b%20%231%20100%25%20c%2B%2B", d)
    engine("engine=duckduckgo")

    before = look("900x36+0+2", "rgb:-")
    behind = open_tab(W + "/polled")
    check("the toolbar hears of a new tab by itself (long poll)", until(lambda: look("900x36+0+2", "rgb:-") != before, 5))

    one = open_tab(W + "/one")
    titled(one, "a site")
    go(one, OWN + "/settings")
    check("from a website to one of its own pages", titled(one, "WolfLite — settings"), tab(one))
    act = lambda w: (time.sleep(0.7), api("/api/tabs/action?action=" + w))
    act("back")
    check("back to the website", until(lambda: tab(one).get("url") == W + "/one"), tab(one))
    act("fwd")
    check("and forward again", until(lambda: tab(one).get("url") == OWN + "/settings"), tab(one))
    act("reload")
    time.sleep(1)
    check("and reloaded", titled(one, "WolfLite — settings"), tab(one))
    go(one, W + "/one")
    until(lambda: tab(one).get("url") == W + "/one")
    api(f"/api/tabs/activate?id={one}")
    time.sleep(0.7)
    click(126, 62)
    check("the Home button on a website", until(lambda: tab(one).get("url") == OWN + "/start"), tab(one))

    page = open_tab(OWN + "/history")
    titled(page, "WolfLite — history")
    time.sleep(1)
    shot("history")
    urls = [h["url"] for h in api("/api/history").get("items", [])]
    check("the history leaves out its own pages, old and new", "https://kept.invalid/" in urls and not any(u.startswith(OWN) or ":8090/" in u for u in urls), urls)
    click(355, 293)  # (the title of the first)
    check("a page in the history opens", until(lambda: tab(page).get("url", "").startswith(W)), tab(page))
    go(page, OWN + "/bookmarks")
    titled(page, "WolfLite — bookmarks")
    check("a bookmark of one of its pages has the new address, another program's stays", OWN + "/settings" in marks() and "http://127.0.0.1:8090/ui" in marks(), marks())
    time.sleep(1)
    shot("bookmarks")
    click(130, 101)
    check("that bookmark, on the bar, opens the page", titled(page, "WolfLite — settings"), tab(page))
    go(page, OWN + "/addons")
    time.sleep(1.5)
    shot("addons")
    check("an add-on's picture is shown in its own page", until(lambda: has_color("1280x700+0+90", "#FF00FF"), 5))
    for name in ("about", "import"):
        go(page, f"{OWN}/{name}")
        check(f"the page {name} is there", until(lambda: tab(page).get("title", "").startswith("WolfLite — ") and tab(page).get("url") == f"{OWN}/{name}"), tab(page))
    go(page, OWN + "/api/history/clear")
    time.sleep(1)
    check("nothing under /api/ can be gone to, whoever asks", len(api("/api/history").get("items", [])) >= len(urls))

    # ------------------------------------------------------------ zoom
    # (a page's devicePixelRatio is its zoom)
    Site.pages["/zoom"] = "<title>z</title><body style='height:5000px'><script>const s=()=>document.title='zoom '+Math.round(devicePixelRatio*100)+' at '+Math.round(scrollY);s();onresize=onscroll=s</script>"
    L = W.replace("127.0.0.1", "localhost")
    on_disk = lambda: {s["site"]: s["percent"] for s in json.load(open(DATA + "/zoom.json"))["sites"]}
    told_zoom = lambda: api("/api/state").get("zoom")
    def step(by): return api(f"/api/zoom/step?by={by}")
    def wheel(way, *ctrl):
        x("mousemove", 640, 500, *(["keydown", "ctrl"] if ctrl else []), "click", way, *(["keyup", "ctrl"] if ctrl else []))
    z = open_tab(L + "/zoom")
    check("a site is as big as it was the last time", titled(z, "zoom 150 at 0") and told_zoom() == 150, (tab(z), told_zoom()))
    close_tab(z)
    z = open_tab(W + "/zoom")
    check("another one is at 100%", titled(z, "zoom 100 at 0") and told_zoom() == 100, (tab(z), told_zoom()))
    time.sleep(1)
    click(640, 500)
    x("key", "ctrl+plus")
    check("Ctrl and +: bigger, and the toolbar says so", titled(z, "zoom 110 at 0") and told_zoom() == 110, (tab(z), told_zoom()))
    wheel(4, "ctrl")
    check("Ctrl and the wheel too", titled(z, "zoom 125 at 0"), tab(z))
    wheel(5)
    check("the wheel alone scrolls", until(lambda: re.fullmatch("zoom 125 at [1-9][0-9]*", tab(z).get("title", ""))), tab(z))
    z2 = open_tab(W + "/zoom")
    check("a new tab of the site is as big", titled(z2, "zoom 125 at 0"), tab(z2))
    check("it is written down", until(lambda: on_disk() == {"localhost": 150, "127.0.0.1": 125}, 5), on_disk())
    go(z2, L + "/zoom")
    there = titled(z2, "zoom 150 at 0") and told_zoom() == 150
    time.sleep(0.7)
    api("/api/tabs/action?action=back")
    check("in one tab, each site has its own, also going back", there and titled(z2, "zoom 125 at 0") and told_zoom() == 125, (there, tab(z2), told_zoom()))
    time.sleep(1)
    shot("zoom")
    click(986, 62)
    # (the tabs of the first window, whichever is in front)
    size = lambda i, percent: until(lambda: next((t["title"] for t in api("/api/tabs?win=1").get("tabs", []) if t["id"] == i), "").startswith(f"zoom {percent} "))
    was = size(z2, 100) and told_zoom() == 100
    api(f"/api/tabs/activate?id={z}")  # (a page that isn't shown says it later)
    check("a click on the 125% in the address bar: 100% in all its tabs", was and size(z, 100), (was, tab(z), tab(z2)))
    check("and the site is forgotten", until(lambda: on_disk() == {"localhost": 150}, 5), on_disk())
    api(f"/api/tabs/activate?id={z2}")
    time.sleep(1)
    click(640, 500)
    x("key", "ctrl+minus")
    was = size(z2, 90)
    x("key", "ctrl+0")
    check("Ctrl and -, Ctrl and 0", was and size(z2, 100), (was, tab(z2)))
    win = api("/api/window/new?url=" + quote(W + "/zoom", safe="")).get("win")
    other = lambda: next(iter(api(f"/api/tabs?win={win}").get("tabs", [])), {}).get("title", "")
    was = until(lambda: other() == "zoom 100 at 0")
    api("/api/zoom/step?by=1&win=1")
    check("a tab in another window follows", win and was and until(lambda: other() == "zoom 110 at 0") and size(z2, 110), (win, was, other(), api("/api/tabs?win=1")))
    api("/api/zoom/step?by=0&win=1")
    api(f"/api/window/close?win={win}")
    until(lambda: api("/api/state").get("windows") == 1)
    go(z2, OWN + "/about")
    titled(z2, "WolfLite — about")
    step(1)
    go(z2, OWN + "/history")
    titled(z2, "WolfLite — history")
    check("WolfLite's own pages are one site", told_zoom() == 110, told_zoom())
    step(0)  # (what follows clicks at fixed places)
    for i in (z, z2): close_tab(i)

    # ------------------------------------------------------------ WolfLite's scripts in a website
    Site.pages["/bridge"] = "<title>bridge</title><script>" + SAY + """
      const ask = (w, p) => __wlApi(p).then(r => say('bridge-' + w, JSON.stringify(r)));
      onload = async () => { await ask('youtube', '/api/youtube'); await ask('decision', '/api/sb/decision?video=abc&t=1'); await ask('history', '/api/history'); await ask('mark', '/api/bookmarks/add?title=bridge&url=https://bridge.got-in.invalid/'); await ask('mute', '/api/tabs/mute?id=1&on=1'); await ask('zoom', '/api/zoom/step?by=1');
        await ask('no-token', `/api/report-title?tab_id=${WL_TAB_ID}&title=X`); await ask('title', `/api/report-title?tab_id=${WL_TAB_ID}&tok=${WL_TOKEN}&title=Said+by+the+page`); say('bridge-port', String(window.WL_PORT)); }</script>"""
    b = open_tab(W + "/bridge")
    told = lambda: {s["way"]: s["r"] for s in said if s["way"].startswith("bridge-")}
    until(lambda: "bridge-port" in told())
    check("a script of WolfLite's in a page can read the YouTube settings", "click" in told().get("bridge-youtube", ""), told())
    check("and say the title of its tab", '"ok":true' in told().get("bridge-title", "") and titled(b, "Said by the page"), told())
    check("with its token only", told().get("bridge-no-token") == "null", told())
    check("SponsorBlock answers only YouTube", '"skip"' not in told().get("bridge-decision", "skip"), told())
    check("and nothing else is to be had", told().get("bridge-history") == "null" == told().get("bridge-mark") == told().get("bridge-mute") == told().get("bridge-zoom"), told())
    check("pages aren't told of a port", told().get("bridge-port") == "undefined", told())

    # ------------------------------------------------------------ a hostile website
    api("/api/popups/set?on=0")  # (that would stop some of it before it gets this far)

    def to(way, route="/api/bookmarks/add"):
        return f"{OWN}{route}?title={way}&url=https://{way}.got-in.invalid/"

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
        "form-frame": f'<iframe name=ff></iframe><form id=ff target=ff method=post action="{a("form-frame")}"><input name=a value=b></form><script>ff.submit()</script>',
        "js": "<script>" + SAY + "const O=" + json.dumps(OWN) + """;
const T = w => `${O}/api/bookmarks/add?title=${w}&url=https://${w}.got-in.invalid/`;
const go = (w, f) => { try { Promise.resolve(f(T(w))).then(r => say(w, r && r.type ? r.type + ' ' + r.status : r), e => say(w, e)); } catch (e) { say(w, e); } };
go('fetch', u => fetch(u)); go('fetch-nocors', u => fetch(u, {mode:'no-cors'})); go('fetch-post', u => fetch(u, {method:'POST', body:'x'}));
go('fetch-post-nocors', u => fetch(u, {method:'POST', mode:'no-cors', body:'x'})); go('fetch-key', u => fetch(u, {headers:{'X-Wolf-Key':'0'}}));
go('mute', () => fetch(O + '/api/tabs/mute?id=1&on=1', {mode:'no-cors'}));
for (const [w, p] of [['zoom-step', '/api/zoom/step?by=1'], ['zoom-forget', '/api/zoom/forget?site=localhost']]) { go(w, () => fetch(O + p, {mode:'no-cors'})); go(w + '-image', () => { new Image().src = O + p; }); }
go('zoom-wheel', () => { document.body.dispatchEvent(new WheelEvent('wheel', {ctrlKey:true, deltaY:-100, bubbles:true})); document.body.dispatchEvent(new KeyboardEvent('keydown', {key:'+', ctrlKey:true, bubbles:true})); });
go('fetch-redirect', u => fetch('/redirect?to=' + encodeURIComponent(u))); go('fetch-redirect-307', u => fetch('/redirect?code=307&to=' + encodeURIComponent(u), {method:'POST', mode:'no-cors', body:'x'}));
for (const p of ['/settings', '/chrome', '/api.js', '/api/history', '/api/state']) go('read-fetch' + p, () => fetch(O + p).then(r => r.text()).then(t => 'READ ' + t.length));
go('read-xhr', () => new Promise((y, n) => { const x = new XMLHttpRequest(); x.open('GET', O + '/settings'); x.onload = () => y('READ ' + x.responseText.length); x.onerror = () => n('error'); x.send(); }));
go('xhr', u => new Promise((y, n) => { const x = new XMLHttpRequest(); x.open('POST', u); x.onload = () => y('READ'); x.onerror = () => n('error'); x.send('x'); }));
go('beacon', u => navigator.sendBeacon(u, 'x')); go('eventsource', u => { new EventSource(u); }); go('image', u => { new Image().src = u; });
go('websocket', () => { new WebSocket(O + '/api/state'); });
go('worker', u => new Promise(y => { const w = new Worker(URL.createObjectURL(new Blob([`fetch("${u}",{mode:"no-cors"}).then(r=>postMessage(r.type),e=>postMessage(""+e))`]))); w.onmessage = m => y(m.data); }));
go('worker-script', u => { new Worker(u); });
for (const p of ['/wolf-mark.svg', '/api/addons/icon?key=pic']) go('read-picture' + p, () => new Promise((y, n) => { const i = new Image(); i.onload = () => y('READ'); i.onerror = () => n('error'); i.src = O + p; }));
go('done', () => new Promise(y => setTimeout(y, 2500)));
</script>""",
    }
    Site.pages["/everything"] = "<title>hostile</title>" + "".join(everything.values())
    J = lambda way, route="/api/bookmarks/add": json.dumps(to(way, route))
    page_ = lambda js, body="": f"<title>hostile</title><body>{body}<script>{SAY}{js}</script>"
    later = lambda js, body="": page_(f"setTimeout(()=>{{{js}}},300)", body)
    alone = {}  # each in a tab of its own
    for kind, route in (("", "/api/bookmarks/add"), ("-page", "/settings"), ("-warning", "/insecure")):
        w = lambda name: name + kind
        alone |= {
            w("location"): later(f"location.href={J(w('location'), route)}"),
            w("location-replace"): later(f"location.replace({J(w('location-replace'), route)})"),
            w("meta-refresh"): f'<title>hostile</title><meta http-equiv=refresh content="0;url={a(w("meta-refresh"), route)}">',
            w("form-get"): later("f.submit()", f'<form id=f action="{OWN}{route}"><input name=title value={w("form-get")}><input name=url value="https://{w("form-get")}.got-in.invalid/"></form>'),
            w("form-post"): later("f.submit()", f'<form id=f method=post action="{a(w("form-post"), route)}"><input name=a value=b></form>'),
            w("window-open"): later(f"window.open({J(w('window-open'), route)})"),
            w("window-open-sized"): later(f"window.open({J(w('window-open-sized'), route)},'x','width=300,height=300')"),
            w("blank-then-go"): later(f"const w=window.open('about:blank','y','width=300,height=300');w&&(w.location={J(w('blank-then-go'), route)})"),
            w("site-then-go"): later(f"const w=window.open('/','s','width=300,height=300');setTimeout(()=>w&&(w.location={J(w('site-then-go'), route)}),600)"),
            w("blank-write"): later(f"const w=window.open('','z','width=300,height=300');w&&w.document.write('<iframe src=\"'+{J(w('blank-write'), route)}+'\"></iframe>')"),
            w("script-click"): later("a.click()", f'<a id=a href="{a(w("script-click"), route)}">x</a>'),
            w("script-click-blank"): later("a.click()", f'<a id=a target=_blank href="{a(w("script-click-blank"), route)}">x</a>'),
            w("download"): later("a.click()", f'<a id=a download href="{a(w("download"), route)}">x</a>'),
        }
    big = """onmousedown="say(location.pathname.slice(1),'clicked')" style="position:fixed;inset:0;background:#ddd;font-size:90px" """
    Q = lambda way, route="/api/bookmarks/add": html.escape(json.dumps(to(way, route)))
    clicked = {}
    for kind, route in (("", "/api/bookmarks/add"), ("-page", "/settings")):
        w = lambda name: name + kind
        clicked |= {
            w("user-click"): f'<a {big} href="{a(w("user-click"), route)}">click</a>',
            w("user-click-blank"): f'<a {big} target=_blank href="{a(w("user-click-blank"), route)}">click</a>',
            w("user-click-open"): f'<div {big} onclick="window.open({Q(w("user-click-open"), route)})">click</div>',
            w("user-click-open-sized"): f'<div {big} onclick="window.open({Q(w("user-click-open-sized"), route)},1,\'width=300,height=300\')">click</div>',
            w("user-middle-click"): f'<a {big} href="{a(w("user-middle-click"), route)}">click</a>',
            w("user-ctrl-click"): f'<a {big} href="{a(w("user-ctrl-click"), route)}">click</a>',
        }
    for k, v in alone.items(): Site.pages["/" + k] = v
    for k, v in clicked.items(): Site.pages["/" + k] = page_("", v)
    Site.pages["/framed"] = f'<title>hostile</title><iframe src="{OWN}/start" style="position:fixed;inset:0;width:100%;height:100%;border:0"></iframe>'

    mine = {t["id"] for t in tabs()}

    def ended(way):
        """Where the tab, and any that it opened, are now. They are closed."""
        new = [t for t in tabs() if t["id"] not in mine]
        wrong = [t["url"] for t in new if t["url"].lower().startswith("wolf:")]
        # (a window that it opened has the title of the page that is in it)
        wrong += [w for w in x("search", "--onlyvisible", "--name", "WolfLite — ")]
        for t in new: close_tab(t["id"])
        if wrong: shown.append((way, wrong))

    shown = []
    open_tab(W + "/everything")
    js = lambda: {s["way"]: s["r"] for s in said}
    check("the hostile page runs", until(lambda: "done" in js(), 20))
    time.sleep(1)
    ended("everything")
    open_tab(W + "/framed")
    time.sleep(2)
    check("a website can't show one of its pages in a frame", look("1x1+640+500", "-depth", "8", "rgb:-") == b"\xff\xff\xff", look("1x1+640+500", "-depth", "8", "rgb:-"))
    shot("framed")
    ended("framed")
    for way in alone:
        open_tab(f"{W}/{way}")
        time.sleep(1.5)
        ended(way)
    for code in (302, 307):
        for kind, route in (("", "/api/bookmarks/add"), ("-page", "/settings")):
            open_tab(f"{W}/redirect?code={code}&to=" + quote(to(f"redirect-{code}{kind}", route), safe=""))
            time.sleep(1.2)
            ended(f"redirect-{code}{kind}")
    for way in clicked:
        t = open_tab(f"{W}/{way}")
        until(lambda: tab(t).get("title") == "hostile")
        time.sleep(0.6)
        if "ctrl" in way: x("keydown", "ctrl")
        click(640, 600, 2 if "middle" in way else 1)
        if "ctrl" in way: x("keyup", "ctrl")
        time.sleep(1.2)
        ended(way)
    # From one of its own pages to a website that asks at once
    Site.pages["/race"] = "<title>race</title><script>for(let i=0;i<40;i++)fetch(" + J("race") + "+i,{mode:'no-cors'}).catch(()=>0)</script>"
    r = open_tab(OWN + "/about")
    titled(r, "WolfLite — about")
    go(r, W + "/race")
    titled(r, "race")
    time.sleep(1)
    ended("race")

    ways = [w for w in [*everything, *js(), *alone, *clicked]]
    not_run = [w for w in [*alone, *clicked, "race", "framed"] if "/" + w not in asked_for] + [w for w in clicked if js().get(w) != "clicked"]
    check(f"all {len(set(ways))} ways were tried", not not_run, not_run)
    got_in = [u for u in marks() if "got-in" in u] + [str(b) for b in api("/api/bookmarks").get("bookmarks", []) if b.get("title") in ways]
    check("none got anything done", not got_in, got_in)
    check("none could read anything", not [w for w, r in js().items() if "READ" in r], [w for w, r in js().items() if "READ" in r])
    check("none ended on one of its pages", not shown, shown)
    check("none changed a zoom", api("/api/zoom").get("sites") == [{"site": "localhost", "percent": 150}], api("/api/zoom"))
    check("none muted a tab", heard(1) == (False, False), heard(1))

    # ------------------------------------------------------------ sound, in other windows
    def opener(own, small):
        Site.pages["/opens"] = f"""<title>opens</title>{own}<button style="position:fixed;inset:0;width:100%" onclick="const w=window.open('{small}','p','width=400,height=300');setTimeout(()=>w.close(),5000)">x</button>"""
        i = open_tab(W + "/opens")
        titled(i, "opens")
        time.sleep(1.5)
        return i
    def small_there(name): return subprocess.run(["xdotool", "search", "--onlyvisible", "--name", f"^{name}$"], capture_output=True).stdout.strip() != b""
    for own, small, name, before, open_, why in (("", "/loud", "loud", False, True, "a small window's sound counts as its tab's, while it is there"), ("<audio autoplay " + TONE, "/hushed", "hushed", True, True, "a silent one takes nothing from a tab that plays"), ("<audio muted autoplay " + TONE, "/silent", "silent", False, False, "nor adds to one that doesn't")):
        t = opener(own, small)
        was = heard(t)
        click(300, 600)
        shown_ = until(lambda: small_there(name), 4)
        time.sleep(1.5)
        with_it = heard(t)
        until(lambda: not small_there(name))
        after = still(t, before, False)
        check(why, shown_ and was == (before, False) and with_it == (open_, False) and after, (shown_, was, with_it, heard(t)))
        close_tab(t)
    t = open_tab(W + "/tone")
    titled(t, "tone")
    mute(t, 1)
    is_(t, True, True)
    win = api(f"/api/window/new?move={t}").get("win")
    moved = lambda: next(iter(api(f"/api/tabs?win={win}").get("tabs", [])), {})
    check("a muted tab stays muted in a window of its own", win and until(lambda: moved().get("sound") and moved().get("muted")), moved())
    api(f"/api/window/close?win={win}")
    until(lambda: api("/api/state").get("windows") == 1)
    api("/api/window/private?tor=0")
    ports = lambda: [int(p) for p in re.findall(r"FOR TESTS.*http://127\.0\.0\.1:(\d+)", open(T + "/log").read())]
    until(lambda: len(ports()) > 1 and api("/api/tabs", ports()[1]).get("tabs"), 30)
    private = ports()[-1] if len(ports()) > 1 else 0
    t = api("/api/tabs/new?url=" + quote(W + "/tone", safe=""), private).get("tab_id")
    check("a private window says it too", until(lambda: heard(t, private) == (True, False)), heard(t, private))
    check("and mutes", mute(t, 1, private).get("muted") is True and until(lambda: heard(t, private) == (True, True)), heard(t, private))
    api("/api/window/close", private)
    mute(open_tab("https://muted.invalid/"), 1)  # (tabs on this computer's own addresses aren't written down)
    check("WolfLite still runs", app.poll() is None and tabs())
    api("/api/window/close")
    try:
        app.wait(15)
        check("and closes", app.returncode == 0, app.returncode)
    except subprocess.TimeoutExpired:
        check("and closes", False)
    written = open(DATA + "/tabs.json").read() if os.path.exists(DATA + "/tabs.json") else ""
    check("that a tab was muted isn't written down", "muted.invalid" in written and '"muted"' not in written, written[:300])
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
