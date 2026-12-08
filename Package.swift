// swift-tools-version: 6.2

import PackageDescription

// The artifactbundle is assembled locally by scripts/build.sh; see the README.
// Once every platform slice is published in a release, replace this with the
// usual `.binaryTarget(name:url:checksum:)` pair, and keep the local path for
// development.
let ideviceBinary: Target = .binaryTarget(
    name: "CIdeviceBinary",
    path: "out/CIdeviceBinary.artifactbundle"
)

let swiftSettings: [SwiftSetting] = {
    var settings: [SwiftSetting] = []
    if Context.environment["XTL_CI"] == "1" {
        settings.append(.treatAllWarnings(as: .error))
    }
    return settings
}()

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
            swiftSettings: swiftSettings,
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
        .executableTarget(
            name: "IdeviceSpike",
            dependencies: ["Idevice"],
            swiftSettings: swiftSettings
        ),
    ]
)
