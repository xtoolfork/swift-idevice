import CIdeviceBinary
import Foundation

/// A userspace tunnel to iOS 17+ services, created through CoreDeviceProxy.
///
/// This is the piece that replaces the legacy lockdown-only path: every
/// modern service (`com.apple.dt.debugproxy`, DDI mounting, DVT, …) lives on
/// the RSD port behind this tunnel.
public final class Tunnel {
    /// One entry of the RSD service catalogue.
    public struct Service: Sendable, CustomStringConvertible {
        public var name: String
        public var entitlement: String?
        public var port: UInt16
        public var usesRemoteXPC: Bool
        public var version: Int64

        public var description: String {
            "\(name) : \(port)\(usesRemoteXPC ? " (remote XPC)" : "")"
        }
    }

    /// The provider is kept alive because the tunnel is built from it.
    private let provider: Provider
    private let adapter: OpaquePointer
    private let handshake: OpaquePointer

    public init(provider: Provider) throws {
        var adapter: OpaquePointer?
        var handshake: OpaquePointer?
        try check(tunnel_create_usb(provider.raw, &adapter, &handshake))
        guard let adapter, let handshake else {
            throw IdeviceError(code: -1, subCode: 0, message: "tunnel is unavailable")
        }
        self.provider = provider
        self.adapter = adapter
        self.handshake = handshake
    }

    /// Convenience: discover the device, connect, and open the tunnel.
    public convenience init(udid: String) throws {
        try self.init(provider: Provider(udid: udid))
    }

    /// The RSD protocol version reported during the handshake.
    public func protocolVersion() throws -> Int {
        var version = 0
        try check(rsd_get_protocol_version(handshake, &version))
        return version
    }

    /// Every service the device advertises over RSD.
    public func services() throws -> [Service] {
        var rawServices: UnsafeMutablePointer<CRsdServiceArray>?
        try check(rsd_get_services(handshake, &rawServices))
        guard let rawServices else { return [] }
        defer { rsd_free_services(rawServices) }

        let array = rawServices.pointee
        guard let services = array.services else { return [] }

        return (0..<Int(array.count)).map { index in
            let service = services[index]
            return Service(
                name: service.name.map { String(cString: $0) } ?? "",
                entitlement: service.entitlement.map { String(cString: $0) },
                port: service.port,
                usesRemoteXPC: service.uses_remote_xpc,
                version: service.service_version
            )
        }
    }

    public func service(named name: String) throws -> Service? {
        try services().first { $0.name == name }
    }

    deinit {
        rsd_handshake_free(handshake)
        adapter_free(adapter)
    }
}
