# swift-idevice

Cross-platform Swift bindings for [`jkcoxson/idevice`](https://github.com/jkcoxson/idevice),
built so that Swift packages can talk to iOS devices over USB on **macOS, Linux
and Windows**.

Upstream ships a Swift package of its own, but it is Apple-only: it wraps a
macOS-only xcframework and predates the iOS 17 CoreDevice tunnel work. This
package instead builds the Rust crate's C FFI for every platform we care about
and hands Swift a small typed layer on top of it.

The first consumer is [`xtool`](https://github.com/xtool-org/xtool), which needs
iOS 17+ on-device debugging on non-Apple hosts.

## Status

Spike. What exists today:

- `Package.swift` plus `CIdeviceBinary` (raw C) and `Idevice` (typed Swift)
  targets, linking a locally built artifactbundle.
- Device discovery (`Usbmuxd.devices()`).
- `Tunnel`: CoreDeviceProxy over USB, RSD handshake, RSD service catalogue.
- `IdeviceSpike`: a small executable that prints the devices and services it
  finds, used to prove the toolchain works on each host.

Not here yet: DDI installation, `debugserver` connection, `lldb` integration.
Those follow once the spike passes on all three hosts.

## Docs

- `AGENTS.md` — rules for working in this repo (what must not be touched).
- `docs/handoff.md` — current state, proven/not proven, hard-won facts, risks.
- `docs/xtool-integration.md` — the `xtool debug` plan, file by file.
- `patches/` — generated patch series for moving the work without a remote.

## Layout

```
include/                                  checked-in, patched copies of the generated headers
out/CIdeviceBinary.artifactbundle/        built binary + headers (git-ignored, rebuilt by scripts/build.sh)
Sources/Idevice/                          typed Swift API
Sources/IdeviceSpike/                     manual smoke test
scripts/build.sh                          builds the Rust FFI for the host and assembles the bundle
third_party/idevice/                      pinned upstream checkout (see third_party/README.md)
Windows/build-idevice.sh                  Windows entry point (git-bash), same build
```

## Building

Prerequisites: a Swift 6 toolchain, Rust (stable), and for Windows the MSVC
target (`rustup target add x86_64-pc-windows-msvc`).

```sh
git submodule update --init --depth 1   # or: scripts/bootstrap.sh
scripts/build.sh                        # host platform
swift build
swift run IdeviceSpike [udid]
```

The Rust build is not cheap (a few minutes cold) because it compiles the whole
`idevice` stack, including its TLS implementation.

### Why the `--features` list is explicit

`idevice` enables everything by default, which pulls in unrelated subsystems and
platform-specific dependencies we cannot build everywhere. We enable only:

```
usbmuxd, tunnel_tcp_stack, debug_proxy, mobile_image_mounter, cryptexd,
dvt, device_info, application_listing, installation_proxy, rustcrypto
```

`tunnel_tcp_stack` is what exposes `tunnel_create_usb`; `rsd` comes with it.
`rustcrypto` avoids a native TLS dependency on Windows.

## The Windows header fix

`build.rs` in the FFI crate generates `idevice.h` with cbindgen using plain,
unscoped C enums. On Windows, Swift builds C modules through the WinSDK clang
module, which has already declared the enumerator `Unknown` (`winioctl.h`,
`_MEDIA_TYPE`). C enumerators share a single namespace, so clang rejects the
duplicate:

```
idevice.h:104:3: error: redefinition of enumerator 'Unknown'
```

`scripts/build.sh` renames that one constant to `IdeviceNetworkEventTypeUnknown`
while copying the header into `include/`. The numeric value and the ABI are
unchanged, and the script fails loudly if upstream ever fixes it, so the
workaround cannot rot silently. The right long-term fix is a cbindgen option
(`prefix_with_name`) upstream.

## Code style

The package follows xtool's rules exactly, because it is meant to be vendored
into xtool as a sibling of `swift-rcodesign`:

- `.swiftlint.yml` is a copy of xtool's config (same SwiftLint pin, same
  opt-in rules, `implicit_return` limited to closures, `line_length: 135`).
  The two xtool-only custom rules (dependency-based `print`, subprocess output)
  are dropped, since this package has no `swift-dependencies` graph and its
  only `print` is in the spike executable.
- `make lint` downloads the pinned SwiftLint and runs it. On Windows SwiftLint
  is not distributed, so run it on macOS/Linux (or in CI); locally, `swift build`
  plus `XTL_CI=1` (warnings as errors) is the closest equivalent.
- Swift 6 language mode from `swift-tools-version: 6.2`, strict concurrency
  included; `XTL_CI=1` promotes every warning, including concurrency ones, to an
  error.

## Notes on linking

The Rust staticlib is linked with a fixed set of system libraries; see
`--print native-static-libs` for the target in question. `Package.swift` lists
them per platform. On Windows the SwiftPM artifact bundle also needs
`staticLibraryMetadata` (`headerPaths`, `moduleMapPath`) or the C module is not
visible to Swift at all.

## License

MIT, matching `xtool`. The Rust library is MIT as well. No code is taken from
AGPL-licensed projects.
