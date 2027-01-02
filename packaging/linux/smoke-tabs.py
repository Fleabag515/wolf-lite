#!/usr/bin/env python3
"""Headless test of the tabs and the toolbar: that tabs load whatever the others do, that one whose
page's process has died can be used again, that a tab has the address of the page that is in it,
that what drops down from the toolbar lies over the page, that nothing dropped on the toolbar or on one of LiteWolf's own pages takes its place, that a tab
fills the window again after split view, and that closed tabs and windows leave nothing open.

Run under `xvfb-run -a -s "-screen 0 1440x900x24" dbus-run-session --`, like smoke.sh:
    smoke-tabs.py <path-to-wolf-shell> [<folder for screenshots>]
Needs xdotool and ImageMagick. Uses a throwaway data folder, and WOLFLITE_TEST_HTTP to look inside."""
import http.server, json, os, resource, shutil, signal, socket, subprocess, sys, tempfile, threading, time
from urllib.parse import quote, urlsplit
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
    return ok


def until(f, seconds=12):
    end = time.time() + seconds
    while not (r := f()) and time.time() < end:
        time.sleep(0.1)
    return r


# ---------------------------------------------------------------- the website
asked_for, said = [], {}
let_go = threading.Event()  # what is under /held is only answered after this


class Site(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *a): pass

    def do_POST(self):
        self.answer(self.rfile.read(int(self.headers.get("content-length") or 0)).decode())

    def do_GET(self): self.answer("")

    def answer(self, body):
        path, more = urlsplit(self.path).path, {}
        asked_for.append(path)
        out = f"<title>{path}</title><p>This is {path}</p>"
        if path.startswith("/held"):
            let_go.wait(100)
        elif path == "/said":
            r = json.loads(body)
            said[r["at"]] = r["text"]
        elif path == "/slow-picture":
            out += "<img src=/held-picture>"
        elif path.startswith("/many"):
            out += "<script>onload=()=>fetch('/said',{method:'POST',body:JSON.stringify({at:location.pathname,text:document.body.innerText.trim()})})</script>"
        elif path == "/drag":  # all of it is a link; ?to= is the address it gives the drag instead of its own
            out = f"""<title>drag</title><a id=a href="{W}/plain-link" style="position:fixed;inset:0;display:grid;place-items:center;font-size:90px">A link</a><script>
              const to = new URL(location).searchParams.get('to'), tell = (at) => fetch('/said', {{ method: 'POST', body: JSON.stringify({{ at, text: '' }}) }});
              a.ondragstart = (e) => {{ if (to) {{ e.dataTransfer.clearData(); e.dataTransfer.setData('text/uri-list', to); e.dataTransfer.setData('text/plain', to); }} tell('began'); }};
              a.ondragend = () => tell('ended');</script>"""
        elif path == "/chrome":  # (the same path as the toolbar's page, and what that is known by)
            out += "<button id=setbtn>Not the toolbar</button>"
        elif path.startswith("/stays"):  # each does what it can to stay under the address you typed
            # (The title says that it is there. It also opens windows nobody clicked for.)
            out = "<title>stays 0</title><h1>Not your bank</h1><script>let n = 0; setInterval(() => document.title = 'stays ' + ++n, 100);" + {
                "/stays-cancels": "navigation.addEventListener('navigate', (e) => { try { e.preventDefault(); } catch {} });",
                "/stays-stops": "setInterval(() => stop(), 0); setInterval(() => open('/unasked'), 700);",
                "/stays-asks": "addEventListener('beforeunload', (e) => { fetch('/said', { method: 'POST', body: JSON.stringify({ at: 'asked', text: '' }) }); e.preventDefault(); e.returnValue = 'x'; });",
            }[path] + "</script>"
        elif path in ("/red", "/blue"):
            out += f"<style>html {{ background: {path[1:]} }}</style>"
        elif path == "/busy":  # (its process gets to anything else once a second)
            out += "<script>setInterval(() => { const t = performance.now(); while (performance.now() - t < 900); }, 950)</script>"
        elif path == "/size":  # says in its title how big it is, how often that changed, and what you did in it
            out = """<title>size</title><body style="margin:0;height:100vh;background:#284"><input id=i style="position:fixed;left:20px;bottom:40px"><script>
              let changed = 0, clicks = 0;
              const say = () => document.title = `${innerWidth}x${innerHeight} changed ${changed} clicks ${clicks} typed ${i.value}`;
              onresize = () => { changed++; say(); }; onclick = () => { clicks++; say(); }; oninput = say; onload = say; say();
              if (location.search) setTimeout(() => open('/unasked'), 500);</script>"""
        elif path == "/moves":
            out += "<script>if (!history.state) history.pushState(1, '', '/moved')</script>"
        elif path == "/no-scripts":
            more = {"Content-Security-Policy": "sandbox"}
        out = out.encode()
        try:
            self.send_response(200)
            for k, v in {"Content-Type": "text/html; charset=utf-8", "Content-Length": str(len(out)), "Cache-Control": "no-store", **more}.items():
                self.send_header(k, v)
            self.end_headers()
            self.wfile.write(out)
        except OSError:  # (its tab was closed)
            self.close_connection = True


