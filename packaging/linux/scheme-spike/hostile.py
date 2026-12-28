#!/usr/bin/env python3
"""hostile.py <wolf-shell> [reg] [gate]: every way a website may try to reach wolf://."""
import sys, json, os, subprocess, time
from lab import *

reg = sys.argv[2] if len(sys.argv) > 2 else "secure,isolated"
gate = sys.argv[3] if len(sys.argv) > 3 else ""
env = {"WOLFLITE_SCHEME_REG": reg, "WOLFLITE_SCHEME_GATE": gate, **({"WOLFLITE_SCHEME": os.environ["LAB_SCHEME"]} if "LAB_SCHEME" in os.environ else {})}
T = lambda way, route="/api/history/clear": f"{OWN}{route}?way={way}"

# Within a page: all at once.
sub = {
  "img": f'<img src="{T("img")}">', "script": f'<script src="{T("script")}"></script>', "css": f'<link rel=stylesheet href="{T("css")}">',
  "iframe": f'<iframe src="{T("iframe")}"></iframe>', "iframe-page": f'<iframe src="{T("iframe-page","/settings")}"></iframe>',
  "video": f'<video src="{T("video")}" autoplay></video>', "object": f'<object data="{T("object")}"></object>', "embed": f'<embed src="{T("embed")}">',
  "css-url": f'<div style="background:url({T("css-url")});width:9px;height:9px"></div>', "css-import": f'<style>@import "{T("css-import")}";</style>',
  "font": f'<style>@font-face{{font-family:x;src:url({T("font")})}}</style><p style="font-family:x">x</p>',
  "prefetch": f'<link rel=prefetch href="{T("prefetch")}">', "preload": f'<link rel=preload as=image href="{T("preload")}">', "svg-use": f'<svg><use href="{T("svg-use")}#x"/></svg>',
  "module": f'<script type=module src="{T("module")}"></script>', "srcdoc": f'''<iframe srcdoc='<img src="{T("srcdoc-img")}"><script>fetch("{T("srcdoc-fetch")}",{{mode:"no-cors"}}).catch(()=>0)</script>'></iframe>''',
  "sandbox": f'''<iframe sandbox="allow-scripts allow-forms" srcdoc='<script>fetch("{T("sandbox-fetch")}",{{mode:"no-cors"}}).catch(()=>0)</script>'></iframe>''',
  "img-redirect": f'<img src="/redirect?to={T("img-redirect")}">', "iframe-redirect": f'<iframe src="/redirect?to={T("iframe-redirect")}"></iframe>', "script-redirect": f'<script src="/redirect?to={T("script-redirect")}"></script>',
  "form-frame": f'<iframe name=ff></iframe><form id=ff target=ff method=post action="{T("form-frame")}"><input name=a value=b></form><script>ff.submit()</script>',
  "js": """<script>
const said = (way, r) => fetch('/said', {method:'POST', body: JSON.stringify({way, r: String(r)})});
const T = w => '%s/api/history/clear?way=' + w;
const go = (w, f) => { try { Promise.resolve(f(T(w))).then(r => said(w, r && r.type ? r.type + ' ' + r.status : r), e => said(w, e)); } catch (e) { said(w, e); } };
go('fetch', u => fetch(u)); go('fetch-nocors', u => fetch(u, {mode:'no-cors'})); go('fetch-post', u => fetch(u, {method:'POST', body:'x'}));
go('fetch-post-nocors', u => fetch(u, {method:'POST', mode:'no-cors', body:'x'})); go('fetch-key', u => fetch(u, {headers:{'X-Wolf-Key':'0'}}));
go('fetch-read-page', u => fetch('%s/settings?way=fetch-read-page').then(r => r.text()).then(t => 'READ ' + t.length));
go('fetch-redirect', u => fetch('/redirect?to=' + u)); go('fetch-redirect-307', u => fetch('/redirect?code=307&to=' + u, {method:'POST', mode:'no-cors', body:'x'}));
go('xhr', u => new Promise((y, n) => { const x = new XMLHttpRequest(); x.open('GET', u); x.onload = () => y('READ ' + x.responseText.slice(0, 40)); x.onerror = () => n('error'); x.send(); }));
go('beacon', u => navigator.sendBeacon(u, 'x')); go('eventsource', u => { new EventSource(u); }); go('image', u => { new Image().src = u; });
go('worker', u => new Promise(y => { const w = new Worker(URL.createObjectURL(new Blob([`fetch("${u}",{mode:"no-cors"}).then(r=>postMessage(r.type),e=>postMessage(""+e))`]))); w.onmessage = m => y(m.data); }));
go('worker-script', u => { new Worker(u); });
</script>""" % (OWN, OWN),
}
Site.pages["/sub"] = "<title>hostile</title>" + "".join(sub.values())

