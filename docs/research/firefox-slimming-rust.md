# Research: Firefox build slimming + Rust integration

Compiled 2026-11-29. Flags verified against mozilla-central tip configure
sources (hg.mozilla.org) + official docs.

## 1. Verified slimming flags (low risk)

| Flag | Effect | Risk |
|---|---|---|
| `ac_add_options --disable-tests` | test programs; big build-time/disk win | none |
| `ac_add_options --enable-release` | release eng settings + full Rust opts | none |
| `ac_add_options MOZ_PGO=1` | PGO: instrumented build → profileserver → profile-use rebuild; strongest sanctioned startup win | none; slow builds |
| `ac_add_options --enable-lto=cross` | LTO incl. Rust (`full|thin|cross` in lto-pgo.configure); full LTO+PGO beneficial on Linux/Windows x86_64 | low; long builds |
| `ac_add_options --disable-crashreporter` | Breakpad client | low; lose crash reports |
| `ac_add_options --disable-updater` | MOZ_UPDATER + maintenance service | none (our release model) |
| `ac_add_options --disable-update-agent` / `--disable-default-browser-agent` / `--disable-notification-server` / `--disable-push-notification-helper` | Win/macOS background helpers | none |
| `ac_add_options --disable-parental-controls` | Win parental-controls glue | none |
| `ac_add_options --disable-necko-wifi` | WiFi geolocation scanner | none |
| `ac_add_options --disable-debug-symbols` | debug info (toolchain.configure:2322) | low; harder local crash triage |
| `ac_add_options --enable-strip` | stripped libs | low |
| `ac_add_options --disable-pref-extensions` | autoconfig JS support | low-medium; breaks enterprise autoconfig |

Don't exist: `--disable-geolocation`, `--disable-extensions`, `--disable-webapp-runtime`.
Windows PDB separation: `export MOZ_COPY_PDBS=1`.
Real-world LibreWolf-derived builds ship the core trio `--disable-crashreporter
--disable-updater --disable-tests` (Guix patch, PKGBUILD, FreeBSD port).

Sources: [build options docs](https://firefox-source-docs.mozilla.org/setup/configuring_build_options.html), [PGO docs](https://firefox-source-docs.mozilla.org/build/buildsystem/pgo.html), hg.mozilla.org configure files.

## 2. Flags to AVOID (quality breakers)
- `--disable-accessibility` — kills screen readers
- `--disable-webrtc` — kills getUserMedia/video calls
- `--disable-eme` — kills DRM (Netflix)
- `--disable-startupcache` — regresses startup

## 3. Packaging-level slimming
- **Locales:** single-locale packaging via `mach package-multi-locale` with
  `MOZ_CHROME_MULTILOCALE` (mach_commands.py:4068); langpacks ship as separate
  .xpi. ← biggest lever given LibreWolf bundles ~100 locales.
- **Fonts:** Firefox bundles only Twemoji emoji font — no font savings on Windows.
- **Symbols:** official packages already stripped.

## 4. Rust integration paths
**(a) In-tree Rust XPCOM — feasible for a fork.** mach drives cargo/rustc;
crates via `moz.build` (`RustLibrary`); helper crates `xpcom`, `nserror`,
`nsstring`, `moz_task`; `#[xpcom(implement(...))]` macro; shipped precedents
`kvstore`, `cert_storage`, `bookmark_sync`. Chrome-JS exposure via
[UniFFI / uniffi-bindgen-gecko-js](https://firefox-source-docs.mozilla.org/rust-components/index.html).
For an owner of the tree: new crate + moz.build + registration, rebuilt per
Firefox rev, no stable ABI. **Effort: weeks, not months.**
Docs: [Writing Rust Code](https://firefox-source-docs.mozilla.org/writing-rust-code/index.html), [XPCOM in Rust](https://firefox-source-docs.mozilla.org/writing-rust-code/xpcom.html).

**(b) Out-of-process helper.** Precedents: GMP plugins (sandboxed IPDL),
Utility Process. Standalone Rust binary over local socket is lower-friction:
decoupled from Firefox API churn, crash-isolated; costs IPC latency + packaging.

**(c) Precedents.** [Brave adblock-rust](https://github.com/brave/adblock-rust)
(MPL-2.0, crate `adblock`, "used by several projects, including browsers");
Stylo + WebRender prove large-scale Rust in Gecko.

## 5. Startup bottlenecks worth targeting
- **about:home/activity-stream** — startup page; startup-cache mitigations
  ([mconley blog](https://blog.mozilla.org/performance/2020/07/16/improving-firefox-startup-time-with-the-abouthome-startup-cache))
- **Chrome JS parsing** — omni.ja front-end JS; StartupCache/ScriptPreloader
  bytecode caching; shrinking chrome JS helps cold start (bug 1364235)
- **Session store** — `sessionstore.jsonlz4` grows with tabs/history
  ([mconley perf updates](https://mikeconley.ca/blog/2019/04/08/firefox-front-end-performance-update-16))
- Extension startup (XPIProvider/XPIDatabase) — plausible, weakly sourced
- **PGO+LTO** — strongest sanctioned win
