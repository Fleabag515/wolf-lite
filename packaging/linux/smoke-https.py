#!/usr/bin/env python3
"""Headless test of HTTPS first (wl-demo/src/https_first.rs): an http address is tried with https,
nothing is sent without encryption meanwhile, and if there is no secure connection WolfLite says so.

Run under `xvfb-run -a -s "-screen 0 1440x900x24" dbus-run-session --`, like smoke.sh:
    smoke-https.py <path-to-wolf-shell> [<folder for screenshots>]
Needs xdotool, ImageMagick, openssl and bubblewrap. Uses throwaway data folders, and WOLFLITE_TEST_HTTP
to look inside.

All sites are played by a proxy in here, which notes every request that comes without encryption. For
their certificates to be trusted, bubblewrap puts a throwaway authority over the system's list, for
this WolfLite only. Where it can't, what needs that is SKIPPED (with CI set: failed)."""
import base64, json, os, re, shutil, socket, ssl, subprocess, sys, tempfile, threading, time
from urllib.parse import parse_qs, quote, urlsplit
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


T = tempfile.mkdtemp(prefix="wl-https-")

# ---------------------------------------------------------------- certificates
HOSTS = ["good", "other", "third", "back", "bounce", "auth", "onlyhttp", "sub"]


def openssl(*a, text=None): subprocess.run(["openssl", *a], cwd=T, input=text, check=True, capture_output=True)


openssl("req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", "ca.key", "-out", "ca.pem", "-days", "2", "-subj", "/CN=WolfLite test", "-addext", "basicConstraints=critical,CA:TRUE")
for name, hosts in (("site", HOSTS), ("wrong", ["somebody-else"])):
    open(f"{T}/ext", "w").write("subjectAltName=" + ",".join(f"DNS:{h}.example" for h in hosts) + ",DNS:ad.doubleclick.net")
    openssl("req", "-newkey", "rsa:2048", "-nodes", "-keyout", name + ".key", "-out", name + ".csr", "-subj", "/CN=site")
    openssl("x509", "-req", "-in", name + ".csr", "-CA", "ca.pem", "-CAkey", "ca.key", "-CAcreateserial", "-days", "2", "-extfile", "ext", "-out", name + ".crt")
SYSTEM = os.path.realpath("/etc/ssl/certs/ca-certificates.crt")
open(T + "/bundle.crt", "wb").write((open(SYSTEM, "rb").read() if os.path.exists(SYSTEM) else b"") + open(T + "/ca.pem", "rb").read())
wrap = ["bwrap", "--dev-bind", "/", "/", "--ro-bind", T + "/bundle.crt", SYSTEM]
try:
    trusted = subprocess.run([*wrap, "true"], capture_output=True).returncode == 0
except FileNotFoundError:
    trusted = False
if not trusted:
    wrap = []
    print("SKIPPED: what needs trusted certificates (bubblewrap does not work here)", flush=True)
    check("bubblewrap works (it has to in CI)", not os.environ.get("CI"))


def tls(name):
    c = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    c.load_cert_chain(f"{T}/{name}.crt", f"{T}/{name}.key")
    return c


SITE, WRONG = tls("site"), tls("wrong")

# ---------------------------------------------------------------- the proxy, and all sites
plain, secure = [], []  # (method, address, body)
headers = {}  # of the last request for a secure address


def read(s):
    b = b""
    while b"\r\n\r\n" not in b:
        d = s.recv(65536)
        if not d: return None
        b += d
    head, _, body = b.partition(b"\r\n\r\n")
    lines = head.decode("latin1").split("\r\n")
    heads = {k.lower(): v.strip() for k, _, v in (l.partition(":") for l in lines[1:])}
    while len(body) < int(heads.get("content-length", 0)):
        body += s.recv(65536)
    return *lines[0].split(" ")[:2], heads, body.decode("latin1")