server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site)
server.daemon_threads = True
threading.Thread(target=server.serve_forever, daemon=True).start()
W = f"http://127.0.0.1:{server.server_port}"


# ---------------------------------------------------------------- LiteWolf
def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


T = tempfile.mkdtemp(prefix="wl-tabs-")
PORT = free_port()
os.mkdir(T + "/run", 0o700)
env = {k: v for k, v in os.environ.items() if k != "WOLFLITE_HIDDEN"}
# (WOLFLITE_PORT: a copy of its own, also while an earlier version runs on this computer)
env |= {"WOLFLITE_PORT": str(free_port()), "WOLFLITE_DATA_DIR": T + "/data", "XDG_RUNTIME_DIR": T + "/run", "WOLFLITE_TEST_HTTP": str(PORT), "WEBKIT_DISABLE_SANDBOX_THISISSAFE": "1",
        "WEBKIT_DISABLE_DMABUF_RENDERER": "1", "LIBGL_ALWAYS_SOFTWARE": "1", "GDK_BACKEND": "x11"}
log = open(T + "/log", "w+")


def few_files():
    """It starts with 1024 open files allowed, as on most computers, whatever it is on this one."""
    most = resource.getrlimit(resource.RLIMIT_NOFILE)[1]
    resource.setrlimit(resource.RLIMIT_NOFILE, (1024 if most == resource.RLIM_INFINITY else min(1024, most), most))


app = subprocess.Popen([BIN], env=env, stdout=log, stderr=subprocess.STDOUT, preexec_fn=few_files)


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
def asked(path, times=1): return until(lambda: asked_for.count(path) >= times)
def x(*a): subprocess.run(["xdotool", *map(str, a)], capture_output=True)


def pull(x0, y0, x1, y1):
    """Drags with the mouse, in steps as a hand does."""
    x("mousemove", x0, y0, "mousedown", 1)
    for i in range(1, 12):
        x("mousemove", x0 + 3 * i, y0 + (3 * i if y1 > y0 else -3 * i))
        time.sleep(0.04)
    for to in ((x1 - 8, y1 + 8), (x1, y1), (x1 + 1, y1)):
        x("mousemove", *to)
        time.sleep(0.2)
    x("mouseup", 1)


def replacements():
    """How often LiteWolf has made another toolbar because the one it had was gone."""
    log.flush()
    return open(T + "/log").read().count("the toolbar was gone")


replaced = [0]  # that, before the last drop


def drop(to, place, beside=None):
    """Drags the link in the page to that place on the toolbar, or on the page of the tab `beside`,
    which is then the right half of the window. Did the page see it begin and end?"""
    t = open_tab(W + "/drag?to=" + quote(to, safe=""))
    until(lambda: tab(t).get("title") == "drag" and drawn())
    if beside:
        api(f"/api/tabs/split?id={beside}")
        until(lambda: tab(beside).get("split"))
        time.sleep(1)  # (both get their half)
    said.clear()
    asked_for.clear()
    replaced[0] = replacements()
    pull(200, 400, *place)
    return t, until(lambda: "ended" in said) and "began" in said


def toolbar_works():
    """Ctrl+T opens a tab: that is done by the toolbar's page. (It wasn't replaced for that.)"""
    before = len(tabs())
    ok = until(lambda: x("key", "ctrl+t") or until(lambda: len(tabs()) > before, 3), 15)
    return ok and replacements() == replaced[0]


def kept(): return [(b["title"], b["url"]) for b in api("/api/bookmarks").get("bookmarks", [])]


def counts(i):
    """One of the pages under /stays is in the tab, and its script runs."""
    title = tab(i).get("title", "")
    return title.startswith("stays") and title != "stays 0"


