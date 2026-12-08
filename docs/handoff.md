# Handoff

State of the iOS 17+ debugging work as of 2026-12-08. Read this before writing
code, then `docs/xtool-integration.md` for the xtool side.

## Snapshot

| | |
|---|---|
| Goal | iOS 17+ on-device debugging (DDI mount → tunnel/RSD → debugserver → lldb) for `xtool` on macOS, Linux and Windows |
| Current milestone | Spike: prove the Rust `idevice` FFI is usable from Swift on all three hosts |
| Spike host | Windows 11, Swift 6.4.3 (`x86_64-unknown-windows-msvc`), rustc 1.100.0 (`x86_64-pc-windows-msvc`) |
| Repo | local git repo, 4 commits (this doc is the last), no remote yet |
| Verified | `swift build`, `XTL_CI=1 swift build`, `IdeviceSpike` links and runs (usbmuxd reachable) |
| Not verified | anything that needs a physical iOS 17+ device, and the macOS/Linux slices |
| xtool | untouched; checkout is on `windows-2.x` with unrelated uncommitted work |

## Architecture decision

Reuse the existing Rust crate instead of reimplementing lockdown/CoreDeviceProxy/
RSD/TSS in Swift:

- `idevice` already speaks usbmuxd, CoreDeviceProxy, RSD, debug proxy,
  MobileImageMounter, cryptexd, DVT and installation proxy.
- Its own `swift/` package is Apple-only (xcframework, tools 5.3, no iOS 17
  tunnel), so it cannot serve xtool.
- The C FFI exposes everything needed: `tunnel_create_usb`,
  `debug_proxy_connect_rsd`, `process_control_launch_app`,
  `cryptexd_install_ddi`, `image_mounter_mount_personalized_rsd`.
- No new Rust is written. The library is pinned to an exact tag because
  `idevice` breaks its Rust API and C header on every point release.

Naming: module `Idevice` (typed) and `CIdeviceBinary` (raw C), deliberately not
`IDevice`/`CDevice` to avoid colliding with upstream's xcframework.

## What is proven, and how

```sh
scripts/bootstrap.sh
make build            # Rust staticlib + artifactbundle
swift build
swift run IdeviceSpike [udid]
```

On a host with no device attached the spike prints
`No devices reported by usbmuxd.` and exits 1. That is the correct result: the
FFI linked, a usbmuxd connection was opened against the Apple Mobile Device
Service, the device list was parsed, and nothing crashed. `Provider`/`Tunnel` are
compiled but **have not run yet** — they need a device. With one attached the
spike prints the RSD protocol version and every RSD service, then looks for
`com.apple.dt.debugproxy` and `com.apple.mobile.mobile_image_mounter`.

## Non-obvious facts (all cost real debugging time)

1. **`tunnel_create_usb` is gated by `tunnel_tcp_stack`, not
   `core_device_proxy`.** With `core_device_proxy` alone the symbol is compiled
   out and the link fails with `undefined symbol: tunnel_create_usb`; the module
   and header still build, which is why the failure looks like a packaging bug.
   The features are listed in `scripts/build.sh` and repeated in the README.
2. **An artifact bundle needs `staticLibraryMetadata`.** Without
   `headerPaths` + `moduleMapPath` in `info.json` SwiftPM accepts the bundle but
   never exposes the C module, and the only error is `no such module
   'CIdeviceBinary'`.
3. **`supportedTriples` are Swift triples, not Rust targets.** They differ on
   Apple silicon (`aarch64-apple-darwin` vs `arm64-apple-macosx`) and Windows
   (`x86_64-pc-windows-msvc` vs `x86_64-unknown-windows-msvc`). The bundle
   directory is named after the Swift triple.
4. **The generated header does not compile on Windows.** cbindgen emits
   `IdeviceNetworkEventType { … Unknown = 255 }`, and `winioctl.h` (via the
   WinSDK clang module) already declares `Unknown` for `_MEDIA_TYPE`. C
   enumerators share one namespace, so clang rejects the module with
   `redefinition of enumerator 'Unknown'`. `scripts/build.sh` renames that one
   constant while copying the header and **fails loudly if the pattern is gone**,
   so the workaround cannot rot. Upstream fix: cbindgen `prefix_with_name`.