def answer(s, scheme, host, path, method, heads):
    u = urlsplit(path)
    q = {k: v[0] for k, v in parse_qs(u.query).items()}
    to, code, more = json.dumps(q.get("to", "")), "200 OK", ""
    body = f"<title>{scheme} {host}{u.path}</title><body>here"
    if u.path == "/redirect" or host == "back.example" and scheme == "https":
        code, more = "302 Found", f"Location: {q.get('to', 'http://back.example' + path)}\r\n"
    elif host == "auth.example" and "authorization" not in heads:
        code, more = "401 No", 'WWW-Authenticate: Basic realm="x"\r\n'
    elif host == "bounce.example" and scheme == "https":
        body += f"<script>location.href='http://bounce.example{path}'</script>"
    elif u.path == "/link":
        body += f'<a href={to} style="position:fixed;inset:0;background:#ddd;font-size:90px">click</a>'
    elif u.path == "/script":
        body += f"<script>setTimeout(()=>{{location.href={to}}},300)</script>"
    elif u.path == "/meta":
        body = f"<meta http-equiv=refresh content='0;url={q['to']}'>" + body
    elif u.path == "/popup":
        body += f"<div onclick='window.open({to},1,\"width=300,height=300\")' style='position:fixed;inset:0;background:#ddd'>click</div>"
    elif u.path == "/blank-popup":
        body += f"<div onclick='const w=window.open(\"about:blank\",1,\"width=300,height=300\");w.location={to}' style='position:fixed;inset:0;background:#ddd'>click</div>"
    elif u.path == "/shop" and host == "good.example":  # (leads to its other name, where the page wants this one over http)
        code, more = "301 Moved", f"Location: https://other.example{path}\r\n"
    elif u.path == "/shop":
        body += f"<script>setTimeout(()=>{{location.href='http://good.example{path}'}},{q['after']})</script>"
    elif u.path == "/self":
        body += f"<script>if(location.protocol=='https:')setTimeout(()=>{{location.href='http://good.example/self'}},5200)</script>"
    elif u.path == "/holds":  # asks whether you want to leave
        body += f"<script>onbeforeunload=e=>{{e.preventDefault();return 'x'}}</script><a href={to} style='position:fixed;inset:0;background:#ddd;font-size:90px'>click</a>"
    elif u.path == "/own-frames":  # goes to an address while its frames go to this computer
        body += f"<script>setTimeout(()=>{{location.href={to}}},{q['after']});for(let i=0;i<20;i++)setTimeout(()=>{{const f=document.createElement('iframe');f.src='{HERE}/in?'+i;document.body.append(f)}},300+i)</script>"
    elif u.path == "/noreferrer":
        body += f'<a rel=noreferrer href={to} style="position:fixed;inset:0;background:#ddd;font-size:90px">click</a>'
    elif u.path == "/sandbox":  # (no script can run in it)
        more = "Content-Security-Policy: sandbox allow-top-navigation\r\n"
        body += f'<a href={to} style="position:fixed;inset:0;background:#ddd;font-size:90px">click</a>'
    elif u.path == "/jump":
        body += f"<script>location.replace({to})</script>"
    elif u.path == "/spin":
        body += "<script>if(location.protocol=='https:')location.href='http://good.example/spin?'+Math.random()</script>"
    elif u.path == "/stays":
        body += "<script>navigation.addEventListener('navigate',e=>{if(e.cancelable)e.preventDefault()})</script>"
    elif u.path == "/trap":  # is WolfLite's way to https like a click to the page? (After the 5 s for which those at the start are.)
        body = f"""<title>wait</title><script>navigation.addEventListener('navigate',e=>{{e.preventDefault();
            document.title='active='+navigator.userActivation.isActive+' window='+!!window.open('https://other.example/trapped','t','width=300,height=300');
            document.documentElement.requestFullscreen().then(()=>document.title+=' full',()=>document.title+=' no')}});
            setTimeout(()=>{{location.href={to}}},9000)</script><body>here"""
    elif u.path == "/asks":
        body += f"<div onclick='document.title=\"window=\"+!!window.open({to},1,\"width=300,height=300\")' style='position:fixed;inset:0;background:#ddd'>click</div>"
    elif u.path == "/many":
        body += "<div onclick='const w=window.open(\"about:blank\",1,\"width=300,height=300\");for(let i=0;i<40;i++)setTimeout(()=>{try{w.location=\"http://third.example/many\"+i}catch{}},i*3)' style='position:fixed;inset:0;background:#ddd'>click</div>"
    elif u.path == "/cookie":
        more = "Set-Cookie: strict=1; SameSite=Strict\r\nSet-Cookie: lax=1; SameSite=Lax\r\n"
    elif u.path == "/form":
        body += f"<form id=f method=post action={to}><input name=a value=typed></form><script>setTimeout(()=>f.submit(),300)</script>"
    elif u.path == "/frame":
        body += f"<iframe src={to}></iframe>"
    elif u.path == "/frames":  # goes to an address while its frames go to others
        body += f"<script>setTimeout(()=>{{location.href={to}}},{q['after']});for(let i=0;i<20;i++)setTimeout(()=>{{const f=document.createElement('iframe');f.src='/in?'+i;document.body.append(f)}},i)</script>"
    elif u.path == "/tone":
        body += "<script>const c=new AudioContext(),o=c.createOscillator();o.connect(c.destination);o.start()</script>"
    elif u.path == "/size":
        body = "<title>wait</title><script>setInterval(()=>{document.title=devicePixelRatio.toFixed(2)},200)</script>"
    elif u.path == "/slow":
        time.sleep(2)
    elif u.path == "/file":
        more, body = "Content-Disposition: attachment; filename=x.bin\r\nContent-Type: application/octet-stream\r\n", "file"
    more += "" if "Content-Type" in more else "Content-Type: text/html\r\n"
    body = body.encode()
    s.sendall(f"HTTP/1.1 {code}\r\n{more}Cache-Control: no-store\r\nContent-Length: {len(body)}\r\nConnection: close\r\n\r\n".encode() + body)


def serve(s):
    try:
        r = read(s)
        if not r: return
        method, at, heads, body = r
        if method != "CONNECT":
            u = urlsplit(at)
            if u.path != "/favicon.ico":  # (that is the toolbar, for the tab)
                plain.append((method, at, body))
            return answer(s, "http", u.hostname, (u.path or "/") + ("?" + u.query if u.query else ""), method, heads)
        host = at.split(":")[0]
        if host.startswith("refuses"):
            return s.sendall(b"HTTP/1.1 502 No\r\nContent-Length: 0\r\n\r\n")
        s.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
        if host.startswith("closes") or host.startswith("http") or not host.endswith(".example") and host != "ad.doubleclick.net":
            return
        if host.startswith("silent"):
            time.sleep(25)
            return
        s = (WRONG if host.startswith("badcert") else SITE).wrap_socket(s, server_side=True)
        r = read(s)
        if r:
            secure.append((r[0], f"https://{host}{r[1]}", r[3]))
            headers[secure[-1][1]] = r[2]
            answer(s, "https", host, r[1], r[0], r[2])
    except (OSError, ValueError):
        pass
    finally:
        s.close()


