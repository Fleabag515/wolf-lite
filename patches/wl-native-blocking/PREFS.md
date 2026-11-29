# WolfLite native blocking — settings layer (prefs)

Draft settings-layer additions for the content-classifier blocking stack
(`privacy.trackingprotection.content.*`, WolfLite netnew prefs). Written in
librewolf.cfg / wolf.cfg style: `defaultPref()` sets the factory default and
stays user-overridable; `lockPref()` hard-pins (use only for prefs users must
not flip — WolfLite default is `defaultPref` everywhere so users can opt out).

**Status: DRAFT.** Sections A–C depend on `patches/wl-native-blocking/0001-add-http-list-features.patch`
and `0002-first-party-blocking.patch` (Firefox 161 rebases of trunk 46b47ff2
drafts). Section D (validation recipe) works on **stock Firefox ≥158/161 with
no patches** and must pass end-to-end BEFORE 0001 is applied or shipped.

Pref names and defaults below are taken from the trunk
`modules/libpref/init/StaticPrefList.yaml` content-classifier block
(lines 18675–18782, local copy: `upstream/mozilla-files/pref-block.txt`).

---

## A. Enable the stack (works today — upstream machinery, pref-gated off)

```js
// ── WolfLite native blocking ─────────────────────────────────────────────
// Content classifier = the Bug 2013888 / etp_engine stack that cancels and
// annotates channels directly (no WebExtensions).

// Master switches (service enables when either is true).
defaultPref("privacy.trackingprotection.content.protection.enabled", true);
defaultPref("privacy.trackingprotection.content.annotation.enabled", true);

// Feature selection. ORDER MATTERS: exception features (major-exceptions,
// minor-exceptions) MUST come last — Cancel-mode classification chains
// matched_rule across engines in this order so exceptions can override
// earlier hits (PopulateActiveEngineListFromFeatureNames warns otherwise).
// easylist / easyprivacy / ublock-filters are WolfLite HTTP-source features
// (patch 0001); before 0001 lands, use the validation recipe in section D
// (engines = "test_block") instead of this list.
defaultPref("privacy.trackingprotection.content.protection.engines",
  "easylist,easyprivacy,ublock-filters,trackers,social-trackers,fingerprinters,email-trackers,cryptominers,major-exceptions,minor-exceptions");
defaultPref("privacy.trackingprotection.content.annotation.engines",
  "easylist,easyprivacy,ublock-filters,trackers,social-trackers,fingerprinters,email-trackers,cryptominers,major-exceptions,minor-exceptions");

// Private browsing: same set. (Split out only if WolfLite ever wants a
// weaker PBM policy.)
defaultPref("privacy.trackingprotection.content.protection.engines.pbmode",
  "easylist,easyprivacy,ublock-filters,trackers,social-trackers,fingerprinters,email-trackers,cryptominers,major-exceptions,minor-exceptions");
defaultPref("privacy.trackingprotection.content.annotation.engines.pbmode",
  "easylist,easyprivacy,ublock-filters,trackers,social-trackers,fingerprinters,email-trackers,cryptominers,major-exceptions,minor-exceptions");

// The classic-ETP → content-pref mirror (ContentClassifierPrefMirror).
// 0 = off, 1 = mirror ETP prefs onto the content prefs (NIGHTLY default),
// 2 = stop mirroring, keep mirrored values as user prefs. WolfLite pins
// its own content.* values, so mirroring must stay off or it would fight
// our defaults when the user toggles classic ETP.
defaultPref("privacy.trackingprotection.content.mirror.mode", 0);

// Only after section D passes in the release configuration: stop running
// the legacy url-classifier per-channel lookups while the content
// classifier engine is active (avoids double matching; Nightly default).
defaultPref("privacy.trackingprotection.urlclassifier.disable_for_channel_classifier", true);
```

Notes:

- `trackers` etc. keep their ETP semantics (third-party only unless 0002's
  `wolf.blocking.first_party` is true — it defaults to true in WolfLite).
