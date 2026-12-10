#!/usr/bin/env bash
set -euo pipefail

if [[ $# -lt 1 || $# -gt 2 ]]; then
  printf 'Usage: %s LLAMA_CPP_SOURCE [0.5b|1.5b|4b]\n' "${0##*/}" >&2
  exit 2
fi

if [[ "$(uname -s):$(uname -m)" != Linux:x86_64 ]]; then
  printf 'The inference companion build needs a Linux x86_64 host.\n' >&2
  exit 2
fi

app="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)"
source_dir="$(realpath -- "$1")"
sysroot="$(realpath -- "${TYPOLOGUE_LINUX_SYSROOT:?Set TYPOLOGUE_LINUX_SYSROOT to the Ubuntu 22.04 sysroot}")"
engine_commit=1579b02545274244eb159d204218d8dfab37baf0
if [[ "$(git -C "$source_dir" rev-parse HEAD)" != "$engine_commit" ]] ||
   [[ -n "$(git -C "$source_dir" status --porcelain)" ]]; then
  printf 'Use a clean llama.cpp v1.1.1 checkout at %s.\n' "$engine_commit" >&2
  exit 2
fi

model_checksum=
case "${2:-1.5b}" in
  1.5b)
    model_directory=qwen2.5-1.5b
    model_file=qwen2.5-1.5b-instruct-q4_k_m.gguf
    model_title=Qwen2.5-1.5B
    model_repository=Qwen/Qwen2.5-1.5B-Instruct-GGUF
    model_revision=91cad51170dc346986eccefdc2dd33a9da36ead9
    ;;
  0.5b)
    model_directory=qwen2.5-0.5b
    model_file=qwen2.5-0.5b-instruct-q4_k_m.gguf
    model_title=Qwen2.5-0.5B
    model_repository=Qwen/Qwen2.5-0.5B-Instruct-GGUF
    model_revision=9217f5db79a29953eb74d5343926648285ec7e67
    ;;
  4b)
    model_directory=qwen3-4b-instruct-2507
    model_file=Qwen_Qwen3-4B-Instruct-2507-Q4_K_M.gguf
    model_title=Qwen3-4B-Instruct-2507
    model_repository=bartowski/Qwen_Qwen3-4B-Instruct-2507-GGUF
    model_revision=ae44f08e1392f39c0e474af10c3ff8355c8b6688
    model_checksum=2fde00ce69dd4899c70d020845e2638353015bba0fdf161b3eb965f2bca4464e
    ;;
  *) printf 'Select model tier 0.5b, 1.5b, or 4b.\n' >&2; exit 2 ;;
esac
models_dir="${TYPOLOGUE_MODELS_DIR:-}"
if [[ -z "$models_dir" ]]; then
  if [[ -d "$app/../resources/language-models" ]]; then
    models_dir="$app/../resources/language-models"
  else
    models_dir="$app/../typologue-resources/language-models"
  fi
fi
model_root="$models_dir/$model_directory"
weights="$model_root/$model_file"
if [[ ! -s "$weights" || ! -s "$model_root/LICENSE" ]]; then
  printf 'Obtain the model and license via typologue-resources scripts/fetch.py --models or set TYPOLOGUE_MODELS_DIR.\n' >&2
  exit 2
fi
if [[ ! -x "$sysroot/usr/bin/gcc" || ! -x "$sysroot/usr/bin/g++" ]]; then
  printf 'Install build-essential inside the Ubuntu 22.04 sysroot.\n' >&2
  exit 2
fi

output="$app/artifacts/linux-inference"
build="$app/artifacts/linux-inference-build"
mkdir -p -- "$output"
exec 9>"$output/.lock"
flock -x 9

stage="$(mktemp -d -- "$output/.stage-XXXXXX")"
trap 'rm -rf -- "$stage"' EXIT
companion="$stage/inference"
mkdir -p -- "$companion/licenses"

