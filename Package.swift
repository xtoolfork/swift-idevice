// swift-tools-version: 6.2

import PackageDescription

// The artifactbundle is assembled locally by scripts/build.sh from the Rust
// crate in src/ (as swift-rcodesign does); see the README.
// Once every platform slice is published in a release, replace this with the
// usual `.binaryTarget(name:url:checksum:)` pair, and keep the local path for
// development.
#if os(Windows)
let ideviceBinary: Target = {
    let env = Context.environment
    if env["XTOOL_IDEVICE_LOCAL"] == "1" {
        return .binaryTarget(
            name: "CIdeviceBinary",
            path: "out/CIdeviceBinary.artifactbundle"
        )
    }
    let url = env["XTOOL_IDEVICE_URL"]
        ?? "https://github.com/unkwnunkw0/xtool-windows/releases/download/windows-inputs-1/CIdeviceBinary-windows-x64.artifactbundle.zip"
    let checksum = env["XTOOL_IDEVICE_SHA256"]
        ?? "b3f79e8d44782f8480da5341a25584a6d97b2c4251aaa4e8bc47665ddd318a38"
    return .binaryTarget(name: "CIdeviceBinary", url: url, checksum: checksum)
}()
#else
let ideviceBinary: Target = .binaryTarget(
    name: "CIdeviceBinary",
    path: "out/CIdeviceBinary.artifactbundle"
)
#endif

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
