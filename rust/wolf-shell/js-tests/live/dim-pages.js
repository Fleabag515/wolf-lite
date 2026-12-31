// Opens every kind of page in dim-cases.js with dimming at 30% and looks at the colors that
// end up on the screen. Then the pages of dim-changes.js, which say themselves how it went.
//
//   node dim-pages.js                          in a hidden Edge or Chrome, the working tree's dim.js
//   node dim-pages.js dim=<file>               another version, to compare
//   node dim-pages.js app=<path to wolf-shell> in WolfLite itself (Linux; under xvfb-run and
//                                              dbus-run-session, needs xdotool and ImageMagick)
//   node dim-pages.js big=1                    no checks: how long frames take on a page of 50000 elements
//   node dim-pages.js only=frame               the cases with that in their name
//   node dim-pages.js changes=1                only those of dim-changes.js
//
// Exit code 1 if any check fails.
const http = require("node:http"), fs = require("node:fs"), os = require("node:os"), path = require("node:path");
const { spawn, execFileSync } = require("node:child_process");
const { launch, sleep } = require("./browser");
const { cases: kinds, files } = require("./dim-cases");
const { changes } = require("./dim-changes");
const cases = [...kinds, ...changes];

const args = {};
for (const a of process.argv.slice(2)) { const i = a.indexOf("="); if (i > 0) args[a.slice(0, i)] = a.slice(i + 1); }
const LEVEL = 30, hex = (p) => "#" + p.map((v) => v.toString(16).padStart(2, "0")).join("");

// 50000 elements; then 5 s in which something on <html> changes in every frame.
const BIG = `<!doctype html><title>big</title><style>body{background:#fff}.c{background:#fafafa;border:1px solid #eee}</style><script>
var gaps=[],last=performance.now(),phase=0;function f(){var n=performance.now();gaps.push([phase,n-last]);last=n;if(phase)document.documentElement.setAttribute("data-scroll",n);requestAnimationFrame(f)}f();
function sum(p){var g=gaps.filter(x=>x[0]===p).map(x=>x[1]);return{longestFrameMs:Math.round(Math.max(...g)),msLostToSlowFrames:Math.round(g.reduce((a,x)=>a+Math.max(0,x-17),0))}}
addEventListener("load",()=>setTimeout(()=>{phase=1;setTimeout(()=>fetch("/big-said",{method:"POST",body:JSON.stringify({loading:sum(0),changing:sum(1)})}),5000)},4000))</script>`
  + '<div class="c"><span>some</span><span>words</span><i></i><b class="c">y</b></div>'.repeat(10000);
let port, bigSaid, said, where;
const server = http.createServer((req, res) => {
  const put = (s) => String(s).replace(/PORT/g, port), send = (type, body, more) => { res.writeHead(200, { "Content-Type": type + "; charset=utf-8", "Cache-Control": "no-store", ...more }); return body; };
  const n = /^\/case\/(\d+)/.exec(req.url), c = n && cases[n[1]], f = files[req.url.replace(/\?.*/, "")];
  if (req.url === "/big") return res.end(send("text/html", BIG));
  if (req.url === "/big-said") { req.on("data", (d) => bigSaid(String(d))); return res.end(); }
  if (req.url === "/corner") return res.end(send("text/html", "<body style='margin:0;background:#000'><div style='width:60px;height:60px;background:#f0f'></div>"));
  if (req.url === "/said" || req.url === "/do") {
    let d = "";
    req.on("data", (x) => (d += x));
    req.on("end", async () => { let o; try { o = JSON.parse(d); } catch {} if (req.url === "/said") { said(o); res.end(); } else res.end(send("application/json", JSON.stringify((await doFor(o)) ?? null))); });
    return;
  }
  if (req.url === "/back") return res.end(send("text/html", "<body>x<script>setTimeout(()=>history.back(),1200)</script>"));
  if (req.url === "/slow") return setTimeout(() => res.end(send("text/html", "<body>x")), 6000);
  if (f) return res.end(put(send(f[0], f[1])));
  if (!c) { res.writeHead(404); return res.end(); }
  if (c.parts) {
    send("text/html");
    return c.parts.forEach(([ms, text], i) => setTimeout(() => (i === c.parts.length - 1 ? res.end(text) : res.write(text)), ms));
  }
  let text = c.body || c.html;
  if (c.run) text = text.replace("</body>", () => `<script>${c.helpers}addEventListener("load",()=>setTimeout(async()=>{let o;try{o=await(${c.run})()}catch(e){o="failed: "+e}fetch("/said",{method:"POST",body:JSON.stringify(o)})},700))</script></body>`);
  res.end(put(send(c.type || "text/html", text, c.headers)));
});
// What a page in dim-changes.js asks for.
async function doFor(o) {
  if (o.dim) await where.dim(...o.dim);
  if (o.mouse) await where.mouse(...o.mouse);
  if (o.screen) return (await where.colors(o.screen)).map(hex);
  if (o.nodes) return where.nodes();
  if (o.memory) return where.memory();
  if ("hide" in o) await where.hide(o.hide);
  if (o.tab) await where.tab(`http://127.0.0.1:${port}${o.tab}`);
}

