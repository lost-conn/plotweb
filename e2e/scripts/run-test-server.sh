#!/usr/bin/env bash
# Launch the PlotWeb server for e2e tests against a throwaway data dir.
#
# - Builds the server (cached/fast) and, if needed, the frontend dist.
# - Points DATABASE_URL / DATA_DIR / RHYPEDB_DATA_DIR at a fresh temp dir so each
#   run starts clean and never touches the developer's real data.
# - Serves the prebuilt SPA from plotweb-web/dist on :3000.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$REPO_ROOT"

# Build the frontend if the dist is missing OR any source is newer than it.
#
# Reusing the dist unconditionally (which this did) is worse than slow: a frontend
# change is invisible to the whole suite, so specs written to catch a client bug pass
# against the client that still has it. That is not a hypothetical — it hid the fix for
# the double-writer bug for two runs, and would have hidden the bug itself.
#
# `PLOTWEB_E2E_PERF=1` (`npm run test:perf`, e2e/perf/) serves a release build with the
# P10a harness compiled in (`--features perf-harness`) from its own `dist-perf/`, so the
# suite's `dist/` never carries it.
DIST="dist"
TRUNK_ARGS=()
if [[ -n "${PLOTWEB_E2E_PERF:-}" ]]; then
  DIST="dist-perf"
  TRUNK_ARGS=(--release --features perf-harness --dist dist-perf)
fi
NEWER=""
if [[ -f "plotweb-web/${DIST}/index.html" ]]; then
  NEWER="$(find plotweb-web/src plotweb-web/index.html plotweb-web/sw.js plotweb-web/Cargo.toml \
    crates -newer "plotweb-web/${DIST}/index.html" -print -quit 2>/dev/null || true)"
fi
if [[ ! -f "plotweb-web/${DIST}/index.html" || -n "$NEWER" ]]; then
  # `${a[@]+"${a[@]}"}`: an empty array under `set -u` aborts bash before 4.4.
  echo "[e2e] building frontend (trunk build ${TRUNK_ARGS[*]+${TRUNK_ARGS[*]}})…"
  (cd plotweb-web && trunk build ${TRUNK_ARGS[@]+"${TRUNK_ARGS[@]}"})
fi
if [[ -n "${PLOTWEB_E2E_PERF:-}" ]]; then
  # Served as /p10a-harness.txt: how the perf specs tell this build from `dist/`.
  echo perf-harness > "plotweb-web/${DIST}/p10a-harness.txt"
fi

echo "[e2e] building server…"
cargo build -p plotweb-server

# Fresh, isolated state for this run.
E2E_STATE="$(mktemp -d "${TMPDIR:-/tmp}/plotweb-e2e.XXXXXX")"
trap 'rm -rf "$E2E_STATE"' EXIT

export DATABASE_URL="sqlite:${E2E_STATE}/plotweb.db"
export DATA_DIR="${E2E_STATE}/books"
export RHYPEDB_DATA_DIR="${E2E_STATE}/rhypedb"
export DIST_DIR="${REPO_ROOT}/plotweb-web/${DIST}"
# The canonical CRDT store belongs in the throwaway state too. Left unset it defaults
# to `data/crdt` under the repo, so runs would inherit each other's canonical documents
# — which for sync tests is the difference between a fresh device and one that has
# synced before.
export PLOTWEB_CRDT_DIR="${E2E_STATE}/crdt"

# The switches. Left alone, a server has every book project-backed with its binder on
# (docs/phase-p7-binder.md, P7d), and that is what the suite runs against: none of the
# three variables is set, whatever this shell happens to export.
unset PLOTWEB_CUTOVER_BOOKS PLOTWEB_PROJECTS_BOOKS PLOTWEB_BINDER_BOOKS PLOTWEB_F6
case "${PLOTWEB_E2E_MODE:-}" in
  "")
    # Makes a second manuscript in one step (tests/legacy-device.ts; the UI can too since P9d).
    cargo build -p plotweb-crdt --example legacy_edit
    ;;
  flips)
    # `npm run test:flips`: books are moved between their old document and their project,
    # and the binder switched off, through two files in the state dir, re-read when they
    # change (tests/switches.ts). At first no book is a project.
    echo off > "${E2E_STATE}/projects-books"
    echo "*" > "${E2E_STATE}/binder-books"
    # Makes the edits an older build would have left on a device (tests/legacy-device.ts).
    cargo build -p plotweb-crdt --example legacy_edit
    export PLOTWEB_PROJECTS_BOOKS="@${E2E_STATE}/projects-books"
    export PLOTWEB_BINDER_BOOKS="@${E2E_STATE}/binder-books"
    ;;
  git)
    # `npm run test:git`: a server from before the books left git. No book can have a
    # project here, so none can have the binder: each must open to read (no-binder.spec.ts).
    export PLOTWEB_CUTOVER_BOOKS=off PLOTWEB_F6=off
    ;;
  *) echo "[e2e] unknown PLOTWEB_E2E_MODE '${PLOTWEB_E2E_MODE}'" >&2; exit 2 ;;
esac

# The upgrade gate (phase P, P0) reads its rules from a file in the state dir, re-read
# whenever it changes: absent means off, so every spec runs ungated unless it writes
# `<book id>=<schema>` there (upgrade-gate.spec.ts), and it can lift the gate again
# without a restart.
export PLOTWEB_REQUIRE_SCHEMA="@${E2E_STATE}/require-schema"

# Who may read the reports users send: ids from a file in the state dir, absent (nobody)
# unless a spec writes it (reports.spec.ts).
export PLOTWEB_INBOX_ACCOUNTS="@${E2E_STATE}/inbox-accounts"

# Publish the state directory so a spec can reach the stores behind the server.
# A test that has to corrupt a canonical document — to prove the server survives one it
# cannot read — has no other way to find it, and guessing `data/crdt` would quietly
# operate on the developer's own store instead.
echo "${E2E_STATE}" > "${REPO_ROOT}/e2e/.e2e-state"
trap 'rm -rf "$E2E_STATE"; rm -f "${REPO_ROOT}/e2e/.e2e-state"' EXIT

echo "[e2e] starting server on :3000 (state: ${E2E_STATE})"
exec cargo run -q -p plotweb-server