def honest(i, url):
    """The tab was sent elsewhere: is its address soon that of the page that is in it, and does it
    stay so? (That page's title says whether it is still the one at `url`.)"""
    def is_so():
        t = tab(i)
        return bool(t) and t["title"].startswith("stays") == (t["url"] == url)
    if not until(is_so, 4):
        return False
    for _ in range(12):
        time.sleep(0.1)
        if not is_so() and not until(is_so, 1):  # (a new page's title comes a moment after it)
            return False
    return True


def shot(name):
    if SHOTS:
        subprocess.run(["import", "-window", "root", f"{SHOTS}/smoke-tabs-{name}.png"])


def drawn():
    """Is there anything in the window, under the toolbar? (An empty page has one color.)"""
    r = subprocess.run("import -window root png:- | convert png:- -crop 1000x500+140+200 +repage -colorspace Gray -format '%[fx:standard_deviation]' info:", shell=True, capture_output=True)
    return float(r.stdout or 0) > 0.01


def colors():
    """What the page has at its left and at its right edge."""
    x0, w = next(((g[0], g[2]) for g in [window()] if g), (0, 1280))
    r = []
    for at in (x0 + 40, x0 + w - 60):
        out = subprocess.run(f"import -window root png:- | convert png:- -crop 20x20+{at}+500 +repage -format '%[fx:mean.r>0.9&&mean.b<0.1?1:(mean.b>0.9&&mean.r<0.1?2:0)]' info:", shell=True, capture_output=True).stdout
        r.append({b"1": "red", b"2": "blue"}.get(out.strip(), "neither"))
    return tuple(r)


def window():
    """Its x, y, width and height."""
    ids = subprocess.run(["xdotool", "search", "--onlyvisible", "--name", "^LiteWolf$"], capture_output=True, text=True).stdout.split()
    if not ids: return None
    g = subprocess.run(["xdotool", "getwindowgeometry", "--shell", ids[0]], capture_output=True, text=True).stdout
    g = dict(l.split("=") for l in g.split() if "=" in l)
    return int(g["X"]), int(g["Y"]), int(g["WIDTH"]), int(g["HEIGHT"]), ids[0]


def open_files(): return len(os.listdir(f"/proc/{app.pid}/fd"))


def leaves_nothing(what, rounds, once):
    """However often it is done, LiteWolf doesn't have more and more files open."""
    for _ in range(3):  # (what is only opened the first time)
        once()
    time.sleep(1)
    before, done = open_files(), all(once() for _ in range(rounds))
    fine = until(lambda: open_files() < before + 10, 15)
    print(f"      ({rounds} {what} opened and closed: {before} open files before, {open_files()} after)")
    check(f"closed {what} leave no files open", done and fine, (done, before, open_files()))


def pages():
    """The processes of its pages, the oldest first. That one is the toolbar's."""
    parent, found = {}, []
    for p in filter(str.isdigit, os.listdir("/proc")):
        try:
            stat = open(f"/proc/{p}/stat").read()
        except OSError:
            continue
        name, rest = stat[stat.index("(") + 1:stat.rindex(")")], stat[stat.rindex(")") + 2:].split()
        parent[int(p)] = int(rest[1])
        if name.startswith("WebKitWebProces") and rest[0] != "Z":
            found.append((int(rest[19]), int(p)))

    def ours(p):
        while p in parent:
            if p == app.pid: return True
            p = parent[p]
        return False
    return [p for _, p in sorted(found) if ours(p)]


def kill_pages():
    """All but the toolbar's. None that is just being started: WebKitGTK ends the whole program if
    one goes before it has said who it is."""
    def age(p):
        try:
            return float(open("/proc/uptime").read().split()[0]) - int(open(f"/proc/{p}/stat").read().rsplit(")", 1)[1].split()[19]) / os.sysconf("SC_CLK_TCK")
        except OSError:
            return 99  # (gone)
    all = until(lambda: (found := pages()[1:]) and min(map(age, found)) > 1 and found, 20) or []
    for p in all:
        try:
            os.kill(p, signal.SIGKILL)
        except ProcessLookupError:
            pass


