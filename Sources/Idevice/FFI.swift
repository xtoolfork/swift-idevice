import CIdeviceBinary

/// An error returned by the Rust side of the library.
///
/// The C API hands out owned `IdeviceFfiError` pointers; every call site must
/// free them with `idevice_error_free`, which `check(_:)` does.
public struct IdeviceError: Error, CustomStringConvertible, Sendable {
    public var code: Int32
    public var subCode: Int32
    public var message: String

    public var description: String {
        if subCode == 0 {
            return "idevice error \(code): \(message)"
        }
        return "idevice error \(code)/\(subCode): \(message)"
    }
}

/// Fails if the C API returned an error object.
@inline(__always)
func check(_ error: UnsafeMutablePointer<IdeviceFfiError>?) throws {
    guard let error else { return }
    defer { idevice_error_free(error) }
    throw IdeviceError(
        code: error.pointee.code,
        subCode: error.pointee.sub_code,
        message: error.pointee.message.map { String(cString: $0) } ?? "unknown error"
    )
}

extension String {
    /// Copies a C string that the library expects to be freed with
    /// `idevice_string_free`.
    init?(takingOwnershipOf pointer: UnsafeMutablePointer<CChar>?) {
        guard let pointer else { return nil }
        defer { idevice_string_free(pointer) }
        self = String(cString: pointer)
    }
}
