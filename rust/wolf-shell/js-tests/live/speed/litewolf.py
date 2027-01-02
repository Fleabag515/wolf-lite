"""Throwaway LiteWolf windows on YouTube's home page, one per case, measured by measure.js.
litewolf.py PROGRAM CASE [CASE ...]; a case is NAME[,VAR=VALUE...]. VIDEO=ID plays that video instead, HOVER=NUMBER tries hover previews (hover.py). The profile (its own folder here) is kept between cases."""
import glob, json, os, re, shutil, signal, socket, subprocess, sys, tempfile, time
from urllib.request import ProxyHandler, build_opener
H = os.path.dirname(os.path.abspath(__file__)); BIN = sys.argv[1]
signal.signal(signal.SIGTERM, lambda *a: sys.exit(1)) # (so that what was started is stopped as well)
direct = build_opener(ProxyHandler({}))
def busy():
    """What the graphics card is doing now (%). (Not asked while measuring: asking disturbs it.)"""
    try: return subprocess.run(["nvidia-smi", "--query-gpu=utilization.gpu", "--format=csv,noheader,nounits"], capture_output=True, text=True).stdout.strip()
    except OSError: return "?"
def used(pid):
    """The processor time our processes used so far (s)."""
    kids, total = {}, 0.0
    for p in filter(str.isdigit, os.listdir("/proc")):
        try: f = open(f"/proc/{p}/stat").read().rsplit(")", 1)[1].split()
        except OSError: continue
        kids.setdefault(int(f[1]), []).append((int(p), (int(f[11]) + int(f[12])) / 100))
    todo = [pid]
    while todo:
        for p, t in kids.get(todo.pop(), []): total += t; todo.append(p)
    return round(total, 1)
def threads(pid):
    """What each thread of our processes has used so far (ms): {tid: (name, ms)}."""
    kids, out, todo = {}, {}, [pid]
    for p in filter(str.isdigit, os.listdir("/proc")):
        try: kids.setdefault(int(open(f"/proc/{p}/stat").read().rsplit(")", 1)[1].split()[1]), []).append(int(p))
        except OSError: pass
    while todo:
        p = todo.pop(); todo += kids.get(p, [])
        for t in glob.glob(f"/proc/{p}/task/*"):
            try: out[t] = (("WINDOW:" if p == pid else "") + open(t + "/comm").read().strip(), int(open(t + "/schedstat").read().split()[0]) / 1e6)
            except (OSError, ValueError, IndexError): pass
    return out
def busiest(name, part, was, now, ms):
    sums = {}
    for t, (n, used) in now.items(): sums[n] = sums.get(n, 0) + used - was.get(t, (n, 0))[1]
    print(f"  {name}, {part}: busy %:", *(f"{n}={100 * u / ms:.0f}" for n, u in sorted(sums.items(), key=lambda x: -x[1])[:12] if u / ms > .005), flush=True)
