import Foundation
import Idevice

// Smoke test for the whole iOS 17+ debug flow.
//
//   IdeviceSpike list
//   IdeviceSpike <connection> info
//   IdeviceSpike <connection> mount <ddi directory>
//   IdeviceSpike <connection> launch <bundle id> [arguments…]
//   IdeviceSpike <connection> debug <bundle id> [<ddi directory>]
//       mount if needed, launch suspended, serve debugserver for lldb
//   IdeviceSpike pair-usb <udid> <pairing file>
//       remote pairing over USB, so --address works afterwards without a PIN
//
// <connection>: --udid <udid> (USB; default: the first USB device), or
// --address <ip> --pairing <file> [--port 49152] (Wi-Fi; asks for the PIN the
// device shows the first time).

let hostname = "swift-idevice"
var arguments = Array(CommandLine.arguments.dropFirst())

@MainActor func take(_ name: String) -> String? {
    guard let index = arguments.firstIndex(of: name), index + 1 < arguments.count else { return nil }
    let value = arguments[index + 1]
    arguments.removeSubrange(index...index + 1)
    return value
}

func fail(_ message: String) -> Never {
    FileHandle.standardError.write(Data("\(message)\n".utf8))
    exit(1)
}

let pinPrompt: PinPrompt = {
    print("Enter the PIN shown on the device: ", terminator: "")
    return readLine()
}

@MainActor func openSession() throws -> Session {
    if let address = take("--address") {
        guard let pairing = take("--pairing") else { fail("--address needs --pairing <file>") }
        let port = take("--port").flatMap(UInt16.init) ?? 49152
        print("Opening the tunnel at \(address):\(port)…")
        return try Session(
            address: address, port: port, hostname: hostname,
            pairingFile: URL(fileURLWithPath: pairing), pin: pinPrompt
        )
    }
    let udid: String
    if let requested = take("--udid") {
        udid = requested
    } else {
        let devices = try Device.list()
        guard let device = devices.first(where: { $0.connection == .usb }) else {
            fail("No USB device reported by usbmuxd (\(devices.count) device(s) in total).")
        }
        udid = device.udid
    }
    print("Opening the tunnel to \(udid) over USB…")
    return try Session(udid: udid)
}

do {
    if arguments.first == "list" {
        let devices = try Device.list()
        print(devices.isEmpty ? "No devices reported by usbmuxd." : devices.map(\.description).joined(separator: "\n"))
        exit(devices.isEmpty ? 1 : 0)
    }
    if arguments.first == "pair-usb" {
        guard arguments.count == 3 else { fail("usage: pair-usb <udid> <pairing file>") }
        try RemotePairing.pairOverUSB(
            udid: arguments[1], hostname: hostname, file: URL(fileURLWithPath: arguments[2]), pin: pinPrompt
        )
        print("Wrote \(arguments[2])")
        exit(0)
    }

    let session = try openSession()
    let command = arguments.first ?? "info"
    switch command {
    case "info":
        let info = try session.info()
        print("RSD protocol version \(info.protocolVersion), \(info.services.count) services")
        for key in ["ProductType", "ProductVersion", "BuildVersion", "UniqueDeviceID"] {
            if let value = info.properties[key] { print("  \(key): \(value)") }
        }
        for service in info.services { print("  \(service)") }
    case "mount":
        guard arguments.count == 2 else { fail("usage: mount <ddi directory>") }
        let mounted = try session.mountDeveloperDiskImage(from: URL(fileURLWithPath: arguments[1]))
        print(mounted ? "Mounted the developer disk image." : "A developer disk image was already mounted.")
    case "launch":
        guard arguments.count >= 2 else { fail("usage: launch <bundle id> [arguments…]") }
        print("pid \(try session.launch(bundleID: arguments[1], arguments: Array(arguments.dropFirst(2))))")
    case "debug":
        guard arguments.count >= 2 else { fail("usage: debug <bundle id> [<ddi directory>]") }
        if arguments.count >= 3 {
            try session.mountDeveloperDiskImage(from: URL(fileURLWithPath: arguments[2]))
        }
        let pid = try session.launch(bundleID: arguments[1], suspended: true)
        let port = try session.startDebugserverBridge()
        print("Launched \(arguments[1]) suspended, pid \(pid).")
        print("In lldb: process connect connect://127.0.0.1:\(port)  then  attach \(pid)")
        print("Press Enter to stop.")
        _ = readLine()
    default:
        fail("unknown command \(command)")
    }
} catch {
    fail("error: \(error)")
}
