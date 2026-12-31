// Runs two parts of the REAL settings.html, SmartScreen and site data, with a fake page. Run with:
//   node --test rust/wolf-shell/js-tests/settings.test.js
const test = require("node:test");
const assert = require("node:assert");
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");

const html = fs.readFileSync(path.join(__dirname, "..", "..", "wl-demo", "assets", "settings.html"), "utf8");
const part = (name) => {
  const from = html.indexOf("\n// " + name), to = html.indexOf("\n})();", from);
  assert.ok(from > 0 && to > 0, name);
  return html.slice(from, to + 6);
};
const settle = async () => { for (let i = 0; i < 5; i++) await new Promise((r) => setImmediate(r)); };

async function page(answers) {
  const els = {};
  const $ = (id) => {
    assert.ok(html.includes(`id="${id}"`), id);
    return (els[id] ||= { hidden: false, checked: false, disabled: false, textContent: id, style: {} });
  };
  const api = async (p) => {
    const a = answers[p.split("?")[0]];
    return typeof a === "function" ? a(p) : a;
  };
  vm.runInNewContext(part("SmartScreen (Windows)") + part("Cookies and site data"), { $, api, location: { hash: "" } });
  await settle();
  return $;
}
const smartscreen = { supported: true, on: true, running: false, restart: true, private: false, tor: false, error: null };
const data = (on_close) => ({ supported: true, on_close, failed: null, popups_stay: true, error: null });

test("a restart says that it signs you out, if closing WolfLite does", async () => {
  const $ = await page({
    "/api/smartscreen": smartscreen, "/api/site-data": data(true),
    "/api/site-data/set": (p) => data(p.endsWith("=1")),
  });
  assert.equal($("ss-restart").hidden, false);
  assert.equal($("ss-restart-out").hidden, false);
  // It follows the switch further down on the page.
  $("sd-close").checked = false;
  await $("sd-close").onchange();
  assert.equal($("ss-restart-out").hidden, true);
  $("sd-close").checked = true;
  await $("sd-close").onchange();
  assert.equal($("ss-restart-out").hidden, false);
});

test("a private window's switch can't be used, and shows what the window runs with", async () => {
  const $ = await page({ "/api/smartscreen": { ...smartscreen, private: true, restart: false }, "/api/site-data": { supported: false, why: "no", on_close: false } });
  assert.deepEqual([$("ss-on").checked, $("ss-on").disabled, $("ss-restart").hidden], [true, true, true]);
  assert.match($("ss-when").textContent, /^Change this in a normal window/);
});

test("what is not saved goes back, and a failed restart can be tried again", async () => {
  const $ = await page({
    "/api/smartscreen": smartscreen, "/api/site-data": data(false),
    "/api/smartscreen/set": { ...smartscreen, error: "disk full" }, "/api/restart": { error: "no such file" },
  });
  $("ss-on").checked = false;
  await $("ss-on").onchange();
  assert.deepEqual([$("ss-on").checked, $("ss-meta").textContent], [true, "Not saved: disk full"]);
  await $("ss-restart-now").onclick();
  assert.match($("ss-restart-meta").textContent, /^Could not restart: no such file/);
  assert.equal($("ss-restart-now").disabled, false);
});
