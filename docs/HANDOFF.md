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
| `smoke-scheme.py` | Own pages work; some 90 ways for a website to get at them don't |
| `smoke-private.py` | Nothing of a private window is left; page helpers work there; a Tor window (with a stand-in for Tor) sends nothing around it |

## 8b. Private windows

Each is a process of its own (`go_private`), with your settings and bookmarks. The only thing in the
data folder it may change is a bookmark: everything else goes through `write_atomic` and
`remove_kept`, which do nothing there. `wl-demo/tests/private.rs` and `tor.rs` hold that down.

| | Private | Hides your address (Tor) |
|---|---|---|
| Dimming, ad blocking, YouTube | Yes | Yes |
| SponsorBlock | Yes, answers aren't written down | No, and what is saved isn't read |
| Add-ons (Windows) | Only allowed ones | Never |
| Engine's files, Linux | In `$XDG_RUNTIME_DIR` or `/dev/shm`, cache and HSTS too (`keep_engine_files_together`) | Same |
| Engine's files, Windows | `private`: in memory, or on disk if add-ons run there; shared by all private windows. While add-ons run in one, further ones share `private-beside`, in memory | `private-tor-PID` |

- **Allowing an add-on** is for one version (`private_for` in addons.json), so an update turns it
  off. Its own data waits in `private-addons` for the next private window. Those that need
  downloads, nativeMessaging or debugger, also as a permission they can ask for later
  (`optional_permissions`), or whose maker says no, can't be allowed.
- **One private window at a time has add-ons.** Each window is a process of its own, and in a shared
  engine the add-ons would see the tabs of all of them, while only one looks after what may run and
  keeps their data. So `claim_addons` lets one window have them. The others have none, nor its cookies.
- **Own pages**: the engine keeps add-ons away from its shop's address, which is 127.0.0.1 here, on
  any port (`--apps-gallery-url`, `engine_args`). They do run on `http://localhost:PORT`, which
  reaches the same server: there the pages don't get the key, so nothing is told or done.
- `private/with-addons` lists what that engine was started with. Its window looks
  whether addons.json has changed, takes away what isn't allowed any more and reloads its pages (`withdraw_addons`).
- In doubt (a list that can't be read, a folder that can't be deleted) there are no add-ons.
- **The port on Windows** asks for a key, which the shell gives to its own pages only
  (`key_for_own_pages`). Without it an add-on in a normal window could open a private window's
  port in a tab and read it. `/api/update` and `/api/window/start` need none in a normal window,
  because 0.4.2 and before hand over through them. For tests, `WOLFLITE_TEST_KEY` sets the key,
  only together with `WOLFLITE_DATA_DIR`.
- **Known limits**: an add-on isn't told that a window is private; it may miss the first page; it
  can send what it sees anywhere; deleting is not wiping; memory can be swapped to disk; if the
  X server goes first at logout, a private window's folder stays until the next start (told to end, it deletes it).
- **Names in a Tor window (Linux)**: `<link rel=dns-prefetch>` had the system look names up outside Tor,
  up to 0.4.2. `no_dns_prefetching` switches it off; `smoke-private.py` watches for it with strace.
- **Bookmarks**: a private window of 0.4.2 that is still open after an update writes them to the file
  itself. `Bookmarks::catch_up` reads the file again before a change if it is another one.
- **Files you save** stay, but the engine writes the address each came from next to it: into its
  extended attributes (Linux), or into its `Zone.Identifier` stream (Windows), of which only the mark
  that it is from the internet is kept. `downloads_private.rs`. Not reached on Windows: a file saved from
  a pop-up window that a website opened at a size of its own, because that window is the engine's.
- **One closes, another opens at once** (Windows): `private-folders.lock` keeps the process that
  deletes the first one's folder (`forget`) away until the engine of the second runs in it.
- **Without a channel** (`wl_channel`) a private window asks the ports of the others. It gets
  their keys for that in its environment (`keys_for` in `launch.rs`).
- `packaging/windows/smoke-private.py` tries all of this on Windows, in `shell-windows.yml`. Its website
  has to be `localhost`: on 127.0.0.1 no add-on runs.

## 8c. Windows: tested by starting it

`.github/workflows/shell-windows.yml` builds the release program on `windows-latest`, starts it
and drives it, then installs and uninstalls it. It runs for pull requests, for main, and for any
branch that is pushed to `wintest/NAME` (`git push origin HEAD:refs/heads/wintest/NAME`), which
is the way to get a Windows run without having Windows. What the program printed, its small data
files and pictures of the desktop are the artifact `windows-smoke`, also when a check fails.

| `packaging/windows/` | What it tests |
|---|---|
| `smoke.ps1` | Starts; own pages, also as the engine shows them; a page in a tab, its title, and page scripts reaching WolfLite (also from an https website); a second start through the pipe; a private window; killed and started again; 8090 or `WOLFLITE_PORT` taken; one that hangs; add-ons kept out of own pages; no process stays behind |
| `smoke-private.py` | Add-ons in private windows (section 8b), with add-ons of its own; the ports of other windows; files saved there |
| `test-install.ps1` | The README's installer line, against a pretend release on this computer; installing over an open WolfLite; uninstalling. Port 8090 is taken meanwhile |

- Without `WOLFLITE_HIDDEN=1` (which needs `WOLFLITE_PORT`) a WolfLite that can't start shows a
  message and waits for somebody to close it. An automatic test has to expect that.
- `release-shell.yml` has a shorter start-up test of its own.
- **One engine per folder.** WebView2 refuses to start (0x8007139F) in a folder in which it
  runs already if any of its switches differ. All private windows share a folder, so nothing in
  `engine()` (`main.rs`) may depend on the window or its port.
- **A port that another program has on all addresses** (0.0.0.0) can be taken on 127.0.0.1 all
  the same on Windows. `on_all_addresses` (`port.rs`) looks first.
- **One that hangs**: a second start says so and ends, as on Linux, whether all of it hangs or
  only its window. For the second, `/api/window/start` asks the window first, like the channel
  does (`is_staying`): the port is still tried when the channel gave no answer.
- **What a WolfLite leaves behind** is seen by a job object that the test puts itself in: every
  process that is started from then on belongs to it, whatever its name and its parent.
- Not covered: sound and video, real websites beyond example.com, add-ons from the catalogues,
  Tor windows, updating itself, more than one screen or a scaled one, Windows 10 (the runner is
  Windows Server 2025).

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
