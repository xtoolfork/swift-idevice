#!/bin/bash
# Windows entry point for the Rust half of this package, mirroring
# xtool/Windows/build-rcodesign.sh: run from Git Bash with the MSVC environment
# already set up (xtool's env.sh does that).
set -euo pipefail
cd "$(dirname "$0")/.."

# Produces swift_idevice.dll + import library (see the README for why a DLL).
RUST_TARGETS=x86_64-pc-windows-msvc exec scripts/build.sh
