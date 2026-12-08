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

- **Do not modify anything under `third_party/idevice`.** It is a pristine
  checkout of tag `v0.1.68`. No local Rust patches, ever; if upstream needs a
  fix, that is a separate upstream PR.
- **No Rust code in this repository.** Everything iOS-specific lives upstream
  and is reached through `third_party/idevice/ffi/idevice.h`.
- **No code copied from AGPL projects.** `StikDebug` is a useful behavioural
  reference only; xtool and this package are MIT.
- **Keep the whole platform matrix building**: macOS arm64/x86_64, Linux
  x86_64/aarch64, Windows x86_64. Windows-specific changes must be additive
  (`#if os(Windows)`), never a replacement for the Apple/Linux path.
- **Names are part of the API.** The typed module is `Idevice`, the raw C module
  is `CIdeviceBinary` (target/product `CIdeviceBinary`, bundle
  `CIdeviceBinary.artifactbundle`). Do not introduce `IDevice`/`CDevice`: they
  collide with upstream's Apple-only xcframework module names.

## Layout

```
include/                          checked-in, patched ABI header + modulemap
out/CIdeviceBinary.artifactbundle/  built slice (git-ignored)
Sources/Idevice/                  typed Swift API
Sources/IdeviceSpike/             executable smoke test
scripts/build.sh                  build + assemble the bundle for one target
scripts/bootstrap.sh              clone the pinned idevice tag
Windows/build-idevice.sh          git-bash entry point, same build
third_party/idevice/              pinned upstream checkout (git-ignored)
patches/                          generated `git format-patch` series
docs/                             handoff notes; read docs/handoff.md first
```

## Build and test

```sh
scripts/bootstrap.sh        # once: clone idevice at v0.1.68
make build                  # or scripts/build.sh
swift build
make spike                  # runs IdeviceSpike against a connected device
make lint                   # SwiftLint, macOS/Linux only
```

Windows: run the scripts from Git Bash (`C:\Program Files\Git\bin\bash.exe`),
not PowerShell, and make sure the MSVC environment is on `PATH` (xtool's
`Windows/env.sh` sets it up). SwiftLint is not distributed for Windows; use
`XTL_CI=1 swift build` (warnings as errors) as the local gate.

## Style

`.swiftlint.yml` is a copy of xtool's config, same pinned SwiftLint version
(`0.65.1`). Keep it in sync; see the README for the two intentionally dropped
rules. Swift 6 language mode, strict concurrency. Four spaces, no tabs.
Commits: `subsystem: imperative description` (e.g. `tunnel: read the RSD service
catalogue`).

## Before touching xtool

Read `docs/xtool-integration.md`. The xtool checkout on this machine is on
branch `windows-2.x` and has uncommitted work in `SDKBuilder.swift`,
`DDIMounter.swift` and others; do not reset or reformat those files. Nothing in
`xtool` has been changed for this feature yet.
