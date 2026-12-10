#!/usr/bin/env bash
set -euo pipefail

sysroot="${TYPOLOGUE_LINUX_SYSROOT:?Set TYPOLOGUE_LINUX_SYSROOT to the Ubuntu 22.04 sysroot}"
libraries="$sysroot/usr/lib/x86_64-linux-gnu"
exec gcc --sysroot="$sysroot" -B "$libraries/" \
  -B "$sysroot/usr/lib/gcc/x86_64-linux-gnu/11/" \
  "-Wl,-rpath-link,$libraries" "$@"