// Both have: open(case, url), and colors(points) of the page on the screen.
async function inBrowser() {
  const browser = await launch(["--disable-features=IsolateOrigins,site-per-process,msWindowTabManagerPublic", "--disable-site-isolation-trials", "--force-device-scale-factor=1"]);
  const dim = fs.readFileSync(args.dim || path.join(__dirname, "..", "..", "assets", "dim.js"), "utf8");
  const reader = await browser.newPage();
  let page = null, target;
  const scheme = (dark) => page.call("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: dark ? "dark" : "light" }] });
  return {
    name: browser.name, kind: "chromium", close: browser.close, scheme,
    size: (w, h) => page.call("Emulation.setDeviceMetricsOverride", { width: w, height: h, deviceScaleFactor: 1, mobile: false }),
    hover: ([x, y]) => page.call("Input.dispatchMouseEvent", { type: "mouseMoved", x, y }),
    dim: (level, media) => page.eval(`window.__wlDim(${level},${media})`),
    async mouse(x, y, b) { if (y >= 0) await page.call("Input.dispatchMouseEvent", { type: b === "down" ? "mousePressed" : b === "up" ? "mouseReleased" : "mouseMoved", x, y, button: b ? "left" : "none", clickCount: b ? 1 : 0 }); },
    async nodes() { await page.call("Performance.enable"); await page.call("HeapProfiler.collectGarbage"); return (await page.call("Performance.getMetrics")).result.metrics.find((m) => m.name === "Nodes").value; },
    hide: (h) => (h ? reader : page).call("Page.bringToFront"),
    async open(c, url) {
      page = await browser.newPage();
      await scheme(c.dark);
      await this.size(1200, 700);
      await page.addInitScript(`window.WL_DIM=${c.level ?? LEVEL};window.WL_DIM_MEDIA=${!!c.media};\n${dim}`);
      page.navigate(url);
    },
    async colors(points) {
      const { result: { data } } = await page.call("Page.captureScreenshot", { format: "png" });
      return reader.eval(`(async()=>{const i=new Image();i.src="data:image/png;base64,${data}";await i.decode();const c=document.createElement("canvas");c.width=i.width;c.height=i.height;const x=c.getContext("2d");x.drawImage(i,0,0);return ${JSON.stringify(points)}.map(p=>[...x.getImageData(p[0],p[1],1,1).data].slice(0,3))})()`);
    },
    done: () => page.call("Page.close"),
  };
}

async function inApp() {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "wl-dim-"));
  fs.mkdirSync(dir + "/run", { mode: 0o700 });
  const at = await new Promise((r) => { const s = http.createServer().listen(0, "127.0.0.1", () => { const p = s.address().port; s.close(() => r(p)); }); });
  const env = { ...process.env, WOLFLITE_DATA_DIR: dir + "/data", XDG_RUNTIME_DIR: dir + "/run", WOLFLITE_TEST_HTTP: String(at), WEBKIT_DISABLE_SANDBOX_THISISSAFE: "1", WEBKIT_DISABLE_DMABUF_RENDERER: "1", LIBGL_ALWAYS_SOFTWARE: "1", GDK_BACKEND: "x11" };
  delete env.WOLFLITE_PORT; delete env.WOLFLITE_HIDDEN;
  const child = spawn(args.app, [], { env, stdio: "ignore" });
  process.on("exit", () => child.kill());
  const api = async (p) => { try { return await (await fetch(`http://127.0.0.1:${at}${p}`)).json(); } catch { return null; } };
  for (let i = 0; i < 80 && !(await api("/api/tabs")); i++) await sleep(250);
  await sleep(2000);
  // The whole screen, as [width, bytes].
  const screen = () => { const s = execFileSync("sh", ["-c", "import -window root -depth 8 ppm:-"], { maxBuffer: 1 << 26 }), h = /^P6\s+(\d+)\s+(\d+)\s+255\s/.exec(s.subarray(0, 40).toString("latin1")); return [+h[1], s.subarray(h[0].length)]; };
  let tab = null, extra = null, left = 0, top = 0, isDark = false;
  const scheme = async (dark) => { if (dark !== isDark) { isDark = dark; await api("/api/theme/set?to=" + (dark ? "dark" : "light")); await sleep(300); } };
  const setDim = (level, m) => api(`/api/dim/set?on=${level ? 1 : 0}&strength=${level || LEVEL}&media=${m ? 1 : 0}`);
  await api("/api/theme/set?to=light");
  await setDim(LEVEL);
  tab = (await api("/api/tabs/new?url=" + encodeURIComponent(`http://127.0.0.1:${port}/corner`))).tab_id;
  find: for (let i = 0; i < 40; i++) {
    await sleep(250);
    const [w, px] = screen();
    for (let p = 0; p < px.length; p += 3) if (px[p] > 250 && px[p + 1] < 5 && px[p + 2] > 250) { left = (p / 3) % w; top = Math.floor(p / 3 / w); break find; }
  }
  if (!top) throw new Error("the page isn't on the screen");
  return {
    name: "WolfLite", kind: "app", scheme, dim: (level, m) => setDim(level, m), tab: async (url) => { extra = (await api("/api/tabs/new?url=" + encodeURIComponent(url))).tab_id; },
    mouse: async (x, y, b) => { execFileSync("xdotool", b ? ["mousemove", left + x, top + y, "mouse" + b, 1] : ["mousemove", left + x, top + y]); },
    hover: async ([x, y]) => { execFileSync("xdotool", ["mousemove", left + x, top + y]); await sleep(100); execFileSync("xdotool", ["mousemove", left + x + 5, top + y + 5]); },
    async open(c, url) {
      execFileSync("xdotool", ["mousemove", left + 700, top + 600]);
      await scheme(!!c.dark);
      if (extra !== null) { await api("/api/tabs/close?id=" + extra); await api("/api/tabs/activate?id=" + tab); extra = null; await sleep(300); }
      await setDim(c.level ?? LEVEL, c.media);
      await api(`/api/tabs/navigate?id=${tab}&url=` + encodeURIComponent(url));
    },
    async colors(points) { const [w, px] = screen(); return points.map(([x, y]) => { const p = ((top + y) * w + left + x) * 3; return [px[p], px[p + 1], px[p + 2]]; }); },
    // (of its web processes the biggest: the others are spare, or have WolfLite's own pages)
    memory: () => Math.max(...execFileSync("ps", ["--ppid", child.pid, "-o", "rss="]).toString().trim().split(/\s+/).map((k) => Math.round(k / 1024))),
    async done() {},
    async close() { child.kill(); await sleep(500); fs.rmSync(dir, { recursive: true, force: true }); },
  };
}

