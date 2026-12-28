#!/usr/bin/env python3
"""EXPERIMENT (no-port stage 4): starts WolfLite with its pages on wolf://, next to a web
server that plays a hostile website, and says what reached the scheme and what it answered.
Run under xvfb-run and dbus-run-session, with xdotool: lab.py <wolf-shell> <test> [reg] [gate]
`reg` / `gate`: see wolf-shell/src/scheme_linux.rs. Tests: see the bottom."""
import http.server, json, os, shutil, signal, subprocess, sys, tempfile, threading, time, urllib.parse, urllib.request

BIN = os.path.abspath(sys.argv[1])
PORT = int(os.environ.get("LAB_PORT", 8551))
SITE = PORT + 100  # the website
OWN = "wolf://localhost"
HERE = os.path.dirname(os.path.abspath(__file__))
said = []  # what pages told the website

class Site(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    pages = {}
    def log_message(self, *a): pass
    def do_POST(self): self.do_GET()
    def do_OPTIONS(self): self.do_GET()
    def do_GET(self):
        n = int(self.headers.get("content-length") or 0)
        body = self.rfile.read(n).decode("utf8", "replace")
        u = urllib.parse.urlsplit(self.path); q = dict(urllib.parse.parse_qsl(u.query))
        out, kind, code, more = b"", "text/html; charset=utf-8", 200, {}
        if u.path == "/said": said.append(json.loads(body or urllib.parse.unquote(u.query)))
        elif u.path == "/redirect": code, more = int(q.get("code", 302)), {"Location": q["to"]}
        elif u.path in self.pages:
            out, kind = self.pages[u.path], ("text/javascript" if u.path.endswith(".js") else "text/css" if u.path.endswith(".css") else "image/svg+xml" if u.path.endswith(".svg") else kind)
        else: out = b"<title>a site</title>hello"
        if isinstance(out, str): out = out.encode()
        self.send_response(code)
        for k, v in {"Content-Type": kind, "Content-Length": str(len(out)), "Access-Control-Allow-Origin": "*", "Access-Control-Allow-Headers": "*", "Cache-Control": "no-store", **more}.items(): self.send_header(k, v)
        self.end_headers(); self.wfile.write(out)

class App:
    def __init__(self, env=None, args=(), data=None, probe=None):
        self.tmp = tempfile.mkdtemp(prefix="wl-lab-"); self.data = data or self.tmp + "/data"; self.log = self.tmp + "/requests"
        e = dict(os.environ, WOLFLITE_PORT=str(PORT), WOLFLITE_DATA_DIR=self.data, WOLFLITE_SCHEME="1", WOLFLITE_SCHEME_LOG=self.log,
                 WEBKIT_DISABLE_SANDBOX_THISISSAFE="1", WEBKIT_DISABLE_DMABUF_RENDERER="1", LIBGL_ALWAYS_SOFTWARE="1", GDK_BACKEND="x11")
        if probe:
            open(self.tmp + "/probe.js", "w").write(probe); e["WOLFLITE_SCHEME_PROBE"] = self.tmp + "/probe.js"
        e.update(env or {})
        self.out = open(self.tmp + "/out", "w+")
        self.p = subprocess.Popen([BIN, *args], env=e, stdout=self.out, stderr=subprocess.STDOUT)
        until(lambda: self.api("/api/tabs"), 40)
    def api(self, path, port=PORT):
        try: return json.load(urllib.request.urlopen(f"http://127.0.0.1:{port}{path}", timeout=5))
        except Exception: return None
    def open(self, url): return self.api("/api/tabs/new?url=" + urllib.parse.quote(url, safe=""))["tab_id"]
    def tabs(self): return self.api("/api/tabs")["tabs"]
    def url(self, tab): return next((t["url"] for t in self.tabs() if t["id"] == tab), None)
    def seen(self): 
        try: return [json.loads(l) for l in open(self.log)]
        except FileNotFoundError: return []
    def messages(self): self.out.flush(); return open(self.tmp + "/out").read()
    def stop(self):
        if self.p.poll() is None: self.api("/api/window/close")
        try: self.p.wait(10)
        except subprocess.TimeoutExpired: self.p.kill(); self.p.wait()

def until(f, s=10):
    end = time.time() + s
    while time.time() < end:
        r = f()
        if r: return r
        time.sleep(0.1)
    return None

server = http.server.ThreadingHTTPServer(("0.0.0.0", SITE), Site); server.daemon_threads = True
threading.Thread(target=server.serve_forever, daemon=True).start()
W = f"http://127.0.0.1:{SITE}"