def case(name, more, warm=False):
    d = tempfile.mkdtemp(prefix="litewolf-yt-")
    for f in ("home/.config", "run"): os.makedirs(f"{d}/{f}", mode=0o700)
    data = H + "/data"; os.makedirs(data, mode=0o700, exist_ok=True)
    open(d + "/bus.conf", "w").write(f'<busconfig><type>session</type><listen>unix:path={d}/bus</listen><policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy></busconfig>')
    bus = subprocess.Popen(["dbus-daemon", "--nofork", "--config-file=" + d + "/bus.conf"], stderr=subprocess.DEVNULL)
    with socket.socket() as s: s.bind(("127.0.0.1", 0)); port = s.getsockname()[1]
    env = {k: v for k, v in os.environ.items() if not k.startswith(("WOLFLITE_", "WEBKIT_"))}
    env |= {"DBUS_SESSION_BUS_ADDRESS": f"unix:path={d}/bus", "HOME": d + "/home", "XDG_CONFIG_HOME": d + "/home/.config", "XDG_RUNTIME_DIR": d + "/run", "XAUTHORITY": os.environ.get("XAUTHORITY", os.path.expanduser("~/.Xauthority")),
            "WOLFLITE_DATA_DIR": data, "WOLFLITE_TEST_HTTP": str(port), "GDK_BACKEND": "x11", "NO_AT_BRIDGE": "1", "SHIM_NAME": name, "SHIM_SHOWN": os.environ.get("SHIM_SHOWN", H + "/shown.txt"), "LD_PRELOAD": H + "/shim.so", "SHIM_JS": os.environ.get("SHIM_JS", H + ("/hover.js" if "HOVER" in more else "/video.js" if "VIDEO" in more else "/measure.js"))} | more
    log = open(f"{H}/{name}.log", "w")
    app = subprocess.Popen([os.path.abspath(BIN)], env=env, stdout=log, stderr=subprocess.STDOUT)
    def api(p):
        try: return json.load(direct.open(f"http://127.0.0.1:{port}{p}", timeout=5))
        except (OSError, ValueError): return {}
    def until(f, s):
        end = time.time() + s
        while not (r := f()) and time.time() < end: time.sleep(0.1)
        return r
    try:
        if not until(lambda: api("/api/tabs").get("tabs"), 30): return print(name, "did not start")
        time.sleep(1.5)
        ids = subprocess.run(["xdotool", "search", "--onlyvisible", "--pid", str(app.pid)], capture_output=True, text=True).stdout.split()
        for i in ids:
            g = subprocess.run(["xdotool", "getwindowgeometry", i], capture_output=True, text=True).stdout
            m = re.search(r"Geometry: (\d+)x(\d+)", g)
            if m and int(m[1]) > 500: subprocess.run(["xdotool", "windowsize", i, "1600", "1000"])
        api(f"/api/dim/set?on={more.get('DIM', '1')}&strength=16")
        if warm:
            for v in ("dQw4w9WgXcQ", "9bZkp7q19f0", "jNQXAC9IVRw"): api("/api/tabs/new?url=https%3A%2F%2Fwww.youtube.com%2Fwatch%3Fv%3D" + v); time.sleep(12)
            return print("warmed")
        api("/api/tabs/new?url=https%3A%2F%2Fwww.youtube.com%2F" + ("watch%3Fv%3D" + more["VIDEO"] if "VIDEO" in more else ""))
        if "HOVER" in more:
            import hover
            w = max(ids, key=lambda i: int((re.search(r"Geometry: (\d+)x", hover.x("getwindowgeometry", i)) or [0, 0])[1]))
            return hover.run(name, lambda: next((t["title"] for t in api("/api/tabs").get("tabs", []) if t.get("title", "").startswith("HV")), ""), w, 84, int(more["HOVER"]))
        parts, part = {}, []
        def got():
            for t in api("/api/tabs").get("tabs", []):
                if t.get("title", "").startswith("PH ") and part[:1] != [t["title"]]:
                    new = [t["title"], threads(app.pid), time.time()]
                    if part: busiest(name, part[0][3:], part[1], new[1], (new[2] - part[2]) * 1000)
                    part[:] = new
                m = re.search(r"WLM(\d+)/(\d+):(.*)~", t.get("title", ""), re.S)
                if m: parts[int(m[1])] = m[3]
                if m and len(parts) == int(m[2]): return "".join(parts[i] for i in range(len(parts)))
        print(name, until(got, 70) or "no answer " + json.dumps([t.get("title") for t in api("/api/tabs").get("tabs", [])]), "card", busy(), "cpu", used(app.pid), flush=True)
    finally:
        app.terminate()
        try: app.wait(6)
        except subprocess.TimeoutExpired: app.kill()
        bus.terminate(); shutil.rmtree(d, ignore_errors=True)
for c in sys.argv[2:]:
    n, *v = c.split(","); case(n, dict(x.split("=", 1) for x in v), n == "warm")