try:
    check("LiteWolf starts", until(lambda: tabs(), 40))
    until(lambda: front().get("title") == "LiteWolf start", 30)
    check("the start page is drawn", until(drawn))

    # ------------------------------------------------------------ what is dropped on the toolbar
    api("/api/bookmarks/add?title=First&url=" + quote(W + "/first", safe=""))
    until(lambda: api("/api/state").get("bar"))
    STRIP, BAR, BUTTONS, ADDRESS = (1000, 20), (1000, 101), (130, 60), (500, 60)

    t, done = drop("", STRIP)
    check("a link dropped on the tab strip opens in a new tab", done and until(lambda: any(o["url"] == W + "/plain-link" and o["id"] != t for o in tabs()), 6), tabs())
    check("and the toolbar is still there", toolbar_works())
    t, done = drop("", BAR)
    check("one dropped on the bookmarks bar is bookmarked, at the end", done and until(lambda: kept() == [("First", W + "/first"), ("A link", W + "/plain-link")], 6), kept())
    check("and the toolbar is still there", toolbar_works())
    shot("dropped")

    refused = [("", BUTTONS), ("", ADDRESS)]
    for to in (OWN + "/settings", "file:///etc/hostname", f"javascript:void(new Image().src='{W}/ran')"):
        refused += [(to, STRIP), (to, BAR), (to, BUTTONS)]
    refused.append((W + "/chrome", BUTTONS))
    for to, place in refused:
        for o in tabs()[1:]:
            close_tab(o["id"])
        marks = kept()
        t, done = drop(to, place)
        what = f"{to.split('(')[0] or 'a link'} dropped at {place}"
        works = toolbar_works()
        rest = [o["url"] for o in tabs() if o["id"] != t]
        check(what + ": the toolbar stays, and nothing comes of it",
              done and works and kept() == marks and "/ran" not in asked_for and W + "/plain-link" not in rest and OWN + "/settings" not in rest and not any(u.startswith("file") for u in rest),
              (done, works, kept(), rest, "/ran" in asked_for))
    shot("refused")

    # The toolbar's own drags still work: a tab to another place, and onto the bar.
    for o in tabs()[1:]:
        close_tab(o["id"])
    a, b = open_tab(W + "/tab-a"), open_tab(W + "/tab-b")
    titled(a, "/tab-a"), titled(b, "/tab-b")
    order = [o["id"] for o in tabs()]
    time.sleep(0.5)  # (they slide into place)
    pull(60, 20, 900, 20)
    check("a tab is dragged to the end of the strip", until(lambda: [o["id"] for o in tabs()] == order[1:] + order[:1], 6), tabs())
    time.sleep(0.5)
    pull(60, 20, 1000, 101)
    check("and one onto the bookmarks bar", until(lambda: ("/tab-a", W + "/tab-a") in kept(), 6), kept())
    for o in tabs()[1:]:
        close_tab(o["id"])

    # Nor does one of LiteWolf's own pages, in the other half of the window, run or show what is
    # dropped on it. (It may ask LiteWolf for anything.) At a text, and at a slider: that is a
    # field too, but none for text.
    for page, place in (("/settings", (900, 400)), ("/settings#dim-strength", (1180, 160)), ("/history", (900, 600))):
        for to in (f"javascript:void(new Image().src='{W}/ran')", ""):
            own = open_tab(OWN + page)
            until(lambda: tab(own).get("title", "").startswith("LiteWolf —") and drawn())
            t, done = drop(to, place, own)
            time.sleep(1)
            check(f"{to.split('(')[0] or 'a link'} dropped on {page}: it stays, and nothing comes of it",
                  done and "/ran" not in asked_for and "/plain-link" not in asked_for and tab(own).get("url") == OWN + page, (done, asked_for, tab(own)))
            shot("dropped-on" + page.split("#")[0].replace("/", "-"))
            close_tab(t), close_tab(own)
    # Its own drags still work: a bookmark to another place in the list.
    own = open_tab(OWN + "/bookmarks")
    until(lambda: tab(own).get("title") == "LiteWolf — bookmarks" and drawn())
    time.sleep(0.5)
    marks = kept()
    pull(500, 310, 500, 412)
    check("a bookmark is dragged further down its page", len(marks) == 3 and until(lambda: kept() == [marks[1], marks[0], marks[2]], 6), (marks, kept()))
    close_tab(own)

    # ------------------------------------------------------------ the tab that is kept ready
    if check("a tab is kept ready", until(lambda: len(pages()) >= 3, 40), pages()):
        kill_pages()
        t = open_tab(OWN + "/start")
        check("its process has died: the next new tab isn't empty", t and until(lambda: front().get("id") == t) and until(drawn), front())
        shot("ready")

    # ------------------------------------------------------------ a page whose process has died
    t = open_tab(W + "/one")
    titled(t, "/one")
    go(t, W + "/two")
    check("a typed address", titled(t, "/two"), tab(t))

    def again(do, done):
        """(Once more if nothing comes of it: until the engine notices that the process has died,
        it is still sent there. One too many does nothing: there is no page further back.)"""
        for _ in range(4):
            do()
            if until(done, 4):
                return True

    def act(what, path, times): return again(lambda: api("/api/tabs/action?action=" + what), lambda: asked_for.count(path) >= times)

    kill_pages()
    check("its process has died: reload brings the page back", act("reload", "/two", 2))
    kill_pages()
    check("back too", act("back", "/one", 2))
    until(lambda: tab(t).get("title") == "/one")
    seen = asked_for.count("/two")  # (it may have been asked for once more than that)
    kill_pages()
    check("forward too", act("fwd", "/two", seen + 1))
    until(lambda: tab(t).get("title") == "/two")
    kill_pages()
    check("and so does a typed address", again(lambda: go(t, W + "/typed"), lambda: tab(t).get("title") == "/typed"), tab(t))
    go(t, W + "/no-scripts")
    titled(t, "/no-scripts")
    check("a page without scripts: reload", act("reload", "/no-scripts", 2))
    go(t, W + "/left")
    check("and a typed address", titled(t, "/left"), tab(t))
    shot("end")

    # ------------------------------------------------------------ the address is that of the page
    t = open_tab(W + "/one")
    titled(t, "/one")
    go(t, W + "/held-typed")
    asked("/held-typed")
    check("a page that doesn't come: the tab keeps its address, and says where it is going",
          (tab(t).get("url"), tab(t).get("going_to")) == (W + "/one", W + "/held-typed"), tab(t))
    shot("going")
    go(t, W + "/two")
    check("another one instead", titled(t, "/two") and tab(t).get("url") == W + "/two", tab(t))
    check("that is all it is going to", until(lambda: "going_to" in tab(t) and tab(t)["going_to"] is None, 5), tab(t))

    # Two addresses one right after the other, while the page is busy: how the first one ends says
    # nothing about the second. (Each time at another point of what the page does.)
    for second in (OWN + "/settings", W + "/held-second"):
        lost = []
        tries = (W + "/held-first", OWN + "/about") * (3 if second.startswith(OWN) else 2)
        for first in tries:
            t = open_tab(W + "/busy")
            titled(t, "/busy")
            time.sleep(1 + 0.13 * (asked_for.count("/busy") % 7))
            seen = asked_for.count(second[len(W):])
            go(t, first)
            time.sleep(0.25)
            go(t, second)
            if second.startswith(OWN):
                ok = until(lambda: tab(t).get("title") == "LiteWolf — settings", 6) and tab(t).get("url") == second
            else:
                ok = until(lambda: asked_for.count("/held-second") > seen, 6)
                time.sleep(0.5)
                ok = ok and tab(t).get("going_to") == second
            if not ok: lost.append((first, tab(t)))
            close_tab(t)
        check(f"a busy page, sent elsewhere and then to {second}: that is where it goes", not lost, f"{len(lost)} of {len(tries)}: {lost[:1]}")

    other = W.replace("127.0.0.1", "localhost")
    for how in ("cancels", "stops", "asks"):
        for to, times in ((other + "/bank", 3), (OWN + "/settings", 5)):
            if how != "stops": times = 1
            lied = []
            for _ in range(times):
                bad = W + "/stays-" + how
                t = open_tab(bad)
                loaded = until(lambda: counts(t))
                said.clear()
                if how == "asks":  # (it may only ask once you have done something on it)
                    time.sleep(0.5)
                    x("mousemove", 700, 600, "click", 1)
                    time.sleep(0.3)
                there = len(tabs())
                go(t, to)
                tried = loaded and (how != "asks" or until(lambda: "asked" in said))
                if not tried or not honest(t, bad) or len(tabs()) != there:
                    lied.append((tab(t), len(tabs()) - there, "" if tried else "it did not get to that"))
                    shot("stays-" + how)
                if how == "asks": shot(how)
                close_tab(t)
                for o in tabs():
                    if o["url"].endswith("/unasked"): close_tab(o["id"])
            check(f"a page that {how}, sent to {to}: the address is that of the page", not lied, f"{len(lied)} of {times}: {lied[:1]}")

    # The same with the keyboard, in the address bar itself.
    for how in ("cancels", "stops"):
        bad = W + "/stays-" + how
        t = open_tab(bad)
        loaded = until(lambda: counts(t))
        x("mousemove", *ADDRESS, "click", 1)
        time.sleep(0.5)
        x("key", "ctrl+a")
        x("type", "--delay", 20, other + "/bank-typed")
        time.sleep(0.4)
        seen = asked_for.count("/bank-typed")
        x("key", "Return")
        ok = loaded and honest(t, bad)
        ok = ok and until(lambda: tab(t).get("going_to", "") is None, 8)  # (and it doesn't go on saying that it is on the way)
        shot("typed-" + how)
        check(f"typed on a page that {how}: the address is that of the page", ok and (how == "stops" or asked_for.count("/bank-typed") > seen), tab(t))
        close_tab(t)

    # Back and forward within a page.
    def at(path): return until(lambda: tab(t).get("url") == path, 6)
    t = open_tab(W + "/moves")
    at(W + "/moved"), titled(t, "/moves")
    time.sleep(0.5)
    visits = [h["url"] for h in api("/api/history").get("items", [])]
    check("a page that changes its address while it loads is one visit", visits.count(W + "/moved") == 1, visits)
    close_tab(t)
    for what, back, fwd in (("the button", lambda: api("/api/tabs/action?action=back"), lambda: api("/api/tabs/action?action=fwd")),
                            ("the keyboard", lambda: x("key", "alt+Left"), lambda: x("key", "alt+Right"))):
        for page, part in ((W + "/one", W + "/one#part"), (OWN + "/settings", OWN + "/settings#youtube"), (W + "/moves", W + "/moved")):
            t = open_tab(page)
            until(lambda: tab(t).get("title") not in (None, "New Tab"))
            if not page.endswith("/moves"):
                go(t, part)
            ok = at(part)
            time.sleep(0.3)
            x("mousemove", 700, 600)  # (keys go to the window under the mouse)
            back()
            ok = ok and at(page)
            seen = tab(t)
            fwd()
            check(f"back from {part} with {what}, and forward", ok and at(part), (seen, tab(t)))
            close_tab(t)

    # ------------------------------------------------------------ each loads by itself
    a = open_tab(W + "/slow-picture")
    check("a page whose picture doesn't come", asked("/held-picture"))
    b = open_tab(W + "/meanwhile")
    check("another tab loads in the meantime", titled(b, "/meanwhile"), tab(b))
    c = open_tab(W + "/held-page")
    check("so does one whose site doesn't answer", asked("/held-page"))
    d = open_tab(W + "/never-seen")
    for i in (c, a, d):
        close_tab(i)
    b = open_tab(W + "/after")
    check("those were closed: the next tab loads", titled(b, "/after"), tab(b))
    c = open_tab(OWN + "/about")
    check("one of LiteWolf's own pages does too", titled(c, "LiteWolf — about"), tab(c))
    visits = [h["url"] for h in api("/api/history").get("items", [])]
    check("the history has what was loaded, once, and not what never came", visits.count(W + "/after") == 1 and W + "/held-page" not in visits, visits)
    let_go.set()

    said.clear()
    many = {open_tab(W + f"/many-{i}"): f"/many-{i}" for i in range(8)}
    check("many tabs at once: each gets its page", until(lambda: len(said) == len(many), 40), said)
    check("and only that", all(said.get(p) == f"This is {p}" for p in many.values()) and all(titled(i, p) for i, p in many.items()), said)
    for i in many:
        close_tab(i)

    # ------------------------------------------------------------ a tab fills its window
    for o in tabs()[1:]:
        close_tab(o["id"])
    a, b = open_tab(W + "/red"), open_tab(W + "/blue")
    titled(a, "/red"), titled(b, "/blue")
    check("a tab fills the window", until(lambda: colors() == ("blue", "blue")), colors())
    api(f"/api/tabs/split?id={a}")
    check("split view: two next to each other", until(lambda: colors() == ("blue", "red")), colors())
    shot("split")
    api(f"/api/tabs/split?id={a}")
    check("without it: one again", until(lambda: colors() == ("blue", "blue")), colors())
    api(f"/api/tabs/activate?id={a}")
    check("and the other one fills the window too", until(lambda: colors() == ("red", "red")), colors())
    shot("unsplit")
    # The button for it, by mouse.
    wx, wy, ww, wh, _ = window()
    press = lambda at: x("mousemove", wx + at[0], wy + at[1], "sleep", "0.3", "click", 1)
    button = (ww - 160, 62)
    halves = lambda: [next((t["id"] for t in tabs() if t["split"] == h), None) for h in ("left", "right")]
    line = lambda at: subprocess.run(f"import -window root png:- | convert png:- -crop 1x1+{wx + at}+{wy + 82 + bar} +repage -format '%[fx:mean.b-mean.r>0.3]' info:", shell=True, capture_output=True).stdout == b"1"
    bar = 34 * bool(api("/api/state").get("bar"))
    api(f"/api/tabs/activate?id={b}"), api(f"/api/tabs/activate?id={a}")
    press(button)
    check("the button puts the tab used before next to this one", until(lambda: colors() == ("red", "blue")) and halves() == [a, b] and front()["id"] == a, (colors(), halves()))
    check("a line is over the half in front", until(lambda: line(100) and not line(ww - 100), 4))
    press((ww - 200, 500))
    check("a click on the other half brings it to the front, in its place", until(lambda: front()["id"] == b and line(ww - 100) and not line(100), 5) and halves() == [a, b] and colors() == ("red", "blue"), (front(), halves(), colors()))
    shot("split-right-in-front")
    c = open_tab(W + "/red")
    check("another tab takes the half in front", until(lambda: colors() == ("red", "red")) and halves() == [a, c] and front()["id"] == c, (halves(), colors()))
    close_tab(c)
    check("closing one of them leaves the other one, in all of the window", until(lambda: colors() == ("red", "red")) and front()["id"] == a and halves() == [None, None], (front(), halves(), colors()))
    press(button), until(lambda: halves()[0])
    press(button)
    check("another click ends it", until(lambda: halves() == [None, None] and colors() == ("red", "red"), 5), (halves(), colors()))
    lone = api("/api/window/new?url=" + quote(W + "/blue", safe="")).get("win")
    there = lambda: api(f"/api/tabs?win={lone}").get("tabs", [])
    until(lambda: any(t["title"] == "/blue" for t in there()))
    api(f"/api/tabs/split?win={lone}")
    check("with only one tab, a new one opens next to it", until(lambda: [(t["split"], t["active"]) for t in there()] == [("left", False), ("right", True)], 5), there())
    time.sleep(1)
    shot("split-new-tab")
    api(f"/api/window/close?win={lone}")
    until(lambda: api("/api/state").get("windows") == 1)
    # The window gets another size while a tab is out of sight.
    before = window()
    x("windowsize", before[4], 900, before[3])
    check("a narrower window", until(lambda: window()[2] == 900 and colors() == ("red", "red")), (window(), colors()))
    api(f"/api/tabs/activate?id={b}")
    until(lambda: colors() == ("blue", "blue"))
    x("windowsize", before[4], before[2], before[3])
    until(lambda: window()[2] == before[2] and colors() == ("blue", "blue"))
    api(f"/api/tabs/activate?id={a}")
    check("a tab fills one that has grown in the meantime", until(lambda: colors() == ("red", "red")), (window(), colors()))
    close_tab(a), close_tab(b)

    # ------------------------------------------------------------ what drops down from the toolbar
    for m in api("/api/bookmarks").get("bookmarks", []):
        api(f"/api/bookmarks/remove?id={m['id']}")
    folder = api("/api/bookmarks/folder?title=Folder").get("id")
    for n in range(6):
        api(f"/api/bookmarks/add?title=Page%20{n}&in={folder}&before=0&url=" + quote(f"{W}/in-folder-{n}", safe=""))
    t = open_tab(W + "/size")
    until(lambda: "changed" in tab(t).get("title", ""))
    time.sleep(1)
    wx, wy, ww, wh, _ = window()
    size, clicks, text = tab(t)["title"].split()[0], 0, ""

    def title(): return f"{size} changed 0 clicks {clicks} typed {text}".strip()

    def green(at):
        """Is the page to be seen there?"""
        out = subprocess.run(f"import -window root png:- | convert png:- -crop 1x1+{wx + at[0]}+{wy + at[1]} +repage -depth 8 rgb:-", shell=True, capture_output=True).stdout
        return tuple(out[:3]) == (0x22, 0x88, 0x44)

    def click(at): x("mousemove", wx + at[0], wy + at[1], "click", 1)
    OUTSIDE = (600, 180)  # next to a folder of the bar, below the shelves
    # (the button, a place that its panel covers)
    DROPS = {"a bookmark folder": ((40, 101), (60, 170)), "the dimming options": ((ww - 194, 62), (ww - 250, 148)), "the add-ons": ((ww - 58, 62), (ww - 120, 148)), "the star's panel": ((ww - 262, 62), (ww - 220, 130))}
    check("the page is there", green(OUTSIDE) and title() == tab(t)["title"], tab(t))
    for what, (button, inside) in DROPS.items():
        def opens():
            click(button)
            return until(lambda: not green(inside), 6)
        name = what.split()[-1].split("'")[0]
        opened = opens()
        time.sleep(0.5)
        shot("over-" + name)
        check(f"{what} lies over the page, which keeps its size", opened and green(OUTSIDE) and tab(t)["title"] == title(), (opened, green(OUTSIDE), tab(t)["title"], title()))
        click(OUTSIDE)
        clicks += 1
        check("... a click on the page closes it, and gets there", until(lambda: green(inside) and tab(t)["title"] == title(), 6), (green(inside), tab(t)["title"], title()))
        click((170, wh - 50))
        clicks += 1
        x("type", "a")
        text += "a"
        check("... and you can type in the page", until(lambda: tab(t)["title"] == title(), 6), (tab(t)["title"], title()))
        opened = opens()
        x("key", "Escape")
        check("... Escape closes it too", opened and until(lambda: green(inside), 6) and tab(t)["title"] == title(), (opened, tab(t)["title"]))
        time.sleep(0.5)
        x("type", "b")
        text += "b"
        check("... and the keys go to the page again", until(lambda: tab(t)["title"] == title(), 6), (tab(t)["title"], title()))
    for m in api("/api/bookmarks").get("bookmarks", []):  # (the one the star has made)
        if m["id"] != folder: api(f"/api/bookmarks/remove?id={m['id']}")
    p = open_tab(W + "/size?pops")  # (it opens a window nobody clicked for, and that is told by itself)
    told = until(lambda: not green((ww - 300, 150)) and green(OUTSIDE) and "changed" in tab(p)["title"] and api("/api/state").get("popup"))
    time.sleep(0.5)
    shot("over-blocked")
    check("what was blocked is told over the page, which keeps its size", told and tab(p)["title"].startswith(f"{size} changed 0 "), (told, tab(p)["title"]))
    close_tab(p)
    other = open_tab(W + "/red")
    until(lambda: colors() == ("red", "red"))
    api(f"/api/tabs/activate?id={t}")
    until(lambda: green(OUTSIDE))
    click(DROPS["a bookmark folder"][0])
    opened = until(lambda: not green((60, 170)), 6)
    api(f"/api/tabs/activate?id={other}")
    check("another tab: the folder closes", opened and until(lambda: colors() == ("red", "red")) and until(lambda: subprocess.run(
        f"import -window root png:- | convert png:- -crop 1x1+{wx + 60}+{wy + 170} +repage -depth 8 rgb:-", shell=True, capture_output=True).stdout[:3] == b"\xff\0\0", 6), opened)
    api(f"/api/tabs/activate?id={t}")
    # (split view: the page has half the window, and its size changes once)
    api(f"/api/tabs/split?id={other}")
    until(lambda: colors()[1] == "red")
    time.sleep(1)
    halves = tab(t)["title"]
    click(DROPS["a bookmark folder"][0])
    opened = until(lambda: not green((60, 170)), 6)
    time.sleep(0.5)
    shot("over-split")
    check("split view: both halves keep their size under a folder", opened and colors()[1] == "red" and tab(t)["title"] == halves, (opened, colors(), halves, tab(t)["title"]))
    x("key", "Escape")
    api(f"/api/tabs/split?id={other}")
    close_tab(other), close_tab(t)

    # ------------------------------------------------------------ what is closed is gone
    limits = next(l.split()[3:5] for l in open(f"/proc/{app.pid}/limits") if l.startswith("Max open files"))
    check("as many files may be open as the system allows", limits[0] == limits[1], limits)

    def a_tab():
        i = open_tab(OWN + "/about")
        ok = until(lambda: tab(i).get("title") == "LiteWolf — about")
        close_tab(i)
        return ok

    def a_window():
        w = api("/api/window/new?url=" + quote(W + "/one", safe="")).get("win")
        ok = w and until(lambda: any(t["title"] == "/one" for t in api(f"/api/tabs?win={w}").get("tabs", [])) and api(f"/api/tabs?win={w}").get("win") == w)
        api(f"/api/window/close?win={w}")
        return ok and until(lambda: api("/api/state").get("windows") == 1)
    leaves_nothing("tabs", 60, a_tab)
    leaves_nothing("windows", 12, a_window)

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
    let_go.set()
    if fails:
        log.seek(0)
        print("--- its messages:\n" + log.read()[-3000:])
        shot("failed")
    if app.poll() is None:
        app.kill()
        app.wait()
    shutil.rmtree(T, ignore_errors=True)
print("TABS TEST OK" if not fails else f"TABS TEST FAILED ({fails})")
sys.exit(1 if fails else 0)
