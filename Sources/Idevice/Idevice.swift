import CIdeviceBinary
import Foundation

/// A failure reported by the library, with its message.
public struct IdeviceError: Error, CustomStringConvertible, Sendable {
    public var message: String
    public var description: String { message }
}

/// Runs a call of the C API (0 = success) and turns a failure into an error.
private func call(_ body: (UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>) -> Int32) throws {
    var error: UnsafeMutablePointer<CChar>?
    guard body(&error) != 0 else { return }
    let message = error.map { String(cString: $0) } ?? "unknown error"
    swift_idevice_string_free(error)
    throw IdeviceError(message: message)
}

/// strdup, which Windows' CRT spells `_strdup`; free with `deallocate()`.
private func strdupPortable(_ string: String) -> UnsafeMutablePointer<CChar> {
    let bytes = Array(string.utf8CString)
    let copy = UnsafeMutablePointer<CChar>.allocate(capacity: bytes.count)
    copy.initialize(from: bytes, count: bytes.count)
    return copy
}

/// Decodes a JSON string the library handed out, then frees it.
private func decode<T: Decodable>(
    _: T.Type,
    _ body: (UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>, UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>) -> Int32
) throws -> T {
    var json: UnsafeMutablePointer<CChar>?
    try call { body(&json, $0) }
    defer { swift_idevice_string_free(json) }
    let data = Data(String(cString: json!).utf8)
    return try JSONDecoder().decode(T.self, from: data)
}

/// A device that usbmuxd (Apple Mobile Device Service on Windows) knows about.
public struct Device: Decodable, Sendable, CustomStringConvertible {
    public enum Connection: String, Decodable, Sendable {
        case usb, network, unknown
    }

    public var udid: String
    public var connection: Connection
    public var address: String?

    public var description: String {
        "\(udid) (\(connection.rawValue)\(address.map { " \($0)" } ?? ""))"
    }

    public static func list() throws -> [Device] {
        try decode([Device].self) { swift_idevice_list_devices($0, $1) }
    }
}

/// Answers the PIN prompt the device shows during a first pair-setup.
public typealias PinPrompt = @Sendable () -> String?

/// Bridges a Swift closure to the C callback; keeps the last answer alive
/// until the next call, as the C API requires.
private final class PinBox {
    let prompt: PinPrompt
    var answer: UnsafeMutablePointer<CChar>?

    init(_ prompt: @escaping PinPrompt) {
        self.prompt = prompt
    }

    deinit { answer?.deallocate() }

    static let callback: swift_idevice_pin_callback = { context in
        let box = Unmanaged<PinBox>.fromOpaque(context!).takeUnretainedValue()
        box.answer?.deallocate()
        box.answer = box.prompt().map(strdupPortable)
        return UnsafePointer(box.answer)
    }

    /// Calls `body` with the C callback and context (both nil without a prompt).
    static func with<T>(
        _ prompt: PinPrompt?,
        _ body: (swift_idevice_pin_callback?, UnsafeMutableRawPointer?) throws -> T
    ) rethrows -> T {
        guard let prompt else { return try body(nil, nil) }
        let box = PinBox(prompt)
        return try withExtendedLifetime(box) {
            try body(callback, Unmanaged.passUnretained(box).toOpaque())
        }
    }
}

public enum RemotePairing {
    /// Makes a remote pairing over USB and writes it to `file`, so that
    /// `Session(address:…)` later needs neither cable nor PIN.
    public static func pairOverUSB(
        udid: String,
        hostname: String,
        file: URL,
        pin: PinPrompt? = nil
    ) throws {
        try PinBox.with(pin) { callback, context in
            try call { swift_idevice_pair_usb(udid, hostname, file.path, callback, context, $0) }
        }
    }
}

/// An iOS 17+ CoreDevice tunnel to one device, and what runs over it.
///
/// Calls block. The library serializes them per session, so a session can be
/// shared between threads.
public final class Session: @unchecked Sendable {
    public struct Info: Decodable, Sendable {
        public struct Service: Decodable, Sendable, CustomStringConvertible {
            public var name: String
            public var port: UInt16
            public var description: String { "\(name) : \(port)" }
        }

        public var protocolVersion: Int
        public var uuid: String
        public var services: [Service]
        /// Device properties from the RSD handshake (`ProductVersion`, `UniqueChipID`…).
        public var properties: [String: JSONValue]
    }

    private let raw: OpaquePointer

    /// The tunnel over USB.
    public init(udid: String) throws {
        var session: OpaquePointer?
        try call { swift_idevice_session_open_usb(udid, &session, $0) }
        raw = session!
    }

    /// The tunnel over Wi-Fi through lockdown (TCP 62078) at `address`, authenticated with the
    /// host's lockdown pairing record; works when usbmuxd doesn't list the device.
    public init(lockdownAddress address: String, pairingRecord: URL) throws {
        var session: OpaquePointer?
        try call { swift_idevice_session_open_lockdown_tcp(address, pairingRecord.path, &session, $0) }
        raw = session!
    }

