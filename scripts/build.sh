#!/usr/bin/env bash
# Builds the Rust `idevice` FFI into out/CIdeviceBinary.artifactbundle for the
# host platform and (re)generates the Swift-facing headers.
#
# Usage:
#   scripts/build.sh                 # host platform, release
#   TARGET=aarch64-apple-darwin scripts/build.sh
#
# The Rust sources live in third_party/idevice, pinned to an exact upstream tag
# (see third_party/README.md). Nothing in this repository patches the Rust code;
# the only post-processing is the small header fix documented below.
set -euo pipefail
cd "$(dirname "$0")/.."

: "${TARGET:=$(rustc -vV | sed -n 's/^host: //p')}"

VERSION=0.1.68
# Keep in sync with the `--features` line in Windows/build-idevice.sh and with
# the README. `tunnel_tcp_stack` is what exposes `tunnel_create_usb`.
FEATURES=usbmuxd,tunnel_tcp_stack,debug_proxy,mobile_image_mounter,cryptexd,dvt,device_info,application_listing,installation_proxy,rustcrypto

FFI_DIR=third_party/idevice/ffi
BUNDLE=out/CIdeviceBinary.artifactbundle

cargo build --locked --release --manifest-path "$FFI_DIR/Cargo.toml" \
    --target "$TARGET" --no-default-features --features "$FEATURES"

case "$TARGET" in
    *-apple-darwin)   LIB=libidevice_ffi.a ;;
    *-linux-gnu)      LIB=libidevice_ffi.a ;;
    *-windows-msvc)   LIB=idevice_ffi.lib ;;
    *) echo "unsupported target $TARGET" >&2; exit 1 ;;
esac

mkdir -p "$BUNDLE/include" "$BUNDLE/$TARGET"
cp "third_party/idevice/target/$TARGET/release/$LIB" "$BUNDLE/$TARGET/$LIB"

# cbindgen emits plain C enums. On Windows the WinSDK clang module has already
# declared `Unknown` (winioctl.h, _MEDIA_TYPE) by the time our module is built,
# and C enumerators share one namespace, so the compiler rejects the duplicate.
# Rename the single colliding constant; the numeric value and ABI are unchanged.
cp "$FFI_DIR/idevice.h" include/idevice.h
if ! grep -q '^  Unknown = 255,$' include/idevice.h; then
    echo "idevice.h no longer contains the expected 'Unknown = 255' enumerator;" >&2
    echo "check whether upstream fixed the Windows name clash, then update this script." >&2
    exit 1
fi
sed -i.bak 's/^  Unknown = 255,$/  IdeviceNetworkEventTypeUnknown = 255,/' include/idevice.h
rm -f include/idevice.h.bak
cp include/idevice.h include/module.modulemap "$BUNDLE/include/"

cat > "$BUNDLE/info.json" <<JSON
{
    "schemaVersion": "1.0",
    "artifacts": {
        "CIdeviceBinary": {
            "version": "$VERSION",
            "type": "staticLibrary",
            "variants": [
                {
                    "path": "$TARGET/$LIB",
                    "supportedTriples": ["$TARGET"],
                    "staticLibraryMetadata": {
                        "headerPaths": ["include"],
                        "moduleMapPath": "include/module.modulemap"
                    }
                }
            ]
        }
    }
}
JSON

echo "built $BUNDLE for $TARGET"
