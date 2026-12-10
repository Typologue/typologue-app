#!/usr/bin/env bash
set -euo pipefail

if [[ $# -lt 2 || $# -gt 3 ]]; then
  printf 'Usage: %s CTRANSLATE2_SOURCE SENTENCEPIECE_SOURCE [aarch64-apple-ios|aarch64-apple-ios-sim|x86_64-apple-ios]\n' "${0##*/}" >&2
  exit 2
fi

app="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)"
target="${3:-aarch64-apple-ios}"
deployment=15.0
case "$target" in
  aarch64-apple-ios)
    sdk_name=iphoneos
    sdk_path="${TYPOLOGUE_IPHONEOS_SDK:-}"
    architecture=arm64
    clang_target="arm64-apple-ios$deployment"
    ;;
  aarch64-apple-ios-sim|x86_64-apple-ios)
    sdk_name=iphonesimulator
    sdk_path="${TYPOLOGUE_IPHONESIMULATOR_SDK:-}"
    architecture=x86_64
    [[ "$target" != aarch64-apple-ios-sim ]] || architecture=arm64
    clang_target="$architecture-apple-ios$deployment-simulator"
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

cross_options=(-DCMAKE_TRY_COMPILE_TARGET_TYPE=STATIC_LIBRARY)
if [[ -n "${TYPOLOGUE_IOS_LLVM_BIN:-}" ]]; then
  llvm_bin="$(cd -- "$TYPOLOGUE_IOS_LLVM_BIN" && pwd -P)"
  cc="$llvm_bin/clang"
  cxx="$llvm_bin/clang++"
  ar="$llvm_bin/llvm-ar"
  ranlib="$llvm_bin/llvm-ranlib"
  strip="$llvm_bin/llvm-strip"
  archive_tool="$llvm_bin/llvm-libtool-darwin"
  if [[ ! -x "$llvm_bin/ld64.lld" ]]; then
    printf 'Use an LLVM toolchain that includes ld64.lld for iOS cross-compilation.\n' >&2
    exit 2
  fi
  cross_options+=(-DCMAKE_EXE_LINKER_FLAGS=-fuse-ld=lld)
else
  cc="$(xcrun --sdk "$sdk_name" --find clang)"
  cxx="$(xcrun --sdk "$sdk_name" --find clang++)"
  ar="$(xcrun --sdk "$sdk_name" --find ar)"
  ranlib="$(xcrun --sdk "$sdk_name" --find ranlib)"
  strip="$(xcrun --sdk "$sdk_name" --find strip)"
  archive_tool="$(xcrun --sdk "$sdk_name" --find libtool)"
fi
for tool in "$cc" "$cxx" "$ar" "$ranlib" "$strip" "$archive_tool"; do
  if [[ ! -x "$tool" ]]; then
    printf 'The iOS toolchain is missing an executable at %s.\n' "$tool" >&2
    exit 2
  fi
done

source "$app/native/translation/build_support.sh"
prepare_translation_sources "$1" "$2"

build="$output/ios/$target"
cmake -S "$app/native/translation" -B "$build" -G Ninja \
  -DCMAKE_BUILD_TYPE=Release -DCMAKE_POLICY_VERSION_MINIMUM=3.5 \
  -DCMAKE_SYSTEM_NAME=iOS -DCMAKE_OSX_SYSROOT="$sdk_path" \
  -DCMAKE_OSX_ARCHITECTURES="$architecture" -DCMAKE_OSX_DEPLOYMENT_TARGET="$deployment" \
  -DCMAKE_C_COMPILER="$cc" -DCMAKE_CXX_COMPILER="$cxx" \
  -DCMAKE_C_COMPILER_TARGET="$clang_target" -DCMAKE_CXX_COMPILER_TARGET="$clang_target" \
  -DCMAKE_AR="$ar" -DCMAKE_RANLIB="$ranlib" -DCMAKE_STRIP="$strip" -DCMAKE_LIBTOOL="$archive_tool" \
  -DCTRANSLATE2_SOURCE="$ct2" -DSENTENCEPIECE_SOURCE="$spm" \
  -DSPM_PROTOC_EXECUTABLE="$protoc" -DSPM_FLATC_EXECUTABLE="$flatc" \
  "${cross_options[@]}"
copy_translation_licenses "$build"
cmake --build "$build" --parallel "$jobs" --target typologue_mobile_translation_link_check
printf 'iOS translation provider: %s/libtypologue_mobile_translation.a\n' "$build"