    /// The tunnel over the network (`_remotepairing._tcp`, usually port 49152).
    /// `pairingFile` keeps this host's remote pairing; without a trusted one the
    /// device shows a PIN and `pin` is asked for it.
    public init(
        address: String,
        port: UInt16 = 49152,
        hostname: String,
        pairingFile: URL,
        pin: PinPrompt? = nil
    ) throws {
        var session: OpaquePointer?
        try PinBox.with(pin) { callback, context in
            try call {
                swift_idevice_session_open_network(
                    address, port, hostname, pairingFile.path, callback, context, &session, $0
                )
            }
        }
        raw = session!
    }

    deinit { swift_idevice_session_free(raw) }

    public func info() throws -> Info {
        try decode(Info.self) { swift_idevice_session_info(raw, $0, $1) }
    }

    /// Mounts the personalized developer disk image from `directory` (holding
    /// `Restore/BuildManifest.plist`), unless one is mounted. Returns whether
    /// this call mounted it.
    @discardableResult
    public func mountDeveloperDiskImage(from directory: URL) throws -> Bool {
        var mounted: UInt8 = 0
        try call { swift_idevice_session_mount_ddi(raw, directory.path, &mounted, $0) }
        return mounted != 0
    }

    /// Launches an installed app and returns its pid.
    public func launch(
        bundleID: String,
        arguments: [String] = [],
        suspended: Bool = false,
        killExisting: Bool = true
    ) throws -> UInt64 {
        var pid: UInt64 = 0
        let cArguments = arguments.map { strdupPortable($0) }
        defer { cArguments.forEach { $0.deallocate() } }
        let pointers = cArguments.map { UnsafePointer($0) as UnsafePointer<CChar>? }
        try pointers.withUnsafeBufferPointer { argv in
            try call {
                swift_idevice_session_launch(
                    raw, bundleID, argv.baseAddress, argv.count,
                    suspended ? 1 : 0, killExisting ? 1 : 0, &pid, $0
                )
            }
        }
        return pid
    }

    /// Serves the device's debugserver on 127.0.0.1 for lldb
    /// (`process connect connect://127.0.0.1:<port>`) until the session ends.
    /// Port 0 picks a free one. Returns the port.
    public func startDebugserverBridge(port: UInt16 = 0) throws -> UInt16 {
        var bound: UInt16 = 0
        try call { swift_idevice_session_debugserver_bridge(raw, port, &bound, $0) }
        return bound
    }

    /// The screen as PNG, or JPEG with `jpeg`.
    public func screenshot(jpeg: Bool = false) throws -> Data {
        var bytes: UnsafeMutablePointer<UInt8>?
        var count = 0
        try call { swift_idevice_session_screenshot(raw, jpeg ? 1 : 0, &bytes, &count, $0) }
        defer { swift_idevice_data_free(bytes, count) }
        return Data(bytes: bytes!, count: count)
    }

    /// Taps at a point given as fractions (0...1) of the screen's width and height.
    public func tap(x: Double, y: Double) throws {
        let (nx, ny) = (Self.normalized(x), Self.normalized(y))
        try call { swift_idevice_session_touch(raw, nx, ny, nx, ny, 0, 0, $0) }
    }

    /// Drags (swipes) between two points given as fractions of the screen.
    public func swipe(
        from start: (x: Double, y: Double),
        to end: (x: Double, y: Double),
        steps: UInt32 = 20,
        delayMilliseconds: UInt64 = 10
    ) throws {
        try call {
            swift_idevice_session_touch(
                raw, Self.normalized(start.x), Self.normalized(start.y),
                Self.normalized(end.x), Self.normalized(end.y), steps, delayMilliseconds, $0
            )
        }
    }

    /// Taps points given as fractions of the screen one after another in one touch session.
    public func tap(points: [(x: Double, y: Double)], holdMilliseconds: UInt64 = 120, gapMilliseconds: UInt64 = 60) throws {
        let xs = points.map { Self.normalized($0.x) }
        let ys = points.map { Self.normalized($0.y) }
        try call { swift_idevice_session_tap_points(raw, xs, ys, xs.count, holdMilliseconds, gapMilliseconds, $0) }
    }

    /// Types ASCII text into the focused field.
    public func type(_ text: String) throws {
        try call { swift_idevice_session_type_text(raw, text, $0) }
    }

    /// Presses a hardware button by HID usage page and usage.
    public func pressButton(usagePage: UInt32, usage: UInt32, holdMilliseconds: UInt64 = 100) throws {
        try call { swift_idevice_session_press_button(raw, usagePage, usage, holdMilliseconds, $0) }
    }

    private static func normalized(_ fraction: Double) -> UInt16 {
        UInt16((min(max(fraction, 0), 1) * 65535).rounded())
    }

    public struct SymbolFile: Decodable, Sendable {
        /// The file's path on the device.
        public var path: String
        public var size: UInt64
    }

