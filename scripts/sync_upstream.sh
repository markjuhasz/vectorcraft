#!/usr/bin/env bash
# Rebase this fork's feature branch onto the latest official VectorCraft.
#
#   scripts/sync_upstream.sh [feature-branch]     (default: feat/artboard-tool-and-comfy-bridge)
#
# Remotes: `origin` is the fork, `upstream` the official repository (added when missing).
# `upstream-main` is a plain mirror of upstream/main: never commit to it.
# Stops on a dirty tree or a rebase conflict; resolve, `git rebase --continue`, then run again.
set -euo pipefail

UPSTREAM_URL="${VECTORCRAFT_UPSTREAM_URL:-https://github.com/storytold/vectorcraft.git}"
FEATURE="${1:-feat/artboard-tool-and-comfy-bridge}"

cd "$(git rev-parse --show-toplevel)"

if [ -n "$(git status --porcelain --untracked-files=no)" ]; then
  echo "sync_upstream: commit or stash your changes first" >&2
  exit 1
fi

if ! git remote get-url upstream >/dev/null 2>&1; then
  echo "sync_upstream: adding upstream remote $UPSTREAM_URL"
  git remote add upstream "$UPSTREAM_URL"
fi

git fetch upstream main
# Point the mirror branch at upstream/main without checking it out.
git branch -f upstream-main upstream/main
if git remote get-url origin >/dev/null 2>&1; then
  git push origin upstream-main --force-with-lease 2>/dev/null || echo "sync_upstream: could not push upstream-main to origin (skipped)"
fi

git checkout "$FEATURE"
if ! git rebase upstream-main; then
  echo "sync_upstream: rebase stopped on a conflict. Fix it, run 'git rebase --continue', then rerun this script." >&2
  exit 1
fi

echo "sync_upstream: cargo check"
cargo check --workspace --all-targets

if [ -d integrations/comfyui-bridge/tests ] && command -v python3 >/dev/null; then
  if python3 -c "import pytest, httpx, websockets, PIL, numpy, pydantic, yaml" 2>/dev/null; then
    (cd integrations/comfyui-bridge && python3 -m pytest -q tests)
  else
    echo "sync_upstream: bridge test deps not installed (pip install -r integrations/comfyui-bridge/requirements-dev.txt); skipped"
  fi
fi

echo "sync_upstream: $FEATURE is on top of $(git rev-parse --short upstream-main). Push with: git push --force-with-lease origin $FEATURE"
