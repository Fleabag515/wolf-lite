# LiteWolf — Full Project Handoff

Written for the next engineer/agent picking this up cold. Everything needed to
continue is here: the vision, the hard constraints, what exists, what's
measured, what's broken, and what to do next. Companion docs: [PLAN.md](PLAN.md)
(technical plan + CI debug trail), [BRAND.md](BRAND.md) (identity),
[../README.md](../README.md) (public face).

Date: 2026-11-30 · Repo: **github.com/Fleabag515/litewolf** (main, pushed) ·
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

LiteWolf is a **frontier browser** — a commercial-quality, high-end product
that the user explicitly frames as a **multi-million-dollar venture**. Not a
hobby fork. The bar:

- **Insanely tiny.** LiteWolf 161.0-1 already ships 84 MB tar.xz (−18%),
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

The brand is locked: **LiteWolf** (docs/BRAND.md), own artwork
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
- **First real LiteWolf browser build measured** (CI run 46298366766,
  Linux): tar.xz **84 MB (−18%)**, AppImage **107 MB (−25%)**, deb/rpm
  **111 MB (−25%)** vs LibreWolf 161.0-1. When comparing publicly you MUST
  label that the baseline bundles ~100 locales while LiteWolf ships en-US
  only — that packaging choice is itself a LiteWolf feature.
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
cd litewolf\rust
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
  LiteWolf's own processes (a second start, private windows) ask each other over a
  Unix socket or named pipe instead, one per data folder: see rust/wl-channel.
- bsys6 env contract: `VERSION`, `TARGET`, `WORKDIR`, `SOURCE_URL` (tarball
  with top dir `librewolf-$VERSION/`), `SIGNING_KEY` (empty string ok),
  stage chain `source → build → package`.
- Patches register in `assets/patches.txt` (bsys6 does **not** glob);
  mozconfig layers append to `assets/mozconfig.new` (`mozconfig.my` layering
  is unimplemented upstream).

## The old name: WolfLite, up to 0.4.3

The data folder is renamed as a whole at the first start of 0.4.4 and a link stays under the old
name (`rust/wl-demo/src/place.rs` says why); if that can't be done, the old one goes on being used.
These keep the old name on purpose, because something outside this version goes by it:

- `wolflite-...` as the name of sockets and pipes and the answer `{"wolflite": VERSION}` (wl-channel): a
  0.4.3 that is open has to understand a start of this one, and the other way round.
- `wolflite-update-v1` and `wolflite-notes-v1`, which are signed, and the product `wolf-shell` in `latest.json`:
  the updater of 0.4.3 checks them. So do `wolflite-private-N` folders and the labels `wolflite-vault ...`
  inside vault files.
- `wolflite-shim.js` and its neighbors in the folders of add-ons that are in place already.
- Linux: `/usr/bin/wolf-shell` (a link; the updater of 0.4.3 starts it), a hidden `wolflite.desktop`, and
  `wolf-shell` as GTK's name of the program: WebKit's own folders and the window class go by it.
  It can't be `litewolf`, or WebKit would use `~/.local/share/litewolf`, which is the data folder.
- Windows: a program that updated itself is still `WolfLite.exe` in `Programs\WolfLite`, and its entry in Settings
  > Apps has the key `WolfLite`; what you see of it says LiteWolf.
- Environment variables (`WOLFLITE_...`), and what is about the Firefox-based edition and its repository.

## 8a. Linux: no network port

LiteWolf's own pages come from `wolf://localhost/...`, a scheme that is answered in the
process (`wolf-shell/src/scheme_linux.rs`, rules in `wl-demo/src/own.rs` and `gate` in
`wl-demo/src/lib.rs`). Windows is unchanged and still has its port.

- **Registered once** per web context, directly with WebKit and not through wry (which does it
  again for every webview, and WebKit complains), as `secure` and `display-isolated`. That needs
  a webview to exist, so the toolbar is made without an address, then the scheme is
  registered, then the toolbar is loaded.
- **Keeping websites out** doesn't rely on that alone. A tab goes to an own page only from
  another own page, or because LiteWolf sends it there (`may_go`, `send_to`); /api/ can't be
  gone to at all. Every /api/ request needs both a known tab or toolbar whose page is an
  own one, and the key that is new with every start and written into the pages. Pages send it
  with `wlAsk()` (`assets/api.js`): use that, a plain `fetch` is refused. The only exception
  is `/api/addons/icon`, for `<img>`. WebKit does not enforce `X-Frame-Options` or
  `frame-ancestors` on a custom scheme.
