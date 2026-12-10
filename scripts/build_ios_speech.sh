#!/usr/bin/env bash
set -euo pipefail

if [[ $# -lt 1 || $# -gt 2 ]]; then
  printf 'Usage: %s SHERPA_ONNX_CHECKOUT [aarch64-apple-ios|aarch64-apple-ios-sim|x86_64-apple-ios]\n' "${0##*/}" >&2
  exit 2
fi

app="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)"
target="${2:-aarch64-apple-ios}"
deployment=15.0
case "$target" in
  aarch64-apple-ios)
    sdk_name=iphoneos
    sdk_path="${TYPOLOGUE_IPHONEOS_SDK:-}"
    architecture=arm64
    clang_target="arm64-apple-ios$deployment"
    slice=ios-arm64
    runtime_name=libclang_rt.ios.a
    ;;
  aarch64-apple-ios-sim|x86_64-apple-ios)
    sdk_name=iphonesimulator
    sdk_path="${TYPOLOGUE_IPHONESIMULATOR_SDK:-}"
    architecture=arm64
    [[ "$target" != x86_64-apple-ios ]] || architecture=x86_64
    clang_target="$architecture-apple-ios$deployment-simulator"
    slice=ios-arm64_x86_64-simulator
    runtime_name=libclang_rt.iossim.a
    ;;
  *) printf 'Unsupported iOS target: %s\n' "$target" >&2; exit 2 ;;
esac

if [[ -z "$sdk_path" ]]; then
  if ! sdk_path="$(xcrun --sdk "$sdk_name" --show-sdk-path)"; then
    printf 'Install the Xcode %s SDK or set its TYPOLOGUE_IPHONEOS_SDK or TYPOLOGUE_IPHONESIMULATOR_SDK path.\n' "$sdk_name" >&2
    exit 2
  fi
fi
sdk_path="$(cd -- "$sdk_path" && pwd -P)"
if [[ ! -f "$sdk_path/usr/include/sys/cdefs.h" ]] ||
   [[ ! -f "$sdk_path/usr/lib/libSystem.tbd" && ! -f "$sdk_path/usr/lib/libSystem.dylib" ]]; then
  printf 'Use an Apple SDK directory for %s.\n' "$sdk_name" >&2
  exit 2
fi

link_options=(-Wl,-undefined,error)
if [[ -n "${TYPOLOGUE_IOS_LLVM_BIN:-}" ]]; then
  llvm_bin="$(cd -- "$TYPOLOGUE_IOS_LLVM_BIN" && pwd -P)"
  cc="$llvm_bin/clang"
  cxx="$llvm_bin/clang++"
  ar="$llvm_bin/llvm-ar"
  ranlib="$llvm_bin/llvm-ranlib"
  lipo="$llvm_bin/llvm-lipo"
  libtool="$llvm_bin/llvm-libtool-darwin"
  objcopy="$llvm_bin/llvm-objcopy"
  if [[ ! -x "$llvm_bin/ld64.lld" ]]; then
    printf 'Use an LLVM toolchain that includes ld64.lld for iOS cross-compilation.\n' >&2
    exit 2
  fi
  link_options+=(-fuse-ld=lld)
  compiler_runtime="${TYPOLOGUE_IOS_CLANG_RT_DIR:-$sdk_path/usr/lib/clang/lib/darwin}/$runtime_name"
  if [[ -f "$compiler_runtime" ]]; then
    link_options+=("$compiler_runtime")
  fi
else
  cc="$(xcrun --sdk "$sdk_name" --find clang)"
  cxx="$(xcrun --sdk "$sdk_name" --find clang++)"
  ar="$(xcrun --sdk "$sdk_name" --find ar)"
  ranlib="$(xcrun --sdk "$sdk_name" --find ranlib)"
  lipo="$(xcrun --sdk "$sdk_name" --find lipo)"
  libtool="$(xcrun --sdk "$sdk_name" --find libtool)"
  objcopy="${TYPOLOGUE_IOS_LLVM_OBJCOPY:-$(command -v llvm-objcopy || xcrun --find llvm-objcopy 2>/dev/null || true)}"
  if [[ -z "$objcopy" ]]; then
    printf 'Install LLVM and set TYPOLOGUE_IOS_LLVM_OBJCOPY to its bin/llvm-objcopy.\n' >&2
    exit 2
  fi
fi
nm="$(dirname -- "$objcopy")/llvm-nm"
for tool in "$cc" "$cxx" "$ar" "$ranlib" "$lipo" "$libtool" "$objcopy" "$nm"; do
  if [[ ! -x "$tool" ]]; then
    printf 'The iOS toolchain is missing an executable at %s.\n' "$tool" >&2
    exit 2
  fi
