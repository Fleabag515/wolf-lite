// Runs WolfLite's page scripts on real YouTube and reports what the player did: how
// long each video took to start, whether an ad showed, and (with probe=1) what YouTube
// sent and what its page read back. For when ads or slow starts come back: YouTube
// changes how it delivers ads, and how it spots ad blockers, every so often.
//
// It uses a hidden, muted Edge or Chrome on a throwaway profile, signed out, with the
// scripts injected at document start the way the shell injects them. The shell's local
// API is stood in for by a stub on its own port, so a running WolfLite is never
// contacted. Not part of CI: it needs the network and whatever YouTube does that day.
const HELP = `node youtube-live.js [name=value ...]

  first=<video id>   the first video, opened by address   (default dQw4w9WgXcQ)
  open=<address>     open this page first instead (a search page, a playlist)
  hops=<n>           then click this many videos in the page   (default 3)
  watch=<seconds>    how long to follow each video              (default 16)
  probe=1            also show what YouTube sent and what its page read back
  youtube=<file>     another youtube.js to compare (say, one saved with
                     "git show main:rust/wolf-shell/assets/youtube.js"), or
                     youtube=none for YouTube as it is without WolfLite's script
  dim=<file>  defense=<file>   the same for the other two scripts
  flags=<a,b>        the no-ads flags to use, in order. flags=yAEB,eAFgAQ shows
                     the fallback (yAEB is refused); flags= uses none
  click=popout       the "open videos in the pop-out player" setting
  dimming=<0-100>    dimming strength (default 30; 0 is off)
  eval=<file>        after the first video, print the value of this file's expression

Each video gets one line: ok, AD (an ad showed), SLOW, MUTED (it started without sound)
or NOT PLAYING. The exit code is 1 unless every video was ok. A brand-new profile gets a first-visit reload from YouTube
itself (about 2 s), and an ad is due on its first video.`;

const http = require("node:http"), fs = require("node:fs"), path = require("node:path");
const { launch, sleep } = require("./browser");

const args = {};
for (const a of process.argv.slice(2)) { const i = a.indexOf("="); if (i > 0) args[a.slice(0, i)] = a.slice(i + 1); else args[a.replace(/^-+/, "")] = "1"; }
if (args.help || args.h) { console.log(HELP); process.exit(0); }

const ASSETS = path.join(__dirname, "..", "..", "assets");
const script = (name) => (args[name] === "none" ? "" : fs.readFileSync(args[name] || path.join(ASSETS, name + ".js"), "utf8"));
let youtube = script("youtube");
if (args.flags !== undefined && youtube) {
  const line = /var FLAGS = \[[^\]]*\];/;
  if (!line.test(youtube)) throw new Error("no FLAGS line found in youtube.js");
  youtube = youtube.replace(line, "var FLAGS = " + JSON.stringify(args.flags.split(",").filter(Boolean)) + ";");
}

// The hosts the app's built-in rules block (defense.js asks the shell for them).
function blockedHosts() {
  try {
    const src = fs.readFileSync(path.join(__dirname, "..", "..", "..", "wl-demo", "src", "lib.rs"), "utf8");
    const rules = /const DEMO_RULES: &str = "\\\r?\n([\s\S]*?)";/.exec(src)[1];
    return [...rules.matchAll(/^\|\|([a-z0-9.-]+)\^\r?$/gm)].map((m) => m[1]);
  } catch { return ["doubleclick.net", "google-analytics.com", "googletagmanager.com"]; }
}