- **Page scripts in websites** use WebKit's message handler `ipc` (`install_bridge`) and get the routes in `PAGE_API`.
- **What earlier versions saved**: at the first start, once per data folder, bookmarks of own pages
  get the new address and own pages leave the history (`own::move_saved`; `own-pages-moved` in
  the data folder says that it is done). After that, and when typed or imported, an address such
  as `http://127.0.0.1:8090/about` belongs to whatever program is there. What own pages kept in localStorage starts anew once. `port.json` is only read.
- **Together with an earlier version** (0.4.2 and before, which has a port and no channel):
  it is found by its port, looked up in /proc/net/tcp and then asked (only if a LiteWolf can
  have it: one runs by its program's name, or whoever listens has the web engine loaded), so a start of the new one
  hands over to it, and after an update the new one waits until that port is let go of. The
  other way round can't work: an earlier version that is started while this one runs finds no
  port and runs next to it, with the same data folder. Files stay whole (they are replaced in one
  step), but the last one to save wins: a bookmark or setting changed in one of them can be lost.
- **One that hangs**: it has the lock (`running.lock`) and doesn't answer, so a second start says
  so and ends, instead of starting another one with the same data. The same if it could not make
  its socket: it keeps the lock and runs.
- **Where files can't be locked** (some network drives), somebody who listens on the socket is the
  sign that one runs. Without a socket either, LiteWolf runs and says in its log that a second
  one would not be noticed.
- **One that is busy**: a second start needs no word from the thread of the window (the print
  dialog keeps it busy); the address waits for it. Only a LiteWolf that is closing says nothing,
  and the second start then waits for the lock and runs itself; what it had said yes to before,
  it still opens, and stays for it. (Not on Windows: there the window
  has to answer within 8 seconds, or the second start says that LiteWolf does not answer. See
  `told` in wl-demo, and 8b.)
- **Where the socket is** depends on XDG_RUNTIME_DIR, so the one that runs writes it into
  `running.socket`, next to the lock, and a second start and private windows look there first.
- **Bookmarks from a private window** are made by the LiteWolf that runs. If it has the lock and
  can't be reached, the private window says that the bookmark was not added; only when none runs
  does it write the file itself.
- **Tor windows**: Tor's own program still listens on a port of 127.0.0.1 (SOCKS), as the web
  engine has no other way to it. LiteWolf itself doesn't.

**For tests only: `WOLFLITE_TEST_HTTP=PORT`** also answers over HTTP on 127.0.0.1:PORT, by
the rules of the port on Windows, so that scripts can drive the app with curl. Private windows
take any free port then (find it with `ss`). Any program on the computer can then control that
LiteWolf, so it only works together with `WOLFLITE_DATA_DIR`, says so on stderr, and neither
`port.json` nor `WOLFLITE_PORT` switches it on. Don't set it for a LiteWolf you use.

| `packaging/linux/` | What it tests |
|---|---|
| `smoke.sh` | Starts, loads pages, screenshot |
| `smoke-port.sh` | No process of LiteWolf or the engine listens, whoever has 8090; hand-over; one that hangs; the test hook can't be on by accident |
| `smoke-channel.sh` | LiteWolf's processes and each other; with a second argument also an earlier version |
| `smoke-rename.py` | The package of this version over that of 0.4.3 (as root, on a throw-away computer): only one is left, the data arrives |
| `smoke-scheme.py` | Own pages work; some 90 ways for a website to get at them don't |
| `smoke-passwords.py` | The vault in the real program, alone and with the service: made, locked, filled, saved, imported, moved, damaged; what no website gets |
| `smoke-addons.py` | Add-ons, with the small one in `test-addon/`: its background, scripts in websites and frames, its window, what it keeps, what it and websites must not get at, and that nothing of it is there while the setting is off. (Not in the workflow yet.) |
| `smoke-icons.py` | Tabs show the icon their page declares; no page can misuse that; nothing of private windows is left on disk or goes around Tor |
| `smoke-look.py` | Light or dark like the desktop (a pretended portal, gsettings, the GTK theme's name), also when it changes; BriteWolf and NiteWolf |
| `smoke-default.py` | The button that makes LiteWolf the default browser, in a throwaway home folder: what the page says, what is written, and that links and .html files then open in it |

**Icons in tabs** (all systems): `wolf-shell/assets/icon.js` in the page says which one it declares, `wl-demo/src/tab_icon.rs` decides whether that address may be loaded, and `setFav` in `chrome.html` asks `/api/tabs/icon` for it and draws it; icons that hold up the toolbar for more than a moment are not loaded again for ten minutes, or, if it had to be replaced twice, those of all sites for an hour (`lookAtClock` there, `Watch` in `tab_icon.rs`). Linux: running `icon.js` as the page begins to load makes the page count as clicked from then on (`navigator.userActivation.hasBeenActive`; before, once it had loaded). WebKit does that for every script a browser runs in a page; there is no way to say otherwise, and adding the script to the page's own would have pop-up windows speak for the tab.

- *Where an icon redirects to* only the web engine sees. For an encrypted site `loadPicture` in `chrome.html` allows nothing unencrypted on the way (a policy in the frame the picture is loaded in), and in a Tor window nothing but .onion. Not prevented: an unencrypted site's icon can lead to a device in your network or a program on this computer, and any site's to an https address there. The answer only becomes a picture in the tab, and LiteWolf's own API refuses such requests, but the request is made. The same goes for a name that somebody has point to a private address.
- *Cookies:* the toolbar loads icons, also those on somebody else's server, without the cookies of the tabs. Linux: `no_cookies` in `blocking_linux.rs`, none at all. Windows: the frame is `credentialless`, so it has a cookie jar of its own until the toolbar is loaded again; tried in Chromium 159, not in WebView2.
- *Size:* there is no limit but 10 s of loading, so a site can have the toolbar take in as much as the connection brings in that time.
- *To check on Windows, where none of this was ever run:* icons appear at all; an https site's icon that redirects to `http://` is not asked for; the requests for icons have no cookie that a tab was given (a tab's own requests do).

## 8b. Windows: tested by starting it

`.github/workflows/shell-windows.yml` builds the release program on `windows-latest`, starts it
and drives it, then installs and uninstalls it. It runs for pull requests that change `rust/`,
`packaging/windows/` or the workflow, for main, and for any branch that is pushed to `wintest/NAME` (`git push origin HEAD:refs/heads/wintest/NAME`), which
is the way to get a Windows run without having Windows. What the program printed, its small data
files and pictures of the desktop are the artifact `windows-smoke`, also when a check fails.

| `packaging/windows/` | What it tests |
|---|---|
| `smoke.ps1` | Starts; own pages, also as the engine shows them; a page in a tab, its title, and page scripts reaching LiteWolf (also from an https website); the first window lies on the screen with all of it; no web engine; a second start through the pipe; a private window; killed and started again; 8090 or `WOLFLITE_PORT` taken; one that hangs; one that starts slowly, never gets done with that, or is closed meanwhile and started again; a lock that can not be opened; one without a pipe; with `-OtherUser` also a second Windows user; add-ons kept out of own pages; no process stays behind |
| `test-install.ps1` | The README's installer line, against a pretend release on this computer; installing a newer one over an open LiteWolf, also in 32-bit PowerShell and with a LiteWolf that has another file name open; uninstalling. Port 8090 is taken meanwhile |

- Without `WOLFLITE_HIDDEN=1` (which needs `WOLFLITE_PORT`) a LiteWolf that can't start shows a
  message and waits for somebody to close it. An automatic test has to expect that.
- `WOLFLITE_SLOW_START=SECONDS` puts off the first window, for tests. It only works together with
  `WOLFLITE_PORT`.
- `release-shell.yml` runs both scripts too, before it makes a draft release.
- **One engine per folder.** WebView2 refuses to start (0x8007139F) in a folder in which it
  runs already if any of its switches differ. All private windows share a folder, so nothing in
  `engine()` (`main.rs`) may depend on the window or its port.
- **A port that another program has on all addresses** (0.0.0.0) can be taken on 127.0.0.1 all
  the same on Windows. `on_all_addresses` (`port.rs`) looks first.
- **One that hangs**: a second start says so and ends, whether all of it hangs (as on Linux) or
  only its window (on Linux that counts as busy, and the address waits). For the second,
  `/api/window/start` asks the window first, like the channel does (`is_staying`): the port is
  still tried when the channel gave no answer. While the event loop has never run, LiteWolf is
  still starting, for a minute at most: then what is asked for is accepted, and opens when the
  window is there (Linux does the same). A test that makes a window hang has to wait for that
  loop first (`Wait-Loop`).
- **What was accepted opens.** A window that is closed waits until everything LiteWolf has said
  yes to has reached it (`Promise` in `wl-demo`; Linux too). If that is for this window, it stays.
- **A lock that can't be opened** (`running.lock`): LiteWolf runs all the same, and takes the lock
  as soon as it can. Without the lock, a program of this user that has the port and doesn't
  answer counts as a LiteWolf that hangs.
- **More than one Windows user** shares the ports of 127.0.0.1. A start hands over by the port only
  to a program of the same user (`is_this_users` in `port.rs`), and else takes another port.
- **What a LiteWolf leaves behind** is seen by a job object that the test puts itself in: every
  process that is started from then on belongs to it, whatever its name and its parent.
- Not covered: sound and video, real websites beyond example.com, add-ons from the catalogues,
  Tor windows, updating itself, more than one screen or a scaled one, Windows 10 (the runner is
  Windows Server 2025).

## 8c. Passwords in the browser

What they protect against is in [PASSWORDS.md](PASSWORDS.md); the vault itself is `rust/wl-vault`.

- `wolf-shell/src/passwords.rs` answers the toolbar, `/passwords` and `/import` (`wlVault` in `api.js`) and
  nobody else. Linux: a message handler with a reply, the address of the page that is there, and the
  key that only own pages have. Windows: the address that WebView2 gives with the message. Never
  over the server in `wl-demo`.
- The vault is asked on threads; what needs a window goes back through `on_ui`. Don't hold `kept()` while
  calling something that takes it too: that hangs the window.
- `assets/login.js` finds the fields, fills them and notices a login. It runs in the script world
  `wolflite`: on Linux by name, on Windows over the developer tools protocol (`Page.createIsolatedWorld`;
  what it notices is fetched with a promise, `next`. `Runtime.addBinding` stayed silent there
  without `Runtime.enable`, which websites can notice). Page elements can stand in the way of anything that is
  read from `document` or a form by its name, so the engine's own getters are used there.
- Tests (Linux): `WOLFLITE_TEST_SCRIPT=FOLDER` runs scripts in own pages, `WOLFLITE_TEST_VAULT=SOCKET` names a service,
  `WOLFLITE_TEST_FILE` is the file that is chosen, `WOLFLITE_TEST_FILL_WAIT=MS` puts off the filling. They need
  `WOLFLITE_TEST_HTTP` and `WOLFLITE_DATA_DIR`, and with those the vault that you use is never opened.
- Not done: fingerprint before each password (`Session::allowed`), `hide_memory()` in the browser itself,
  logins in frames of another origin, and anything on macOS.

## 8d. Add-ons on Linux (being tried out)

WebKitGTK can't load add-ons, so `wolf-shell/src/addons_linux.rs` runs them: a hidden webview for the
background, a script world for each add-on in websites, and `assets/addon-api.js` as their `browser.*`.
Off unless "Add-ons (experimental)" on the Add-ons page is on, from the next start; never in private
windows. Packages are used as they are (Windows changes them: `adapt.rs`).

- **Who may do what** is decided in `addons_linux/calls.rs`, by the line a message came in on. Each
  line exists only in one script world; no website has one.
- **Answers and events** go to a script by the promise it has open at LiteWolf (`poll`): the engine
  has no other way to talk to one frame.
- **Of two script worlds in a page**, either can have its script run first. Don't rely on an order.
- **Missing:** the drop-down an add-on shows in a website (`frame-src`, `img-src`) where the site's
  rules don't let it, asking for optional permissions, the button's badge, keyboard shortcuts,
  menus, cookies, and stopping or changing requests (`webRequest` only looks on, and doesn't say
  what was sent). What an add-on keeps in the engine (IndexedDB) stays when it is removed.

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
