// What dimming must do, and leave alone, while a page is used and changes. Run by dim-pages.js,
// after the kinds of pages in dim-cases.js.
//
//   run       runs in the page, a moment after it loaded, with the helpers below. What it returns
//             is what is checked: either it is `want`, or `want` is a function that says so.
//   options   as in dim-cases.js, and level (30, or 0 for a page opened with dimming off)
//
// In `run`: $(selector), color(element, "::before") for its background, sleep(ms), frames(n),
// watchChanges(element) counts the times something in it was dimmed or undimmed, and these,
// which the test program does: dim(percent, pictures), mouse(x, y) and mouse(x, y, "down" or
// "up"), screen([[x, y], ...]) for the colors on the screen, nodes() for how much is in memory
// (Chromium), memory() for the MB that the page's process has (WolfLite), hide(true or false)
// for the tab (Chromium).
const DIM = "rgb(179, 179, 179)", WHITE = "rgb(255, 255, 255)";
const helpers = `const $=(q)=>document.querySelector(q),color=(e,p)=>{e=typeof e==="string"?$(e):e;return e.ownerDocument.defaultView.getComputedStyle(e,p).backgroundColor};
const sleep=(ms)=>new Promise((r)=>setTimeout(r,ms)),frames=async(n)=>{for(let i=0;i<n;i++)await new Promise((r)=>requestAnimationFrame(r))};
const ask=async(what)=>(await fetch("/do",{method:"POST",body:JSON.stringify(what)})).json();
const dim=async(l,m)=>{await ask({dim:[l,!!m]});await sleep(300)},mouse=async(x,y,b)=>{await ask({mouse:[x,y,b]});await sleep(300)},screen=(p)=>ask({screen:p}),nodes=()=>ask({nodes:1}),memory=()=>ask({memory:1}),hide=(h)=>ask({hide:h});
const watchChanges=(e)=>{const c={n:0};new MutationObserver((m)=>{c.n+=m.length}).observe(e,{subtree:true,attributes:true,attributeFilter:["data-wl-dim"]});return c};`;
const list = [];
const add = (name, css, body, run, want, options = {}) => list.push({ name, run, want, helpers, ...options, html: `<!doctype html><html><head><meta charset="utf-8"><title>dim</title><style>body{margin:0;background:#fff}${css}</style></head><body>${body}</body></html>` });
const frame = (attrs) => `<iframe id="f" ${attrs} style="position:absolute;left:0;top:0;width:200px;height:150px;border:0"></iframe>`;
const srcdoc = (h) => `srcdoc="${h.replace(/&/g, "&amp;").replace(/"/g, "&quot;")}"`;
const IN_FRAME = [[100, 100]], cards = (n) => "<main>" + '<div class="card"><b>a</b><i>b</i></div>'.repeat(n) + "</main>";
const CARD = ".card{background:#fafafa;border:1px solid #ddd}";
const within = (max) => (n) => typeof n === "number" && n <= max;

// --- what a page can't do with it
add("a page's own data-wl-dim attributes set nothing", "", `<div id=x data-wl-dim-w data-wl-dim="@position:fixed" data-wl-dim-bt="@inset:0" data-wl-dim-br="@background:url(/white.svg)" data-wl-dim-g="url(/white.svg)" style="background-color:#fff!important;border-top-color:red!important;border-right-color:red!important;background-image:none!important">x</div>`,
  async () => { await dim(0); await dim(30); await dim(0); const c = getComputedStyle($("#x")); return [c.position, c.backgroundImage]; }, ["static", "none"]);
add("a copy of something dimmed is not dimmed twice, and gets its own colors back", ".g{height:20px}", `<div id=a style="background:#fff">x</div><div id=b class=g style="background:linear-gradient(#fff,#fff)"></div>`,
  async () => {
    const image = (e) => getComputedStyle(e).backgroundImage, copies = [$("#a").cloneNode(true), $("#b").cloneNode(true)], before = image($("#b"));
    document.body.append(...copies); await sleep(300);
    const on = [color(copies[0]), image(copies[1]) === before]; await dim(0);
    return [...on, color(copies[0]), /255, 255, 255/.test(image(copies[1]))];
  }, [DIM, true, WHITE, true]);
add("a page can't dim a frame of another site for a user who doesn't", "", frame('src="//localhost:PORT/white"'),
  async () => { $("#f").contentWindow.postMessage({ wlDim: [100, true] }, "*"); $("#f").contentWindow.postMessage({ wlDim: [30, true] }, "*"); await sleep(500); return screen([[100, 100]]); }, ["#ffffff"], { level: 0 });
add("...nor make it darker than the setting goes", "", frame('src="//localhost:PORT/white"'),
  async () => { $("#f").contentWindow.postMessage({ wlDim: [100, true] }, "*"); await sleep(500); return screen([[100, 100]]); }, ["#b3b3b3"]);
