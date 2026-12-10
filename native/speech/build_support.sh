#!/usr/bin/env bash

prepare_speech_source() {
  local checkout revision patch fingerprint temporary
  checkout="$(cd -- "$1" && pwd -P)"
  revision=5ce3d6d93a5f4fe11657bf11a6bf3a022eeef22f
  if [[ "$(git -C "$checkout" rev-parse HEAD)" != "$revision" ]]; then
    printf 'Use the Sherpa-ONNX v1.12.20 Git checkout (%s).\n' "$revision" >&2
    return 2
  fi

  jobs="${TYPOLOGUE_MOBILE_SPEECH_BUILD_JOBS:-4}"
  espeak_suffix=
  espeak_cmake=OFF
  espeak_compile=()
  case "${TYPOLOGUE_MOBILE_SPEECH_ESPEAK:-0}" in
    0) ;;
    1) espeak_suffix=-espeak; espeak_cmake=ON ;;
    *) printf 'Set TYPOLOGUE_MOBILE_SPEECH_ESPEAK to 0 or 1.\n' >&2; return 2 ;;
  esac
  output="${TYPOLOGUE_MOBILE_SPEECH_BUILD_DIR:-$app/artifacts/mobile-speech}"
  mkdir -p -- "$output"
  output="$(cd -- "$output" && pwd -P)"
  patch="$app/native/speech/sherpa-mobile.patch"
  fingerprint="$(shasum -a 256 "$patch")"
  speech_source="$output/source-${fingerprint%% *}"
  if [[ -d "$speech_source" ]]; then
    return
  fi

  temporary="$(mktemp -d "$output/.source.XXXXXXXX")"
  if ! (git -C "$checkout" archive "$revision" | tar -x -C "$temporary" &&
      git -C "$temporary" apply --unidiff-zero "$patch" &&
      python3 - "$temporary" "$speech_source" <<'PY'
import errno
import os
import sys

try:
    os.rename(sys.argv[1], sys.argv[2])
except OSError as error:
    if error.errno not in (errno.EEXIST, errno.ENOTEMPTY):
        raise
PY
  ); then
    rm -rf -- "$temporary"
    return 1
  fi
  if [[ -d "$temporary" ]]; then
    rm -rf -- "$temporary"
  fi
}

prepare_espeak_bridge() {
  local build="$1"
  if [[ -n "$espeak_suffix" ]]; then
    espeak_compile=(-DTYPOLOGUE_ENABLE_ESPEAK -I "$build/_deps/espeak_ng-src/src/include")
  fi
}

copy_espeak_notices() {
  local build="$1" destination="$2" filename
  if [[ -n "$espeak_suffix" ]]; then
    for filename in COPYING COPYING.APACHE COPYING.BSD2 COPYING.UCD; do
      install -m 0644 "$build/_deps/espeak_ng-src/$filename" "$destination/espeak-ng-$filename"
    done
    install -m 0644 "$build/_deps/piper_phonemize-src/LICENSE.md" "$destination/piper-phonemize-LICENSE.md"
  fi
}
