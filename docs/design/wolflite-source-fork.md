# Recipe: the `wolflite-source` repo (bsys6 SOURCE_URL input)

Complete step-by-step recipe for creating the source-fork repo that bsys6
consumes via `SOURCE_URL`. Companion to `docs/research/bsys6-ci.md` and the
consumer workflow `.github/workflows/browser-build.yml`.

**Provenance of every claim below** (all local clones, read-only):

- `upstream/librewolf-source/` — clone of `codeberg.org/librewolf/source`
  (default branch `main`, HEAD `4c1db74 "Run the build in one step"`)
- `upstream/bsys6/` — clone of `codeberg.org/librewolf/bsys6`
  (default branch `master`, HEAD `dc8d93a "Bump Rust to 1.100.1"`)

Markers: **[V]** verified from those files (path + line given) —
**[A]** assumed (reasonable, not proven) — **[P]** pending / manual, not executed.

---

## 0. The contract, in one paragraph

bsys6 does not know about git repos for the source tree — it only knows a
tarball URL and a version string:

- `bsys6/src/exports/version.sh:19-21` **[V]**:
  ```sh
  if [ -z "${SOURCE_URL:-}" ]; then
    export SOURCE_URL="$FORGE_URL/api/packages/$FORGE_REPO_OWNER/generic/librewolf-source/$VERSION/librewolf-$VERSION.source.tar.gz"
  fi
  ```
  We override `SOURCE_URL` (see `.github/workflows/browser-build.yml:32`), so
  any HTTPS URL that serves a tarball works — a GitHub release asset is fine.
- `bsys6/src/source.sh:15-19` **[V]**: if `SOURCE_TAR` is unset it does
  `curl -fLA "" -o "$WORKDIR/librewolf-$VERSION.source.tar.gz" "$SOURCE_URL"`.
  (If `SOURCE` env is set, source handling is skipped entirely — avoid; see
  research doc.)
- Top-dir contract **[V]**, `bsys6/src/source.sh:22-25`:
  ```sh
  tar xf "$SOURCE_TAR" -C "$SOURCEDIR/.."
  if [ "$(readlink -f "$SOURCEDIR")" != "$(readlink -f "$SOURCEDIR/../librewolf-$VERSION")" ]; then
    mv "$SOURCEDIR/../librewolf-$VERSION" "$SOURCEDIR"
  fi
  ```
  with `SOURCEDIR` defaulting to `$WORKDIR/librewolf-$VERSION`
  (`bsys6/src/exports/version.sh:15-17`). The tarball must therefore extract to
  a single top directory named exactly `librewolf-$VERSION/` (e.g.
  `librewolf-161.0-1/`).
- Version format **[V]**: `VERSION = <Firefox-version>-<release>`, e.g.
  `161.0-1`. Evidence: `librewolf-source/Makefile:4-5` (`VERSION = 161.0`,
  `RELEASE = 1`), `Makefile:17-18` (`lw_source_dir = librewolf-$(VERSION)-$(RELEASE)`,
  `lw_source_tarball = librewolf-$(VERSION)-$(RELEASE).source.tar.gz`), and
  `scripts/patch.sh:74-75` which writes `$version` to
  `browser/config/version.txt` and `$version-$release` to
  `browser/config/version_display.txt` — i.e. the Makefile `VERSION` *is* the
  Firefox version. bsys6's default version probe reads the source repo's
  latest tag (`bsys6/src/update.sh:9`, `sed 's/^v//'`), so upstream release
  tags are `161.0-1`-shaped (created by
  `librewolf-source/.forgejo/workflows/source-release.yaml:125`:
  `TAG="${{ steps.version.outputs.VERSION }}-${{ steps.version.outputs.RELEASE }}"`).

So `wolflite-source` = a fork of `librewolf/source` that (a) carries our patch
layer, (b) carries our mozconfig layer inside `assets/mozconfig.new`, (c)
carries our settings additions, and (d) publishes release tarballs named
`librewolf-$VERSION.source.tar.gz` extracting to `librewolf-$VERSION/`.

---

## 1. Create the repo (one-time, automatable) **[V]** mechanism / **[P]** execution

