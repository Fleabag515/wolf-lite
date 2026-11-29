# Research: LibreWolf build internals

Compiled 2026-11-29. Verified = fetched directly; inference = agent analysis.

## 1. Repos (verified)
LibreWolf migrated off GitLab (gitlab.com/librewolf-community/* archived).
Canonical: **librewolf.dev**, mirrored on Codeberg.
- Patches/settings/mozconfig: https://codeberg.org/librewolf/source ("all the patches and theming that make up LibreWolf", prefs in `settings/`, build scripts + Makefile)
- Build system: https://codeberg.org/librewolf/bsys6
- Also: `librewolf/settings` (prefs), `librewolf/branding` (artwork), `librewolf/issues`

## 2. Pipeline (verified)
`patches/` applied over Firefox source → `make dir` → LibreWolf source tarball →
bsys6 builds (Docker or native): `./bsys6 source → build → package → setup/msix/portable/deb/rpm`.
Targets linux/windows/macos, x86_64/arm64. Bootstrap: `./mach --no-interactive bootstrap --application-choice=browser`.
**Tracks latest Firefox stable, not ESR** — updates usually within three days of Firefox release (FAQ).
Current base: **161.0-1 (Firefox 161.0), released 2026-11-25.**

## 3. Already stripped vs Firefox (verified)
Their [mozconfig](https://codeberg.org/librewolf/source/raw/branch/main/assets/mozconfig.new):
`--disable-crashreporter --disable-updater --disable-default-browser-agent
--disable-tests --disable-debug --enable-release` + `MOZ_CRASHREPORTER=0,
MOZ_DATA_REPORTING=0, MOZ_SERVICES_HEALTHREPORT=0, MOZ_TELEMETRY_REPORTING=0`.
Patches: disable-data-reporting-at-compile-time, remove-pingsender, updater,
remove-openai, sed-patches/disable-pocket. `librewolf.cfg` locks telemetry/
normandy off, geolocation → BeaconDB, OS location providers disabled.
Safe Browsing disabled, Sync off by default, no desktop auto-update.

## 4. Artifact sizes, v161.0-1 (verified via HTTP Content-Length)
| Artifact | Size |
|---|---|
| Windows x86_64 setup.exe | **168.2 MB** |
| Windows portable.zip | 168.4 MB |
| Windows msix | 171.6 MB |
| Linux tar.xz | 102.4 MB |
| Linux AppImage | 142.3 MB |
| Linux deb/rpm | 148.3 MB |
| macOS dmg | 138.6 MB |

Source: https://codeberg.org/librewolf/bsys6/releases/tag/161.0-1

## 5. Remaining fat candidates
- **All ~100 locales bundled** — strongest lever (inference: tens of MB).
  Makefile packages every locale from `browser/locales/shipped-locales` via
  `mach package-multi-locale`; a patch comment: "We already ship all languages
  by default anyway". UI defaults to en-US.
- Webcompat data + (Linux) bundled bits not addressed by LibreWolf (inference).
- Release symbols already off; Windows PDBs only if `MOZ_COPY_PDBS=1`.
- No maintainer size discussions found in tracker (verified absence) —
  size is an open lane for us.

## 6. Licensing/trademark (verified)
- Code: **MPL-2.0** (file-level copyleft; publish modified sources).
- Mozilla trademark policy: forks must rebrand with unique identity; no
  "-fox"/"-zilla"/"Moz" names; must state non-affiliation with Mozilla.
- LibreWolf branding repo has **no LICENSE file** — no reuse rights granted;
  use our own branding + MPL-2.0 attribution (inference, safest path).
