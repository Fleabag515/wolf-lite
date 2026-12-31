# WolfLite — Project Plan

Version: 1.2 (native-blocking integration path resolved: Mozilla's etp_engine)
Date: 2026-11-29
Research: docs/research/{search-browser-product, librewolf-internals,
firefox-slimming-rust, ublock-native-blocking, sponsorblock, bsys6-ci}.md
Design: docs/design/native-blocking-integration.md

## 1. Mission

Take LibreWolf and make it **tinier, lighter, faster** — without compromising
privacy, quality, or performance — and build two things directly into the
browser (no WebExtensions):

1. **Native uBO-class content blocking.** Path resolved: Firefox ≥158 ships
   `etp_engine` — an in-tree fork of Brave's adblock-rust — with a complete
   XPCOM stack (FFI → `ContentClassifierService` → channel cancellation via
   AsyncUrlChannelClassifier), pref-gated off. We enable it, remap the lists
   to EasyList/uBO sets, relax first-party, add the cosmetic-filter FFI, and
   build the UI. See docs/design/native-blocking-integration.md.
2. **Native SponsorBlock** — k-anonymity hash-prefix client (live-validated),
   per-prefix cache, offline mode, privileged JS actor for skipping.

Plus the original levers: build/packaging trimming, and a search-first UX
(unified local search field à la searchbrowser.app).

## 2. Reference points

- **Search (searchbrowser.app)**: minimalist macOS WebKit browser (14.9 MB
  disk, ~42 MB RAM, no AI/telemetry). Borrow: unified local-first search
  field, deferred-keystroke suggestions, local !bang keywords.
- **uBlock Origin**: the feature bar for blocking. Reimplemented clean —
  uBO's GPLv3 code never enters the MPL tree; engine is adblock-rust lineage
  (MPL), lists are runtime data.
- **SponsorBlock**: the feature bar for segment skipping.

## 2a. Search-browser feature-parity goals (user direction, 2026-11-29)

Search (searchbrowser.app) sets the product bar. Status:

| Search feature | WolfLite status |
|---|---|
| One unified field (history/bookmarks/tabs/downloads) | ✅ shipped (wl-search + start page + chrome URL pill) |
| Suggestions never sent until Enter | Changed (2026-12-07, user direction: predictions like other browsers). History, bookmarks and open tabs are matched locally. Typed words, never addresses, go to the search engine you chose for predictions (Startpage and one of your own have none), which Settings → Search turns off |
| Any engine + user-set suggestions | ✅ shipped: Settings → Search has DuckDuckGo (the default), Brave Search, Startpage, Google, Bing or an address of your own. A window that hides your address keeps DuckDuckGo. !bangs were removed (2026-12-02, user direction: too much to remember) |
| Site-search keywords (!bang-style) | Removed with the bangs |
| Tabs | ✅ shell v3: tab strip, + button, per-tab close, live titles |
| Sleeping tabs ("88% lighter") | 🔜 roadmap — maps to discarded-tab lazy restore in wl-session |
| Split view | 🔜 roadmap — two visible tab webviews |
| Reading mode | 🔜 roadmap — reader-mode extraction page |
| Per-site element hiding | ✅ engine cosmetic filtering (app layer in shell; necko-level in product) |
| Pre-request network blocking | ✅ in the Firefox product (etp_engine); app-layer in shell |
| No AI by default | ✅ no AI anywhere |
| No telemetry by default | ✅ none; SB reads are k-anonymous, opt-in |
| Serverless sync (user-owned storage) | 🔜 roadmap — file-based export/import first |

## 3. Baseline (verified, LibreWolf 161.0-1 / Firefox 161.0, 2026-11-25)

| Artifact | Size |
|---|---|
| Windows x86_64 setup.exe | 168.2 MB |
| Windows portable.zip | 168.4 MB |
| Linux tar.xz | 102.4 MB |

LibreWolf already removes telemetry/reporting/crashreporter/updater/
default-browser-agent/Pocket/OpenAI; bundles uBO (extension — to be replaced
natively); ships **all ~100 locales — 1.5–2 GB of packaged locale data**
(pre-compression; bsys6 research confirmed the en-US-only override saves it).
Their mozconfig: no PGO/LTO; explicit custom-layer hook (`mozconfig.my`).

## 4. Principles

1. **Measure first.** No change without a before/after benchmark.
2. **Trim safe.** Never cut accessibility, WebRTC, EME/DRM, StartupCache,
   security-update flow.
3. **Rust where Rust wins.** Components at bottleneck points, integrated the
   way upstream ships Rust (UniFFI/XPCOM).
4. **Stay mergeable.** Minimal patch layer; rebase within 7 days of
   LibreWolf releases.
5. **Licensing hygiene.** No GPLv3 uBO code vendored; SponsorBlock data CC
   BY-NC-SA 4.0 → read-only client + mandatory attribution; revisit if the
   project ever monetizes.
6. **Trademark-clean.** Full rebrand per Mozilla policy; own artwork.

## 5. Architecture

```
WolfLite = LibreWolf + wolf-lite patch layer + trim mozconfig
                                        + Rust components
L1 Build trimming    mozconfig (PGO, LTO, agent removals), en-US packaging
L2 Runtime trimming  pref audit, about:home/startup path
L3 Rust components   wl-adblock (native engine + etp integration)
                     wl-sponsorblock (k-anonymity client, cache, skip logic)
                     wl-session (fast sessions)
                     wl-search (local unified search)
L4 UX                search-first new tab; blocking & SB settings UI
```

## 6. Phases

### CI bring-up debug trail (2026-11-29, live iteration)
| # | Failure | Root cause | Fix |
|---|---|---|---|
| 1 | `Cannot find the target C compiler` | GHA forces `HOME=/github/home` in containers; image toolchains live in `/root/.mozbuild`+`/root/.cargo` | env pinning (`MOZBUILD_STATE_PATH`, `CARGO_HOME`, `RUSTUP_HOME`, `HOME=/root`) + PATH exports |
| 2 | `--disable-update-agent is not available in this configuration` | Windows-only options on a Linux target | TARGET-conditional in fork mozconfig (permanent) + workflow strip (current tarball) |
| 3 | StaticPrefList generator: `use_test_trackers_engines` must come before `wolf.blocking.first_party` | generator enforces non-decreasing **first-dotted-segment groups** (`privacy`…`wolf`…`zoom`); patch 0002 inserted mid-privacy-group | workflow reorder step (wolf block moved before zoom group) |
| 4 | 42 min in: `StaticPrefs_wolf.h` not found | generated headers emitted per group, but groups must be **declared** in the hardcoded sorted `pref_groups` list in modules/libpref/moz.build | workflow step declares `wolf` between `widget`/`zoom` |
| 5 | 35 min in: content-classifier cpp errors ×11 | patch 0001 was incomplete — no `.h` hunks (struct member `mHTTPListSource`, two member declarations) + `GetCString` takes `const char*` on 161 | `161-fixes.patch` applied in CI; **FOLDED into 0001** in v161.0-2 (161-fixes deleted) |
| 6 | 100 min in: packaging | `SIGNING_KEY` unbound (upstream script, set -u); artifact moved to bsys6 clone dir not WORKDIR/artifacts | SIGNING_KEY defined; tar.xz separated from best-effort extras; paths corrected |
| 7 (windows) | 36 s in: `wine: socket : Function not implemented` (fxc2.exe shader compile) | GHA-hosted containers restrict the syscalls wine needs (seccomp); upstream uses self-hosted runners | **IMPLEMENTED**: windows job = docker-in-docker, `docker run --security-opt seccomp=unconfined`, named volumes `/root`+`WORKDIR`, GHCR login |
| 8 (windows dind) | 11:33Z: `exec: "source": executable file not found` (127) | stage names are ARGUMENTS to the bsys6 script — `docker run <image> source` exec'd a binary named `source` | `/tmp/b6 ./bsys6 <stage>` everywhere |
| 9 (regen) | old 0002's yaml hunk applied at header-context 18753 but with offset −203 in the real tree, landing the wolf pref mid-privacy group (generator failure #3's root cause) | patch offset drift between draft-time and tree-time contexts | new 0002 inserts the pref directly before `zoom.maxPercent` (+ `pref_groups` hunk); regenerated against the staged tree (round-trip byte-verified) |