5. **Required Windows import libraries** come from
   `cargo rustc … --print native-static-libs`:
   `legacy_stdio_definitions bcrypt advapi32 kernel32 ntdll userenv ws2_32
   dbghelp synchronization msvcrt`. They are in `Package.swift`; the archive
   carries `/DEFAULTLIB` directives, so no merge step like `swift-rcodesign`'s
   is needed.
6. **`cargo` exits 1 through a PowerShell pipeline** even on success, because
   warnings go to stderr. Do not treat that as failure; check for
   `Finished \`release\` profile`.
7. **After regenerating the bundle, delete `.build`.** SwiftPM caches the
   extracted artifact; a stale bundle looks like "module not found" even though
   `info.json` is correct.
8. Sizes today: staticlib 121 MB, spike executable 4.7 MB. A release bundle with
   four/five slices will be large; expect to zip and checksum it.

## Risks / open questions

- **`tss` is "partial support" upstream.** iOS 17+ DDI installation is
  cryptex-based (`Restore/` + BuildManifest), so this is the main risk for
  step 2. If it fails, fall back to `pymobiledevice3`/`go-ios`-style handling of
  the DDI manifest or upstream a fix.
- **Pairing records on Windows are untested.** The spike only wires the usbmuxd
  provider; there is no pair-record path yet. If the tunnel handshake fails on a
  real device, determine first whether discovery works (it does), then whether
  lockdown/pairing succeeds, then whether RSD responds — they fail differently.
- **No macOS/Linux slices yet.** They must be built on their own hosts (Rust
  cross-compilation to Apple needs the macOS SDK). Until then the package can
  only be consumed as a local path dependency.
- **Linux needs a running usbmuxd daemon** (`usbmuxd` package). On Windows the
  Apple Mobile Device Service provides it; on macOS it is built in.
- **No tests and no CI workflow yet.** `make lint` is the only automated check,
  and it cannot run on Windows.
- Do not start from `xtool`'s existing `Debugger`/`DebugserverClient`: that is
  the legacy lockdown path for iOS < 17 and stays as the fallback.

## Next steps

| # | Step | Done when |
|---|---|---|
| S0 | Run the spike on a real iOS 17+ device | RSD version printed, service list non-empty, `com.apple.dt.debugproxy` present |
| S1 | Build the other slices on their hosts, add a CI matrix and a release with a checksummed zip | `swift build` works from a plain `.package(url:)` on all three hosts |
| S2 | xtool: capture `CoreDeviceDDIs` during SDK build | `DarwinSDK` exposes the DDI directory, `sdkEpoch` bumped, slim mode keeps it |
| S3 | xtool: tunnel + RSD + install DDI + launch suspended + loopback | `xtool debug` attaches to a process on 17+ from Windows |
| S4 | lldb integration (`--dap` decision) and docs | debugging works end to end from the CLI |
| S5 | Upstream PRs (cbindgen prefix, Windows notes) | merged; PR text written by the maintainer, AI assistance declared |

## Reference implementations

- `mobile-studio/libs/ios/device/src/rsd.rs` — `open_debugserver` via
  `idevice::debug_proxy` (same crate, working code path).
- `mobile-studio/libs/device/server/src/routes/debug.rs` — working
  loopback → debugserver bridge.
- `StikDebug` — complete iOS 17 debug flow; **AGPL, reference only, no code**.
- `go-ios`, `pymobiledevice3` — protocol behaviour reference.

## Useful commands

```sh
# Windows: Git Bash, not PowerShell
"/c/Program Files/Git/bin/bash.exe" -lc 'cd /c/Users/expo/projects/swift-idevice && bash scripts/build.sh'

# symbols actually present in the archive
llvm-nm --defined-only out/CIdeviceBinary.artifactbundle/*/idevice_ffi.lib | grep -E ' T (tunnel_create_usb|rsd_get_services)$'

# link dependencies for a target
cargo rustc --locked --release --manifest-path third_party/idevice/ffi/Cargo.toml \
    --target x86_64-pc-windows-msvc --no-default-features --features "<features>" \
    --print native-static-libs
```
