#!/bin/bash
# Builds the Rust crate (src/, over the `idevice` crate) into
# out/CIdeviceBinary.artifactbundle, the way swift-rcodesign does.
#
#   scripts/build.sh                    # every slice this host can build
#   RUST_TARGETS=<target> scripts/build.sh
#   scripts/build.sh --list-targets
set -euo pipefail
cd "$(dirname "$0")/.."

case "$(uname -s)" in
    Darwin)
        export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-13.0}"
        default_targets="aarch64-apple-darwin x86_64-apple-darwin"
        ;;
    Linux) default_targets="$(rustc -vV | sed -n 's/^host: //p')" ;;
    MINGW* | MSYS* | CYGWIN*) default_targets="x86_64-pc-windows-msvc" ;;
    *) echo "Unsupported host platform: $(uname -s)" >&2; exit 1 ;;
esac

if [[ "${1:-}" == --list-targets ]]; then
    printf '%s\n' ${RUST_TARGETS:-$default_targets}
    exit 0
fi

profile="${CARGO_PROFILE:-release}"
output_profile="$profile"
if [[ "$profile" == dev ]]; then output_profile=debug; fi
bundle="out/CIdeviceBinary.artifactbundle"
rm -rf "$bundle"

for rust_target in ${RUST_TARGETS:-$default_targets}; do
    # Rust target → the triple SwiftPM matches (`supportedTriples`) and the
    # archive name; they differ on Apple silicon and Windows.
    case "$rust_target" in
        aarch64-apple-darwin) swift_triple=arm64-apple-macosx; lib=libswift_idevice.a ;;
        x86_64-apple-darwin) swift_triple=x86_64-apple-macosx; lib=libswift_idevice.a ;;
        aarch64-unknown-linux-gnu | x86_64-unknown-linux-gnu) swift_triple="$rust_target"; lib=libswift_idevice.a ;;
        x86_64-pc-windows-msvc) swift_triple=x86_64-unknown-windows-msvc; lib=swift_idevice.lib ;;
        *) echo "Unsupported target: $rust_target" >&2; exit 1 ;;
    esac

    # staticlib includes the Rust standard library and transitive Rust
    # dependencies. Platform system libraries are declared by Package.swift.
    cargo build --locked --profile "$profile" --target "$rust_target"
    mkdir -p "$bundle/$swift_triple"
    archive="$bundle/$swift_triple/$lib"
    if [[ "$rust_target" == *-windows-* ]]; then
        # The DLL and its import library (named like the staticlib, which
        # info.json points at). Two Rust staticlibs can't share an executable:
        # both carry Rust's std (`duplicate symbol: rust_eh_personality`,
        # `std::panicking::EMPTY_PANIC`), and xtool already links
        # swift-rcodesign's. The DLL exports only `swift_idevice_*`. Callers
        # ship swift_idevice.dll next to their executable.
        cp "target/$rust_target/$output_profile/swift_idevice.dll.lib" "$archive"
        cp "target/$rust_target/$output_profile/swift_idevice.dll" "$bundle/$swift_triple/"
    else
        cp "target/$rust_target/$output_profile/$lib" "$archive"
    fi
    if [[ "$profile" == release && "$rust_target" != *-windows-* ]]; then
        if [[ "$rust_target" == *-apple-* ]]; then
            xcrun strip -S -x "$archive"
        else
            strip -S -x "$archive"
        fi
    fi
done

mkdir -p "$bundle/include"
cp include/swift_idevice.h include/module.modulemap "$bundle/include/"
./scripts/update-info.sh "$bundle"
echo "built $bundle"
