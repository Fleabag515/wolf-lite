# WolfLite — Project Plan

Version: 1.1 (adds native blocking + SponsorBlock scope)
Date: 2026-11-29
Research: docs/research/{search-browser-product, librewolf-internals,
firefox-slimming-rust, ublock-native-blocking, sponsorblock}.md

## 1. Mission

Take LibreWolf and make it **tinier, lighter, faster** — without compromising
privacy, quality, or performance — and build two things directly into the
browser (no WebExtensions):

1. **Native uBO-class content blocking** — network + cosmetic filtering via a
   Rust engine (Brave's MPL-2.0 `adblock` crate) at the necko layer. Mozilla
   already landed this exact blueprint in Firefox 149 (Bug 2013888,
   `ContentClassifierService`).
2. **Native SponsorBlock** — crowd-sourced segment skipping via a Rust
   component with k-anonymity queries, aggressive caching, and offline mode.

Plus the original levers: build/packaging trimming, and a search-first UX
(unified local search field à la searchbrowser.app).

## 2. Reference points

- **Search (searchbrowser.app)**: minimalist macOS WebKit browser (14.9 MB
  disk, ~42 MB RAM, no AI/telemetry by default). Borrow: unified local-first
  search field, deferred-keystroke suggestions, local !bang keywords.
- **uBlock Origin**: the feature bar for blocking (lists, per-site toggles,
  element picker/zapper, logger). We reimplement the *capabilities* clean —
  uBO's GPLv3 code is not MPL-compatible and never enters our tree.
- **SponsorBlock**: the feature bar for video segment skipping.

## 3. Baseline (verified, LibreWolf 161.0-1 / Firefox 161.0, 2026-11-25)

| Artifact | Size |
|---|---|
| Windows x86_64 setup.exe | 168.2 MB |
| Windows portable.zip | 168.4 MB |
| Linux tar.xz | 102.4 MB |

LibreWolf already removes telemetry/reporting/crashreporter/updater/
default-browser-agent/Pocket/OpenAI; bundles uBO (as an extension — we will
replace it natively); ships **all ~100 locales** (biggest size lever).
Their mozconfig has **no PGO/LTO** and explicitly supports a custom layer
(`cat mozconfig.orig mozconfig.my > mozconfig`).

## 4. Principles

1. **Measure first.** No change without a before/after benchmark.
2. **Trim safe.** Never cut accessibility, WebRTC, EME/DRM, StartupCache,
   security-update flow.
3. **Rust where Rust wins.** No engine rewrite; components at bottleneck
   points, integrated the way upstream ships Rust (UniFFI/XPCOM).
4. **Stay mergeable.** Minimal patch layer on LibreWolf; rebase within 7
   days of their releases.
5. **Licensing hygiene.** No GPLv3 uBO code vendored into the MPL tree;
   SponsorBlock data is CC BY-NC-SA 4.0 → read-only client + mandatory
   attribution ("Uses SponsorBlock data licensed under CC BY-NC-SA 4.0 from
   https://sponsor.ajay.app/"); revisit if the project ever monetizes.
6. **Trademark-clean.** Full rebrand per Mozilla policy; own artwork.

## 5. Architecture

```
WolfLite = LibreWolf + wolf-lite patch layer + trim mozconfig
                                        + Rust components
L1 Build trimming    mozconfig, single-locale packaging, PGO/LTO
L2 Runtime trimming  pref audit, about:home/startup path
L3 Rust components   wl-adblock (native engine)   [replaces bundled uBO]
                     wl-sponsorblock (segments)   [built in]
                     wl-session (fast sessions)
                     wl-search (local unified search)
L4 UX                search-first new tab; blocking & SB settings UI
```

## 6. Phases

### Phase 0 — Foundation (now)
- [x] Scaffold, plan, five research reports; Rust workspace green (11 tests)
- [x] Clone upstream (codeberg librewolf/source + bsys6)
- [ ] Verify Bug 2013888 machinery in the Firefox 161 tree (does
      `ContentClassifierService` exist? pref state? what's missing?)
- [ ] CI build (Linux first): stock LibreWolf via bsys6 → baseline metrics
- **Exit:** benchmark harness + blocking-integration assessment done.

### Phase 1 — Trim pass 1 (build/packaging)
- [ ] mozconfig layer (verified flags): MOZ_PGO=1, --enable-lto=cross,
      --disable-update-agent/-notification-server/-push-notification-helper,
      --disable-parental-controls, --disable-necko-wifi,
      --disable-debug-symbols, --enable-strip
- [ ] **Single-locale packaging** (en-US + langpack .xpi path)
- **Target:** −15% install size (Windows setup.exe ≤ ~143 MB).

### Phase 2 — Runtime trim pass
- [ ] Pref audit; about:home → lightweight start page (feeds Phase 5)
- **Target:** −10% cold start vs Phase 1.

### Phase 3 — Native content blocking (`wl-adblock`)
- [ ] **Stage 1:** engine crate wrapping `adblock` v0.13.x (MPL-2.0): list
      management, serialization, update scheduler; XPCOM service on the
      Bug 2013888 pattern hooked into AsyncUrlChannelClassifier
- [ ] **Stage 2:** cosmetic filtering → nsIStyleSheetService user sheets;
      settings UI (default lists: EasyList, EasyPrivacy, uBO quick fixes);
      clean-room element picker/zapper; logger via network monitor
- [ ] **Stage 3 (parity gate):** adblock-rust-compat harness over EasyList +
      uBO lists; breakage matrix; dynamic filtering last
- [ ] Only after the gate: remove bundled uBO (user-re-enableable)
- **Target:** URL match p95 < 50 µs (bench vs uBO); list coverage measured.

### Phase 4 — Native SponsorBlock (`wl-sponsorblock`)
- [ ] Rust component: hash-prefix k-anonymity client (`/api/skipSegments/
      :sha256HashPrefix`, 4-char prefixes), per-video cache, offline mode
      via sb-mirror CSVs; read-only (no userID, no telemetry calls)
- [ ] Privileged JS actor on media pages: event-driven `<video>` observation,
      skip via `currentTime`, mute actions; supported: YouTube + Invidious
- [ ] UX: opt-in at first run; category toggles (filler/poi/chapter off by
      default); attribution in About
- **Target:** skip latency < 100 ms from segments-in-cache; zero plaintext
  videoID transmissions.

### Phase 5 — Search-first UX + sessions (`wl-search`, `wl-session`)
- [ ] Local unified search index (history, bookmarks, tabs, downloads,
      engines, keywords) → lightweight new tab + unified field
- [ ] `wl-session`: in-tree Rust component (UniFFI, kvstore pattern)
- **Target:** 50-tab restore −30%; search p95 < 50 ms.

### Phase 6 — Packaging & release
- [ ] Portable + installer (Win/Linux), size report in CI
- [ ] Public benchmark table: WolfLite vs LibreWolf vs Firefox

## 7. Metrics & targets

| Metric | Baseline | Target | Phase |
|---|---|---|---|
| Windows setup.exe | 168.2 MB | ≤ ~143 MB (−15%), stretch ~134 MB | 1 |
| Linux tar.xz | 102.4 MB | −10% / −15% | 1/3+ |
| Cold start → first paint | TBD (Phase 0) | −5% / −15% | 2 |
| Idle RSS / 10-tab RSS | TBD | −5% / −10% | 2/3+ |
| 50-tab session restore | TBD | −30% | 5 |
| URL filter match p95 | TBD | < 50 µs | 3 |
| List coverage (compat harness) | TBD | ≥ parity gate threshold | 3 |
| SB skip latency (cached) | n/a | < 100 ms | 4 |
| Unified search p95 | n/a | < 50 ms | 5 |

## 8. Risks

| Risk | Mitigation |
|---|---|
| Rebase burden vs 3-day upstream cadence | Minimal patch layer; monthly train + security fast-follows |
| No local Windows browser builds | CI-first; local dev = Rust crates only |
| Trimming breaks quality | Hard "never remove" list (§4); a11y/compat smoke tests in CI |
| Engine gaps vs uBO ($popup, HTML filters, dynamic rules) | Parity gate before uBO removal; uBO stays re-enableable |
| GPLv3 contamination | Zero uBO code/resources in-tree; engine is MPL `adblock` crate |
| CC BY-NC-SA (SponsorBlock data) | Read-only client, attribution, opt-in; contact Ajay if commercial |
| SB privacy (queries reveal viewing) | k-anonymity hash prefixes only, cache, offline mode, no telemetry |
| Trademark | Full rebrand; MPL attribution; no LibreWolf branding reuse |

## 9. Open questions

1. Bug 2013888 in Firefox 161: how complete is `ContentClassifierService` in
   our base tree — usable as-is or blueprint-only? (Phase 0 verify)
2. Exact size delta of single-locale packaging — measure in Phase 0/1.
3. SponsorBlock default state: recommend opt-in at first run (conservative,
   LibreWolf-consistent); revisit once attribution + consent UX exists.
