#!/usr/bin/env python3
"""Test of WolfLite.app on a Mac: that it runs, that its own pages answer nobody else, what its
tabs do, and how a second start, a private window and a link from another program arrive.
    smoke.py <path-to-WolfLite.app> [<folder for screenshots>]
Uses throwaway data folders. Puts one file into ~/Downloads and takes it away again.

Checks that need real clicks and keys are made too, if this program may send them (System
Settings, Privacy & Security, Accessibility). If not, that is said and they are left out; where
CI is set, it is a failure. Close Mail first: some checks look whether it is started."""
import http.server, json, os, re, shutil, socket, subprocess, sys, tempfile, threading, time
from urllib.error import HTTPError
from urllib.parse import parse_qsl, quote, urlsplit
from urllib.request import ProxyHandler, Request, build_opener

APP = os.path.abspath(sys.argv[1])
BIN = APP + "/Contents/MacOS/wolf-shell"
SHOTS = sys.argv[2] if len(sys.argv) > 2 else None
direct = build_opener(ProxyHandler({}))
fails = done = 0


def check(what, ok, more=""):
    global fails, done
    fails, done = fails + (not ok), done + 1
    print(("PASS: " if ok else "FAIL: ") + what + ("" if ok or more == "" else f"  ({more})"), flush=True)
    return ok


def until(f, seconds=15):
    end = time.time() + seconds
    while not (r := f()) and time.time() < end:
        time.sleep(0.1)
    return r


# ---------------------------------------------------------------- a website
said, cookies = {}, {}


class Site(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    pages = {}

    def log_message(self, *a): pass
    def do_POST(self): self.do_GET()

    def do_GET(self):
        body = self.rfile.read(int(self.headers.get("content-length") or 0)).decode("utf8", "replace")
        u = urlsplit(self.path)
        out, more = self.pages.get(u.path, f"<title>site {u.path}</title>hello"), {}
        cookies[u.path] = self.headers.get("cookie", "")
        if u.path == "/said":
            said.update(json.loads(body))
        elif u.path == "/file":
            more = {"Content-Disposition": 'attachment; filename="wolflite-smoke.txt"', "Content-Type": "text/plain"}
        elif u.path == "/cookie":
            more = {"Set-Cookie": "who=normal; Max-Age=9999"}
        out = out.encode()
        self.send_response(200)
        for k, v in {"Content-Type": "text/html; charset=utf-8", "Content-Length": str(len(out)), "Cache-Control": "no-store", **more}.items():
            self.send_header(k, v)
        self.end_headers()
        self.wfile.write(out)


site = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site)
site.daemon_threads = True
threading.Thread(target=site.serve_forever, daemon=True).start()
W, OTHER = f"http://127.0.0.1:{site.server_port}", f"http://localhost:{site.server_port}"
SAY = "const say=o=>fetch('/said',{method:'POST',body:JSON.stringify(o)});"


# ---------------------------------------------------------------- WolfLite
class Wolf:
    """One that runs, by its port."""
    def __init__(self, port): self.port, self.key = port, None

    def get(self, path, headers={}):
        try:
            with direct.open(Request(f"http://127.0.0.1:{self.port}{path}", headers=headers), timeout=8) as r:
                return r.status, r.read().decode("utf8", "replace")
        except HTTPError as e:
            return e.code, ""
        except OSError as e:
            return 0, str(e)

    def api(self, path):
        if not self.key:
            m = re.search(r'data-key="([^"]+)"', self.get("/settings")[1])
            self.key = m and m[1]
        try:
            return json.loads(self.get(path, {"X-Wolf-Key": self.key or ""})[1])
        except ValueError:
            return {}

    def tabs(self): return self.api("/api/tabs").get("tabs", [])
    def tab(self, i): return next((t for t in self.tabs() if t["id"] == i), {})
    def open(self, url): return self.api("/api/tabs/new?url=" + quote(url, safe="")).get("tab_id")
    def go(self, i, url): self.api(f"/api/tabs/navigate?id={i}&url=" + quote(url, safe=""))
    def titled(self, i, title, s=20): return until(lambda: self.tab(i).get("title") == title, s)
    def has(self, url): return any(t["url"] == url for t in self.tabs())


