# WolfLite — Full Project Handoff

Written for the next engineer/agent picking this up cold. Everything needed to
continue is here: the vision, the hard constraints, what exists, what's
measured, what's broken, and what to do next. Companion docs: [PLAN.md](PLAN.md)
(technical plan + CI debug trail), [BRAND.md](BRAND.md) (identity),
[../README.md](../README.md) (public face).

Date: 2026-11-30 · Repo: **github.com/Fleabag515/wolf-lite** (main, pushed) ·
Source-pipeline repo: **github.com/Fleabag515/wolflite-source**

---

## 0. Live state at handoff (read this if resuming mid-flight)

- **Source tarball v161.0-2**: building/compressing at
  `E:\wolf-work\build\librewolf-161.0-2.source.tar.gz` (background task).
  When it completes: run the staged script `/tmp/release-and-dispatch.sh`
  (recreates sha256 if missing → creates release **v161.0-2** on
  wolflite-source → uploads tarball + sha256sum → dispatches browser-build
  for **windows** and **linux** at version=161.0-2). Then arm a background
  watcher on the runs (5-min API polls; pattern: poll
  `/actions/runs?event=workflow_dispatch`, on failure pull job logs via
  `/actions/jobs/<id>/logs`).
- **Windows dind fix**: implemented (workflow `build-windows` job). First
  dispatch failed on the `./bsys6` argument bug (debug trail #8) — already
  fixed in the workflow; v161.0-2 is its first real test.
- **Split view shipped uncommitted→committed (c0ebece), compile-clean but
  RUNTIME-UNVERIFIED**: `/api/tabs/split` toggle, `ShellCommand::SplitLayout`,
  split-aware `apply_layout` in wolf-shell, chrome ⬓ button + tab badge.
  On resume: `cargo test --workspace` (full suite was interrupted), then
  launch `wolf-shell` and verify side-by-side panes via screenshot; check
  toggle-off, activate-while-split, and close-split-pane paths.
- First dind run (46409655507) failed pre-build on the argument bug — no
  signal yet on whether seccomp=unconfined fixes wine; that's what the
  v161.0-2 dispatch answers.

---

## 1. The vision (read this first)

WolfLite is a **frontier browser** — a commercial-quality, high-end product
that the user explicitly frames as a **multi-million-dollar venture**. Not a
hobby fork. The bar:

- **Insanely tiny.** WolfLite 161.0-1 already ships 84 MB tar.xz (−18%),
  107 MB AppImage / 111 MB deb+rpm (−25%) vs LibreWolf 161.0-1. Keep pushing:
  PGO+LTO, component trimming, en-US-only packaging, and eventually a Rust
  component architecture that shrinks the Gecko footprint itself.
- **Insanely fast.** Cold start, tab restore, search, and page-level latency
  all have numeric targets in PLAN §7. Current engine headroom: URL filter
  match p50 2.5 µs / p95 4.1 µs on real EasyList+EasyPrivacy (137,607 lines,
  103 ms build). Session file pipeline 74–122 µs @ 50 tabs.
- **Very private.** No telemetry anywhere, ever. uBO-class blocking built
  **into the browser** (not an extension), SponsorBlock built in, k-anonymous
  network reads only (4-char SHA-256 prefix, never a plaintext videoID).
  Search suggestions are computed locally and **nothing leaves the machine
  until Enter**.
- **Commercial quality.** The chrome must look like Chrome/Firefox/Search —
  tabs with the window controls in line, a real toolbar (URL pill, bookmarks,
  history, extensions, settings), polished design system (`ui.css`). No
  "demo with buttons". The user rejected exactly that once; the standard is
  "a million dollar project", sleek, done — not a checkpoint.

The brand is locked: **WolfLite** (docs/BRAND.md), own artwork
(docs/brand/wolf-mark.svg), full Mozilla-trademark-clean rebrand, MPL-2.0,
NOTICE file present.

## 2. Inspirations / reference projects

| Project | What we take from it |
|---|---|
| **Search** (searchbrowser.app) | The product bar: minimalist 14.9 MB WebKit browser, ~42 MB RAM, unified local-first search field, deferred-keystroke suggestions, !bang keywords, no AI/telemetry. PLAN §2a is the feature-parity table against it (shipped vs roadmap). |
| **uBlock Origin** (gorhill/uBlock) | The blocking feature bar. Reimplemented clean — uBO's GPLv3 code **never** enters our MPL tree; the engine is adblock-rust lineage (MPL), lists are runtime data. |
| **SponsorBlock** (sponsor.ajay.app) | Segment skipping, native. Data is CC BY-NC-SA 4.0 → read-only client + mandatory attribution (in About + start-page footer). |
| **LibreWolf** | The base: telemetry/reporting/crashreporter/updater/Pocket already removed, privacy defaults. We go further. |
| **Brave / adblock-rust** | Engine lineage. Firefox ≥158 ships an in-tree fork of it (`etp_engine`, adblock-rust 0.12.1) — this is the cornerstone of our native-blocking story. |

## 3. The two-vehicle architecture (critical to understand)

There are **two codepaths** and they are often confused:

1. **The product** = LibreWolf (Firefox 161 ESR-line) + our patch layer +
   trim mozconfig, built by **bsys6** (LibreWolf's build system) in CI,
   packaged from our own source tarball. This is the real browser. Repo:
   `patches/`, `.github/workflows/browser-build.yml`, source tarballs
   released on wolflite-source.
2. **The demo shell** = `rust/wolf-shell` + `rust/wl-demo`: a native tao/wry
   (WebView2) window that hosts the **real Rust components** (engine,
   SponsorBlock, search, session, bookmarks) and draws real browser chrome.
   It exists because we cannot iterate on a 6-hour Firefox CI build; it is
   honest about being WebView2 ("demo vehicle" is stated in its docs and
   footers).

The Rust components (`rust/wl-adblock`, `wl-sponsorblock`, `wl-search`,
`wl-session`) are **shared by both vehicles** and are the intended product
architecture (UniFFI/XPCOM integration, per PLAN phases 3–5).

### Native blocking (the big bet)

Firefox ≥158 ships **in-tree** `toolkit/components/content-classifier/`:
an adblock-rust 0.12.1 fork with FFI → `ContentClassifierService` XPCOM →
channel cancellation via `AsyncUrlChannelClassifier` — **pref-gated OFF**.
So "build a uBO-class engine into Firefox" became "enable + extend the one
Mozilla already ships":

- `patches/wl-native-blocking/0001-add-http-list-features.patch` (343 lines):
  feed EasyList-class lists via HTTP, build at Init() (ProcessListChanges is
  the only other build trigger), **plus the Fx161 classifier fixes folded in**
  (struct member `mHTTPListSource`, `FetchEngineDataFor*` declarations,
  `GetCString(const char*)`) — this exact content compiled green in CI.
- `0002-first-party-blocking.patch` (72 lines): `wolf.blocking.first_party`
  static pref, mirror:always (classification runs off-main-thread), inserted
  **order-correct** before the `zoom.maxPercent` group with the generated
  `StaticPrefs_wolf.h` declared in `modules/libpref/moz.build` pref_groups.
  Round-trip byte-verified against a staged tree (PLAN debug trail #9).
- Both are baked into source tarball **v161.0-2** (fork commit bbf1a3b);
  the CI runtime tree-fix steps are deleted. The old `161-fixes.patch` is
  gone — do not resurrect it.
- `PREFS.md`: settings + validation recipe (validation lane first:
  `test_list_urls` + `test_block` engines prove channel cancellation before
  real lists).
- `DESIGN-cosmetic-ffi.md`: cosmetic filtering via the 0.12.1
  `url_cosmetic_resources` API; **scriptlets are skipped** (uAssets = GPLv3,
  same wall as upstream Bug 2069902).

### SponsorBlock

`wl-sponsorblock` is live-validated: k-anonymity `GET
/api/skipSegments/:sha256HashPrefix` (4-char prefix), video-grouped response,
24 h TTL cache, sb-mirror CSV offline mode, 10 s timeout, polite UA, opt-in
by default. Browser-integration spec (UniFFI + WindowGlobal actor):
docs/design/sponsorblock-integration.md. **Attribution is mandatory** (CC
BY-NC-SA 4.0) and already appears in About + footers.

## 4. What exists right now (state of the world, 2026-11-30)

### Working and verified

- **48 workspace tests green**; clippy clean; perf lane release-only in CI
  (`.github/workflows/rust.yml`, wolf-shell excluded on Linux — GTK deps).
- **First real WolfLite browser build measured** (CI run 46298366766,
  Linux): tar.xz **84 MB (−18%)**, AppImage **107 MB (−25%)**, deb/rpm
  **111 MB (−25%)** vs LibreWolf 161.0-1. When comparing publicly you MUST
  label that the baseline bundles ~100 locales while WolfLite ships en-US
  only — that packaging choice is itself a WolfLite feature.
- **wolf-shell v3 = real browser chrome** (commit 4263395): undecorated
  tao window; chrome webview draws tab strip (per-tab ✕, ＋ new-tab, live
  titles), window controls **in line with the tabs**, toolbar (URL pill with
  security dot, ★ bookmark toggle, 🕘 history, 🧩 extensions menu with the
  four built-ins, ⚙ settings), one webview per tab in a
  `HashMap<u64, TabEntry>`, per-tab defense.js (engine fetch/XHR/element-src
  filtering + cosmetic CSS + SponsorBlock skip polling), bookmarks persisted
  to `temp/wl-demo/bookmarks.json` feeding the unified search index.
  Keyboard: Ctrl+T new tab, Ctrl+L focus URL, Esc closes menus. Window drag
  via `/api/window/drag`.
- **Full source pipeline replicated locally and released**: Firefox 161.0
  (GPG-verified, E:\wolf-work) → 70 patches (69 LibreWolf + our two) applied
  cleanly → layers → 1.18 GB tarball → release v161.0-1 on wolflite-source →
  CI consumed it successfully.
- **GHCR images pushed**: `ghcr.io/fleabag515/bsys6:{linux,windows}`
  (build-images.yml SUCCESS).
- Demo components live-verified: search cohesion boost, SponsorBlock skip
  mid-play, per-site exceptions honored by the defense layer, settings
  persistence, history/bookmarks feeding search.

### Run it locally (Windows machine)

```powershell
cd wolf-lite\rust
cargo run -p wl-demo --release      # component server, http://127.0.0.1:8080
cargo run -p wolf-shell --release   # native window; component server on 8090
cargo test --workspace              # 48 tests
cargo run -p wl-adblock --example list_bench --release  # real-list bench
```

### Patched Firefox tree

Kept at **E:\wolf-work\build\librewolf-161.0-2** (current tarball state;
deletable after the next release). Patch-regeneration staging workspace:
E:\wolf-work\patchregen\ (stage1 baseline → stage2 → stage3 final, with the
generation + round-trip recipe). Heavy work belongs on **E:** (~290 GB free;
C: has ~7 GB — treat C: as tight).

## 5. CI (the part that eats time — know before touching)

- `rust.yml` — green. wolf-shell excluded on ubuntu (glib-sys); perf lane
  release-only; bench lane.
- `build-images.yml` — green; pushes the two bsys6 images.
- `browser-build.yml` — dispatch-only; container
  `ghcr.io/fleabag515/bsys6:$TARGET`; **env-pins `HOME=/root`,
  `MOZBUILD_STATE_PATH`/`MOZBUILD`/`CARGO_HOME`/`RUSTUP_HOME` to /root paths**
  (GHA forces `HOME=/github/home` in containers, which hides image-baked
  toolchains); steps: source → strip Windows-only mozconfig options (linux)
  → reorder wolf pref block + declare `wolf` in `pref_groups` (python
  heredoc) → apply 161-fixes.patch → build → `echo en-US > shipped-locales`
  override → package tar.xz → best-effort extras (`continue-on-error`) →
  size report → upload `bsys6/librewolf-*`.

### Debug trail (7 diagnosed failures — full table in PLAN §6)

1. GHA container `HOME` override hiding /root toolchains → env pinning.
2. Windows-only mozconfig options (`--disable-update-agent` etc.) invalid on
   Linux → TARGET-conditional strip.
3. Firefox **StaticPrefList generator enforces non-decreasing
   first-dotted-segment groups** — `wolf.*` must sit between `widget` and
   `zoom`, not mid-privacy.
4. Generated per-group headers must be **declared** in the hardcoded sorted
   `pref_groups` list in `modules/libpref/moz.build` — else
   `StaticPrefs_wolf.h not found` 42 minutes into the build.
5. Patch 0001 was missing its `.h` hunks (draft description claimed edits
   that were not in the diff) — caught only by real compilation; lesson:
   **dry-run apply AND diff-verify every patch against the target tree**.
6. `SIGNING_KEY: unbound variable` (bsys6 `set -u`) + artifacts land in the
   bsys6 clone dir, not `$WORKDIR/artifacts`.
7. **Windows build (dind fix implemented)**: GHA `container:` jobs block
   wine's syscalls (`wine: socket : Function not implemented` during fxc2.exe
   shader compile). Fix: windows job = plain ubuntu runner, bsys6 windows
   image via `docker run --security-opt seccomp=unconfined`, named volumes
   for `/root` + `WORKDIR`, GHCR docker login. First dispatch failed at
   `exec: "source": executable file not found` — bsys6 stage names are
   ARGUMENTS (`./bsys6 source`), not commands (debug trail #8). Baseline to
   beat: **168.2 MB setup.exe**.

### Operational lessons (user-mandated workflow)

- **Long-running commands go in the background with notifications. Never
  foreground-hang.** The user cancelled a hung foreground `patch.sh` and it
  nearly killed the session; they then corrected explicitly. Multi-hour CI
  builds: dispatch, then monitor async.
- **Don't stop to ask.** Standing directive: "go absolutely hard core… do
  not stop until you're Complete, not a checkpoint." Make judgment calls,
  spawn subagents, keep moving.
- **Names/blockers are not excuses.** When blocked on a choice, decide and
  proceed ("you decide the names… don't let something like names be what
  stops you").
- GitHub auth = Git Credential Manager token (user Fleabag515, scopes
  repo+workflow). Fetch per-command via `git credential fill`; **never print
  it**.
- Windows Defender re-scans freshly written files → bench code needs warmup
  + split save/load loops.

## 6. Immediate next steps (in order)

1. **Windows setup.exe build** — dind fix implemented and dispatched on the
   v161.0-2 tarball (closes the "record real size vs 168.2 MB baseline"
   Phase-0 checkbox).
2. ~~Fold 161-fixes + order-correct prefs into patches, regenerate the
   tarball, drop CI tree-fix steps~~ — **DONE (v161.0-2, fork bbf1a3b)**.
3. **Phase 3**: enable etp_engine for real — validation lane
   (test_list_urls/test_block) first, then PREFS.md layer with EasyList/uBO
   sets; cosmetic FFI; UI (list management, per-site toggles, blocked-log).
   **Parity gate before removing bundled uBO**: adblock-rust-compat over
   EasyList + uBO lists + top-500-site breakage matrix.
4. **Phase 4**: SponsorBlock privileged JS actor (event-driven `<video>`
   observation, `currentTime` skip, mute), opt-in first-run UX, category
   toggles (filler/poi/chapter off per wiki).
5. **Phase 5**: wl-search → places/bookmarks feed; wl-session UniFFI
   component + in-browser 50-tab restore bench (target −30%).
6. **Roadmap from the Search parity table (PLAN §2a)**: sleeping tabs
   (discarded-tab lazy restore in wl-session), split view (two visible tab
   webviews — trivial in the shell), reading mode, serverless sync
   (file-based export/import first).
7. Phase 1 continuation: PGO+LTO experiments (runner RAM permitting; LTO
   needs ≥32 GB), runtime pref audit, cold-start bench.

## 7. Non-negotiables (do not violate while "improving" anything)

1. Never cut: **accessibility, WebRTC, EME/DRM, StartupCache,
   security-update flow**.
2. No GPLv3 uBO code or resources in-tree. Ever.
3. SponsorBlock: read-only client, k-anonymity only, attribution present,
   opt-in default. Contact Ajay before any commercial use of SB data.
4. No telemetry, ever. Privacy claims must be enforced by design + tests.
5. Trademark-clean: no Mozilla/LibreWolf branding reuse; own artwork only.
6. Stay mergeable: minimal patch layer; rebase within 7 days of LibreWolf
   releases.
7. Measure first: every perf/size claim needs a before/after number, and
   public size comparisons carry the locale-packaging label.

## 8. Environment facts

- Windows 11 machine, 86 GB RAM, cargo 1.100.1 at `~/.cargo/bin`, MSVC Build
  Tools. C: ~7 GB free → heavy work on **E:** (`/e/wolf-work`).
- Firefox upstream sources for diffing: `upstream/mozilla-files/` (trunk
  46b47ff2) in the repo; full 161 tree on E:.
- Ports: wl-demo standalone 8080; on Windows wolf-shell's embedded server 8090
  (another one if that is taken, kept in `port.json`: see wolf-shell/src/port.rs).
  On Linux wolf-shell opens **no** port: see 8a.
  WolfLite's own processes (a second start, private windows) ask each other over a
  Unix socket or named pipe instead, one per data folder: see rust/wl-channel.
- bsys6 env contract: `VERSION`, `TARGET`, `WORKDIR`, `SOURCE_URL` (tarball
  with top dir `librewolf-$VERSION/`), `SIGNING_KEY` (empty string ok),
  stage chain `source → build → package`.
- Patches register in `assets/patches.txt` (bsys6 does **not** glob);
  mozconfig layers append to `assets/mozconfig.new` (`mozconfig.my` layering
  is unimplemented upstream).

## 8a. Linux: no network port

WolfLite's own pages come from `wolf://localhost/...`, a scheme that is answered in the
process (`wolf-shell/src/scheme_linux.rs`, rules in `wl-demo/src/own.rs` and `gate` in
`wl-demo/src/lib.rs`). Windows is unchanged and still has its port.

- **Registered once** per web context, directly with WebKit and not through wry (which does it
  again for every webview, and WebKit complains), as `secure` and `display-isolated`. That needs
  a webview to exist, so the toolbar is made without an address, then the scheme is
  registered, then the toolbar is loaded.
- **Keeping websites out** doesn't rely on that alone. A tab goes to an own page only from
  another own page, or because WolfLite sends it there (`may_go`, `send_to`); /api/ can't be
  gone to at all. Every /api/ request needs both a known tab or toolbar whose page is an
  own one, and the key that is new with every start and written into the pages. Pages send it
  with `wlAsk()` (`assets/api.js`): use that, a plain `fetch` is refused. The only exception
  is `/api/addons/icon`, for `<img>`. WebKit does not enforce `X-Frame-Options` or
  `frame-ancestors` on a custom scheme.
- **Page scripts in websites** use wry's IPC (`with_bridge`) and get the routes in `PAGE_API`.
- **What earlier versions saved**: bookmarks of own pages get the new address when they are
  read (`own::old_page`), and the history leaves them out. The file changes with the next change
  you make. What own pages kept in localStorage starts anew once. `port.json` is only read.
- **Own pages must not keep anything in web storage**: it is cleared along with that of websites
  (8c). Put it in `Settings`. A unit test looks for it.
- **Together with an earlier version** (0.4.2 and before, which has a port and no channel):
  it is found by its port, looked up in /proc/net/tcp and then asked, so a start of the new one
  hands over to it, and after an update the new one waits until that port is let go of. The
  other way round can't work: an earlier version that is started while this one runs finds no
  port and runs next to it, with the same data folder. Files stay whole (they are replaced in one
  step), but the last one to save wins: a bookmark or setting changed in one of them can be lost.
- **One that hangs**: it has the lock (`running.lock`) and doesn't answer, so a second start says
  so and ends, instead of starting another one with the same data.
- **Tor windows**: Tor's own program still listens on a port of 127.0.0.1 (SOCKS), as the web
  engine has no other way to it. WolfLite itself doesn't.

**For tests only: `WOLFLITE_TEST_HTTP=PORT`** also answers over HTTP on 127.0.0.1:PORT, by
the rules of the port on Windows, so that scripts can drive the app with curl. Private windows
take any free port then (find it with `ss`). Any program on the computer can then control that
WolfLite, so it only works together with `WOLFLITE_DATA_DIR`, says so on stderr, and neither
`port.json` nor `WOLFLITE_PORT` switches it on. Don't set it for a WolfLite you use.

| `packaging/linux/` | What it tests |
|---|---|
| `smoke.sh` | Starts, loads pages, screenshot |
| `smoke-port.sh` | No process of WolfLite or the engine listens, whoever has 8090; hand-over; one that hangs; the test hook can't be on by accident |
| `smoke-channel.sh` | WolfLite's processes and each other; with a second argument also an earlier version |
| `smoke-scheme.py` | Own pages work; some 100 ways for a website to get at them don't; muting tabs; zoom |
| `smoke-site-data.py` | Cookies and site data: cleared by the button, at the end and at the next start, and what stays |
| `smoke-https.py` | HTTPS first: nothing goes out unencrypted, the warning page, and both together with zoom, muting, the search engine and clearing (its own proxy plays all sites; needs bubblewrap) |

## 8b. HTTPS first

An http address is tried with https; without a secure connection the tab shows `/insecure?n=ID`.
All decisions are in `wl-demo/src/https_first.rs`; `wolf-shell/src/secure_first.rs` passes on
what the engine does (`tab_events.rs`, `tab_events_linux.rs`). It is off in Tor windows, where
`encrypted_only` is stricter.

- **Decide within the engine's event**, never later in the event loop: "cancelled" is reported
  right after, and would be taken for the end of the new try.
- **Never send the tab on with a script run in the usual way** (`evaluate_script`): to the page that
  is a click of yours, and it could open windows and go fullscreen. `smoke-https.py` checks it (`/trap`).
- **On Linux WebKit goes to https by itself**: a content filter with `make-https`
  (`blocking_linux::upgrade`), so cookies, referrer and history are as for any link. The filter
  leaves out the addresses that open as they are (`https_first::webkit_rules`, which must agree with
  `secure_version`). It holds for the whole tab, and a frame from a host you continued to, or a form,
  that loads at the same moment switches it off, so the main answer is checked as well
  (`Way::answer`): one that came over http is dropped, and https is loaded instead.
- **On Linux nobody says whether a frame or the page itself navigates.** `Way::where_to` finds out by
  the address WebKit gives a moment *after* `Started`, not at once, and not at all if it is the one of
  the page that is there. Don't go by time: a question whether to leave the page can stay open.
- **A loop is told by what repeats**, not by its speed: the third jump to the same host since you last
  clicked or typed an address (`goes_round`), also if that host leads on to its "www." name first.
- **The address bar**: after `load_url` WebKit gives the new address even if the page that is there
  keeps the tab. `scheme_linux::address` says what is really shown, and `HasItLeft` looks 3 s after an
  address was typed whether anything began.
- **On Windows** the navigation is cancelled and started anew without a click
  (`go_securely` in `main.rs`).
- A small window of a website never goes to an http address itself, even if you continued to that
  host: a tab opens instead. Else the website could find out where you continued.
- **Windows was only ever compiled**, not run: the order of WebView2's events on errors, forms told
  by their Content-Type header, leaving its error page with `location.replace`, and going to https
  without a click (`Runtime.evaluate`, then `load_url` after 700 ms) are unproven. The script that
  leaves the error page (`on_the_error_page`) holds the warning's address, so it must do nothing on a
  website's page. That much was tried in Chrome.

## 8c. Clear cookies and site data

Settings > Cookies and site data: a button, and a switch for when WolfLite closes. The order is in
`wl-demo/src/site_data.rs`, the engine's part in `wolf-shell/src/site_data.rs`.

- **Websites are closed before anything is cleared**, never just reloaded: a page writes its storage
  back as it goes. Their tabs stay and are asleep meanwhile; those you see are loaded again.
- **At the end** (`leave` in `main.rs`) the windows are hidden, the pages closed, and after clearing,
  or 3 s, WolfLite ends. Not longer: one that is started meanwhile waits only 5 s.
- **What a page sends as it is closed outlives it** (`sendBeacon`, `fetch` with `keepalive`), and the
  answer could sign you in again. On Linux no cookies are taken while clearing, and then WebKit is
  told of another proxy and back, which makes it drop all requests (seen in 2.52: to give it the same
  one does nothing). Running downloads are stopped too, and the question says so: a website can
  start one by itself, so to spare them would let it choose to keep its cookie. On Windows neither
  exists, so there it clears a second time, 3 s later (1 s when it ends). An answer that comes even
  later can still set its cookie, so the line afterwards doesn't promise there that you are signed out.
- **Service workers outlive their pages**, and what one is writing while it is cleared can be there
  again afterwards, a database named after an identifier, say. So Linux clears twice, 0.5 s
  apart: the first time ends the workers. At a start none runs yet, so once is enough.
- **If the engine takes too long** (10 s at the start, 25 s for the button), sites may set cookies
  again and pages load, and its late answer changes nothing (`Finish`). It may still be deleting then.
- **`site-data-cleared`** in the data folder means that the profile is *clean*. It is written after
  clearing at the end, and deleted at every start. Without it, and with the switch on, the start clears
  before the first website loads (`clear_and_wait`). So a crash needs no special care. The toolbar is
  loaded after that too: while WebKit clears a few thousand files, it often came out empty.
- **Private windows on Linux** keep their cached files in their own folder, in memory (`cache_in` in
  `main.rs`; without XDG_RUNTIME_DIR in the data folder until they close). wry only sets where the other
  data is. Earlier versions left them in the usual cache; the button, or the switch, removes those too.
- **Not cleared**: site permissions, zoom, saved passwords and what forms remember, the list of
  downloads (Windows), `sb-cache.json`, and what you typed when a site had the browser ask for a
  password (until WolfLite closes; the page says so). Anything new that is kept per website belongs in there, or in this list.
- **Never use wry's `clear_all_browsing_data`**: on Windows it takes passwords and settings along.
- **Windows was only ever compiled. Don't release this there before it was checked on a real one**,
  first of all with add-ons that have a background service worker or use IndexedDB: that add-ons keep their data and
  go on working, as the page promises (Microsoft doesn't say). Small windows of websites are WebView2's
  own there and stay open; if there was one, the next start clears once more.

## 8d. SmartScreen (Windows)

Settings > Safety checks: a switch, off by default; on Linux one line says that there is no such
thing. The decisions are in `wl-demo/src/reputation.rs`, the engine's part in `main.rs` (`engine`,
`set_reputation_checks`).

- **It is decided when the engine starts**, by `--disable-features=msSmartScreenProtection`, so a
  change needs a restart (`/api/restart`, the way an update does it). Without that flag SmartScreen is on.
  `IsReputationCheckingRequired` is set as well, in case Microsoft drops the flag.
- **All webviews in one folder must be started alike**, or the engine refuses to start. So private
  windows with checks use `private-checked`, not `private`, and `runs()` is read once per process. A start
  right after closing can meet the old engine: the first window is tried once more when that has ended.
- **Never in Tor windows.**
- **Windows was only ever compiled**, and the addition to `test-install.ps1` never run. To look at first:
  what the address bar, the history and HTTPS first (8b) make of SmartScreen's warning page.
- **HTTPS first must not replace SmartScreen's warning.** Another WebView2 browser found that the engine
  gives both that and some failed connections as an unknown error. So with checks on, the error page is
  asked for `main-frame-error`, an element of Chromium's own (`IS_IT_THE_NETWORK`), and only with it
  comes WolfLite's warning. Without an answer the engine's page stays. Check on Windows: `http://` to
  Microsoft's test page, and to a site that refuses https. If the engine needs more than 3 s for its
  warning, WolfLite's "too slow" one can still come first; going on from there is checked again.

## 8e. Muting tabs

`TabInfo.sound` and `.muted` (in memory only), `/api/tabs/mute?id=&on=`, `ShellCommand::MuteTab`
and `wolf-shell/src/sound.rs`. WebKitGTK says that media a page muted itself plays, and is one
change behind with the volume, so on Linux `assets/sound.js` in each page and frame says how it is
with its own media, and `plays` in `sound.rs` puts that together with the engine's word. It runs in
a script world of its own ("wolflite"), with a message handler that only this world has: a page
can't speak for it or change the functions it uses. `assets/sound-page.js`, among the page's own
scripts, points it (with an event that both worlds see) at what it can't find by itself: media made
with `createElement` or `new Audio()`, new shadow roots, also closed ones, and WebAudio.

In doubt it shows a speaker too many: next to WebAudio that is on and connected (even if it is
silent just then) or during a call. One can be missing only if all media the script sees is muted
and something plays that it can't see: media that starts by `autoplay`, was made from HTML text or
by `cloneNode` and is never put in the page, or that is in a closed shadow root which came with the
page's HTML, or in an open one added as HTML later. A page can also hide its sound on purpose, by
getting at `sound-page.js` through the window of a frame from its own site, or by starting it from
such a window's functions; it can't show a speaker for nothing. Muting works in all these cases.

A small window that a page opens (`script_window`) shares the tab's scripts and message channel;
WebKit 2.52 does that even if it is given a user content manager of its own. So on Linux it counts
as the tab's: its sound shows on the tab, and it is muted with it. A page can't be asked which
window it is in, so when a small window closes, `forget` drops what was heard of since it opened.
A small window that is still open when its tab closes (or moves to another window) is unmuted then,
as it has no speaker or menu to do it with; closing it is the only way to silence it.
On Windows small windows are the engine's own and aren't muted with the tab.

Don't ask the page with a script instead of sound.js: that counts as a click for the pop-up
blocker. On Windows the sound of a tab is WebView2's own event (version 97 or newer; without
it the toolbar offers nothing). **Windows has only been compiled.** To check there: that the mute
survives going to another site, a reload and a crash (if not, call `sound::mute` again from the
page-load handler), that a video the page muted shows no speaker, and Ctrl+M in both split panes.

## 8f. The search engine

`wl-demo/src/search.rs` has the engines, their addresses and the check of an address of your own;
`Settings.search_engine` and `.search_custom` the choice. Pages never build a search address: they
ask `/api/search?q=` (with `&id=` the tab goes there), so a new engine is one more line in each
`match` there. A window that hides your address always uses DuckDuckGo (`tor` in `search::engine`).
Predictions: `suggest::web::ask` and `parse`. Bing's come from an address without documentation
(`qsonhs.aspx`); if they stop, that is why. **Windows has only been compiled.** To check there: the
choice in light and dark and with the keyboard, each engine with `c++ & c# 100% é オオカミ` from the
toolbar, the start page and a private window, predictions, Back after a search on the start page,
Enter in an input method, and whether WebView2's menu for selected text has a "search the web" item:
that one would ignore the choice.

## 8g. Zoom for each site

`wl-demo/src/zoom.rs` has the steps, what a site is (`www.` is dropped, all ports of a host are one,
WolfLite's own pages are `wolf://localhost`) and the levels, which are written to `zoom.json`: at most
500 sites, never 100%, and not from a private window. `Components.zoom` is the only truth. No command
says a percentage: `ShellCommand::Zoom { site }` goes to every window, and whoever sets a webview asks
`zoom_for` for the page it shows at that moment. The engine keeps a webview's level when it goes to
another site, so every page load sets one (`tab_events_linux.rs`, `tab_events.rs`).

"Clear history" and "Remember tabs and history" leave `zoom.json` alone, so it names the sites that
were zoomed; Settings > Display lists them and can remove each. On Linux WolfLite takes Ctrl and the
wheel before the page, so maps and drawing tools that use it themselves no longer get it (say so in
the release notes). A touchpad and Wayland, which turn finely (`Wheel`), are only tested as arithmetic.

**Windows has only been compiled.** WebView2 zooms by itself with Ctrl and the wheel and says so
afterwards; `zoom` in `tab_events.rs` replaces its level by WolfLite's next step. It counts as yours
only with Ctrl down and the mouse on that page, so a step can be lost if Ctrl is let go at once. To
check there: the keys (also of the number pad, held down, in both split panes, in the toolbar), that
Ctrl+0 is 100%, one step per notch from 67, at 30 and at 300, two tabs of a site and two private
windows on one (nothing may flicker), going between sites at 150% and 100% also with Ctrl held, the
first page of a new tab, that the toolbar and add-on windows never zoom, maps, PDFs, sign-in windows,
pinching (which `with_hotkeys_zoom` switches on, and which must not change the percentage), and a
display at 125% or 150%.

## 8h. How those six work together

8b to 8g came in as one batch. `smoke-https.py` drives them together, over https, in a normal and a
private window.

- **Every way to an address goes through `navigate` or `show_tab`** in `wl-demo/src/lib.rs`, and so
  through `aim`: also a search, and a search engine that leads on to http.
- **HTTPS first's warning is one of WolfLite's own pages**: it is as big as those (`wolf://localhost`
  in `zoom.json`), and its zoom never counts for the site it is about.
- **`muted` belongs to the tab, not to its page**, so it outlives going to https, the warning, and
  clearing. A tab whose page was closed for that has no sound (`sounds` ignores what it still says).
- **Clearing leaves `settings.json` and `zoom.json` as they are.**
- **Private windows leave the files of the normal ones alone**, which includes not deleting any: their
  `remember_tabs` is always off, and to show that in Settings once deleted the saved tabs and visits.
- **Settings** has comfort first (Search, Display, YouTube), then privacy and security (Tabs and history,
  Cookies, Secure connections, Safety checks, Pop-ups, Content blocking). "Save settings" at the end is for
  Content blocking and SponsorBlock only, so these two stay last.

**Known, and not fixed.** All of it was seen on Linux:

- HTTPS first: a hostile page that cancels your navigation and starts one of its own to a server that
  never answers stays there under the address you typed, with the lock (`HasItLeft` takes the page's own
  navigation for yours). WolfLite without HTTPS first has this too.
- HTTPS first: websites can make the warning show up for a site that has https (`goes_round` blames the
  last address, whoever sent the tab in circles), and "Continue anyway" then goes there unencrypted.
  A secure page that loads itself again by its http address gets the warning on the third load.
- Clearing: a page whose script is still busy as its tab closes can set its cookie again afterwards, or
  make clearing take up to 25 s or fail. Ending the web processes first may help; nobody has tried.
- Clearing: a website's tab you switch to meanwhile can be left with "Operation was cancelled".

## 9. Honest limitations (say these out loud, don't hide them)

- wolf-shell uses the OS WebView2, not Gecko. Network/request interception
  does not exist in wry, so shell-level blocking is app-layer (fetch/XHR/
  element-src + cosmetic CSS), labeled honestly everywhere. The pre-request
  blocking claim rests on the Firefox product (etp_engine), not the shell.
- Locale savings are packaging, not code. PGO/LTO not yet enabled. Engine is
  adblock-rust 0.13.6 in the shell vs the in-tree 0.12.1 fork — re-bench
  in-tree during Phase 3 (API difference: use `check_network_request(&Request)
  .should_block()`, there is no `.matched` field; `Engine` is `!Send+!Sync`,
  so it lives on its own thread behind an mpsc).
- Scriptlets (uBO's most advanced cosmetics) are GPL-blocked; v1 cosmetic
  support is selectors-only.
- The Windows installer build is the one artifact pipeline not yet green.
