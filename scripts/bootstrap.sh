#!/usr/bin/env bash
# Fetches the pinned `idevice` checkout. Safe to re-run.
set -euo pipefail
cd "$(dirname "$0")/.."

VERSION=v0.1.68
dir=third_party/idevice

if [[ -d "$dir/.git" ]]; then
    have="$(git -C "$dir" describe --tags --exact-match 2>/dev/null || true)"
    if [[ "$have" != "$VERSION" ]]; then
        echo "$dir is at '${have:-unknown}', expected $VERSION" >&2
        exit 1
    fi
    echo "$dir already at $VERSION"
    exit 0
fi

git clone --depth 1 --branch "$VERSION" \
    https://github.com/jkcoxson/idevice.git "$dir"
