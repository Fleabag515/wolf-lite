// Added by WolfLite to every add-on, before the add-on's own scripts in its background
// and on its pages. The engine is not a full browser with one window and a tab strip:
// every WolfLite tab is a window of its own to it. And Firefox has a few functions it
// lacks. This makes up for what add-ons trip over most.
(() => {
  "use strict";
  const api = globalThis.browser;
  if (!api || !api.runtime || globalThis.__wlShim) return;
  Object.defineProperty(globalThis, "__wlShim", { value: true });
  const put = (o, k, v) => { try { Object.defineProperty(o, k, { value: v, configurable: true, enumerable: true, writable: true }); } catch (e) {} };
  // Replaces a function in browser.* and chrome.* (often one and the same). It answers
  // with a promise or, if the last argument is a function, by calling that.
  const replace = (part, name, make) => {
    const native = api[part] && api[part][name];
    if (typeof native !== "function") return;
    const fn = make(native.bind(api[part]));
    const both = (...a) => {
      const cb = typeof a[a.length - 1] === "function" ? a.pop() : null, p = fn(...a);
      return cb ? void p.then((r) => cb(r), () => cb()) : p;
    };
    for (const root of new Set([api[part], globalThis.chrome && globalThis.chrome[part]])) if (root) put(root, name, both);
  };

  // "The tab in front" is the page you are looking at. To the engine it is whatever was
  // clicked last, which can be this add-on's own little window or WolfLite's toolbar. And
  // it calls every WolfLite tab a pop-up window, not a normal one.
  const own = api.runtime.getURL(""), toolbar = /^http:\/\/127\.0\.0\.1(:\d+)?\/chrome$/, wolflite = /^http:\/\/127\.0\.0\.1(:\d+)?\/(chrome|start|history|settings|about|bookmarks|import|addons)([?#]|$)/;
  const inFront = async (query, q) => {
    const { currentWindow, lastFocusedWindow, windowId, ...rest } = q;
    const tabs = (await query({ ...rest, active: true })).filter((t) => !wolflite.test(t.url || "") && !(t.url || "").startsWith(own));
    return tabs.sort((a, b) => (b.lastAccessed || 0) - (a.lastAccessed || 0)).slice(0, 1);
  };
  replace("tabs", "query", (native) => async (q) => {
    const { windowType, ...rest } = q || {};
    if (rest.active && (rest.currentWindow || rest.lastFocusedWindow || rest.windowId === -2)) return inFront(native, rest);
    return (await native(rest)).filter((t) => !toolbar.test(t.url || ""));
  });
  const normal = (w) => (w && w.type === "popup" ? { ...w, type: "normal" } : w);
  replace("windows", "getAll", (native) => async () => (await native({ populate: true })).filter((w) => !(w.tabs || []).some((t) => toolbar.test(t.url || ""))).map(normal));
  for (const name of ["get", "getCurrent", "getLastFocused"]) replace("windows", name, (native) => async (...a) => normal(await native(...a)));
  // WolfLite opens new tabs itself, so the engine has no tab to answer with.
  const opened = (url) => ({ id: -1, index: 0, windowId: -1, active: true, highlighted: true, pinned: false, incognito: false, status: "loading", url });
  replace("tabs", "create", (native) => async (o) => (await native({ ...(o && o.url ? { url: o.url } : {}) })) || opened(o && o.url));
  // A window of its own would be bare: no address bar, no ad blocking. Open a tab.
  replace("windows", "create", () => async (o) => {
    const urls = [].concat((o && o.url) || []), tabs = [];
    for (const url of urls) tabs.push(await api.tabs.create({ url }));
    return { id: -1, focused: true, incognito: false, type: "normal", state: "normal", tabs };
  });

  // A match pattern ("*://*.example.com/*") as a regular expression.
  const pattern = (p) => {
    if (p === "<all_urls>") return /^(https?|file|ftp):/;
    const m = /^(\*|https?|file|ftp):\/\/(\*|\*\.[^/*]+|[^/*]*)(\/.*)$/.exec(p);
    if (!m) return /^$/;
    const esc = (t) => t.replace(/[.+?^${}()|[\]\\]/g, "\\$&");
    const host = m[2] === "*" ? "[^/]*" : m[2].startsWith("*.") ? "([^/]+\\.)?" + esc(m[2].slice(2)) : esc(m[2]);
    return new RegExp("^" + (m[1] === "*" ? "https?" : m[1]) + "://" + host + "(:\\d+)?" + esc(m[3]).replace(/\*/g, ".*") + "$");
  };

  // Things the engine is stricter about than Firefox: an address filter that is there but
  // undefined, and places for a menu entry that don't exist here.
  for (const part of ["webNavigation", "webRequest"]) {
    for (const root of new Set([api[part], globalThis.chrome && globalThis.chrome[part]])) {
      for (const ev of root ? Object.keys(root).filter((k) => /^on[A-Z]/.test(k)).map((k) => root[k]) : []) {
        if (!ev || typeof ev.addListener !== "function") continue;
        const add = ev.addListener.bind(ev);
        put(ev, "addListener", (...a) => { while (a.length > 1 && a[a.length - 1] === undefined) a.pop(); return add(...a); });
      }
    }
  }
  const places = new Set(["all", "page", "frame", "selection", "link", "editable", "image", "video", "audio", "launcher", "browser_action", "page_action", "action"]);
  for (const menus of new Set([api.contextMenus, globalThis.chrome && globalThis.chrome.contextMenus])) {
    if (!menus) continue;
    const create = menus.create.bind(menus);
    put(menus, "create", (o, cb) => {
      const { icons, viewTypes, command, ...item } = o || {};
      if (item.contexts) {
        item.contexts = [].concat(item.contexts).filter((c) => places.has(c));
        if (!item.contexts.length) return item.id;   // only for places WolfLite doesn't have
      }
      return cb ? create(item, cb) : create(item);
    });
  }

  // An add-on WolfLite changed or updated is given to the engine again, which calls that
  // installing. To the add-on it is an update: no welcome page, and nothing is set up anew.
  const before = null;   // [its id, its version then], filled in for one you already had
  const installed = api.runtime.onInstalled;
  if (before && before[0] === api.runtime.id && installed) {
    const add = installed.addListener.bind(installed), drop = installed.removeListener.bind(installed), known = new Map();
    const both = new Set([installed, globalThis.chrome && globalThis.chrome.runtime && globalThis.chrome.runtime.onInstalled]);
    for (const ev of both) if (ev) {
      put(ev, "addListener", (f) => {
        const g = (d) => f(d && d.reason === "install" ? { ...d, reason: "update", previousVersion: before[1] } : d);
        known.set(f, g);
        add(g);
      });
      put(ev, "removeListener", (f) => drop(known.get(f) || f));
    }
  }

  // Firefox's own functions.
  if (!api.runtime.getBrowserInfo) put(api.runtime, "getBrowserInfo", async () => ({ name: "Firefox", vendor: "Mozilla", version: "140.0", buildID: "20250101000000" }));
  if (api.contextMenus && !api.menus) put(api, "menus", api.contextMenus);

  // Scripts for pages opened from now on. Firefox has this for add-ons in the older format
  // too, under two names; here a page is watched for and the scripts are put in it.
  if (!api.tabs || !api.tabs.executeScript) return;
  const rules = new Map();
  const file = (f) => (f.startsWith("/") ? f : "/" + f);
  // In the page's own world: through a <script> in the page.
  const asPage = (code) => `(()=>{const s=document.createElement("script");s.textContent=${JSON.stringify(code)};(document.head||document.documentElement).append(s);s.remove()})()`;
  const put1 = async (tabId, frame, { css = [], js = [], runAt, main }) => {
    const o = { ...frame, matchAboutBlank: true, runAt: runAt || "document_idle" };
    for (const c of css) await api.tabs.insertCSS(tabId, { ...o, runAt: "document_start", ...c }).catch(() => {});
    const out = [];
    for (const j of js) {
      const code = !main ? null : j.code !== undefined ? j.code : await (await fetch(api.runtime.getURL(j.file))).text();
      out.push(await api.tabs.executeScript(tabId, { ...o, ...(main ? { code: asPage(code) } : j) }));
    }
    return out;
  };
  const seen = (d) => {
    for (const r of rules.values()) {
      if (d.frameId && !r.allFrames) continue;
      if (r.yes.some((p) => p.test(d.url)) && !r.no.some((p) => p.test(d.url))) put1(d.tabId, { frameId: d.frameId || 0 }, r).catch(() => {});
    }
  };
  let watching = false;
  const rule = (id, o, css, js) => {
    rules.set(id, { css, js, runAt: o.runAt, allFrames: !!o.allFrames, main: o.world === "MAIN", yes: (o.matches || []).map(pattern), no: (o.excludeMatches || []).map(pattern), o });
    if (watching) return;
    watching = true;
    if (api.webNavigation) api.webNavigation.onCommitted.addListener(seen);
    else api.tabs.onUpdated.addListener((tabId, c, t) => { if (c.status === "loading") seen({ tabId, frameId: 0, url: c.url || t.url || "" }); });
  };
  if (!api.contentScripts) {
    let n = 0;
    put(api, "contentScripts", { register: async (o) => {
      const id = "contentScripts" + ++n;
      rule(id, o, o.css || [], o.js || []);
      return { unregister: async () => void rules.delete(id) };
    } });
  }
  if (!api.scripting) {
    const files = (l) => (l || []).map((f) => ({ file: file(f) }));
    const targets = (t) => (t.frameIds ? t.frameIds.map((frameId) => ({ frameId })) : [{ allFrames: !!t.allFrames }]);
    const mine = (f) => [...rules].filter(([id, r]) => r.scripting && (!f || !f.ids || f.ids.includes(id)));
    const add = (l) => l.forEach((o) => { rule(o.id, o, files(o.css), files(o.js)); rules.get(o.id).scripting = true; });
    const scripting = {
      ExecutionWorld: { ISOLATED: "ISOLATED", MAIN: "MAIN" },
      executeScript: async ({ target, func, args, files: f, world, injectImmediately }) => {
        const js = func ? [{ code: `(${func})(...${JSON.stringify(args || [])})` }] : files(f), all = [];
        for (const t of targets(target)) {
          const r = await put1(target.tabId, t, { js, main: world === "MAIN", runAt: injectImmediately ? "document_start" : undefined });
          (r[r.length - 1] || []).forEach((result, i) => all.push({ frameId: t.frameId || i, result }));
        }
        return all;
      },
      insertCSS: async ({ target, css, files: f, origin }) => {
        for (const t of targets(target)) for (const c of css ? [{ code: css }] : files(f)) await api.tabs.insertCSS(target.tabId, { ...t, ...c, matchAboutBlank: true, cssOrigin: origin === "USER" ? "user" : "author" });
      },
      removeCSS: async ({ target, css, files: f }) => {
        if (api.tabs.removeCSS) for (const t of targets(target)) for (const c of css ? [{ code: css }] : files(f)) await api.tabs.removeCSS(target.tabId, { ...t, ...c });
      },
      registerContentScripts: async (l) => add(l),
      updateContentScripts: async (l) => add(l.map((o) => ({ ...(rules.get(o.id) || {}).o, ...o }))),
      unregisterContentScripts: async (f) => mine(f).forEach(([id]) => rules.delete(id)),
      getRegisteredContentScripts: async (f) => mine(f).map(([, r]) => r.o),
    };
    put(api, "scripting", scripting);
    if (globalThis.chrome && !globalThis.chrome.scripting) put(globalThis.chrome, "scripting", scripting);
  }
})();
