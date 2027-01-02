// Firefox, in a new throwaway profile, on YouTube's home page, measured by measure.js. node ff.js
const { spawn } = require('child_process'), fs = require('fs'), os = require('os'), path = require('path');
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
(async () => {
  const prof = fs.mkdtempSync(path.join(os.tmpdir(), 'litewolf-ff-')), port = 29517;
  fs.writeFileSync(prof + '/user.js', 'user_pref("media.volume_scale","0.0");user_pref("media.autoplay.default",0);user_pref("browser.shell.checkDefaultBrowser",false);user_pref("browser.aboutwelcome.enabled",false);user_pref("datareporting.policy.dataSubmissionEnabled",false);user_pref("toolkit.telemetry.reportingpolicy.firstRun",false);user_pref("app.update.enabled",false);user_pref("termsofuse.bypassNotification",true);');
  const p = spawn(process.env.FF || 'firefox', ['--no-remote', '--new-instance', '--profile', prof, '--width', '1600', '--height', '1000', '--remote-debugging-port', String(port), 'about:blank'], { stdio: 'ignore', detached: false });
  process.on('SIGTERM', () => { p.kill(); setTimeout(() => { fs.rmSync(prof, { recursive: true, force: true, maxRetries: 5 }); process.exit(1); }, 2000); });
  try {
    let ws; for (let i = 0; i < 40 && !ws; i++) { await sleep(500); ws = await new Promise((r) => { const w = new WebSocket(`ws://127.0.0.1:${port}/session`); w.onopen = () => r(w); w.onerror = () => r(null); }); }
    if (!ws) return console.log('firefox: no connection');
    let n = 0; const wait = new Map(); ws.onmessage = (m) => { const d = JSON.parse(m.data); if (wait.has(d.id)) { wait.get(d.id)(d); wait.delete(d.id); } };
    const call = (method, params) => new Promise((r) => { wait.set(++n, r); ws.send(JSON.stringify({ id: n, method, params })); });
    await call('session.new', { capabilities: {} });
    await call('script.addPreloadScript', { functionDeclaration: '() => {' + fs.readFileSync(path.join(__dirname, process.env.SHIM_JS || 'measure.js'), 'utf8') + '}' });
    const ctx = (await call('browsingContext.getTree', {})).result.contexts[0].context;
    const go = (url) => call('browsingContext.navigate', { context: ctx, url, wait: 'none' });
    for (const v of ['dQw4w9WgXcQ', '9bZkp7q19f0']) { await go('https://www.youtube.com/watch?v=' + v); await sleep(11000); }
    for (let k = 0; k < (+process.argv[2] || 1); k++) {
      await go('https://www.youtube.com/'); await sleep(1500);
      let a; for (let i = 0; i < 70 && !a; i++) { await sleep(700); const r = await call('script.evaluate', { expression: 'window.__done || ""', target: { context: ctx }, awaitPromise: false }); a = r.result && r.result.result && r.result.result.value; }
      console.log('firefox', a || 'no answer ' + JSON.stringify((await call('script.evaluate', { expression: '[document.title, document.visibilityState, document.querySelectorAll("ytd-rich-item-renderer").length].join()', target: { context: ctx }, awaitPromise: false })).result));
    }
    await Promise.race([call('browser.close', {}), sleep(3000)]);
  } finally { p.kill(); await sleep(1500); fs.rmSync(prof, { recursive: true, force: true, maxRetries: 5 }); process.exit(); }
})();
