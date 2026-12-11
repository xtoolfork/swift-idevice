# Handoff

State of the iOS 17+ debugging work as of 2026-12-08. Read this before writing
code, then `docs/xtool-integration.md` for the xtool side.

## Snapshot

| | |
|---|---|
| Goal | iOS 17+ on-device debugging (DDI mount → tunnel/RSD → debugserver → lldb) for `xtool` on macOS, Linux and Windows |
| Current milestone | Whole debug flow in `Session` (tunnel → DDI → launch → debugserver bridge); needs a device run |
| Spike host | Windows 11, Swift 6.4.3 (`x86_64-unknown-windows-msvc`), rustc 1.100.0 (`x86_64-pc-windows-msvc`) |
| Repo | local git repo, 4 commits (this doc is the last), no remote yet |
| Verified | `cargo clippy -D warnings`, `cargo fmt`, `XTL_CI=1 swift build`, `IdeviceSpike list` runs (usbmuxd reachable); xtool links it (`XTL_IDEVICE=1`) |
| Not verified | anything that needs a physical iOS 17+ device, and the macOS/Linux slices |
| xtool | `windows-2.x`, uncommitted: Windows port + S2 (DDI in SDK) + S3a (opt-in link, `XTL_IDEVICE=1`) |

## Redesign 2026-12-08: shaped like swift-rcodesign

Read this first; the sections below describe the earlier design and are kept for
the facts they record.

The package no longer wraps upstream's `idevice-ffi` (665 functions, its own
libplist C API). Like the author's `swift-rcodesign`, it has its own Rust crate
(`src/lib.rs`) over the `idevice` crate from crates.io (`=0.1.68`), with a C API
of ten functions shaped for xtool (`include/swift_idevice.h`):
list devices, USB remote pairing, open a session over USB or Wi-Fi (PIN
callback), session info, mount the personalized DDI from a directory (picks the
build identity by the device's BoardId/ChipID, skips if mounted, TSS ticket),
launch (optionally suspended) through DVT process control, and a 127.0.0.1
bridge to `com.apple.internal.dt.remote.debugproxy` for lldb. Swift API:
`Device`, `Session`, `RemotePairing` in `Sources/Idevice/Idevice.swift`.

What changed as a result:

- No libplist header clash in xtool (the crate doesn't export `plist_*`), so the
  code lives in XKit again, no separate target.
- No header patching (`Unknown` enumerator) and no features list to sync: the
  crate's Cargo.toml has them.
- Windows still ships a DLL (`swift_idevice.dll`, cdylib, exports only
  `swift_idevice_*`): two Rust staticlibs in one executable duplicate std
  symbols even when built with the same toolchain (`EMPTY_PANIC`). Linux/macOS
  will need `.so`/`.dylib` the same way once xtool links it there.
- Staticlib 12 MB with fat LTO (was 121 MB); DLL 4 MB.
- Not run against a device yet: every `Session` call is unverified on hardware.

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
8. **On Windows the bundle is a DLL** (`idevice_ffi.dll` + import lib), built by
   `scripts/build.sh` from the staticlib with a `.def` of the `idevice.h`
   functions minus `plist_*`. Linked statically into xtool it failed twice:
   `plist_array_append_item was replaced` (the crate's Rust libplist API vs
   libimobiledevice's libplist) and `duplicate symbol: rust_eh_personality`
   (two Rust std copies, the other from swift-rcodesign). Ship the DLL next to
   the executable. Linux needs the same treatment (`.so` + version script).
   Also: `idevice.h` embeds libplist's header, so a Swift module must not
   import both `Idevice` and libimobiledevice (xtool: separate `XKitCoreDevice`).
9. Sizes before the DLL: staticlib 121 MB, spike executable 4.7 MB. A release bundle with
   four/five slices will be large; expect to zip and checksum it.

## Over Wi-Fi (tested 2026-12-08, iPhone on iOS 27.2.1, Windows host)

Added: `Provider(address:pairingFile:)` (lockdown over TCP, cargo feature `tcp`),
`RemotePairingFile`, `RemotePairing.pair(over:hostname:file:)`,
`Tunnel(address:port:hostname:pairingFile:)` (`tunnel_create_rppairing`),
`Logging.enable(_:)`, and the spike's `--address/--pairing/--rp-pairing/--verbose`.

What the device does:

| Step | Result |
|---|---|
| lockdown on `:62078` with the Windows AMDS record (`%ProgramData%\Apple\Lockdown\<udid>.plist`) | **works**: StartSession + TLS, `GetValue` (ProductVersion 27.2.1, UDID) |
| `StartService com.apple.internal.devicecompute.CoreDeviceProxy` over that | port handed out, TLS ok, then the device closes right after the CDTunnel request |
| `StartService com.apple.dt.remotepairingdeviced.lockdown` | same: closed right after `attemptPairVerify` |
| `_remotepairing._tcp` | advertised (Bonjour, port 49152, `ver=26`); **not tried**: with no remote pairing yet it runs pair-setup, which shows a PIN on the phone, and nobody was there |

So on this iOS the CoreDevice lockdown services are USB-only. Over the network the
tunnel needs a remote pairing made either over USB once (`RemotePairing.pair` over
a USB `Provider`, promptless) or over the network with the PIN. After that,
`Tunnel(address:…)` should need neither cable nor PIN. Next run: USB once, or the
spike with `--rp-pairing` pointing at a missing file while someone reads the PIN
(a PIN callback is not wired yet: pass one into `tunnel_create_rppairing`).

AMDS/usbmuxd don't list the phone over Wi-Fi because it uses a private Wi-Fi
address (`22:10:fa:…`) while the pairing record has the hardware one
(`WiFiMACAddress a0:fb:…`); turning "Private Wi-Fi Address" off for that network
should fix it. That only matters for libimobiledevice/usbmuxd users (xtool's
install/launch); this package connects by IP.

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
| S2 | xtool: put the iOS DDI in the SDK | **Code done 2026-12-08** (xtool `windows-2.x`, uncommitted). Xcode 27 has no `Contents/Resources/CoreDeviceDDIs`: the DDI is `iOS_DDI.dmg` inside `Contents/Resources/Packages/XcodeSystemResources.pkg`; xtool unpacks it (unxip + UDIF + HFS+, no hdiutil) to `<sdk>/DeveloperDiskImages/iOS/Restore/{BuildManifest.plist, *.dmg, Firmware/*.trustcache}` — `DarwinSDK.iOSDeveloperDiskImageDirectory`. See xtool `Windows/PORTING.md` |
| S3a | xtool: link swift-idevice | **Done 2026-12-08**: opt-in `XTL_IDEVICE=1`, code in XKit (`Sources/XKit/Debug`), see xtool `Windows/PORTING.md` |
| S3 | xtool: tunnel + RSD + install DDI + launch suspended + loopback | **Code done 2026-12-08**: `xtool launch [--debug]` over USB with `XTL_IDEVICE=1`; not run on a device |
| S3-old | (original row) xtool: tunnel + RSD + install DDI + launch suspended + loopback | `xtool debug` attaches to a process on 17+ from Windows |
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
