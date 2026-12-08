import Foundation
import Idevice

// Spike: prove that we can discover a device, open the CoreDeviceProxy tunnel,
// and read the RSD service catalogue from Swift on this host.
//
//   IdeviceSpike [udid]

do {
    let devices = try Usbmuxd.devices()
    guard !devices.isEmpty else {
        print("No devices reported by usbmuxd.")
        exit(1)
    }

    print("Devices:")
    for device in devices {
        print("  \(device)")
    }

    let requestedUDID = CommandLine.arguments.dropFirst().first
    let udid = requestedUDID
        ?? devices.first(where: \.isUSB)?.udid
        ?? devices[0].udid

    print("Connecting to \(udid)…")
    let tunnel = try Tunnel(udid: udid)
    print("RSD protocol version: \(try tunnel.protocolVersion())")

    let services = try tunnel.services()
    print("RSD services: \(services.count)")
    for service in services.sorted(by: { $0.name < $1.name }) {
        print("  \(service)")
    }

    for interesting in ["com.apple.dt.debugproxy", "com.apple.mobile.mobile_image_mounter"] {
        if let service = try tunnel.service(named: interesting) {
            print("found \(service)")
        }
    }
} catch {
    FileHandle.standardError.write(Data("error: \(error)\n".utf8))
    exit(1)
}
