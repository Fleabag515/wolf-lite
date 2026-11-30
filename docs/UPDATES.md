# Updates: how they work and how to publish one

Scope today: the **WolfLite shell** (`wolf-shell`, Windows). The Firefox-based
build has no updater yet (LibreWolf removes Mozilla's); see "Not done yet".

## How the app updates itself

1. On start (after ~20 s) and then at most once a day, the app GETs
   `https://github.com/Fleabag515/wolf-lite/releases/latest/download/latest.json`.
   One plain request, no identifiers, no telemetry. Users can turn it off in
   Settings > Updates, or press "Check now".
2. `latest.json` is **not trusted until its Ed25519 signature verifies** against
   the public key compiled into the app (`PUBLIC_KEY_HEX` in `rust/wl-update`).
   The signature covers product, version, os, arch, SHA-256, size and download
   URL. Only strictly newer versions are offered (no downgrades).
3. If a verified update exists, a small "Update" pill appears in the toolbar.
4. One click: download, check size + SHA-256 against the signed values, swap the
   running exe (`wolf-shell.exe` -> `.old`, new -> `wolf-shell.exe`), relaunch.
   The `.old` file is removed on the next start. A failed copy rolls back.

Plain `http://` URLs are refused except loopback (used for local testing).

## Signing key

- Private key: `%USERPROFILE%\.wolflite\update-signing.key` (hex). It is **not in
  the repo**. Back it up. Lose it and installed apps can never be updated again;
  leak it and anyone can push updates. Rotating means shipping a build with a new
  `PUBLIC_KEY_HEX` signed by the old key.
- Generate a new pair: `cargo run -p wl-update --example keygen -- <file>`.

## Publish an update

1. Bump `version` in `rust/Cargo.toml` (`[workspace.package]`) and build:
   `cd rust && cargo build -p wolf-shell --release`
2. Create the GitHub release `vX.Y.Z` and upload
   `rust/target/release/wolf-shell.exe` as an asset (name it
   `wolf-shell-windows-x86_64.exe`).
3. Sign it and write the manifest:

   ```powershell
   cargo run -p wl-update --example sign -- `
     --key $env:USERPROFILE\.wolflite\update-signing.key `
     --product wolf-shell --version X.Y.Z --os windows --arch x86_64 `
     --url https://github.com/Fleabag515/wolf-lite/releases/download/vX.Y.Z/wolf-shell-windows-x86_64.exe `
     --file rust\target\release\wolf-shell.exe --notes "What changed" > latest.json
   ```

4. Upload `latest.json` as an asset of the **same** release. It must be on the
   release GitHub marks "Latest", since the app reads `releases/latest/download`.

Test without publishing: serve the exe and `latest.json` from a local web server
and start the old build with `WOLF_UPDATE_URL=http://127.0.0.1:9000/latest.json`.

## Not done yet

- CI automation of the steps above (signing needs the private key as a secret).
- Linux and macOS (the swap logic is cross-platform; packaging is not). AppImage
  has its own delta updater; deb/rpm need a hosted package repository.
- The Firefox-based build: needs either our own manifest wired into Mozilla's
  update machinery or the same download-and-run-installer flow.
- First-install experience (installer, download page); see the installer work.
- Code signing of the exe (Windows SmartScreen will warn on unsigned downloads).
