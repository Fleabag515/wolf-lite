# Research: bsys6 CI for WolfLite browser builds

Compiled 2026-11-29 by agent, verified against the actual bsys6 repo
(codeberg.org/librewolf/bsys6: `bsys6`, `src/*.sh`, `assets/Dockerfile.*`,
`.forgejo/workflows/build-release.yml`).

## Pipeline (actual behavior)

Dependency chain: `source → build → package → setup/msix/portable/deb/rpm`.

- **source** (`src/source.sh`): downloads `$SOURCE_URL` (or local `SOURCE_TAR`),
  extracts to `$SOURCEDIR` (`librewolf-$VERSION/` contract), then composes
  mozconfig = source-repo mozconfig + `--target=$MOZ_TARGET` +
  **`assets/$TARGET.mozconfig`** (bsys6 layer) + optional `LTO=true` →
  `--enable-lto=full,cross`. `mozconfig.hash` triggers rebuild on change.
- **build**: `./mach build`.
- **package** (`src/package.sh`): `cat browser/locales/shipped-locales |
  xargs mach package-multi-locale` → tar.xz (linux) / zip (windows) + sha256
  sidecars, symlinked into `$WORKDIR/artifacts`.
- Windows NSIS `setup` needs `PACKAGE` + `WINUPDATER` (built via
  `./bsys6 winupdater`).
- Inputs: `TARGET` (linux/windows/macos), `ARCH`, `VERSION` (e.g. `161.0-1`),
  `SOURCE_URL`/`SOURCE_TAR`, `WORKDIR`, `LTO`. **No FIREFOX_VERSION/LW_VERSION**
  (bsys5-isms; README is stale on `prepare`/`build_image` too).

## Fork customization

- **`SOURCE_URL`/`SOURCE_TAR` + `VERSION`** pointing at a tarball of OUR fork
  of librewolf/source (must extract to `librewolf-$VERSION/`) — preferred.
  bsys6 layers `assets/$TARGET.mozconfig` on top: our trim layer slots in
  there (or fork bsys6 and edit those files).
- `SOURCE` env skips source handling entirely but then bsys6 won't touch
  mozconfig — avoid.

## Single locale (en-US)

After `./bsys6 build`: `echo "en-US" > "$WORKDIR/librewolf-$VERSION/browser/
locales/shipped-locales"` then `./bsys6 package`. Saves **~1.5–2 GB of
packaged locale data** (pre-compression) — the plan's biggest size lever,
confirmed.

## Docker + CI practicalities

- Images `linux|windows|macos|dind|release` (Debian trixie-slim, mach
  toolchain artifacts, pinned rust) published at
  `librewolf.dev/librewolf/bsys6:<target>` — **401 for anonymous pulls**;
  bake our own into GHCR from `assets/Dockerfile.$TARGET`.
- **Windows builds cross-compile on Linux** (clang+MSVC target, VS via
  `get_vs.py vs2026`, wine, NSIS) — no Windows runners needed.
- Sizing: ≥16 GB RAM (26 GB comfortable; LTO ≥32 GB), ~40 GB disk; hours on
  4-core. GitHub's 6 h job cap → use larger runner (8–16 vCPU).
- Caching: the Docker image IS the cache; obj-dir too big for actions cache;
  optional `--enable-ccache` + `actions/cache` (~3–5 GB).
- Model workflow: bsys6's `.forgejo/workflows/build-release.yml` (Forgejo
  syntax ≈ Actions-compatible).

## Gotchas

1. librewolf.dev registry auth-only → GHCR images required.
2. `WORKDIR` on runners' small root FS → override; GHA container FS is
   ephemeral (keep everything under workspace or upload as artifacts).
3. Tarball top dir must be `librewolf-$VERSION`.
4. `VERSION`'s Firefox must match our fork's base.
5. `setup`/`portable` need the `winupdater` artifact built in CI.
6. LTO linking needs ≥32 GB RAM — size the runner or drop LTO for CI builds.

Repo state: workflows written to `.github/workflows/` — `rust.yml` runs as
soon as the repo has a remote; `browser-build.yml` is a manual-dispatch
template gated on GHCR images + the wolflite-source tarball release.