Upstream is `codeberg.org/librewolf/source` (clone URL in their README.md:116:
`git clone --recursive git@librewolf.dev:librewolf/source.git` — librewolf.dev
and codeberg are mirrors; the local clone's `origin` is the codeberg URL).

1. Clone upstream (keep as `upstream` remote, we are NOT modifying it):
   ```sh
   git clone https://codeberg.org/librewolf/source.git wolflite-source
   cd wolflite-source
   git remote rename origin upstream
   ```
2. Create the GitHub repo `wolflite-source` under the WolfLite owner and push:
   ```sh
   gh repo create wolflite-source --private --source . --push
   # (this pushes the local `main` = upstream's tip; to also carry upstream
   #  history/tags into the GitHub fork: git push origin --tags)
   ```
   **[A]** `gh` needs auth; nothing in bsys6 requires the fork to be public.
3. Do **not** enable LFS; the repo has no LFS objects **[V]** (checked
   `librewolf-source/.gitattributes` lines 1-19: text/linguist attributes only,
   no `filter=lfs` entries).

Everything downstream (patches, settings, tarballs) happens on `main` of this
fork.

---

## 2. Where our patch layer goes — and why it must touch `assets/patches.txt`

**Patches are enumerated by a text file, not globbed.** The apply loop is
`librewolf-source/scripts/patch.sh:53-65` **[V]**, quoted exactly:

```sh
# Apply our patches
if command -v gpatch >/dev/null 2>&1; then
  patch_cmd=gpatch
elif command -v patch >/dev/null 2>&1; then
  patch_cmd=patch
else
  echo "error: neither gpatch nor patch is installed" >&2
  exit 1
fi

while read -r file || [ -n "$file" ]; do
  printf 'Applying %s\n' "$file"
  "$patch_cmd" -p1 -i "../$file"
done < "../assets/patches.txt"
```

Facts that follow **[V]**:

- The list is `assets/patches.txt` (currently 68 lines, paths like
  `patches/about-librewolf.patch`, `patches/ui-patches/...`,
  `patches/pref-pane/pref-pane-small.patch` — see `assets/patches.txt:1-68`).
- Each entry is applied with `patch -p1 -i "../$file"`, run from *inside* the
  Firefox source copy (the Makefile invokes it as
  `Makefile:45-47`: `(cd $(lw_source_dir) && ../scripts/patch.sh $(VERSION) $(RELEASE))`),
  so paths inside patches are `-p1` git-diff style against the Firefox tree.
- Order = line order of `patches.txt`. `assets/patches.txt` ends at
  `patches/xdg-dir.patch` (line 68).
- Dropping a new file under `patches/` does nothing until a line is added to
  `assets/patches.txt`.

**Our layer (recipe):**

1. Add new patch files (new files = zero upstream conflicts):
   ```
   patches/wl-native-blocking/*.patch       # native content-blocking machinery
   patches/wl-trim/*.patch                  # other WolfLite changes, if any
   ```
2. Append one line per patch, at the *end* of `assets/patches.txt`, in the
   order they must apply. Appending means ours apply **after** all LibreWolf
   patches — required, since ours layer on top of their changes **[V: order is
   file order]**.
3. Keep every patch `git diff`-style `-p1`, generated from the firefox source
   dir (upstream documents the workflow in their README.md:150-183: `git init`
   inside `librewolf-$VERSION`, commit, `git diff > ../mypatch.patch`).
4. Native-blocking: per `docs/design/native-blocking-integration.md`, the
   pref flips are *settings-layer* work (section 4 below), not patches; only
   code changes (e.g. `wl-adblock` in-tree wiring) go through
   `patches/wl-native-blocking/`.

Caveat **[V]**: a few files are copied into the tree *outside* the loop, hard
coded in `patch.sh` (lines 68-71 pref-pane files, lines 25-44 branding /
search-config / mar-signer / about pages). We don't touch those; listed here
so nobody assumes "everything under patches/ is auto-applied".

---

## 3. Where our mozconfig layer plugs in

### 3a. The documented `mozconfig.my` flow is only a comment — nothing implements it

`librewolf-source/assets/mozconfig.new:42-43` **[V]**, quoted exactly:

```sh
# Add your own stuff, libraries, architecture, etc..
# ex: `cat mozconfig.orig mozconfig.my > mozconfig`
```

That is the *entire* existence of `mozconfig.my` in this repo: a hint in a
comment. There is no script in `librewolf-source/scripts/` (only
`patch.sh`, `detect-firefox-version.sh`, `update-ubo-assets.sh` — dir listing
**[V]**) that reads `mozconfig.my`, and no `mozconfig.orig` file exists in the
repo (only `assets/mozconfig` — which contains the single line
`mozconfig.new`, and `assets/mozconfig.new` itself). **Do not** rely on a
`mozconfig.my` drop-in; it would be silently ignored.

### 3b. How the tarball's mozconfig is actually produced **[V]**

`scripts/patch.sh:19-22` (quoted):

```sh
# Add our display versioning for MOZ_PKG_VERSION
sed -i "s/^export MOZ_PKG_VERSION=.*/export MOZ_PKG_VERSION=${version}-${release}/" ../assets/mozconfig.new

# Create the right mozconfig file..
cp -v ../assets/mozconfig.new mozconfig
```

So the mozconfig that ships inside the tarball **is** `assets/mozconfig.new`
(with `MOZ_PKG_VERSION` filled in). Note this `sed -i` mutates the working
tree's `assets/mozconfig.new` — after a `make tarball` run, that file carries
the version and needs `git checkout -- assets/mozconfig.new` or a commit.

### 3c. How bsys6 layers on top at build time **[V]**

`bsys6/src/source.sh:42-65` (quoted, trimmed of echo lines):

```sh
if [ ! -f "$SOURCEDIR/mozconfig.backup" ]; then
  if [ -f "$SOURCEDIR/mozconfig" ]; then
    cp "$SOURCEDIR/mozconfig" "$SOURCEDIR/mozconfig.backup"
  else
    touch "$SOURCEDIR/mozconfig.backup"
  fi
fi

mozconfig="$(
  cat <<EOF
$(cat "$SOURCEDIR/mozconfig.backup")
ac_add_options --target=$MOZ_TARGET
EOF
)"

if [ -f "$BSYS6/../assets/$TARGET.mozconfig" ]; then
  mozconfig="$(
    cat <<EOF
$mozconfig
$(cat "$BSYS6/../assets/$TARGET.mozconfig")
EOF
  )"
fi
```

Final order (all concatenated): **tarball mozconfig → `--target=$MOZ_TARGET` →
`bsys6/assets/{linux,windows}.mozconfig` → optional `--enable-lto=full,cross`
when `LTO=true` (`source.sh:87-103`)**. A hash of the result is stored in
`mozconfig.hash` to trigger reconfigure (`source.sh:132-140`).

### 3d. Therefore: our layer goes into `assets/mozconfig.new` in the fork

`firefox/mozconfig.lite` (our trim layer: PGO, `--enable-lto=cross`, the extra
`--disable-*` removals) must be **appended to `assets/mozconfig.new` in
wolflite-source, after line 43** — that is the position upstream designed for
downstream additions (the "Add your own stuff" comment). It will then ride
into every tarball and sit at the *front* of bsys6's concat order, before
bsys6's own target layer.

Honest notes:

- **Option duplication semantics** **[A]**: mozconfig semantics are
  "later option wins" for the same configure flag; e.g. our
  `--enable-lto=cross` followed by bsys6's `--enable-lto=full,cross` (only if
  `LTO=true` is set) would resolve to full LTO. We never set `LTO=true` in
  browser-build.yml, so our `--enable-lto=cross` stands.