def ports(pid):
    out = subprocess.run(["lsof", "-nP", "-a", "-iTCP", "-sTCP:LISTEN", "-p", str(pid), "-Fn"], capture_output=True, text=True).stdout
    return [l[1:] for l in out.splitlines() if l.startswith("n")]
def wolf_of(pid): return Wolf(int(until(lambda: ports(pid), 30)[0].rsplit(":", 1)[1]))
def pids(pattern): return [int(p) for p in subprocess.run(["pgrep", "-f", pattern], capture_output=True, text=True).stdout.split()]
def shot(name):
    if SHOTS:
        subprocess.run(["screencapture", "-x", f"{SHOTS}/smoke-macos-{name}.png"])


T = tempfile.mkdtemp(prefix="wl-smoke-")
# (The window stays clear of the Dock: macOS 26 stops any window there that is dragged down.)
def fresh(name):
    d = f"{T}/{name}"
    os.mkdir(d)
    json.dump({"at": [20, 60], "size": [900, 480], "maximized": False}, open(d + "/window.json", "w"))
    return d
def environment(data): return {k: v for k, v in os.environ.items() if not k.startswith("WOLFLITE_")} | {"WOLFLITE_DATA_DIR": data}


# A small program that clicks and types (nothing on a Mac does it from a script).
HAND = """
import AppKit
let a = CommandLine.arguments
if a[1] == "may" { exit(AXIsProcessTrusted() || CGPreflightPostEventAccess() ? 0 : 1) }
if a[1] == "button" {  // presses the one of that name in that program
  func of(_ e: AXUIElement, _ what: String) -> AnyObject? { var v: AnyObject?; AXUIElementCopyAttributeValue(e, what as CFString, &v); return v }
  func press(_ e: AXUIElement, _ depth: Int) -> Bool {
    if of(e, kAXRoleAttribute) as? String == kAXButtonRole && of(e, kAXTitleAttribute) as? String == a[3] { return AXUIElementPerformAction(e, kAXPressAction as CFString) == .success }
    return depth < 6 && (of(e, kAXChildrenAttribute) as? [AXUIElement] ?? []).contains { press($0, depth + 1) }
  }
  let windows = of(AXUIElementCreateApplication(pid_t(a[2])!), kAXWindowsAttribute) as? [AXUIElement] ?? []
  exit(windows.contains { press($0, 0) } ? 0 : 1)
}
if a[1] == "where" {  // the corner of that program's window
  for w in CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as! [[String: Any]] where "\\(w["kCGWindowOwnerPID"]!)" == a[2] && "\\(w["kCGWindowLayer"]!)" == "0" {
    let b = w["kCGWindowBounds"] as! [String: Any]; print("\\(b["X"]!) \\(b["Y"]!)"); exit(0)
  }
  exit(1)
}
let cmd = a.contains("cmd")
func post(_ e: CGEvent?) { if cmd { e?.flags = .maskCommand } else { e?.flags = [] }; e?.post(tap: .cghidEventTap); usleep(60000) }
if a[1] == "click" {
  let p = CGPoint(x: Double(a[2])!, y: Double(a[3])!)
  for t in [CGEventType.mouseMoved, .leftMouseDown, .leftMouseUp] { post(CGEvent(mouseEventSource: nil, mouseType: t, mouseCursorPosition: p, mouseButton: .left)) }
} else if a[1] == "drag" {
  let flick = a.contains("flick")  // so quick that the button is up before WolfLite can act on it
  var p = CGPoint(x: Double(a[2])!, y: Double(a[3])!)
  func mouse(_ t: CGEventType) { post(CGEvent(mouseEventSource: nil, mouseType: t, mouseCursorPosition: p, mouseButton: .left)) }
  if flick {
    func now(_ t: CGEventType) { CGEvent(mouseEventSource: nil, mouseType: t, mouseCursorPosition: p, mouseButton: .left)?.post(tap: .cghidEventTap) }
    mouse(.mouseMoved); now(.leftMouseDown)
    p.x += Double(a[4])!; p.y += Double(a[5])!
    now(.leftMouseDragged); now(.leftMouseUp); exit(0)
  }
  mouse(.mouseMoved); mouse(.leftMouseDown); usleep(400000)
  for _ in 1...20 { p.x += Double(a[4])! / 20; p.y += Double(a[5])! / 20; mouse(.leftMouseDragged) }
  usleep(200000); mouse(.leftMouseUp)
} else { for d in [true, false] { post(CGEvent(keyboardEventSource: nil, virtualKey: CGKeyCode(a[2])!, keyDown: d)) } }
"""
STOP = "Don't let this page ask again"
def hand(*a): return subprocess.run([T + "/hand", *map(str, a)]).returncode == 0


