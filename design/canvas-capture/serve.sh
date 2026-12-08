#!/usr/bin/env bash
# Builds the SPA and runs plotweb-server on :3000 over throwaway stores in ./.run/,
# so captures never touch your real plotweb.db or data/. Ctrl-C to stop.
# Pass --fresh to wipe the previous run's stores first (then re-run seed.sh).
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
REPO="$(cd "$HERE/../.." && pwd)"
RUN="$HERE/.run"
[[ "${1:-}" == "--fresh" ]] && rm -rf "$RUN"
mkdir -p "$RUN"
(cd "$REPO/plotweb-web" && trunk build --dist "$RUN/dist")
cd "$REPO"
DATABASE_URL="sqlite:$RUN/plotweb.db?mode=rwc" \
DATA_DIR="$RUN/books" \
RHYPEDB_DATA_DIR="$RUN/rhypedb" \
PLOTWEB_CRDT_DIR="$RUN/crdt" \
DIST_DIR="$RUN/dist" \
  exec cargo run -p plotweb-server