add("a frame doesn't tell the page around it when it is done", "", frame('src="//localhost:PORT/white"'),
  async () => { let said = 0; Event.prototype.stopImmediatePropagation = function () {}; addEventListener("message", (e) => { if (e.source === $("#f").contentWindow) said++; }, true); $("#f").contentWindow.postMessage({ wlDim: "?" }, "*"); await sleep(600); return said; }, 0);
add("neither the page nor a frame can read the setting", "", frame(srcdoc("<script>parent.said=[typeof window.__wlDim,typeof window.WL_DIM,typeof window.WL_DIM_MEDIA]</script>")),
  async () => [...said, typeof window.__wlDim, typeof window.WL_DIM], Array(5).fill("undefined"), { only: "app" });
add("a page that keeps putting its own color back is not fought over", "", `<div id=x style="background:#eee">x</div>`,
  async () => { let n = 0; new MutationObserver(() => { if ($("#x").getAttribute("style") !== "background:#eee") { n++; $("#x").setAttribute("style", "background:#eee"); } }).observe($("#x"), { attributes: true }); $("#x").setAttribute("style", "background:#eee;"); await sleep(3000); const first = n; await sleep(3000); return [first < 60, n - first < 5]; }, [true, true]);
add("a form with a field named style, and one named children", "", `<script>var errors=0;addEventListener("error",()=>errors++)</script><form id=a style="background:#fff"><select name=style><option>a</select></form><form style="background:#fff"><input name=children><input name=parentElement></form><p id=t style="background:#fff">p</p>`,
  async () => { const first = errors; $("#t").className = "y"; await sleep(1000); return [errors, first, color("#t"), color("#a")]; }, [0, 0, DIM, DIM]);
add("a form with a field named querySelectorAll, that is added later", "", `<script>var errors=0;addEventListener("error",()=>errors++)</script>`,
  async () => { const d = document.createElement("div"); d.innerHTML = "<form><input name=querySelectorAll><input name=getElementsByTagName><p id=i style='background:#fff'>i</p></form>"; document.body.append(d.firstChild); await sleep(300); const p = document.createElement("p"); p.style.background = "#fff"; document.body.append(p); await sleep(400); return [errors, color(p), color("#i")]; }, [0, DIM, DIM]);
add("a component moved into a frame doesn't stop the checks", "", `<script>var errors=0;addEventListener("error",()=>errors++)</script><div id=c></div><p id=t>p</p>${frame('src="/clear"')}`,
  async () => { const r = $("#c").attachShadow({ mode: "open" }); r.innerHTML = "<div style='background:#fff'>s</div>"; $("#c").className = "x"; await sleep(300); $("#f").contentDocument.body.append($("#c")); const s = document.createElement("style"); s.textContent = "#t{background:#fff}"; document.head.append(s); await sleep(900); return [color("#t"), errors]; }, [DIM, 0]);

// --- frames follow the setting
const follows = async () => { const o = [...await screen([[100, 100]])]; await dim(0); o.push(...await screen([[100, 100]])); return o; }, FOLLOWED = ["#b3b3b3", "#ffffff"];
add("a frame follows, in a page with a variable named length", "", "<script>var length=0</script>" + frame('src="/white"'), follows, FOLLOWED);
add("a frame follows that has a variable named parent", "", frame(srcdoc("<body style='background:#fff'><script>var parent=document.body</script>")), follows, FOLLOWED);
add("a frame in a web component follows", "", "<div id=o></div><script>o.attachShadow({mode:'closed'}).innerHTML='<iframe src=\"//localhost:PORT/white\" style=\"position:absolute;left:0;top:0;width:200px;height:150px;border:0\"></iframe>'</script>", follows, FOLLOWED);
add("a frame in a frame follows", "", frame('src="//localhost:PORT/nest"'), follows, FOLLOWED);
add("a frame written with document.write follows", "", frame("") + "<script>var d=f.contentDocument;d.open();d.write('<body style=\"background:#fff\"><p>a');d.close()</script>",
  async () => { const o = await screen([[100, 100]]); await dim(0); o.push(...await screen([[100, 100]])); await dim(40); o.push(...await screen([[100, 100]])); return o; }, ["#b3b3b3", "#ffffff", "#999999"]);
add("a frame whose window the page used early follows", "", "<script>var e=document.createElement('iframe');e.id='f';e.src='/white';e.style.cssText='position:absolute;left:0;top:0;width:200px;height:150px;border:0';document.body.append(e);e.contentWindow.foo=1</script>", follows, FOLLOWED);
add("a frame in which no script may run follows", "", frame('sandbox="allow-same-origin" ' + srcdoc("<body style='background:#fff'>mail")), follows, FOLLOWED, { only: "app" });
add("turning dimming off doesn't dim a frame in which no script may run", "", frame('sandbox src="/white"'), async () => { await dim(0); return screen([[100, 100]]); }, ["#ffffff"]);
add("a frame that comes after the setting changed has the new one", "", "<div id=o></div>",
  async () => { await dim(0); $("#o").innerHTML = '<iframe sandbox src="/white" style="position:absolute;left:0;top:0;width:200px;height:150px;border:0"></iframe>'; await sleep(700); const o = await screen([[100, 100]]); await dim(40); $("#o").innerHTML = $("#o").innerHTML; await sleep(700); return [...o, ...await screen([[100, 100]])]; }, ["#ffffff", "#999999"], { only: "app" });
