// The kinds of pages that dim-pages.js opens, and the colors that must be on the screen
// with dimming at 30%. Each is as small as it can be.
//
//   html      the page (or `body` with `type`, for something that isn't a web page)
//   points    [x, y, color] on the page. DIM is what white becomes.
//             "canvas" is anything dark, "plain" anything from light gray to what DIM is.
//   options   headers, dark (the system's dark look), media ("Dim images and videos"),
//             at (look after so many ms instead of 1200), parts (sent [ms, text] at a time),
//             hover ([x, y] of the mouse), size ([w, h] to resize the window to, Chromium only),
//             only ("chromium" or "app"), off (turn dimming off before looking)
const DIM = "#b3b3b3", WHITE = "#ffffff", BLACK = "#111111", RED = "#ff0033", BLUE = "#0000c0";
const page = (css, body, head = "") => `<!doctype html><html><head><meta charset="utf-8"><title>dim</title>${head}<style>body{margin:0}.b{position:absolute;width:100px;height:80px}${css}</style></head><body>${body}</body></html>`;
const box = (x, y, more = "", inner = "") => `<div class="b" style="left:${x}px;top:${y}px" ${more}>${inner}</div>`;
const doc = (inner) => "data:text/html," + encodeURIComponent(inner);
const later = (js, ms = 700) => `<script>setTimeout(function(){${js}},${ms})</script>`;
const cases = [];
const add = (name, html, points, options = {}) => cases.push({ name, html, points, ...options });

// --- where the background is
add("plain page without any style", "<!doctype html><title>x</title>hello", [[300, 200, DIM]]);
add("background on <html>", page("html{background:#fff}", ""), [[300, 200, DIM]]);
add("background on <body>", page("body{background:#fff}", ""), [[300, 200, DIM]]);
add("background on a full-size wrapper", page("body{background:#111}#w{background:#fff;min-height:100vh}", '<div id="w"></div>'), [[300, 200, DIM]]);
add("quirks page with bgcolor and tables", '<html><body bgcolor="#ffffff" style="margin:0"><table bgcolor="#eeeeee" width=200 height=100 cellspacing=0><tr><td>a</table></body></html>', [[150, 50, "#a7a7a7"], [400, 300, DIM]]);
add("dark gradient on <body>, shorter than the window", page("body{background:linear-gradient(#111,#111);height:100px}", ""), [[300, 50, BLACK], [300, 400, BLACK]]);
add("fixed and sticky headers", page(".f{position:fixed;top:0;height:40px;width:100%;background:#fff}.s{position:sticky;top:40px;height:40px;background:rgba(255,255,255,.9)}body{background:#111;height:3000px}", '<div class="f"></div><div class="s"></div>' + later("scrollTo(0,900)", 200)), [[300, 20, DIM], [300, 60, "#a3a3a3"]]);

// --- pages that are dark already
add("dark page", page("body{background:#111;color:#eee}", ""), [[300, 200, BLACK]]);
add("color-scheme: dark in the style", page(":root{color-scheme:dark}", ""), [[300, 200, "canvas"]]);
add("color-scheme dark in a <meta>", page("", "", '<meta name="color-scheme" content="dark">'), [[300, 200, "canvas"]]);
add("prefers-color-scheme page, dark system", page("body{background:#fff}@media(prefers-color-scheme:dark){body{background:#111}}", ""), [[300, 200, BLACK]], { dark: true });
add("<meta> light dark, dark system", page("", "", '<meta name="color-scheme" content="light dark">'), [[300, 200, "canvas"]], { dark: true });
add("<meta> light dark, light system", page("", "", '<meta name="color-scheme" content="light dark">'), [[300, 200, DIM]]);
add("made dark by an invert filter", page("html{background:#fff;filter:invert(1)}body{background:#fff}", ""), [[300, 200, "#000000"]]);
add("the system turns dark while the page is open", page("body{background:#fff}.b{background:#fff}@media(prefers-color-scheme:dark){body,.b{background:#111}}", box(10, 10)), [[50, 50, BLACK], [300, 200, BLACK]], { turnsDark: true });

