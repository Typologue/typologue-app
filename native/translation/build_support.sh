# Shared setup for the native mobile translation builds.

require_checkout() {
  local source="$1" version="$2" commit="$3"
  if [[ "$(git -C "$source" rev-parse HEAD)" != "$commit" ]] ||
     [[ -n "$(git -C "$source" status --porcelain)" ]]; then
    printf 'Use a clean %s checkout at %s.\n' "$version" "$commit" >&2
    exit 2
  fi
}

resolve_tool() {
  local program="$1"
  if [[ ! -x "$program" || -d "$program" ]]; then
    printf 'Set the path to an executable host schema generator: %s\n' "$program" >&2
    return 2
  fi
  printf '%s/%s\n' "$(cd -- "$(dirname -- "$program")" && pwd -P)" "${program##*/}"
}

prepare_translation_sources() {
  ct2="$(cd -- "$1" && pwd -P)"
  spm="$(cd -- "$2" && pwd -P)"
  output="${TYPOLOGUE_MOBILE_TRANSLATION_BUILD_DIR:-$app/artifacts/mobile-translation}"
  jobs="${TYPOLOGUE_MOBILE_TRANSLATION_BUILD_JOBS:-4}"
  mkdir -p -- "$output"
  output="$(cd -- "$output" && pwd -P)"

  require_checkout "$ct2" 'CTranslate2 v4.9.2' 270f605ba80d3c4dc5a73e6a40351420b3deab25
  require_checkout "$spm" 'SentencePiece v0.2.3' eafd99cf3b8bfa5101c2c5f42aab2cc39947938d
  submodules="$(git -C "$ct2" submodule status --recursive -- third_party/cpu_features third_party/ruy third_party/spdlog)"
  if [[ -z "$submodules" ]] || [[ "$submodules" =~ (^|$'\n')[-+U] ]]; then
    printf 'Initialize the CTranslate2 CPU submodules with git submodule update --init --recursive -- third_party/cpu_features third_party/ruy third_party/spdlog.\n' >&2
    exit 2
  fi

  host="$output/host"
  protoc="${TYPOLOGUE_SPM_PROTOC:-$host/_deps/protobuf-build/protoc}"
  flatc="${TYPOLOGUE_SPM_FLATC:-$host/_deps/flatbuffers-build/flatc}"
  if [[ -z "${TYPOLOGUE_SPM_PROTOC:-}" || -z "${TYPOLOGUE_SPM_FLATC:-}" ]]; then
    host_targets=()
    [[ -n "${TYPOLOGUE_SPM_PROTOC:-}" ]] || host_targets+=(protoc)
    [[ -n "${TYPOLOGUE_SPM_FLATC:-}" ]] || host_targets+=(flatc)
    cmake -S "$spm" -B "$host" -G Ninja -DCMAKE_BUILD_TYPE=Release \
      -DCMAKE_POLICY_VERSION_MINIMUM=3.5 -DBUILD_SHARED_LIBS=OFF \
      -DSPM_ENABLE_SHARED=OFF -DSPM_ENABLE_TCMALLOC=OFF -DSPM_ENABLE_LITE=OFF \
      -DCMAKE_DISABLE_FIND_PACKAGE_OpenMP=ON
    cmake --build "$host" --parallel "$jobs" --target "${host_targets[@]}"
  fi
  protoc="$(resolve_tool "$protoc")"
  flatc="$(resolve_tool "$flatc")"
  if [[ "$("$protoc" --version)" != 'libprotoc 36.2' ]] ||
     [[ "$("$flatc" --version)" != 'flatc version 25.12.19' ]]; then
    printf 'Use Protobuf protoc 36.2 and the SentencePiece-pinned FlatBuffers flatc 25.12.19.\n' >&2
    exit 2
  fi
}

copy_translation_licenses() {
  local build="$1" licenses="$1/licenses" third_party="$ct2/third_party"
  mkdir -p -- "$licenses"
  install -m 0644 "$ct2/LICENSE" "$licenses/ctranslate2.txt"
  install -m 0644 "$third_party/cpu_features/LICENSE" "$licenses/cpu-features.txt"
  install -m 0644 "$third_party/ruy/LICENSE" "$licenses/ruy.txt"
  install -m 0644 "$third_party/ruy/third_party/cpuinfo/LICENSE" "$licenses/cpuinfo.txt"
  install -m 0644 "$third_party/spdlog/LICENSE" "$licenses/spdlog.txt"
  install -m 0644 "$third_party/spdlog/include/spdlog/fmt/bundled/fmt.license.rst" "$licenses/fmt.txt"
  install -m 0644 "$spm/LICENSE" "$licenses/sentencepiece.txt"
  install -m 0644 "$spm/third_party/darts_clone/LICENSE" "$licenses/darts-clone.txt"
  install -m 0644 "$spm/third_party/libsais/LICENSE" "$licenses/libsais.txt"
  install -m 0644 "$build/_deps/abseil-cpp-src/LICENSE" "$licenses/abseil-cpp.txt"
  install -m 0644 "$build/_deps/protobuf-src/LICENSE" "$licenses/protobuf.txt"
  install -m 0644 "$build/_deps/protobuf-src/third_party/utf8_range/LICENSE" "$licenses/utf8-range.txt"
  install -m 0644 "$build/third_party/flatbuffers-src/LICENSE" "$licenses/flatbuffers.txt"

  sed '/^#include/,$d' "$third_party/avx_mathfun.h" > "$licenses/avx-mathfun.txt"
  sed '/^#include/,$d' "$third_party/avx512_mathfun.h" > "$licenses/avx512-mathfun.txt"
  sed '/^#include/,$d' "$third_party/neon_mathfun.h" > "$licenses/neon-mathfun.txt"
  sed -n '1,/^\/\/ Version/p' "$ct2/include/half_float/half.hpp" > "$licenses/half-float.txt"
  {
    sed -n '1,7p' "$ct2/include/nlohmann/json.hpp"
    printf '\n'
    sed -n '/^Permission is hereby granted/,$p' "$ct2/LICENSE"
  } > "$licenses/nlohmann-json.txt"
  {
    sed -n '/^ \* @copyright/p' "$third_party/BS_thread_pool.hpp"
    printf '\n'
    sed -n '/^Permission is hereby granted/,$p' "$ct2/LICENSE"
  } > "$licenses/bs-thread-pool.txt"
}
