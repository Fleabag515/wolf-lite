// Added by WolfLite to a Firefox add-on whose background loads parts of itself while it
// runs. In Firefox the background is a page and puts a <script> in it for each part. Here it
// is a worker: it has no page, and may only load what it already loaded when it was installed.
((parts) => {
  "use strict";
  const load = (src) => importScripts(new URL(src, self.location.href).href);
  // These files only hand over functions; nothing in them runs yet.
  self.addEventListener("install", () => { for (const p of parts) try { load(p); } catch (e) {} });
  const element = () => ({ setAttribute(k, v) { this[k] = v; }, getAttribute(k) { return this[k] ?? null; }, removeAttribute(k) { delete this[k]; }, remove() {} });
  const add = (el) => {
    if (el && el.src) queueMicrotask(() => {
      let type = "load";
      try { load(el.src); } catch (e) { type = "error"; }
      const f = el["on" + type];
      if (typeof f === "function") f.call(el, { type, target: el });
    });
    return el;
  };
  const place = { appendChild: add, append: add, removeChild: (el) => el };
  self.document = { baseURI: self.location.href, currentScript: null, head: place, body: place, documentElement: place, createElement: element, getElementsByTagName: () => [], querySelector: () => null, querySelectorAll: () => [], addEventListener() {}, removeEventListener() {} };
})(PARTS);
