// swift-tools-version: 6.2

import PackageDescription

// Only the Windows slice is built locally today (see scripts/build.sh). Once the
// macOS and Linux slices are published, this becomes the usual pair:
//
//     #if os(Windows) || os(macOS) || os(Linux)
//     let ideviceBinary: Target = .binaryTarget(
//         name: "CIdeviceBinary",
//         path: "out/CIdeviceBinary.artifactbundle"
//     )
//     #else
//     let ideviceBinary: Target = .binaryTarget(
//         name: "CIdeviceBinary",
//         url: "https://github.com/xtool-org/swift-idevice/releases/download/v0.1.68/CIdeviceBinary.artifactbundle.zip",
//         checksum: "…"
//     )
//     #endif
let ideviceBinary: Target = .binaryTarget(
    name: "CIdeviceBinary",
    path: "out/CIdeviceBinary.artifactbundle"
)

let package = Package(
    name: "swift-idevice",
    platforms: [.macOS(.v13)],
    products: [
        .library(name: "Idevice", targets: ["Idevice"]),
    ],
    targets: [
        .target(
            name: "Idevice",
            dependencies: ["CIdeviceBinary"],
            linkerSettings: [
                // What the Rust staticlib needs on Linux.
                .linkedLibrary("dl", .when(platforms: [.linux])),
                .linkedLibrary("pthread", .when(platforms: [.linux])),
                .linkedLibrary("m", .when(platforms: [.linux])),
                .linkedLibrary("rt", .when(platforms: [.linux])),
                .linkedLibrary("util", .when(platforms: [.linux])),
                // What it needs on Windows (from
                // `cargo rustc … --print native-static-libs`).
                .linkedLibrary("ws2_32", .when(platforms: [.windows])),
                .linkedLibrary("bcrypt", .when(platforms: [.windows])),
                .linkedLibrary("advapi32", .when(platforms: [.windows])),
                .linkedLibrary("userenv", .when(platforms: [.windows])),
                .linkedLibrary("ntdll", .when(platforms: [.windows])),
                .linkedLibrary("dbghelp", .when(platforms: [.windows])),
                .linkedLibrary("synchronization", .when(platforms: [.windows])),
                .linkedLibrary("kernel32", .when(platforms: [.windows])),
                .linkedLibrary("legacy_stdio_definitions", .when(platforms: [.windows])),
            ]
        ),
        ideviceBinary,
        .executableTarget(name: "IdeviceSpike", dependencies: ["Idevice"]),
    ]
)
