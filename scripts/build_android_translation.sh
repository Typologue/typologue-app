#!/usr/bin/env bash
set -euo pipefail

if [[ $# -lt 3 || $# -gt 4 ]]; then
  printf 'Usage: %s CTRANSLATE2_SOURCE SENTENCEPIECE_SOURCE ANDROID_NDK [x86_64-linux-android|aarch64-linux-android]\n' "${0##*/}" >&2
  exit 2
fi

app="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)"
ndk="$(cd -- "$3" && pwd -P)"

if [[ ! -f "$ndk/build/cmake/android.toolchain.cmake" ]]; then
  printf 'Use an Android NDK directory containing build/cmake/android.toolchain.cmake.\n' >&2
  exit 2
fi

targets=(x86_64-linux-android aarch64-linux-android)
case "${4:-}" in
  '') ;;
  x86_64-linux-android|aarch64-linux-android) targets=("$4") ;;
  *) printf 'Unsupported Android target: %s\n' "$4" >&2; exit 2 ;;
esac

source "$app/native/translation/build_support.sh"
prepare_translation_sources "$1" "$2"

for target in "${targets[@]}"; do
  case "$target" in
    x86_64-linux-android) abi=x86_64 ;;
    aarch64-linux-android) abi=arm64-v8a ;;
  esac
  build="$output/android/$target"
  cmake -S "$app/native/translation" -B "$build" -G Ninja \
    -DCMAKE_BUILD_TYPE=Release -DCMAKE_POLICY_VERSION_MINIMUM=3.5 \
    -DCMAKE_TOOLCHAIN_FILE="$ndk/build/cmake/android.toolchain.cmake" \
    -DANDROID_ABI="$abi" -DANDROID_PLATFORM=android-30 -DANDROID_STL=c++_static \
    -DCTRANSLATE2_SOURCE="$ct2" -DSENTENCEPIECE_SOURCE="$spm" \
    -DSPM_PROTOC_EXECUTABLE="$protoc" -DSPM_FLATC_EXECUTABLE="$flatc"
  copy_translation_licenses "$build"
  install -m 0644 -- "$ndk/NOTICE.toolchain" "$build/licenses/android-ndk-toolchain.txt"
  cmake --build "$build" --parallel "$jobs" --target typologue_mobile_translation_link_check
  printf 'Android translation provider: %s/libtypologue_mobile_translation.a\n' "$build"
done