**✅ Follow-up DONE (v161.0-2):** patches regenerated (0001 = old ∪ 161-fixes;
0002 = order-correct pref + moz.build `pref_groups` hunk), round-trip
byte-verified against a staged tree; tarball `librewolf-161.0-2.source.tar.gz`
released on wolflite-source (fork bbf1a3b); CI strip/reorder/161-fixes steps
deleted.

### ✅ FIRST WOLFLITE BUILD MEASURED (run 46298366766, linux)

| Artifact | WolfLite 161.0-1 | LibreWolf 161.0-1 | Δ |
|---|---|---|---|
| tar.xz | **84 MB** | 102.4 MB | **−18%** |
| AppImage | **107 MB** | 142.3 MB | **−25%** |
| deb / rpm | **111 MB** | 148.3 MB | **−25%** |

Labeling: baseline bundles ~100 locales, WolfLite ships en-US only (+ separate
langpack path) — that packaging choice is itself a WolfLite feature, but any
public comparison must carry this label. Windows build (baseline: 168.2 MB
setup.exe) running via docker-in-docker on the v161.0-2 tarball.

### Phase 0 — Foundation (COMPLETE except the build itself)
- [x] Scaffold, plan, six research reports; integration design doc
- [x] Rust workspace green: 48 tests across 5 crates + shell; clippy 0 warnings
- [x] `wl-adblock`: p50 300 ns / p95 500 ns synthetic; **real EasyList+EasyPrivacy
      (137,607 lines): build 103 ms, p50 2.5 µs / p95 4.1 µs / p99 6.1 µs,
      431 cosmetic selectors/page** (examples/list_bench.rs)