add("a page opened with dimming off is dimmed when it is turned on, and its frames", "", frame('src="//localhost:PORT/white"'), async () => { const o = await screen([[100, 100], [400, 300]]); await dim(30); return [...o, ...await screen([[100, 100], [400, 300]])]; }, ["#ffffff", "#ffffff", "#b3b3b3", "#b3b3b3"], { level: 0, only: "app" });
add("a page that is gone back to follows", "", frame('src="//localhost:PORT/white"'),
  async () => { if (!sessionStorage.gone) { sessionStorage.gone = 1; location.href = "/back"; } await sleep(4000); delete sessionStorage.gone; await dim(0); return screen([[100, 100], [400, 300]]); }, ["#ffffff", "#ffffff"]);
add("a light frame without a background, on a dark page, has a white canvas", ":root{color-scheme:dark}body{background:#111}", frame('src="/clear"'), async () => screen([[100, 100], [400, 300]]), ["#b3b3b3", "#111111"]);
add("...also of another site", ":root{color-scheme:dark}body{background:#111}", frame('src="//localhost:PORT/clear"'), async () => screen([[100, 100], [400, 300]]), ["#b3b3b3", "#111111"], { only: "chromium" });
add("no white in a new tab while its page is slow to come", "", "", async () => { await ask({ tab: "/slow" }); }, ["#b3b3b3"], { only: "app", then: { wait: 1500, points: [[300, 300]] } });

// --- the page's own values
add("a highlight that is put back", "", `<div id=b style="background-color:#fafafa">row</div>`,
  async () => {
    const start = [color("#b"), color(document.body)];
    for (let i = 0; i < 3; i++) for (const e of [$("#b"), document.body]) { const old = e.style.backgroundColor; e.style.backgroundColor = "yellow"; await sleep(120); e.style.backgroundColor = old; await sleep(120); }
    const same = color("#b") === start[0] && color(document.body) === start[1]; await dim(0); return [same, color("#b"), color(document.body)];
  }, [true, "rgb(250, 250, 250)", WHITE]);
add("a color the page sets with !important", "", `<div id=a style="background:#fff">x</div>`,
  async () => { $("#a").style.setProperty("background-color", "#0000c0", "important"); document.body.style.setProperty("background-color", "#111", "important"); await sleep(400); const on = [color("#a"), color(document.body)]; await dim(0); return [...on, color("#a"), color(document.body)]; },
  ["rgb(0, 0, 192)", "rgb(17, 17, 17)", "rgb(0, 0, 192)", "rgb(17, 17, 17)"]);
add("background: var() with a picture after it, inline", "", `<div id=a style="background:var(--no,#fff);background-image:linear-gradient(#fff,#eee)">x</div>`,
  async () => { const on = color("#a"); await dim(0); return [on, color("#a"), /255, 255, 255.*238, 238, 238/.test(getComputedStyle($("#a")).backgroundImage)]; }, [DIM, WHITE, true]);
add("no empty style attribute stays behind", ".k{background:#fff}", `<div id=a class=k>x</div>`, async () => { await dim(0); return [$("#a").outerHTML, document.body.hasAttribute("style")]; }, ['<div id="a" class="k">x</div>', false]);
add("something that was away while dimming was turned off", "", `<div id=p><div id=a style="background:#fff">x</div></div><div id=c></div>`,
  async () => { $("#c").attachShadow({ mode: "open" }).innerHTML = '<div style="background:#fff">x</div>'; const a = $("#a"), c = $("#c"), i = c.shadowRoot.firstChild; c.className = "x"; await sleep(300); const on = color(i); a.remove(); c.remove(); const s = document.createElement("style"); s.textContent = ".q{color:red}"; document.head.append(s); await sleep(600); await dim(0); $("#p").append(a, c); await sleep(200); return [on, color(a), color(i)]; }, [DIM, WHITE, WHITE]);