- **PGO**: `mozconfig.lite:16` sets `ac_add_options MOZ_PGO=1` (instrumented →
  profile → use). This triples build time and needs the profile run to
  succeed on the runner. Recommend cutting the *first* fork mozconfig without
  the `MOZ_PGO=1` line and adding it once sizing is proven (research doc:
  LTO alone wants ≥32 GB RAM). Keep the line commented in the fork with a
  pointer back to `firefox/mozconfig.lite`.
- Keep `firefox/mozconfig.lite` in wolf-lite as the *reviewed source of
  truth*; the fork's `assets/mozconfig.new` is the *applied* copy. Add a
  header comment in the fork mirroring `mozconfig.lite:1-11`.

---

## 4. Settings additions (native-blocking prefs, cfg mechanism)

### 4a. settings/ layout and the cfg mechanism **[V]**

```
settings/
├── README.md
├── librewolf.cfg                    # the autoconfig file (52 KB, 1000+ lines)
├── defaults/pref/local-settings.js  # wires the autoconfig
└── distribution/policies.json       # enterprise policies
```

- `settings/defaults/pref/local-settings.js:4-10` **[V]**:
  ```js
  pref("general.config.filename", "librewolf.cfg");
  pref("general.config.obscure_value", 0);
  pref("general.config.sandbox_enabled", true);
  ```
  i.e. the mechanism is Firefox **autoconfig** (a `.cfg` evaluated at startup;
  `lockPref`/`defaultPref`/`pref` calls), *not* a user.js.
