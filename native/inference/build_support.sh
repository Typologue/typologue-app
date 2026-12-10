# Shared setup for the native mobile inference builds.

prepare_inference_source() {
  llama_source="$(cd -- "$1" && pwd -P)"
  local engine_commit=1579b02545274244eb159d204218d8dfab37baf0
  if [[ "$(git -C "$llama_source" rev-parse HEAD)" != "$engine_commit" ]] ||
     [[ -n "$(git -C "$llama_source" status --porcelain)" ]]; then
    printf 'Use a clean llama.cpp v1.1.1 checkout at %s.\n' "$engine_commit" >&2
    exit 2
  fi
  output="${TYPOLOGUE_MOBILE_INFERENCE_BUILD_DIR:-$app/artifacts/mobile-inference}"
  jobs="${TYPOLOGUE_MOBILE_INFERENCE_BUILD_JOBS:-4}"
  mkdir -p -- "$output"
  output="$(cd -- "$output" && pwd -P)"
}

copy_inference_licenses() {
  local licenses="$1/licenses"
  mkdir -p -- "$licenses"
  install -m 0644 "$llama_source/LICENSE" "$licenses/llama.cpp.txt"
}
