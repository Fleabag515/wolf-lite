#!/usr/bin/env bash
# WolfLite baseline metrics — v0: size inventory.
# Timing (cold start, session restore) lands with the Phase 0 bench harness.
set -euo pipefail

report() {
    local label="$1" f="$2"
    if [[ -f "$f" ]]; then
        printf "%-28s %10s  %s\n" "$label" "$(du -h "$f" | cut -f1)" "$f"
    else
        echo "$label: MISSING ($f)" >&2
    fi
}

echo "WolfLite artifact size inventory ($(date -u +%Y-%m-%dT%H:%MZ))"
echo "--------------------------------------------------------------"
mkdir -p dist
# Drop installer/portable artifacts here and re-run to build the size table.
for f in dist/*.exe dist/*.zip dist/*.tar.* dist/*.AppImage dist/*.deb; do
    [[ -e "$f" ]] && report "$(basename "$f")" "$f"
done
echo
echo "Rust workspace:"
( cd rust && cargo --version >/dev/null 2>&1 && cargo build --release --workspace && \
    for b in rust/target/release/wl-*; do report "  $(basename "$b")" "$b"; done ) \
    || echo "  cargo unavailable locally — Rust sizes need a machine with rustup"