done

source "$app/native/speech/build_support.sh"
prepare_speech_source "$1"

build="$output/ios-build$espeak_suffix/$target/${speech_source##*/}"
destination="$output/ios$espeak_suffix/$target"
mkdir -p "$build" "$destination/include/sherpa-onnx/c-api" "$destination/licenses"
temporary="$(mktemp -d "$build/.stage.XXXXXXXX")"
trap 'rm -rf -- "$temporary"' EXIT

check_sha256() {
  printf '%s  %s\n' "$1" "$2" | shasum -a 256 -c - >/dev/null
}

fetch_pinned() {
  local url="$1" checksum="$2" filename="$3"
  if [[ -f "$output/$filename" ]] && check_sha256 "$checksum" "$output/$filename"; then
    return
  fi
  curl --fail --location --retry 2 --silent --show-error "$url" -o "$temporary/$filename"
  check_sha256 "$checksum" "$temporary/$filename"
  mv -f "$temporary/$filename" "$output/$filename"
}

# The upstream release contains the ONNX Runtime 1.17.1 static XCFramework.
# Rebuild Sherpa itself from the patched source above.
asset=sherpa-onnx-v1.12.20-ios.tar.bz2
onnx_xcframework=./build-ios/ios-onnxruntime/1.17.1/onnxruntime.xcframework
onnx="$build/onnxruntime"
if [[ ! -s "$onnx/libonnxruntime.a" || ! -f "$onnx/Headers/onnxruntime_cxx_api.h" ]]; then
  fetch_pinned "https://github.com/k2-fsa/sherpa-onnx/releases/download/v1.12.20/$asset" \
    1afdc4175326411522c575b6774a62b8fd37201cdb8a9850af2faff459b9b145 "$asset"
  tar -xjf "$output/$asset" -C "$temporary" \
    "$onnx_xcframework/Headers" "$onnx_xcframework/$slice/onnxruntime.a"
  mkdir -p "$onnx"
  cp -R "$temporary/$onnx_xcframework/Headers" "$onnx/"
  runtime_archive="$temporary/$onnx_xcframework/$slice/onnxruntime.a"
  if [[ "$slice" == ios-arm64 ]]; then
    cp "$runtime_archive" "$temporary/libonnxruntime.a"
  else
    "$lipo" "$runtime_archive" -thin "$architecture" -output "$temporary/libonnxruntime.a"
  fi
  mv -f "$temporary/libonnxruntime.a" "$onnx/libonnxruntime.a"
fi

SHERPA_ONNXRUNTIME_LIB_DIR="$onnx" SHERPA_ONNXRUNTIME_INCLUDE_DIR="$onnx/Headers" \
  cmake -S "$speech_source" -B "$build" -G Ninja \
    -DCMAKE_BUILD_TYPE=Release -DCMAKE_POLICY_VERSION_MINIMUM=3.5 \
    -DCMAKE_TRY_COMPILE_TARGET_TYPE=STATIC_LIBRARY -DCMAKE_SYSTEM_NAME=iOS \
    -DCMAKE_SYSTEM_PROCESSOR="$architecture" -DCMAKE_OSX_SYSROOT="$sdk_path" \
    -DCMAKE_OSX_ARCHITECTURES="$architecture" -DCMAKE_OSX_DEPLOYMENT_TARGET="$deployment" \
    -DCMAKE_C_COMPILER="$cc" -DCMAKE_CXX_COMPILER="$cxx" \
    -DCMAKE_C_COMPILER_TARGET="$clang_target" -DCMAKE_CXX_COMPILER_TARGET="$clang_target" \
    -DCMAKE_AR="$ar" -DCMAKE_RANLIB="$ranlib" -DBUILD_SHARED_LIBS=OFF \
    -DSHERPA_ONNX_ENABLE_BINARY=OFF \
    -DSHERPA_ONNX_ENABLE_PORTAUDIO=OFF -DSHERPA_ONNX_ENABLE_SPEAKER_DIARIZATION=OFF \
    -DSHERPA_ONNX_ENABLE_WEBSOCKET=OFF \
    -DTYPOLOGUE_ENABLE_ESPEAK="$espeak_cmake"
cmake --build "$build" --parallel "$jobs" --target sherpa-onnx-c-api

prepare_espeak_bridge "$build"
"$cxx" --target="$clang_target" -isysroot "$sdk_path" -std=c++17 -O2 \
  -I "$speech_source" "${espeak_compile[@]}" -c "$app/native/speech/bridge.cc" -o "$temporary/typologue-speech-bridge.o"
