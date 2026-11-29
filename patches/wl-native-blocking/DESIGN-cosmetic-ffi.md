# DESIGN: cosmetic filtering FFI (`content_classifier_engine_check_cosmetic`)

Extends item 4 of `docs/design/native-blocking-integration.md` ("Cosmetic
filtering — biggest netnew chunk") with concrete signatures and call-site
placement. Everything below is anchored to the fetched trunk files
(`upstream/mozilla-files/`, trunk 46b47ff2, 2026-11-29); the build target
remains Firefox 161.

**Draft status: design only — no patch produced for this item yet.** Items
marked [verify @161] need re-checking when rebasing.

---

## 0. Correction to the plan, verified against the imported crate

The plan says "mirror `Engine::url_cosmetic_matching`". At the revision etp_engine
imports (adblock-rust `b8013ec56e5b29d79c6afaf92c181b11055e5fa8`, release
0.12.1 — see `etp_engine/README.md` Provenance), that method no longer exists;
the flatbuffer-era API is:

```rust
// adblock-rust src/engine.rs @ b8013ec (verified by fetch)
pub fn url_cosmetic_resources(&self, url: &str) -> UrlSpecificResources
pub fn hidden_class_id_selectors(
    &self,
    classes: impl IntoIterator<Item = impl AsRef<str>>,
    ids: impl IntoIterator<Item = impl AsRef<str>>,
    exceptions: &HashSet<String>,
) -> Vec<String>
```

with (from `src/cosmetic_filter_cache.rs`):

```rust
pub struct UrlSpecificResources {
    pub hide_selectors: HashSet<String>,   // specific CSS hide rules (## selectors)
    pub procedural_actions: HashSet<String>, // JSON-encoded procedural/action filters
    pub exceptions: HashSet<String>,       // class/id selectors exempt from generic rules
    pub injected_script: String,           // scriptlet JS
    pub generichide: bool,                 // a $generichide exception matched
}
```

Semantics that matter to us (all engine-side, zero netnew engine code):

- `url_cosmetic_resources(url)` builds `Request::new(url, url, "document")`
  internally and checks `$generichide` itself; `#@#`-style exceptions and
  excepted specific selectors are already excluded from `hide_selectors`. The
  `exceptions` set is only the *generic* class/id exception list and must be
  fed back into `hidden_class_id_selectors` (two-phase generic matching).
- The `CosmeticFilterCache` is built by `Engine::from_rules` — i.e. the
  existing `content_classifier_engine_from_rules` FFI + the engines built by
  patch 0001's lists already carry all cosmetic data (EasyList/EasyPrivacy
  `##` rules parse straight in). `cosmetic_cache` heap usage is already
  reported by `content_classifier_engine_size_of` (`cosmetic_cache` field in
  `ContentClassifierEngineSizes`, lib.rs).
- **Procedural filters:** the etp_engine fork ships with `css-validation`
  empty (README, Cargo.toml changes — `cssparser`/`selectors` dropped to keep
  the vendored graph sane). Procedural actions parse but are never validated.
  WolfLite v1 must ignore `procedural_actions` (uBO-compat gate in Phase 6
  can measure the gap).
