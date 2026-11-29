# Research: Native uBO-class content blocking for WolfLite

Compiled 2026-11-29. V = verified from cited source, I = inference.

## 1. Headline: Mozilla already landed adblock-rust in-tree

**Bug 2013888** (Firefox 149, Core/Privacy:Anti-Tracking, RESOLVED FIXED):
Brave's `adblock` crate vendored via `./mach vendor rust` → C bindings → C++
`ContentClassifierEngine` → XPCOM `ContentClassifierService` → wired into the
**AsyncUrlChannelClassifier** channel-classification path, pref-gated,
disabled by default.
[V: https://bugzilla.mozilla.org/show_bug.cgi?id=2013888]

WolfLite is based on Firefox 161 — this blueprint (possibly working code) is
already in our base tree. **Phase 0 task: verify its presence and state.**

## 2. Engine: `adblock` crate (Brave adblock-rust)

- v0.13.6 (2026-11-17), **MPL-2.0**. Features: `css-validation`,
  `content-blocking`, `resource-assembler`, `single-thread`.
- Network modifiers supported: `$important`, `$badfilter`, `$redirect(-rule)`,
  `$csp`, `$domain`, `$to`, `$method`, `$tag`, `$generichide`, content types.
  Limits: `$removeparam` simple patterns only; full regex behind flag.
  **Unsupported: `$popup`, negated options** — unsupported rules are parse
  errors, not silent drops.
- Cosmetic: procedural support for `:has-text`, `:matches-attr`,
  `:matches-css(-before/-after)`, `:matches-path`, `:min-text-length`,
  `:upward`, `:xpath`; native `:has`; actions `:style`, `:remove`,
  `:remove-attr`, `:remove-class`. **Rejected: `-abp-properties`,
  `:if/:if-not`, `matches-property`, `nth-ancestor`, `^` HTML filters.**
- Ships uBO-compatible scriptlets + redirect resources (`resource-assembler`
  parses uBO repo formats).
- Compat harness: https://github.com/brave-experiments/adblock-rust-compat
- Sources: docs.rs/crate/adblock/latest, github.com/brave/adblock-rust,
  src/filters/{network,cosmetic}.rs on master.

## 3. Integration points (Firefox)

- **Recommended: channel-classification path** (same as Bug 2013888).
- nsIContentPolicy (`shouldLoad` → REJECT_REQUEST) — legacy but workable.
- StreamFilter (webRequest.filterResponseData) — for rewriting, not drops.
- Cosmetic injection: **nsIStyleSheetService** user sheets (user origin beats
  page styles); WebCompat system addon uses content-script CSS with
  `user_styles` — same pattern for our engine's hiding CSS.
- Rust↔JS: XPCOM crate + UniFFI (uniffi-bindgen-gecko-js) are first-class.

## 4. Precedents

- Brave: adblock-rust → C FFI → shields; claims 69× perf vs old engine.
- **Waterfox**: native blocker on adblock-rs, bundled lists + 7-day updates,
  custom list-manager UI (issue #4182, releases 6.6.11/6.6.12).
- WebKit declarative content blockers as a design reference.

## 5. Licensing (verified)

- uBO source: **GPLv3** — NOT MPL-2.0-compatible in-tree
  (Mozilla license policy). **Do not vendor uBO code or `resources/`.**
- `adblock` crate MPL-2.0 → clean to use; filter lists + uBO-format resources
  ship as runtime-downloaded data, not in-tree code.

## 6. Staged architecture (recommended)

- **Stage 0:** keep bundled uBO; verify Bug 2013888 machinery in our tree;
  vendor/declare `adblock` crate.
- **Stage 1 (engine):** `wl-adblock` engine wrapper (lists, serialization,
  update scheduler) + XPCOM service on the 2013888 pattern; hook
  AsyncUrlChannelClassifier; block = cancel channel with client-blocked error.
- **Stage 2 (cosmetic + UI):** cosmetic match → user sheets; settings UI
  (lists, per-site toggles); clean-room element picker/zapper; logger via
  network monitor.
- **Stage 3 (parity gate):** run adblock-rust-compat over EasyList + uBO
  lists; breakage test matrix; dynamic filtering last. **Only then remove
  bundled uBO.**

## 7. Known gaps vs real uBO (I)

`$popup`, some procedural combinators, HTML filters, dynamic-filtering
engine, logger. Mitigation: parity gate (§6 Stage 3) decides when uBO is
removed; users can re-enable uBO alongside meanwhile.
