# swift-idevice

Swift bindings to [`idevice`](https://github.com/jkcoxson/idevice) for iOS 17+
on-device debugging from **macOS, Linux and Windows**, built the way
[swift-rcodesign](https://github.com/xtool-org/swift-rcodesign) is: a small Rust
crate (`src/`) over the upstream crate exposes a narrow C API made for the job,
`scripts/build.sh` packages it in a SwiftPM artifact bundle, and `Idevice` is the
Swift API on top. Consumers of a published package need Swift 6.2+, not Rust.

The first consumer is [`xtool`](https://github.com/xtool-org/xtool).

## API

```swift
import Idevice

let session = try Session(udid: udid)            // CoreDevice tunnel over USB
// or over Wi-Fi (`_remotepairing._tcp`); the first time the device shows a PIN:
// try Session(address: "192.168.0.10", hostname: "my-pc", pairingFile: url) { readLine() }

try session.mountDeveloperDiskImage(from: ddiDirectory)  // personalized, via Apple's TSS
let pid = try session.launch(bundleID: "com.example.App", suspended: true)
let port = try session.startDebugserverBridge()
// lldb: process connect connect://127.0.0.1:<port>, then attach <pid>
```

Also `Device.list()` (usbmuxd), `Session.info()` (RSD services and device
properties) and `RemotePairing.pairOverUSB(…)` (a remote pairing made over the
cable, so Wi-Fi sessions need no PIN). `ddiDirectory` holds
`Restore/BuildManifest.plist`, the images and `Firmware/*.trustcache`: xtool's
Darwin SDK has it at `DeveloperDiskImages/iOS`. The C contract is
`include/swift_idevice.h`.

`IdeviceSpike` drives all of it from the command line (`list`, `info`, `mount`,
`launch`, `debug`, `pair-usb`); see the top of `Sources/IdeviceSpike/main.swift`.

## Building

Rust comes from `rust-toolchain.toml` (1.95.0, as swift-rcodesign).

```sh
make build          # scripts/build.sh: every slice this host can build
swift build
```

`RUST_TARGETS=<target> scripts/build.sh` builds one slice. On Windows run it
from Git Bash with the MSVC environment (xtool's `Windows/env.sh`).

### Windows ships a DLL

On Windows the bundle holds `swift_idevice.dll` plus its import library, and the
consumer must put the DLL next to its executable. A second Rust staticlib can't
share an executable with another one (xtool links swift-rcodesign): both carry
Rust's std and the link fails with `duplicate symbol: rust_eh_personality` /
`std::panicking::EMPTY_PANIC`, even with the same toolchain. The DLL exports only
`swift_idevice_*`. Linux and macOS will need the same once xtool links this
package there (`.so`/`.dylib`); not done yet.

## Code style

- Swift follows xtool (`.swiftlint.yml` is its config); `XTL_CI=1 swift build`
  turns warnings into errors.
- Rust: `cargo fmt`, `cargo clippy -- -D warnings`.
- `make lint` runs both (SwiftLint is not distributed for Windows).

## License

MIT, matching xtool. `idevice` is MIT as well. No code is taken from
AGPL-licensed projects.
