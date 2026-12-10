#!/usr/bin/env python3
"""Make Ubuntu's absolute library symlinks resolve inside an extracted build sysroot."""

import argparse
import os
from pathlib import Path

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("sysroot", type=Path)
root = parser.parse_args().sysroot.resolve()
if root == Path("/") or not (root / "usr/lib/x86_64-linux-gnu/pkgconfig/webkit2gtk-4.1.pc").is_file():
    parser.error("the path must be a separate Ubuntu 22.04 sysroot with WebKitGTK 4.1 installed")

for folder in ("usr/lib/x86_64-linux-gnu", "usr/lib/gcc/x86_64-linux-gnu", "usr/lib64"):
    for path in (root / folder).rglob("*"):
        if not path.is_symlink():
            continue
        original = path.readlink()
        if original.is_absolute():
            relative = os.path.relpath(root / original.relative_to("/"), path.parent)
            temporary = path.with_name(path.name + ".typologue-link")
            temporary.symlink_to(relative)
            temporary.replace(path)
