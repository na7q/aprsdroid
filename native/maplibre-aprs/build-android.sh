#!/usr/bin/env bash
set -euo pipefail
out=${1:?missing output directory}
ndk=${VARA_ANDROID_NDK_HOME:-${ANDROID_NDK_HOME:-${ANDROID_NDK_ROOT:-}}}
if [[ -z "$ndk" ]]; then
    echo "Set ANDROID_NDK_HOME or VARA_ANDROID_NDK_HOME to build the MapLibre APRS layer." >&2
    exit 1
fi
for abi in armeabi-v7a arm64-v8a x86 x86_64; do
    case "$abi" in
        armeabi-v7a) target=armv7a-linux-androideabi ;;
        arm64-v8a) target=aarch64-linux-android ;;
        x86) target=i686-linux-android ;;
        x86_64) target=x86_64-linux-android ;;
    esac
    mkdir -p "$out/$abi"
    "$ndk/toolchains/llvm/prebuilt/linux-x86_64/bin/${target}21-clang++" \
        -std=c++17 -O2 -fPIC -shared -static-libstdc++ -Wl,--exclude-libs,ALL \
        -Wl,-z,max-page-size=16384 "$(dirname "$0")/overlay.cpp" \
        -lGLESv2 -ljnigraphics -o "$out/$abi/libaprsdroid_maplibre.so"
done