add("something that was away while the strength was changed", "", `<div id=a style="background:#fff">x</div>`, async () => { const a = $("#a"); a.remove(); await dim(40); document.body.append(a); await sleep(200); return color(a); }, "rgb(153, 153, 153)");
add("a part of an editor that can't be edited", "", `<div id=e contenteditable><figure contenteditable=false style="background:#fff"><b style="background:#eee">w</b></figure></div>`, async () => /179|data-wl/.test($("#e").innerHTML), false);
add("a frame that becomes an editor (designMode)", "", frame(srcdoc("<p style='background:#fff'>a <span style='background:#eee'>b</span></p>")), async () => { const d = $("#f").contentDocument, was = /data-wl/.test(d.body.innerHTML); d.designMode = "on"; await sleep(2500); return [was, /179|data-wl/.test(d.body.innerHTML)]; }, [true, false]);

// --- fades of the site's
const LONG = "*{transition:all .3s}";
add("plain fields don't get darker each time", LONG, `<div id=w><input type=checkbox id=a><input id=b><button id=c>x</button></div>`,
  async () => { const look = () => ["#a", "#b", "#c"].map((q) => color(q) + getComputedStyle($(q)).filter + getComputedStyle($(q)).borderTopColor).join(); await sleep(500); const start = look(); for (let i = 0; i < 4; i++) { $("#w").className = "x" + i; await sleep(450); } return [look() === start, color("#b")]; }, [true, DIM]);
add("a white inner shadow doesn't get darker each time", "input{border:0;background:#fff;box-shadow:0 0 0 1000px #fff inset;transition:box-shadow .3s}", "<input id=a>",
  async () => { const look = () => getComputedStyle($("#a")).boxShadow; await sleep(300); const start = look(); for (let i = 0; i < 3; i++) { $("#a").focus(); await sleep(400); $("#a").blur(); await sleep(400); } return [look() === start, /179, 179, 179/.test(start)]; }, [true, true]);
add("a ::before that fades doesn't get darker each time", "#a::before{content:'';display:block;width:100px;height:50px;background:#fff;transition:background-color .3s}", "<div id=a></div>",
  async () => { for (let i = 0; i < 3; i++) { await mouse(20, 20); await mouse(300, 300); $("#a").className = "x" + i; await sleep(400); } return color("#a", "::before"); }, DIM);
add("Dim images: a grey picture that gets its colors", "img{width:100px;height:80px;filter:grayscale(1);transition:filter .3s}img.h{filter:none}", "<img id=a src=/red.svg>",
  async () => { const look = () => getComputedStyle($("#a")).filter, o = []; for (let i = 0; i < 2; i++) { $("#a").className = "h"; await sleep(600); o.push(look()); $("#a").className = ""; await sleep(600); o.push(look()); } return o; }, Array(2).fill(["brightness(0.7)", "grayscale(1) brightness(0.7)"]).flat(), { media: true });
const OVERLAY = "#o{transition:opacity .5s;background:#222;width:100px;height:100px}#o.x{opacity:0}";
for (const [what, run] of [["a <style> is removed", async () => $("#s").remove()], ["a variable is set", async () => document.documentElement.style.setProperty("--accent", "#ff0000")], ["the window changes size", async () => dispatchEvent(new Event("resize"))], ["a <style> is added", async () => document.head.append(document.createElement("style"))]]) {
  add("a fade that the site waits for goes on when " + what, OVERLAY, "<div id=o></div><style id=s>.zz{color:red}</style>",
    `async()=>{await sleep(500);let end="never";$("#o").addEventListener("transitionend",()=>{end="ended"});$("#o").className="x";await sleep(60);await (${run})();await sleep(1200);return end}`, "ended");
}
add("a fade of the site's isn't cut short by new content", "#a{transition:background-color 1s;background:#111;width:50px;height:50px}#a.x{background:#fff}", "<div id=a></div>",
  async () => { await sleep(300); const t = performance.now(), end = new Promise((r) => { $("#a").addEventListener("transitionend", () => r(performance.now() - t)); setTimeout(() => r(0), 3000); }); $("#a").className = "x"; document.body.append(document.createElement("p")); return (await end) > 700; }, true);
add("the mouse over something starts no fade that isn't the site's", "#a{transition:background-color .2s;background:#fff;width:100px;height:50px}", "<div id=a></div>",
  async () => { let n = 0; await sleep(300); ["transitionrun", "transitioncancel"].forEach((k) => $("#a").addEventListener(k, () => n++)); for (let i = 0; i < 3; i++) { await mouse(20, 20); await mouse(300, 300); } return n; }, 0);

// --- what is where, and the mouse
add("a label over a plain field stays over it, and a menu over a button", "#w{position:relative;height:40px}label{position:absolute;left:5px;top:5px;width:60px;height:20px}#i{width:200px;height:30px;margin:0}#m{position:absolute;left:0;top:100px;width:200px;height:100px;background:#fff}#b{position:static;margin-top:80px}",
  "<div id=w><label id=l>Name</label><input id=i></div><div id=m>menu</div><button id=b>Send</button><input type=checkbox id=c>",
  async () => ["#i", "#b", "#c"].map((q) => { const r = $(q).getBoundingClientRect(); return document.elementFromPoint(r.left + 12, r.top + 8).id; }), ["l", "m", "m"]);
