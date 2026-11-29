# Design: Native content blocking in WolfLite

Based on the Bug 2013888 deep-dive (see docs/research/ublock-native-blocking.md).
All tree references verified on firefox-main trunk (2026-11-29); WolfLite base
is Firefox 161, which includes the Fx158 fork landing.

## The discovery that changes the plan

Mozilla did NOT just vendor a crate — since Fx158 the tree carries
**`etp_engine`**, an in-tree fork of Brave's adblock-rust 0.12.1, plus a full
blocking stack that **already cancels channels**:

| Layer | Location (searchfox, firefox-main) |
|---|---|
| Rust engine (adblock-rust fork) | `toolkit/components/content-classifier/etp_engine/` |
| Rust→C FFI shims | `toolkit/components/content-classifier/content_classifier_engine/src/lib.rs` |
| C++ wrapper (cbindgen FFI) | `toolkit/components/content-classifier/ContentClassifierEngine.{cpp,h}` |
| XPCOM service (+ shutdown blocker) | `ContentClassifierService.{cpp,h}`, `nsIContentClassifierService.idl`, contract `@mozilla.org/content-classifier-service;1` |
| Remote Settings list client | `ContentClassifierRemoteSettingsClient.sys.mjs` (collection `content-classifier-lists`) |
| Channel wiring (real blocking) | `netwerk/url-classifier/AsyncUrlChannelClassifier.cpp` (~941–1093): builds `ContentClassifierRequest`, classifies on the url-classifier worker thread, then `MaybeCancelChannel` → `NS_ERROR_TRACKING_URI` |
| Feature→list map | `kFeatures[]` in `ContentClassifierService.cpp` |
| Prefs | `privacy.trackingprotection.content.protection.*` (StaticPrefList.yaml:18675–18770) |
| Tests | `toolkit/components/content-classifier/test/browser/` incl. `browser_content_classifier_blocking.js` |
| Design doc (upstream) | `toolkit/components/antitracking/docs/content-classifier/index.md` |

Currently **off in production** (prefs default false; engines = "test_block";
Nimbus-gated). It is ETP-shaped: third-party-only, tracking-list features
(trackers, social, fingerprinters, email, cryptominers, exception lists last).

## WolfLite integration TODO (dependency order)

1. **Enable the machinery** — pref overrides in our settings layer:
   `privacy.trackingprotection.content.protection.enabled=true`,
   `.protection.engines=trackers,social-trackers,fingerprinters,email-trackers,
   cryptominers,major-exceptions,minor-exceptions` (exceptions last — order
   matters per upstream docs).
2. **Ship our lists** — two options:
   a. Publish EasyList/EasyPrivacy/uBO-quickfixes as `content-classifier-lists`
      Remote Settings records (needs a records host — extra infra), or
   b. Extend `kFeatures[]` with an `easylist`/`easyprivacy` feature pointing at
      HTTP list URLs (mirror the existing `test_list_urls` path). **Choose (b)
      first** — zero infra, lists update like any remote list, patch is small.
3. **First-party blocking** — relax `ShouldClassifyForETP` in
   `ContentClassifierFeatureUtils.cpp` (uBO blocks first-party ads too;
   upstream restricts to third-party ETP-style).
4. **Cosmetic filtering (biggest netnew chunk)** — add
   `content_classifier_engine_check_cosmetic` FFI mirroring
   `Engine::url_cosmetic_matching` (the etp_engine fork already ships
   `cosmetic_filter_cache.rs` + `filters/cosmetic.rs` — only the FFI + call
   site are missing). Inject per-document hiding CSS via a user sheet at
   document load; honor `#@#` exceptions and `$generichide`.
5. **List management UX** — extend `aboutUrlClassifier` internals or build a
   settings pane: subscribe/unsubscribe lists, per-site toggles (exception
   list entries), blocked-request log (the annotate path already sets
   `nsIClassifiedChannel` flags that feed the shield UI).
6. **Parity gate → remove bundled uBO** — run adblock-rust-compat over
   EasyList + uBO lists; manual breakage matrix on top-500 sites; only then
   drop the uBO extension from the bundle.

## What this crate (`wl-adblock`) is for

- Prototyping/validation of engine behavior with the *published* adblock
  crate (same lineage as etp_engine) before touching the Firefox tree.
- Bench numbers that justify the architecture (2026-11-29, release build,
  1800 synthetic rules, 10k requests): **p50 300 ns, p95 500 ns, p99 700 ns,
  ~2.77M req/s** — three orders of magnitude under the 50 µs target.
- Host for logic that will move in-tree: list staleness policy, settings
  model, future list-update scheduler.

## Risks / open items

- `etp_engine` is a fork of adblock-rust **0.12.1**; our `wl-adblock` benches
  0.13.x. Re-verify numbers against the in-tree fork's version during Phase 3.
- Remote Settings vs plain-HTTP lists: option (b) bypasses RS integrity
  checks — mitigate by pinning list URLs to HTTPS and verifying content
  length + SHA at fetch (mirror upstream's attachment cache behavior).
- Cosmetic FFI is netnew — biggest single engineering item in Phase 3.
- License: etp_engine is MPL in-tree (good); filter lists remain runtime data.
