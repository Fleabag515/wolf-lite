// Tells the shell what a click landed on: a link (and where to), a button, or neither. By that
// it knows a new tab you wanted from one that a page opens on any click (popup_guard.rs).
//
// The page must not be able to say so itself. The key stays in here, only real clicks count
// (isTrusted can't be faked), and everything used was taken before the page's own scripts ran,
// so that it doesn't help to replace it.
(function () {
  var KEY = "/*KEY*/", view = window.chrome && window.chrome.webview, wk = window.webkit && window.webkit.messageHandlers, to = view || (wk && wk.ipc);
  if (!to) return;
  var send = to.postMessage.bind(to), run = Reflect.apply, path = Event.prototype.composedPath, attr = Element.prototype.getAttribute;
  function getter(of, name) { return Object.getOwnPropertyDescriptor(of.prototype, name).get; }
  var name = getter(Element, "localName"), button = getter(MouseEvent, "button"), aHref = getter(HTMLAnchorElement, "href"), areaHref = getter(HTMLAreaElement, "href");
  var BUTTONS = { __proto__: null, button: 1, select: 1, option: 1, summary: 1, input: 1 }, ROLES = { __proto__: null, button: 1, link: 1, menuitem: 1, tab: 1, option: 1 };
  var OWN = { __proto__: null, "": 1, _self: 1, _top: 1, _parent: 1 };

  // "L" or "A" (it opens elsewhere) and the address, "B" for a button, "E" for anything else.
  function what(e) {
    var on = run(path, e, []);
    for (var i = 0; i < on.length; i++) {
      var n;
      try { n = run(name, on[i], []); } catch (x) { continue; }   // (a shadow root, the document)
      if (n === "a" || n === "area") {
        var href = "";
        try { href = run(n === "a" ? aHref : areaHref, on[i], []); } catch (x) { return "B"; }   // (a link in an SVG)
        if (href) return (OWN[run(attr, on[i], ["target"]) || ""] ? "L" : "A") + href;
      }
      if (BUTTONS[n] || ROLES[run(attr, on[i], ["role"]) || ""]) return "B";
    }
    return "E";
  }
  function on(type, say) {
    window.addEventListener(type, function (e) {
      if (!e.isTrusted) return;
      var s = "?";
      try { s = say(e); } catch (x) {}
      send("wlclick" + KEY + s);
    }, { capture: true, passive: true });
  }
  // First "D": pressed; then "C": let go. A key or the right button: "?", it isn't known what for.
  on("pointerdown", function (e) { return "D" + (run(button, e, []) === 2 ? "?" : what(e)); });
  on("keydown", function () { return "D?"; });
  on("click", function (e) { return "C" + what(e); });
})();