add("a plain button looks the same after a click", "", `<button id=b style="position:absolute;left:10px;top:10px;width:100px;height:40px">x</button>`,
  async () => { const look = () => color("#b") + getComputedStyle($("#b")).borderTopStyle, start = look(); await mouse(50, 30); await mouse(50, 30, "down"); const held = look(); await mouse(50, 30, "up"); return [held === start, look() === start]; }, [true, true]);
add("a row is as it was when the mouse leaves the page", "#r{height:60px;background:#fff}#r:hover{background:#def}", "<div id=r></div>",
  async () => { const start = color("#r"); await mouse(100, 20); const over = color("#r"); await mouse(100, -40); return [start, over !== start && over !== "rgb(221, 238, 255)", color("#r")]; }, [DIM, true, DIM], { only: "app" });
add("adopted stylesheets that the site sets later", "#a::before{content:'';display:block;width:100px;height:50px;background:#fff}", "<div id=a></div>",
  async () => { document.adoptedStyleSheets = [new CSSStyleSheet()]; await sleep(2500); return color("#a", "::before"); }, DIM);

// --- pages that change all the time
add("a dark look chosen while the page writes its scroll position on <html>", ".c{background:#fff}html.n body,html.n .c{background:#111}", '<div class="c">x</div>'.repeat(200),
  async () => {
    const h = document.documentElement, took = [];
    for (let k = 0; k < 6; k++) {
      for (let i = 0; i < 60; i++) { h.setAttribute("data-scroll", i); await frames(1); }
      h.className = k % 2 ? "" : "n"; const t = performance.now(), want = k % 2 ? "rgb(179, 179, 179)" : "rgb(17, 17, 17)";
      while (performance.now() - t < 3000) { await frames(1); await sleep(0); if ([...document.querySelectorAll("body,.c")].every((e) => color(e) === want)) break; }
      took.push(Math.round(performance.now() - t));
    }
    return took.sort((a, b) => a - b)[2];
  }, within(250));
const always = (js) => `(()=>{let k=0;const f=()=>{k++;${js};if(k<1e6)requestAnimationFrame(f)};f();return ()=>{k=1e9}})()`;
add("a page that animates the color of <body> isn't checked as a whole each time", CARD, cards(400),
  `async()=>{const c=watchChanges($("main")),end=${always('document.body.style.backgroundColor="hsl("+(k%360)+",60%,90%)"')};await sleep(2000);let bright=0;for(let i=0;i<30;i++){await new Promise((r)=>requestAnimationFrame(()=>Promise.resolve().then(()=>Promise.resolve()).then(r)));if(!/^rgb\\(1\\d\\d/.test(color(document.body)))bright++}end();return [c.n,bright<5]}`, [0, true]);
add("...nor one that animates a color in a variable on <html>, but its theme is still followed", CARD + ":root{--bg:#fff}body{background:var(--bg)}#x{background:var(--a);height:9px}", "<p id=x></p>" + cards(100),
  `async()=>{const end=${always('document.documentElement.style.setProperty("--a","rgb("+(k%255)+",120,200)")')};await sleep(1500);const c=watchChanges($("main"));await sleep(1500);const n=c.n;document.documentElement.style.setProperty("--bg","#111");await sleep(500);const dark=color(document.body);end();return [n,dark]}`, [0, "rgb(17, 17, 17)"]);
add("...nor one with parts that pulse", CARD + "@keyframes p{from{background-color:#fff}to{background-color:#ddd}}.p{animation:p 1s infinite alternate;height:10px}", '<div class="p"></div>'.repeat(20) + cards(400),
  `async()=>{const end=${always('document.documentElement.setAttribute("data-scroll",k)')};await sleep(1000);let checks=0;const t=$("main").lastChild,o=new MutationObserver((m)=>{checks+=m.length});o.observe(t,{attributes:true,attributeFilter:["data-wl-dim"]});await sleep(2500);end();return checks}`, within(12));
add("dimming and undimming <body> doesn't make the browser style all that is in it again", CARD, cards(3000) + "<input placeholder=a>",
  async () => { await sleep(500); const time = (a) => { const t = performance.now(); for (let i = 0; i < 40; i++) { document.body.toggleAttribute(a); void document.body.offsetWidth; } return performance.now() - t; }; time("data-x"); return Math.round(Math.max(time("data-wl-dim"), time("data-wl-dim-p")) - time("data-x")); }, within(80), { only: "chromium" });