// What the page is doing right now, as one JSON string.
const STATE = `(() => { try {
  const p = document.getElementById("movie_player"), v = p && p.querySelector("video");
  const pr = p && p.getPlayerResponse && p.getPlayerResponse();
  const dot = document.querySelector(".ytp-scrubber-button");
  const err = document.querySelector(".ytp-error-content-wrap, yt-playability-error-supported-renderers:not([hidden])");
  const adText = [...document.querySelectorAll(".ytp-ad-module *, .ytp-ad-player-overlay-layout *")].filter((e) => e.children.length === 0 && e.offsetParent && e.textContent.trim()).map((e) => e.textContent.trim()).slice(0, 5).join("|");
  let nerd = ""; try { const n = p.getStatsForNerds(); nerd = (n.buffer_health_seconds || "") + " " + (n.resolution || "").split("@")[0].trim() + " " + (n.debug_info || "").slice(0, 40); } catch (e) {}
  return JSON.stringify({ host: location.host, path: location.pathname,
    st: p && p.getPlayerState ? p.getPlayerState() : null, ad: !!(p && p.classList.contains("ad-showing")),
    t: v ? +v.currentTime.toFixed(1) : null, dur: v && isFinite(v.duration) ? Math.round(v.duration) : null, paused: v ? v.paused : null,
    vid: (pr && pr.videoDetails && pr.videoDetails.videoId) || null, play: pr && pr.playabilityStatus ? pr.playabilityStatus.status : null,
    nag: !!document.querySelector("ytd-enforcement-message-view-model"), adText, nerd,
    muted: !!(p && p.isMuted && p.isMuted()), told: !!(pr && pr.playerConfig && pr.playerConfig.audioConfig && pr.playerConfig.audioConfig.muteOnStart),
    dot: dot ? getComputedStyle(dot).backgroundColor : null,
    err: err ? err.innerText.replace(/\\s+/g, " ").slice(0, 120) : undefined,
    probe: window.__probe ? window.__probe.splice(0) : [] });
} catch (e) { return JSON.stringify({ error: String(e) }); } })()`;

// Clicks a video in the page that hasn't been played yet (a related video, else a search result) and returns its id.
const CLICK_NEXT = `(() => {
  const seen = (window.__seen = window.__seen || new Set([new URL(location.href).searchParams.get("v")]));
  const fresh = (q) => [...document.querySelectorAll(q)].filter((a) => !a.closest("ytd-ad-slot-renderer") && a.offsetParent && !/list=/.test(a.href) && !seen.has(new URL(a.href).searchParams.get("v")));
  const links = fresh('#related a[href*="/watch?v="], #secondary a[href*="/watch?v="]');
  if (!links.length) links.push(...fresh('ytd-video-renderer a#video-title[href*="/watch?v="], a#thumbnail[href*="/watch?v="]'));
  if (!links.length) return "";
  const id = new URL(links[0].href).searchParams.get("v");
  seen.add(id); links[0].click(); return id;
})()`;
const STATES = { "-1": "not started", 0: "ended", 1: "playing", 2: "paused", 3: "buffering", 5: "cued" };

