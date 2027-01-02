"""Pictures of the toolbar's menus over a page with something moving in it: menus.py PROGRAM NAME FOLDER [VAR=VALUE ...]
Opens them by script (no mouse, no keyboard) in a throwaway LiteWolf and takes pictures of its own window only: FOLDER/menus-NAME.png."""
import json, os, re, shutil, signal, socket, subprocess, sys, tempfile, time
from urllib.request import ProxyHandler, build_opener
signal.signal(signal.SIGTERM, lambda *a: sys.exit(1))
BIN, NAME, OUT, MORE = os.path.abspath(sys.argv[1]), sys.argv[2], os.path.abspath(sys.argv[3]), dict(a.split("=", 1) for a in sys.argv[4:])
direct = build_opener(ProxyHandler({})); d = tempfile.mkdtemp(prefix="litewolf-menus-"); started, n = [], 0
for f in ("home/.config", "run", "scripts", "data"): os.makedirs(f"{d}/{f}", mode=0o700)
open(d + "/page.html", "w").write("<title>page</title><style>@keyframes m{to{transform:translateX(900px)}}i{position:fixed;left:0;top:30px;width:400px;height:160px;background:#3c9;opacity:.6;animation:m 1s linear infinite alternate}</style><i></i><body style='background:#fff;margin:0'>" + "<p style='font:20px sans-serif;margin:12px'>The page under the menus, line after line of it.</p>" * 40)
open(d + "/bus.conf", "w").write(f'<busconfig><type>session</type><listen>unix:path={d}/bus</listen><policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy></busconfig>')
with socket.socket() as s: s.bind(("127.0.0.1", 0)); port = s.getsockname()[1]
def api(p):
    try: return json.load(direct.open(f"http://127.0.0.1:{port}{p}", timeout=5))
    except (OSError, ValueError): return {}
def until(f, s):
    end = time.time() + s
    while not (r := f()) and time.time() < end: time.sleep(0.1)
    return r
def script(js):
    global n
    n += 1; f = f"{d}/scripts/{n}"
    open(f + ".new", "w").write(js); os.rename(f + ".new", f + ".chrome")
    until(lambda: os.path.exists(f + ".answer"), 5)
    return open(f + ".answer").read() if os.path.exists(f + ".answer") else "no answer"
def x(*a): return subprocess.run(["xdotool", *a], capture_output=True, text=True).stdout
def width(i): return int((re.search(r"Geometry: (\d+)x", x("getwindowgeometry", i)) or [0, 0])[1])
try:
    started.append(subprocess.Popen(["dbus-daemon", "--nofork", "--config-file=" + d + "/bus.conf"], stderr=subprocess.DEVNULL))
    web = subprocess.Popen([sys.executable, "-I", "-u", "-m", "http.server", "--bind", "127.0.0.1", "-d", d, "0"], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True); started.append(web)
    site = "http://127.0.0.1:" + re.search(r"port (\d+)", web.stdout.readline())[1]
    env = {k: v for k, v in os.environ.items() if not k.startswith(("WOLFLITE_", "WEBKIT_"))}
    env |= {"DBUS_SESSION_BUS_ADDRESS": f"unix:path={d}/bus", "HOME": d + "/home", "XDG_CONFIG_HOME": d + "/home/.config", "XDG_RUNTIME_DIR": d + "/run", "XAUTHORITY": os.environ.get("XAUTHORITY", os.path.expanduser("~/.Xauthority")),
            "WOLFLITE_DATA_DIR": d + "/data", "WOLFLITE_TEST_HTTP": str(port), "WOLFLITE_TEST_SCRIPT": d + "/scripts", "GDK_BACKEND": "x11", "NO_AT_BRIDGE": "1"} | MORE
    app = subprocess.Popen([BIN], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL); started.append(app)
    if not until(lambda: api("/api/tabs").get("tabs"), 30): sys.exit(NAME + ": did not start")
    api(f"/api/tabs/new?url={site}/page.html")
    folder = api("/api/bookmarks/folder?title=Work").get("id")
    for k in "abcdef": api(f"/api/bookmarks/add?url=https%3A%2F%2F{k}.test%2F&title=Mark%20{k}&in={folder}")
    time.sleep(3)
    shots = []
    def shot(what):
        w = max(x("search", "--onlyvisible", "--pid", str(app.pid)).split(), key=width)
        shots.append(f"{d}/{what}.png"); subprocess.run(["import", "-window", w, "-crop", "100%x60%+0+0", "+repage", "-resize", "800x", shots[-1]])
    for what, button in (("key", "passbtn"), ("dimming", "dimmore"), ("add-ons", "extbtn")):
        for when, wait in (("at once", 0.25), ("later", 1.5)):
            if when == "at once": said = script(f"document.getElementById('{button}').click(); return 'ok'")
            time.sleep(wait); shot(f"{what} {when}")
        print(NAME, what, said); script(f"document.getElementById('{button}').click(); return 'ok'"); time.sleep(0.5)
    print(NAME, "folder", script("const m = [...document.querySelectorAll('.mk')].find(m => m.innerText.includes('Work')); if (!m) return 'no folder'; m.dispatchEvent(new MouseEvent('mousedown', { bubbles: true })); m.click(); return 'ok'"))
    time.sleep(0.2); shot("folder at once"); time.sleep(1.5); shot("folder later")
    subprocess.run(["montage", *shots, "-tile", "2x", "-geometry", "+6+6", f"{OUT}/menus-{NAME}.png"])
finally:
    for p in reversed(started): p.terminate()
    for p in started:
        try: p.wait(6)
        except subprocess.TimeoutExpired: p.kill()
    shutil.rmtree(d, ignore_errors=True)
