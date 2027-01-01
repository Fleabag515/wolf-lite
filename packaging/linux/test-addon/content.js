(async () => {
  const ask = async (m) => { try { return await browser.runtime.sendMessage(m); } catch (e) { return "error: " + e.message; } };
  const first = !document.documentElement.dataset.content;
  document.documentElement.dataset.content = "1";
  browser.runtime.onMessage.addListener((m, sender, reply) => { if (m.hey) reply({ heard: m.hey, at: location.pathname, from: sender.url }); });
  const port = browser.runtime.connect({ name: "p" + window.length });
  const echo = new Promise((f) => port.onMessage.addListener(f));
  port.postMessage({ n: 1 });
  const has = Object.keys(browser).sort().join(), session = await (browser.storage.session ? "there" : "none");
  const v = { first, has, session, chrome: window.secret === undefined, sender: await ask({ ask: "sender" }), later: await ask({ ask: "async" }), promise: await ask({ ask: "promise" }), nothing: (await ask({ ask: "nothing" })) ?? null, echo: await echo, runs: (await browser.storage.local.get("runs")).runs };
  if (window === top && !location.pathname.startsWith("/plain")) v.tab = await ask({ ask: "tab" });
  if (location.search === "?leave") port.disconnect();
  const { server } = await browser.storage.local.get("server");
  // (by way of the page: its own requests are the website's)
  navigator.sendBeacon("/told", JSON.stringify({ what: "content " + location.pathname, v }));
})();
