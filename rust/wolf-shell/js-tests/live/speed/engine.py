"""The bare engine: a plain GTK window with WebKitGTK on YouTube's home page, measured by measure.js.
eng.py NAME [warm=1] [gpu=1] [hw=ALWAYS|NEVER|ON_DEMAND] [off=FEATURE,..] [on=FEATURE,..]"""
import os, sys
import gi
gi.require_version("Gtk", "3.0"); gi.require_version("WebKit2", "4.1")
from gi.repository import Gtk, GLib, WebKit2 as W
H = os.path.dirname(os.path.abspath(__file__)); name = sys.argv[1]; o = dict(a.split("=", 1) for a in sys.argv[2:])
ctx = W.WebContext.new_with_website_data_manager(W.WebsiteDataManager(base_data_directory=H + "/edata", base_cache_directory=H + "/ecache"))
ctx.get_cookie_manager().set_persistent_storage(H + "/ecookies", W.CookiePersistentStorage.SQLITE)
m = W.UserContentManager(); m.add_script(W.UserScript.new(open(H + "/measure.js").read(), 1, 0, None, None))
v = W.WebView(web_context=ctx, user_content_manager=m, website_policies=W.WebsitePolicies(autoplay=W.AutoplayPolicy.ALLOW)); v.set_is_muted(True)
s = v.get_settings()
if "hw" in o: s.set_hardware_acceleration_policy(getattr(W.HardwareAccelerationPolicy, o["hw"]))
fl = W.Settings.get_all_features()
for i in range(fl.get_length()):
    f = fl.get(i)
    if f.get_identifier() in o.get("off", "").split(","): s.set_feature_enabled(f, False); print("off", f.get_identifier())
    if f.get_identifier() in o.get("on", "").split(","): s.set_feature_enabled(f, True); print("on", f.get_identifier())
    if "list" in o: print(f.get_identifier(), f.get_default_value(), end="; ")
w = Gtk.Window(title="engine check"); w.set_default_size(1600, 912); w.set_focus_on_map(False); w.add(v); w.show_all()
def end(): Gtk.main_quit(); return False
if "gpu" in o:
    v.load_uri("webkit://gpu")
    def rd(): v.evaluate_javascript("document.body.innerText", -1, None, None, None, lambda v, r: (print(v.evaluate_javascript_finish(r).to_string()), end())); return False
    GLib.timeout_add(2500, rd)
elif "warm" in o:
    vs = ["dQw4w9WgXcQ", "9bZkp7q19f0", "jNQXAC9IVRw"]
    def nx():
        if not vs: return end()
        v.load_uri("https://www.youtube.com/watch?v=" + vs.pop()); return True
    nx(); GLib.timeout_add(12000, nx)
else:
    parts = {}
    def t(*a):
        x = v.get_title() or ""
        if x.startswith("WLM") and x.endswith("~"):
            k, r = x[3:-1].split(":", 1); i, n = map(int, k.split("/")); parts[i] = r
            if len(parts) == n: print(name, "".join(parts[i] for i in range(n)), flush=True); v.disconnect_by_func(t); end()
    v.connect("notify::title", t); v.load_uri("https://www.youtube.com/")
GLib.timeout_add_seconds(50, lambda: (print(name, "no answer", v.get_title()), end())[1])
Gtk.main()
