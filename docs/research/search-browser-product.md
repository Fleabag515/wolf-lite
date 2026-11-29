# Research: Search (searchbrowser.app)

Compiled 2026-11-29 from the official site, FAQ, GitHub repo, and HN discussion.
Sources: [site](https://searchbrowser.app/) · [FAQ](https://searchbrowser.app/faq) ·
[repo](https://github.com/driceroland/Search) · [HN](https://news.ycombinator.com/item?id=50551398)

## What it is
Free, open-source (MIT), minimalist **macOS** browser by Office Commun (Paris
design studio): "a small, fast, quiet browser for the Mac." ~42k lines of
Swift, ~4.4k GitHub stars. Explicitly targets Arc refugees; positioned on
**"No AI by default"** and **"No telemetry by default."**

## Footprint (the headline numbers)
- **14.9 MB on disk, ~42 MB RAM at rest, one process**
- Native WebKit shipped with macOS (WKWebView) — "no second engine inside"
- Swift 6/SwiftUI + AppKit, zero third-party dependencies
- Data in keychain + local JSON files; sync only via user-owned iCloud/folder

## UX
Tab/spaces-centric rather than purely search-first: vertical tabs, spaces,
split view, sleeping tabs ("88% lighter"), reading mode, per-site element
hiding. Search-adjacent:
- One unified field for "addresses and searches, history, passwords, downloads"
- "Type an address and you go there; type words and you search"
- ⌘K lists open tabs by name; address-bar commands; site shortcuts
  ("type a keyword to search a site")
- Suggestions computed from local history, "never sent anywhere until Enter"
- Any engine with user-set suggestions endpoints (SearXNG/DDG friendly)

## AI
None user-facing ("No AI by default: Yes" in their comparison table). Only
AI-adjacent piece is dev-side MCP tooling for automation.

## Criticism
HN: "so minimal, it somehow feels not finished" — a caution for us: leanness
must not become missingess.

## Takeaways for WolfLite
1. **Local-first unified search field** (history + bookmarks + tabs +
   downloads) — zero network, becomes our `wl-search` + new-tab UX.
2. **Deferred-keystroke privacy**: nothing leaves until Enter.
3. User-configured engines/suggestions endpoints, no middleman.
4. Site-search keywords (!bang-style) as local bookmark metadata.
5. Pre-request network-layer blocking (Firefox analog: enforce filter lists
   at necko level).
6. Serverless, user-owned sync only — no accounts.

## Reality check
Gecko ≠ WKWebView. We will not approach 14.9 MB / 42 MB. Our targets are
percent improvements vs a LibreWolf baseline, plus parity on the *feel*:
quiet, instant search, low idle memory.
