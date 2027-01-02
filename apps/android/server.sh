#!/bin/sh
# Builds the server the app starts on the phone, and prints where it is:
#
#     ANDROID_NDK=/path/to/android-ndk ./server.sh arm64-v8a    (or x86_64)
#     ./server.sh x86_64 linux
#
# The first needs Android's NDK and the target of Rust (`rustup target add aarch64-linux-android`
# or `x86_64-linux-android`), on Linux or macOS. The second does without both: it builds with the
# C library of ordinary Linux, as a static program, for the emulator only. It has to run on Linux
# with GCC, and the server it makes cannot look up names on the internet.
set -e
cd "$(dirname "$0")"
HERE="$PWD"
cd ../..
OUT="${CARGO_TARGET_DIR:-$PWD/target}"
case "$1" in
    arm64-v8a) TARGET=aarch64-linux-android ;;
    x86_64) TARGET=x86_64-linux-android ;;
    *) echo "arm64-v8a or x86_64?"; exit 1 ;;
esac
if [ "$2" = linux ]; then
    [ "$1" = x86_64 ] || { echo "without the NDK only x86_64"; exit 1; }
    TARGET=x86_64-unknown-linux-gnu
    mkdir -p "$OUT"
    gcc -D_GNU_SOURCE -Wall -O2 -fPIC -fno-stack-protector -fcf-protection=none \
        -c "$HERE/server/start_x86_64.c" -o "$OUT/phone_start.o"
    # (Cargo does not know of that file: what it is linked with has to be built anew.)
    touch crates/glb-server/src/main.rs
    RUSTFLAGS="-C target-feature=+crt-static -C strip=symbols" cargo rustc --release --locked \
        --target "$TARGET" -p glb-server --bin glb-server -- \
        -C "link-arg=$OUT/phone_start.o" -C "link-arg=-Wl,-e,phone_start,--wrap=__clone3"
else
    : "${ANDROID_NDK:?set ANDROID_NDK to the folder of the NDK, or say linux}"
    TOOLS="$(echo "$ANDROID_NDK"/toolchains/llvm/prebuilt/*/bin)"
    NAME="$(echo "$TARGET" | tr a-z- A-Z_)"
    # 26: Android 8, the oldest the app runs on.
    export "CC_$(echo "$TARGET" | tr - _)=$TOOLS/${TARGET}26-clang"
    export "AR_$(echo "$TARGET" | tr - _)=$TOOLS/llvm-ar"
    export "CARGO_TARGET_${NAME}_LINKER=$TOOLS/${TARGET}26-clang"
    # Phones with memory pages of 16 KB take only programs laid out for them.
    export "CARGO_TARGET_${NAME}_RUSTFLAGS=-C strip=symbols -C link-arg=-Wl,-z,max-page-size=16384"
    cargo build --release --locked --target "$TARGET" -p glb-server
fi
echo "$OUT/$TARGET/release/glb-server"
