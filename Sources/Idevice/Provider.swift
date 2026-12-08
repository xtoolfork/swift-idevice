import CIdeviceBinary
import Foundation

/// A connection source for lockdown (and, through it, the tunnel).
///
/// Wraps `IdeviceProviderHandle`. Keep it alive for as long as anything
/// created from it is in use.
public final class Provider {
    let raw: OpaquePointer

    public init(udid: String, deviceID: UInt32, label: String = "swift-idevice") throws {
        var address: OpaquePointer?
        try check(idevice_usbmuxd_default_addr_new(&address))
        guard let address else {
            throw IdeviceError(code: -1, subCode: 0, message: "usbmuxd address is unavailable")
        }

        var provider: OpaquePointer?
        let error = usbmuxd_provider_new(address, 0, udid, deviceID, label, &provider)
        if let error {
            // `usbmuxd_provider_new` only takes ownership of the address once
            // its arguments are validated, so free it ourselves on failure.
            idevice_usbmuxd_addr_free(address)
            defer { idevice_error_free(error) }
            throw IdeviceError(
                code: error.pointee.code,
                subCode: error.pointee.sub_code,
                message: error.pointee.message.map { String(cString: $0) } ?? "unknown error"
            )
        }
        guard let provider else {
            idevice_usbmuxd_addr_free(address)
            throw IdeviceError(code: -1, subCode: 0, message: "provider is unavailable")
        }
        self.raw = provider
    }

    /// Looks the device up in usbmuxd by UDID.
    public convenience init(udid: String, label: String = "swift-idevice") throws {
        guard let device = try Usbmuxd.devices().first(where: { $0.udid == udid }) else {
            throw IdeviceError(code: -1, subCode: 0, message: "device \(udid) is not connected")
        }
        try self.init(udid: udid, deviceID: device.deviceID, label: label)
    }

    deinit {
        idevice_provider_free(raw)
    }
}
