#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."

case "${1:-}" in
  "")
    npm run build -- web
    npm run build -- flutter
    ;;
  --existing) ;;
  *) printf 'Usage: bash scripts/verify_linux.sh [--existing]\n' >&2; exit 2 ;;
esac

npm test
cargo test --locked --manifest-path src-tauri/Cargo.toml --no-default-features --test prototype -- --ignored

version="$(node -p "require('./src-tauri/tauri.conf.json').version")"
for frontend in web flutter; do
  archive="artifacts/$frontend/release/Typologue_${version}_amd64-$frontend.deb"
  python3 - "$archive" "$frontend" <<'PYTHON'
from pathlib import Path
import os
import subprocess
import sys
import tempfile

with tempfile.TemporaryDirectory(prefix="typologue-deb-") as extracted:
    subprocess.run(["dpkg-deb", "-x", sys.argv[1], extracted], check=True)
    root = Path(extracted)
    assert (root / "usr/lib/Typologue/pack/manifest.json").is_file()
    env = {key: value for key, value in os.environ.items() if key != "TYPOLOGUE_PACK_DIR"}
    for mode in ([], ["--long-works"]):
        subprocess.run([
            "xvfb-run", "-a", "-s", "-screen 0 1600x1000x24", sys.executable,
            "scripts/smoke_linux.py", sys.argv[2], "--binary", root / "usr/bin/typologue", *mode,
        ], env=env, check=True)
PYTHON
done