- `scripts/patch.sh:46-50` **[V]** copies them into the tree's `lw/` dir:
  ```sh
  mkdir -p lw
  cp -v ../settings/librewolf.cfg lw/
  cp -v ../settings/distribution/policies.json lw/
  cp -v ../settings/defaults/pref/local-settings.js lw/
  ```
- `patches/lw-dir.patch` **[V]** adds `lw/moz.build`, which packages them:
  `librewolf.cfg` → install root, `policies.json` → `distribution/`,
  `local-settings.js` → `defaults/pref/` (and patches
  `browser/installer/package-manifest.in` and top-level `moz.build` `DIRS += ["lw"]`).
- User overrides: `librewolf.overrides.cfg` support lives in
  `patches/profile-directory.patch` (confirmed by the pointer comment at
  `settings/librewolf.cfg:1027` "Moved to patches/profile-directory.patch").

**wolf.cfg vs librewolf.cfg**: there is no `wolf.cfg` mechanism upstream — the
only cfg is `librewolf.cfg` loaded via `general.config.filename`. If WolfLite
renames it, the name is baked into **four** places **[V]**:
`settings/defaults/pref/local-settings.js:4`, `scripts/patch.sh:48`,
`patches/lw-dir.patch` (`lw/moz.build` `FINAL_TARGET_FILES += ["librewolf.cfg"]`
and the `package-manifest.in` hunk `@RESPATH@/librewolf.cfg`), and the file
itself. Recommendation: **keep `librewolf.cfg` for v0** (zero patch churn);
fold the rename into the branding pass (section 6), where a rename patch
(`patches/wl-branding/wolf-cfg-name.patch`) can carry it.

### 4b. Adding our native-blocking prefs **[V] mechanism, [P] content**

Append a clearly-marked section to `settings/librewolf.cfg` (append-only =
no upstream conflicts on rebase; keep upstream's `librewolf.cfg.version`
lockPref untouched). Format constraints **[V]**:

