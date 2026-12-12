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
NEWER=""
if [[ -f plotweb-web/dist/index.html ]]; then
  NEWER="$(find plotweb-web/src plotweb-web/index.html plotweb-web/Cargo.toml \
    crates -newer plotweb-web/dist/index.html -print -quit 2>/dev/null || true)"
fi
if [[ ! -f plotweb-web/dist/index.html || -n "$NEWER" ]]; then
  echo "[e2e] building frontend (trunk build)…"
  (cd plotweb-web && trunk build)
fi

echo "[e2e] building server…"
cargo build -p plotweb-server

# Fresh, isolated state for this run.
E2E_STATE="$(mktemp -d "${TMPDIR:-/tmp}/plotweb-e2e.XXXXXX")"
trap 'rm -rf "$E2E_STATE"' EXIT

export DATABASE_URL="sqlite:${E2E_STATE}/plotweb.db"
export DATA_DIR="${E2E_STATE}/books"
export RHYPEDB_DATA_DIR="${E2E_STATE}/rhypedb"
export DIST_DIR="${REPO_ROOT}/plotweb-web/dist"
# The canonical CRDT store belongs in the throwaway state too. Left unset it defaults
# to `data/crdt` under the repo, so runs would inherit each other's canonical documents
# — which for sync tests is the difference between a fresh device and one that has
# synced before.
export PLOTWEB_CRDT_DIR="${E2E_STATE}/crdt"

# Cutover is off unless a spec asks for it: `PLOTWEB_E2E_CUTOVER=*` cuts every book
# over. A test creates its book at runtime, so there is no id to name at boot — the
# wildcard is the only way to exercise the cut-over paths from e2e at all.
export PLOTWEB_CUTOVER_BOOKS="${PLOTWEB_E2E_CUTOVER:-}"

# The upgrade gate (phase P, P0) reads its rules from a file in the state dir, re-read
# whenever it changes: absent means off, so every spec runs ungated unless it writes
# `<book id>=<schema>` there (upgrade-gate.spec.ts), and it can lift the gate again
# without a restart.
export PLOTWEB_REQUIRE_SCHEMA="@${E2E_STATE}/require-schema"

# Project-backed books (phase P, P2) the same way: the flagged-book list is a file in the
# state dir, re-read when it changes, absent (nothing flagged, production's default)
# unless a spec writes a book id there (upgrade-gate.spec.ts).
export PLOTWEB_PROJECTS_BOOKS="@${E2E_STATE}/projects-books"
# Production's shape since the P4 flip: every book project-backed from the moment it is
# made. `PLOTWEB_E2E_PROJECTS=1` (with `PLOTWEB_E2E_CUTOVER=*`; projects need cutover)
# flags every book with `*`, so the whole suite runs against project-backed books. The
# specs that flip books on and off through the file skip themselves in this mode.
if [[ -n "${PLOTWEB_E2E_PROJECTS:-}" ]]; then
  export PLOTWEB_PROJECTS_BOOKS="*"
fi

# The binder switch (phase P, P7a/P7c) the same way: a file in the state dir, re-read when
# it changes, absent (no book switched, production's default) unless a spec writes a
# book id there (binder.spec.ts). A named book also needs to be project-backed.
export PLOTWEB_BINDER_BOOKS="@${E2E_STATE}/binder-books"

# Publish the state directory so a spec can reach the stores behind the server.
# A test that has to corrupt a canonical document — to prove the server survives one it
# cannot read — has no other way to find it, and guessing `data/crdt` would quietly
# operate on the developer's own store instead.
echo "${E2E_STATE}" > "${REPO_ROOT}/e2e/.e2e-state"
trap 'rm -rf "$E2E_STATE"; rm -f "${REPO_ROOT}/e2e/.e2e-state"' EXIT

echo "[e2e] starting server on :3000 (state: ${E2E_STATE})"
exec cargo run -q -p plotweb-server