// --- frames
const frame = (src, css = "") => `<iframe style="position:absolute;left:0;top:0;width:200px;height:150px;border:0;${css}" ${src}></iframe>`;
const srcdoc = (h) => `srcdoc="${h.replace(/&/g, "&amp;").replace(/"/g, "&quot;")}"`;
add("white frame, same site", page("body{background:#111}", frame('src="/white"')), [[100, 100, DIM]]);
add("white frame, other site", page("body{background:#111}", frame('src="//localhost:PORT/white"')), [[100, 100, DIM]]);
add("white frame with srcdoc", page("body{background:#111}", frame(srcdoc("<body style='background:#fff'>"))), [[100, 100, DIM]]);
add("see-through frame on a dark page", page("body{background:#111}", frame('src="/clear"')), [[100, 100, BLACK]]);
add("see-through frame with a white background of its own", page("body{background:#111}", frame('src="/clear"', "background:#fff")), [[100, 100, DIM]]);
add("frame in a frame, added late", page("body{background:#111}", later("var f=document.createElement('iframe');f.src='//localhost:PORT/nest';f.style.cssText='position:absolute;left:0;top:0;width:200px;height:150px;border:0';document.body.append(f)", 200)), [[100, 100, DIM]]);
add("dimming turned off also reaches frames", page("body{background:#111}", frame('src="//localhost:PORT/white"')), [[100, 100, WHITE]], { off: true });

// --- web components
const comp = (mode, late) => `<x-a></x-a><script>${late ? "setTimeout(function(){" : ""}customElements.define('x-a',class extends HTMLElement{constructor(){super();this.attachShadow({mode:'${mode}'}).innerHTML='<style>div{position:absolute;left:0;top:0;width:200px;height:100px;background:#fff}p{position:absolute;margin:0;left:0;top:100px;width:200px;height:100px}p::before{content:"";display:block;height:100px;background:#fff}</style><div></div><p></p>'}})${late ? "},600)" : ""}</script>`;
add("shadow DOM", page("body{background:#111}", comp("open")), [[100, 50, DIM], [100, 150, DIM]]);
add("shadow DOM, component defined late", page("body{background:#111}", comp("open", true)), [[100, 50, DIM], [100, 150, DIM]]);
add("shadow DOM, content added late", page("body{background:#111}", comp("open") + later("document.querySelector('x-a').shadowRoot.innerHTML='<div style=\"width:300px;height:200px;background:#fff\"></div>'")), [[250, 50, DIM]]);
add("shadow DOM, class changed on the host", page("body{background:#111}", "<x-b></x-b><script>customElements.define('x-b',class extends HTMLElement{constructor(){super();this.attachShadow({mode:'open'}).innerHTML='<style>div{width:200px;height:100px;background:#fff}:host(.d) div{background:#111}</style><div></div>'}})</script>" + later("document.querySelector('x-b').className='d'")), [[100, 50, BLACK]]);
add("shadow DOM in shadow DOM", page("body{background:#111}", "<div id=o></div><script>var r=o.attachShadow({mode:'open'});r.innerHTML='<p id=i></p>';r.getElementById('i').attachShadow({mode:'open'}).innerHTML='<div style=\"position:absolute;left:0;top:0;width:200px;height:100px;background:#fff\"></div>'</script>"), [[100, 50, DIM]]);
add("slotted content", page("body{background:#111}.b{background:#fff}", "<div id=o>" + box(0, 0) + "</div><script>o.attachShadow({mode:'open'}).innerHTML='<slot></slot>'</script>"), [[50, 40, DIM]]);

