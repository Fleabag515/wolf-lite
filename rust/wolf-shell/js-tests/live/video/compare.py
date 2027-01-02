"""Why do videos break on this PC? Plays one YouTube video in several LiteWolfs, one after the other, and compares them.
  python3 compare.py            (about 5 minutes; stops by itself after 6)
It needs X11, the screen on and unlocked, and the programs lwnew and lwold (PROGRAMS=FOLDER; 0.4.3 is fetched from the
project's releases and checked against that release's SHA256SUMS). A window named "LiteWolf TEST ..." opens for about 30 s per
case, with a throwaway profile, signed out and silent. Your own LiteWolf, its data and your settings are not touched, and
only what was started here is stopped. The working folder is deleted at the end. What stays is in /tmp/litewolf-look/video/
(RESULT=FOLDER): result.txt (the table, and what GStreamer said) and pictures.png (two pictures per case, 1 s apart).
ONLY="a b" runs just these cases. URL=... plays something else (for tests without YouTube)."""
import hashlib, json, os, re, shutil, signal, socket, subprocess, sys, tempfile, time
from urllib.request import ProxyHandler, build_opener, urlopen
HERE = os.path.dirname(os.path.abspath(__file__)); END = time.time() + 360
RESULT = os.environ.get("RESULT", "/tmp/litewolf-look/video"); PROGRAMS = os.environ.get("PROGRAMS", "/tmp/litewolf-look/speed")
URL = os.environ.get("URL", "https://www.youtube.com/watch?v=aqz-KE-bpKQ&t=60s")
RELEASE = "https://github.com/Fleabag515/wolf-lite/releases/download/v0.4.3/"
NO_CARD = ",".join(f"{d}:NONE" for d in "nvh264dec nvh265dec nvvp9dec nvvp8dec nvav1dec vulkanh264dec vulkanh265dec".split())
CASES = [("0.4.3", "v043", 1, {}), ("0.4.3_nocard", "v043", 0, {}), ("old", "lwold", 1, {}), ("old_nocard", "lwold", 0, {}), ("new", "lwnew", 1, {}), ("new_nocard", "lwnew", 0, {}),
         ("new_nocard_noscript", "lwnew", 0, {"NOYT": "1"}), ("new_nocard_oldbar", "lwnew", 0, {"OLDBAR": "1"}),
         # With this user's own list of GStreamer's parts (a copy): it may name decoders that the card doesn't have.
         ("new_mylist", "lwnew", 1, {"MYLIST": "1"}), ("new_mylist_nocardav1", "lwnew", 1, {"MYLIST": "1", "GST_PLUGIN_FEATURE_RANK": "nvav1dec:NONE"}),
         ("new_mylist_noav1", "lwnew", 1, {"MYLIST": "1", "GST_PLUGIN_FEATURE_RANK": "nvav1dec:NONE,av1dec:NONE"}), ("new_mylist_nocard", "lwnew", 0, {"MYLIST": "1"})]
DECODER = re.compile(r'creating element "((?:nv|vulkan|va|v4l2)\w*dec|vp[89]dec|av1dec|dav1ddec|openh264dec|avdec_(?:h26[45]|vp[89]|av1|hevc)\w*)"')
direct = build_opener(ProxyHandler({})); signal.signal(signal.SIGTERM, lambda *a: sys.exit(1)); signal.signal(signal.SIGHUP, lambda *a: sys.exit(1))
def out(*c, t=15):
    try: return subprocess.run(c, capture_output=True, text=True, timeout=t).stdout.strip()
    except (OSError, subprocess.TimeoutExpired): return ""
def screen_on():
    if shutil.which("cinnamon-screensaver-command") and "is inactive" not in out("cinnamon-screensaver-command", "--query", t=5): return False
    return not re.search(r"Monitor is (Off|in )", out("xset", "q"))
def stat(p):
    try: f = open(f"/proc/{p}/stat").read().rsplit(")", 1)[1].split()
    except OSError: return None
    return int(f[1]), (int(f[11]) + int(f[12])) / os.sysconf("SC_CLK_TCK"), f[19] # parent, processor time, when it started