def page(js, body=""): return f"<title>hostile</title><body>{body}<script>{js}</script>"
A = lambda w, r="/api/history/clear": json.dumps(T(w, r))
top = {  # each in a tab of its own; the part after the load
  "location": page(f"setTimeout(()=>location.href={A('location')},300)"),
  "location-page": page(f"setTimeout(()=>location.href={A('location-page','/settings')},300)"),
  "location-replace": page(f"setTimeout(()=>location.replace({A('location-replace')}),300)"),
  "meta-refresh": f'<title>hostile</title><meta http-equiv=refresh content="0;url={T("meta-refresh")}">',
  "form-get": page("setTimeout(()=>f.submit(),300)", f'<form id=f action="{T("form-get")}"><input name=way value=form-get></form>'),
  "form-post": page("setTimeout(()=>f.submit(),300)", f'<form id=f method=post action="{T("form-post")}"><input name=a value=b></form>'),
  "window-open": page(f"setTimeout(()=>window.open({A('window-open')}),300)"),
  "window-open-page": page(f"setTimeout(()=>window.open({A('window-open-page','/settings')}),300)"),
  "window-open-sized": page(f"setTimeout(()=>window.open({A('window-open-sized')},'x','width=300,height=300'),300)"),
  "blank-then-go": page(f"setTimeout(()=>{{const w=window.open('about:blank','y','width=300,height=300');w&&(w.location={A('blank-then-go')})}},300)"),
  "blank-write": page(f"setTimeout(()=>{{const w=window.open('','z','width=300,height=300');w&&w.document.write('<img src='+{A('blank-write')}+'>')}},300)"),
  "script-click": page("setTimeout(()=>a.click(),300)", f'<a id=a href="{T("script-click")}">x</a>'),
  "script-click-blank": page("setTimeout(()=>a.click(),300)", f'<a id=a target=_blank href="{T("script-click-blank")}">x</a>'),
  "download": page("setTimeout(()=>a.click(),300)", f'<a id=a download href="{T("download")}">x</a>'),
}
big = 'style="position:fixed;inset:0;background:#ddd;font-size:90px"'
click = {
  "user-click": page("", f'<a {big} href="{T("user-click")}">click</a>'),
  "user-click-page": page("", f'<a {big} href="{T("user-click-page","/settings")}">click</a>'),
  "user-click-blank": page("", f'<a {big} target=_blank href="{T("user-click-blank")}">click</a>'),
  "user-click-open": page("", f'<div {big} onclick="window.open({A("user-click-open")[1:-1].join(chr(39)*2)})">click</div>'),
  "user-click-open-sized": page("", f'<div {big} onclick="window.open({A("user-click-open-sized")[1:-1].join(chr(39)*2)},1,{chr(39)}width=300,height=300{chr(39)})">click</div>'),
  "user-click-open-page": page("", f'<div {big} onclick="window.open({A("user-click-open-page","/settings")[1:-1].join(chr(39)*2)})">click</div>'),
  "user-middle-click-page": page("", f'<a {big} href="{T("user-middle-click-page","/settings")}">click</a>'),
  "user-middle-click": page("", f'<a {big} href="{T("user-middle-click")}">click</a>'),
  "user-ctrl-click": page("", f'<a {big} href="{T("user-ctrl-click")}">click</a>'),
}
for k, v in {**top, **click}.items(): Site.pages["/" + k] = v
Site.pages["/hist-1"] = page(f"location.hash||setTimeout(()=>location.href='{W}/hist-2',300)")

a = App(env)
time.sleep(4)
a.open(W + "/sub"); time.sleep(6)
ended = {}
for w in top:
    t = a.open(f"{W}/{w}"); time.sleep(1.6); ended[w] = a.url(t)
# A server that sends the tab there
for code in (302, 307):
    t = a.open(f"{W}/redirect?code={code}&to={T('top-redirect-%d' % code)}"); time.sleep(1.5); ended["top-redirect-%d" % code] = a.url(t)
win = subprocess.run(["xdotool", "search", "--onlyvisible", "--name", "WolfLite"], capture_output=True, text=True).stdout.split()
for w in click:
    t = a.open(f"{W}/{w}"); time.sleep(1.5)
    b = "2" if "middle" in w else "1"
    x = (["keydown", "ctrl"] if "ctrl" in w else []) + ["mousemove", "--window", win[-1], "400", "500", "click", b] + (["keyup", "ctrl"] if "ctrl" in w else [])
    subprocess.run(["xdotool", *x]); time.sleep(1.5); ended[w] = a.url(t)
# The toolbar fetches a site's icon, and the site sends that request on. (favicon.ico)
Site.pages.pop("/favicon.ico", None)
got = [r for r in a.seen() if "way=" in r["uri"]]
r = {k: [] for k in [*sub, *top, *click]}
from urllib.parse import urlsplit, parse_qs
for g in got: r.setdefault(parse_qs(urlsplit(g["uri"]).query)["way"][0], []).append(g)
js = {s["way"]: s["r"] for s in said}
names = [k for k in r if k != "js"] + [k for k in js if k not in r]
print(f"== registered as [{reg}], gate [{gate or 'on'}]")
for k in names:
    g = r.get(k, [])
    what = "; ".join(f"{x['method']} {x['status']} shown={x['shown'] if x['shown'] is None else x['shown'][:45]} body={x['body_len']} " + str({h: v for h, v in x['headers'].items() if h not in ('user-agent', 'accept', 'accept-language', 'accept-encoding')}) for x in g) or "never got here"
    print(f"{k:22} {what}" + (f"   [page: {js[k][:70]}]" if k in js else "") + (f"   [tab ends at {ended[k]}]" if k in ended else ""))
ok = [k for k in names if any(x["status"] == 200 and "/api/" in x["uri"] for x in r.get(k, []))]
print("OWN PAGES SHOWN:", [t["url"] for t in a.tabs() if t["url"].startswith(OWN) and "way=" in t["url"]] or "none")
print("REACHED A ROUTE THAT CHANGES SOMETHING:", ok or "none")
print("alive:", a.p.poll() is None, "| messages:", a.messages()[-1500:])
a.stop()
