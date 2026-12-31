"""SCRATCH ONLY, never to be merged. exp.py EXE SCENARIO: does the engine end, and its folder go, after a private window closed?"""
import ctypes, os, sys
from ctypes import wintypes
src = open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "ck.py"), encoding="utf-8").read().split("\ntry:\n    normal = Window()")[0]
exec(compile(src, "ck.py", "exec"))
what = sys.argv[2]
addons, cdp_on = "noaddons" not in what, "mouse" not in what
u = ctypes.windll.user32
u.SetProcessDPIAware()


def shown():
    out = []
    @ctypes.WINFUNCTYPE(ctypes.c_bool, wintypes.HWND, wintypes.LPARAM)
    def each(h, _):
        if u.IsWindowVisible(h):
            b, c, pid, r = ctypes.create_unicode_buffer(300), ctypes.create_unicode_buffer(100), wintypes.DWORD(), wintypes.RECT()
            u.GetWindowTextW(h, b, 300); u.GetClassNameW(h, c, 100); u.GetWindowThreadProcessId(h, ctypes.byref(pid)); u.GetWindowRect(h, ctypes.byref(r))
            if b.value and b.value != "Program Manager":
                out.append((h, pid.value, b.value, c.value, (r.left, r.top, r.right, r.bottom)))
        return True
    u.EnumWindows(each, 0)
    return out


def engine():
    r = subprocess.run(["powershell", "-NoProfile", "-Command", "Get-CimInstance Win32_Process -Filter \"name='msedgewebview2.exe'\" | % { \"$($_.ProcessId) $($_.ParentProcessId) $($_.CommandLine)\" }"], capture_output=True, text=True).stdout
    leaf = os.path.basename(T)
    return [l for l in r.splitlines() if leaf in l and re.search(r"\\private(-beside)?\\", l)]


def mouse(w):
    win = next((x for x in shown() if x[1] == w.app.pid and "private" in x[2]), None)
    if not win:
        return note("no window to click in", shown())
    h, r = win[0], win[4]
    u.SetForegroundWindow(h)
    u.SetWindowPos(h, -1, 0, 0, 0, 0, 3)
    time.sleep(0.5)
    u.SetCursorPos((r[0] + r[2]) // 2, (r[1] + r[3]) // 2 + 60)
    time.sleep(0.3)
    u.mouse_event(2, 0, 0, 0, 0); time.sleep(0.05); u.mouse_event(4, 0, 0, 0, 0)


if not cdp_on:
    env.pop("WOLFLITE_DEVTOOLS_PORT")
j = json.load(open(LIST))
for a in j:
    if a["name"] == "evil" and addons:
        a.update(private_for="1.0", private=True)
    if a["name"] == "sneak":
        a.pop("private_for", None)
json.dump(j, open(LIST, "w"))
try:
    normal = Window()
    until(lambda: normal.tabs(), 40)
    until(lambda: all(len(a["engine_id"]) == 32 for a in listed().values()), 60)
    a = private(page("x0"))
    if addons:
        ok = until(lambda: a.open(page("x1")) and until(lambda: heard("evil", "content", "-x1"), 4), 40)
        note("the add-on runs:", bool(ok))
    a.shows("-x0")
    before = {x[0] for x in shown()}
    if "popup" in what:
        name = f"{TOKEN}-{what}"
        way = "sized" if "file" in what else "stays"
        url = f"{FAR}/pop.html?{way}={name}"
        if cdp_on:
            click(a, url)
        else:
            a.open(url)
            until(lambda: any("pop" in t["title"] for t in a.tabs()), 20)
            time.sleep(2)
            mouse(a)
        time.sleep(6)
        new = [x for x in shown() if x[0] not in before]
        note("windows that opened:", new)
        note("the popup opened:", bool([s for s in said if "popped" in json.dumps(s)]) or bool(new))
        if "file" in what:
            f = os.path.join(DOWNLOADS, f"file-{name}.txt")
            until(lambda: os.path.exists(f), 10)
            time.sleep(3)
            note("saved:", os.path.exists(f), repr(zone(f)))
    t0 = time.time()
    a.close()
    left = until(lambda: not os.path.exists(os.path.join(DATA, "private")), 80)
    took = time.time() - t0
    e = engine()
    print(f"EXP {what}: folder {'gone after %.0f s' % took if left else 'STILL THERE after %.0f s' % took}; engine processes left: {len(e)}; private-addons: {len(in_store())}", flush=True)
    if not left:
        note("windows still open:", [x for x in shown() if x[0] not in before], "app", a.app.poll())
        for l in e[:3]:
            note(l[:300])
        tr = traces()
        note("knows the address:", [x for x in tr if x not in made][:8])
        time.sleep(60)
        note("60 s later: engine", len(engine()), "folder", os.path.exists(os.path.join(DATA, "private")))
        # what the user would do: close the pop-up window by hand
        for x in shown():
            if x[0] not in before:
                u.PostMessageW(x[0], 0x10, 0, 0)
        time.sleep(15)
        note("pop-up closed by hand, 15 s later: engine", len(engine()), "folder", os.path.exists(os.path.join(DATA, "private")))
        normal.close()
        normal = Window()
        until(lambda: not os.path.exists(os.path.join(DATA, "private")), 30)
        note("after the next start: folder", os.path.exists(os.path.join(DATA, "private")))
finally:
    for w in windows:
        if w.app.poll() is None:
            subprocess.run(["taskkill", "/T", "/F", "/PID", str(w.app.pid)], capture_output=True)
    for l in engine():
        subprocess.run(["taskkill", "/T", "/F", "/PID", l.split()[0]], capture_output=True)
    for f in os.listdir(DOWNLOADS):
        if f.startswith("file-"):
            os.remove(os.path.join(DOWNLOADS, f))