def family(pid):
    """Our program and all it started: {pid: (processor time, when it started)}."""
    all_ = {int(p): s for p in os.listdir("/proc") if p.isdigit() and (s := stat(p))}; found, todo = {}, [pid]
    while todo:
        p = todo.pop()
        if p in all_: found[p] = all_[p][1:]; todo += [k for k, s in all_.items() if s[0] == p]
    return found
def stop(app):
    """Ends our program, and what it leaves behind, each by its own id."""
    ours = family(app.pid); app.terminate()
    try: app.wait(5)
    except subprocess.TimeoutExpired: app.kill(); app.wait()
    for sig in (0, signal.SIGTERM, signal.SIGKILL):
        left = [p for p, (_, began) in ours.items() if (s := stat(p)) and s[2] == began]
        for p in left:
            try: os.kill(p, sig)
            except OSError: pass
        if not left: return
        time.sleep(1.5)
def number(*c):
    try: return float(out(*c))
    except ValueError: return -1.0
def play(work, name, program, card, more):
    d = tempfile.mkdtemp(prefix="p-", dir=work)
    for f in ("home", "run", "data"): os.mkdir(f"{d}/{f}", 0o700)
    open(d + "/bus.conf", "w").write(f'<busconfig><type>session</type><listen>unix:path={d}/bus</listen><policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy></busconfig>')
    with socket.socket() as s: s.bind(("127.0.0.1", 0)); port = s.getsockname()[1]
    env = {k: v for k, v in os.environ.items() if k == "GST_PLUGIN_PATH" or not k.startswith(("WOLFLITE_", "WEBKIT_", "GST_", "XDG_"))}
    sound = os.environ.get("XDG_RUNTIME_DIR", "") + "/pulse/native"
    if "PULSE_SERVER" not in env and os.path.exists(sound): env["PULSE_SERVER"] = "unix:" + sound # (the real clock; the page keeps silent)
    env |= {"HOME": d + "/home", "XDG_CONFIG_HOME": d + "/home/config", "XDG_DATA_HOME": d + "/home/share", "XDG_CACHE_HOME": d + "/home/cache", "XDG_RUNTIME_DIR": d + "/run", "TMPDIR": d,
            "DBUS_SESSION_BUS_ADDRESS": f"unix:path={d}/bus", "XAUTHORITY": os.environ.get("XAUTHORITY", os.path.expanduser("~/.Xauthority")), "WOLFLITE_DATA_DIR": d + "/data", "WOLFLITE_TEST_HTTP": str(port),
            "GDK_BACKEND": "x11", "NO_AT_BRIDGE": "1", "LD_PRELOAD": work + "/shim.so", "PAGE_JS": HERE + "/page.js", "GST_REGISTRY": f"{work}/registry-{card}", "GST_DEBUG_NO_COLOR": "1",
            "GST_DEBUG": "*:1,GST_ELEMENT_FACTORY:4,nvdecoder:5,nvh264dec:4,nvvp9dec:4,nvav1dec:4,webkitmediaplayer:2,glupload:2,videodecoder:2"} | more
    if not card: env["GST_PLUGIN_FEATURE_RANK"] = NO_CARD
    if "MYLIST" in more:
        try: shutil.copy(os.path.expanduser("~/.cache/gstreamer-1.0/registry.x86_64.bin"), d + "/registry"); env["GST_REGISTRY"] = d + "/registry"
        except OSError: return {"case": name, "note": "this user has no such list"}
    row = {"case": name}; log = open(d + "/log", "w"); app = None
    bus = subprocess.Popen(["dbus-daemon", "--nofork", "--config-file=" + d + "/bus.conf"], stderr=subprocess.DEVNULL)
    def api(p):
        try: return json.load(direct.open(f"http://127.0.0.1:{port}{p}", timeout=3))
        except (OSError, ValueError): return {}
    def now():
        for t in api("/api/tabs").get("tabs", []):
            m = re.search(r"VID(\{.*\})~", t.get("title") or "", re.S)
            if m:
                try: return json.loads(m[1])
                except ValueError: pass
        return {}
    def until(f, s):
        end = time.time() + s
        while not (r := f()) and time.time() < end and app.poll() is None: time.sleep(0.25)
        return r
    def window():
        for i in out("xdotool", "search", "--onlyvisible", "--pid", str(app.pid)).split():
            m = re.search(r"Geometry: (\d+)x(\d+)", out("xdotool", "getwindowgeometry", i))
            if m and int(m[1]) > 500: return i, int(m[1]), int(m[2])
    try:
        app = subprocess.Popen([program], env=env, cwd=d, stdout=log, stderr=subprocess.STDOUT)
        if not until(lambda: api("/api/tabs").get("tabs"), 15) or not (w := until(window, 5)): row["note"] = "did not start"; return row
        out("xdotool", "windowsize", w[0], "1280", "800", "windowmove", w[0], "60", "60", "set_window", "--name", "LiteWolf TEST " + name, w[0])
        from urllib.parse import quote
        api("/api/tabs/new?url=" + quote(URL, safe="")); began = time.time()
        first = until(lambda: (s := now()).get("t", 0) > 0 and s.get("ready", 0) > 2 and not s.get("ad") and s, 20)
        if first: row["starts after s"] = round(time.time() - began, 1); time.sleep(2)
        out("xdotool", "set_window", "--name", "LiteWolf TEST " + name, w[0])
        a, cpu, at = now(), sum(c for c, _ in family(app.pid).values()), time.time()
        time.sleep(3); shots = []
        row["card %"], row["decoder %"] = (out("nvidia-smi", "--query-gpu=utilization.gpu,utilization.decoder", "--format=csv,noheader,nounits").split("\n")[0].split(", ") + ["?", "?"])[:2]
        for i in (1, 2): # (this one window only, by its id)
            if (v := window()) and screen_on(): out("import", "-window", v[0], f"{work}/{name}-{i}.png"); shots.append(v)
            time.sleep(1)
        time.sleep(2); b, secs = now(), time.time() - at
        row["cpu %"] = round(100 * (sum(c for c, _ in family(app.pid).values()) - cpu) / secs)
        if b.get("at") and a.get("at") and b["at"] > a["at"]:
            real = (b["at"] - a["at"]) / 1000; n = b["all"] - a["all"]
            row |= {"speed": round((b["t"] - a["t"]) / real, 2), "pictures/s": round(n / real, 1), "dropped/s": round((b["lost"] - a["lost"]) / real, 1), "size": b["size"], "codec": b["codec"], "page sees": "{}/{}".format(*b["look"])}
        else: row["note"] = "the page stands still" if b.get("at") else "no video on the page (see the picture)"
        if app.poll() is not None: row["note"] = "the program ended by itself"
        if b.get("says"): row["note"] = b["says"]
        elif b.get("err"): row["note"] = f"media error {b['err']}"
        elif b.get("ad"): row["note"] = "an ad was playing"
        elif b and not b.get("quiet", True): row["note"] = "was not silent!"
        if len(shots) == 2 and b.get("box"):
            x, y, bw, bh = b["box"]; W, H = shots[1][1:]; y += H - b["inner"][1]; x += (W - b["inner"][0]) // 2
            cut = f"{bw}x{bh - 90}+{x}+{y + 20}" # (without the player's bar)
            one = [f"{work}/{name}-{i}.png" for i in (1, 2)]
            light = number("convert", one[1], "-crop", cut, "-colorspace", "Gray", "-format", "%[fx:255*mean]", "info:")
            moved = number("convert", "(", one[0], "-crop", cut, "+repage", ")", "(", one[1], "-crop", cut, "+repage", ")", "-compose", "difference", "-composite", "-colorspace", "Gray", "-format", "%[fx:255*mean]", "info:")
            row["window shows"] = f"{light:.0f}/{moved:.1f}"
        return row
    finally:
        if app: stop(app)
        bus.terminate(); bus.wait(); log.close()
        text = open(d + "/log", errors="replace").read(); used = DECODER.findall(text)
        row["decoder"] = used[-1] if used else "none"
        for memory in ("using GL memory", "using CUDA memory", "using system memory"):
            if card and memory in text: row["decoder"] += " (" + memory.split()[1] + ")"; break
        keep = []
        for l in text.splitlines():
            l = re.sub(r"^\d:\S+\s+\S+\s+0x\S+\s+", "", l)[:230]
            if re.search(r"WARN|ERROR|SHIM|not CUDA|using \w+ memory|[Ss]elected type|EGL|crash", l) or DECODER.search(l):
                if l not in keep: keep.append(l)
        open(work + "/said.txt", "a").write(f"\n== {name}\n" + "\n".join(keep[:30]) + "\n")
        shutil.rmtree(d, ignore_errors=True)