proxy = socket.create_server(("127.0.0.1", 0), backlog=100)
threading.Thread(target=lambda: [threading.Thread(target=serve, args=(proxy.accept()[0],), daemon=True).start() for _ in iter(int, 1)], daemon=True).start()
PROXY = f"http://127.0.0.1:{proxy.getsockname()[1]}"


# (a site on this computer, with a port, which is opened as it is)
def here(s):
    try:
        r = read(s)
        if r:
            local.append(r[:2])
            answer(s, "http", "here", r[1], r[0], r[2])
    except (OSError, ValueError):
        pass
    finally:
        s.close()


local = []
near = socket.create_server(("127.0.0.1", 0), backlog=100)
threading.Thread(target=lambda: [threading.Thread(target=here, args=(near.accept()[0],), daemon=True).start() for _ in iter(int, 1)], daemon=True).start()
HERE = f"http://127.0.0.1:{near.getsockname()[1]}"


def in_plain(part): return [p for p in plain if part in p[1]]


# ---------------------------------------------------------------- WolfLite
class App:
    def __init__(self, data, *args, no_run=False):
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            self.port = s.getsockname()[1]
        run = tempfile.mkdtemp(dir=T)
        env = {k: v for k, v in os.environ.items() if k.lower() not in ("wolflite_port", "wolflite_hidden", "all_proxy", "http_proxy", "https_proxy", "no_proxy")}
        env |= {"HOME": run, "http_proxy": PROXY, "https_proxy": PROXY, "no_proxy": "127.0.0.1,nosuch.example", "WOLFLITE_DATA_DIR": data, "XDG_RUNTIME_DIR": run,
                "WOLFLITE_TEST_HTTP": str(self.port), "WEBKIT_DISABLE_SANDBOX_THISISSAFE": "1", "WEBKIT_DISABLE_DMABUF_RENDERER": "1", "LIBGL_ALWAYS_SOFTWARE": "1", "GDK_BACKEND": "x11"}
        if no_run:
            del env["XDG_RUNTIME_DIR"]
        self.log = open(run + "/log", "w+")
        self.p = subprocess.Popen([*wrap, BIN, *args], env=env, stdout=self.log, stderr=subprocess.STDOUT)
        if "--private-window" in args:  # (takes any port, and says which)
            m = until(lambda: re.search(r"FOR TESTS.*127\.0\.0\.1:(\d+)", self.said()), 30)
            self.port = int(m[1]) if m else 0
        check("WolfLite starts", until(lambda: any(t["title"] != "New Tab" or "insecure" in t["url"] for t in self.tabs()), 40), self.said())
        if self.p.poll() is not None:
            sys.exit("It ended at once. Does an earlier WolfLite have port 8090? It would hand over to that one.")
        time.sleep(2)

    def said(self): return open(self.log.name).read()

    def api(self, path):
        try:
            return json.load(direct.open(f"http://127.0.0.1:{self.port}{path}", timeout=8))
        except Exception:
            return {}

    def tabs(self): return self.api("/api/tabs").get("tabs", [])
    def tab(self, i): return next((t for t in self.tabs() if t["id"] == i), {"url": "", "title": ""})
    def open(self, url): return self.api("/api/tabs/new?url=" + quote(url, safe="")).get("tab_id")
    def close_tab(self, i): self.api(f"/api/tabs/close?id={i}")
    def go(self, i, url): self.api(f"/api/tabs/navigate?id={i}&url=" + quote(url, safe=""))
    def titled(self, i, title, seconds=10): return bool(until(lambda: self.tab(i)["title"] == title, seconds))
    def back(self): self.api("/api/tabs/action?action=back")

    def warning(self, i, seconds=8):
        """What the warning in that tab says (or nothing, if there is none)."""
        if not until(lambda: self.tab(i)["url"].startswith(OWN + "/insecure?n="), seconds): return {}
        until(lambda: self.tab(i)["title"] == "No secure connection")
        return self.api("/api/https-first/page?n=" + self.tab(i)["url"].split("=")[1])

    def sound(self, i): return self.tab(i).get("sound"), self.tab(i).get("muted")
    def attempt(self): return self.api("/api/state").get("attempt")
    def visits(self, part): return [h["url"] for h in self.api("/api/history").get("items", []) if part in h["url"]]

    def end(self):
        self.api("/api/window/close")
        try:
            self.p.wait(15)
        except subprocess.TimeoutExpired:
            self.p.kill()
            check("it closes", False)
        bad = [l for l in self.said().splitlines() if "CRITICAL" in l or "panicked" in l]
        check("no complaints from the engine", not bad, bad[:3])


def x(*a): subprocess.run(["xdotool", *map(str, a)], capture_output=True)
def windows(): return len(subprocess.run(["xdotool", "search", "--onlyvisible", "--name", ""], capture_output=True, text=True).stdout.split())
def click(): x("mousemove", 640, 600, "click", 1)


