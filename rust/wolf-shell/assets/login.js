// Login forms in web pages: finds the fields, fills them in, and notices a login that you send.
//
// The shell runs this (passwords.rs) in a script world of its own. The page's scripts can't see
// or change anything here, but the page's elements are theirs: an element with the name of
// something (<input name="action">) stands in its way, and so the getters of the web engine
// itself are used. Nothing is filled unless the shell was told to by a click in the toolbar.
(() => {
  // (A page's element with this id would be found under the same name.)
  const there = Object.getOwnPropertyDescriptor(globalThis, "wlLogin");
  if (there && !there.configurable) return;

  const getter = (of, name) => { const g = Object.getOwnPropertyDescriptor(of.prototype, name).get; return (e) => g.call(e); };
  const actionOf = getter(HTMLFormElement, "action"), elementsOf = getter(HTMLFormElement, "elements");
  const activeOf = getter(Document, "activeElement"), rootOf = getter(Document, "documentElement");
  const setValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set;
  const all = (root, what) => [...(root instanceof Document || root.nodeType === 9 ? Document : DocumentFragment).prototype.querySelectorAll.call(root, what)];

  // Who the page is. A page that its server put in a sandbox (somebody's upload, on the site's own
  // host) has the address of the site, but isn't the site: then these two differ.
  const origin = (w = window) => w.origin === w.location.origin ? w.origin : "null";

  // The page, and the frames in it that are of the same origin. Others are left alone.
  function docs(from = window, out = []) {
    const doc = from.document;
    out.push(doc);
    for (const f of all(doc, "iframe, frame")) {
      try {
        const w = f.contentWindow;
        if (out.length < 30 && origin(w) === location.origin && w.document && visible(f)) docs(w, out);
      } catch {}
    }
    return out;
  }

  // Inputs in the order of the page, also those in open shadow trees.
  function inputs(root, out = [], deep = 0) {
    for (const e of all(root, "*")) {
      if (e.localName === "input") out.push(e);
      else if (deep < 8 && e.shadowRoot) inputs(e.shadowRoot, out, deep + 1);
    }
    return out;
  }

  // Can a person see it? Fields that are there but hidden are how pages take what you didn't
  // mean to give.
  function visible(el) {
    const win = el.ownerDocument.defaultView;
    if (!win || !el.isConnected) return false;
    const r = el.getBoundingClientRect();
    if (r.width < 8 || r.height < 6) return false;
    if (r.right + win.scrollX <= 0 || r.bottom + win.scrollY <= 0 || r.left >= win.innerWidth) return false;
    let clear = 1;
    for (let e = el; e; e = e.assignedSlot || e.parentElement || (e.getRootNode() instanceof ShadowRoot ? e.getRootNode().host : null)) {
      const s = win.getComputedStyle(e);
      if (s.display === "none" || (e === el && s.visibility !== "visible")) return false;
      clear *= +s.opacity;
      if (clear < 0.1 || /opacity\(0(\.0\d*)?%?\)/.test(s.filter)) return false;
      if (/^(inset\((50|[6-9]\d|100)%|circle\(0|polygon\(0(px|%)? 0(px|%)?(, 0(px|%)? 0(px|%)?)+\))/.test(s.clipPath) || /^rect\((0|1)px, (0|1)px, (0|1)px, (0|1)px\)/.test(s.clip)) return false;
      if (e !== el && /hidden|clip/.test(s.overflow)) {
        const o = e.getBoundingClientRect();
        if (o.width < 8 || o.height < 6 || r.right <= o.left || r.left >= o.right || r.bottom <= o.top || r.top >= o.bottom) return false;
      }
    }
    return true;
  }

  const hints = (e) => (e.getAttribute("autocomplete") || "").toLowerCase().split(/\s+/);
  const has = (e, ...what) => what.some((w) => hints(e).includes(w));
  const words = (e) => [e.name, e.id, e.getAttribute("placeholder"), e.getAttribute("aria-label")].join(" ");
  const isText = (e) => /^(text|email|tel)$/.test(e.type) && !has(e, "one-time-code") && !/search|query|captcha|\botp\b/i.test(words(e));
  const isName = (e) => isText(e) && (has(e, "username", "email", "webauthn") || e.type === "email" || /user|login|log-in|mail|account|identifier|phone/i.test(words(e)));

  // The fields of a login in one document: `user`, `pass` (for a password you have) and `fresh`
  // (for a new one).
  function find(doc) {
    const fields = inputs(doc).filter((e) => !e.disabled && !e.readOnly && (e.type === "password" || isText(e)) && visible(e));
    let passes = fields.filter((e) => e.type === "password" && !has(e, "one-time-code"));
    // (With several forms: the one you are in.)
    let at = activeOf(doc);
    while (at && at.shadowRoot && at.shadowRoot.activeElement) at = at.shadowRoot.activeElement;
    const mine = passes.filter((e) => e.form && at && e.form === at.form);
    if (mine.length) passes = mine;
    else if (passes.length) passes = passes.filter((e) => e.form === passes[0].form);
    const isNew = (e) => has(e, "new-password"), now = passes.filter((e) => has(e, "current-password"));
    let fresh = passes.filter(isNew);
    if (!fresh.length && passes.length > 1) fresh = passes.filter((e) => !now.includes(e)).slice(now.length || passes.length < 3 ? 0 : 1);
    const pass = now[0] || passes.find((e) => !isNew(e)) || passes[0] || null;
    let names = fields.filter(isText);
    if (pass) {
      const before = names.filter((e) => e.form === pass.form && pass.compareDocumentPosition(e) & Node.DOCUMENT_POSITION_PRECEDING);
      const near = before.length ? before : names.filter((e) => e.form === pass.form);
      names = [...near.filter((e) => has(e, "username")), ...near.filter((e) => has(e, "email", "webauthn")), ...near.filter(isName).reverse(), ...near.reverse()];
    } else {
      names = names.filter(isName);
      if (names.includes(at)) names = [at];
    }
    return { doc, user: names[0] || null, pass, fresh };
  }

  function found() {
    const each = docs().map(find);
    return each.find((f) => f.pass && activeOf(document) && f.doc !== document && activeOf(document).contentDocument === f.doc) || each.find((f) => f.pass) || each.find((f) => f.user) || null;
  }

  // Where the form sends it, as far as it says so: other origins than the page's own. (One that
  // a script sends can't be known.)
  function targets(f) {
    const form = (f.pass || f.fresh[0] || f.user).form, out = new Set();
    if (!form) return [];
    const to = (address) => {
      let u;
      try { u = new URL(address, form.ownerDocument.baseURI); } catch { return; }
      if (u.protocol === "javascript:" || u.origin === location.origin) return;
      out.add(/^https?:$/.test(u.protocol) ? u.origin : u.protocol);
    };
    to(actionOf(form));
    for (const b of elementsOf(form)) if (/^(submit|image)$/.test(b.type) && b.hasAttribute("formaction")) to(b.formAction);
    return [...out];
  }

  function put(e, text) {
    e.focus({ preventScroll: true });
    setValue.call(e, text);
    const { InputEvent, Event } = e.ownerDocument.defaultView;
    e.dispatchEvent(new InputEvent("input", { bubbles: true, composed: true, inputType: "insertReplacementText" }));
    e.dispatchEvent(new Event("change", { bubbles: true }));
  }

  let mark = "";
  const api = {
    // What is there? `as` is asked for again when filling: another page in this place, even one
    // of the same site, doesn't know it.
    look(as) {
      const f = found();
      mark = as;
      return { origin: origin(), user: !!(f && f.user), pass: !!(f && f.pass), fresh: f ? f.fresh.length : 0, targets: f ? targets(f) : [] };
    },
    // `kind`: "login", or "new" for a password that is made up just now.
    fill(as, site, allowed, kind, user, password) {
      if (!as || as !== mark || origin() !== site || document.visibilityState !== "visible") return "moved";
      mark = "";
      const f = found();
      if (!f || (kind === "new" && !f.fresh.length && !f.pass)) return "none";
      if (targets(f).some((t) => !allowed.includes(t))) return "target";
      const what = kind === "new" ? (f.fresh.length ? f.fresh : [f.pass]).map((e) => [e, password]) : [[f.user, user], [f.pass, password]].filter(([e, text]) => e && text);
      if (!what.length) return "none";
      for (const [e] of what) {
        const r = e.getBoundingClientRect(), w = e.ownerDocument.defaultView;
        if (r.top < 0 || r.bottom > w.innerHeight) e.scrollIntoView({ block: "center", behavior: "instant" });
        if (!visible(e)) return "none";
      }
      // (Setting one runs the page's scripts, which may change the others.)
      for (const [e, text] of what) {
        if (e.type === "password" ? !visible(e) : text === password) continue;
        put(e, text);
      }
      return f.pass || kind === "new" ? "done" : "name";
    },
    // Tells the shell of a login that was sent, and when the page has moved on from it.
    watch(send) {
      let last = "", timer = 0;
      const say = (what) => send(JSON.stringify({ origin: origin(), ...what }));
      const open = () => docs().some((d) => find(d).pass);
      const note = (doc) => {
        const f = find(doc);
        if (!f.pass) {
          if (f.user && f.user.value) say({ w: "name", user: last = f.user.value });
          return;
        }
        const pass = (f.fresh.find((e) => e.value) || f.pass), user = f.user && f.user.value || last;
        if (!pass.value) return;
        say({ w: "tried", user, password: pass.value });
        clearInterval(timer);
        let n = 0, gone = 0;
        // (A button that shows the password turns the field into another one: it is still there.)
        timer = setInterval(() => {
          gone = !visible(pass) && !open() ? gone + 1 : 0;
          if (gone > 1) say({ w: "gone" });
          if (gone > 1 || ++n > 150) clearInterval(timer);
        }, 400);
      };
      const button = (e) => e.composedPath().find((x) => x.nodeType === 1 && (x.localName === "button" || x.localName === "a" || (x.localName === "input" && /^(submit|button|image)$/.test(x.type)) || x.getAttribute("role") === "button"));
      const heard = new WeakSet();
      const listen = (win) => {
        const doc = win.document;
        if (heard.has(doc)) return;
        heard.add(doc);
        win.addEventListener("submit", (e) => { if (e.isTrusted) note(doc); }, true);
        win.addEventListener("click", (e) => { if (e.isTrusted && button(e)) note(doc); }, true);
        win.addEventListener("keydown", (e) => { if (e.isTrusted && e.key === "Enter" && !e.isComposing && e.composedPath()[0].localName === "input") note(doc); }, true);
      };
      listen(window);
      // (The keyboard went into a frame: it may have the login.)
      window.addEventListener("blur", () => { for (const d of docs()) if (d !== document) listen(d.defaultView); });
      const here = () => setTimeout(() => say({ w: "here", pass: open() }), 700);
      if (document.readyState === "complete") here(); else window.addEventListener("load", here, { once: true });
      window.addEventListener("pageshow", (e) => { if (e.persisted) here(); });
    },
  };
  Object.defineProperty(globalThis, "wlLogin", { value: Object.freeze(api) });
})();