- **Domain resolver:** `url_cosmetic_resources` constructs a `Request`, which
  needs the eTLD resolver (`etp_engine/README.md`: "Without it, matching
  panics"). Already satisfied: `content_classifier_initialize_domain_resolver`
  (lib.rs) is called from the `ContentClassifierEngine` constructor
  (`sInitializedETLDService`).

## 1. New FFI exports (netnew, in `content_classifier_engine/src/lib.rs`)

Style mirrors `content_classifier_engine_check_network_request_preparsed`
(lib.rs 137–183): `unsafe extern "C"`, `nsresult` return, `&nsACString`
inputs, nullable out params, `NS_ERROR_INVALID_ARG` on null; arrays as
`ThinVec<nsCString>` (same layout-compatible type `from_rules` already takes;
the C++ side passes `nsTArray<nsCString>` directly).

```rust
/// Result of one document-level cosmetic match. Mirrors the out-param style
/// of the network check instead of returning a Rust struct by value so the
/// C++ caller keeps ownership of allocation, like ContentClassifierEngineSizes.
#[repr(C)]
#[derive(Default)]
pub struct ContentClassifierCosmeticResult {
    /// CSS selectors to hide (`display: none !important`), specific rules,
    /// exceptions already removed. One selector per entry.
    pub hide_selectors: ThinVec<nsCString>,
    /// Class/id selectors exempt from generic rules; feed back into
    /// content_classifier_engine_hidden_class_id_selectors.
    pub exceptions: ThinVec<nsCString>,
    /// True when a $generichide exception matched: skip the generic
    /// class/id pass entirely.
    pub generichide: bool,
}

#[no_mangle]
pub unsafe extern "C" fn content_classifier_engine_check_cosmetic(
    engine: *const ContentClassifierFFIEngine,
    url: &nsACString,
    out_result: *mut ContentClassifierCosmeticResult,
) -> nsresult {
    // null guards: engine, out_result -> NS_ERROR_INVALID_ARG
    // let result = (*engine).engine.url_cosmetic_resources(&url_str);
    // copy result.hide_selectors / result.exceptions into the ThinVecs,
    //   *out_result.generichide = result.generichide;
    // v1: DROP result.procedural_actions (unvalidated in the fork) and
    //   result.injected_script (scriptlets deferred, see §5 licensing).
    NS_OK
}

#[no_mangle]
pub unsafe extern "C" fn content_classifier_engine_hidden_class_id_selectors(
    engine: *const ContentClassifierFFIEngine,
    classes: &ThinVec<nsCString>,
    ids: &ThinVec<nsCString>,
    exceptions: &ThinVec<nsCString>,
    out_selectors: *mut ThinVec<nsCString>,
) -> nsresult {
    // converts to Vec<String> / HashSet<String>, calls
    // (*engine).engine.hidden_class_id_selectors(classes, ids, &exceptions)
    // appends the returned Vec<String> to out_selectors.
}
```

cbindgen picks both up into `content_classifier_ffi.h` (the generated header
`ContentClassifierEngine.h` already includes, line 8). [verify @161: the
cbindgen config for `content_classifier_engine` has no export allowlist that
needs extending; the `usize`-field struct precedent
(`ContentClassifierEngineSizes`) suggests ThinVec-of-nsCString fields are the
only new shape.]

## 2. C++ wrapper additions (`content_classifier_engine/ContentClassifierEngine.{h,cpp}`)

```cpp
// In ContentClassifierEngine.h (hand-written wrapper next to CheckNetworkRequest):

struct ContentClassifierCosmeticResult {   // C++ mirror of the FFI struct
  nsTArray<nsCString> mHideSelectors;
  nsTArray<nsCString> mExceptions;
  bool mGenerichide = false;
};

// One document-level cosmetic match against this engine's rules.
ContentClassifierCosmeticResult CheckCosmetic(const nsACString& aURL);

// Generic class/id pass. aExceptions comes from CheckCosmetic().mExceptions.
void HiddenClassIdSelectors(const nsTArray<nsCString>& aClasses,
                            const nsTArray<nsCString>& aIds,
                            const nsTArray<nsCString>& aExceptions,
                            nsTArray<nsCString>& aOut);
```

Implemented in the .cpp like `CheckNetworkRequest`: assert a valid engine,
convert inputs, call the FFI under the same locking regime the trunk uses for
every engine consumer — matching happens **under the service's `mLock`**
("Matching is done under mLock, as every other engine consumer does, so that
an engine is never in use without it held" — ContentClassifierService.cpp
1247–1248). `CheckCosmetic` is a single fast call (~µs; wl-adblock benches
p95 500 ns on the network path) so holding the lock on the main thread for
the duration is acceptable for one call per document load; if contention
shows in the Phase-3 benchmark, move it behind a MozPromise on
`mBuildThread` (pattern already exists: `ProbeFeature`, .cpp 1240–1263).

## 3. Service plumbing (`ContentClassifierService`)

Cosmetic rules live inside the same per-feature engines; no new engine kind.
One aggregation point:

```cpp
// Private on ContentClassifierService; main thread; holds mLock.
// Union across every ACTIVE engine (mCancelEngines + mCancelEnginesPBM +
// mAnnotateEngines + mAnnotateEnginesPBM, pointer-deduplicated):
// - union of hide_selectors
// - union of exceptions
// - generichide OR-ed
ContentClassifierCosmeticResult CosmeticsForURL(const nsACString& aURL);
```

Exception interaction stays inside the engine data: specific `#@#` exceptions
never appear in `hide_selectors`; `$generichide` collapses the generic pass;
the `exceptions` set only scopes generic class/id rules. Blocking-mode
exception features (`major-exceptions`/`minor-exceptions`) contain network
rules, not cosmetic ones, and contribute nothing here — no ordering concern.

Optional IDL surface (only needed if JS must probe — `about:url-classifier`
diagnostics; the native injection call site in §4 bypasses XPCOM):

```
// nsIContentClassifierService.idl additions
[scriptable, uuid(<new>)]
interface nsIContentClassifierCosmeticResult : nsISupports {
    readonly attribute Array<ACString> hideSelectors;
    readonly attribute Array<ACString> exceptions;
    readonly attribute boolean generichide;
};
// + on nsIContentClassifierService:
[implicit_jscontext] Promise probeCosmetic(in AString aURL);
```

## 4. Call site: document load → user sheet injection

**Hook point** [verify @161 for exact line/shape]: `dom/base/Document.cpp`,
`Document::EndDocumentLoad` — final URL known (post-redirect), initial DOM
built, before first paint completes. Guarded by:
`ContentClassifierService::IsEnabled()` +
`StaticPrefs::privacy_trackingprotection_content_protection_enabled()` (same
gate as `IsBlockingFeatureActive`, .cpp 1431–1451), skipping `about:*`,
`chrome:*`, non-web documents.

**Injection mechanism: `nsIStyleSheetService::USER_SHEET`** (constant
verified: `USER_SHEET = 1` in `layout/style/nsIStyleSheetService.idl`;
`AGENT_SHEET = 0`, `AUTHOR_SHEET = 2`).

1. On document load, call `CosmeticsForURL(documentURL)`.
2. Build CSS text: one rule per selector, `sel { display: none !important; }`.
3. Register as a `data:text/css;charset=utf-8,...` URI sheet with
   `LoadAndRegisterSheet(uri, nsIStyleSheetService::USER_SHEET)`.
4. Keep a small LRU (say 8 entries) of per-site (eTLD+1) sheets: register the
   new site's sheet on navigation, `UnregisterSheet` the evicted one. This
   bounds sheet count and keeps re-navigation instant.

Known limitation, accepted for v1: USER_SHEET sheets are process-global, so
site A's selectors are technically present while site B renders. Mitigations
in order of preference for v2: (a) per-document sheets — investigate
`Document::AddStyleSheet(sheet, SheetType::User)` plumbing [verify @161];
(b) keep the LRU small and rely on selector specificity; never use
`@-moz-document` scoping (removed for non-user sheets and fragile).

**Generic class/id pass (v2):** attach an `nsStubMutationObserver` to the
document (AttributeChanged / ContentAppended / ContentInserted), accumulate
class + id tokens, debounce, and when `!mGenerichide` call
`HiddenClassIdSelectors(classes, ids, mExceptions)` and re-register the
sheet. Cache per-document. This is exactly the uBO two-phase model
(`url_cosmetic_resources` doc comment: "all CSS ids and classes on a page
should be passed to hidden_class_id_selectors ... if the returned generichide
value is false").

**Scriptlet injection (v3, likely never for uBO lists):** `injected_script`
would need a scriptlet resource database. uBO's scriptlet bodies are uAssets
GPLv3 code — the same licensing wall as `etp_engine/data/` (Bug 2069902, see
`etp_engine/README.md` "data/ is not imported ... a licensing decision"). Do
not ship them; hide-selectors cover the visual goal. If scriptlets are ever
wanted they must be MPL-licensed reimplementations, and the FFI gains an
`out_injected_script: *mut nsACString` param (reserved now so the signature
does not break later).

## 5. Phasing and risk register

| Phase | Content | Risk |
|---|---|---|
| C1 | FFI exports + wrapper methods (§1–2), unit-level: check `Engine::from_rules` picks cosmetic rules from the 0001 lists | ThinVec/nsTArray layout, cbindgen regen [verify @161] |
| C2 | Service aggregation `CosmeticsForURL` + `EndDocumentLoad` hook + USER_SHEET LRU (§3–4) | EndDocumentLoad exact shape @161; main-thread lock hold time |
| C3 | `$generichide` + `#@#` verification against real EasyList rules; adblock-rust-compat harness (Phase 6 gate) gains cosmetic cases | procedural filters unsupported (measure gap) |
| C4 | v2 generic pass via mutation observer; sheet churn benchmarking | reflow cost of late-registered sheets; register sheet as early as possible |

Cross-cutting risks: (1) engines rebuilt asynchronously — a sheet built from
a stale engine is harmless (selectors simply stop matching; next navigation
rebuilds it) but listen for list-reload to invalidate the LRU proactively;
(2) `hidden_class_id_selectors` exceptions must be the *union* across engines
for the same document, or generic rules from one engine leak past another
engine's exception — §3's aggregation handles this; (3) memory: cosmetic
caches ride on the engines and are already counted by the existing memory
reporter, so `about:memory` needs no netnew reporter for C1–C2.