- It is an autoconfig `.cfg`: first line is discarded (file header at
  `settings/librewolf.cfg:1-9` warns "make sure the first line of this file is
  empty"); use `defaultPref` (user-overridable) or `lockPref` upstream-style.
- Our section per `docs/design/native-blocking-integration.md`: enable the
  blocking machinery prefs (currently default-false, engines `test_block`)
  plus list/subscription prefs; `wl-adblock` bootstrap prefs if the extension
  path is used.

Optional (policies path): `settings/distribution/policies.json` is also
packaged; use only for things policies express better (e.g. extension
install locks), not for ordinary prefs.

---

## 5. Tarball contract and how to cut a release

### 5a. What `make tarball` produces **[V]**

`librewolf-source/Makefile` chain:

- `Makefile:29-40`: downloads `firefox-$VERSION.source.tar.xz` from
  `archive.mozilla.org` (channel/candidates logic, `FF_CHANNEL` etc. lines 9-12)
  and **gpg-verifies it** against `assets/MOZILLA_PUBKEY.asc`.
- `Makefile:42-47`: `tar -xf`, then `cp -R firefox-$VERSION librewolf-$VERSION-$RELEASE`
  and runs `scripts/patch.sh $VERSION $RELEASE` inside it — **the tarball tree
  is the patched tree**, including branding copies, `lw/` settings, `lw/l10n`,
  and the composed `mozconfig` (section 3b).
- `Makefile:49-56`, quoted:
  ```make
  $(lw_source_tarball): $(lw_source_dir)
  	tar cf librewolf-$(VERSION)-$(RELEASE).source.tar $(lw_source_dir)
  	pigz -f -9 librewolf-$(VERSION)-$(RELEASE).source.tar
  	sha256sum $(lw_source_tarball) > $(lw_source_tarball).sha256sum
  	sha256sum -c $(lw_source_tarball).sha256sum
  	sha512sum $(lw_source_tarball) > $(lw_source_tarball).sha512sum
  	sha512sum -c $(lw_source_tarball).sha512sum
  	if [ -n "$${SIGNING_KEY}" ]; then printf '%s\n' "$${SIGNING_KEY}" | gpg --import && gpg --detach-sign $(lw_source_tarball); fi
  ```
  → `librewolf-161.0-1.source.tar.gz` (+ `.sha256sum`, `.sha512sum`, optional
  `.sig`), top dir `librewolf-161.0-1/` — exactly the bsys6 contract
  (section 0). Requires `pigz`, `make`, `jq` (workflows), `curl`, `gpg`,
  `patch`/`gpatch`, git (locale clone).
- Locales **must** be fetched: `scripts/patch.sh:77-86` clones
  `https://librewolf.dev/mirror/firefox-l10n` into `lw/l10n` unless
  `SKIP_FETCHING_LOCALES` is set. Do **not** skip even for en-US-only builds:
  `assets/mozconfig.new:25` hard-wires `ac_add_options --with-l10n-base=$PWD/lw/l10n`,
  so configure fails on an empty `lw/l10n` **[V]**. (en-US-only packaging is a
  *build-time* trim, done by bsys6-side `shipped-locales` override — research
  doc / browser-build.yml — not a tarball-level trim.)

### 5b. Release naming that browser-build.yml accepts

`.github/workflows/browser-build.yml:32` composes:
`https://github.com/<owner>/wolflite-source/releases/download/v$VERSION/librewolf-$VERSION.source.tar.gz`
with bsys6 `VERSION=$VERSION`. So:

- **Git tag**: `v$VERSION` (e.g. `v161.0-1`) — bsys6 never sees the tag, only
  the asset URL; the `v` is our own convention, matching bsys6's `sed 's/^v//'`
  tolerance (`update.sh:9`) **[V]**.
- **Asset name**: `librewolf-161.0-1.source.tar.gz` — must keep the
  `librewolf-` prefix because bsys6 and its Dockerfiles hard-code it
  (`source.sh:17`, `Dockerfile.linux:17`, `Dockerfile.windows:22`) **[V]**.
- Publish `.sha256sum` alongside; bsys6 itself does **not** verify the tarball
  (`source.sh:15-30` has no checksum step) **[V]** — add verification in
  browser-build.yml later as hardening.

### 5c. Step-by-step cut (automatable, but gated on manual decisions) **[P]**

1. In wolflite-source, set `Makefile:4-5` to the new Firefox version and
   release: `VERSION = 161.0`, `RELEASE = 1` (take upstream's values on rebase).
2. Commit the layer (patches + patches.txt + mozconfig.new + settings).
3. Run `make tarball` (Linux with the tools listed above; ~1 h mostly download
   + patch + locale clone). Or adapt
   `librewolf-source/.forgejo/workflows/source-release.yaml:11-75` into a
   GitHub Actions workflow in wolflite-source (their container images
   `librewolf.dev/librewolf/buildenv:*` are auth-gated **[V — research doc];
   use `ubuntu-latest` + apt install make pigz jq git curl gpg patch instead).
4. Upload `librewolf-$VERSION.source.tar.gz` + `.sha256sum` to the GitHub
   release for tag `v$VERSION` (`gh release create v$VERSION ...`).
5. Trigger `browser-build.yml` with `version: 161.0-1`.

Manual vs automatable: steps 1-2 are human decisions + code; steps 3-5 are
fully scriptable **[A: shell out to gh]**. Keep releases manual at first — a
bad tarball costs a multi-hour failed browser build.

---

## 6. Branding caveat — PENDING, NOT EXECUTED **[P]**

LibreWolf's name/logo are not licensed for reuse; a *public* WolfLite release
must not ship them. Internal CI/test builds under LibreWolf branding are
tolerable but must never be distributed. What must change (all located, none
executed):

| What | Where (verified) | Change |
|---|---|---|
| App name / basename / display name | `themes/browser/branding/librewolf/configure.sh:8-11`: `MOZ_APP_NAME=librewolf`, `MOZ_APP_BASENAME=LibreWolf`, `MOZ_APP_DISPLAYNAME=LibreWolf`, `MOZ_APP_REMOTINGNAME=librewolf` | rename to WolfLite; replace artwork in `themes/browser/branding/librewolf/` (icons, `background.png`, NSIS `branding.nsi`, msix assets — dir listing verified) |
| mozconfig brand knobs | `assets/mozconfig.new:21-23`: `--with-app-name=librewolf`, `--with-distribution-id='net.librewolf'`, `--with-branding=browser/branding/librewolf`; line 30: `export MOZ_APP_REMOTINGNAME=LibreWolf` | `wolflite` / our distribution id / `browser/branding/wolflite` |
| Name-bearing patches | `patches/about-librewolf.patch`, `patches/vendor-name.patch`, `patches/dbus-name.patch`, `patches/lw-dir.patch`, `patches/ui-patches/remove-branding.patch`, pref-pane set, `patch.sh:90` appstrings sed (`s/Firefox/LibreWolf/g`), `patch.sh:43-44` about-page copies | audit + rework per patch; or a downstream rename patch applied last |
| Artifact names | `bsys6/src/package.sh:12,21,26` greps `librewolf-.*\.(zip|dmg|tar\.xz)` **[V]** | **if** app name changes, artifact names change too and bsys6's regexes break — we would need a small bsys6 fork (or keep internal name `librewolf` and change only display branding; decide before the branding pass) |
| Settings file name | section 4a (four locations) | `librewolf.cfg` → `wolf.cfg` belongs to this pass |

Bsys6-side extras that assume LibreWolf branding (update.xml, nsis setup,
desktop file `assets/linux.librewolf.desktop.in`, `librewolf.ico`) are only
relevant if we later use bsys6 `setup`/`deb`/`rpm` — note for the
distribution phase, not for CI tar.xz/zip builds.

---

## 7. Rebase procedure when librewolf/source releases

Upstream cadence **[A]**: LibreWolf tracks Firefox stable and cuts a new
`source` tag within days of each Firefox release (~3 days per the plan;
Firefox cycles ≈ 4 weeks). `scripts/detect-firefox-version.sh` (whole file
**[V]**) exists upstream to pick FF versions by channel (stable/rc/beta).

When a new upstream tag `$NEW` (e.g. `162.0-1`) appears:

1. **Fetch + merge**: `git fetch upstream && git merge upstream/main` (merge,
   not rebase — keeps our append-commits simple).
   Expected conflicts **[V]**: `assets/mozconfig.new` (they edit it — e.g.
   patch.sh's MOZ_PKG_VERSION sed means their version line moves; keep *their*
   changes, re-append our block at the end) and `assets/patches.txt` (both
   sides append — usually auto-merges; verify ours are still at the end).
   `patches/wl-*/` are new files → no conflicts. `settings/librewolf.cfg`:
   they rewrite continuously → accept theirs, re-append our native-blocking
   section (that's why the section must be one clean appended block).
2. **Port pref deltas**: `git diff $OLD $NEW -- settings/` to see upstream
   pref changes; re-check our appended section for now-redundant locks.
3. **Patch dry-run before committing to a tarball** (cheap, catches 90% of
   breakage): fetch `firefox-$NEWVER.source.tar.xz`, extract, and run
   `scripts/patch.sh $NEWVER 1` inside a copy — fail fast on any of our
   hunks that no longer apply (`git diff`-regenerate them). Upstream's own
   smoke test is `source-target-test.yaml:36-45` (make build + package in a
   buildenv container) — replicating a full build is the expensive fallback.
4. **Bump** `Makefile:4-5` to the new VERSION/RELEASE (match upstream's).
5. **Cut + publish** the tarball (section 5c), then rebuild GHCR images
   **only if** the toolchain moved: image pins live in
   `bsys6/assets/Dockerfile.linux:24-26` (clang-23, node-24, etc.) and
   `Dockerfile.linux:32` (rust 1.100.1) — follow upstream bsys6 commits (e.g.
   `dc8d93a "Bump Rust to 1.100.1"`) rather than guessing; the toolchain
   artifact names must exist for the pinned Firefox base **[A]**.
6. **Trigger** `browser-build.yml` with `version: $NEW` (Firefox part must
   match `browser/config/version.txt` written by patch.sh — section 0).

Automatable: tag watch (cron + `gh api`/codeberg API → update PR), tarball
step 3 dry-run in CI. Manual: conflict resolution, patch regeneration,
release gating.

---

## 8. Checklist (execution order)

- [ ] **[P]** Create `wolflite-source` GitHub repo from codeberg fork (section 1)
- [ ] **[P]** Commit patch layer: `patches/wl-native-blocking/*.patch` + `assets/patches.txt` appends (section 2)
- [ ] **[P]** Commit mozconfig layer: append `firefox/mozconfig.lite` (minus PGO for v0) to `assets/mozconfig.new` (section 3d)
- [ ] **[P]** Commit settings layer: native-blocking section appended to `settings/librewolf.cfg` (section 4b)
- [ ] **[P]** Push GHCR images via new `.github/workflows/build-images.yml` (separate doc-adjacent file; requires wolf-lite on GitHub)
- [ ] **[P]** Cut + publish `v$VERSION` release tarball (section 5c)
- [ ] **[P]** Run `browser-build.yml` (version = `$VERSION`)
- [ ] **[P, later]** Branding pass (section 6) before any public distribution
