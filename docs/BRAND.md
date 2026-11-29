# WolfLite — brand & naming

Decided 2026-11-29 (owner delegation: "you decide the names").

## Identity

| Thing | Value |
|---|---|
| Product name | **WolfLite** |
| Tagline | *LibreWolf, minus the weight.* |
| Main repo | `Fleabag515/wolf-lite` (github.com) |
| Source pipeline repo | `Fleabag515/wolflite-source` (github.com) |
| bsys6 images | `ghcr.io/fleabag515/bsys6:{linux,windows}` |
| Distribution id (future branding pass) | `net.wolflite` |
| Binaries | `wolf-shell.exe` (demo shell), `wl-demo.exe` (component demo) |

## Naming rules (Mozilla trademark policy, see docs/research/librewolf-internals.md)

- No `-fox` / `-zilla` / `Moz-` in product or binary names ✓ (WolfLite is clean)
- Every artifact must state: **"Not affiliated with Mozilla or the LibreWolf
  project."** (in About pages, README footers, repo descriptions ✓)
- LibreWolf's logo/artwork is **unlicensed** → we ship our own (artwork/
  wolf-mark), never their files.

## SponsorBlock attribution (license-required)

> Uses SponsorBlock data licensed under CC BY-NC-SA 4.0 from
> https://sponsor.ajay.app/

Must appear in: About page, first-run SponsorBlock card, repo NOTICE.

## Roadmap to release branding (tracked, not blocking CI bring-up)

1. Final wolf mark (SVG master → favicon/ico/png set)
2. Rebrand pass in `wolflite-source`: app name, `browser/branding/`,
   distribution id, about page (careful: bsys6 package.sh regexes expect
   `librewolf-.*` artifact names — see fork recipe doc)
3. Profile dir + remoting name changes