- [x] `wl-sponsorblock` live-validated (k-anonymity; 4-char hash prefix only)
- [x] `wl-search` shipped early (unified index, bangs, p95 budget test)
- [x] `wl-session` store v2 + Firefox sessionstore import; 74–122 µs @ 50 tabs
- [x] `wolf-shell` windowed browser + Shell UI v2 (history/settings/about,
      persisted settings, per-site exceptions honored by the defense layer)
- [x] etp_engine verified in-tree; upstream files mapped; **patch layer
      apply-checked AND applied for real**: all 70 patches (69 LibreWolf + our
      wolf-0001/0002) landed cleanly on Firefox 161.0
- [x] **CI live on GitHub** (Fleabag515/wolf-lite): rust.yml green; build-images
      SUCCESS → `ghcr.io/fleabag515/bsys6:{linux,windows}`; source tarball
      pipeline replicated locally (Firefox 161.0 GPG-verified → patches →
      layers → tarball, 1.18 GB, sha256 4d99064c…) and RELEASED as
      v161.0-1 on Fleabag515/wolflite-source
- [x] **browser-build dispatched** (linux) — bsys6 pulls our tarball, compiles
      with the trim mozconfig + en-US-only packaging; artifact + size report
      on completion
- [ ] Record the real WolfLite artifact size vs the 168.2 MB baseline
- **Exit:** baseline numbers in §7 → Phase 1 targets become concrete.

### Phase 1 — Trim pass 1 (build/packaging)
- [ ] mozconfig layer (verified flags): MOZ_PGO=1, --enable-lto=cross,
      --disable-update-agent/-notification-server/-push-notification-helper,
      --disable-parental-controls, --disable-necko-wifi,
      --disable-debug-symbols, --enable-strip
- [ ] **en-US-only packaging** (bsys6 shipped-locales override)
- **Target:** −15% install size (Windows setup.exe ≤ ~143 MB); locale data
  suggests headroom beyond that.

### Phase 2 — Runtime trim pass
- [ ] Pref audit; about:home → lightweight start page (feeds Phase 5)
- **Target:** −10% cold start vs Phase 1.

### Phase 3 — Native content blocking (etp_engine enablement)
- [x] **Patch layer drafted + apply-checked** (patches/wl-native-blocking/):
      HTTP-list features (0001), first-party pref (0002), settings layer +
      validation recipe (PREFS.md), cosmetic FFI design (DESIGN-cosmetic-
      ffi.md) — drafted against trunk 46b47ff2, rebase to 161 at build time
- [ ] **Enable**: validation lane first (test_list_urls + test_block engines
      proves channel cancellation), then PREFS.md layer with real lists
- [ ] Apply 0001 + 0002 in wolflite-source fork (registered in
      assets/patches.txt — see docs/design/wolflite-source-fork.md)
- [ ] **Cosmetic FFI** per DESIGN-cosmetic-ffi.md (0.12.1 API; v1 skips
      scriptlets — uAssets GPLv3)
- [ ] **UI**: list management, per-site toggles, blocked-request log
- [ ] **Parity gate**: adblock-rust-compat over EasyList + uBO lists;
      top-500-site breakage matrix → only then remove bundled uBO
