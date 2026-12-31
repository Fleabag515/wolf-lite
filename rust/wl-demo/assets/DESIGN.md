# WolfLite design system

Source of truth: `ui.css` (tokens + components) and `icons.svg` (icon sprite).
Every page links `<link rel="stylesheet" href="/ui.css">`. The feel is quiet and
content-first: neutral surfaces, one accent, hairline borders, no decoration.

## Tokens (use the variable, never a raw hex)

| Group | Tokens |
|---|---|
| Surfaces | `--bg` page, `--bg-subtle` wells, `--surface` cards/menus, `--surface-2` hover, `--surface-3` pressed/selected/segmented track |
| Lines | `--border` (hairlines), `--border-strong` (inputs, secondary buttons) |
| Text | `--text` primary, `--text-2` secondary (7:1), `--text-3` meta (≥4.5:1 on bg/surface), `--text-4` placeholder/disabled only |
| Accent "Moonlight" | `--accent` (text/icons/links), `--accent-solid` + `--on-accent` (filled buttons, switches), `--accent-soft` / `--accent-soft-2` (tints), `--focus` |
| Semantic | `--success`, `--danger`, `--warning` + `-soft` bg variants. Use only for state, never decoration. |
| Overlays | `--hover`, `--press` (translucent, work on any surface), `--scrim` |
| Elevation | `--shadow-1` raised control, `--shadow-2` popover/menu, `--shadow-3` dialog |
| Type | `--font-sans`, `--font-display` (≥20px), `--font-mono`. Sizes `--fs-xs` 11 / `--fs-sm` 12 / `--fs-base` 13 / `--fs-md` 15 / `--fs-lg` 20 / `--fs-xl` 28 (each has a matching `--lh-*`). Weights `--fw-regular` 400, `--fw-medium` 500, `--fw-semibold` 600 only. |
| Space | `--space-1` 4, `-2` 8, `-3` 12, `-4` 16, `-5` 20, `-6` 24, `-8` 32, `-10` 40, `-12` 48, `-16` 64 |
| Radius | `--radius-xs` 4, `-sm` 6, `-md` 8 (controls), `-lg` 12 (cards), `-xl` 16, `-full` |
| Motion | `--dur-fast` 120ms (hover/color), `--dur` 180ms (movement), `--ease` (single curve). Both drop to 0 under reduced motion. |
| Controls | `--control-sm` 28, `--control` 32, `--control-lg` 40 (heights) |

Light is the default; dark comes automatically from `prefers-color-scheme`, which follows
the computer or what is chosen under Settings > Display > Theme.
It's a separate palette (surfaces get lighter as they rise, the accent is
lifted for contrast), not an inversion. Never hard-code a color that only works
in one theme.

Legacy aliases still resolve (`--panel --panel2 --edge --edge2 --ink --dim
--faint --accent2 --good --bad --warn --bg2 --radius`). Use the new names in
new code.

## Type helpers

`.display` 28/600 tight · `.title` 20/600 · `.lead` 15 · body 13 · `.small` 12 ·
`.caption` 11 · `.overline` 11 uppercase meta label · `.num` tabular numerals
(use it for every count, time, size, or benchmark) · `.dim` / `.faint` text colors.

## Icons

One sprite: `/icons.svg` (served by `wl-demo`, same origin as every page).

```html
<svg class="icon"><use href="/icons.svg#reload"/></svg>
<button class="btn-icon" title="Reload" aria-label="Reload">
  <svg class="icon"><use href="/icons.svg#reload"/></svg>
</button>
```

Sizes: `.icon` 16 (default), `.icon-sm` 14, `.icon-lg` 20. Color follows
`currentColor`. Available ids: `back forward reload home close close-sm plus
minus check chevron-down chevron-right search lock alert info globe star
star-fill history bookmark extensions settings split split-right shield skip code
trash external download copy more play pause mute sound win-min win-max win-close`.

To add an icon, draw it on a 16×16 grid with a 1.5 stroke, round caps/joins,
`fill="none"`, and about 1.5px of padding to the edge. Copy an existing
`<symbol>` as the template. Never use emoji or unicode glyphs (★ ⌂ ✕ ⚙ 🔒 ▶ …) as icons.

## Components (class names)