(async () => {
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  port = server.address().port;
  where = args.app ? await inApp() : await inBrowser();
  let failed = 0;
  try {
    console.log(`${where.name}; ${args.app || "dim.js: " + (args.dim || "working tree")}`);
    for (let n = 0; args.big && n < 3; n++) {
      const said = new Promise((r) => { bigSaid = r; });
      await where.open({}, `http://127.0.0.1:${port}/big?${n}`.replace(/\?.*/, ""));
      console.log(await said);
      await where.done();
    }
    for (const [i, c] of (args.big ? [] : [...cases.entries()])) {
      if (args.changes && !c.run || args.only && !c.name.includes(args.only) || c.only && c.only !== where.kind) continue;
      const result = c.run && new Promise((r) => { said = r; });
      await where.open(c, c.url || `http://127.0.0.1:${port}/case/${i}`);
      if (c.run && !c.then) {
        const got = await Promise.race([result, sleep(40000).then(() => "no answer")]);
        const ok = typeof c.want === "function" ? c.want(got) : JSON.stringify(got) === JSON.stringify(c.want);
        if (!ok) failed++;
        console.log((ok ? "ok    " : "FAIL  ") + c.name + (ok && typeof c.want !== "function" ? "" : `: got ${JSON.stringify(got)}` + (typeof c.want === "function" ? "" : `, wanted ${JSON.stringify(c.want)}`)));
        await where.done();
        continue;
      }
      if (c.then) { await result; await sleep(c.then.wait); c.points = c.then.points.map((p, i) => [...p, c.want[i]]); }
      else if (c.at) await sleep(c.at);
      else {
        await sleep(1200);
        if (c.turnsDark) await where.scheme(true);
        if (c.hover) await where.hover(c.hover);
        if (c.size) await where.size(...c.size);
        if (c.off) await where.dim(0, false);
        await sleep(c.turnsDark || c.hover || c.size || c.off ? 900 : 700);
      }
      const got = await where.colors(c.points);
      const ok = c.points.every(([, , want], n) => (want === "canvas" ? Math.max(...got[n]) < 100 : want === "plain" ? Math.min(...got[n]) > 140 && Math.max(...got[n]) < 184 : got[n].every((v, k) => Math.abs(v - parseInt(want.slice(1 + 2 * k, 3 + 2 * k), 16)) <= 4)));
      if (!ok) failed++;
      console.log((ok ? "ok    " : "FAIL  ") + c.name + (ok ? "" : `: got ${got.map(hex)}, wanted ${c.points.map((p) => p[2])}`));
      await where.done();
    }
  } catch (e) {
    failed++;
    console.log("failed: " + ((e && e.stack) || e));
  } finally {
    await where.close();
    server.close();
  }
  console.log(failed ? `${failed} FAILED` : "all ok");
  process.exit(failed ? 1 : 0);
})();
