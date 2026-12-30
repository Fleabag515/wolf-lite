// Shared by the live checks: starts a hidden (headless) Edge or Chrome on a throwaway
// profile and talks to it over the DevTools protocol. No window, no sound, and none of
// your own browser's data. Needs Node 22 or newer (for its built-in WebSocket).
const { spawn, spawnSync } = require("node:child_process");
const fs = require("node:fs"), os = require("node:os"), path = require("node:path");

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// Edge first: it is the same engine WolfLite uses on Windows (WebView2).
function findBrowser() {
  const places = process.env.WL_BROWSER ? [process.env.WL_BROWSER] : process.platform === "win32"
    ? ["C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe", "C:/Program Files/Microsoft/Edge/Application/msedge.exe",
       "C:/Program Files/Google/Chrome/Application/chrome.exe"]
    : ["/usr/bin/microsoft-edge", "/usr/bin/google-chrome", "/usr/bin/chromium", "/usr/bin/chromium-browser",
       "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge", "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"];
  return places.find((p) => fs.existsSync(p));
}

async function launch(flags = []) {
  const exe = findBrowser();
  if (!exe) throw new Error("No Edge or Chrome found. Set WL_BROWSER to the browser's path.");
  if (typeof WebSocket !== "function") throw new Error("Node 22 or newer is needed (for its built-in WebSocket).");
  const profile = fs.mkdtempSync(path.join(os.tmpdir(), "wolflite-live-"));
  // Without that switched off, Edge tells Windows about its tabs, and they stay in Alt+Tab and
  // the snap view as empty windows until Windows Explorer is restarted, even if it closes properly.
  // (--do-not-de-elevate: started with administrator rights, Edge would start itself again without
  // them, and `child` would be an empty shell that says nothing when it is ended.)
  const child = spawn(exe, ["--headless=new", "--disable-features=msWindowTabManagerPublic", "--do-not-de-elevate", "--remote-debugging-port=0", "--user-data-dir=" + profile, "--no-first-run", ...(process.getuid && process.getuid() === 0 ? ["--no-sandbox"] : []), "--no-default-browser-check",
    "--mute-audio", "--autoplay-policy=no-user-gesture-required", "--window-size=1440,900", ...flags, "about:blank"], { stdio: "ignore" });
  let gone = false;
  child.once("exit", () => { gone = true; });
  // The browser and its helper processes. Also runs if this script is stopped half-way.
  const kill = () => {
    if (gone) return;
    try {
      if (process.platform === "win32") spawnSync("taskkill", ["/PID", String(child.pid), "/T", "/F"], { stdio: "ignore" });
      else child.kill("SIGKILL");
    } catch {}
  };
  process.on("exit", kill);
  ["SIGINT", "SIGTERM"].forEach((s) => process.on(s, () => { kill(); process.exit(130); }));

  // The browser writes its DevTools port and address here once it is up.
  let where = null;
  for (let i = 0; i < 80 && !where; i++) {
    try { where = fs.readFileSync(path.join(profile, "DevToolsActivePort"), "utf8").trim().split(/\r?\n/); } catch { await sleep(250); }
  }
  if (!where || where.length < 2) { kill(); throw new Error("the browser did not start"); }
  const ws = new WebSocket(`ws://127.0.0.1:${where[0]}${where[1]}`);
  await new Promise((ok, bad) => { ws.onopen = ok; ws.onerror = () => bad(new Error("could not connect to the browser")); });
  let id = 0;
  const waiting = new Map();
  ws.onmessage = (m) => { const d = JSON.parse(m.data); if (d.id && waiting.has(d.id)) { waiting.get(d.id)(d); waiting.delete(d.id); } };
  const send = (method, params = {}, sessionId) => new Promise((r) => { const n = ++id; waiting.set(n, r); ws.send(JSON.stringify({ id: n, method, params, sessionId })); });

  async function newPage() {
    const { result: { targetId } } = await send("Target.createTarget", { url: "about:blank" });
    const { result: { sessionId } } = await send("Target.attachToTarget", { targetId, flatten: true });
    const call = (method, params) => send(method, params, sessionId);
    await call("Page.enable");
    return {
      call,
      // Runs before any of a page's own scripts, in every frame (blank frames included):
      // the way WolfLite's shell injects its page scripts.
      addInitScript: (source) => call("Page.addScriptToEvaluateOnNewDocument", { source }),
      navigate: (url) => call("Page.navigate", { url }),
      // The value of a JavaScript expression in the page (a promise is waited for).
      async eval(expression) {
        const d = await call("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true });
        const failed = d.error || (d.result && d.result.exceptionDetails);
        if (failed) throw new Error(failed.message || (failed.exception && failed.exception.description) || failed.text);
        return d.result.result.value;
      },
    };
  }
  async function close() {
    await Promise.race([send("Browser.close"), sleep(3000)]);
    for (let i = 0; i < 20 && !gone; i++) await sleep(150);
    kill();
    for (let i = 0; i < 10; i++) { try { fs.rmSync(profile, { recursive: true, force: true }); break; } catch { await sleep(300); } }
  }
  return { name: (await send("Browser.getVersion")).result.product, newPage, close };
}

module.exports = { launch, sleep };
