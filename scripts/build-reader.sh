#!/usr/bin/env bash
set -euo pipefail

# Build glb-line-reader, the program that reads the LINE app, and put it where the desktop
# bundle takes it from: apps/desktop/binaries/glb-line-reader-<target>[.exe].
#
# Usage: ./scripts/build-reader.sh [target]
#   target: a Rust target triple, or `universal-apple-darwin` for both kinds of Mac in one file.
#           Default: the target of this machine.
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"
OUT_DIR="apps/desktop/binaries"
mkdir -p "$OUT_DIR"

HOST="$(rustc -vV | sed -n 's/^host: //p')"
TARGET="${1:-$HOST}"

if [[ "$TARGET" == "universal-apple-darwin" ]]; then
  for arch in aarch64-apple-darwin x86_64-apple-darwin; do
    cargo build --release --locked -p glb-line-reader --target "$arch"
    # The app is compiled once for each kind of Mac, and each time asks for the reader of that
    # kind. Only the bundle takes the one for both.
    cp "target/$arch/release/glb-line-reader" "$OUT_DIR/glb-line-reader-$arch"
  done
  lipo -create -output "$OUT_DIR/glb-line-reader-universal-apple-darwin" \
    target/aarch64-apple-darwin/release/glb-line-reader \
    target/x86_64-apple-darwin/release/glb-line-reader
  echo "Built $OUT_DIR/glb-line-reader-universal-apple-darwin"
  exit 0
fi

EXT=""
[[ "$TARGET" == *windows* ]] && EXT=".exe"
if [[ "$TARGET" == "$HOST" ]]; then
  cargo build --release --locked -p glb-line-reader
  BUILT="target/release/glb-line-reader$EXT"
else
  cargo build --release --locked -p glb-line-reader --target "$TARGET"
  BUILT="target/$TARGET/release/glb-line-reader$EXT"
fi
cp "$BUILT" "$OUT_DIR/glb-line-reader-$TARGET$EXT"
echo "Built $OUT_DIR/glb-line-reader-$TARGET$EXT"