// --- pages that change after they loaded
add("content swapped after load", page("body{background:#111}.b{background:#fff}", "<div id=a></div>" + later(`a.innerHTML='${box(0, 0)}'`)), [[50, 40, DIM]]);
add("whole <body> replaced", page("", later("var b=document.createElement('body');b.style.background='#fff';document.body=b")), [[300, 200, DIM]]);
add("document.open and write", page("", later("document.open();document.write('<body style=\"margin:0;background:#111\"><div style=\"width:200px;height:100px;background:#fff\"></div>');document.close()")), [[100, 50, DIM], [400, 300, BLACK]]);
add("inline style: white after load", page("body{background:#111}", box(0, 0, "id=a") + later("a.style.background='#fff'")), [[50, 40, DIM]]);
add("inline style: dark after load", page("body{background:#111}", '<div id=a style="width:200px;height:100px;background:#fff"></div>' + later("a.style.backgroundColor='#0000c0'")), [[100, 50, BLUE]]);
add("whole style attribute rewritten", page("body{background:#111}", '<div id=a style="width:200px;height:100px;background:#fff"></div>' + later("a.setAttribute('style','width:200px;height:120px;background:#fff')")), [[100, 50, DIM]]);
const vars = "body,.b{background:var(--bg)}";
add("theme in CSS variables, by class", page(":root{--bg:#fff}.n{--bg:#111}" + vars, box(10, 10) + later("document.documentElement.className='n'")), [[50, 50, BLACK], [300, 200, BLACK]]);
add("theme in CSS variables, set inline: to dark", page(":root{--bg:#fff}" + vars, box(10, 10) + later("document.documentElement.style.setProperty('--bg','#111')")), [[50, 50, BLACK], [300, 200, BLACK]]);
add("theme in CSS variables, set inline: to light", page(":root{--bg:#111}" + vars, box(10, 10) + later("document.documentElement.style.setProperty('--bg','255 255 255');document.documentElement.style.setProperty('--bg','#fff')")), [[50, 50, DIM], [300, 200, DIM]]);
add("theme by turning a stylesheet off", page("body{background:#fff}.b{background:#fff}", box(10, 10) + later("d.media='all'"), '<link id="d" rel="stylesheet" media="not all" href="/dark.css">'), [[50, 50, BLACK], [300, 200, BLACK]]);
add("theme by removing a <style>", page("body{background:#111}", later("d.remove()"), "").replace("</head>", "<style id=d>html body{background:#fff}</style></head>"), [[300, 200, BLACK]]);
add("theme by adoptedStyleSheets", page("body{background:#111}.b::before{content:'';display:block;height:80px;background:#fff}", box(0, 0) + later("var s=new CSSStyleSheet();s.replaceSync('.zz{color:red}');document.adoptedStyleSheets=[s];document.body.append(document.createElement('p'))")), [[50, 40, DIM]]);
add("class on a wrapper makes what is in it light", page("body{background:#111}.on .b{background:#fff}", '<div id="w">' + box(0, 0) + "</div>" + later("w.className='on'")), [[50, 40, DIM]]);
add("hover makes a row light", page("body{background:#111}#r{height:100px}#r:hover{background:#fff}", '<div id="r"></div>'), [[300, 50, DIM]], { hover: [100, 50] });
add("hover makes the cells of a row light", page("body{background:#111}td{height:100px;width:200px}tr:hover td{background:#fff}", "<table cellspacing=0><tr><td><td></table>"), [[300, 50, DIM]], { hover: [100, 50] });
add("a tab made of a checked radio button", page("body{background:#111}#t{position:absolute;left:0;top:0;width:200px;height:100px}input:checked+#t{background:#fff}", '<input type=radio id=r><label id=t for=r></label>' + later("r.click()")), [[100, 80, DIM]]);
add("focus turns a field white", page("body{background:#111}#i{width:200px;height:100px;border:0;padding:0;background:#111;outline:0}#i:focus{background:#fff}", "<input id=i>" + later("i.focus()")), [[100, 80, DIM]]);
add("made light by a wider window", page("body{background:#111}@media(max-width:900px){body{background:#fff}}", ""), [[300, 200, DIM]], { size: [800, 700], only: "chromium" });

