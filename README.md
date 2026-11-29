# WolfLite

**LibreWolf, minus the weight.** A tinier, lighter, faster build of the
privacy-hardened Firefox fork — with selected subsystems rebuilt in Rust —
without compromising privacy, quality, or performance.

Inspired by [Search](https://searchbrowser.app/): a small, fast, quiet
browser. We can't shrink Gecko down to 15 MB, but we can get meaningfully
closer than LibreWolf, and we can match its *local-first unified search* UX.

## Status

Phase 0 — scaffold + research. See [docs/PLAN.md](docs/PLAN.md).

## Layout

```
docs/PLAN.md          Project plan: strategy, phases, metrics, risks
docs/research/        Research notes (Search product, LibreWolf internals, build slimming)
firefox/mozconfig.lite  Draft trim-first mozconfig (verify before first build)
rust/                 Rust workspace for WolfLite components
  wl-session/         Fast, crash-safe session persistence (first component)
scripts/              Baseline measurement + build helpers
```

## Principles

1. **Measure everything.** Size, cold start, memory, session-restore time.
   No change lands without a benchmark delta.
2. **Trim safe, keep quality.** Never remove accessibility, security updates,
   or WebCompat. Aggressive elsewhere.
3. **Rust where Rust wins.** Small, self-contained, hot subsystems — not a
   rewrite of the engine.
4. **Stay mergeable.** Minimal patches on top of LibreWolf so security
   updates keep flowing.

## Toolchain note

Local machine currently has **git ✓, Python ✓, Rust ✗**. Install rustup to
build the `rust/` workspace. Full Firefox builds are not practical on this
Windows box — they will run in CI (Linux + Windows runners) once Phase 1 starts.