(async () => {
  const hosts = blockedHosts();
  const stub = http.createServer((req, res) => {
    const headers = { "Access-Control-Allow-Origin": "*", "Access-Control-Allow-Private-Network": "true", "Access-Control-Allow-Headers": "*", "Content-Type": "application/json" };
    if (req.method === "OPTIONS") { res.writeHead(204, headers); return res.end(); }
    res.writeHead(200, headers);
    if (req.url.startsWith("/api/page-defense")) res.end(JSON.stringify({ patterns: hosts.map((v) => ({ t: "h", v })), selectors: [], disabled: false }));
    else if (req.url.startsWith("/api/youtube")) res.end(JSON.stringify({ click: args.click || "video" }));
    else res.end("{}");
  });
  await new Promise((r) => stub.listen(0, "127.0.0.1", r));
  const browser = await launch();
  let failed = 0;
  try {
    const page = await browser.newPage();
    const dimming = args.dimming === undefined ? 30 : Number(args.dimming) || 0;
    const inject = [`window.WL_PORT=${stub.address().port};window.WL_TAB_ID=1;window.WL_TOKEN="live-check";window.WL_DIM=${dimming};window.WL_DIM_MEDIA=false;`];
    if (args.probe) inject.push(fs.readFileSync(path.join(__dirname, "probe-inside.js"), "utf8"));
    inject.push(script("defense"), script("dim"), youtube);
    if (args.probe) inject.push(fs.readFileSync(path.join(__dirname, "probe-outside.js"), "utf8"));
    for (const source of inject) if (source) await page.addInitScript(source);
    console.log(`${browser.name}; youtube.js: ${args.youtube || "working tree"}${args.flags !== undefined ? ", flags [" + args.flags + "]" : ""}; dimming ${dimming}`);

    // Follows the player for `secs` seconds and prints one verdict line, then the detail.
    const watch = async (name, secs, slowAfter) => {
      const t0 = Date.now(), line = [], probes = new Map(), dots = new Set(), texts = new Set();
      let last = "", adPolls = 0, playingAt = null, vid = null, nag = false, err = null, play = null, muted = false, told = false;
      while (Date.now() - t0 < secs * 1000) {
        await sleep(400);
        let s; try { s = JSON.parse(await page.eval(STATE)); } catch { continue; }
        if (s.error) { line.push("error " + s.error); break; }
        if (s.host === "consent.youtube.com") return "consent";
        if (s.host !== "www.youtube.com") { line.push("on " + s.host + s.path); continue; }
        (s.probe || []).forEach((p) => probes.set(p, (probes.get(p) || 0) + 1));
        if (s.ad) adPolls++;
        if (s.adText) texts.add(s.adText);
        if (s.dot) dots.add((s.ad ? "during an ad " : "") + s.dot);
        if (playingAt === null && !s.ad && s.st === 1 && s.t > 0.3) playingAt = (Date.now() - t0) / 1000;
        if (!s.ad && s.st === 1) { muted = muted || s.muted; told = told || s.told; }
        vid = s.vid || vid; nag = nag || s.nag; err = s.err || err; play = s.play || play;
        const sig = (s.st === null ? "no player" : STATES[s.st] || s.st) + (s.ad ? " (AD)" : "");
        if (sig !== last) { line.push(((Date.now() - t0) / 1000).toFixed(1) + "s " + sig + (s.st === 3 && s.nerd.trim() ? " {" + s.nerd.trim() + "}" : "")); last = sig; }
      }
      const adSecs = adPolls * 0.4;
      const verdict = playingAt === null ? "NOT PLAYING" : adSecs >= 1 ? "AD" : muted ? "MUTED" : playingAt > slowAfter ? "SLOW" : "ok";
      if (verdict !== "ok") failed++;
      console.log(`${verdict.padEnd(11)} ${name}: ${vid || "no video"}, ` + (playingAt === null ? `nothing playing after ${secs} s` : `playing after ${playingAt.toFixed(1)} s`) +
        (adSecs ? `, an ad on screen for about ${adSecs.toFixed(1)} s` : ", no ad") + (play && play !== "OK" ? `, YouTube says ${play}` : "") +
        (muted ? ", MUTED" : "") + (told ? " (YouTube's data says to start without sound)" : "") +
        (nag ? ", AD-BLOCKER MESSAGE SHOWN" : "") + (err ? `, error: ${err}` : ""));
      console.log("            " + line.join(" > "));
      if (texts.size) console.log("            ad text: " + [...texts].join(" / ").slice(0, 200));
      if (dots.size) console.log("            seek-bar dot: " + [...dots].join(", "));
      [...probes].forEach(([k, n]) => console.log("            " + (n > 1 ? n + "x " : "") + k));
      return verdict;
    };

    const secs = Number(args.watch) || 16;
    const first = args.open || "https://www.youtube.com/watch?v=" + (args.first || "dQw4w9WgXcQ");
    await page.navigate(first);
    if (/\/watch\?/.test(first)) {
      if ((await watch("opened by address", secs + 4, 9)) === "consent") { console.log("YouTube sent its cookie-consent page first; stopping."); failed++; return; }
    } else await sleep(7000);
    if (args.eval) console.log("eval: " + JSON.stringify(await page.eval(fs.readFileSync(args.eval, "utf8"))));
    for (let i = 1; i <= (args.hops === undefined ? 3 : Number(args.hops)); i++) {
      const next = await page.eval(CLICK_NEXT);
      if (!next) { console.log("no video left to click on this page"); break; }
      await watch("click " + i, secs, 4);
    }
  } catch (e) {
    failed++;
    console.log("failed: " + ((e && e.message) || e));
  } finally {
    await browser.close();
    stub.close();
  }
  process.exit(failed ? 1 : 0);
})();