// --- how colors are set
add("!important in the page's style", page("html body .b{background:#fff!important}body{background:#111!important}", box(0, 0)), [[50, 40, DIM], [300, 200, BLACK]]);
add("!important inline", page(".b{background:#111!important}body{background:#111}", '<div class="b" style="left:0;top:0;background:#fff!important"></div>'), [[50, 40, DIM]]);
add("!important inline, dimmed and turned off", page(".b{background:#111!important}body{background:#111}", '<div class="b" style="left:0;top:0;background:#fff!important"></div>'), [[50, 40, WHITE]], { off: true });
add("inline background: var(), dimmed and turned off", page(":root{--c:#fff}body{background:#111}", '<div class="b" style="left:0;top:0;background:var(--c)"></div>'), [[50, 40, WHITE]], { off: true });
add("background: inherit is not dimmed twice", page("body{background:#111}#p{background:#fff;height:200px}#c{background:inherit;height:100px}", "<div id=p><div id=c></div></div>" + later("c.className='x'")), [[100, 50, DIM], [100, 150, DIM]]);
add("gradient", page("body{background:linear-gradient(90deg,#fff,#fff)}", ""), [[300, 200, DIM]]);
add("gradient over a picture", page("body{background:#111}.b{background:linear-gradient(#fff,#fff),url(/red.svg)}", box(0, 0)), [[50, 40, DIM]]);
add("background picture keeps its colors", page("body{background:#111}.b{background:url(/red.svg)}", box(0, 0)), [[50, 40, RED]]);
add("light text drawn with a gradient", page("body{background:#111}#t{background:linear-gradient(#fff,#fff);-webkit-background-clip:text;color:transparent;font:200px/150px monospace;height:150px;overflow:hidden}", '<div id="t">&#9608;&#9608;</div>'), [[60, 75, WHITE]]);
add("white band made with a shadow", page("body{background:#111}#b{margin:20px auto;width:100px;height:100px;background:#fff;box-shadow:0 0 0 100vmax #fff;clip-path:inset(0 -100vmax)}", "<div id=b></div>"), [[100, 70, DIM]]);

// --- pictures, video, drawings
add("pictures keep their colors", page("body{background:#fff}", '<img class="b" style="left:0;top:0" src="/red.svg"><svg class="b" style="left:120px;top:0"><rect width="100" height="80" fill="#ff0033"/></svg><canvas id=c class="b" style="left:240px;top:0" width=100 height=80></canvas><script>var x=c.getContext("2d");x.fillStyle="#fff";x.fillRect(0,0,100,80)</script>'), [[50, 40, RED], [170, 40, RED], [290, 40, WHITE], [500, 300, DIM]]);
add("WebGL page keeps its colors", page("body{background:#111}", '<canvas id=c width=300 height=200></canvas><script>var g=c.getContext("webgl",{preserveDrawingBuffer:true});if(g){g.clearColor(1,1,1,1);g.clear(g.COLOR_BUFFER_BIT)}else{c.style.background="#111";c.getContext("2d").fillStyle="#fff";c.getContext("2d").fillRect(0,0,300,200)}</script>'), [[100, 100, WHITE]]);
add("a page that is all <video>", page("html,body{height:100%;background:#000}video{width:100%;height:100%;background:#000}", "<video></video>"), [[300, 200, "#000000"]]);
add("Dim images: a picture", page("body{background:#111}", '<img class="b" style="left:0;top:0" src="/white.svg">'), [[50, 40, DIM]], { media: true });
add("Dim images: a picture the site inverts itself", page("body{background:#111}img{filter:invert(1)}", '<img class="b" style="left:0;top:0" src="/black.svg">'), [[50, 40, DIM]], { media: true });
add("Dim images: in shadow DOM", page("body{background:#111}", "<div id=o></div><script>o.attachShadow({mode:'open'}).innerHTML='<img src=\"/white.svg\" style=\"position:absolute;left:0;top:0;width:100px;height:80px\">'</script>"), [[50, 40, DIM]], { media: true });

