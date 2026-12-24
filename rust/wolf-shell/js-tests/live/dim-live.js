// Runs dim.js in a real browser engine on dim-page.html and checks the colors the
// browser ends up painting. The unit tests (../dim.test.js) use a fake page, which can't
// show what a site's own fades (CSS transitions) do to a color that is read mid-fade.
//
//   node dim-live.js              the working tree's dim.js
//   node dim-live.js dim=<file>   another version, to compare
//
// A hidden Edge or Chrome on a throwaway profile; no network needed. Exit code 1 if
// any check fails.
const http = require("node:http"), fs = require("node:fs"), path = require("node:path");
const { launch } = require("./browser");

const args = {};
for (const a of process.argv.slice(2)) { const i = a.indexOf("="); if (i > 0) args[a.slice(0, i)] = a.slice(i + 1); }
const dim = args.dim || path.join(__dirname, "..", "..", "assets", "dim.js");

// Colors at 30% dimming: white becomes rgb(179, 179, 179), the ad's yellow rgb(189, 151, 0).
const DIM_WHITE = "rgb(179, 179, 179)", DIM_YELLOW = "rgb(189, 151, 0)", RED = "rgb(255, 0, 51)", DARK_TAB = "rgb(51, 51, 51)";
const CHECKS = [
  ["a white page is dimmed", (r) => r.body, DIM_WHITE],
  ["the dot is dimmed while it is the ad's yellow", (r) => r.dotDuringAd, DIM_YELLOW],
  ["after the ad it is the page's red again, and no longer ours", (r) => [r.dotAfterAd, r.dotStillMarked], [RED, false]],
  ["the next ad dims it again", (r) => r.dotNextAd, DIM_YELLOW],
  ["and it ends red", (r) => r.dotAtEnd, RED],
  ["a fading background checked six times never changes (our own color is not dimmed twice)", (r) => r.fadeColorsSeenWhileUnchanged, [DIM_WHITE]],
  ["the site's other fades keep running (opacity is mid-way)", (r) => r.opacityMidFade > 0.5 && r.opacityMidFade < 1, true],
  ["a background that fades to dark ends at the page's own color", (r) => [r.fadeDark, r.fadeDarkOpacity], ["rgb(34, 34, 34)", "0.5"]],
  ["fading back to light never shows more than the dimmed color", (r) => [r.brightestOnTheWayBack <= 179, r.fadeLightAgain], [true, DIM_WHITE]],
  ["a tab selected by an attribute is dimmed", (r) => r.tabsAtFirst, [DIM_WHITE, DARK_TAB]],
  ["the selection moves, and the dimming with it", (r) => r.tabsSwitched, [DARK_TAB, DIM_WHITE]],
  ["and back", (r) => r.tabsSwitchedBack, [DIM_WHITE, DARK_TAB]],
  ["a ::before background is dimmed with one shared rule", (r) => [r.pseudoColor, r.pseudoRules], [DIM_WHITE, 1]],
  ["checking again adds no rules", (r) => r.pseudoRulesAfterFiveChecks, 1],
  ["6000 light cells are dimmed", (r) => r.cellsDimmed, 6000],
  ["a change on <body> is followed by all of them", (r) => [r.darkCellsStillDimmed, r.lightCellsDimmed], [0, 3000]],
  ["within 3 s, with no frame longer than 100 ms", (r) => r.msUntilAllFollowed !== null && r.msUntilAllFollowed < 3000 && r.longestFrameMs < 100, true],
  ["color-mix() and oklch() backgrounds are dimmed", (r) => r.formats, ["rgb(161, 161, 161)", "rgb(171, 172, 167)"]],
  ["a light divider line is dimmed", (r) => r.line, "rgb(157, 157, 157)"],
  ["a big drawing's background, lines and gradient are dimmed", (r) => r.drawing, [DIM_WHITE, "rgb(157, 157, 157)", DIM_WHITE]],
  ["its small details and icons are not", (r) => r.smallDrawings, ["rgb(255, 255, 255)", "rgb(255, 255, 255)"]],
  ["the page's scrollbar is dimmed, and only that one", (r) => r.scrollbar, [true, "auto"]],
  ["the site's own dark look is left alone", (r) => r.night, ["rgb(17, 17, 17)", "rgb(17, 17, 17)"]],
  ["back in its light look everything is dimmed, with what was added meanwhile", (r) => r.lightAgain, [DIM_WHITE, DIM_WHITE, DIM_WHITE]],
  ["turned off, drawings, lines and the scrollbar are as they were", (r) => r.drawingWhenOff, ["rgb(255, 255, 255)", "rgb(255, 255, 255)", "rgb(224, 224, 224)", "auto"]],
  ["turned off, nothing of ours is left", (r) => [r.marksLeftWhenOff, r.bodyWhenOff, r.dotWhenOff], [0, "rgb(255, 255, 255)", RED]],
];

(async () => {
  const server = http.createServer((req, res) => {
    const file = req.url === "/dim.js" ? dim : req.url === "/" ? path.join(__dirname, "dim-page.html") : null;
    if (!file) { res.writeHead(404); return res.end(); }
    res.writeHead(200, { "Content-Type": file.endsWith(".js") ? "text/javascript" : "text/html; charset=utf-8" });
    res.end(fs.readFileSync(file));
  });
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  const browser = await launch();
  let failed = 0;
  try {
    const page = await browser.newPage();
    await page.navigate(`http://127.0.0.1:${server.address().port}/`);
    for (let i = 0; i < 40; i++) { try { if (await page.eval("typeof run === 'function' && document.readyState === 'complete'")) break; } catch {} await new Promise((r) => setTimeout(r, 250)); }
    const r = await page.eval("run()");
    console.log(`${browser.name}; dim.js: ${args.dim || "working tree"}`);
    for (const [name, got, want] of CHECKS) {
      const value = got(r), ok = JSON.stringify(value) === JSON.stringify(want);
      if (!ok) failed++;
      console.log((ok ? "ok    " : "FAIL  ") + name + (ok ? "" : `: got ${JSON.stringify(value)}, wanted ${JSON.stringify(want)}`));
    }
    console.log(`       (all 6000 cells followed in ${r.msUntilAllFollowed} ms; longest frame ${r.longestFrameMs} ms)`);
  } catch (e) {
    failed++;
    console.log("failed: " + ((e && e.message) || e));
  } finally {
    await browser.close();
    server.close();
  }
  process.exit(failed ? 1 : 0);
})();
