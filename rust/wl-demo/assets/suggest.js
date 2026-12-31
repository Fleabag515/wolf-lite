// Suggestions for an address and search box, shared by the toolbar and the start page.
//
// As you type, the site you are typing is completed inline and selected, so typing on
// replaces it and Backspace removes it. A list underneath shows what Enter will do,
// open tabs to switch to, search predictions from DuckDuckGo (when that setting is on)
// and pages from your history and bookmarks. Arrow keys move through the list, Enter
// opens, Escape closes it. Your history is matched on your computer (/api/suggest).
//
//   const s = WLSuggest(input, panel, { api, open(url), search(text), go(text), switchTab(id), changed(rect) });
//   input keydown handlers call s.key(event) first; it returns true when it used the key.
(function () {
  // What was typed or pasted, as the web address it is (with spaces encoded, a name in other letters as
  // xn--, and so on), or '' if it is something to search for.
  const onThisComputer = /^(localhost|127(\.\d+){1,3}|\[::1\])(:\d+)?([\/?#]|$)/i;
  const site = /^(localhost|\[[\da-f:.]+\]|[\p{L}\p{M}\p{N}_-]+(\.[\p{L}\p{M}\p{N}_-]+)+)(:\d+)?([\/?#]|$)/iu;
  const wlAddress = window.wlAddress = (text) => {
    let s = text.trim();
    if (!/^https?:\/\//i.test(s)) {
      if (!site.test(s) || /\s/.test(s)) return '';
      s = (onThisComputer.test(s) ? 'http://' : 'https://') + s;
    }
    try { return new URL(s).href; } catch { return ''; }
  };
  const shortUrl = (u) => String(u).replace(/^https?:\/\/(www\.)?/i, '').replace(/\/$/, '');
  const esc = (s) => String(s).replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));
  const icon = (n) => `<svg class="icon"><use href="/icons.svg#${n}"/></svg>`;
  const ICON = { search: 'search', visit: 'globe', tab: 'external', history: 'history', bookmark: 'star-fill' };

  window.WLSuggest = function (input, panel, o) {
    let typed = '';          // what you typed, without the inline completion
    let fill = null;         // the completion shown now: { text, url }
    let lastFill = null;     // the latest completion offered for what you typed
    let canFill = false;     // only while typing forward, never after Backspace
    let local = null, web = { q: '', items: [] }, rows = [], sel = -1;
    let askedLocal = 0, askedWeb = 0;

    function applyFill(f) {
      if (!f || f.text.length <= typed.length || f.text.slice(0, typed.length).toLowerCase() !== typed.toLowerCase()) return;
      input.value = typed + f.text.slice(typed.length);
      input.setSelectionRange(typed.length, input.value.length);
      fill = f;
    }
    const caretAtEnd = () => input.selectionStart === input.value.length && input.selectionEnd === input.value.length;

    input.addEventListener('input', (e) => {
      typed = input.value;
      sel = -1;
      fill = null;
      canFill = e.inputType === 'insertText' && caretAtEnd();
      // Typing the next letter of the completion keeps it on screen while the new answer comes.
      if (canFill) applyFill(lastFill);
      refresh();
    });
    input.addEventListener('blur', () => close());

    async function refresh() {
      const q = typed;
      if (!q.trim()) { lastFill = null; close(); return; }
      const n = ++askedLocal;
      let d;
      try { d = await o.api('/api/suggest?q=' + encodeURIComponent(q)); } catch { return; }
      if (n !== askedLocal || document.activeElement !== input) return;
      local = d;
      lastFill = d.autofill || null;
      if (canFill && !fill && input.value === typed && caretAtEnd()) applyFill(lastFill);
      if (fill && (!lastFill || lastFill.url !== fill.url)) {   // the completion changed or went away
        input.value = typed;
        fill = null;
        if (canFill) applyFill(lastFill);
      }
      render();
      if (!d.web) { web = { q, items: [] }; return; }
      const m = ++askedWeb;
      try {
        const w = await o.api('/api/suggest/web?q=' + encodeURIComponent(q));
        if (m !== askedWeb || typed !== q) return;
        web = { q, items: w.items || [] };
        render();
      } catch {}
    }

    function build() {
      const t = typed.trim(), out = [];
      if (fill) out.push({ kind: 'visit', text: shortUrl(fill.url), url: fill.url, hint: 'Open' });
      else if (wlAddress(t)) out.push({ kind: 'visit', text: t, url: wlAddress(t), hint: 'Open' });
      else out.push({ kind: 'search', text: t, sub: 'Search with DuckDuckGo', hint: 'Search', first: true });
      for (const x of (local && local.tabs) || []) out.push({ kind: 'tab', text: x.title, sub: shortUrl(x.url), url: x.url, tab: x.tab_id, hint: 'Switch to tab' });
      // Predictions for what you typed before still help while the new ones are on their way.
      const lower = t.toLowerCase();
      const preds = (web.q === typed ? web.items : web.items.filter((s) => s.toLowerCase().startsWith(lower) && s.length > t.length))
        .filter((s) => s.toLowerCase() !== lower).slice(0, 5);
      for (const s of preds) out.push({ kind: 'search', text: s, hint: 'Search' });
      for (const x of (local && local.pages) || []) out.push({ kind: x.kind, text: x.title, sub: shortUrl(x.url), url: x.url, hint: 'Open' });
      return out.slice(0, 10);
    }

    function label(r) {
      if (r.kind !== 'search' || r.first) return esc(r.text);
      // A prediction: what you typed in plain type, the rest in bold.
      const t = typed.trim();
      return r.text.toLowerCase().startsWith(t.toLowerCase())
        ? esc(r.text.slice(0, t.length)) + '<b>' + esc(r.text.slice(t.length)) + '</b>'
        : '<b>' + esc(r.text) + '</b>';
    }

    function render() {
      rows = build();
      if (sel >= rows.length) sel = -1;
      panel.innerHTML = rows.map((r, i) =>
        `<div class="sg-row${i === sel ? ' sel' : ''}" data-i="${i}" role="option" aria-selected="${i === sel}">${icon(ICON[r.kind] || 'globe')}` +
        `<span class="sg-text">${label(r)}</span>` +
        (r.sub ? `<span class="sg-sub">${esc(r.sub)}</span>` : '<span class="sg-sub"></span>') +
        `<span class="sg-hint">${esc(r.hint)}</span></div>`).join('');
      panel.hidden = !rows.length;
      report();
    }

    let reported = '';
    function report() {
      requestAnimationFrame(() => {
        const r = panel.hidden ? null : panel.getBoundingClientRect();
        const key = r ? [r.left, r.top, r.width, r.height].map(Math.round).join() : '';
        if (key === reported) return;
        reported = key;
        if (o.changed) o.changed(r);
      });
    }

    function close() {
      askedLocal++; askedWeb++;
      rows = []; sel = -1; fill = null;
      panel.hidden = true;
      panel.innerHTML = '';
      report();
    }

    // What a row puts in the box while the arrow keys are on it.
    const rowText = (r) => (r.kind === 'search' ? r.text : r.url);
    function select(i) {
      sel = i;
      panel.querySelectorAll('.sg-row').forEach((el, j) => { el.classList.toggle('sel', j === i); el.setAttribute('aria-selected', j === i); });
      if (i < 0) {
        input.value = typed;
        if (fill) { const f = fill; fill = null; applyFill(f); }
      } else {
        input.value = rowText(rows[i]);
      }
    }

    function act(r) {
      close();
      if (r.kind === 'tab') o.switchTab(r.tab);
      else if (r.kind === 'search') o.search(r.text);
      else o.open(r.url);
    }

    panel.addEventListener('mousedown', (e) => {
      e.preventDefault();   // keep the typing cursor in the box
      const el = e.target.closest('.sg-row');
      if (el && e.button === 0) act(rows[+el.dataset.i]);
    });

    return {
      key(e) {
        if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
          if (!rows.length) return false;
          e.preventDefault();
          const n = rows.length + 1;   // the rows plus what you typed
          select(((sel + 1 + (e.key === 'ArrowDown' ? 1 : -1) + n) % n) - 1);
          return true;
        }
        if (e.key === 'Escape' && rows.length) {
          e.preventDefault();
          if (sel >= 0) select(-1);
          input.value = typed;
          close();
          return true;
        }
        if (e.key === 'Enter') {
          e.preventDefault();
          const r = sel >= 0 ? rows[sel] : null;
          const f = fill && input.value === fill.text ? fill : null;
          const text = input.value;
          close();
          if (r) act(r);
          else if (f) o.open(f.url);
          else o.go(text);
          return true;
        }
        return false;
      },
      close,
    };
  };
})();
