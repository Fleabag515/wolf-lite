#!/usr/bin/env python3
"""own.py <wolf-shell> [mode] [shots-folder]: do WolfLite's own pages work from wolf://? (mode: 1, wry or off)"""
import sys, json, os, subprocess, time
from lab import *
mode = sys.argv[2] if len(sys.argv) > 2 else "1"
shots = sys.argv[3] if len(sys.argv) > 3 else None
probe = """
(async () => {
  const W = '%s', out = {page: location.pathname, href: location.href};
  const t = async (n, f) => { try { out[n] = await f(); } catch (e) { out[n] = 'ERROR ' + e; } };
  await t('location.origin', () => location.origin); await t('new URL().origin', () => new URL(location).origin); await t('self.origin', () => self.origin);
  await t('secure', () => isSecureContext); await t('crypto.subtle', () => !!(crypto && crypto.subtle)); await t('clipboard', () => !!navigator.clipboard);
  await t('storage before', () => localStorage.getItem('lab')); await t('storage set', () => { localStorage.setItem('lab', 'kept'); return localStorage.getItem('lab'); });
  await t('session', () => { sessionStorage.setItem('a', 1); return sessionStorage.getItem('a'); }); await t('cookie', () => { document.cookie = 'a=1'; return document.cookie; });
  await t('indexedDB', () => new Promise((y, n) => { const r = indexedDB.open('x'); r.onsuccess = () => y('ok'); r.onerror = () => n(r.error); }));
  const code = (u, o) => fetch(u, o).then(async r => r.status + ' ' + (await r.text()).slice(0, 60));
  await t('get with key', () => code('/api/tabs?n=key')); 
  const xhr = (m, u, b) => new Promise(y => { const x = new XMLHttpRequest(); x.open(m, u); x.onload = () => y(x.status + ' ' + x.responseText.slice(0, 60)); x.onerror = () => y('error'); x.send(b); });
  await t('get without key', () => xhr('GET', '/api/history/clear?n=nokey')); await t('post without key', () => xhr('POST', '/api/settings?n=nokey', '{}'));
  await t('post 200 KB', () => code('/api/youtube/set?n=big', {method: 'POST', body: JSON.stringify({pad: 'x'.repeat(200000), end: 1})}));
  await t('post 2 MB', () => code('/api/youtube/set?n=huge', {method: 'POST', body: 'x'.repeat(2000000)}));
  const img = u => new Promise(y => { const i = new Image(); i.onload = () => y('shown'); i.onerror = () => y('not shown'); i.src = u; });
  await t('own picture', () => img('/wolf-mark.svg')); await t('img to a route', () => img('/api/history/clear?n=ownimg'));
  await t('icon of a site that leads to a route', () => img(W + '/redirect?to=' + encodeURIComponent(location.origin + '/api/history/clear?n=redirected')));
  await t('http icon of a site', () => img(W + '/icon.svg')); await t('http icon, other address', () => img('http://%s/icon.svg'));
  await t('svg use', () => new Promise(y => setTimeout(() => { const u = [...document.querySelectorAll('svg use')].filter(u => u.closest('svg').getBoundingClientRect().width); y(u.length + ' visible, drawn: ' + u.filter(u => u.getBBox().width > 0).length); }, 800)));
  await t('frame of itself', () => new Promise(y => { const f = document.createElement('iframe'); f.src = '/about?framed'; f.onload = () => { let d; try { d = f.contentDocument && f.contentDocument.title; } catch (e) { d = String(e); } y(d || 'empty'); f.remove(); }; document.body.append(f); setTimeout(() => y('no load'), 3000); }));
  await t('bfcache/history', () => history.length);
  fetch(W + '/said', {method: 'POST', mode: 'cors', body: JSON.stringify(out)});
})();
""" % (W, f"{subprocess.run(['hostname', '-I'], capture_output=True, text=True).stdout.split()[0]}:{SITE}")  # (not loopback: may be blocked as mixed content)
Site.pages["/icon.svg"] = '<svg xmlns="http://www.w3.org/2000/svg" width="9" height="9"><rect width="9" height="9"/></svg>'
env = {"WOLFLITE_SCHEME": "" if mode == "off" else mode}
a = App(env, probe=probe); base = OWN if mode != "off" else f"http://127.0.0.1:{PORT}"
time.sleep(4)
for p in ["history", "settings", "about", "import", "bookmarks", "addons", "start?again"]:
    a.open(f"{base}/{p}"); time.sleep(3.5)
    if shots: subprocess.run(["import", "-window", "root", f"{shots}/{mode}-{p.split('?')[0]}.png"])
seen = {}
for s in said:
    p = s.pop("page"); s.pop("href"); seen.setdefault(p, []).append(s)
first = True
for p, l in seen.items():
    print("--", p, f"({len(l)})"); 
    for k, v in l[-1].items():
        if first or k in ("svg use", "location.origin", "get without key", "storage before") or "ERROR" in str(v): print(f"   {k:40} {v}")
    first = False
print("-- what the handler got")
kinds = {}
for r in a.seen():
    p = r["uri"].split("localhost")[1]; h = {k: v for k, v in r["headers"].items() if k not in ("user-agent", "accept", "accept-language", "accept-encoding")}
    kinds.setdefault((r["method"], p.split("?")[0] + ("?n=" + p.split("n=")[1].split("&")[0] if "n=" in p and "?n" in p else ""), r["status"], json.dumps(h), r["body_len"], (r["shown"] or "").split("?")[0]), []).append(r["ms"])
for k, v in sorted(kinds.items(), key=lambda x: x[0][1]): print("  ", k, f"x{len(v)}")
print("tabs:", [(t["title"], t["url"]) for t in a.tabs()]); print("alive:", a.p.poll() is None, a.messages()[-1500:])
a.stop()
