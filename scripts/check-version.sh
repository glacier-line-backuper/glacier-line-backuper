#!/usr/bin/env bash
set -euo pipefail

# Check that every place the app version is written agrees with the workspace version in
# Cargo.toml, and optionally that a release tag matches it.
#
# Usage: ./scripts/check-version.sh [tag]      e.g. ./scripts/check-version.sh v0.1.1

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

# First `"version": "x"` in a JSON file, or the workspace `version = "x"` in Cargo.toml.
json_version() { sed -n 's/^ *"version": *"\([^"]*\)".*/\1/p' "$1" | head -n 1; }

expected="$(sed -n '/^\[workspace\.package\]/,/^\[/s/^version *= *"\([^"]*\)".*/\1/p' Cargo.toml)"
if [[ -z "$expected" ]]; then
  echo "error: no version found under [workspace.package] in Cargo.toml" >&2
  exit 1
fi

status=0
check() {
  local where="$1" found="$2"
  if [[ "$found" != "$expected" ]]; then
    echo "error: $where has version '$found', expected '$expected'" >&2
    status=1
  fi
}

check "apps/desktop/tauri.conf.json" "$(json_version apps/desktop/tauri.conf.json)"
check "web/package.json" "$(json_version web/package.json)"
check "web/package-lock.json" "$(json_version web/package-lock.json)"

if ! grep -A1 '^name = "glb-desktop"$' Cargo.lock | grep -qx "version = \"$expected\""; then
  echo "error: Cargo.lock is not up to date with version '$expected' (run cargo check)" >&2
  status=1
fi

if [[ $# -ge 1 && "$1" != "v$expected" ]]; then
  echo "error: tag '$1' does not match version '$expected' (expected 'v$expected')" >&2
  status=1
fi

if [[ $status -eq 0 ]]; then
  echo "version $expected is consistent"
fi
exit $status