- **Target:** match p95 < 50 µs (bench: 0.5 µs — re-verify vs real lists
  and the in-tree 0.12.1 fork), coverage ≥ gate threshold.

### Phase 4 — Native SponsorBlock (`wl-sponsorblock`)
- [x] Client: k-anonymity hash-prefix queries; video-grouped response
      parsing (envelope verified live); 10 s timeout; polite UA
- [x] Cache: per-prefix TTL JSON store (24 h), atomic persistence
- [x] Offline: sb-mirror CSV ingestion (tolerant header-indexed parser)
- [x] **Browser-integration spec** (docs/design/sponsorblock-integration.md):
      UniFFI + WindowGlobal actor split, privacy enforcement points, pref
      surface
- [ ] Privileged JS actor on media pages: event-driven `<video>` observation,
      skip via `currentTime`, mute actions; YouTube + Invidious
- [ ] UX: opt-in at first run; category toggles (filler/poi/chapter off by
      default per wiki); CC BY-NC-SA attribution in About
- **Target:** skip latency < 100 ms from cache; zero plaintext videoID
  transmissions (verified by design + tests).

### Phase 5 — Search-first UX + sessions (`wl-search`, `wl-session`)
- [x] `wl-search` crate shipped early (Phase 0 pull-forward): local index,
      bangs, p95 budget locked
- [x] `wl-session` store + Firefox import + file-pipeline bench
- [ ] Wire wl-search into the browser (places/bookmarks feeds + chrome UI)
- [ ] `wl-session` in-tree Rust component (UniFFI, kvstore pattern);
      **browser-visible** 50-tab restore bench (tab-open work dominates,
      file pipeline already proven fast)
- **Target:** 50-tab restore −30% (in-browser); search p95 < 50 ms (locked
  in tests).

### Phase 6 — Packaging & release
- [ ] Portable + installer (Win/Linux) via browser-build.yml workflow
- [ ] Public benchmark table: WolfLite vs LibreWolf vs Firefox

## 7. Metrics & targets

| Metric | Baseline | Current | Target |
|---|---|---|---|
| Windows setup.exe | 168.2 MB | — | ≤ ~143 MB (−15%) |
| Linux tar.xz | 102.4 MB | — | −10% / −15% |
| Cold start → first paint | TBD (CI baseline) | — | −5% / −15% |
| Idle RSS / 10-tab RSS | TBD | — | −5% / −10% |
| 50-tab session restore | TBD | — | −30% |
| URL filter match p95 | plan: <50 µs | **0.5 µs** (synthetic 1800 rules) / **4.1 µs** (real EasyList+EasyPrivacy, 137.6k lines; build 103 ms; 431 cosmetic selectors/page) | hold in-tree |
| Session file pipeline (50 tabs) | Firefox: 27 µs / 1.1 KiB | **74–122 µs / 1.4 KiB** | in-browser restore: Phase 5 |
| SB skip latency (cached) | plan: <100 ms | client ready | wire-up |
| Unified search p95 | n/a | — | < 50 ms |

## 8. Risks

| Risk | Mitigation |
|---|---|
| Rebase burden vs 3-day upstream cadence | Minimal patch layer; monthly train + security fast-follows |
| etp_engine is adblock-rust 0.12.1 fork (our bench: 0.13.x) | Re-bench in-tree during Phase 3 |
| Engine gaps vs uBO ($popup, HTML filters, dynamic rules) | Parity gate before uBO removal; uBO re-enableable |
| GPLv3 contamination | Zero uBO code/resources in-tree |
| CC BY-NC-SA (SponsorBlock data) | Read-only client, attribution, opt-in; contact Ajay if commercial |
| SB privacy | k-anonymity prefixes only, cache, offline mode, no telemetry (tests enforce) |
| CI: 6 h GHA cap / 32 GB LTO RAM | Larger runners; LTO off for CI-only builds if needed |
| GHCR images + source-tarball releases needed for browser CI | Documented prerequisites in browser-build.yml |
| Trademark | Full rebrand; MPL attribution; no LibreWolf branding reuse |

## 9. Open questions

1. ~~etp_engine present in our base?~~ **Resolved: yes (Fx158 landing,
   expanded under meta bug 2053148).** Remaining unknown: whether Firefox 161
   (not trunk) contains any follow-up fixes — diff during Phase 3.
2. SponsorBlock default state: opt-in at first run (current lean);
   revisit once consent + attribution UX exists.
3. GHCR org name + wolflite-source fork location — needed before browser CI
   can run (user decision).
