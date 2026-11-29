# Design: SponsorBlock in the WolfLite browser (Phase 4)

Architecture: **in-tree Rust via UniFFI** (the `kvstore`/`bookmark_sync`
pattern) for client+cache+logic, with a **privileged JS actor** doing the
DOM work. This mirrors how Firefox ships Rust components to chrome JS in
2025+ (uniffi-bindgen-gecko-js) and keeps the DOM-sensitive part in JS where
video APIs are natural.

## Component split

| Layer | Language | Responsibility |
|---|---|---|
| `wl-sponsorblock` (Rust → UniFFI) | Rust | HTTP client (k-anonymity hash prefixes), TTL cache, offline CSV ingestion, skip/mute decisions (`SkipConfig`) — all already built + tested |
| UniFFI bindings | generated | `SbClient.fetchSegments(videoId)`, `SegmentCache.*`, `skipDecision(segments, t, config)` exposed to chrome JS |
| JS actor | chrome JS | URL matching (YouTube/Invidious), `<video>` event listeners, currentTime→decision polling, seeking/muting, settings UI |

Rationale for the split: the extension's `content.ts` proves the DOM logic
is listener-driven (`play`, `seeking`, `loadedmetadata`, `ratechange`) with a
`performance.now()` virtual clock — trivial in chrome JS; the network/cache/
decision core is where Rust wins (already benched + privacy-enforced by
tests).

## JS actor mechanics (Firefox-specific)

- **Actor**: register a `WindowGlobalParent`-side actor (JSWindowActor pair,
  parent = policy/decisions, child = DOM observer) — same pattern as
  WebCompat/browser UI actors. Reachable only for matched URI patterns
  (`*://*.youtube.com/*`, `*://*.youtube-nocookie.com/*`, Invidious instances
  list from a pref) via the actor's `matchesAll`/`includeFrame` config.
- **Child side**: observe `<video>` elements via event listeners (no
  polling): `play` → start tick loop, `seeking` → re-evaluate, `ended` →
  stop. Skip = set `video.currentTime = jumpTo`; mute = `video.muted = true`
  + restore on segment end (verified mechanics from SponsorBlock's
  content.ts).
- **Decision loop**: child sends `{t}` to parent each tick (250 ms like the
  extension's clock); parent asks UniFFI `skipDecision(...)`; reply carries
  `skip|mute|none` + `jumpTo` — exactly the demo's `/api/sb/decision`
  contract, so the demo code is the reference implementation.

## Privacy rules (enforced at this layer)

1. Only recognized video URLs trigger queries; the video ID is hashed
   (SHA-256, 4-hex prefix) inside the Rust component — chrome JS never
   handles the hash logic, so a refactor can't accidentally leak plaintext.
2. One query per video per TTL (24 h); cache-first, offline mode from
   sb-mirror CSVs.
3. Read-only: no userID header, no submissions, no votes, no
   `/api/viewedVideoSponsorTime` telemetry. The component deliberately does
   not implement POST endpoints.
4. Opt-in at first run (`wolf.sponsorblock.enabled`, default false until
   consent UI exists); per-category toggles map 1:1 to `SkipConfig`
   (filler/poi/chapter off by default per wiki guidance).
5. Attribution string rendered in About + first-run card: "Uses SponsorBlock
   data licensed under CC BY-NC-SA 4.0 from https://sponsor.ajay.app/".

## Pref surface

| Pref | Default | Meaning |
|---|---|---|
| `wolf.sponsorblock.enabled` | false (→ opt-in) | master switch |
| `wolf.sponsorblock.categories.sponsor` … | true | per-category skips |
| `wolf.sponsorblock.categories.filler` | false | wiki says don't default-on |
| `wolf.sponsorblock.endpoint` | sponsor.ajay.app | overridable (privacy: self-host) |
| `wolf.sponsorblock.ttl_hours` | 24 | cache freshness |

## Build integration (Phase 4 TODO)

1. Move `wl-sponsorblock` into the tree (`third_party/rust/` via
   `mach vendor rust` or moz.yaml + updatebot like etp_engine).
2. UniFFI fixture: `SponsorblockClient`/`SkipConfig`/`Segment` objects,
   async `fetchSegments` on the Utility Process thread pool.
3. XPCOM glue: `SponsorblockService` (JS-implemented wrapper over UniFFI
   bindings, like `kvstore`'s consumers).
4. Actor registration in `actor/ActorsParent`-style registries + static
   pref gating so the actor never runs when disabled.
5. Bench in-browser: skip latency from cache (< 100 ms target), plus
   verify zero plaintext-videoID network requests (telemetry-free check via
   net log in CI test).

## Risks

- UniFFI surface churn per Firefox rev — mitigated: our crate is tiny
  (client+cache+pure logic), bindings regenerate cheaply.
- YouTube DOM changes — the JS actor only relies on `<video>` element +
  playback events, which the extension also depends on; same fragility
  profile as the extension itself.
- User submissions (report segment/vote) are out of scope initially —
  read-only client keeps the privacy story clean; submission flow can come
  later behind explicit consent.
