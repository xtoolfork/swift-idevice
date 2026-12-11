#!/bin/bash
# Writes info.json for whichever slices are present in the bundle.
set -euo pipefail

bundle="${1:?usage: update-info.sh <artifact-bundle> [version]}"
version="${2:-0.1.0}"
# triple:archive
slices=(
    arm64-apple-macosx:libswift_idevice.a
    x86_64-apple-macosx:libswift_idevice.a
    aarch64-unknown-linux-gnu:libswift_idevice.a
    x86_64-unknown-linux-gnu:libswift_idevice.a
    x86_64-unknown-windows-msvc:swift_idevice.lib
)

available=()
for slice in "${slices[@]}"; do
    [[ -f "$bundle/${slice%%:*}/${slice#*:}" ]] && available+=("$slice")
done
if (( ${#available[@]} == 0 )); then
    echo "No library slices found in $bundle" >&2
    exit 1
fi

{
    cat <<JSON
{
    "schemaVersion": "1.0",
    "artifacts": {
        "CIdeviceBinary": {
            "version": "$version",
            "type": "staticLibrary",
            "variants": [
JSON
    for index in "${!available[@]}"; do
        triple="${available[$index]%%:*}"
        comma=,
        (( index == ${#available[@]} - 1 )) && comma=
        cat <<JSON
                {
                    "path": "$triple/${available[$index]#*:}",
                    "supportedTriples": ["$triple"],
                    "staticLibraryMetadata": {
                        "headerPaths": ["include"],
                        "moduleMapPath": "include/module.modulemap"
                    }
                }$comma
JSON
    done
    cat <<'JSON'
            ]
        }
    }
}
JSON
} > "$bundle/info.json"
