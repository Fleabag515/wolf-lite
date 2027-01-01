(async () => {
  const { server } = await browser.storage.local.get("server"), p = document.getElementById("p");
  const tell = (what, v) => fetch(server + "/told", { method: "POST", body: JSON.stringify({ what, v }) });
  const front = (await browser.tabs.query({ active: true, currentWindow: true }))[0];
  p.textContent = new URL(front.url).pathname;
  tell("popup", { front: front.url, current: (await browser.tabs.getCurrent()) ?? null, session: await browser.storage.session.get(null), promise: await browser.runtime.sendMessage({ ask: "async" }), sender: await browser.runtime.sendMessage({ ask: "sender" }), page: await browser.runtime.getBackgroundPage(), size: [innerWidth, innerHeight] });
  document.getElementById("b").onclick = async () => tell("clicked", await navigator.clipboard.writeText("copied by it").then(() => "copied", (e) => "error: " + e.message));
})();