// --- strict pages
const CSP = { "Content-Security-Policy": "default-src 'none'; style-src 'self'; img-src 'self'; script-src 'self'; require-trusted-types-for 'script'" };
const strict = '<!doctype html><title>x</title><link rel="stylesheet" href="/strict.css"><div class="b"></div><p class="c"></p><img src="/white.svg">';
add("strict Content-Security-Policy and Trusted Types", strict, [[50, 40, DIM], [150, 40, DIM], [500, 300, BLACK]], { headers: CSP });
add("strict policy: Dim images", strict, [[250, 40, DIM]], { headers: CSP, media: true });

// --- things that aren't web pages
add("plain text file", "", [[300, 200, DIM]], { type: "text/plain", body: "just text\n" });
add("picture opened by itself", "", [[20, 20, RED]], { type: "image/svg+xml", body: '<svg xmlns="http://www.w3.org/2000/svg" width="100" height="80"><rect width="100" height="80" fill="#ff0033"/></svg>' });
add("drawing opened by itself, white around it", "", [[600, 400, DIM]], { type: "image/svg+xml", body: '<svg xmlns="http://www.w3.org/2000/svg" width="100" height="80"><rect width="100" height="80" fill="#ff0033"/></svg>' });
add("XML file", "", [[600, 400, DIM]], { type: "application/xml", body: "<?xml version='1.0'?><a><b>text</b></a>" });
add("XML file with a style", "", [[100, 50, DIM], [600, 400, DIM]], { type: "application/xml", body: "<?xml version='1.0'?><?xml-stylesheet type='text/css' href='/xml.css'?><a><b>text</b></a>" });
add("XHTML page", "", [[50, 40, DIM], [150, 40, DIM], [600, 400, BLACK]], { type: "application/xhtml+xml", body: '<html xmlns="http://www.w3.org/1999/xhtml"><head><title>x</title><link rel="stylesheet" href="/strict.css"/></head><body><div class="b"></div><p class="c"></p></body></html>' });
// (after a dark page, so that one that stays there doesn't pass for it)
add("about:blank", "", [[300, 200, DIM]], { url: "about:blank" });
add("JSON file", "", [[600, 400, DIM]], { type: "application/json", body: '{"a":1}' });
add("data: page", "", [[50, 40, RED], [300, 200, DIM]], { url: doc("<body style='margin:0;background:#fff'><div style='width:100px;height:80px;background:%23ff0033'>".replace("%23", "#")), only: "chromium" }); // (WolfLite doesn't open these as a page)
add("frameset", "<html><frameset cols='50%,50%'><frame src='/white'><frame src='/white'></frameset></html>", [[100, 200, DIM]]);

// --- before the page is there (no flash)
// (WebKit waits with drawing until there is some text)
const TEXT = "<p style='position:absolute;top:400px;width:200px'>" + "some words ".repeat(60) + "</p>";
const slowEnd = [3000, "<p>end</p></body></html>"];
add("no white flash while the page is still coming", "", [[300, 300, DIM]], { at: 1500, parts: [[0, page("body{background:#fff}", "").replace("</body></html>", TEXT)], slowEnd] });
add("a dark page isn't touched while it is still coming", "", [[300, 300, BLACK]], { at: 1500, parts: [[0, page("body{background:#111}", "").replace("</body></html>", TEXT)], slowEnd] });
add("content that comes in pieces", "", [[50, 40, DIM], [300, 300, BLACK]], { at: 1500, parts: [[0, page("body{background:#111}.b{background:#fff}", "").replace("</body></html>", TEXT)], [500, box(0, 0)], slowEnd] });

