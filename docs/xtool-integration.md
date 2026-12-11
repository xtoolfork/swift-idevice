# xtool integration plan

How `swift-idevice` turns into `xtool debug` on iOS 17+. Nothing here is
implemented in xtool yet; the spike only proves the bindings work.

Target checkout: `C:\Users\expo\projects\xtool`, branch `windows-2.x`.
That tree has unrelated uncommitted work — treat it as the user's, do not reset,
reformat, or "clean up" those files. Windows additions must be new `#if
os(Windows)` branches; the existing Apple/Linux paths stay untouched.

## Why the current path is dead

| Piece | State |
|---|---|
| `Sources/XKit/Installation/Debugger.swift` | Legacy lockdown `DebugserverClient`, iOS < 17 only. Keep as fallback. |
| `Sources/XKit/Installation/DDIMounter.swift` | `mountIfNeeded` is effectively disabled: `#warning("we can't use CFSocketStream on Linux at all")` plus `fatalError` on non-Darwin (`#if os(Linux) \|\| os(Windows)`). |
| `SDKBuilder` | Never captures `CoreDeviceDDIs`; `SDKEntry.wanted` is rooted at `Contents/Developer`, and `cleanUpXcode` deletes every other `Contents` child (`expectedXcodeChildren = ["Info.plist", "version.plist", "Developer"]`). |
| Launch | Uses the legacy lockdown debugserver, so it cannot see 17+ DVT services. |

On iOS 17+ the debugger lives behind the CoreDevice tunnel: mount the DDI, open
`com.apple.dt.debugproxy` over RSD, launch the app suspended via
`process_control_launch_app`, then drive `debugserver` through a loopback
bridge. All of those are FFI calls already available in `swift-idevice`.

## Step 1 — capture the DDI at SDK build time

> **Done differently (2026-12-08):** Xcode 27 has no `Contents/Resources/CoreDeviceDDIs`. See the S2
> row in `handoff.md` and xtool's `Windows/PORTING.md`; what follows is the original plan.

`Sources/XToolSupport/SDKBuilder.swift`

- Bump `static let sdkEpoch = 6` (line 79) to `7`: the cached SDK layout changes,
  so existing SDKs must be rebuilt rather than reused.
- After extraction (both `.buildSlim` and `.buildNormal`, both `.xip` and `.app`
  inputs), copy
  `<appDir>/Contents/Resources/CoreDeviceDDIs` to
  `<output>/Xcode.app/Contents/Resources/CoreDeviceDDIs`.
  - For `.buildSlim`, do this **before** `cleanupStageDir` is removed.
  - For `.buildNormal` with an `.app` input, do it **before** `cleanUpXcode`,
    which deletes `Contents/Resources` (it only keeps the three
    `expectedXcodeChildren`). Do not add `Resources` to that whitelist — that
    would retain far more than the DDIs.
  - `CoreDeviceDDIs` contains one directory per iOS version plus `Restore/` and
    a `BuildManifest.plist`; it is a few hundred MB, so log it and count it in
    the progress output the same way the SDK copy does.
- Keep the existing `slim-marker` semantics: a slim SDK now also owns its DDIs.

`Sources/XToolSupport/DarwinSDK.swift`

- Add an accessor next to `developerDirectory` (line 43):

  ```swift
  public var coreDeviceDDIsDirectory: URL {
      bundle.appendingPathComponent("Xcode.app/Contents/Resources/CoreDeviceDDIs", isDirectory: true)
  }
  ```

- `remove()`/`TemporaryBundle` already delete the whole bundle, so no extra
  cleanup is needed.

Watch out: `SDKBuilder` currently returns `output/Xcode.app/Contents/Developer`
for both modes, so the `Xcode.app` directory exists even in slim mode — the DDI
path above works for both.

## Step 2 — choose the DDI for the device

New file `Sources/XKit/Debug/DDISelector.swift` (name is a suggestion):

- Read `BuildManifest.plist` from `CoreDeviceDDIs`, pick the entry matching the
  device's product version / build, and return the directory holding
  `Restore/`.
- iOS 16.x still needs the old personalized `MobileImageMounter` route
  (`image_mounter_mount_personalized_rsd`); 17+ uses
  `cryptexd_install_ddi`. Branch on the device's OS version, not on the DDI
  shape.
- Fail with a clear error listing the versions present in the SDK when nothing
  matches ("run `xtool setup` to refresh the SDK").

## Step 3 — tunnel and services

New files under `Sources/XKit/Debug/`:

- `DeviceTunnel.swift` — wraps `Idevice.Provider` + `Idevice.Tunnel`, exposes the
  RSD service catalogue and `service(named:)`.
- `DebugserverConnection.swift` — `debug_proxy_connect_rsd(tunnel, service, …)`
  (check the exact FFI name in `include/idevice.h` before writing it) plus the
  gdb-remote framing (`QSetMaxPacketSize:`, `vAttachWait;`, …). The legacy
  `Debugger` actor in `Sources/XKit/Installation/Debugger.swift` already has the
  command framing for `debugserver`; reuse the wire logic, not the transport.
- `LoopbackBridge.swift` — accept a TCP connection from `lldb`/`lldb-dap` and
  pump it into the debugserver stream. `mobile-studio`'s
  `libs/device/server/src/routes/debug.rs` is the working reference for this
  bridge.

Prefer one `DebugSession` actor that owns tunnel + DDI + process + loopback, so
the CLI has a single cancellation point. Use `@Dependency` for the device
dependency, per xtool conventions; pass the session through `d`, not as
arguments.

## Step 4 — CLI surface

- New `Sources/XToolSupport/DebugCommand.swift` (ArgumentParser), registered in
  `Sources/XToolSupport/XTool.swift` under the existing `Device` group
  (currently `DevicesCommand`, `InstallCommand`, `UninstallCommand`,
  `LaunchCommand`).
- Suggested interface, kept compatible with the legacy path:

  ```
  xtool debug [--device <udid>] [--attach <pid|name> | --launch <bundle-id>]
              [--lldb] [--dap <port>]
  ```

  `--dap` is the decision point for IDE integration (VS Code); it can come
  after the raw gdb-remote path works.
- iOS < 17 keeps using `Debugger`; the new path activates when the device has an
  RSD service catalogue with `com.apple.dt.debugproxy`.

## Step 5 — wiring the package

- `Package.swift`: add `.package(path: "Packages/swift-idevice")` while the
  package has no published cross-platform release, and add
  `.product(name: "Idevice", package: "swift-idevice")` to `XKit`.
- Switch to `.package(url: …)` + `swift package edit swift-idevice --path
  Packages/swift-idevice` once S1 (all slices published) is done. This mirrors
  how `swift-rcodesign` is handled today.
- The DDI capture touches `XToolSupport`, the device work touches `XKit`; the
  `Idevice` product may need to be visible to both, so add it to both targets if
  the selector lives in `XKit`.

## Definition of done

- `xtool debug --launch com.example.app` on Windows + iOS 17 device stops at the
  entry point, and `lldb` can set a breakpoint and continue.
- The same on macOS, and `xtool debug` on Linux/WSL against a USB device with
  `usbmuxd` running.
- iOS 16.7 still works via the legacy path.
- `make lint` passes; no new `#if os(Windows)` branch replaces existing logic.

## Process

- Do not copy code from `StikDebug` (AGPL). Reference behaviour only.
- Any Rust-side fix goes upstream to `jkcoxson/idevice` as its own PR; this repo
  stays patch-free.
- Before opening the upstream PR: declare the AI assistance level, and let the
  maintainer write the PR description and review replies.