    /// Downloads the device's dyld shared cache (`com.apple.dt.remoteFetchSymbols`, what Xcode
    /// does when it prepares a device) into `directory`, each file at its device path.
    /// `progress` gets bytes done and the total.
    public func fetchSymbols(
        into directory: URL,
        progress: (@Sendable (UInt64, UInt64) -> Void)? = nil
    ) throws -> [SymbolFile] {
        let box = ProgressBox(progress)
        return try withExtendedLifetime(box) {
            let context = Unmanaged.passUnretained(box).toOpaque()
            return try decode([SymbolFile].self) { json, error in
                swift_idevice_session_fetch_symbols(
                    raw, directory.path, progress == nil ? nil : ProgressBox.callback, context, json, error
                )
            }
        }
    }
}

private final class ProgressBox {
    let report: (@Sendable (UInt64, UInt64) -> Void)?

    init(_ report: (@Sendable (UInt64, UInt64) -> Void)?) {
        self.report = report
    }

    static let callback: swift_idevice_progress_callback = { context, done, total in
        Unmanaged<ProgressBox>.fromOpaque(context!).takeUnretainedValue().report?(done, total)
    }
}

/// A JSON value, for the free-form device properties.
public enum JSONValue: Decodable, Sendable, CustomStringConvertible {
    case string(String), number(Double), integer(Int64), bool(Bool), array([JSONValue])
    case object([String: JSONValue]), null

    public init(from decoder: Decoder) throws {
        let container = try decoder.singleValueContainer()
        if container.decodeNil() {
            self = .null
        } else if let value = try? container.decode(Bool.self) {
            self = .bool(value)
        } else if let value = try? container.decode(Int64.self) {
            self = .integer(value)
        } else if let value = try? container.decode(Double.self) {
            self = .number(value)
        } else if let value = try? container.decode(String.self) {
            self = .string(value)
        } else if let value = try? container.decode([JSONValue].self) {
            self = .array(value)
        } else {
            self = .object(try container.decode([String: JSONValue].self))
        }
    }

    public var description: String {
        switch self {
        case .string(let value): value
        case .number(let value): "\(value)"
        case .integer(let value): "\(value)"
        case .bool(let value): "\(value)"
        case .array(let value): "\(value)"
        case .object(let value): "\(value)"
        case .null: "null"
        }
    }
}

// MARK: - XCTest

/// One event of a test run on the device, as `swift_idevice_run_xctest` reports it.
public struct XCTestEvent: Decodable, Sendable {
    public enum Kind: String, Decodable, Sendable {
        case planStarted, planFinished, suiteStarted, suiteFinished
        case caseStarted, caseFinished, caseFailed, log, error
    }

    public var event: Kind
    public var suite: String?
    public var `class`: String?
    public var method: String?
    /// For `caseFinished`: passed, failed or skipped.
    public var status: String?
    public var message: String?
    public var file: String?
    public var line: Int?
    public var duration: Double?
    public var runCount: Int?
    public var failures: Int?
    public var unexpected: Int?
    public var skipped: Int?
}

/// Receives test events, possibly on another thread.
public typealias XCTestEventHandler = @Sendable (XCTestEvent) -> Void

private final class EventBox {
    let handler: XCTestEventHandler
    init(_ handler: @escaping XCTestEventHandler) { self.handler = handler }

    static let callback: swift_idevice_event_callback = { context, json in
        guard let context, let json else { return }
        let box = Unmanaged<EventBox>.fromOpaque(context).takeUnretainedValue()
        let data = Data(String(cString: json).utf8)
        if let event = try? JSONDecoder().decode(XCTestEvent.self, from: data) {
            box.handler(event)
        }
    }
}

public enum XCTestRun {
    /// Runs the test bundle of the installed runner app `runnerBundleID` (executable
    /// `<Tests>-Runner`, bundle in `PlugIns/<Tests>.xctest`) on the device `udid`, until
    /// the test plan ends; blocks. Returns the number of failed test cases.
    public static func run(
        udid: String,
        runnerBundleID: String,
        targetBundleID: String? = nil,
        onlyTesting: [String]? = nil,
        timeoutSeconds: UInt32 = 0,
        onEvent: @escaping XCTestEventHandler
    ) throws -> Int {
        let box = EventBox(onEvent)
        let context = Unmanaged.passRetained(box)
        defer { context.release() }
        let filter = try onlyTesting.map { String(decoding: try JSONEncoder().encode($0), as: UTF8.self) }
        var failures: UInt64 = 0
        try call { error in
            withOptionalCString(targetBundleID) { target in
                withOptionalCString(filter) { filter in
                    swift_idevice_run_xctest(
                        udid, runnerBundleID, target, filter, timeoutSeconds,
                        EventBox.callback, context.toOpaque(), &failures, error
                    )
                }
            }
        }
        return Int(failures)
    }
}

private func withOptionalCString<R>(_ string: String?, _ body: (UnsafePointer<CChar>?) -> R) -> R {
    guard let string else { return body(nil) }
    return string.withCString(body)
}
