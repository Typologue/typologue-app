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
    assert (root / "usr/bin/typologue").is_file()
    assert not (root / "usr/lib/Typologue/pack").exists()
    pack_dir = os.environ.get("TYPOLOGUE_PACK_DIR") or os.environ.get("TYPOLOGUE_TEST_PACK")
    if not pack_dir:
        for candidate in (
            Path("../resources/language-packs/builds/multilingual/starter"),
            Path("../typologue-resources/language-packs/builds/multilingual/starter"),
        ):
            if (candidate / "manifest.json").is_file():
                pack_dir = str(candidate.resolve())
                break
    if pack_dir and (Path(pack_dir) / "manifest.json").is_file():
        env = {**os.environ, "TYPOLOGUE_PACK_DIR": str(Path(pack_dir).resolve())}
        for mode in ([], ["--long-works"]):
            subprocess.run([
                "xvfb-run", "-a", "-s", "-screen 0 1600x1000x24", sys.executable,
                "scripts/smoke_linux.py", sys.argv[2], "--binary", root / "usr/bin/typologue", *mode,
            ], env=env, check=True)
PYTHON
done
