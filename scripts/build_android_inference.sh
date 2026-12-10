#!/usr/bin/env bash
set -euo pipefail

if [[ $# -lt 2 || $# -gt 3 ]]; then
  printf 'Usage: %s LLAMA_CPP_SOURCE ANDROID_NDK [aarch64-linux-android|x86_64-linux-android]\n' "${0##*/}" >&2
  exit 2
fi

app="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)"
ndk="$(cd -- "$2" && pwd -P)"
if [[ ! -f "$ndk/build/cmake/android.toolchain.cmake" || ! -f "$ndk/NOTICE.toolchain" ]]; then
  printf 'Use a complete Android NDK directory containing build/cmake/android.toolchain.cmake.\n' >&2
  exit 2
fi

targets=(aarch64-linux-android x86_64-linux-android)
case "${3:-}" in
  '') ;;
  aarch64-linux-android|x86_64-linux-android) targets=("$3") ;;
  *) printf 'Unsupported Android target: %s\n' "$3" >&2; exit 2 ;;
esac

source "$app/native/inference/build_support.sh"
prepare_inference_source "$1"

for target in "${targets[@]}"; do
  case "$target" in
    aarch64-linux-android) abi=arm64-v8a ;;
    x86_64-linux-android) abi=x86_64 ;;
  esac
  build="$output/android/$target"
  cmake -S "$app/native/inference" -B "$build" -G Ninja \
    -DCMAKE_BUILD_TYPE=Release -DCMAKE_POLICY_VERSION_MINIMUM=3.5 \
    -DCMAKE_TOOLCHAIN_FILE="$ndk/build/cmake/android.toolchain.cmake" \
    -DANDROID_ABI="$abi" -DANDROID_PLATFORM=android-30 -DANDROID_STL=c++_static \
    -DLLAMA_CPP_SOURCE="$llama_source"
  cmake --build "$build" --parallel "$jobs" --target typologue_gguf_link_check
  copy_inference_licenses "$build"
  install -m 0644 "$ndk/NOTICE.toolchain" "$build/licenses/android-ndk-toolchain.txt"
  printf 'Android GGUF provider: %s/libtypologue_gguf.a\n' "$build"
done
