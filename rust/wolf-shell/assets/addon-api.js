// Linux: what add-ons get as browser.* and chrome.*. WolfLite runs them itself there
// (addons_linux.rs), and this is the half of that in the page's process. It runs in three places,
// each time before any other script:
//   "content": in a script world of the add-on's own in a website. The website can't get at it.
//   "page":    in the add-on's own pages, in the world of their scripts.
//   "relay":   in the same pages, in a world that has the line to WolfLite, for "page".
// Nothing here decides what an add-on may do. WolfLite does, by where a message comes from.
((I) => {
  "use strict";
  const W = globalThis, { parse, stringify } = JSON, say = (name, detail) => W.dispatchEvent(new CustomEvent(name, { detail }));

  if (I.role === "relay") {
    const line = W.webkit.messageHandlers[I.line];
    W.addEventListener("wlAddonAsk", (e) => {
      e.stopImmediatePropagation();
      const { n, t } = parse(e.detail);
      line.postMessage(t).then((r) => say("wlAddonSay", stringify({ n, r })), () => say("wlAddonSay", stringify({ n, r: null })));
    }, true);
    // (Which of the two worlds has its script run first differs from page to page.)
    W.addEventListener("wlAddonHey", (e) => { e.stopImmediatePropagation(); say("wlAddonUp"); }, true);
    say("wlAddonUp");
    return;
  }

  // Other browsers have this, and add-ons put work off with it. (Only for them: a website goes on
  // without, as its own world is another one.)
  if (!W.requestIdleCallback) {
    const idle = (f) => { const end = performance.now() + 10; f({ didTimeout: false, timeRemaining: () => Math.max(0, end - performance.now()) }); };
    W.requestIdleCallback = (f) => setTimeout(idle, 1, f);
    W.cancelIdleCallback = (n) => clearTimeout(n);
  }

  // ---- the line to WolfLite: text there, and text back
  let post;
  if (I.role === "content") {
    const line = W.webkit.messageHandlers[I.line];
    post = (t) => line.postMessage(t);
  } else {
    const open = new Map();
    let n = 0, early = [];
    W.addEventListener("wlAddonUp", (e) => {
      e.stopImmediatePropagation();
      const all = early || [];
      early = null;
      for (const t of all) say("wlAddonAsk", t);
    }, true);
    say("wlAddonHey");
    W.addEventListener("wlAddonSay", (e) => {
      e.stopImmediatePropagation();
      const { n, r } = parse(e.detail), f = open.get(n);
      open.delete(n);
      if (f) f(r);
    }, true);
    post = (t) => new Promise((f) => { open.set(++n, f); const ask = stringify({ n, t }); if (early) early.push(ask); else say("wlAddonAsk", ask); });
  }
  const send = async (o) => { const r = await post(stringify(o)); return r ? parse(r) : { gone: true }; };

  // Where this frame is among the others: [1, 0] is the first one in the second one.
  const place = () => {
    const p = [];
    for (let w = W; w !== w.parent; w = w.parent) {
      const all = w.parent;
      let i = 0;
      while (i < all.length && all[i] !== w) i++;
      p.unshift(i);
    }
    return p;
  };
  const from = location.ancestorOrigins;
  const hello = () => send({ t: "hello", href: location.href, place: place(), top: from && from.length ? from[from.length - 1] : "" });
  let me = null, ready, polling = 0;
  const GONE = "Extension context invalidated.";
  const tell = async (o) => {
    const c = await ready;
    if (c.gone) throw new Error(GONE);
    return send({ ...o, c: c.c, href: location.href, place: place() });
  };
  const call = async (m, ...a) => {
    const r = await tell({ t: "call", m, a });
    if (r.gone) throw new Error(GONE);
    if (r.e !== undefined) throw new Error(r.e);
    return r.v;
  };

  // ---- events
  const events = new Map();
  // `fits(more, args)`: what else was given to addListener lets this one through.
  const event = (name, fits) => {
    const fs = new Map();
    const ev = {
      addListener(f, ...more) {
        if (typeof f !== "function") throw new TypeError("a listener has to be a function");
        if (!fs.size) tell({ t: "on", ev: name, on: true }).catch(() => {});
        fs.set(f, more);
      },
      removeListener(f) { if (fs.delete(f) && !fs.size) tell({ t: "on", ev: name, on: false }).catch(() => {}); },
      hasListener: (f) => fs.has(f),
      hasListeners: () => fs.size > 0,
    };
    events.set(name, { fs, fits });
    return ev;
  };
  const fire = (fs, args, fits) => {
    for (const [f, more] of [...fs]) {
      if (fits && !fits(more, args)) continue;
      try { f(...args); } catch (e) { W.reportError ? W.reportError(e) : console.error(e); }
    }
  };
  const localEvent = () => {
    const fs = new Map();
    return { fs, ev: { addListener: (f) => void fs.set(f, []), removeListener: (f) => void fs.delete(f), hasListener: (f) => fs.has(f), hasListeners: () => fs.size > 0 } };
  };

  // ---- ports
  const ports = new Map();
  const portEnd = (id, name, sender) => {
    const message = localEvent(), gone = localEvent();
    let open = true;
    const port = {
      name, onMessage: message.ev, onDisconnect: gone.ev, error: null, ...(sender ? { sender } : {}),
      postMessage(m) {
        if (!open) throw new Error("Attempt to postMessage on disconnected port");
        const text = stringify(m === undefined ? null : m);
        ports.get(id).made.then(() => tell({ t: "port", p: id, m: text })).catch(() => {});
      },
      disconnect() {
        if (!open) return;
        open = false;
        const { made } = ports.get(id);
        ports.delete(id);
        made.then(() => tell({ t: "portgone", p: id })).catch(() => {});
      },
    };
    const end = {
      made: Promise.resolve(), port,
      got: (m) => fire(message.fs, [m, port]),
      gone: (why) => { if (!open) return; open = false; ports.delete(id); if (why) { port.error = { message: why }; lastError = port.error; } fire(gone.fs, [port]); lastError = null; },
    };
    ports.set(id, end);
    return end;
  };
  const connect = (method, to, o) => {
    const id = Array.from(crypto.getRandomValues(new Uint32Array(4)), (x) => x.toString(16)).join("-"), name = (o && o.name) || "", end = portEnd(id, name);
    end.made = call(method, id, name, to, (o && o.frameId) ?? null).then(() => {}, (e) => end.gone(e.message));
    return end.port;
  };

  // ---- what WolfLite says
  const answer = (id, k, v) => tell({ t: "answer", id, k, v }).catch(() => {});
  const message = ({ id, msg, sender, ext }) => {
    let done = false, later = false;
    const reply = (k, v) => { if (!done) { done = true; answer(id, k, v); } };
    for (const [f] of [...events.get(ext ? "runtime.onMessageExternal" : "runtime.onMessage").fs]) {
      let r;
      try { r = f(msg, sender, (v) => reply("value", v)); } catch (e) { console.error(e); continue; }
      if (r === true) later = true;
      else if (r && typeof r.then === "function") { later = true; r.then((v) => reply("value", v), (e) => reply("error", String((e && e.message) || e))); }
    }
    if (!done && !later) reply("none");
  };
  const style = new Map();
  const heard = async (q) => {
    switch (q.t) {
      case "event": { const e = events.get(q.ev); if (e) fire(e.fs, q.a, e.fits); break; }
      case "msg": message(q); break;
      case "connect": {
        const { fs } = events.get(q.ext ? "runtime.onConnectExternal" : "runtime.onConnect");
        if (!fs.size) { tell({ t: "portgone", p: q.p }).catch(() => {}); break; }
        fire(fs, [portEnd(q.p, q.name, q.sender).port]);
        break;
      }
      case "port": { const p = ports.get(q.p); if (p) p.got(parse(q.m)); break; }
      case "gone": { const p = ports.get(q.p); if (p) p.gone(q.e); break; }
      // (a world of its own isn't bound by what the website says about eval)
      case "exec": {
        try { answer(q.id, "value", (await (0, eval)(q.code)) ?? null); } catch (e) { answer(q.id, "error", String((e && e.message) || e)); }
        break;
      }
      case "main": {
        const s = document.createElement("script");
        s.textContent = q.code;
        (document.head || document.documentElement).append(s);
        s.remove();
        answer(q.id, "value", null);
        break;
      }
      case "css": {
        const s = new CSSStyleSheet();
        s.replaceSync(q.code);
        style.set(q.key, s);
        document.adoptedStyleSheets = [...document.adoptedStyleSheets, s];
        answer(q.id, "value", null);
        break;
      }
      case "uncss": {
        const s = style.get(q.key);
        style.delete(q.key);
        document.adoptedStyleSheets = document.adoptedStyleSheets.filter((x) => x !== s);
        answer(q.id, "value", null);
        break;
      }
    }
  };
  // One question is always open, and WolfLite answers it when there is something.
  const poll = async (round) => {
    while (round === polling) {
      const r = await send({ t: "poll", c: me.c });
      if (round !== polling) return;
      if (r.gone) { for (const p of [...ports.values()]) p.gone(GONE); return; }
      for (const q of r.q) heard(q).catch((e) => console.error(e));
    }
  };
  const begin = () => {
    const round = ++polling;
    ready = hello().then((c) => { me = c; if (!c.gone) poll(round); return c; });
  };
  begin();
  // A page that is left may be kept, to go back to. It isn't there meanwhile.
  W.addEventListener("pagehide", () => { polling++; if (me && !me.gone) send({ t: "bye", c: me.c }); for (const p of [...ports.values()]) p.gone(); });
  W.addEventListener("pageshow", (e) => {
    if (!e.persisted) return;
    begin();
    for (const [name, { fs }] of events) if (fs.size) tell({ t: "on", ev: name, on: true }).catch(() => {});
  });

  // ---- what an add-on sees. Each function answers with a promise or, if it is given one last,
  // by calling a function.
  let lastError = null;
  const both = (f) => (...a) => {
    const cb = typeof a[a.length - 1] === "function" ? a.pop() : null;
    while (a.length && a[a.length - 1] === undefined) a.pop();
    const p = (async () => f(...a))();
    if (!cb) return p;
    p.then((r) => cb(r), (e) => { lastError = { message: e.message }; try { cb(); } finally { lastError = null; } });
  };
  const asks = (part, ...names) => Object.fromEntries(names.map((n) => [n, both((...a) => call(part + "." + n, ...a))]));

  const text = (name, subs) => {
    if (name === "@@extension_id") return I.id;
    if (name === "@@ui_locale") return I.lang.replace("-", "_");
    const m = I.messages[String(name).toLowerCase()];
    if (!m) return "";
    const s = [].concat(subs === undefined ? [] : subs).map(String), nth = (t) => t.replace(/\$(\d)/g, (_, d) => s[d - 1] ?? "");
    const named = Object.fromEntries(Object.entries(m.placeholders || {}).map(([k, v]) => [k.toLowerCase(), nth(v.content || "")]));
    return nth(m.message.replace(/\$([A-Za-z0-9_@]+)\$/g, (all, k) => named[k.toLowerCase()] ?? all)).replace(/\$\$/g, "$");
  };

  const area = (name) => ({
    get: both(async (keys) => {
      const names = keys === undefined || keys === null ? null : typeof keys === "string" ? [keys] : Array.isArray(keys) ? keys : Object.keys(keys);
      const got = await call("storage.get", name, names);
      return keys && typeof keys === "object" && !Array.isArray(keys) ? { ...keys, ...got } : got;
    }),
    // (what has no value there, such as undefined, isn't kept)
    set: both(async (o) => call("storage.set", name, o)),
    remove: both(async (k) => call("storage.remove", name, [].concat(k))),
    clear: both(async () => call("storage.clear", name)),
    getBytesInUse: both(async (k) => call("storage.size", name, k === undefined || k === null ? null : [].concat(k))),
    onChanged: event("storage." + name + ".onChanged"),
  });
  const getURL = (p) => I.base + String(p).replace(/^\/?/, "/");
  const manifest = stringify(I.manifest);
  // sendMessage([id of an add-on,] message[, options])
  const sendMessage = both((...a) => {
    const other = a.length > 1 && typeof a[0] === "string" && (a.length > 2 || a[1] === null || typeof a[1] !== "object" || !("includeTlsChannelId" in a[1]));
    if (other && a[0] !== I.id) throw new Error("Could not establish connection. Receiving end does not exist.");
    return call("runtime.sendMessage", a[other ? 1 : 0]);
  });
  const api = {
    runtime: {
      id: I.id,
      getURL,
      getManifest: () => parse(manifest),
      sendMessage,
      connect: (...a) => connect("runtime.connect", null, a.find((x) => x && typeof x === "object")),
      onMessage: event("runtime.onMessage"),
      onConnect: event("runtime.onConnect"),
    },
    i18n: { getMessage: text, getUILanguage: () => I.lang, getAcceptLanguages: both(async () => [...navigator.languages]) },
    storage: { local: area("local"), sync: area("sync"), onChanged: event("storage.onChanged") },
    extension: { getURL, inIncognitoContext: false },
  };
  Object.defineProperty(api.runtime, "lastError", { get: () => lastError, enumerable: true });

  if (I.role === "page") {
    const background = location.href === I.background ? W : null;
    // (by now its scripts have said what they listen for)
    if (background) W.addEventListener("load", () => tell({ t: "ready" }).catch(() => {}));
    const pattern = (p) => {
      if (p === "<all_urls>") return /^(https?|wss?|ftp):/;
      const m = /^(\*|https?|wss?|ftp):\/\/(\*|\*\.[^/*]+|[^/*]+)(\/.*)$/.exec(p);
      if (!m) return /^$/;
      const esc = (t) => t.replace(/[.+?^${}()|[\]\\]/g, "\\$&");
      const host = m[2] === "*" ? "[^/]*" : m[2].startsWith("*.") ? "([^/]+\\.)?" + esc(m[2].slice(2)) : esc(m[2]);
      return new RegExp("^" + (m[1] === "*" ? "(https?|wss?)" : m[1]) + "://" + host + "(:\\d+)?" + esc(m[3]).replace(/\*/g, ".*") + "$");
    };
    const request = ([filter], [d]) => !filter || (!filter.types || filter.types.includes(d.type)) && (!filter.urls || filter.urls.some((p) => pattern(p).test(d.url))) && (filter.tabId === undefined || filter.tabId === d.tabId);
    const all = (part, fits, ...names) => Object.fromEntries(names.map((n) => [n, event(part + "." + n, fits)]));
    Object.assign(api.runtime, {
      ...asks("runtime", "openOptionsPage", "reload", "getPlatformInfo", "getBrowserInfo", "requestUpdateCheck"),
      setUninstallURL: both(async () => {}),
      getBackgroundPage: both(async () => background),
      getContexts: undefined,
      ...all("runtime", null, "onInstalled", "onStartup", "onUpdateAvailable", "onSuspend", "onMessageExternal", "onConnectExternal"),
      connectNative() { throw new Error("WolfLite doesn't let add-ons talk to other programs"); },
      sendNativeMessage: both(async () => { throw new Error("WolfLite doesn't let add-ons talk to other programs"); }),
    });
    delete api.runtime.getContexts;
    Object.assign(api.extension, { getBackgroundPage: () => background, getViews: () => [W], isAllowedIncognitoAccess: both(async () => false), isAllowedFileSchemeAccess: both(async () => false) });
    Object.assign(api.storage, { session: area("session"), managed: { get: both(async () => ({})), onChanged: event("storage.managed.onChanged") } });
    const action = {
      ...asks("action", "setBadgeText", "getBadgeText", "setBadgeBackgroundColor", "setBadgeTextColor", "setTitle", "getTitle", "setPopup", "getPopup", "openPopup", "enable", "disable", "getUserSettings"),
      setIcon: both(async () => {}),
      onClicked: event("action.onClicked"),
    };
    Object.assign(api, {
      action, browserAction: action,
      tabs: {
        TAB_ID_NONE: -1,
        ...asks("tabs", "query", "get", "getCurrent", "create", "update", "remove", "reload"),
        sendMessage: both((tab, msg, o) => call("tabs.sendMessage", tab, msg, (o && o.frameId) ?? null)),
        connect: (tab, o) => connect("tabs.connect", tab, o),
        ...all("tabs", null, "onCreated", "onUpdated", "onRemoved", "onActivated", "onMoved", "onAttached", "onDetached", "onReplaced", "onHighlighted"),
      },
      windows: {
        WINDOW_ID_NONE: -1, WINDOW_ID_CURRENT: -2,
        ...asks("windows", "get", "getAll", "getCurrent", "getLastFocused", "create", "update"),
        ...all("windows", null, "onCreated", "onRemoved", "onFocusChanged"),
      },
      webNavigation: {
        ...asks("webNavigation", "getFrame", "getAllFrames"),
        ...all("webNavigation", null, "onBeforeNavigate", "onCommitted", "onDOMContentLoaded", "onCompleted", "onErrorOccurred", "onHistoryStateUpdated", "onReferenceFragmentUpdated", "onCreatedNavigationTarget"),
      },
      // (only looking on: nothing can be stopped or changed here)
      webRequest: all("webRequest", request, "onBeforeRequest", "onBeforeSendHeaders", "onSendHeaders", "onHeadersReceived", "onResponseStarted", "onBeforeRedirect", "onCompleted", "onErrorOccurred"),
      scripting: {
        ExecutionWorld: { ISOLATED: "ISOLATED", MAIN: "MAIN" },
        executeScript: both(({ target, func, args, files, world }) => call("scripting.executeScript", target, { files, world: world || "ISOLATED", code: func ? `(${func})(...${stringify(args || [])})` : undefined })),
        insertCSS: both(({ target, css, files }) => call("scripting.insertCSS", target, { files, code: css })),
        removeCSS: both(({ target, css, files }) => call("scripting.removeCSS", target, { files, code: css })),
      },
      alarms: {
        create: (...a) => void call("alarms.create", typeof a[0] === "string" ? a[0] : "", a.find((x) => x && typeof x === "object") || {}).catch((e) => console.error(e)),
        ...asks("alarms", "get", "getAll", "clear", "clearAll"),
        onAlarm: event("alarms.onAlarm"),
      },
      permissions: { ...asks("permissions", "contains", "getAll", "request", "remove"), ...all("permissions", null, "onAdded", "onRemoved") },
      commands: { getAll: both(async () => Object.entries(I.manifest.commands || {}).map(([name, c]) => ({ name, description: c.description || "", shortcut: "" }))), onCommand: event("commands.onCommand") },
    });
    // What it didn't ask for in its manifest isn't there, as in other browsers.
    const asked = new Set(I.manifest.permissions || []);
    for (const p of ["alarms", "scripting", "webNavigation", "webRequest", "storage"]) if (!asked.has(p)) delete api[p];
    if (I.manifest.manifest_version === 2) {
      delete api.action;
      const at = (tab, o) => ({ tabId: tab, ...(o.frameId !== undefined ? { frameIds: [o.frameId] } : { allFrames: !!o.allFrames }) });
      const with1 = (f) => both(async (...a) => {
        const o = a.pop(), tab = a.length && a[0] !== undefined && a[0] !== null ? a[0] : ((await call("tabs.query", { active: true, currentWindow: true }))[0] || {}).id;
        return f(at(tab, o), { files: o.file ? [o.file] : undefined, code: o.code, world: "ISOLATED" });
      });
      api.tabs.executeScript = with1(async (t, o) => (await call("scripting.executeScript", t, o)).map((r) => r.result));
      api.tabs.insertCSS = with1((t, o) => call("scripting.insertCSS", t, o));
      api.tabs.removeCSS = with1((t, o) => call("scripting.removeCSS", t, o));
    } else delete api.browserAction;
  }
  for (const name of ["browser", "chrome"]) Object.defineProperty(W, name, { value: api, configurable: true, writable: true, enumerable: true });
})(WHAT);