- **Buttons**: `.btn` (primary), `.btn.secondary` / `.btn-secondary`,
  `.btn-ghost`, `.btn-danger`, `.btn-icon` (square, transparent; add `.is-on`
  or `aria-pressed="true"` for a toggled state), size modifiers `.btn-sm`
  `.btn-lg`. A bare `<button>` renders as primary, so give anything else a class.
- **Inputs**: any text-like `<input>`, `select`, `textarea`, or `.input`.
  `.input.mono` for URLs/code. Wrap with `.field` > `label` + input +
  `.field-hint`.
- **Switch**: `<label class="switch"><input type="checkbox"><span class="slider"></span></label>`
- **Segmented**: `<div class="segmented"><button aria-pressed="true">Day</button><button>Week</button></div>`
- **Cards/sections**: `.card` (`.card-flush` drops padding), `.section` >
  `.section-title` + `.section-desc` + content.
- **List rows** (settings, history, bookmarks): `.list` > `.list-row` >
  [icon/favicon] `.list-row-main` (`.list-row-title`, `.list-row-meta`) +
  `.list-row-trail`. Use `a.list-row` or `.list-row.is-link` for clickable rows.
- **Badges**: `.badge` + `.badge-accent | -success | -danger | -warning`.
  Legacy `.badge.block/.allow/.mute/.off` still work. `.dot` is a 6px status dot.
- **Menu/popover**: `.menu` or `.popover` > `.menu-item` (icon + text +
  optional `kbd`), `.menu-item-desc`, `.menu-sep`, `.menu-label`.
- **Tooltip**: `data-tip="Text"` on any element (CSS-only, shown after a 400ms
  delay). Inside the chrome webview use `title=` instead, because native
  tooltips can paint outside the 84px webview.
- **kbd**, **table** (`th` is an 11px uppercase label, `td.num` right-aligns),
  `.empty` (empty state), `.row-flex`, `.spacer`, `.visually-hidden`.
- Scrollbars are thin and quiet globally. Focus rings come from `:focus-visible`
  globally (2px `--focus`), so don't remove them.

## Page layout recipe

`body { max-width: 720px; margin: 0 auto; padding: var(--space-10) var(--space-6) var(--space-16); }`
Header: 28px wolf mark + `.title`, actions right-aligned. Then `.section`s, each
holding a `.list` or `.card`. Leave about 32px between sections, and keep the
copy short.

## Do / don't

- Do use tokens for every color, size, radius, and duration. Do use one accent
  per view, mostly for the primary action, links, selection, and toggles.
- Do keep weights at 400/500/600, sentence case, and short labels ("Clear
  history", not "Clear browsing history now!").
- Do give icon-only buttons both `title` and `aria-label`. Keep hit targets ≥28px.
- Don't use emoji, unicode pictographs, gradients on text, glows, or colored
  section headings. Don't use heavy shadows (max `--shadow-2` for menus), or
  `backdrop-filter`.
- Don't add webfonts, frameworks, or icon libraries. Don't add new accent hues.
  Semantic colors are for status only.
- Don't animate layout on scroll. Only animate opacity/transform/color with the
  motion tokens.

## Chrome notes (chrome.html)

- Height contract: `--strip-h` 40 + `--bar-h` 44 = `CHROME_HEIGHT` 84 (logical
  px, DPI-scaled) in `rust/wolf-shell/src/main.rs`.
- Dropdowns can't paint below the chrome webview, so the extensions menu is a
  shelf row that grows the chrome through `GET /api/window/chrome?h=N` (new and
  additive; the existing `/api/*` endpoints are unchanged).

## Page migration checklist (start / index / settings / history / bookmarks / about)

These pages still contain emoji/glyph icons that must go:
`⌂ start` links → `home` icon or the plain text "Start"; `★` in bookmarks copy →
"the star in the address bar"; `✕` remove buttons → `.btn-icon` + `close`;
`saved ✓` → `check`; `▶ Play` / `⏸` → `play` / `pause`; `⏭` / `🔇` → `skip` /
`mute`; `🔒` → `lock`; `🐺` in the about heading → remove it; start tiles
`🦀🐙🦆▶📰📖` → a `globe` icon or a letter monogram. Also replace the per-page
`h2 { color: var(--accent) }` headings with `.section-title`, and the history
and bookmark `.item` rows with `.list-row`. No class was renamed: everything
those pages use (`.card .badge .switch .slider .secondary .btn .dim .mono
.empty`) still renders.