// --- text, forms, languages
add("text keeps its color", page("body{background:#fff}#t{color:#0000c0;font:200px/150px monospace;height:150px;overflow:hidden}", '<div id="t">&#9608;&#9608;</div>'), [[60, 75, BLUE]]);
add("form fields", page("body{background:#111}textarea,input,select{position:absolute;left:0;width:200px;height:60px;border:1px solid #888;box-sizing:border-box}", '<textarea style="top:0"></textarea><input style="top:80px"><select style="top:160px;-webkit-appearance:none;background:#fff"><option>a</select>'), [[100, 45, DIM], [100, 125, DIM], [100, 205, DIM]]);
// (given a background, they would be drawn as boxes with thick dark edges)
add("plain fields keep the system's look", page("body{background:#fff}input,button{position:absolute;left:10px;width:200px;height:40px;margin:0}", '<input style="top:10px"><button style="top:60px"></button><script>onload=function(){[...document.querySelectorAll("input,button")].forEach(function(e){if(e.style.backgroundColor)document.body.style.background="#ff0033"})}</script>' + later("onload()")), [[100, 30, DIM], [100, 80, "plain"], [400, 300, DIM]]);
add("light field whose autofill color is painted over", page("body{background:#111}input{position:absolute;left:0;top:0;width:200px;height:60px;border:0;background:#fff;box-shadow:0 0 0 40px #fff inset}", "<input>"), [[100, 45, DIM]]);
add("right-to-left page", page("body{background:#fff;height:3000px}.b{background:#111}", box(0, 0), "").replace("<html>", '<html dir="rtl">'), [[50, 40, BLACK], [300, 200, DIM]]);
add("zoomed page", page("html{zoom:1.5}body{background:#fff}.b{background:#111}", box(0, 0)), [[75, 60, BLACK], [300, 300, DIM]]);
// What is written in an editor is saved or sent as it is in the page: our colors must not get in there.
add("text being edited is left as it is", page("body{background:#111}#r{position:absolute;left:0;top:0;width:200px;height:100px}", '<div id=e contenteditable style="position:absolute;top:200px"><span style="background:#fff">x</span></div><div id=r></div>' + later("r.style.background=/wl-dim|179/.test(e.innerHTML)?'#ff0033':'#0000c0'", 600)), [[100, 50, BLUE]]);
// Paper stays white: the page looks at its own colors at the moment it is printed.
add("printing", page("body{background:#fff}#r{position:absolute;left:0;top:0;width:200px;height:100px}", "<div id=r></div><script>addEventListener('beforeprint',function(){r.style.background=getComputedStyle(document.body).backgroundColor==='rgb(255, 255, 255)'?'#0000c0':'#ff0033'});setTimeout(function(){dispatchEvent(new Event('beforeprint'));dispatchEvent(new Event('afterprint'))},700)</script>"), [[100, 50, BLUE], [400, 300, DIM]]);

const files = {
  "/white": ["text/html", "<!doctype html><body style='background:#fff'>"],
  "/ad": ["text/html", "<!doctype html><body style='background:#fff'><script>var big=new Array(3e5).fill(1.5)</script>"],
  "/clear": ["text/html", "<!doctype html><body>"],
  "/nest": ["text/html", "<!doctype html><body style='margin:0;background:#111'><iframe src='//127.0.0.1:PORT/white' style='border:0;width:200px;height:150px'></iframe>"],
  "/dark.css": ["text/css", "html body,html .b{background:#111}"],
  "/strict.css": ["text/css", "body{margin:0;background:#111}.b,.c,img{position:absolute;margin:0;left:0;top:0;width:100px;height:80px}.b{background:#fff}.c{left:100px}.c::before{content:'';display:block;height:80px;background:#fff}img{left:200px}"],
  "/xml.css": ["text/css", "a{display:block}b{display:block;background:#fff;height:100px}"],
  "/red.svg": ["image/svg+xml", "<svg xmlns='http://www.w3.org/2000/svg' width='100' height='80'><rect width='100' height='80' fill='#ff0033'/></svg>"],
  "/white.svg": ["image/svg+xml", "<svg xmlns='http://www.w3.org/2000/svg' width='100' height='80'><rect width='100' height='80' fill='#fff'/></svg>"],
  "/black.svg": ["image/svg+xml", "<svg xmlns='http://www.w3.org/2000/svg' width='100' height='80'><rect width='100' height='80' fill='#000'/></svg>"],
};
module.exports = { cases, files };