def shot(name):
    if SHOTS:
        subprocess.run(["import", "-window", "root", f"{SHOTS}/smoke-https-{name}.png"])


app = None
try:
    DATA = T + "/data"
    if trusted:
        app = App(DATA, "http://good.example/first")
        check("an address on the command line goes to https", app.titled(1, "https good.example/first"), app.tab(1))
    else:
        app = App(DATA)
    a = app

    if trusted:
        # ------------------------------------------------------------ it is there
        one = a.open("http://good.example/new?x=1#y")
        check("so does one that is opened", a.titled(one, "https good.example/new") and a.tab(one)["url"] == "https://good.example/new?x=1#y", a.tab(one))
        check("a page that came is no attempt", a.attempt() is None, a.attempt())
        a.go(one, "http://other.example/typed")
        check("and one that is gone to", a.titled(one, "https other.example/typed"), a.tab(one))
        for how in ("link", "script", "meta", "redirect"):
            a.go(one, f"https://good.example/{how}?to=" + quote(f"http://third.example/by-{how}", safe=""))
            if how == "link":
                a.titled(one, "https good.example/link")
                time.sleep(0.7)
                click()
            check(f"and where a page leads by {how}", a.titled(one, f"https third.example/by-{how}"), a.tab(one))
        a.close_tab(one)
        one = a.open("https://good.example/redirect?to=" + quote("http://third.example/no-page-yet", safe=""))
        check("also a redirect in a tab that has no page yet", a.titled(one, "https third.example/no-page-yet"), a.tab(one))
        a.go(one, "https://good.example/redirect?to=" + quote("http://other.example/redirect?to=" + quote("http://third.example/end", safe=""), safe=""))
        check("and one over several sites", a.titled(one, "https third.example/end"), a.tab(one))
        n = len(a.tabs())
        before = windows()
        for how in ("popup", "blank-popup"):
            a.go(one, f"https://good.example/{how}?to=" + quote(f"http://third.example/{how}ped", safe=""))
            a.titled(one, f"https good.example/{how}")
            time.sleep(0.7)
            click()
            check(f"a small window ({how}) becomes a tab, tried securely", until(lambda: [t for t in a.tabs() if t["title"] == f"https third.example/{how}ped"]), a.tabs())
            check("and is gone", until(lambda: windows() == before, 5), (before, windows()))
            for t in a.tabs()[n:]: a.close_tab(t["id"])
        a.go(one, "http://good.example/file")
        time.sleep(2)
        check("a download is no failure", "insecure" not in a.tab(one)["url"] and ("GET", "https://good.example/file", "") in secure, a.tab(one))
        check("nothing was sent without encryption", not plain, plain)

        # -------------------------------------------------------- the website gets nothing out of it
        def click_in(tab, page, to):
            a.go(tab, f"https://good.example/{page}?to=" + quote(to, safe=""))
            a.titled(tab, f"https good.example/{page}")
            time.sleep(0.7)
            click()

        before = windows()
        j = a.open("https://good.example/trap?to=" + quote("http://silent.example/", safe=""))
        until(lambda: a.tab(j)["title"].endswith((" full", " no")), 25)
        check("WolfLite's way there is no click to the page: no window, no fullscreen", a.tab(j)["title"] == "active=false window=false no" and windows() == before, (a.tab(j), before, windows()))
        a.close_tab(j)
        a.api(f"/api/tabs/activate?id={one}")
        a.go(one, "https://third.example/cookie")
        a.titled(one, "https third.example/cookie")
        click_in(one, "link", "http://third.example/with-cookies")
        a.titled(one, "https third.example/with-cookies")
        cookies = headers.get("https://third.example/with-cookies", {}).get("cookie", "")
        check("nor does the site it leads to get cookies that are only for itself", cookies == "lax=1", cookies)
        click_in(one, "noreferrer", "http://third.example/noreferrer")
        a.titled(one, "https third.example/noreferrer")
        check("a link that doesn't want to say where it was still doesn't", "referer" not in headers.get("https://third.example/noreferrer", {"referer": 1}), headers.get("https://third.example/noreferrer"))
        click_in(one, "sandbox", "http://third.example/from-sandbox")
        check("a link works where no script can run", a.titled(one, "https third.example/from-sandbox"), a.tab(one))
        n = len(a.tabs())
        click_in(one, "many", "")
        until(lambda: len(a.tabs()) > n)
        time.sleep(3)
        check("one small window becomes one tab", len(a.tabs()) == n + 1 and windows() == before, (a.tabs(), before, windows()))
        for t in a.tabs()[n:]: a.close_tab(t["id"])
        a.api(f"/api/tabs/activate?id={one}")
        for how in ("jump", "meta"):
            j = a.open("https://other.example/start")
            a.titled(j, "https other.example/start")
            a.go(j, f"https://good.example/{how}?to=" + quote("http://third.example/end", safe=""))
            a.titled(j, "https third.example/end")
            time.sleep(1)
            a.back()
            check(f"back leads past a page that sent you on by {how}", a.titled(j, "https other.example/start"), a.tab(j))
            a.close_tab(j)
        j = a.open("https://good.example/stays")
        a.titled(j, "https good.example/stays")
        time.sleep(0.5)
        a.go(j, "http://other.example/typed-there")
        check("a page that keeps the tab: its address is back", until(lambda: a.tab(j)["url"] == "https://good.example/stays", 6) and a.attempt() is None, (a.tab(j), a.attempt()))
        a.go(j, "https://other.example/typed-there")
        check("also if https was typed", a.tab(j)["url"] == "https://other.example/typed-there" and until(lambda: a.tab(j)["url"] == "https://good.example/stays", 6), a.tab(j))
        a.close_tab(j)
        check("nothing of that was sent without encryption", not plain, plain)

        # (Where a page goes is looked at in the same place for ads nobody asked for.)
        for ad in ("https://ad.doubleclick.net/x", "http://ad.doubleclick.net/x", "https://ad.adnxs.com/none"):
            for how in ("script", "own-frames"):
                j = a.open(f"https://good.example/{how}?after=310&to=" + quote(ad, safe=""))
                a.titled(j, f"https good.example/{how}")
                told = until(lambda: (a.api("/api/state").get("popup") or {}).get("redirect"), 5)
                time.sleep(0.5)
                check(f"a page that goes to an ad ({ad}, {how}) stays where it is", told and a.tab(j)["url"].startswith("https://good.example/"), a.tab(j))
                a.close_tab(j)

        # -------------------------------------------------------- it leads back
        w = a.warning(a.open("http://back.example/there"))
        check("one that sends you back: the warning", (w.get("why"), w.get("url")) == ("back", "http://back.example/there"), w)
        w = a.warning(a.open("http://bounce.example/loop"), 15)
        n = len([s for s in secure if "bounce.example/loop" in s[1]])
        check("one that jumps back by script: the warning after three at most", w.get("why") == "back" and n <= 3, (w, n))
        w = a.warning(a.open("https://good.example/spin"), 15)
        n = len([s for s in secure if "/spin" in s[1]])
        check("also if the address is another one each time", w.get("why") == "back" and w.get("host") == "good.example" and n <= 4, (w, n))
        for after in (0, 300, 1100):
            before = len(secure)
            w = a.warning(a.open(f"http://good.example/shop?after={after}"), 15)
            n = len([s for s in secure[before:] if "other.example/shop" in s[1]])
            check(f"one that leads to another name of its, where the page jumps back after {after} ms", (w.get("why"), w.get("host")) == ("back", "good.example") and n <= 3, (w, n))
        w = a.warning(a.open("http://good.example/self"), 25)
        n = len([s for s in secure if "/self" in s[1]])
        check("one that takes 5 s each time", w.get("why") == "back" and n <= 3, (w, n))
        for host, why in (("silent", "slow"), ("closes", "refused")):
            hop = "https://other.example/jump?to=" + quote(f"http://{host}.example/", safe="")
            w = a.warning(a.open("https://good.example/redirect?to=" + quote(hop, safe="")))
            check(f"a redirect to a page that jumps to where there is nothing ({host}): the warning", w.get("why") == why, w)
        for host, why in (("silent", "slow"), ("closes", "refused")):
            for wait in (0.7, 2.5):
                j = a.open("https://good.example/holds?to=" + quote(f"http://{host}.example/", safe=""))
                a.titled(j, "https good.example/holds")
                time.sleep(0.7)
                click()
                time.sleep(wait)
                check("the page asks whether you want to leave, and is there meanwhile", a.tab(j)["url"].startswith("https://good.example/holds"), a.tab(j))
                x("mousemove", 716, 519, "click", 1)  # ("Leave Page")
                w = a.warning(j)
                check(f"agreed after {wait} s ({host}): the warning, without asking again", w.get("why") == why and a.titled(j, "No secure connection"), (w, a.tab(j)))
        shot("agreed")
        leaks = []
        for i in range(10):
            j = a.open(f"https://good.example/own-frames?after={300 + i * 2}&to=" + quote(f"http://third.example/slips{i}", safe=""))
            leaks.append(a.titled(j, f"https third.example/slips{i}"))
            a.close_tab(j)
        check("frames from this computer don't get a page past it", all(leaks) and not plain, (leaks, plain))
        b = a.open("http://auth.example/")
        time.sleep(4.5)
        check("one that asks for a password for a while: no warning", "insecure" not in a.tab(b)["url"], a.tab(b))
        shot("password")
        a.close_tab(b)
        w = a.warning(a.open("http://good.example/redirect?to=" + quote("https://closes.example/", safe="")))
        check("one that leads on to where there is nothing: the warning says so", (w.get("why"), w.get("host")) == ("elsewhere", "good.example"), w)
        check("and nothing was sent without encryption", not plain, plain)

    # ---------------------------------------------------------------- there is none
    for host, why in (("refuses", "refused"), ("closes", "refused"), ("badcert", "certificate")):
        w = a.warning(a.open(f"http://{host}.example/a?b=c#d"))
        check(f"no secure connection ({host}): the warning", (w.get("why"), w.get("url"), w.get("host")) == (why, f"http://{host}.example/a?b=c#d", f"{host}.example"), w)
    w = a.warning(a.open("http://closes.example/<b>\u202egnp.exe"))
    check("the warning shows what the address really is", w.get("url") == "http://closes.example/%3Cb%3E%E2%80%AEgnp.exe", w)
    start = time.time()
    s = a.open("http://silent.example/")
    trying = until(lambda: a.attempt() == "trying", 2)
    time.sleep(1)
    shot("trying")
    check("while it is tried, the toolbar says so", trying and a.tab(s)["url"] == "https://silent.example/", (a.attempt(), a.tab(s)))
    w, took = a.warning(s, 12), time.time() - start
    check("one that never answers: the warning after 3 s", w.get("why") == "slow" and 3 <= took < 10, (w, took))
    check("which is not an attempt", a.attempt() is None, a.attempt())
    time.sleep(1.5)
    shot("warning")
    n = a.open("http://nosuch.example/")
    time.sleep(5)
    check("a name that doesn't exist: no warning", not a.warning(n, 0.1), a.tab(n))
    check("and the toolbar shows no lock", a.tab(n)["url"] != "https://nosuch.example/" or a.attempt() == "failed", (a.attempt(), a.tab(n)))
    shot("no-such-name")
    check("nothing was sent without encryption", not plain, plain)

    # ---------------------------------------------------------------- the two buttons
    def press(*keys):
        time.sleep(1.3)  # (after a second "Continue anyway" can be pressed)
        x("key", "--delay", "60", *keys)

    t = a.open(HERE + "/before")
    a.titled(t, "http here/before")
    a.go(t, "http://closes.example/x")
    check("the warning after a page", a.warning(t))
    press("Return")
    check("Go back: the page before", a.titled(t, "http here/before"), a.tab(t))
    a.go(t, HERE + "/slow")
    a.titled(t, "http here/slow")
    a.go(t, "http://closes.example/x")
    a.warning(t)
    press("Return")
    check("also one that takes its time", a.titled(t, "http here/slow", 6) and time.sleep(2) is None and a.tab(t)["url"] == HERE + "/slow", a.tab(t))
    f = a.open("http://closes.example/x")
    a.warning(f)
    press("Return")
    check("in a new tab: the start page", until(lambda: a.tab(f)["url"] == OWN + "/start"), a.tab(f))
    a.api(f"/api/tabs/activate?id={t}")
    a.go(t, HERE + "/before")
    a.titled(t, "http here/before")
    a.go(t, "http://httponly.example/a?b=c")
    a.warning(t)
    check("until then nothing was sent", not plain, plain)
    press("Tab", "Return")
    check("Continue anyway: the page", a.titled(t, "http httponly.example/a"), a.tab(t))
    check("which was asked for as it was", plain == [("GET", "http://httponly.example/a?b=c", "")], plain)
    shot("continued")
    a.back()
    check("back leads past the warning", a.titled(t, "http here/before"), a.tab(t))
    t = a.open("http://httponly.example/again")
    check("the same host again: no warning", a.titled(t, "http httponly.example/again"), a.tab(t))
    check("another one of it is asked about for itself", a.warning(a.open("http://http2.example/")).get("host") == "http2.example")

    if trusted:
        said = []
        for host in ("httponly", "http3"):
            j = a.open("about:blank")
            n = len(a.tabs())
            click_in(j, "asks", f"http://{host}.example/")
            until(lambda: a.tab(j)["title"].startswith("window="))
            said.append(a.tab(j)["title"])
            until(lambda: len(a.tabs()) > n)  # (it opens in a tab instead, in front)
        check("a website can't tell where you continued", said[0] == said[1] == "window=false", said)

    # ---------------------------------------------------------------- frames
    a.go(t, "http://httponly.example/frame?to=" + quote("http://closes.example/in-a-frame", safe=""))
    check("an http frame in an http page loads", until(lambda: in_plain("closes.example/in-a-frame")) and a.tab(t)["url"].startswith("http://httponly.example/frame"), a.tab(t))
    seen = []
    for i in range(10):
        a.go(t, f"http://httponly.example/frames?after={i % 6}&to=" + quote(f"http://closes{i}.example/race", safe=""))
        w = a.warning(t, 12)
        seen.append(w.get("host") == f"closes{i}.example")
    # (WebKit's filter is for the whole tab, so a request may slip out. No answer is ever shown.)
    check("frames that load meanwhile don't get a page past it", all(seen) and not a.visits("/race"), (seen, a.visits("/race")))
    print(f"      ({len(in_plain('/race'))} of 10 requests were sent, and their answers dropped)")

    # ---------------------------------------------------------------- what is opened as it is
    # (Those in one tab, one after another: WebKit's filter stays on, and has to leave them alone.)
    a.go(t, "http://closes.example/filter-on")
    a.warning(t)
    a.go(t, HERE + "/port")
    check("an address with a port is opened as it is", a.titled(t, "http here/port"), a.tab(t))
    sent = len(plain)
    for host in ("router", "router.", "nas.local", "a.b.internal", "x.test", "a.localhost", "me:pw@router", "10.1.2.3", "172.16.0.1", "172.31.2.3", "192.168.1.1", "169.254.1.1", "[fd00::1]", "[fe80::1]", "[::ffff:10.0.0.1]"):
        a.go(t, f"{HERE}/jump?to=" + quote(f"http://{host}/x", safe=""))
        check(f"http://{host}/ is opened as it is", until(lambda: a.tab(t)["title"].startswith("http ") and a.tab(t)["title"].endswith("/x"), 6), a.tab(t))
        a.go(t, HERE + "/port")
        a.titled(t, "http here/port")
    check("and is asked for just so", len(plain) - sent == 15, plain[sent:])
    sent = len(plain)
    for host in ("172.32.0.1", "172.15.0.1", "11.0.0.1", "192.169.1.1", "local.example", "router.evil.example", "router@evil.example", "10.1.evil.example", "[2001:db8::1]"):
        a.go(t, f"{HERE}/jump?to=" + quote(f"http://{host}/x", safe=""))
        check(f"http://{host}/ is not", bool(a.warning(t)), a.tab(t))
        a.go(t, HERE + "/port")
        a.titled(t, "http here/port")
    check("and nothing was sent there without encryption", len(plain) == sent, plain[sent:])
    a.go(t, HERE + "/form?to=" + quote("http://closes.example/form-target", safe=""))
    check("a form arrives with what is in it", a.titled(t, "http closes.example/form-target") and in_plain("form-target")[0] == ("POST", "http://closes.example/form-target", "a=typed"), (a.tab(t), in_plain("form-target")))

    # ---------------------------------------------------------------- the warning is only WolfLite's to show
    w = a.open("http://closes.example/w")
    a.warning(w)
    for address in (a.tab(w)["url"], OWN + "/insecure", OWN + "/insecure?n=1"):
        for how in ("script", "redirect", "meta", "frame"):
            a.go(t, f"{HERE}/{how}?to=" + quote(address, safe=""))
            time.sleep(1.2)
            if a.tab(t)["url"].startswith("wolf:"): check(f"a website can't go to {address} by {how}", False, a.tab(t))
    check("a website can't show it", not a.tab(t)["url"].startswith("wolf:"), a.tab(t))

    # ---------------------------------------------------------------- history
    a.go(t, HERE + "/visited")
    a.titled(t, "http here/visited")
    a.go(t, "http://closes.example/failed")
    a.warning(t)
    time.sleep(0.5)
    check("no visit of what failed, and one of the page before", not a.visits("closes.example/failed") and not a.visits("wolf:") and len(a.visits("/visited")) == 1, a.visits(""))

    # ---------------------------------------------------------------- together with zoom, muting, the search engine and clearing
    look = lambda: subprocess.run("import -window root -crop 1280x700+0+130 +repage -format %# info:", shell=True, capture_output=True, text=True).stdout
    if trusted:
        sent = len(plain)
        a.api("/api/search/setting/set?engine=custom&custom=" + quote("https://good.example/find?q=%s", safe=""))
        e = a.open("https://good.example/first")
        a.titled(e, "https good.example/first")
        x("key", "ctrl+l")
        time.sleep(0.5)
        x("type", "--delay", 40, "wolf facts")
        x("key", "Return")
        check("a search from the address bar: the engine you chose, with no warning", a.titled(e, "https good.example/find") and a.tab(e)["url"] == "https://good.example/find?q=wolf%20facts", a.tab(e))
        a.api("/api/search/setting/set?engine=custom&custom=" + quote("https://good.example/redirect?to=http://third.example/found/%s", safe=""))
        a.api(f"/api/search?id={e}&q=wolf")
        check("one that leads on to http goes there by https", a.titled(e, "https third.example/found/wolf"), a.tab(e))

        m = a.open("https://good.example/tone")
        check("a tab plays sound", until(lambda: a.sound(m) == (True, False)), a.sound(m))
        a.api(f"/api/tabs/mute?id={m}&on=1")
        a.go(m, "http://third.example/tone")
        check("muted, it stays so on its way from http to https", a.titled(m, "https third.example/tone") and until(lambda: a.sound(m) == (True, True)), (a.tab(m), a.sound(m)))
        a.go(m, "https://good.example/script?to=" + quote("http://other.example/tone", safe=""))
        check("also if a page leads there", a.titled(m, "https other.example/tone") and until(lambda: a.sound(m) == (True, True)), (a.tab(m), a.sound(m)))

        z = a.open("https://good.example/size")
        check("a site at 100%", a.titled(z, "1.00"), a.tab(z))
        for _ in range(2): a.api("/api/zoom/step?by=1")
        a.go(z, "http://good.example/size?again")
        check("one that is zoomed is as big when http leads to https", a.titled(z, "1.25") and a.tab(z)["url"] == "https://good.example/size?again", a.tab(z))
        a.go(z, "http://closes.example/zoomed")
        a.warning(z)
        time.sleep(1.5)
        usual, at = look(), a.api("/api/state").get("zoom")
        x("key", "--delay", 200, "ctrl+plus", "ctrl+plus", "ctrl+plus")
        big = until(lambda: a.api("/api/state").get("zoom") == 150)
        time.sleep(1)
        shot("zoomed")
        check("the warning can be zoomed, and is at first as big as WolfLite's own pages", at == 100 and big and look() != usual, (at, a.api("/api/zoom")))
        check("which is not taken for the site's", "closes.example" not in json.dumps(a.api("/api/zoom")), a.api("/api/zoom"))
        x("key", "Return")
        check("and left: the page before, as big as it was", until(lambda: a.tab(z)["url"] == "https://good.example/size?again") and a.titled(z, "1.25") and a.api("/api/state").get("zoom") == 125, (a.tab(z), a.api("/api/zoom")))

        a.api(f"/api/tabs/activate?id={m}")
        time.sleep(3)  # (the levels are written down after a moment)
        a.api("/api/smartscreen/set?on=1")
        kept = lambda: [open(f"{DATA}/{f}").read() for f in ("settings.json", "zoom.json")] + [a.api(p) for p in ("/api/settings", "/api/zoom", "/api/search/setting", "/api/https-first")]
        before, asked = kept(), len(secure)
        r = json.load(direct.open(f"http://127.0.0.1:{a.port}/api/site-data/clear", timeout=60))
        check("clearing cookies and site data works", r.get("ok") is True, r)
        check("and leaves zoom, the search engine and all other settings", kept() == before, (before, kept()))
        check("the muted tab is loaded again, and still muted", until(lambda: len(secure) > asked and a.sound(m) == (True, True)), (secure[asked:], a.sound(m)))
        a.api(f"/api/tabs/activate?id={z}")
        check("the zoomed one wakes up as big as it was", until(lambda: len(secure) > asked + 1) and a.titled(z, "1.25"), a.tab(z))
        a.go(m, "https://good.example/tone")
        a.titled(m, "https good.example/tone")
        until(lambda: a.sound(m) == (True, True))
        a.api("/api/site-data/clear")  # (with another tab in front)
        check("a tab that sleeps shows no speaker, and stays muted", until(lambda: a.sound(m) == (False, True)) and time.sleep(1) is None and a.sound(m) == (False, True), a.sound(m))
        check("nothing of all that was sent without encryption", len(plain) == sent, plain[sent:])
        for i in (e, m, z): a.close_tab(i)

    # ---------------------------------------------------------------- switched off, and the next start
    s = a.open(OWN + "/settings")
    a.titled(s, "WolfLite — settings")
    a.api("/api/https-first/set?on=0")
    t = a.open("http://closes.example/off")
    check("switched off, http opens as it did", a.titled(t, "http closes.example/off"), a.tab(t))
    a.api("/api/https-first/set?on=1")
    kept = "".join(open(f"{DATA}/{f}").read() for f in ("settings.json",))
    check("what you continued to is not written down", "httponly" not in kept)
    a.end()
    app = a = App(DATA, "http://httponly.example/next-time")
    check("and is asked about again after a restart", until(lambda: [t for t in a.tabs() if "insecure?n=" in t["url"]]), a.tabs())
    a.end()

    # ---------------------------------------------------------------- a private window
    def files():
        return {p: (os.stat(p).st_size, os.stat(p).st_mtime_ns) for d, _, fs in os.walk(DATA) for p in (os.path.join(d, f) for f in fs)}

    before, sent = files(), len(plain)
    check("there are saved tabs and visits", {DATA + "/tabs.json", DATA + "/history.json"} <= before.keys(), list(before)[:20])
    app = a = App(DATA, "--private-window", "http://good.example/private" if trusted else "http://closes.example/private")
    if trusted:
        check("a private window goes to https", a.titled(1, "https good.example/private"), a.tab(1))
    w = a.warning(a.open("http://closes.example/private"))
    check("and warns", w.get("why") == "refused" and w.get("private") is True, w)
    if trusted:
        m = a.open("http://good.example/tone")
        a.api(f"/api/tabs/mute?id={m}&on=1")
        check("mutes", until(lambda: a.sound(m) == (True, True)), a.sound(m))
        check("zooms", a.api("/api/zoom/step?by=1").get("here") == 110, a.api("/api/zoom"))
        a.api("/api/search/setting/set?engine=custom&custom=" + quote("https://good.example/find?q=%s", safe=""))
        a.api(f"/api/search?id={m}&q=private")
        check("searches", a.titled(m, "https good.example/find"), a.tab(m))
        check("shows Settings", a.titled(a.open(OWN + "/settings"), "WolfLite — settings"))
        for p in ("/api/site-data/set?on=1", "/api/site-data/clear", "/api/smartscreen/set?on=1", "/api/https-first/set?on=0", "/api/https-first/set?on=1"): a.api(p)
        time.sleep(3)
    time.sleep(1)
    shot("private")
    check("with nothing sent", len(plain) == sent, plain[sent:])
    a.end()
    time.sleep(1)
    after = files()
    check("and nothing written down", before == after, [p for p in {*before, *after} if before.get(p) != after.get(p)])
    if trusted:
        shm, sent = set(os.listdir("/dev/shm")), len(plain)
        app = a = App(DATA, "--private-window", "https://good.example/jump?to=" + quote("http://third.example/no-folder", safe=""), no_run=True)
        check("nor is anything sent if there is no folder in memory for it", a.titled(1, "https third.example/no-folder") and len(plain) == sent, (a.tab(1), plain[sent:]))
        new = [p for p in files() if "wolflite-https" in p and p not in after] + [f for f in os.listdir("/dev/shm") if f.startswith("wolflite-") and f not in shm]
        check("and what is needed for that is not on the disk, or left in memory", not new, new)
        a.end()
finally:
    if app and app.p.poll() is None:
        if fails:
            shot("failed")
        app.api("/api/window/close")
        try:
            app.p.wait(8)
        except subprocess.TimeoutExpired:
            app.p.kill()
            app.p.wait()
    if fails and app:
        print("--- its messages:\n" + app.said()[-3000:])
    shutil.rmtree(T, ignore_errors=True)
print("HTTPS TEST OK" if not fails else f"HTTPS TEST FAILED ({fails})")
sys.exit(1 if fails else 0)
