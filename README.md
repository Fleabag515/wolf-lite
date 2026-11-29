# WolfLite

**LibreWolf, minus the weight.** A tinier, lighter, faster build of the
privacy-hardened Firefox fork — with uBlock-Origin-class blocking and
SponsorBlock **built directly into the browser** (no WebExtensions) — without
compromising privacy, quality, or performance.

## Status

Phase 0 nearly complete — see [docs/PLAN.md](docs/PLAN.md).

- Rust workspace: **34 tests green** across 3 crates
- Native blocking engine benchmarked: **p95 500 ns** per URL match (~2.8M req/s)
- SponsorBlock client **live-validated** against the real k-anonymity API
- Integration path verified: Firefox ≥158 ships `etp_engine` (in-tree fork of
  adblock-rust) with channel-cancel wiring, pref-gated off — we enable it
  (see [docs/design/native-blocking-integration.md](docs/design/native-blocking-integration.md))

## Launch it

**Windowed browser shell** (the thing you can actually launch):

```
cargo run -p wolf-shell --release      # native window: chrome bar + content view
```

What's real in it: unified local search start page fed by your browsing
history · engine-computed cosmetic hiding · fetch/XHR/element-src filtering
from the actual filter rules · SponsorBlock skipping on YouTube. Honest
scope: the embedded engine is the OS WebView2 as the *demo vehicle* — the
WolfLite product engine is Firefox/Gecko, built in CI (Phase 0 → 1).

**Component demo page** (the engines up close, in any browser):

```
cargo run -p wl-demo --release        # http://127.0.0.1:8080
```

## Interactive demo

The four component families run live in a tiny local web app (std-only HTTP
server, single Rust binary):

```
cargo run -p wl-demo --release     # then open http://127.0.0.1:8080
```

![demo](docs/img/demo.png)

Panels: blocking verdicts + cosmetic selectors (engine on a dedicated thread,
message-passed — the ownership model the in-tree XPCOM service will use) ·
SponsorBlock live k-anonymity lookup + simulated playback with server-side
skip decisions · unified local search with !bangs · session save/restore
benchmark (honest medians: warmup + split loops, ~100 µs @ 50 tabs).

## Layout

```
docs/PLAN.md            Phases 0–6, metrics, risks
docs/design/            Native-blocking integration spec (etp_engine TODO)
docs/research/          Search product · LibreWolf internals · build slimming +
                        Rust · native blocking · SponsorBlock · bsys6 CI
firefox/mozconfig.lite  Verified trim layer over LibreWolf's mozconfig
rust/
  wl-adblock/           Engine wrapper (adblock crate), settings, list policy
  wl-sponsorblock/      K-anonymity client, TTL cache, offline CSV, skip logic
  wl-session/           Fast, crash-safe session persistence
.github/workflows/      rust.yml (ready) · browser-build.yml (needs GHCR images)
scripts/                Baseline measurement helpers
upstream/               LibreWolf source + bsys6 clones (gitignored)
```

## Principles

1. **Measure everything.** No change lands without a benchmark delta.
2. **Trim safe.** Never remove accessibility, WebRTC, DRM, StartupCache,
   or security updates.
3. **Rust where Rust wins.** Integrated the way upstream ships Rust.
4. **Stay mergeable.** Minimal patches; rebase within 7 days of upstream.
5. **Licensing hygiene.** No GPLv3 uBO code in the MPL tree; SponsorBlock
   data used read-only with attribution (CC BY-NC-SA 4.0).

## Toolchain

git ✓ · Python ✓ · Rust 1.100 (cargo at `~/.cargo/bin`) · MSVC Build Tools ✓.
Full browser builds run in CI (Linux runners cross-compile Windows too) —
see `.github/workflows/browser-build.yml` prerequisites.
