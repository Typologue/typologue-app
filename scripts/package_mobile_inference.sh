#!/usr/bin/env bash
set -euo pipefail

if [[ $# -ne 1 ]]; then
  printf 'Usage: %s 0.5b|1.5b\n' "${0##*/}" >&2
  exit 2
fi

case "$1" in
  0.5b)
    revision=9217f5db79a29953eb74d5343926648285ec7e67
    checksum=74a4da8c9fdbcd15bd1f6d01d621410d31c6fc00986f5eb687824e7b93d7a9db
    ;;
  1.5b)
    revision=91cad51170dc346986eccefdc2dd33a9da36ead9
    checksum=6a1a2eb6d15622bf3c96857206351ba97e1af16c30d7a74ee38970e434e9407e
    ;;
  *) printf 'Select model tier 0.5b or 1.5b.\n' >&2; exit 2 ;;
esac

app="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)"
tier="$1"
model="Qwen2.5-${tier%b}B"
models_dir="${TYPOLOGUE_MODELS_DIR:-}"
if [[ -z "$models_dir" ]]; then
  if [[ -d "$app/../resources/language-models" ]]; then
    models_dir="$app/../resources/language-models"
  else
    models_dir="$app/../typologue-resources/language-models"
  fi
fi
source="$models_dir/qwen2.5-$tier"
weights="$source/qwen2.5-$tier-instruct-q4_k_m.gguf"
license="$source/LICENSE"
output="${TYPOLOGUE_MOBILE_INFERENCE_OUTPUT:-$app/artifacts/mobile-inference}"
if [[ ! -s "$weights" || ! -s "$license" ]]; then
  printf 'Obtain the model and license via typologue-resources scripts/fetch.py --models or set TYPOLOGUE_MODELS_DIR.\n' >&2
  exit 2
fi
mkdir -p -- "$output"

python3 - "$weights" "$license" "$model" "$revision" "$checksum" \
  "$output/Typologue_Inference_${model}_Mobile.tar" <<'PY'
import hashlib
import io
import os
from pathlib import Path
import sys
import tarfile
import tempfile


class HashingReader:
    def __init__(self, source):
        self.source = source
        self.digest = hashlib.sha256()

    def read(self, size):
        chunk = self.source.read(size)
        self.digest.update(chunk)
        return chunk


def member(name, size=0, directory=False):
    item = tarfile.TarInfo(f"inference/{name}" if name else "inference")
    item.size = size
    item.mode = 0o755 if directory else 0o644
    if directory:
        item.type = tarfile.DIRTYPE
    return item


weights, license_path, model, revision, expected, destination = sys.argv[1:]
notice = (
    "Typologue GGUF language model v1\n"
    f"Model from https://huggingface.co/Qwen/{model}-Instruct-GGUF/tree/{revision}\n"
    f"Weights file {Path(weights).name}\n"
).encode("ascii")
license_text = Path(license_path).read_bytes()
checksums = {
    "NOTICE.txt": hashlib.sha256(notice).hexdigest(),
    "licenses/Qwen.txt": hashlib.sha256(license_text).hexdigest(),
}

with tempfile.TemporaryDirectory(prefix=".typologue-inference-", dir=Path(destination).parent) as stage:
    output = Path(stage) / "release.tar"
    with tarfile.open(output, "w", format=tarfile.USTAR_FORMAT) as archive:
        archive.addfile(member("", directory=True))
        archive.addfile(member("licenses", directory=True))
        archive.addfile(member("NOTICE.txt", len(notice)), io.BytesIO(notice))
        archive.addfile(member("licenses/Qwen.txt", len(license_text)), io.BytesIO(license_text))
        with open(weights, "rb") as source:
            reader = HashingReader(source)
            archive.addfile(member("model.gguf", os.fstat(source.fileno()).st_size), reader)
        checksums["model.gguf"] = reader.digest.hexdigest()
        if checksums["model.gguf"] != expected:
            raise SystemExit(f"SHA-256 mismatch for {weights}")
        sums = "".join(f"{digest}  {name}\n" for name, digest in sorted(checksums.items())).encode("ascii")
        archive.addfile(member("SHA256SUMS", len(sums)), io.BytesIO(sums))
    os.replace(output, destination)

print(f"Mobile inference archive: {destination}")
PY
