# Changelog

All notable changes to LiteWolf. Format loosely follows Keep a Changelog;
versions are phase-based until the first release train starts.

## [0.4.4] — 2027-01-01

### Added
- Passwords: an encrypted vault on your computer, with a page of its own, a generator and one-time codes.
- A strong password is suggested when you make a new account, as long and with what in it as you like.
- The logins for the site you are on are listed right at the field to fill in, and under the key in the toolbar (Ctrl+Shift+L).
- LiteWolf offers to save a login after you used it. Never in a private window.
- Import passwords from other browsers, and from files of Proton Pass, Bitwarden, 1Password, KeePassXC and LastPass.
- A recovery key to save as a text file, as a QR code on a card, or on paper. LiteWolf asks you to show that you have it.
- Encrypted copies of your passwords: with the recovery key, one brings them back on any computer.
- Backup sync: an encrypted copy saves itself to a folder you choose (a cloud drive, a USB stick, another disk), with a second folder for when the first isn't there.
- Linux, from the .deb: a service with a system account of its own keeps the vault from your other programs.
- Settings has a button that makes LiteWolf your default browser, at the top. On Windows, the last click is on a page of Windows that it opens. A web page on your computer (.html) opens in LiteWolf too.
- Linux: add-ons made for Firefox, to try out. Switch them on at the top of the Add-ons page. Some work only in part. LiteWolf starts itself again for that, with your tabs.

### Changed
- Split view: one click puts the tab you used before next to this one, or a new one. The half you click is in front, and a line over it says so.
- WolfLite is now called LiteWolf. The update brings all you had along: bookmarks, tabs, settings, history, add-ons and the sites you are signed in to. Shortcuts and a pinned icon go on working.
- What drops down from the toolbar lies over the page, which keeps its size.
- SponsorBlock skips only sponsors unless you choose more.
- Dimming costs less time on pages that load a lot.
- YouTube: a hover preview grows a little over its card while it plays, has a button for the queue, and is silent once the video you chose starts.
- After a wrong master password the seconds until you can try again are counted down, and the button is off until then.
- A site without an icon shows the wolf.
- The light and dark looks are called BriteWolf and NiteWolf. On Linux, "System" now follows a dark desktop, also when it changes.

### Fixed
- Linux with an NVIDIA card: videos that stayed black at 0:00 play. The card was asked for a kind of decoding it doesn't have.
- Linux: a video in full screen covers the whole screen, without the toolbar, and goes on playing afterwards.

## [0.4.3] — 2026-12-31

### Added
- A new icon: the two pane fox.
- Tabs show the icon of the site that is open in them.

### Changed
- The program is smaller.
- Closed tabs free their memory.
- Private windows keep your bookmarks, and leave nothing behind when they close.
- An update that fails to start is taken back, and the version before it runs again.

### Fixed
- Windows: a slow start no longer says that WolfLite can't start.
- Windows: nothing is lost when WolfLite is closed while it is still starting.
- Windows: the first window is all on the screen.
- Windows: the installer sees a WolfLite that is still open.

## [0.1.0] — 2026-11-29 (Phase 0: foundation + bring-up)

### Added
- Project scaffold: plan (docs/PLAN.md), research notes, integration design docs.
- `wl-session` — compressed session store (WLSE0001 magic + LZ4 + versioned
  JSON), atomic writes, real Firefox `sessionstore.jsonlz4` import; file
  pipeline 74–122 µs / 1.4 KiB @ 50 tabs (Firefox pipeline: 27 µs / 1.1 KiB).
- `wl-adblock` — engine wrapper on the `adblock` crate (MPL-2.0): network
  blocking, exceptions, `$important`, cosmetic filtering, binary serialize
  roundtrip; bench p50 300 ns / p95 500 ns (~2.8M req/s, 1800 rules).
- `wl-sponsorblock` — k-anonymity hash-prefix client (live-validated),
  24 h TTL cache, offline sb-mirror CSV ingestion, skip/mute logic.
- `wl-search` — unified local search index (history/bookmarks/tabs/
  downloads) with !bangs; p95 budget locked (< 50 ms @ 10k docs).
- `wl-demo` — component server (lib) + interactive demo page.
- `wolf-shell` — windowed browser shell: chrome bar + content view,
  search-first start page with live history, in-page defense (engine
  selectors + fetch/XHR/element filtering), SponsorBlock skipping on YouTube.
- Native-blocking patch layer for Firefox's etp_engine
  (`patches/wl-native-blocking/`): HTTP-list features, first-party pref,
  settings layer, cosmetic-FFI design — apply-checked against trunk.
- CI: `rust.yml` (workspace tests + bench), `build-images.yml` (GHCR bsys6
  images), `browser-build.yml` (full browser build via bsys6).
- Branding: name, mark, license (MPL-2.0), NOTICE with attribution.

### Infrastructure
- GitHub: Fleabag515/wolf-lite, Fleabag515/wolflite-source (pushed).
- Source tarball pipeline replicated from upstream Makefile/patch.sh
  (Firefox 161.0 + LibreWolf patches + WolfLite layers → source tarball).

### Known gaps
- Cosmetic filtering in the shell is app-layer only (network-layer blocking
  is etp_engine's job in the Firefox product).
- Scriptlet resources GPLv3-encumbered (uAssets) — not shipped (same wall
  as upstream Bug 2069902).
- Branding pass pending (LibreWolf artwork unlicensed for reuse).
- SponsorBlock ships opt-in; submission/vote endpoints deliberately absent.