log = open(T + "/log", "w+")
app = None
try:
    data = fresh("data")
    app = subprocess.Popen([BIN], env=environment(data), stdout=log, stderr=subprocess.STDOUT)
    w = wolf_of(app.pid)
    check("it runs and answers", until(w.tabs, 40))
    r = w.api("/api/update")
    check("it says from the start that it can't update itself", "can't update itself" in r.get("cannot", ""), r)
    check("on this computer only", all(p.startswith("127.0.0.1:") for p in ports(app.pid)), ports(app.pid))
    first = w.tabs()[0]["id"]
    check("the start page is there", w.titled(first, "WolfLite start"), w.tabs())

    # ---------------------------------------------------- who its port answers
    check("nothing is told without the key", [w.get(p)[0] for p in ("/api/tabs", "/api/history", "/api/report-title", "/api/sb/decision")] == [403] * 4)
    check("nor with a wrong one", w.get("/api/tabs", {"X-Wolf-Key": "0" * len(w.key)})[0] == 403)
    check("nor to a website that had it", w.get("/api/tabs", {"X-Wolf-Key": w.key, "Origin": "https://evil.test"})[0] == 403)
    check("nor by another name for this computer", w.get("/settings", {"Host": "evil.test"})[0] == 403)

    P = f"http://127.0.0.1:{w.port}"
    add = lambda way: f"{P}/api/bookmarks/add?title={way}&url=https%3A%2F%2F{way}.invalid%2F"
    ipc = lambda way: json.dumps(json.dumps({"i": 1, "p": add(way)[len(P):]}))
    Site.pages["/evil"] = f"""<title>evil</title><img src="{add('img')}"><iframe src="{add('iframe')}"></iframe><script src="{add('script')}"></script>
<link rel=stylesheet href="{add('css')}"><iframe name=f></iframe><form id=form method=post target=f action="{add('form')}"></form><iframe id=blank></iframe>
<script>{SAY}(async()=>{{
  const no=e=>'refused';
  form.submit();
  await fetch("{add('fetch')}",{{mode:'no-cors'}}).catch(no);
  await fetch("{add('post')}",{{mode:'no-cors',method:'POST',body:'x'}}).catch(no);
  navigator.sendBeacon("{add('beacon')}");
  const read=await fetch("{P}/settings").then(r=>r.text()).then(t=>/data-key/.test(t)?'KEY':'no key').catch(no);
  const h=webkit.messageHandlers.ipc;
  h.postMessage({ipc('ipc')});
  // (what isn't a text, or comes from a page without an address)
  h.postMessage({{a:1}}); h.postMessage(null);
  const b=blank.contentWindow; b.webkit.messageHandlers.ipc.postMessage({ipc('blank')}); b.webkit.messageHandlers.ipc.postMessage('x');
  const popup=String(window.open('/popup'));
  await say({{[location.hostname]:{{read,port:String(window.WL_PORT),popup}}}});
  document.title='evil done';
}})()</script>"""
    for base, name in ((W, "127.0.0.1"), (OTHER, "localhost")):
        i = w.open(base + "/evil")
        check(f"a website is opened ({name})", w.titled(i, "evil done"), w.tab(i))
        until(lambda: name in said)
        r = said.get(name, {})
        check("it can't read WolfLite's pages", r.get("read") == "refused", r)
        check("it isn't told the port", r.get("port") == "undefined", r)
        check("it opens no window that nobody clicked for", r.get("popup") == "null", r)
    time.sleep(2)
    marks = [b["title"] for b in w.api("/api/bookmarks").get("bookmarks", [])]
    check("nothing it tried got through", marks == [], marks)
    check("no tab came of it", not w.has(W + "/popup") and not w.has(OTHER + "/popup"))
    w.api("/api/bookmarks/add?title=ours&url=https%3A%2F%2Fours.invalid%2F")
    check("(what WolfLite's own pages ask for does)", [b["title"] for b in w.api("/api/bookmarks").get("bookmarks", [])] == ["ours"])

    # ------------------------------------------------------------ what a tab does
    i = w.open(W + "/plain")
    check("the title of a page", w.titled(i, "site /plain"))
    w.go(i, W + "/next")
    check("a tab goes to another address", w.titled(i, "site /next") and w.tab(i)["url"] == W + "/next", w.tab(i))
    w.api("/api/tabs/activate?id=%s" % i)
    w.api("/api/tabs/action?action=back")
    check("and back", until(lambda: w.tab(i).get("url") == W + "/plain"), w.tab(i))
    Site.pages["/moves"] = "<title>moves</title><script>setTimeout(()=>history.pushState(0,'','/moved'),1500)</script>"
    i = w.open(W + "/moves")
    check("a page that changes its own address", until(lambda: w.tab(i).get("url") == W + "/moved"), w.tab(i))
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        nobody = f"http://127.0.0.1:{s.getsockname()[1]}"
    i = w.open(nobody + "/x")
    check("a page that can't be loaded says so", w.titled(i, nobody), w.tab(i))
    shot("error")

    Site.pages["/ads"] = f"""<title>ads</title><script>{SAY}
const t=u=>new Promise(r=>{{const s=document.createElement('script');s.onload=()=>r('loaded');s.onerror=()=>r('stopped');s.src=u;document.head.append(s)}});
(async()=>{{await say({{ads:[await t('https://static.doubleclick.net/instream/ad_status.js'),await t('https://www.youtube.com/iframe_api')]}});document.title='ads done'}})()</script>"""
    w.titled(w.open(W + "/ads"), "ads done", 30)
    check("an ad network's script is stopped, another is not", said.get("ads") == ["stopped", "loaded"], said.get("ads"))

    saved = os.path.expanduser("~/Downloads/wolflite-smoke.txt")
    if os.path.exists(saved):
        os.remove(saved)
    w.open(W + "/file")
    check("a download is saved", until(lambda: os.path.exists(saved)))
    mark = lambda: subprocess.run(["xattr", "-p", "com.apple.quarantine", saved], capture_output=True, text=True).stdout.strip()
    check("and marked as from the internet", until(mark, 5))
    print("      mark:", mark())
    if os.path.exists(saved):
        os.remove(saved)

    i = w.open("https://example.com/")
    check("a site on the internet", w.titled(i, "Example Domain", 30), w.tab(i))
    time.sleep(1.5)
    shot("site")
    w.open(P + "/settings")
    time.sleep(2.5)
    shot("settings")

    # ------------------------------------------------------------ clicks and keys
    open(T + "/hand.swift", "w").write(HAND)
    subprocess.run(["swiftc", "-o", T + "/hand", T + "/hand.swift"])
    if hand("may"):
        MID = (560, 420)
        full = "<style>a,button{position:fixed;inset:0;width:100%;height:100%;font-size:40px}</style>"
        Site.pages["/link"] = f"<title>link</title>{full}<a target=_blank href=/linked>link</a>"
        w.titled(w.open(W + "/link"), "link"); time.sleep(1)
        hand("click", *MID)
        check("click: a link that opens a tab", until(lambda: w.has(W + "/linked")))
        Site.pages["/plainlink"] = f"<title>plainlink</title>{full}<a href=/aside>link</a>"
        i = w.open(W + "/plainlink"); w.titled(i, "plainlink"); time.sleep(1)
        hand("click", *MID, "cmd")
        check("Cmd+click: the link in a new tab", until(lambda: w.has(W + "/aside")) and w.tab(i)["url"] == W + "/plainlink")
        Site.pages["/signin"] = f"<title>signin</title>{full}<button onclick=\"window.open('/small','s','width=400,height=300')\">sign in</button><script>{SAY}onmessage=e=>say({{small:e.data}})</script>"
        Site.pages["/small"] = "<title>small</title>small<script>opener.postMessage('port '+window.WL_PORT+', token '+window.WL_TOKEN,'*');setTimeout(close,3000)</script>"
        w.titled(w.open(W + "/signin"), "signin"); time.sleep(1)
        hand("click", *MID)
        check("click: a small window that talks to its page", until(lambda: "small" in said), said)
        check("and knows nothing of the tab's", said.get("small") == "port undefined, token undefined", said.get("small"))
        shot("small-window")
        time.sleep(4)
        Site.pages["/asks"] = f"<title>asks</title>{full}<button onclick=\"document.title='answer '+confirm('Really?')\">ask</button>"
        i = w.open(W + "/asks"); w.titled(i, "asks"); time.sleep(1)
        hand("click", *MID); time.sleep(1.5)
        shot("question")
        hand("key", 36)  # Return
        check("click: a page's question, answered with Return", w.titled(i, "answer true"), w.tab(i))
        Site.pages["/copy"] = "<title>copy</title><p style='font-size:40px'>copied from a page"
        w.titled(w.open(W + "/copy"), "copy"); time.sleep(1)
        hand("click", *MID); hand("key", 0, "cmd"); hand("key", 8, "cmd")
        pasted = lambda: subprocess.run(["pbpaste"], capture_output=True, text=True).stdout.strip()
        check("Cmd+A, Cmd+C: a page's text is copied", until(lambda: pasted() == "copied from a page", 5), pasted())
        n = len(w.tabs())
        hand("key", 17, "cmd")
        check("Cmd+T: a new tab", until(lambda: len(w.tabs()) == n + 1))
        time.sleep(1)
        hand("key", 13, "cmd")
        check("Cmd+W: closes it", until(lambda: len(w.tabs()) == n))

        # A page that would go on asking, and one that asks while another tab is in front.
        Site.pages["/later"] = "<title>later</title><script>setTimeout(()=>{alert('Look here!');document.title='answered'},4000)</script>"
        i = w.open(W + "/later"); w.titled(i, "later")
        w.titled(w.open(W + "/front"), "site /front")
        check("a page in the background asks nothing", w.titled(i, "answered", 12), w.tab(i))
        Site.pages["/begs"] = f"<title>begs</title>{full}<button onclick=\"for(let n=1;n<41;n++)alert('Call us now! '.repeat(400)+n);document.title='begged'\">begs</button>"
        i = w.open(W + "/begs"); w.titled(i, "begs"); time.sleep(1)
        hand("click", *MID); time.sleep(1.5)
        hand("key", 36); time.sleep(1.5)
        shot("asks-again")
        check("a page that asks again and again can be stopped", until(lambda: hand("button", app.pid, STOP), 5))
        check("then it goes on without answers", w.titled(i, "begged", 10), w.tab(i))
        n = len(w.tabs())
        hand("key", 13, "cmd")
        check("and Cmd+W closes it", until(lambda: len(w.tabs()) == n - 1))

        # Mail is for a click on a link to it, not for a page that wants it opened.
        mail = lambda: pids("^/System/Applications/Mail.app/Contents/MacOS/Mail")
        check("(Mail doesn't run yet)", not mail(), mail())
        Site.pages["/mails"] = "<title>mails</title><a id=a href='mailto:x@y.invalid?subject=hello'>mail</a><script>for(let n=0;n<3;n++)a.click();document.title='mailed '+document.title</script>"
        Site.pages["/mails-frame"] = "<title>frame</title><iframe src=/mails></iframe>"
        check("a page clicks its own mail link", w.titled(w.open(W + "/mails"), "mailed mails"))
        w.titled(w.open(W + "/mails-frame"), "frame")
        check("that doesn't start Mail", not until(mail, 6), mail())
        for p in mail():
            os.kill(p, 9)
        Site.pages["/mail"] = f"<title>mail</title>{full}<a href='mailto:x@y.invalid?subject=hello'>mail</a>"
        w.titled(w.open(W + "/mail"), "mail"); time.sleep(1)
        hand("click", *MID)
        check("click: a mail link does", until(mail, 20))
        time.sleep(2)
        shot("mail")
        for p in mail():
            os.kill(p, 9)
    elif os.environ.get("CI"):
        check("may click and type here", False, "a third of the checks can't be made")
    else:
        print("NOTE: not allowed to click and type here: those checks are left out")

    # ------------------------------------------------------------ other WolfLites
    again = subprocess.run([BIN, W + "/second"], env=environment(data), timeout=30)
    check("a second start ends well", again.returncode == 0)
    check("its address is open in the first", until(lambda: w.has(W + "/second")))

    w.titled(w.open(W + "/cookie"), "site /cookie")
    w.titled(w.open(W + "/normal"), "site /normal")
    subprocess.run([BIN, "--private-window", W + "/private"], env=environment(data), timeout=30)
    if check("a private window opens", until(lambda: pids(BIN + " --private "))):
        pid = pids(BIN + " --private ")[0]
        p = wolf_of(pid)
        check("with the address, that only it knows", until(lambda: p.has(W + "/private"), 30) and not w.has(W + "/private"))
        check("without the others' cookies", until(lambda: "/private" in cookies) and (cookies.get("/normal"), cookies["/private"]) == ("who=normal", ""), cookies)
        time.sleep(2)
        shot("private")
        p.api("/api/window/close")
        check("it closes", until(lambda: pid not in pids(BIN)))
        check("and leaves nothing behind", not [f for f in os.listdir(data) if "private" in f], os.listdir(data))
    tor = subprocess.run([BIN, "--private", "0", "", "--tor"], env=environment(data), timeout=30)
    check("no Tor window that isn't one", tor.returncode == 1)

    if hand("may"):
        # By the edge above the address bar: once with the window in use, once from behind.
        front = lambda: subprocess.run(["lsappinfo", "info", "-only", "pid", subprocess.run(["lsappinfo", "front"], capture_output=True, text=True).stdout.strip()], capture_output=True, text=True).stdout
        place = lambda: subprocess.run([T + "/hand", "where", str(app.pid)], capture_output=True, text=True).stdout.strip()
        hand("click", *MID)
        until(lambda: str(app.pid) in front(), 5)
        time.sleep(1)
        print("      in front:", front().strip(), "at", place())
        hand("drag", 500, 103, 0, 40)
        check("the mouse moves the window", until(lambda: place() == "20 100", 5), place())
        time.sleep(1)
        hand("drag", 500, int(place().split()[1]) + 43, 0, 30, "flick")
        check("a quick flick moves it as far", until(lambda: place() == "20 130", 5), place())
        subprocess.run(["open", "-a", "Finder"])
        until(lambda: str(app.pid) not in front(), 5)
        time.sleep(1)
        hand("key", 13, "cmd")  # (closes the window it may have opened, over ours)
        time.sleep(1)
        print("      in front:", front().strip(), "at", place())
        y = int(place().split()[1])
        hand("drag", 500, y + 43, 30, 0)
        check("also when another program is in front", until(lambda: place() == f"50 {y}", 5), place())
        shot("moved")
    check("it is still running", app.poll() is None, app.returncode)
    w.api("/api/window/close")
    check("it ends well", until(lambda: app.poll() is not None) and app.returncode == 0, app.returncode)

    # -------------------------------------------- as the system starts it, and gives it links
    data = fresh("opened")
    out = T + "/opened.log"
    subprocess.run(["open", "-n", "--env", "WOLFLITE_DATA_DIR=" + data, "--stdout", out, "--stderr", out, APP], check=True)
    if check("the system opens the app", until(lambda: pids(BIN))):
        pid = pids(BIN)[0]
        o = wolf_of(pid)
        until(o.tabs)
        subprocess.run(["open", "-a", APP, W + "/from-elsewhere"], check=True)
        check("a link from another program is a tab in it", until(lambda: o.has(W + "/from-elsewhere")), o.tabs())
        time.sleep(1.5)
        shot("opened")
        o.api("/api/window/close")
        check("it ends", until(lambda: not pids(BIN)))
    if hand("may"):
        app = subprocess.Popen([BIN], env=environment(fresh("quits")), stdout=log, stderr=subprocess.STDOUT)
        w = wolf_of(app.pid)
        until(w.tabs)
        w.titled(w.open(W + "/begs"), "begs"); time.sleep(1)
        hand("click", *MID); time.sleep(1.5)
        hand("key", 12, "cmd")
        check("Cmd+Q ends it, also while a page asks", until(lambda: app.poll() is not None), app.poll())
    print("---- it said:\n" + open(out).read())
finally:
    for p in pids(BIN):
        os.kill(p, 9)
    log.seek(0)
    print("---- it said:\n" + log.read())
    shutil.rmtree(T, ignore_errors=True)
print(f"SMOKE OK ({done} checks)" if not fails else f"SMOKE FAILED ({fails} of {done} checks)")
sys.exit(fails != 0)
