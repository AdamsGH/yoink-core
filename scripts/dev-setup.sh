#!/usr/bin/env bash
# One-time host setup for the Vite dev server.
#
# Why this script and not `npm install` directly:
#  - frontend/node_modules can be left root-owned by a prior container run
#    (build, shadcn, tsc); npm refuses to overwrite root-owned files from a
#    non-root user. We chown FIRST, then install.
#  - Stale .vite cache from a previous run on a different Vite version
#    breaks HMR; rm before install.

set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

sudo chown -R "$(id -u):$(id -g)" frontend/node_modules 2>/dev/null || true
rm -rf frontend/node_modules/.vite

( cd frontend && npm install )

echo "Dev setup complete. Run: just dev"
