# Updates: how they work and how to publish one

Scope today: the **LiteWolf shell** (`wolf-shell`, Windows and Linux). The Firefox-based
build has no updater yet (LibreWolf removes Mozilla's); see "Not done yet".

## How the app updates itself

1. On start (after ~20 s) and then at most once a day, the app GETs
   `https://github.com/Fleabag515/litewolf/releases/latest/download/latest.json`.
   (If nothing is there, at the address from when LiteWolf was called WolfLite,
   `Fleabag515/wolf-lite`.) One plain request, no identifiers, no telemetry. Users can turn it off in
   Settings > Updates, or press "Check now".
2. `latest.json` is **not trusted until its Ed25519 signature verifies** against
   the public key compiled into the app (`PUBLIC_KEY_HEX` in `rust/wl-update`).
   The signature covers product, version, os, arch, SHA-256, size and download
   URL. Only strictly newer versions are offered (no downgrades).
3. If a verified update exists, an "Update" button appears in the toolbar and stays
   there, with a small pop-up that says what changed. "Later" puts the pop-up away for
   a day. The "what changed" text has its own signature and isn't shown without it.
4. One click: download, check size + SHA-256 against the signed values, swap the
   running exe (`wolf-shell.exe` -> `.old`, new -> `wolf-shell.exe`), relaunch. The
   open tabs come back, whatever the tab settings say. A failed download or copy
   changes nothing, and the pop-up says so.
   A LiteWolf installed from the `.deb` lives where only the system may write. There the
   update is the next `.deb`: the system asks for the password in its own window and
   installs it.
   An update from WolfLite (0.4.3 and older) works the same way. The program file keeps its name
   and is LiteWolf from then on; the package `litewolf` takes the place of `wolflite-shell`.
5. The new version is on probation until its window has been open for 20 seconds; then the
   `.old` file is deleted. A start that ends before that (it crashes, or says that LiteWolf
   can't start) has failed, and after two of those the third start puts the `.old` file back.
   A crash before it is known that this LiteWolf is the one that runs is noticed by the next
   start: each leaves a note (`update-start-...` in the data folder) until it is known how it
   went. Crashes of starts next to a new version that runs don't replace that one, and starts
   that can't reach it (it hangs, say) are no failed starts either.
   Closing LiteWolf earlier, or a start that a running LiteWolf takes over, is no failure.
   The new version waits up to 45 seconds for the old one to end, and says so if it doesn't.

Plain `http://` URLs are refused except loopback (used for local testing).

## Signing key

- Private key: `%USERPROFILE%\.wolflite\update-signing.key` (hex). It is **not in
  the repo**. Back it up. Lose it and installed apps can never be updated again;
  leak it and anyone can push updates. Rotating means shipping a build with a new
  `PUBLIC_KEY_HEX` signed by the old key.
- Generate a new pair: `cargo run -p wl-update --example keygen -- <file>`.

## Publish an update

1. Raise `version` in `rust/Cargo.toml` (`[workspace.package]`) and merge to `main`.
2. Push the tag `vX.Y.Z`. CI (`release-shell.yml`) checks that it is that version,
   builds the app, tests the installers, and makes a **draft** release with
   `LiteWolf.exe`, `install.ps1`, the Linux packages and `SHA256SUMS`.
3. Run this in the repo. It downloads the draft's files, checks them against
   `SHA256SUMS`, signs them with your private key, and asks before it makes the release
   public:

   ```powershell
   powershell -ExecutionPolicy Bypass -File packaging\publish-update.ps1 X.Y.Z "What changed, in a sentence or two"
   ```

   The text is what people read in the pop-up. Add `-Try` to go through everything
   except publishing.

The app reads `latest.json` from the release GitHub marks "Latest", so a prerelease is
never offered to anyone. The README's download buttons and `install.ps1` read the same
place, so they always get the newest published release.

Test without publishing: make a key pair of your own (see above), build the old and the
new version with `WOLFLITE_UPDATE_KEY` set to its public key, sign the new one with
`cargo run -p wl-update --example sign`, serve it and `latest.json` from a local web
server, and start the old one with `WOLF_UPDATE_URL=http://127.0.0.1:9000/latest.json`.

## Not done yet

- Signing in CI: it would need the private key as a secret, so it stays a step on your computer.
- macOS, and a package repository for Linux (`apt upgrade` doesn't know about LiteWolf).
- The Firefox-based build: needs either our own manifest wired into Mozilla's
  update machinery or the same download-and-run-installer flow.
- A Windows installer you double-click. Today there's the bare `LiteWolf.exe`, or
  `install.ps1` pasted into PowerShell (see the README's Download section).
- Code signing of the exe (Windows SmartScreen will warn on unsigned downloads).
