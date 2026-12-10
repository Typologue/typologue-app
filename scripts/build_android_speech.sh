#!/usr/bin/env bash
set -euo pipefail

if [[ $# -lt 2 || $# -gt 3 ]]; then
  printf 'Usage: %s SHERPA_ONNX_SOURCE ANDROID_NDK [aarch64-linux-android|x86_64-linux-android]\n' "${0##*/}" >&2
  exit 2
fi

app="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)"
ndk="$(cd -- "$2" && pwd -P)"
toolchains=("$ndk"/toolchains/llvm/prebuilt/*)
if [[ "${#toolchains[@]}" != 1 || ! -x "${toolchains[0]}/bin/llvm-ar" ]]; then
  printf 'Use an Android NDK directory containing an LLVM host toolchain.\n' >&2
  exit 2
fi
toolchain="${toolchains[0]}"
tools="$toolchain/bin"

targets=(aarch64-linux-android x86_64-linux-android)
case "${3:-}" in
  '') ;;
  aarch64-linux-android|x86_64-linux-android) targets=("$3") ;;
  *) printf 'Unsupported Android target: %s\n' "$3" >&2; exit 2 ;;
esac

source "$app/native/speech/build_support.sh"
prepare_speech_source "$1"

upstream="$output/upstream"
mkdir -p -- "$upstream"
ort_version=1.17.1
ort_source_url="https://raw.githubusercontent.com/microsoft/onnxruntime/v$ort_version"
ort_release_url="https://github.com/csukuangfj/onnxruntime-libs/releases/download/v$ort_version"
abi_symbol=typologue_render_neural_speech

checksum() {
  if command -v sha256sum >/dev/null; then
    sha256sum "$1" | cut -d ' ' -f 1
  else
    shasum -a 256 "$1" | cut -d ' ' -f 1
  fi
}

fetch_asset() (
  local url="$1" destination="$2" hash="$3" download
  if [[ -f "$destination" && "$(checksum "$destination")" == "$hash" ]]; then
    return
  fi
  download="$(mktemp "$upstream/.download-XXXXXXXX")"
  trap 'rm -f -- "$download"' EXIT
  curl --fail --location --silent --show-error --retry 2 --output "$download" "$url"
  if [[ "$(checksum "$download")" != "$hash" ]]; then
    printf 'SHA-256 mismatch for %s.\n' "$url" >&2
    exit 1
  fi
  mv -f -- "$download" "$destination"
)

fetch_asset "$ort_source_url/LICENSE" "$upstream/onnxruntime-$ort_version-LICENSE" \
  2f07c72751aed99790b8a4869cf2311df85a860b22ded05fa22803587a48922c
fetch_asset "$ort_source_url/ThirdPartyNotices.txt" "$upstream/onnxruntime-$ort_version-ThirdPartyNotices.txt" \
  4f9e2bb7b4b407d710a68168615bbc6f70e3d7cc8ba9410fb6c65d92fa71accf

copy_licenses() {
  local destination="$1" deps="$2/_deps"
  mkdir -p -- "$destination"
  install -m 0644 "$speech_source/LICENSE" "$destination/sherpa-onnx.txt"
  install -m 0644 "$upstream/onnxruntime-$ort_version-LICENSE" "$destination/onnxruntime.txt"
  install -m 0644 "$upstream/onnxruntime-$ort_version-ThirdPartyNotices.txt" "$destination/onnxruntime-third-party.txt"
  install -m 0644 "$ndk/NOTICE.toolchain" "$destination/android-ndk-toolchain.txt"
  install -m 0644 "$deps/kaldi_decoder-src/LICENSE" "$destination/kaldi-decoder.txt"
  install -m 0644 "$deps/kaldi_native_fbank-src/LICENSE" "$destination/kaldi-native-fbank.txt"
  install -m 0644 "$deps/kaldifst-src/LICENSE" "$destination/kaldifst.txt"
  install -m 0644 "$deps/kissfft-src/COPYING" "$destination/kissfft.txt"
  install -m 0644 "$deps/openfst-src/COPYING" "$destination/openfst.txt"
  install -m 0644 "$deps/simple-sentencepiece-src/LICENSE" "$destination/simple-sentencepiece.txt"
  for license in "$deps/eigen-src"/COPYING.*; do
    install -m 0644 "$license" "$destination/eigen-${license##*.}.txt"
  done
}

private_runtime_symbols() {
  "$tools/llvm-nm" --defined-only --extern-only --format=just-symbols "$1" | \
    awk '/^[^[:space:]:]+$/ && !/^typologue_android_speech_/ &&
         (/6google8protobuf|11flatbuffers|11flexbuffers/ || /^(cpuinfo|clog)_/)'
}

build_target() (
  local target="$1" abi hash asset ort build destination stage lib cxx_runtime input index
  case "$target" in
    aarch64-linux-android)
      abi=arm64-v8a
      hash=0df0fecaecc3cdbe68fbc8a604710dcd50acd5d3413765fb8ad77f24b96af904
      ;;
    x86_64-linux-android)
      abi=x86_64
      hash=f0e40438e1cccdd862eff02f9a4c5ef56d51789f764156a50fb2eecea64dadac
      ;;
  esac

  asset="onnxruntime-android-$abi-static_lib-$ort_version"
  ort="$upstream/$asset"
  fetch_asset "$ort_release_url/$asset.zip" "$upstream/$asset.zip" "$hash"
  if [[ ! -f "$ort/lib/libonnxruntime.a" || ! -f "$ort/include/onnxruntime_cxx_api.h" ]]; then
    unzip -oq "$upstream/$asset.zip" -d "$upstream"
  fi

  build="$output/build-android$espeak_suffix/${speech_source##*/}/$target"
  destination="$output/android$espeak_suffix/$target"
  mkdir -p -- "$build" "$destination"
  stage="$(mktemp -d "$build/.publish-XXXXXXXX")"
  trap 'rm -rf -- "$stage"' EXIT

  # Sherpa enables NNAPI at API 27, and the upstream CPU archive lacks NNAPI headers.
  SHERPA_ONNXRUNTIME_INCLUDE_DIR="$ort/include" SHERPA_ONNXRUNTIME_LIB_DIR="$ort/lib" \
    cmake -S "$speech_source" -B "$build" -G Ninja \
      -DCMAKE_BUILD_TYPE=Release -DCMAKE_POLICY_VERSION_MINIMUM=3.5 \
      -DCMAKE_POSITION_INDEPENDENT_CODE=ON -DCMAKE_C_FLAGS=-g0 -DCMAKE_CXX_FLAGS=-g0 \
      -DCMAKE_TOOLCHAIN_FILE="$ndk/build/cmake/android.toolchain.cmake" \
      -DANDROID_ABI="$abi" -DANDROID_PLATFORM=android-21 -DANDROID_STL=c++_static \
      -DBUILD_SHARED_LIBS=OFF -DSHERPA_ONNX_ENABLE_C_API=ON -DSHERPA_ONNX_ENABLE_TTS=ON \
      -DSHERPA_ONNX_ENABLE_BINARY=OFF -DSHERPA_ONNX_ENABLE_JNI=OFF \
      -DSHERPA_ONNX_ENABLE_PORTAUDIO=OFF -DSHERPA_ONNX_ENABLE_WEBSOCKET=OFF \
      -DSHERPA_ONNX_ENABLE_SPEAKER_DIARIZATION=OFF \
      -DTYPOLOGUE_ENABLE_ESPEAK="$espeak_cmake"
  cmake --build "$build" --parallel "$jobs" --target sherpa-onnx-core

  prepare_espeak_bridge "$build"
  "$tools/${target}30-clang++" -std=c++17 -O2 -DNDEBUG -fPIC -ffunction-sections -fdata-sections \
    -I "$speech_source" "${espeak_compile[@]}" -c "$app/native/speech/bridge.cc" -o "$stage/bridge.o"
  "$tools/llvm-strip" --strip-debug -o "$stage/onnxruntime.a" "$ort/lib/libonnxruntime.a"
  cxx_runtime="$toolchain/sysroot/usr/lib/$target"
  lib="$build/lib"
  local espeak_libraries=() link_symbols=('-Wl,--undefined=typologue_render_neural_speech')
  if [[ -n "$espeak_suffix" ]]; then
    espeak_libraries=("$lib/libpiper_phonemize.a" "$lib/libespeak-ng.a" "$lib/libucd.a")
    link_symbols+=('-Wl,--undefined=typologue_render_neural_speech_espeak')
  fi

  # Keep the original objects and their unwind tables. ONNX Runtime and the
  # translation provider use different copies of several third-party libraries.
  (
    cd -- "$stage"
    index=0
    {
      printf 'CREATE unisolated.a\nADDMOD bridge.o\n'
      for input in \
        "$lib/libsherpa-onnx-core.a" "$lib/libkaldi-decoder-core.a" "$lib/libsherpa-onnx-kaldifst-core.a" \
        "$lib/libsherpa-onnx-fstfar.a" "$lib/libsherpa-onnx-fst.a" "$lib/libkaldi-native-fbank-core.a" \
        "$lib/libkissfft-float.a" "$lib/libssentencepiece_core.a" "$stage/onnxruntime.a" \
        "$cxx_runtime/libc++_static.a" "$cxx_runtime/libc++abi.a" "${espeak_libraries[@]}"; do
        index=$((index + 1))
        ln -s -- "$input" "dependency-$index.a"
        printf 'ADDLIB dependency-%s.a\n' "$index"
      done
      printf 'SAVE\nEND\n'
    } | "$tools/llvm-ar" -M
  )
  private_runtime_symbols "$stage/unisolated.a" | LC_ALL=C sort -u | \
    awk '{ print $0, "typologue_android_speech_" $0 }' > "$stage/private-symbols.txt"
  if [[ ! -s "$stage/private-symbols.txt" ]]; then
    printf 'No private ONNX Runtime symbols were found in the speech archive.\n' >&2
    exit 1
  fi
  "$tools/llvm-objcopy" --redefine-syms "$stage/private-symbols.txt" \
    "$stage/unisolated.a" "$stage/libtypologue_mobile_speech.a"
  private_runtime_symbols "$stage/libtypologue_mobile_speech.a" > "$stage/unrenamed-symbols.txt"
  if [[ -s "$stage/unrenamed-symbols.txt" ]]; then
    printf 'The speech archive still exports private ONNX Runtime symbols.\n' >&2
    exit 1
  fi
  "$tools/llvm-ar" p "$stage/libtypologue_mobile_speech.a" bridge.o > "$stage/archived-bridge.o"
  if ! "$tools/llvm-readelf" -SW "$stage/archived-bridge.o" | \
    awk '/] \.eh_frame[[:space:]]/ { found = 1 } END { exit !found }'; then
    printf 'The speech bridge archive member has no unwind table for %s.\n' "$target" >&2
    exit 1
  fi

  "$tools/${target}30-clang" -shared -Wl,--no-undefined,-z,max-page-size=16384 \
    "${link_symbols[@]}" "$stage/libtypologue_mobile_speech.a" \
    -landroid -llog -lm -ldl -o "$stage/speech-link-check.so"
  "$tools/llvm-nm" -g --defined-only "$stage/speech-link-check.so" | \
    awk -v symbol="$abi_symbol" '$NF == symbol { found = 1 } END { exit !found }'
  "$tools/llvm-readelf" -lW "$stage/speech-link-check.so" | \
    awk '$1 == "LOAD" { found = 1; if (tolower($NF) != "0x4000") bad = 1 } END { exit !found || bad }'

  cat > "$stage/speech-abi-check.c" <<'C'
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

extern int32_t typologue_render_neural_speech(const char *, const char *, const char *, const char *,
                                             uint8_t *, size_t, size_t *, uint32_t *, uint32_t);

int main(int argc, char **argv) {
  if (argc != 5) {
    fprintf(stderr, "Usage: %s MODEL TOKENS LEXICON TIMEOUT_MS\n", argv[0]);
    return 3;
  }
  static uint8_t pcm[1024 * 1024];
  size_t written = 0;
  uint32_t rate = 0;
  unsigned long timeout = strtoul(argv[4], NULL, 10);
  if (timeout > UINT32_MAX) return 3;
  int status = typologue_render_neural_speech(argv[1], argv[2], argv[3], "Hello there.",
                                             pcm, sizeof(pcm), &written, &rate, (uint32_t)timeout);
  printf("status=%d pcm_bytes=%zu rate=%u\n", status, written, rate);
  return status;
}
C
  "$tools/${target}30-clang" -O2 -Wl,--no-undefined,-z,max-page-size=16384,--strip-all \
    "$stage/speech-abi-check.c" "$stage/libtypologue_mobile_speech.a" \
    -landroid -llog -lm -ldl -o "$stage/speech-abi-check"

  copy_licenses "$destination/licenses" "$build"
  copy_espeak_notices "$build" "$destination/licenses"
  mkdir -p -- "$destination/include/sherpa-onnx/c-api"
  install -m 0644 "$speech_source/sherpa-onnx/c-api/c-api.h" "$destination/include/sherpa-onnx/c-api/c-api.h"
  mv -f -- "$stage/libtypologue_mobile_speech.a" "$destination/libtypologue_mobile_speech.a"
  if [[ -n "$espeak_suffix" ]]; then
    touch "$destination/espeak.enabled"
  fi
  mv -f -- "$stage/speech-link-check.so" "$build/speech-link-check.so"
  mv -f -- "$stage/speech-abi-check" "$build/speech-abi-check"
  printf 'Android speech provider: %s/libtypologue_mobile_speech.a\n' "$destination"
)

for target in "${targets[@]}"; do
  build_target "$target"
done
