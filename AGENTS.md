# AGENTS.md

Instructions for anyone (human or agent) working in this repository.

## What this is

Cross-platform Swift bindings over the C FFI of [`jkcoxson/idevice`], so that
Swift code can talk to iOS devices over USB on macOS, Linux **and** Windows.
The first consumer is [`xtool`], which needs iOS 17+ on-device debugging on
non-Apple hosts (`xtool debug`).

[`jkcoxson/idevice`]: https://github.com/jkcoxson/idevice
[`xtool`]: https://github.com/xtool-org/xtool

## Non-negotiables

- **Shaped like swift-rcodesign** (xtool's author's Rust-in-Swift package): a
  small Rust crate in `src/` over the upstream `idevice` crate exposes a narrow,
  task-shaped C API (`include/swift_idevice.h`); `Sources/Idevice` is the Swift
  API over it. Add a C function when xtool needs a capability; don't mirror
  upstream's whole FFI.
- **`idevice` is a crates.io dependency pinned exactly** (`=0.1.68` in
  Cargo.toml). Never patch it; upstream fixes are upstream PRs.
  `third_party/idevice` (from `scripts/bootstrap.sh`) is only a local reference
  for reading its sources and tools; the build doesn't use it.
- **No code copied from AGPL projects.** `StikDebug` is a useful behavioural
  reference only; xtool and this package are MIT.
- **Keep the whole platform matrix building**: macOS arm64/x86_64, Linux
  x86_64/aarch64, Windows x86_64. Windows-specific changes must be additive,
  never a replacement for the Apple/Linux path.
- **Names are part of the API.** The typed module is `Idevice`, the raw C module
  is `CIdeviceBinary` (target/product `CIdeviceBinary`, bundle
  `CIdeviceBinary.artifactbundle`). Do not introduce `IDevice`/`CDevice`: they
  collide with upstream's Apple-only xcframework module names.
- **Windows ships `swift_idevice.dll`** (README, "Windows ships a DLL"): two Rust
  staticlibs can't share an executable.

## Layout

```
Cargo.toml, src/lib.rs            the Rust crate (C API over idevice)
rust-toolchain.toml               1.95.0, same as swift-rcodesign
include/                          swift_idevice.h + modulemap (hand-written)
out/CIdeviceBinary.artifactbundle/  built slices (git-ignored)
Sources/Idevice/                  Swift API
Sources/IdeviceSpike/             command-line smoke test of the whole flow
scripts/build.sh, update-info.sh  build + assemble the bundle
Windows/build-idevice.sh          git-bash entry point, same build
third_party/idevice/              reference checkout of the pinned tag (git-ignored)
docs/                             handoff notes; read docs/handoff.md first
```

## Build and test

```sh
make build                  # or scripts/build.sh
swift build
make spike                  # IdeviceSpike list
make lint                   # SwiftLint (macOS/Linux only) + cargo fmt/clippy
```

Windows: run the scripts from Git Bash (`C:\Program Files\Git\bin\bash.exe`),
not PowerShell, and make sure the MSVC environment is on `PATH` (xtool's
`Windows/env.sh` sets it up). SwiftLint is not distributed for Windows; use
`XTL_CI=1 swift build` (warnings as errors) plus `cargo fmt --check` and
`cargo clippy --locked --all-targets -- -D warnings` as the local gate.

## Style

`.swiftlint.yml` is a copy of xtool's config, same pinned SwiftLint version
(`0.65.1`). Keep it in sync; see the README for the two intentionally dropped
rules. Swift 6 language mode, strict concurrency. Four spaces, no tabs.
Commits: `subsystem: imperative description` (e.g. `tunnel: read the RSD service
catalogue`).

## Before touching xtool

Read `docs/xtool-integration.md`. The xtool checkout on this machine is on
branch `windows-2.x` and has uncommitted work in `SDKBuilder.swift`,
`DDIMounter.swift` and others; do not reset or reformat those files. For this
feature steps S2 (DDI capture in `SDKBuilder`/`DarwinSDK`) and S3a (opt-in
dependency, `XTL_IDEVICE=1`, code in `Sources/XKit/Debug`) are done in `xtool`.