- `fingerprinters` uses the non-passive filter (images/media never blocked).
- `harmful-addon` (Mozilla's non-recommended-add-on blocking) is intentionally
  NOT in the WolfLite set; add `"harmful-addon"` if that is ever wanted.
- Per-site exceptions: each feature gates on its scoped pref
  (`mReferencedScopedPref`); the easylist/easyprivacy/ublock-filters features
  reuse the trackers scoped pref (`PRIVACY_TRACKINGPROTECTION_CONTENT_ENABLED`),
  so the existing per-site "tracking content" toggle suppresses ad blocking
  for that site too.

## B. List URLs (netnew, patch 0001)

`|`-delimited HTTPS list URLs per HTTP-source feature. When a pref is empty,
the compile-time defaults from 0001 are used (easylist.to for EasyList /
EasyPrivacy, uAssets `quick-fixes.txt` for ublock-filters). Ship the cfg
entries empty-by-default-pref so distro/packagers can point at mirrors without
touching the browser build:

```js
defaultPref("privacy.trackingprotection.content.http_list_urls.easylist", "");
defaultPref("privacy.trackingprotection.content.http_list_urls.easyprivacy", "");
defaultPref("privacy.trackingprotection.content.http_list_urls.ublock-filters", "");
// Example override (do not ship commented-in):
// defaultPref("privacy.trackingprotection.content.http_list_urls.easylist",
//   "https://mirror.example/easylist.txt|https://fallback.example/easylist.txt");
```

Rules of the road: HTTPS only in shipped defaults (the loader uses a system-
principal channel with `LOAD_BYPASS_URL_CLASSIFIER`, so it will happily fetch
plain HTTP — keep that for local testing only); lists are runtime data, never
vendored (licensing, see `etp_engine/README.md` re Bug 2069902).

## C. First-party blocking (netnew, patch 0002)

```js
// uBlock Origin-style blocking: classify (and cancel) first-party requests
// too, not just third-party. Default true = WolfLite product decision;
// upstream Firefox keeps third-party-only ETP semantics.
defaultPref("wolf.blocking.first_party", true);
```

This relaxes `ContentClassifierFeatureUtils::ShouldClassifyForETP` to
`aMode == Annotate || wolf_blocking_first_party() || (ThirdParty() && !AddonMayLoad())`.
Setting it false restores exact upstream behavior. It is independent of the
per-site scoped-pref exceptions (see section A notes).

## D. Validation recipe — run BEFORE applying 0001

Goal: prove the channel-cancellation path end-to-end using **only upstream's
stock test HTTP path** (`FetchEngineDataForTestFeature` → `FilterListLoader`),
no WolfLite code. Two lanes; do (D1) in CI, (D2) manually if you want eyes on
it.

### D1. Upstream browser-chrome tests (preferred, no manual setup)

```sh
./mach test toolkit/components/content-classifier/test/browser/ \
    --set-pref privacy.trackingprotection.content.testing=true
```

The blocking test (`browser_content_classifier_blocking.js`, per the design
notes in `docs/design/native-blocking-integration.md`) drives `test_block`
end-to-end: builds the engine from `test_list_urls`, cancels a matching
channel, and asserts the content-blocking event. Green here = engine build +
fetch + classification + `MaybeCancelChannel` (`NS_ERROR_TRACKING_URI`) all
work on this tree.

### D2. Manual end-to-end (local lists, observable cancellation)

1. Serve a two-line adblock-format test list on localhost:

   `test-blocklist.txt`:
   ```
   ||blocked.example.test^
   /native-ads/
   ```

   `python -m http.server 8000` in its directory. (`test_list_urls` accepts
   plain HTTP — system-principal fetch; fine locally, never in production.)

2. Temporary prefs (user.js or a scratch profile — NOT the shipped cfg):

   ```js
   pref("privacy.trackingprotection.content.protection.enabled", true);
   pref("privacy.trackingprotection.content.protection.test_list_urls",
        "http://127.0.0.1:8000/test-blocklist.txt");
   pref("privacy.trackingprotection.content.protection.engines", "test_block");
   // Fires observer "test-content-classifier-filter-lists-loaded" when the
   // engine rebuild settles — await it before probing.
   pref("privacy.trackingprotection.content.testing", true);
   ```

3. Verify:
   - Console/observe `test-content-classifier-filter-lists-loaded` (the
     `privacy.trackingprotection.content.testing` notification),
     `NS_CONTENT_CLASSIFIER_FILTER_LISTS_LOADED_TOPIC` in
     `nsIContentClassifierService.idl`.
   - `about:url-classifier` → probe blocking against a request for
     `http://blocked.example.test/x` → status Hit, feature `test_block`.
   - Load any page whose subresource URL matches the rule → devtools shows
     the request cancelled (`NS_ERROR_TRACKING_URI`) and the shield logs a
     STATE_BLOCKED tracking-content event. That is `AsyncUrlChannelClassifier`
     → `ClassifyForCancel` → `MaybeCancelChannel` working end-to-end.
   - Optional annotate lane: mirror the prefs with
     `privacy.trackingprotection.content.annotation.enabled=true`,
     `.annotation.test_list_urls`, `.annotation.engines="test_annotate"` and
     confirm classification flags appear on the channel without cancellation.

4. Reset: set `.protection.enabled=false` (and annotation false) — engines
   tear down via the enabled-flip path.

### D3. After 0001 + 0002 land (smoke test for the WolfLite features)

```js
defaultPref("privacy.trackingprotection.content.protection.enabled", true);
defaultPref("privacy.trackingprotection.content.protection.engines", "easylist");
defaultPref("privacy.trackingprotection.content.http_list_urls.easylist",
            "http://127.0.0.1:8000/test-blocklist.txt"); // local only
```

Expect: same loaded notification, then cancellation of a matching subresource;
with `wolf.blocking.first_party=true` (default) also a first-party match. Then
switch to the section A production engine list + HTTPS URLs and repeat on a
real ad-heavy page.

## E. Hygiene — never ship

```js
// TEST-ONLY. Never set in wolf.cfg / shipped defaults:
//   privacy.trackingprotection.content.testing                (test notification)
//   privacy.trackingprotection.content.testing.use_test_trackers_engines
//       (swaps test_block/test_annotate in wherever "trackers" is listed)
//   privacy.trackingprotection.content.protection.test_list_urls
//   privacy.trackingprotection.content.annotation.test_list_urls
// Keep the shipped defaults untouched ("" / false) so the test path stays
// dormant; the validation recipe above sets them per-profile only.
```

Locking policy: everything in A–C ships as `defaultPref()` (user may disable
native blocking). If a hard-pin is ever required, `lockPref()` the three
`http_list_urls` prefs and `mirror.mode` (mirror.mode must never be allowed to
flip to 1 on a WolfLite build — it would clobber the engines selection);
leave the enabled/engine prefs unlocked.
