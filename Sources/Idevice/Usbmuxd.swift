import CIdeviceBinary
import Foundation

/// Device discovery through usbmuxd.
public enum Usbmuxd {
    /// A device as reported by usbmuxd. Unlike lockdown, this needs no pairing
    /// session, so it is the first thing to call.
    public struct Device: Sendable, CustomStringConvertible {
        public var udid: String
        /// The usbmux "device id". Opaque, and can change across reconnects.
        public var deviceID: UInt32
        /// 1 = USB, 2 = network, 3 = unknown.
        public var connectionType: UInt8

        public var isUSB: Bool { connectionType == 1 }

        public var description: String {
            "\(udid) (id: \(deviceID), \(isUSB ? "USB" : "network/unknown"))"
        }
    }

    /// Lists the devices currently known to usbmuxd.
    public static func devices() throws -> [Device] {
        var connection: OpaquePointer?
        try check(idevice_usbmuxd_new_default_connection(0, &connection))
        guard let connection else { return [] }
        defer { idevice_usbmuxd_connection_free(connection) }

        var rawDevices: UnsafeMutablePointer<OpaquePointer?>?
        var count: Int32 = 0
        try check(idevice_usbmuxd_get_devices(connection, &rawDevices, &count))
        guard let rawDevices else { return [] }

        // `get_devices` hands over both the array and each element.
        let freeList = { idevice_usbmuxd_device_list_free(rawDevices, count) }
        var devices: [Device] = []
        devices.reserveCapacity(Int(count))
        for index in 0..<Int(count) {
            guard let raw = rawDevices[index] else { continue }
            guard let udid = String(takingOwnershipOf: idevice_usbmuxd_device_get_udid(raw)) else {
                continue
            }
            devices.append(Device(
                udid: udid,
                deviceID: idevice_usbmuxd_device_get_device_id(raw),
                connectionType: idevice_usbmuxd_device_get_connection_type(raw)
            ))
        }
        freeList()
        return devices
    }
}
