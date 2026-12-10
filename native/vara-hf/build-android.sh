#!/usr/bin/env bash
set -euo pipefail

native_dir="$(cd "$(dirname "$0")" && pwd)"
output_dir="${1:?Pass the output directory for Android JNI libraries}"
: "${VARA_ANDROID_NDK_HOME:?Set VARA_ANDROID_NDK_HOME to the Android NDK installation}"

toolchains=("$VARA_ANDROID_NDK_HOME"/toolchains/llvm/prebuilt/*)
bin="${toolchains[0]}/bin"
export PATH="$bin:$PATH"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$native_dir/target}"

build_abi() {
    local abi="$1" target="$2" compiler="$3"
    local cargo_target
    cargo_target="$(printf '%s' "$target" | tr '[:lower:]' '[:upper:]')"
    cargo_target="${cargo_target//-/_}"
    local cc_target="${target//-/_}"
    env "CARGO_TARGET_${cargo_target}_LINKER=$bin/$compiler" \
        "CARGO_TARGET_${cargo_target}_RUSTFLAGS=-C link-arg=-Wl,-z,max-page-size=16384" \
        "CC_$cc_target=$bin/$compiler" "AR_$cc_target=$bin/llvm-ar" \
        cargo build --manifest-path "$native_dir/Cargo.toml" --locked --release --target "$target"
    mkdir -p "$output_dir/$abi"
    cp "$CARGO_TARGET_DIR/$target/release/libaprsdroid_vara_hf.so" "$output_dir/$abi/"
}

build_abi arm64-v8a aarch64-linux-android aarch64-linux-android21-clang
build_abi armeabi-v7a armv7-linux-androideabi armv7a-linux-androideabi21-clang
build_abi x86_64 x86_64-linux-android x86_64-linux-android21-clang
build_abi x86 i686-linux-android i686-linux-android21-clang
