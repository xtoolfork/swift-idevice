#!/bin/bash
# Windows entry point for the Rust half of this package, mirroring
# xtool/Windows/build-rcodesign.sh: run from Git Bash with the MSVC environment
# already set up (xtool's env.sh does that).
set -euo pipefail
cd "$(dirname "$0")/.."

# The `windows-targets` import libraries that the archive refers to through
# /DEFAULTLIB resolve from the MSVC environment, so no merge step is needed here
# (unlike swift-rcodesign, which links them in).
TARGET=x86_64-pc-windows-msvc exec scripts/build.sh