archive_name=libtypologue_mobile_speech.a
"$libtool" -static -o "$temporary/unisolated.a" "$temporary/typologue-speech-bridge.o" \
  "$build"/lib/*.a "$onnx/libonnxruntime.a"

private_runtime_symbols() {
  "$nm" --no-llvm-bc --defined-only --extern-only -j "$1" | \
    awk '/^_[^[:space:]:]+$/ && !/^_typologue_ios_speech_/ &&
         (/6google8protobuf|11flatbuffers|11flexbuffers/ || /^_(cpuinfo|clog)_/)'
}

# ONNX Runtime and the translation provider bring incompatible copies of these
# dependencies. Rename definitions and relocations throughout the speech archive.
private_runtime_symbols "$temporary/unisolated.a" | LC_ALL=C sort -u | \
  awk '{ print $0, "_typologue_ios_speech" $0 }' > "$temporary/private-symbols.txt"
if [[ ! -s "$temporary/private-symbols.txt" ]]; then
  printf 'No private ONNX Runtime symbols were found in the speech archive.\n' >&2
  exit 1
fi
"$objcopy" --redefine-syms "$temporary/private-symbols.txt" "$temporary/unisolated.a" "$temporary/$archive_name"
private_runtime_symbols "$temporary/$archive_name" > "$temporary/unrenamed-symbols.txt"
if [[ -s "$temporary/unrenamed-symbols.txt" ]]; then
  printf 'The speech archive still exports private ONNX Runtime symbols.\n' >&2
  exit 1
fi
mv -f "$temporary/$archive_name" "$build/$archive_name"

cat > "$temporary/link-check.c" <<'C'
#include <stddef.h>
#include <stdint.h>

extern int32_t typologue_render_neural_speech(const char *, const char *, const char *, const char *,
                                             uint8_t *, size_t, size_t *, uint32_t *, uint32_t);
#ifdef TYPOLOGUE_ENABLE_ESPEAK
extern int32_t typologue_render_neural_speech_espeak(const char *, const char *, const char *, const char *,
                                                    uint8_t *, size_t, size_t *, uint32_t *, uint32_t);
#endif

int main(int argc, char **argv) {
  if (argc < 4) return 0;
  uint8_t pcm[65536];
  size_t length;
  uint32_t rate;
#ifdef TYPOLOGUE_ENABLE_ESPEAK
  if (argc == 5) {
    return typologue_render_neural_speech_espeak(argv[1], argv[2], argv[3], argv[4],
                                                 pcm, sizeof(pcm), &length, &rate, 12000);
  }
#endif
  return typologue_render_neural_speech(argv[1], argv[2], argv[3], "Hello.",
                                       pcm, sizeof(pcm), &length, &rate, 12000);
}
C
"$cc" --target="$clang_target" -isysroot "$sdk_path" "${espeak_compile[@]}" "$temporary/link-check.c" \
  "$build/$archive_name" "${link_options[@]}" -lc++ \
  -framework Foundation -framework CoreFoundation -framework CoreML \
  -o "$temporary/typologue_mobile_speech_link_check"

notice_base=https://raw.githubusercontent.com/microsoft/onnxruntime/v1.17.1
fetch_pinned "$notice_base/LICENSE" \
  2f07c72751aed99790b8a4869cf2311df85a860b22ded05fa22803587a48922c onnxruntime-v1.17.1-LICENSE
fetch_pinned "$notice_base/ThirdPartyNotices.txt" \
  4f9e2bb7b4b407d710a68168615bbc6f70e3d7cc8ba9410fb6c65d92fa71accf onnxruntime-v1.17.1-ThirdPartyNotices.txt
cp "$output"/onnxruntime-v1.17.1-{LICENSE,ThirdPartyNotices.txt} "$destination/licenses/"
cp "$speech_source/LICENSE" "$destination/licenses/sherpa-onnx-LICENSE"
for dependency in "$build"/_deps/*-src; do
  case "${dependency##*/}" in
    espeak_ng-src|piper_phonemize-src) continue ;;
  esac
  for notice in "$dependency"/{COPYING,LICENSE,NOTICE}*; do
    if [[ -f "$notice" ]]; then
      cp "$notice" "$destination/licenses/${dependency##*/}-${notice##*/}"
    fi
  done
done
copy_espeak_notices "$build" "$destination/licenses"
cp "$speech_source"/sherpa-onnx/c-api/{c-api,cxx-api}.h "$destination/include/sherpa-onnx/c-api/"
mv -f "$temporary/typologue_mobile_speech_link_check" "$destination/typologue_mobile_speech_link_check"
mv -f "$build/$archive_name" "$destination/$archive_name"
if [[ -n "$espeak_suffix" ]]; then
  touch "$destination/espeak.enabled"
fi
printf 'iOS neural speech provider: %s/%s\n' "$destination" "$archive_name"
