<p align="center">
  <img src="docs/brand/wolf-mark.svg" width="88" alt="WolfLite">
</p>

<h1 align="center">WolfLite</h1>

<p align="center">
  <b>LibreWolf, minus the weight.</b><br>
  Tinier · lighter · faster — with uBlock-Origin-class blocking and
  SponsorBlock <b>built into the browser</b>, not bolted on as extensions.
</p>

<p align="center">
  <a href="https://github.com/Fleabag515/wolf-lite/actions/workflows/rust.yml"><img alt="rust CI" src="https://img.shields.io/github/actions/workflow/status/Fleabag515/wolf-lite/rust.yml?branch=main&label=rust%20CI"></a>
  <a href="https://github.com/Fleabag515/wolf-lite/actions/workflows/build-images.yml"><img alt="images" src="https://img.shields.io/github/actions/workflow/status/Fleabag515/wolf-lite/build-images.yml?label=bsys6%20images"></a>
  <a href="https://github.com/Fleabag515/wolf-lite/actions/workflows/browser-build.yml"><img alt="browser build" src="https://img.shields.io/github/actions/workflow/status/Fleabag515/wolf-lite/browser-build.yml?label=browser%20build"></a>
  <img alt="license" src="https://img.shields.io/badge/license-MPL--2.0-blue">
  <img alt="engine" src="https://img.shields.io/badge/engine-Firefox%20161%20%2B%20etp__engine-6ea8fe">
</p>

---

**WolfLite is not affiliated with Mozilla or the LibreWolf project.**
Uses [SponsorBlock](https://sponsor.ajay.app/) data licensed under CC BY-NC-SA 4.0.

## Why

LibreWolf strips the nasty stuff (telemetry, Pocket, adware) but still ships a
168 MB installer, ~100 bundled locales, and its privacy story rides on
WebExtensions. WolfLite's thesis:

1. **Firefox already ships an adblock engine in-tree** — `etp_engine`, an
   adblock-rust fork landed in Firefox 158 (Bug 2013888), wired to cancel
   network requests, pref-gated off. We turn it on, point it at EasyList /
   EasyPrivacy / uBO lists, relax first-party, add cosmetic-filter FFI —
   **uBO-class blocking with zero extensions**.
2. **SponsorBlock belongs in the browser** — a read-only, k-anonymity-first
   Rust client (never transmits the video ID), with skip decisions served to
   a privileged page observer.
3. **Lean is a feature** — single-locale packaging (−1.5–2 GB packaged locale
   data pre-compression), verified trim mozconfig (LTO, agent removals,
   strip; PGO once runner sizing is proven), honest benchmark gates.

## Numbers (measured, release builds)

**First full WolfLite browser build (CI, Linux x86_64) vs LibreWolf 161.0-1:**

| Artifact | WolfLite | LibreWolf | Δ |
|---|---|---|---|
| tar.xz | **84 MB** | 102.4 MB | **−18%** |
| AppImage | **107 MB** | 142.3 MB | **−25%** |
| deb / rpm | **111 MB** | 148.3 MB | **−25%** |

*Labeling: LibreWolf bundles ~100 locales; WolfLite ships en-US (+ separate
langpack path) — that packaging choice is itself a WolfLite feature, and any
public comparison carries this label.*

| Metric | Result |
|---|---|
| URL filter match p95 — real EasyList + EasyPrivacy (137,607 lines) | **4.1 µs** (target < 50 µs) |
| Engine build from production lists | **103 ms** |
| Cosmetic selectors on a typical page | 431 |
| 50-tab session restore (file pipeline) | **74–122 µs** / 1.4 KiB |
| Unified search p95 @ 10k docs (budget 50 ms) | well under budget |

Targets: **−15 % installer size** (beaten on Linux), **−15 % cold start**,
**−30 % 50-tab restore**, tracked in [docs/PLAN.md](docs/PLAN.md).

## The pieces

```
firefox/mozconfig.lite        verified trim layer (appended to LibreWolf's mozconfig)
patches/wl-native-blocking/   apply-checked etp_engine patches + settings + cosmetic FFI design
rust/
  wl-adblock      blocking engine (adblock crate) — network + cosmetic, serialization
  wl-sponsorblock k-anonymity client, TTL cache, offline CSVs, skip logic
  wl-session      compressed crash-safe session store + Firefox session import
  wl-search       unified local search (history/bookmarks/tabs/downloads + !bangs)
  wl-demo         component server (lib) + interactive demo
  wolf-shell      windowed browser shell driving the real components
scripts/                      baseline + measurement helpers
docs/                         plan · research · design · brand
```

## Launch it

**Windowed browser shell** (chrome bar + content, engine-filtered):

```
cargo run -p wolf-shell --release
```

- Search-first start page fed by your browsing history
- Engine-computed cosmetic hiding + fetch/XHR/element-src filtering
- SponsorBlock auto-skip on YouTube (opt-in, k-anonymity, read-only)
- History / Settings / About pages (per-site exceptions, category toggles)

**Component demo** (the engines up close): `cargo run -p wl-demo --release` →
http://127.0.0.1:8080

| Start page | Shell window |
|---|---|
| <img src="docs/img/start.png" width="420"> | <img src="docs/img/demo.png" width="420"> |

Honest scope: the shell embeds the **OS WebView2** as its demo vehicle; the
WolfLite *product* engine is Firefox/Gecko, built in CI (below).

## Browser builds (CI)

The full pipeline runs on GitHub Actions, no local build needed:

1. `build-images.yml` — bakes bsys6 toolchain images into GHCR (linux ✓, windows ✓)
2. `browser-build.yml` — builds WolfLite from our source tarball via bsys6:
   single-locale (en-US), trim mozconfig, native-blocking patches; publishes
   artifacts + per-platform size report
3. Source tarball: `Fleabag515/wolflite-source` releases
   (`librewolf-<version>.source.tar.gz` — Firefox source + LibreWolf patches +
   WolfLite layers, the bsys6 `SOURCE_URL` contract)

## Development

```
cargo test --workspace          # 48 tests
cargo run --release -p wl-adblock --example list_bench -- easylist.txt easyprivacy.txt
cargo run --release -p wl-adblock --example bench
cargo run -p wl-session --example session_bench
```

License: **MPL-2.0** (see LICENSE, NOTICE). No GPLv3 uBO code is vendored;
engine lineage is the MPL `adblock` crate; filter lists are runtime data.

## Principles

1. **Measure everything.** No change lands without a benchmark delta.
2. **Trim safe.** Never remove accessibility, WebRTC, DRM, StartupCache,
   security updates.
3. **Rust where Rust wins** — integrated the way upstream ships Rust
   (UniFFI/XPCOM, kvstore pattern).
4. **Stay mergeable.** Minimal patches on LibreWolf; rebase within 7 days.
5. **Licensing hygiene.** MPL tree, no GPL contamination, attribution kept.
