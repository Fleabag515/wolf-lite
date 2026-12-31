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

## The icon

A head seen from the front, split down the middle into a light and a blue plane, on a
dark navy tile. Our own artwork. The masters are in `docs/brand/`:

| File | Used for |
|---|---|
| `wolflite-icon.svg` | 40 px and up; the Linux menu icon and the README |
| `wolflite-icon-small.svg` | 20 to 32 px: a larger head, heavier eyes and nose |
| `wolflite-icon-16.svg` | exactly 16 px |
| `wolf-mark.svg` | the head without its tile, in the toolbar and WolfLite's own pages |

Made from them, and to be made again when they change: `docs/brand/wolflite-icon-256.png`,
`rust/wolf-shell/assets/wolflite.ico` (16, 20, 24, 32, 40, 48 and 64 px uncompressed, 128
and 256 px as PNG) and `rust/wolf-shell/assets/wolflite-64.rgba` (64 x 64 pixels, 4 bytes
each: red, green, blue, alpha, not premultiplied).

## SponsorBlock attribution (license-required)

> Uses SponsorBlock data licensed under CC BY-NC-SA 4.0 from
> https://sponsor.ajay.app/

Must appear in: About page, first-run SponsorBlock card, repo NOTICE.

## Roadmap to release branding (tracked, not blocking CI bring-up)

1. ~~Final wolf mark (SVG master → favicon/ico/png set)~~ done, see The icon
2. Rebrand pass in `wolflite-source`: app name, `browser/branding/`,
   distribution id, about page (careful: bsys6 package.sh regexes expect
   `librewolf-.*` artifact names — see fork recipe doc)
3. Profile dir + remoting name changes
