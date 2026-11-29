# Research: SponsorBlock native integration for WolfLite

Compiled 2026-11-29. V = verified, I = inference.

## 1. API (verified: https://wiki.sponsor.ajay.app/w/API_Docs)

- Fetch: `GET https://sponsor.ajay.app/api/skipSegments?videoID=<id>` with
  optional repeatable `category`/`actionType`; `service` defaults YouTube.
  **No `/api/v2/skipSegments` exists.**
- **Privacy variant: `GET /api/skipSegments/:sha256HashPrefix`** — SHA-256 of
  videoID, first 4–32 chars (4 recommended). k-anonymity: exact videoID never
  transmitted. **Use this, not the plaintext path.**
- Response: `[{segment:[start,end], UUID, category, actionType, locked,
  votes, videoDuration (±1s, 0=unknown), description}]`.
- Reads: no API key, **no userID required**. Rate limits documented for POST
  only; keep reads modest. Cloudflare front; direct endpoint configurable.
- Actions: `skip`, `mute`, `full`, `poi`, `chapter`. `hook` category split
  out of preview/recap recently. `music_offtopic` still valid — keep it.

## 2. Categories (verified: wiki/Types)

`sponsor`, `selfpromo`, `interaction`, `intro`, `outro`, `preview`, `hook`,
`filler` (wiki: don't enable by default), `poi_highlight`, `exclusive_access`,
`chapter`; `music_offtopic` valid. `full` segments are `[0,0]`.

## 3. Caching / offline (verified: sponsor.ajay.app/database)

- CSV dumps under `/database/` (`sponsorTimes.csv`, `sponsorTimesClean.csv`,
  …) + database.json index. Direct downloads currently disabled for
  bandwidth — **use https://github.com/mchangrh/sb-mirror for incremental
  updates; do not hammer the dump.**
- Extension caches per-video segments via background script; no documented
  browser-client strategy beyond that (I: cache per video, one query each).

## 4. Sites

YouTube (primary) and **Invidious** explicitly supported. Not Piped/PeerTube.

## 5. Licensing (all verified by fetch)

- Extension repo ajayyy/SponsorBlock: **GPL-3.0** — we use it as reference
  only; reimplement clean (don't vendor into MPL tree).
- **API + database: CC BY-NC-SA 4.0** unless explicit permission. NC clause
  bars use "primarily intended for commercial advantage or monetary
  compensation" — a free, ad-free, OSS browser read-only client is (I,
  legal judgment) not NC, but if WolfLite ever monetizes, contact Ajay
  (documented different-license path exists).
- **Attribution required** — template: "Uses SponsorBlock data licensed under
  CC BY-NC-SA 4.0 from https://sponsor.ajay.app/" (must appear in About).
- Privacy (verified policy gist): read requests anonymous, **no IP logging**;
  hashed+salted IPs (48h rotating salt) only for counting; public userID is
  local-random, hashed server-side (SHA-256 ×5000); skip telemetry optional.

## 6. Skip mechanics (verified: src/content.ts)

Content script attaches listeners to `<video>` (`play`, `seeking`,
`loadedmetadata`, `ratechange`), keeps a `performance.now()`-based virtual
clock, schedules skips, seeks via `video.currentTime`; mute sets
`video.muted` + restores. Native spec: **privileged JS actor script on media
pages observing `<video>`** (event-driven, not polling); Rust owns network +
cache and hands segment lists to the JS side.

## 7. Recommended architecture — `wl-sponsorblock`

- API client: **hash-prefix k-anonymity queries only**; never plaintext
  videoID; never `/api/searchSegments`.
- Cache keyed by hash-prefix (per video, one query each); SQLite or redb.
- Offline mode: ingest sb-mirror incremental CSVs.
- Skip logic: default skip set = sponsor, selfpromo, interaction, intro,
  outro, preview, music_offtopic; `filler`/`poi_highlight`/`chapter` behind
  toggles (filler off by default per wiki).
- Read-only: no userID, no submissions, no votes, no view telemetry.
- Default state: **opt-in at first run** (privacy-safe enough to default-on,
  but consent + attribution notice is the safer posture — judgment call).
- Attribution string in About settings (required).