def fetch(work):
    try:
        name = "wolf-shell-linux-x86_64"; data = urlopen(RELEASE + name, timeout=40).read(); sums = urlopen(RELEASE + "SHA256SUMS", timeout=20).read().decode()
        if not re.search(hashlib.sha256(data).hexdigest() + r"\s+\*?" + re.escape(name) + r"\s*$", sums, re.M): return print("0.4.3: the checksum is wrong, left out")
        open(work + "/v043", "wb").write(data); os.chmod(work + "/v043", 0o700); return work + "/v043"
    except OSError as e: print("0.4.3 could not be fetched, left out:", e)
def main():
    missing = [c for c in ("gcc", "pkg-config", "xdotool", "dbus-daemon", "import", "convert", "montage") if not shutil.which(c)]
    if missing: sys.exit("Missing: " + " ".join(missing))
    if not screen_on(): sys.exit("The screen is off or locked: nothing can be measured now.")
    os.makedirs(RESULT, exist_ok=True); work = tempfile.mkdtemp(prefix="work-", dir=RESULT); rows, said = [], ""
    try:
        flags = out("pkg-config", "--cflags", "--libs", "webkit2gtk-4.1").split()
        if subprocess.run(["gcc", "-shared", "-fPIC", "-o", work + "/shim.so", HERE + "/shim.c", "-ldl", *flags]).returncode: sys.exit("shim.c can't be built (libwebkit2gtk-4.1-dev?)")
        programs = {n: os.path.join(PROGRAMS, n) for n in ("lwnew", "lwold")}; only = os.environ.get("ONLY", "").split()
        todo = [c for c in CASES if not only or c[0] in only]
        if any(c[1] == "v043" for c in todo): programs["v043"] = fetch(work)
        for name, program, card, more in todo:
            if not screen_on(): rows.append({"case": name, "note": "STOPPED: screen off or locked"}); break
            if END - time.time() < 48: rows.append({"case": name, "note": "left out: no time left"}); continue
            p = programs.get(program)
            if not p or not os.access(p, os.X_OK): rows.append({"case": name, "note": "no program"}); continue
            rows.append(play(work, name, os.path.realpath(p), card, more)); print(rows[-1], flush=True)
            if not screen_on(): rows[-1]["note"] = "doesn't count: the screen was locked"; break
    finally:
        heads = ["case", "starts after s", "speed", "pictures/s", "dropped/s", "size", "codec", "decoder", "page sees", "window shows", "cpu %", "card %", "decoder %", "note"]
        cells = [heads] + [[str(r.get(h, "-" if h != "note" else "")) for h in heads] for r in rows]; wide = [max(len(r[i]) for r in cells) for i in range(len(heads))]
        table = "\n".join("  ".join(c.ljust(w) for c, w in zip(r, wide)).rstrip() for r in cells)
        if os.path.exists(work + "/said.txt"): said = open(work + "/said.txt").read()
        text = f"""{time.strftime('%F %T')}  load {os.getloadavg()[0]:.1f}  {out('nvidia-smi', '--query-gpu=name,driver_version,memory.used', '--format=csv,noheader')}

{table}

nocard: without the card's decoders. speed: 1 = real time, 0 = stuck. cpu %: 100 = one core, LiteWolf and the engine together.
page sees / window shows: brightness of the picture (0 black, 255 white) / how much it changed in between (0: it stands still).
The page sees a picture and the window is black: decoding works, showing it doesn't.
"""
        pictures = [f"{work}/{r['case']}-{i}.png" for r in rows for i in (1, 2)]; args = []
        for f in pictures:
            if os.path.exists(f): args += ["-label", os.path.basename(f)[:-4], f]
        if args: out("montage", *args, "-tile", "4x", "-geometry", "480x300+4+4", RESULT + "/pictures.png", t=60)
        if rows: open(RESULT + "/result.txt", "w").write(text + "\n---- what GStreamer and the engine said\n" + said); print("\n" + text + "\n" + RESULT + "/result.txt, pictures.png")
        shutil.rmtree(work, ignore_errors=True)
main()
