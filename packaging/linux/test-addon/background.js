// What smoke-addons.py has add-ons do. Each tells the test's server what it saw.
const tell = (what, v) => browser.storage.local.get("server").then(({ server }) => fetch(server + "/told", { method: "POST", body: JSON.stringify({ what, v }) })).catch((e) => console.error(what, String(e)));
const tries = async (f) => { try { return await f(); } catch (e) { return "error: " + e.message; } };
browser.runtime.onInstalled.addListener((d) => tell("installed", d.reason));
browser.runtime.onStartup.addListener(() => tell("startup", true));
browser.webRequest.onCompleted.addListener((d) => { if (d.type === "main_frame") tell("completed", [d.url, d.statusCode]); }, { urls: ["http://localhost/*"], types: ["main_frame"] });
browser.alarms.onAlarm.addListener((a) => tell("alarm", a.name));
browser.runtime.onConnect.addListener((port) => {
  port.onMessage.addListener((m) => port.postMessage({ echo: m, from: port.sender.url, name: port.name }));
  port.onDisconnect.addListener(() => tell("port gone", port.name));
});
browser.runtime.onMessage.addListener((m, sender, reply) => {
  if (m.ask === "async") { setTimeout(() => reply({ later: true }), 50); return true; }
  if (m.ask === "promise") return Promise.resolve({ promised: sender.frameId });
  if (m.ask === "nothing") return;
  if (m.ask === "sender") { reply(sender); return; }
  if (m.ask === "tab") return (async () => {
    const tab = sender.tab.id, top = { tabId: tab };
    return {
      back: await tries(() => browser.tabs.sendMessage(tab, { hey: 1 }, { frameId: 0 })),
      frames: await browser.webNavigation.getAllFrames(top),
      main: await tries(async () => (await browser.scripting.executeScript({ target: top, world: "MAIN", func: (x) => [window.secret, x, typeof browser], args: [7] }))[0].result),
      alone: await tries(async () => (await browser.scripting.executeScript({ target: top, func: () => [window.secret === undefined, typeof browser] }))[0].result),
      inFrames: await tries(async () => (await browser.scripting.executeScript({ target: { ...top, allFrames: true }, func: () => location.pathname })).map((r) => r.result).sort()),
      mainFrames: await tries(async () => { await browser.scripting.executeScript({ target: { ...top, allFrames: true }, world: "MAIN", func: () => { document.documentElement.dataset.main = window.secret; } }); return (await browser.scripting.executeScript({ target: { ...top, allFrames: true }, func: () => document.documentElement.dataset.main })).map((r) => r.result); }),
      css: await tries(async () => { await browser.scripting.insertCSS({ target: top, css: "h1 { color: rgb(1, 2, 3) }" }); return (await browser.scripting.executeScript({ target: top, func: () => getComputedStyle(document.querySelector("h1")).color }))[0].result; }),
    };
  })();
});
(async () => {
  const { server, other } = await browser.storage.local.get(["server", "other"]);
  await browser.storage.session.set({ s: 1 });
  browser.alarms.create("soon", { when: Date.now() + 300 });
  const count = (await browser.storage.local.get({ runs: 0 })).runs + 1;
  await browser.storage.local.set({ runs: count });
  const db = await tries(() => new Promise((f, no) => { const r = indexedDB.open("x", 1); r.onsuccess = () => f("there"); r.onerror = () => no(r.error); }));
  const worker = await tries(() => new Promise((f, no) => { const w = new Worker("/worker.js"); w.onmessage = (e) => f(e.data); w.onerror = (e) => no(new Error(e.message || "worker")); }));
  tell("background", {
    origin: location.origin, url: new URL(browser.runtime.getURL("/x")).origin, same: (await browser.runtime.getBackgroundPage()) === window, secure: isSecureContext, subtle: !!crypto.subtle,
    wasm: await tries(async () => (await WebAssembly.compile(new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0]))) instanceof WebAssembly.Module), eval: await tries(async () => (0, eval)("1")), db, worker, count,
    allowed: await tries(async () => { const r = await fetch(server + "/data", { headers: { "x-own": "1" } }); return [r.headers.get("x-answer"), await r.text()]; }),
    refused: await tries(async () => (await fetch(other + "/data")).text()),
    own: await tries(async () => (await fetch("wolf://localhost/settings")).text()), file: await tries(async () => (await fetch("file:///etc/hostname")).text()),
    tabs: (await browser.tabs.query({})).map((t) => t.url ?? null),
    opens: await tries(() => browser.tabs.create({ url: "wolf://localhost/settings" })), opensFile: await tries(() => browser.tabs.create({ url: "file:///etc/hostname" })),
  });
})();