add("a ::before with another color each time leaves no rules behind", ".g::before{content:'';display:block;height:5px;background:var(--c)}", "<main id=m></main>",
  async () => { for (let i = 0; i < 700; i++) { m.innerHTML = `<div class="g" style="--c:rgb(${200 + i % 50},${200 + (i / 50 | 0)},200)"></div>`; await frames(1); } return [document.adoptedStyleSheets.reduce((n, s) => n + s.cssRules.length, 0) <= 230, /^rgb\(1/.test(color(m.firstChild, "::before"))]; }, [true, true]);
add("colors that are animated are left alone until that is over", ".x{height:5px;background:#eee}", '<div class="x"></div>'.repeat(50),
  `async()=>{const b=[...document.querySelectorAll(".x")],end=${always('for(const e of b)e.style.backgroundColor="rgb("+(200+k%50)+",220,220)"')};await sleep(2500);const c=watchChanges(document.body);await sleep(800);const n=c.n;end();await sleep(1500);return [n,/^rgb\\(1\\d\\d, 1\\d\\d/.test(color(b[0]))]}`, [0, true]);
add("a color set on something that is being moved", "", '<div id=a style="background:#eee;width:50px;height:50px"></div>',
  `async()=>{const end=${always('$("#a").style.transform="translateX("+(k%50)+"px)"')};await sleep(800);$("#a").style.backgroundColor="#fff";await sleep(1200);end();return color("#a")}`, DIM);
add("web components that the page removed are not kept", "", "<main id=m></main>",
  async () => { const go = async (n) => { for (let i = 0; i < n; i++) { for (let j = 0; j < 20; j++) { const e = document.createElement("div"); e.attachShadow({ mode: "open" }).innerHTML = "<div style='background:#fafafa'><p>a</p></div>"; m.append(e); } while (m.childElementCount > 40) m.firstChild.remove(); await frames(1); } await sleep(1600); return nodes(); }; const a = await go(50), b = await go(100); return b - a; }, within(1500), { only: "chromium" });
add("...nor what comes and goes while the tab is out of sight", "", "<main id=m></main>",
  async () => { const go = async (n) => { for (let i = 0; i < n; i++) { for (let j = 0; j < 2000; j++) { const e = document.createElement("div"); e.style.background = "#fff"; m.append(e); } while (m.childElementCount > 40) m.firstChild.remove(); await sleep(5); } await sleep(1200); return nodes(); }; const start = await nodes(); await hide(true); const grew = (await go(4)) - start; await hide(false); await sleep(600); return [document.hidden, grew < 3000, color(m.lastChild)]; }, [false, true, DIM], { only: "chromium" });

// --- looks that change in other ways
add("a part that was away while the site turned dark", ".c{height:60px;background:#fff}html.n body,html.n .c{background:#111}", "<div id=p><div id=a class=c>a</div></div>",
  async () => { const a = $("#a"), on = color(a); a.remove(); document.documentElement.className = "n"; await sleep(900); $("#p").append(a); await sleep(400); return [on, color(a)]; }, [DIM, "rgb(17, 17, 17)"]);
add("...or while only its own kind turned dark", ".c{height:60px;background:#fff}html.n .c{background:#111}", "<div id=p><div id=a class=c>a</div></div>",
  async () => { const a = $("#a"), on = color(a); a.remove(); document.documentElement.className = "n"; await sleep(900); $("#p").append(a); await sleep(400); return [on, color(a)]; }, [DIM, "rgb(17, 17, 17)"]);
add("a dark look chosen with color-scheme in the style of <html>", ":root{color-scheme:light}body{background:light-dark(#fff,#111)}#a{height:60px;background:light-dark(#fafafa,#222)}", "<div id=a>a</div>",
  async () => { const h = document.documentElement, on = color("#a"); h.style.colorScheme = "dark"; await sleep(700); const dark = [color(document.body), color("#a")]; h.style.colorScheme = ""; await sleep(700); return [on === color("#a"), ...dark, color(document.body)]; }, [true, "rgb(17, 17, 17)", "rgb(34, 34, 34)", DIM]);
add("a dark look made with a filter in the style of <html>", "html{background:#fff}#a{height:60px;background:#fff}", "<div id=a></div>",
  async () => { document.documentElement.style.filter = "invert(1)"; await sleep(800); const o = await screen([[300, 30], [300, 300]]); document.documentElement.style.filter = ""; await sleep(800); return [...o, ...await screen([[300, 30], [300, 300]])]; }, ["#000000", "#000000", "#b3b3b3", "#b3b3b3"]);
add("a filter on <html> that inverts nothing isn't a reason to check the page", CARD, cards(100),
  `async()=>{const c=watchChanges($("main")),end=${always('document.documentElement.style.filter="blur("+(k%3)+"px)"')};await sleep(1500);end();return c.n}`, 0);
add("an animation that ends on a light color", "@keyframes k{from{background-color:#111}to{background-color:#fff}}.a{height:60px;background:#111;animation:k .4s 1.2s forwards}", "<div id=a class=a></div><div id=h></div>",
  async () => { const r = $("#h").attachShadow({ mode: "open" }); r.innerHTML = "<style>@keyframes k{from{background-color:#111}to{background-color:#fff}}.a{height:60px;background:#111;animation:k .4s 1.2s forwards}</style><div class=a></div>"; $("#h").className = "x"; await sleep(2500); return [color("#a"), color(r.lastChild)]; }, [DIM, DIM]);
add("the mouse over a row that gets a look for it with a class, and with a <style>", "#r{height:60px;background:#fff}.k #r:hover{background:#def}", "<div id=o><div id=r><b>a</b></div></div>",
  async () => { const o = []; const go = async () => { await mouse(100, 30); o.push(color("#r")); await mouse(100, 300); }; await go(); await go(); $("#o").className = "k"; await sleep(200); await go(); $("#o").className = ""; await sleep(200); await go(); const s = document.createElement("style"); s.textContent = "#r:hover{background:#fdd}"; document.head.append(s); await sleep(700); await go(); return o.map((c) => c === "rgb(179, 179, 179)" ? 0 : /^rgb\(1/.test(c) ? 1 : c); }, [0, 0, 1, 0, 1]);
add("...and over something in a row, after the row itself", "#r{height:60px;background:#fff}#i{display:block;width:100px;height:60px;background:#fff}#i:hover{background:#def}", "<div id=r><b id=i>a</b></div>",
  async () => { const o = []; await mouse(400, 30); o.push(color("#i")); await mouse(400, 300); await mouse(50, 300); await mouse(50, 30); o.push(color("#i") !== "rgb(179, 179, 179)" && /^rgb\(1/.test(color("#i"))); return o; }, [DIM, true]);
// (which of them have another color than when the mouse is elsewhere)
const LIT = (q) => `async()=>{const o=[],at=async(x,y)=>{await mouse(x,y);o.push([...document.querySelectorAll("${q}")].slice(0,6).map((e)=>color(e)==="${DIM}"?".":"H").join(""))};`, GOES_DOWN = "for(let k=0;k<4;k++)await at(100,65+30*k);await at(500,400);return o}";
const MENU = "#m{list-style:none;margin:0;padding:0;position:absolute;left:50px;top:50px;width:200px;background:#fff}#m li{height:30px;background:#fff}#m li:hover{background:#def}", menu = (n) => "<ul id=m>" + "<li>x</li>".repeat(n) + "</ul>";
const ONE_BY_ONE = ["H.....", ".H....", "..H...", "...H..", "......"];
add("the mouse in a small menu lights one row at a time", MENU, menu(6), LIT("li") + "await mouse(500,400);" + GOES_DOWN, ONE_BY_ONE);
add("...also when it comes from the edge of the page", MENU, menu(6), LIT("li") + GOES_DOWN, ONE_BY_ONE);
add("...and in a long list", MENU, menu(200), LIT("li") + "await mouse(500,400);" + GOES_DOWN, ONE_BY_ONE);
add("the mouse in a small bar lights one button at a time, and none next to them", "#m{position:absolute;left:50px;top:50px;background:#fff;padding:10px;display:flex}button{width:60px;height:30px;border:0;background:#fff}button:hover{background:#def}", "<div id=m>" + "<button>x</button>".repeat(6) + "</div>",
  LIT("button") + "await mouse(500,400);for(let k=0;k<4;k++)await at(80+60*k,75);await at(52,52);await at(500,400);return o}", [...ONE_BY_ONE, "......"]);
add("the mouse on a row that lights something in it, until it leaves the row", "#m{position:absolute;left:50px;top:50px;width:300px;background:#fff}#m b{display:inline-block;width:60px;height:30px;background:#fff}#m:hover #t{background:#def}", "<div id=m><b>a</b><b>b</b><b id=t>c</b></div>",
  LIT("b") + "await mouse(500,400);await at(80,65);await at(140,65);await at(300,65);await at(500,400);return o}", ["..H", "..H", "..H", "..."]);
add("the mouse over something for which a script has added a rule since", "#r{height:60px;background:#fff}", "<div id=r>a</div>",
  async () => { const o = [], go = async () => { await mouse(20, 20); o.push(/^rgb\(1/.test(color("#r")) && color("#r") !== "rgb(179, 179, 179)"); await mouse(300, 300); }; await go(); document.styleSheets[0].insertRule("#r:hover{background:#def}", 0); await go(); return o; }, [false, true]);

// --- plain fields: how dark the text gets (the darkest of many points), and what stays white
const FIELD = "input,select{position:absolute;left:10px;font:bold 50px sans-serif;width:500px;height:80px;margin:0}";
const darkest = (y) => // (of the first letter: a date has black lines between its parts)
   `Math.min(...(await screen([...Array(1200).keys()].map((i)=>[16+(i%40),${y}+25+Math.floor(i/40)]))).map((c)=>parseInt(c.slice(1,3),16)))`;
add("what a plain field says while it is empty can be read", FIELD, `<input id=a placeholder=MMMMMMMM style="top:10px"><input id=b type=date style="top:110px">`,
  `async()=>[${darkest(10)}<130,${darkest(110)}<130,color("#a")]`, [true, true, DIM]);
add("a plain <select> and the arrows of a number are not white", FIELD, `<select id=a style="top:10px"><option>a</select><input id=b type=number style="top:110px">`,
  async () => { const p = []; for (let x = 60; x < 505; x += 3) for (const y of [24, 50, 75, 124, 150, 175]) p.push([x, y]); await mouse(300, 150); await mouse(700, 400); const c = (await screen(p)).map((x) => parseInt(x.slice(1, 3), 16)); return Math.max(...c) < 200; }, true);
add("a plain <select> keeps its size, also when it is checked again and again", "*{transition:all .3s}", ["", "font-size:50px", "direction:rtl", "padding:10px 20px", "line-height:3", "border-width:3px", "width:300px;height:80px", "height:18px", "max-height:20px", "height:24px;box-sizing:content-box"].map((s) => `<select style="${s}"><option>abc</select>`).join("<br>"),
  async () => { const sizes = () => [...document.querySelectorAll("select")].map((e) => e.offsetWidth + "x" + e.offsetHeight).join(); await sleep(400); const on = sizes(); for (let i = 0; i < 4; i++) { document.body.className = "x" + i; await sleep(450); } const later = sizes(); await dim(0); await sleep(500); return [on === sizes(), later === sizes()]; }, [true, true]);
const LOW = ["", "height:18px", "height:20px", "height:22px", "height:24px", "width:60px;height:20px", "height:22px;font-size:12px", "max-height:20px", "height:40px"];
add("the text of a plain <select> is not cut off, however low that is", "select{position:absolute;top:10px;margin:0;width:90px}", LOW.map((s, i) => `<select style="left:${10 + 100 * i}px;${s}"><option>gMp</select>`).join(""),
  // (in how many rows of pixels each has text, as against what the browser draws by itself)
  async () => { const all = [...document.querySelectorAll("select")], p = []; all.forEach((e, i) => { for (let y = 1; y < e.offsetHeight - 1; y++) for (let x = 4; x < 34; x++) p.push([10 + 100 * i + x, 10 + y, i]); }); const rows = async () => { const c = await screen(p.map((q) => q.slice(0, 2))), n = all.map(() => new Set()); c.forEach((v, k) => { if (parseInt(v.slice(1, 3), 16) < 110) n[p[k][2]].add(p[k][1]); }); return n.map((r) => r.size); }; await mouse(700, 400); const on = await rows(); await dim(0); return [on, await rows()]; },
  ([on, off]) => on.length === 9 && on.every((n, i) => n >= off[i]));

// --- memory: frames that the page has removed, or that load again and again (in MB). It goes up
// and down all the time, so what is compared is the lowest at two times, both after a start-up.
const comeAndGo = (attrs) => `async()=>{const go=async(n)=>{for(let i=0;i<n;i++){document.querySelectorAll("iframe").forEach((f)=>f.remove());for(let j=0;j<5;j++){const f=document.createElement("iframe");${attrs};document.body.append(f)}await sleep(60)}};const low=async()=>{let m=1e9;for(let i=0;i<8;i++){m=Math.min(m,await memory());await go(3)}return m};await go(80);const start=await low();await go(140);return (await low())-start}`;
add("frames that the page removed are not kept", "", "", comeAndGo(`f.srcdoc="<body style='background:#fff'><p>x"`), within(100), { only: "app" });
add("...nor those in which no script may run", "", "", comeAndGo(`f.sandbox="";f.srcdoc="<body style='background:#fff'><p>x"`), within(100), { only: "app" });
add("...nor with dimming off", "", "", comeAndGo(`f.srcdoc="<body style='background:#fff'><p>x"`), within(100), { only: "app", level: 0 });
add("...nor what a frame had before it loaded again", "", frame(""),
  async () => { const go = async (n) => { for (let i = 0; i < n; i++) { $("#f").src = "//localhost:PORT/ad?" + i; await sleep(120); } }; await go(20); const start = await memory(); await go(120); return (await memory()) - start; }, within(100), { only: "app" });
add("many frames that stay all follow", "", '<iframe src="//localhost:PORT/white" style="border:0;width:50px;height:50px;float:left"></iframe>'.repeat(60),
  async () => { const at = [...Array(60).keys()].map((i) => [25 + (i % 20) * 50, 25 + Math.floor(i / 20) * 50]); await sleep(2500); const count = async () => { const n = {}; for (const c of await screen(at)) n[c] = (n[c] || 0) + 1; return n; }; const o = [await count()]; await dim(0); await sleep(500); o.push(await count()); return o; }, [{ "#b3b3b3": 60 }, { "#ffffff": 60 }]);

module.exports = { changes: list };