build_runner() {
  local accelerated="$1" destination="$2" runner="$build/bin/llama-completion"
  cmake -S "$source_dir" -B "$build" -G Ninja \
    -DCMAKE_BUILD_TYPE=Release -DCMAKE_SYSROOT="$sysroot" \
    -DCMAKE_C_COMPILER="$sysroot/usr/bin/gcc" -DCMAKE_CXX_COMPILER="$sysroot/usr/bin/g++" \
    -DCMAKE_AR="$(command -v ar)" -DCMAKE_RANLIB="$(command -v ranlib)" \
    -DCMAKE_EXE_LINKER_FLAGS='-static-libstdc++ -static-libgcc' \
    -DBUILD_SHARED_LIBS=OFF -DGGML_NATIVE=OFF -DGGML_OPENMP=OFF -DGGML_CCACHE=OFF \
    -DGGML_SSE42="$accelerated" -DGGML_AVX="$accelerated" -DGGML_AVX2="$accelerated" \
    -DGGML_BMI2="$accelerated" -DGGML_FMA="$accelerated" -DGGML_F16C="$accelerated" \
    -DLLAMA_BUILD_TESTS=OFF -DLLAMA_BUILD_EXAMPLES=OFF -DLLAMA_BUILD_SERVER=OFF -DLLAMA_BUILD_APP=OFF \
    -DLLAMA_OPENSSL=OFF
  cmake --build "$build" --parallel "${TYPOLOGUE_INFERENCE_BUILD_JOBS:-2}" --target llama-completion
  if ! readelf --version-info "$runner" | awk '/Name: GLIBC_[0-9]/ {
    sub(/^.*Name: GLIBC_/, "")
    split($1, version, ".")
    if (version[1] > 2 || (version[1] == 2 && version[2] > 35)) {
      print "Unsupported glibc requirement " $1 > "/dev/stderr"
      unsupported = 1
    }
    checked = 1
  } END { exit unsupported || !checked }'; then
    printf 'The inference runner failed the Ubuntu 22.04 ABI check.\n' >&2
    exit 1
  fi
  install -m 0755 -- "$runner" "$destination"
}

build_runner ON "$companion/llama-completion-avx2"
build_runner OFF "$companion/llama-completion"
cp --reflink=auto -- "$weights" "$companion/model.gguf"
install -m 0644 -- "$source_dir/LICENSE" "$companion/licenses/llama.cpp.txt"
install -m 0644 -- "$model_root/LICENSE" "$companion/licenses/Qwen.txt"
install -m 0644 -- "$source_dir/licenses/LICENSE-jsonhpp" "$companion/licenses/nlohmann-json.txt"
install -m 0644 -- "$source_dir/vendor/cpp-httplib/LICENSE" "$companion/licenses/cpp-httplib.txt"
cat > "$companion/NOTICE.txt" <<EOF
Typologue offline inference companion for Linux x86_64, glibc 2.35 or later
Engine from https://github.com/ggml-org/llama.cpp/tree/$engine_commit
Model from https://huggingface.co/$model_repository/tree/$model_revision
Weights file ${weights##*/}

Verify this directory with sha256sum -c SHA256SUMS.
The application selects the AVX2 runner when the CPU supports it.
Place the inference directory next to the portable typologue executable
or inside the installed application's local data directory.
EOF
(
  cd -- "$companion"
  sha256sum llama-completion llama-completion-avx2 model.gguf NOTICE.txt licenses/*.txt > SHA256SUMS
  if [[ -n "$model_checksum" ]] && ! grep -Fxq -- "$model_checksum  model.gguf" SHA256SUMS; then
    printf 'SHA-256 mismatch for %s.\n' "$weights" >&2
    exit 1
  fi
)

epoch="$(git -C "$source_dir" show -s --format=%ct "$engine_commit")"
archive="Typologue_Inference_${model_title}_amd64.tar"
tar --sort=name --mtime="@$epoch" --owner=0 --group=0 --numeric-owner \
  -C "$stage" -cf "$stage/$archive" inference
mv -fT -- "$stage/$archive" "$output/$archive"
printf 'Inference companion: %s/%s\n' "$output" "$archive"
