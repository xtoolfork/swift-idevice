//! A narrow C API over the `idevice` crate for xtool: list devices, open the
//! iOS 17+ CoreDevice tunnel (USB or Wi-Fi), mount the developer disk image,
//! launch an app and bridge debugserver to a local port for lldb.
//!
//! See include/swift_idevice.h for the contract. Every entry point returns 0 on
//! success and 1 on failure, with an owned message in `*error` (free it with
//! `swift_idevice_string_free`). Rust panics are caught at the ABI.

use std::ffi::{CStr, CString, c_char, c_void};
use std::net::{IpAddr, SocketAddr};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::LazyLock;

use idevice::core_device_proxy::CoreDeviceProxy;
use idevice::dvt::process_control::ProcessControlClient;
use idevice::dvt::remote_server::RemoteServerClient;
use idevice::mobile_image_mounter::ImageMounter;
use idevice::remote_pairing::{
    RemotePairingClient, RpPairingFile, RpPairingSocket, connect_tls_psk_tunnel_native,
};
use idevice::rsd::RsdHandshake;
use idevice::tcp::adapter::Adapter;
use idevice::tcp::handle::AdapterHandle;
use idevice::usbmuxd::{Connection, UsbmuxdAddr, UsbmuxdConnection};
use idevice::{IdeviceError, IdeviceService, RemoteXpcClient, RsdService};
use tokio::io::copy_bidirectional;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex;
use tokio::task::JoinHandle;

const LABEL: &str = "swift-idevice";
const DEBUGPROXY: &str = "com.apple.internal.dt.remote.debugproxy";
const UNTRUSTED_TUNNEL: &str = "com.apple.internal.dt.coredevice.untrusted.tunnelservice";

static RUNTIME: LazyLock<tokio::runtime::Runtime> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("swift-idevice")
        .build()
        .expect("tokio runtime")
});

type Result<T> = std::result::Result<T, String>;

fn ierr(context: &str) -> impl FnOnce(IdeviceError) -> String + '_ {
    move |e| format!("{context}: {e}")
}

// MARK: - ABI helpers

fn guarded(error: *mut *mut c_char, body: impl FnOnce() -> Result<()>) -> i32 {
    if !error.is_null() {
        unsafe { *error = std::ptr::null_mut() };
    }
    let message = match catch_unwind(AssertUnwindSafe(body)) {
        Ok(Ok(())) => return 0,
        Ok(Err(message)) => message,
        Err(panic) => {
            let detail = panic
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| panic.downcast_ref::<&str>().copied())
                .unwrap_or("unknown panic");
            format!("internal error: {detail}")
        }
    };
    if !error.is_null() {
        unsafe { *error = owned_string(message) };
    }
    1
}

fn owned_string(value: String) -> *mut c_char {
    CString::new(value.replace('\0', " "))
        .expect("no interior NUL")
        .into_raw()
}

fn string_arg(value: *const c_char, name: &str) -> Result<String> {
    if value.is_null() {
        return Err(format!("{name} is NULL"));
    }
    unsafe { CStr::from_ptr(value) }
        .to_str()
        .map(str::to_owned)
        .map_err(|_| format!("{name} is not UTF-8"))
}

fn out<T>(pointer: *mut T, name: &str) -> Result<*mut T> {
    if pointer.is_null() {
        Err(format!("{name} is NULL"))
    } else {
        Ok(pointer)
    }
}

/// # Safety
/// Arguments follow include/swift_idevice.h: strings are NUL-terminated UTF-8,
/// out-pointers are valid for writes, and sessions come from this library.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn swift_idevice_string_free(value: *mut c_char) {
    if !value.is_null() {
        drop(unsafe { CString::from_raw(value) });
    }
}

// MARK: - Devices

/// JSON array of `{"udid", "connection": "usb"|"network"|"unknown", "address"?}`.
///
/// # Safety
/// Arguments follow include/swift_idevice.h: strings are NUL-terminated UTF-8,
/// out-pointers are valid for writes, and sessions come from this library.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn swift_idevice_list_devices(
    out_json: *mut *mut c_char,
    error: *mut *mut c_char,
) -> i32 {
    guarded(error, || {
        let out_json = out(out_json, "out_json")?;
        let devices = RUNTIME.block_on(async {
            let mut usbmuxd = UsbmuxdConnection::default()
                .await
                .map_err(ierr("connecting to usbmuxd"))?;
            usbmuxd.get_devices().await.map_err(ierr("listing devices"))
        })?;
        let list: Vec<_> = devices
            .iter()
            .map(|d| {
                let (connection, address) = match &d.connection_type {
                    Connection::Usb => ("usb", None),
                    Connection::Network(ip) => ("network", Some(ip.to_string())),
                    Connection::Unknown(_) => ("unknown", None),
                };
                serde_json::json!({ "udid": d.udid, "connection": connection, "address": address })
            })
            .collect();
        unsafe { *out_json = owned_string(serde_json::Value::Array(list).to_string()) };
        Ok(())
    })
}

// MARK: - PIN prompt

pub type PinCallback = Option<extern "C" fn(context: *mut c_void) -> *const c_char>;

#[derive(Clone, Copy)]
struct PinPrompt {
    callback: PinCallback,
    context: *mut c_void,
}
unsafe impl Send for PinPrompt {}
unsafe impl Sync for PinPrompt {}

impl PinPrompt {
    /// The device shows a PIN only for a first pair-setup; an empty answer
    /// makes that fail, which is the right outcome when nobody can type it.
    fn read(self) -> String {
        let Some(callback) = self.callback else {
            return String::new();
        };
        let pin = callback(self.context);
        if pin.is_null() {
            return String::new();
        }
        unsafe { CStr::from_ptr(pin) }
            .to_string_lossy()
            .trim()
            .to_owned()
    }
}

// MARK: - Progress

pub type ProgressCallback = Option<extern "C" fn(context: *mut c_void, done: u64, total: u64)>;

#[derive(Clone, Copy)]
struct Progress {
    callback: ProgressCallback,
    context: *mut c_void,
}
unsafe impl Send for Progress {}
unsafe impl Sync for Progress {}

impl Progress {
    fn report(self, done: u64, total: u64) {
        if let Some(callback) = self.callback {
            callback(self.context, done, total);
        }
    }
}

fn read_pairing(path: &str, hostname: &str) -> Result<RpPairingFile> {
    match std::fs::read(path) {
        Ok(bytes) => RpPairingFile::from_bytes(&bytes).map_err(ierr("reading the remote pairing")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(RpPairingFile::generate(hostname)),
        Err(e) => Err(format!("reading {path}: {e}")),
    }
}

fn write_pairing(path: &str, file: &RpPairingFile) -> Result<()> {
    if let Some(parent) = Path::new(path).parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("creating {}: {e}", parent.display()))?;
    }
    std::fs::write(path, file.to_bytes()).map_err(|e| format!("writing {path}: {e}"))
}

// MARK: - Session

pub struct Session {
    adapter: AdapterHandle,
    handshake: Mutex<RsdHandshake>,
    bridges: std::sync::Mutex<Vec<JoinHandle<()>>>,
}

impl Drop for Session {
    fn drop(&mut self) {
        for bridge in self.bridges.lock().unwrap().drain(..) {
            bridge.abort();
        }
    }
}

async fn usb_tunnel(udid: &str) -> Result<(AdapterHandle, RsdHandshake)> {
    let mut usbmuxd = UsbmuxdConnection::default()
        .await
        .map_err(ierr("connecting to usbmuxd"))?;
    let device = usbmuxd
        .get_device(udid)
        .await
        .map_err(ierr("finding the device"))?;
    let provider = device.to_provider(UsbmuxdAddr::default(), LABEL);
    proxy_tunnel(&provider).await
}

/// Lockdown straight over TCP (port 62078) with the host's lockdown pairing record, no usbmuxd:
/// how a device on Wi-Fi is reached when Apple Mobile Device Service doesn't list it.
async fn lockdown_tcp_tunnel(
    address: &str,
    pairing_record: &str,
) -> Result<(AdapterHandle, RsdHandshake, JoinHandle<()>)> {
    use idevice::heartbeat::HeartbeatClient;
    use idevice::lockdown::LockdownClient;
    use idevice::provider::IdeviceProvider;

    let addr: IpAddr = address.parse().map_err(|e| format!("bad address {address}: {e}"))?;
    let pairing_file = idevice::pairing_file::PairingFile::read_from_file(pairing_record)
        .map_err(ierr("reading the pairing record"))?;
    let provider = idevice::provider::TcpProvider {
        addr,
        scope_id: None,
        pairing_file: pairing_file.clone(),
        label: LABEL.to_string(),
    };

    // Over Wi-Fi, iOS drops a started service at once unless a heartbeat and the lockdown
    // control connection stay open; both live as long as the session.
    let mut heartbeat = HeartbeatClient::connect(&provider)
        .await
        .map_err(ierr("starting the heartbeat"))?;
    let mut lockdown = LockdownClient::connect(&provider)
        .await
        .map_err(ierr("connecting to lockdown"))?;
    lockdown
        .start_session(&pairing_file)
        .await
        .map_err(ierr("lockdown session"))?;
    let (port, ssl) = lockdown
        .start_service(CoreDeviceProxy::service_name())
        .await
        .map_err(ierr("starting CoreDeviceProxy"))?;
    let mut device = provider
        .connect(port)
        .await
        .map_err(ierr("connecting to CoreDeviceProxy"))?;
    if ssl {
        device
            .start_session(&pairing_file, false)
            .await
            .map_err(ierr("CoreDeviceProxy TLS"))?;
    }
    let keepalive = RUNTIME.spawn(async move {
        let _lockdown = lockdown;
        while heartbeat.get_marco(15).await.is_ok() {
            if heartbeat.send_polo().await.is_err() {
                break;
            }
        }
        std::future::pending::<()>().await;
    });

    let proxy = CoreDeviceProxy::new(device)
        .await
        .map_err(ierr("CoreDeviceProxy handshake"))?;
    let rsd_port = proxy.tunnel_info().server_rsd_port;
    let mut adapter = proxy
        .create_software_tunnel()
        .map_err(ierr("creating the tunnel"))?
        .to_async_handle();
    let stream = adapter
        .connect(rsd_port)
        .await
        .map_err(|e| format!("connecting to RSD: {e}"))?;
    let handshake = RsdHandshake::new(stream)
        .await
        .map_err(ierr("RSD handshake"))?;
    Ok((adapter, handshake, keepalive))
}

async fn proxy_tunnel(provider: &dyn idevice::provider::IdeviceProvider) -> Result<(AdapterHandle, RsdHandshake)> {
    let proxy = CoreDeviceProxy::connect(provider)
        .await
        .map_err(ierr("starting CoreDeviceProxy"))?;
    let rsd_port = proxy.tunnel_info().server_rsd_port;
    let mut adapter = proxy
        .create_software_tunnel()
        .map_err(ierr("creating the tunnel"))?
        .to_async_handle();
    let stream = adapter
        .connect(rsd_port)
        .await
        .map_err(|e| format!("connecting to RSD: {e}"))?;
    let handshake = RsdHandshake::new(stream)
        .await
        .map_err(ierr("RSD handshake"))?;
    Ok((adapter, handshake))
}

fn session_out(out_session: *mut *mut Session, adapter: AdapterHandle, handshake: RsdHandshake) {
    let session = Session {
        adapter,
        handshake: Mutex::new(handshake),
        bridges: std::sync::Mutex::new(Vec::new()),
    };
    unsafe { *out_session = Box::into_raw(Box::new(session)) };
}

/// Opens the tunnel over USB (through usbmuxd / Apple Mobile Device Service).
///
/// # Safety
/// Arguments follow include/swift_idevice.h: strings are NUL-terminated UTF-8,
/// out-pointers are valid for writes, and sessions come from this library.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn swift_idevice_session_open_usb(
    udid: *const c_char,
    out_session: *mut *mut Session,
    error: *mut *mut c_char,
) -> i32 {
    guarded(error, || {
        let out_session = out(out_session, "out_session")?;
        let udid = string_arg(udid, "udid")?;
        let (adapter, handshake) = RUNTIME.block_on(usb_tunnel(&udid))?;
        session_out(out_session, adapter, handshake);
        Ok(())
    })
}

/// Opens the tunnel over Wi-Fi through lockdown on `address` (TCP 62078), authenticated with the
/// lockdown pairing record at `pairing_record` (e.g. from C:\ProgramData\Apple\Lockdown).
///
/// # Safety
/// Arguments follow include/swift_idevice.h.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn swift_idevice_session_open_lockdown_tcp(
    address: *const c_char,
    pairing_record: *const c_char,
    out_session: *mut *mut Session,
    error: *mut *mut c_char,
) -> i32 {
    guarded(error, || {
        let out_session = out(out_session, "out_session")?;
        let address = string_arg(address, "address")?;
        let record = string_arg(pairing_record, "pairing_record")?;
        let (adapter, handshake, keepalive) = RUNTIME.block_on(lockdown_tcp_tunnel(&address, &record))?;
        session_out(out_session, adapter, handshake);
        unsafe { (**out_session).bridges.lock().unwrap().push(keepalive) };
        Ok(())
    })
}

/// Opens the tunnel over the network through the device's `_remotepairing._tcp`
/// service (Wi-Fi). `pairing_path` holds this host's remote pairing; if it is
/// missing or the device doesn't trust it, a pair-setup runs and the device
/// shows a PIN, read through `pin`. The file is written back afterwards.
///
/// # Safety
/// Arguments follow include/swift_idevice.h: strings are NUL-terminated UTF-8,
/// out-pointers are valid for writes, and sessions come from this library.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn swift_idevice_session_open_network(
    address: *const c_char,
    port: u16,
    hostname: *const c_char,
    pairing_path: *const c_char,
    pin: PinCallback,
    pin_context: *mut c_void,
    out_session: *mut *mut Session,
    error: *mut *mut c_char,
) -> i32 {
    guarded(error, || {
        let out_session = out(out_session, "out_session")?;
        let address: IpAddr = string_arg(address, "address")?
            .parse()
            .map_err(|e| format!("address: {e}"))?;
        let hostname = string_arg(hostname, "hostname")?;
        let pairing_path = string_arg(pairing_path, "pairing_path")?;
        let prompt = PinPrompt {
            callback: pin,
            context: pin_context,
        };
        let mut pairing = read_pairing(&pairing_path, &hostname)?;
        let socket_addr = SocketAddr::new(address, port);

        let result = RUNTIME.block_on(async {
            let stream = TcpStream::connect(socket_addr)
                .await
                .map_err(|e| format!("connecting to {socket_addr}: {e}"))?;
            let mut client = RemotePairingClient::new(RpPairingSocket::new(stream), &hostname);
            client
                .connect(&mut pairing, async || prompt.read())
                .await
                .map_err(ierr("remote pairing"))?;
            // The pairing is good from here on, even if the tunnel fails.
            write_pairing(&pairing_path, &pairing)?;

            let tunnel_port = client
                .create_tcp_listener()
                .await
                .map_err(ierr("requesting a tunnel"))?;
            let tunnel_stream = TcpStream::connect(SocketAddr::new(address, tunnel_port))
                .await
                .map_err(|e| format!("connecting to the tunnel: {e}"))?;
            let tunnel = connect_tls_psk_tunnel_native(tunnel_stream, client.encryption_key())
                .await
                .map_err(ierr("tunnel handshake"))?;
            let client_ip: IpAddr = tunnel
                .info
                .client_address
                .parse()
                .map_err(|e| format!("tunnel client address: {e}"))?;
            let server_ip: IpAddr = tunnel
                .info
                .server_address
                .parse()
                .map_err(|e| format!("tunnel server address: {e}"))?;
            let mtu = tunnel.info.mtu as usize;
            let rsd_port = tunnel.info.server_rsd_port;
            let mut adapter = Adapter::new(Box::new(tunnel.into_inner()), client_ip, server_ip);
            adapter.set_mss(mtu.saturating_sub(60));
            let mut adapter = adapter.to_async_handle();
            let rsd = adapter
                .connect(rsd_port)
                .await
                .map_err(|e| format!("connecting to RSD: {e}"))?;
            let handshake = RsdHandshake::new(rsd)
                .await
                .map_err(ierr("RSD handshake"))?;
            Ok::<_, String>((adapter, handshake))
        })?;
        session_out(out_session, result.0, result.1);
        Ok(())
    })
}

/// Makes a remote pairing over USB and writes it to `pairing_path`, so that
/// `swift_idevice_session_open_network` later needs neither cable nor PIN.
///
/// # Safety
/// Arguments follow include/swift_idevice.h: strings are NUL-terminated UTF-8,
/// out-pointers are valid for writes, and sessions come from this library.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn swift_idevice_pair_usb(
    udid: *const c_char,
    hostname: *const c_char,
    pairing_path: *const c_char,
    pin: PinCallback,
    pin_context: *mut c_void,
    error: *mut *mut c_char,
) -> i32 {
    guarded(error, || {
        let udid = string_arg(udid, "udid")?;
        let hostname = string_arg(hostname, "hostname")?;
        let pairing_path = string_arg(pairing_path, "pairing_path")?;
        let prompt = PinPrompt {
            callback: pin,
            context: pin_context,
        };
        let pairing = RUNTIME.block_on(async {
            let (mut adapter, handshake) = usb_tunnel(&udid).await?;
            let service = handshake
                .services
                .get(UNTRUSTED_TUNNEL)
                .ok_or_else(|| format!("the device has no {UNTRUSTED_TUNNEL}"))?;
            let stream = adapter
                .connect(service.port)
                .await
                .map_err(|e| format!("connecting to the tunnel service: {e}"))?;
            let mut xpc = RemoteXpcClient::new(stream).await.map_err(ierr("XPC"))?;
            xpc.do_handshake().await.map_err(ierr("XPC handshake"))?;
            let _ = xpc.recv_root().await.map_err(ierr("XPC"))?;
            let mut pairing = RpPairingFile::generate(&hostname);
            let mut client = RemotePairingClient::new(xpc, &hostname);
            client
                .connect(&mut pairing, async || prompt.read())
                .await
                .map_err(ierr("remote pairing"))?;
            Ok::<_, String>(pairing)
        })?;
        write_pairing(&pairing_path, &pairing)
    })
}

/// # Safety
/// Arguments follow include/swift_idevice.h: strings are NUL-terminated UTF-8,
/// out-pointers are valid for writes, and sessions come from this library.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn swift_idevice_session_free(session: *mut Session) {
    if !session.is_null() {
        let _guard = RUNTIME.enter();
        drop(unsafe { Box::from_raw(session) });
    }
}

fn session_ref<'a>(session: *mut Session) -> Result<&'a Session> {
    if session.is_null() {
        Err("session is NULL".into())
    } else {
        Ok(unsafe { &*session })
    }
}

fn plist_to_json(value: &plist::Value) -> serde_json::Value {
    match value {
        plist::Value::String(s) => s.clone().into(),
        plist::Value::Boolean(b) => (*b).into(),
        plist::Value::Integer(i) => i
            .as_unsigned()
            .map(Into::into)
            .or_else(|| i.as_signed().map(Into::into))
            .unwrap_or(serde_json::Value::Null),
        plist::Value::Real(r) => (*r).into(),
        plist::Value::Array(a) => a.iter().map(plist_to_json).collect(),
        plist::Value::Dictionary(d) => d
            .iter()
            .map(|(k, v)| (k.clone(), plist_to_json(v)))
            .collect::<serde_json::Map<_, _>>()
            .into(),
        _ => serde_json::Value::Null,
    }
}

/// JSON `{"protocolVersion", "uuid", "properties": {…}, "services": [{"name", "port"}]}`.
///
/// # Safety
/// Arguments follow include/swift_idevice.h: strings are NUL-terminated UTF-8,
/// out-pointers are valid for writes, and sessions come from this library.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn swift_idevice_session_info(
    session: *mut Session,
    out_json: *mut *mut c_char,
    error: *mut *mut c_char,
) -> i32 {
    guarded(error, || {
        let session = session_ref(session)?;
        let out_json = out(out_json, "out_json")?;
        let handshake = session.handshake.blocking_lock();
        let mut services: Vec<_> = handshake
            .services
            .iter()
            .map(|(name, s)| serde_json::json!({ "name": name, "port": s.port }))
            .collect();
        services.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
        let properties: serde_json::Map<_, _> = handshake
            .properties
            .iter()
            .map(|(k, v)| (k.clone(), plist_to_json(v)))
            .collect();
        let info = serde_json::json!({
            "protocolVersion": handshake.protocol_version,
            "uuid": handshake.uuid,
            "properties": properties,
            "services": services,
        });
        unsafe { *out_json = owned_string(info.to_string()) };
        Ok(())
    })
}

// MARK: - Developer disk image

fn manifest_path(identity: &plist::Dictionary, component: &str) -> Result<String> {
    identity
        .get("Manifest")
        .and_then(|m| m.as_dictionary())
        .and_then(|m| m.get(component))
        .and_then(|c| c.as_dictionary())
        .and_then(|c| c.get("Info"))
        .and_then(|i| i.as_dictionary())
        .and_then(|i| i.get("Path"))
        .and_then(|p| p.as_string())
        .map(str::to_owned)
        .ok_or_else(|| format!("the build manifest has no {component} for this device"))
}

fn unsigned(dictionary: &plist::Dictionary, key: &str) -> Option<u64> {
    dictionary.get(key).and_then(|v| v.as_unsigned_integer())
}

/// Mounts the personalized developer disk image unless one is mounted already.
/// `ddi_directory` is the unpacked DDI (`Restore/BuildManifest.plist`, the
/// images, `Firmware/*.trustcache`), e.g. xtool's
/// `DarwinSDK.iOSDeveloperDiskImageDirectory`. Personalization asks Apple's
/// signing server (TSS) for a ticket, as Xcode does. `*out_mounted` is 1 if this
/// call mounted it, 0 if it was already there.
///
/// # Safety
/// Arguments follow include/swift_idevice.h: strings are NUL-terminated UTF-8,
/// out-pointers are valid for writes, and sessions come from this library.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn swift_idevice_session_mount_ddi(
    session: *mut Session,
    ddi_directory: *const c_char,
    out_mounted: *mut u8,
    error: *mut *mut c_char,
) -> i32 {
    guarded(error, || {
        let session = session_ref(session)?;
        let directory = Path::new(&string_arg(ddi_directory, "ddi_directory")?).join("Restore");
        let mounted = RUNTIME.block_on(async {
            let mut adapter = session.adapter.clone();
            let mut handshake = session.handshake.lock().await;
            let unique_chip_id = handshake
                .properties
                .get("UniqueChipID")
                .and_then(|v| v.as_unsigned_integer())
                .ok_or("the device didn't report its UniqueChipID")?;

            let mut mounter = ImageMounter::connect_rsd(&mut adapter, &mut handshake)
                .await
                .map_err(ierr("connecting to the image mounter"))?;
            if !mounter
                .copy_devices()
                .await
                .map_err(ierr("listing mounted images"))?
                .is_empty()
            {
                return Ok(false);
            }
            let identifiers = mounter
                .query_personalization_identifiers(None)
                .await
                .map_err(ierr("reading personalization identifiers"))?;
            let board_id = unsigned(&identifiers, "BoardId").ok_or("no BoardId")?;
            let chip_id = unsigned(&identifiers, "ChipID").ok_or("no ChipID")?;

            let manifest_bytes = std::fs::read(directory.join("BuildManifest.plist"))
                .map_err(|e| format!("reading the build manifest: {e}"))?;
            let manifest: plist::Dictionary = plist::from_bytes(&manifest_bytes)
                .map_err(|e| format!("parsing the build manifest: {e}"))?;
            let identity = idevice::tss::select_build_identity(&manifest, board_id, chip_id, None)
                .map_err(|e| {
                    format!(
                        "this SDK's disk image doesn't support the device \
                         (board {board_id:#x}, chip {chip_id:#x}): {e}"
                    )
                })?;
            let read = |component: &str| -> Result<Vec<u8>> {
                let path = directory.join(manifest_path(identity, component)?);
                std::fs::read(&path).map_err(|e| format!("reading {}: {e}", path.display()))
            };
            let image = read("PersonalizedDMG")?;
            let trust_cache = read("LoadableTrustCache")?;

            mounter
                .mount_personalized_rsd(
                    &mut adapter,
                    &mut handshake,
                    image,
                    trust_cache,
                    &manifest_bytes,
                    None,
                    unique_chip_id,
                )
                .await
                .map_err(ierr("mounting the developer disk image"))?;
            Ok::<_, String>(true)
        })?;
        if !out_mounted.is_null() {
            unsafe { *out_mounted = mounted as u8 };
        }
        Ok(())
    })
}

// MARK: - System symbols

const FETCH_SYMBOLS: &str = "com.apple.dt.remoteFetchSymbols";

/// The first `expectedLength` in a file entry: it sits in `fileTransfer`, which the XPC
/// decoder may have wrapped as `{"msg_id", "data": {...}}`.
fn expected_length(value: &plist::Value) -> Option<u64> {
    let dict = value.as_dictionary()?;
    if let Some(length) = dict.get("expectedLength").and_then(|v| v.as_unsigned_integer()) {
        return Some(length);
    }
    dict.values().find_map(expected_length)
}

/// A device path (`/System/Library/Caches/com.apple.dyld/...`) under `directory`, refusing
/// anything that would leave it.
fn local_path(directory: &Path, device_path: &str) -> Result<std::path::PathBuf> {
    let relative = Path::new(device_path.trim_start_matches('/'));
    if relative.as_os_str().is_empty()
        || !relative
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
    {
        return Err(format!("the device sent an unusable file path: {device_path}"));
    }
    Ok(directory.join(relative))
}

/// Downloads the device's dyld shared cache through `com.apple.dt.remoteFetchSymbols` (what
/// Xcode uses for "Preparing device for development") into out_directory, each file at its
/// device path. JSON `[{"path", "size"}]` of what was written.
///
/// # Safety
/// Arguments follow include/swift_idevice.h: strings are NUL-terminated UTF-8,
/// out-pointers are valid for writes, and sessions come from this library.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn swift_idevice_session_fetch_symbols(
    session: *mut Session,
    out_directory: *const c_char,
    progress: ProgressCallback,
    progress_context: *mut c_void,
    out_json: *mut *mut c_char,
    error: *mut *mut c_char,
) -> i32 {
    guarded(error, || {
        let session = session_ref(session)?;
        let out_json = out(out_json, "out_json")?;
        let directory = std::path::PathBuf::from(string_arg(out_directory, "out_directory")?);
        let progress = Progress {
            callback: progress,
            context: progress_context,
        };
        let written = RUNTIME.block_on(async {
            use futures_util::StreamExt;
            use std::io::Write;

            let port = {
                let handshake = session.handshake.lock().await;
                handshake
                    .services
                    .get(FETCH_SYMBOLS)
                    .map(|s| s.port)
                    .ok_or_else(|| format!("the device has no {FETCH_SYMBOLS}"))?
            };
            let mut adapter = session.adapter.clone();
            let stream = adapter
                .connect(port)
                .await
                .map_err(|e| format!("connecting to {FETCH_SYMBOLS}: {e}"))?;
            let mut xpc = RemoteXpcClient::new(stream).await.map_err(ierr("XPC"))?;
            xpc.do_handshake().await.map_err(ierr("XPC handshake"))?;

            // Ask for the list: the answer is the file count, then one message per file.
            let mut request = idevice::xpc::Dictionary::new();
            request.insert(
                "XPCDictionary_sideChannel".into(),
                idevice::xpc::XPCObject::Uuid(uuid::Uuid::new_v4()),
            );
            request.insert("DSCFilePaths".into(), idevice::xpc::XPCObject::Array(Vec::new()));
            xpc.send_object(idevice::xpc::XPCObject::Dictionary(request), true)
                .await
                .map_err(ierr("asking for the shared cache files"))?;
            let count = xpc
                .recv_any()
                .await
                .map_err(ierr("reading the file count"))?
                .as_dictionary()
                .and_then(|d| d.get("DSCFilePaths"))
                .and_then(|v| v.as_unsigned_integer())
                .ok_or("the device didn't say how many files it has")?;
            let mut files = Vec::new();
            for _ in 0..count {
                let message = xpc.recv_any().await.map_err(ierr("reading the file list"))?;
                let entry = message
                    .as_dictionary()
                    .and_then(|d| d.get("DSCFilePaths"))
                    .ok_or("unexpected file list entry")?;
                let path = entry
                    .as_dictionary()
                    .and_then(|d| d.get("filePath"))
                    .and_then(|v| v.as_string())
                    .ok_or("file list entry without filePath")?
                    .to_owned();
                let size = expected_length(entry).ok_or("file list entry without expectedLength")?;
                files.push((path, size));
            }

            let total: u64 = files.iter().map(|(_, size)| size).sum();
            let mut done = 0u64;
            let mut written = Vec::new();
            for (index, (device_path, size)) in files.iter().enumerate() {
                let path = local_path(&directory, device_path)?;
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)
                        .map_err(|e| format!("creating {}: {e}", parent.display()))?;
                }
                let mut file = std::fs::File::create(&path)
                    .map_err(|e| format!("creating {}: {e}", path.display()))?;
                let mut chunks = std::pin::pin!(xpc.iter_file_chunks(*size as usize, index as u32));
                while let Some(chunk) = chunks.next().await {
                    let chunk = chunk.map_err(ierr("downloading"))?;
                    file.write_all(&chunk)
                        .map_err(|e| format!("writing {}: {e}", path.display()))?;
                    done += chunk.len() as u64;
                    progress.report(done, total);
                }
                written.push(serde_json::json!({ "path": device_path, "size": size }));
            }
            Ok::<_, String>(written)
        })?;
        unsafe { *out_json = owned_string(serde_json::Value::Array(written).to_string()) };
        Ok(())
    })
}

// MARK: - Screen and input

use idevice::core_device::hid::{ButtonState, IndigoHidClient, UniversalHidServiceClient};
use idevice::core_device::{
    GENERAL_PASTEBOARD, ImageFormat, PasteboardServiceClient, ScreenCaptureServiceClient,
};

/// A running screen media stream. dtuhidd/backboardd drop remote touch and key events as
/// unauthenticated unless the host holds one open (as Xcode's Device Hub does), so input runs
/// inside one; the RTP it sends is never read. After idevice's tools/src/coredevice_stream.rs
/// (Jackson Coxson, MIT).
struct MediaGate {
    client: idevice::core_device::DisplayServiceClient<Box<dyn idevice::ReadWrite>>,
    _audio: idevice::tcp::handle::UdpSocketHandle,
    _video: idevice::tcp::handle::UdpSocketHandle,
}

impl MediaGate {
    async fn open(adapter: &mut AdapterHandle, handshake: &mut RsdHandshake) -> Result<Self> {
        use idevice::core_device::{
            CallInfoBlob, DisplayServiceClient, build_screen_audio_offer, build_screen_video_offer,
            build_start_audio_parameters, build_start_video_parameters,
        };
        // What the controller supports; Device Hub sends 140 for screen sharing.
        const FEATURES: u64 = 140;
        let mut client = DisplayServiceClient::connect_rsd(adapter, handshake)
            .await
            .map_err(ierr("connecting to the display service"))?;
        let audio = adapter.bind_udp(0).await.map_err(|e| format!("binding UDP: {e:?}"))?;
        let video = adapter.bind_udp(0).await.map_err(|e| format!("binding UDP: {e:?}"))?;
        let receiver = adapter.host_ip().to_string();
        let sender = adapter.peer_ip().to_string();
        let info = CallInfoBlob {
            call_id: 0,
            client_version: 1,
            device_type: "Mac17,7".into(),
            framework_version: "2205.3.1".into(),
            os_version: "25F71".into(),
            device_name: None,
            audio_device_uid: None,
        };
        let session_id = uuid::Uuid::new_v4();
        let audio_call = uuid::Uuid::new_v4().to_string().to_uppercase();
        let audio_offer = build_screen_audio_offer(&audio_call, &info)
            .map_err(|e| format!("building the audio offer: {e:?}"))?;
        client
            .start_media_stream(build_start_audio_parameters(
                &receiver, audio.local_port(), &sender, 50000, audio_offer, FEATURES, session_id,
            ))
            .await
            .map_err(ierr("starting the screen stream (audio)"))?;
        let video_call = uuid::Uuid::new_v4().to_string().to_uppercase();
        let ssrc = uuid::Uuid::new_v4().as_u128() as u32;
        let video_offer = build_screen_video_offer(&video_call, &info, ssrc)
            .map_err(|e| format!("building the video offer: {e:?}"))?;
        client
            .start_media_stream(build_start_video_parameters(
                &receiver, video.local_port(), &sender, 50001, video_offer, FEATURES, 1, session_id,
            ))
            .await
            .map_err(ierr("starting the screen stream (video)"))?;
        // backboardd re-matches the HID surfaces against the authenticated stream.
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        Ok(Self { client, _audio: audio, _video: video })
    }

    async fn close(mut self) {
        let _ = self.client.stop_media_stream().await;
    }
}

/// Frees a buffer returned by this library (screenshots).
///
/// # Safety
/// `data`/`len` must come from one call of this library, freed once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn swift_idevice_data_free(data: *mut u8, len: usize) {
    if !data.is_null() {
        drop(unsafe { Vec::from_raw_parts(data, len, len) });
    }
}

/// Captures the screen as PNG (jpeg = 0) or JPEG (jpeg = 1). Free with
/// `swift_idevice_data_free`.
///
/// # Safety
/// Arguments follow include/swift_idevice.h.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn swift_idevice_session_screenshot(
    session: *mut Session,
    jpeg: u8,
    out_data: *mut *mut u8,
    out_len: *mut usize,
    error: *mut *mut c_char,
) -> i32 {
    guarded(error, || {
        let session = session_ref(session)?;
        let out_data = out(out_data, "out_data")?;
        let out_len = out(out_len, "out_len")?;
        let image = RUNTIME.block_on(async {
            let mut adapter = session.adapter.clone();
            let mut handshake = session.handshake.lock().await;
            let mut client = ScreenCaptureServiceClient::connect_rsd(&mut adapter, &mut handshake)
                .await
                .map_err(ierr("connecting to screen capture"))?;
            let format = if jpeg != 0 { ImageFormat::Jpeg } else { ImageFormat::Png };
            client
                .take_screenshot(None, format)
                .await
                .map_err(ierr("taking a screenshot"))
        })?;
        let mut image = image.into_boxed_slice();
        unsafe {
            *out_len = image.len();
            *out_data = image.as_mut_ptr();
        }
        std::mem::forget(image);
        Ok(())
    })
}

/// Touches the screen. Coordinates are normalized: 0..65535 across the width and
/// height. With (x2, y2) different from (x1, y1) it drags in `steps` samples
/// `delay_ms` apart (a swipe); otherwise it taps.
///
/// # Safety
/// Arguments follow include/swift_idevice.h.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn swift_idevice_session_touch(
    session: *mut Session,
    x1: u16,
    y1: u16,
    x2: u16,
    y2: u16,
    steps: u32,
    delay_ms: u64,
    error: *mut *mut c_char,
) -> i32 {
    guarded(error, || {
        let session = session_ref(session)?;
        RUNTIME.block_on(async {
            let mut adapter = session.adapter.clone();
            let mut handshake = session.handshake.lock().await;
            let gate = MediaGate::open(&mut adapter, &mut handshake).await?;
            let result = async {
                use idevice::core_device::hid::{
                    TOUCHSCREEN_STATE_CONTACT, TOUCHSCREEN_STATE_RELEASE, build_touchscreen_report,
                };
                let mut hid = UniversalHidServiceClient::connect_rsd(&mut adapter, &mut handshake)
                    .await
                    .map_err(ierr("connecting to touch input"))?;
                if (x1, y1) != (x2, y2) {
                    return hid
                        .drag(x1, y1, x2, y2, steps, delay_ms)
                        .await
                        .map_err(ierr("dragging"));
                }
                // The mainTouchscreen surface (0x101). A contact held only ~50 ms is dropped
                // (seen on iOS 27.2.1); 400 ms registers as a tap.
                const SURFACE: u64 = 0x101;
                hid.send_report(SURFACE, build_touchscreen_report(TOUCHSCREEN_STATE_CONTACT, x1, y1, None))
                    .await
                    .map_err(ierr("touching"))?;
                tokio::time::sleep(std::time::Duration::from_millis(400)).await;
                hid.send_report(SURFACE, build_touchscreen_report(TOUCHSCREEN_STATE_RELEASE, x1, y1, None))
                    .await
                    .map_err(ierr("releasing"))
            }
            .await;
            gate.close().await;
            result
        })
    })
}

/// Taps `count` points (normalized 0..65535, `xs[i]`, `ys[i]`) one after another through one
/// touch session: each held `hold_ms`, `gap_ms` apart. Typing on the on-screen keyboard is this.
///
/// # Safety
/// Arguments follow include/swift_idevice.h.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn swift_idevice_session_tap_points(
    session: *mut Session,
    xs: *const u16,
    ys: *const u16,
    count: usize,
    hold_ms: u64,
    gap_ms: u64,
    error: *mut *mut c_char,
) -> i32 {
    guarded(error, || {
        let session = session_ref(session)?;
        if count > 0 && (xs.is_null() || ys.is_null()) {
            return Err("missing points".into());
        }
        let points: Vec<(u16, u16)> = (0..count).map(|i| unsafe { (*xs.add(i), *ys.add(i)) }).collect();
        RUNTIME.block_on(async {
            let mut adapter = session.adapter.clone();
            let mut handshake = session.handshake.lock().await;
            let gate = MediaGate::open(&mut adapter, &mut handshake).await?;
            let result = async {
                use idevice::core_device::hid::{
                    TOUCHSCREEN_STATE_CONTACT, TOUCHSCREEN_STATE_RELEASE, build_touchscreen_report,
                };
                const SURFACE: u64 = 0x101;
                let mut hid = UniversalHidServiceClient::connect_rsd(&mut adapter, &mut handshake)
                    .await
                    .map_err(ierr("connecting to touch input"))?;
                for (x, y) in points {
                    hid.send_report(SURFACE, build_touchscreen_report(TOUCHSCREEN_STATE_CONTACT, x, y, None))
                        .await
                        .map_err(ierr("touching"))?;
                    tokio::time::sleep(std::time::Duration::from_millis(hold_ms)).await;
                    hid.send_report(SURFACE, build_touchscreen_report(TOUCHSCREEN_STATE_RELEASE, x, y, None))
                        .await
                        .map_err(ierr("releasing"))?;
                    tokio::time::sleep(std::time::Duration::from_millis(gap_ms)).await;
                }
                Ok::<_, String>(())
            }
            .await;
            gate.close().await;
            result
        })
    })
}

/// The HID usage for a character plus the modifier held with it. Control characters stand for
/// editing keys: U+0008 Backspace, \n Return, U+0001 Cmd+A (select all), U+0002 Ctrl+Space
/// (next hardware keyboard layout).
fn key_stroke(c: char) -> Option<(u64, Option<u64>)> {
    const CTRL: u64 = 0xE0;
    const SHIFT: u64 = 0xE1;
    const GUI: u64 = 0xE3;
    match c {
        '\u{8}' => Some((0x2A, None)),
        '\n' => Some((0x28, None)),
        '\u{1}' => Some((0x04, Some(GUI))),
        '\u{2}' => Some((0x2C, Some(CTRL))),
        _ => keyboard_usage(c).map(|(u, shift)| (u, shift.then_some(SHIFT))),
    }
}

/// The key a Russian (ЙЦУКЕН) layout puts a Cyrillic letter on, as the US character on it.
fn russian_key(c: char) -> Option<char> {
    const RU: &str = "йцукенгшщзхъфывапролджэячсмитьбюё";
    const US: &str = "qwertyuiop[]asdfghjkl;'zxcvbnm,.`";
    RU.chars().zip(US.chars()).find(|(r, _)| *r == c).map(|(_, u)| u)
}

/// The HID keyboard usage for a character, and whether it needs Shift. Cyrillic letters map to
/// their ЙЦУКЕН keys, so they come out right while the device's keyboard is set to Russian.
fn keyboard_usage(c: char) -> Option<(u64, bool)> {
    let lower = c.to_lowercase().next().unwrap_or(c);
    if let Some(key) = russian_key(lower) {
        let (usage, _) = keyboard_usage(key)?;
        return Some((usage, lower != c));
    }
    let usage = |u: u64| Some((u, false));
    let shifted = |u: u64| Some((u, true));
    match c {
        'a'..='z' => usage(0x04 + (c as u64 - 'a' as u64)),
        'A'..='Z' => shifted(0x04 + (c as u64 - 'A' as u64)),
        '1'..='9' => usage(0x1E + (c as u64 - '1' as u64)),
        '0' => usage(0x27),
        '\n' => usage(0x28),
        '\t' => usage(0x2B),
        ' ' => usage(0x2C),
        '-' => usage(0x2D),
        '=' => usage(0x2E),
        '[' => usage(0x2F),
        ']' => usage(0x30),
        '\\' => usage(0x31),
        ';' => usage(0x33),
        '\'' => usage(0x34),
        '`' => usage(0x35),
        ',' => usage(0x36),
        '.' => usage(0x37),
        '/' => usage(0x38),
        '!' => shifted(0x1E),
        '@' => shifted(0x1F),
        '#' => shifted(0x20),
        '$' => shifted(0x21),
        '%' => shifted(0x22),
        '^' => shifted(0x23),
        '&' => shifted(0x24),
        '*' => shifted(0x25),
        '(' => shifted(0x26),
        ')' => shifted(0x27),
        '_' => shifted(0x2D),
        '+' => shifted(0x2E),
        '{' => shifted(0x2F),
        '}' => shifted(0x30),
        '|' => shifted(0x31),
        ':' => shifted(0x33),
        '"' => shifted(0x34),
        '~' => shifted(0x35),
        '<' => shifted(0x36),
        '>' => shifted(0x37),
        '?' => shifted(0x38),
        _ => None,
    }
}

/// Types ASCII text through the hardware keyboard path, into whatever field has
/// focus. Characters a US keyboard can't type are an error (nothing is sent).
///
/// # Safety
/// Arguments follow include/swift_idevice.h.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn swift_idevice_session_type_text(
    session: *mut Session,
    text: *const c_char,
    error: *mut *mut c_char,
) -> i32 {
    guarded(error, || {
        let session = session_ref(session)?;
        let text = string_arg(text, "text")?;
        // Editing keys go as key presses; text runs go through the pasteboard and Cmd+V, which
        // works whatever keyboard layout the device has and for any script.
        enum Part { Key(u64, Option<u64>), Paste(String) }
        let mut parts = Vec::new();
        for c in text.chars() {
            match c {
                '\u{1}' | '\u{2}' | '\u{8}' | '\n' => {
                    let (usage, modifier) = key_stroke(c).expect("editing keys map");
                    parts.push(Part::Key(usage, modifier));
                }
                c if c.is_control() => return Err(format!("can't type {c:?}")),
                c => match parts.last_mut() {
                    Some(Part::Paste(run)) => run.push(c),
                    _ => parts.push(Part::Paste(c.to_string())),
                },
            }
        }
        RUNTIME.block_on(async {
            let mut adapter = session.adapter.clone();
            let mut handshake = session.handshake.lock().await;
            let mut pasteboard = None;
            if parts.iter().any(|p| matches!(p, Part::Paste(_))) {
                pasteboard = Some(
                    PasteboardServiceClient::connect_rsd(&mut adapter, &mut handshake)
                        .await
                        .map_err(ierr("connecting to the pasteboard"))?,
                );
            }
            let gate = MediaGate::open(&mut adapter, &mut handshake).await?;
            let result = async {
                let mut hid = IndigoHidClient::connect_rsd(&mut adapter, &mut handshake)
                    .await
                    .map_err(ierr("connecting to keyboard input"))?;
                // Keys pressed and released back to back are dropped; hold each briefly.
                let pause = std::time::Duration::from_millis(60);
                for part in parts {
                    let (usage, modifier) = match part {
                        Part::Key(usage, modifier) => (usage, modifier),
                        Part::Paste(run) => {
                            pasteboard
                                .as_mut()
                                .expect("connected above")
                                .set_text(&run, GENERAL_PASTEBOARD)
                                .await
                                .map_err(ierr("setting the pasteboard"))?;
                            (0x19, Some(0xE3)) // Cmd+V
                        }
                    };
                    if let Some(modifier) = modifier {
                        hid.send_keyboard(modifier, ButtonState::Down).await.map_err(ierr("typing"))?;
                        tokio::time::sleep(pause).await;
                    }
                    hid.send_keyboard(usage, ButtonState::Down).await.map_err(ierr("typing"))?;
                    tokio::time::sleep(pause).await;
                    hid.send_keyboard(usage, ButtonState::Up).await.map_err(ierr("typing"))?;
                    if let Some(modifier) = modifier {
                        tokio::time::sleep(pause).await;
                        hid.send_keyboard(modifier, ButtonState::Up).await.map_err(ierr("typing"))?;
                    }
                    // Let the paste land before the pasteboard changes again.
                    tokio::time::sleep(if usage == 0x19 { pause * 10 } else { pause }).await;
                }
                Ok::<_, String>(())
            }
            .await;
            gate.close().await;
            result
        })
    })
}

/// Presses and releases a hardware button by HID usage page and usage (e.g.
/// Consumer page 0x0C: 0x40 menu/home, 0x30 power, 0xE9/0xEA volume up/down).
///
/// # Safety
/// Arguments follow include/swift_idevice.h.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn swift_idevice_session_press_button(
    session: *mut Session,
    usage_page: u32,
    usage: u32,
    hold_ms: u64,
    error: *mut *mut c_char,
) -> i32 {
    guarded(error, || {
        let session = session_ref(session)?;
        RUNTIME.block_on(async {
            let mut adapter = session.adapter.clone();
            let mut handshake = session.handshake.lock().await;
            let gate = MediaGate::open(&mut adapter, &mut handshake).await?;
            let result = async {
                let mut hid = IndigoHidClient::connect_rsd(&mut adapter, &mut handshake)
                    .await
                    .map_err(ierr("connecting to button input"))?;
                hid.send_button(usage_page as u64, usage as u64, ButtonState::Down)
                    .await
                    .map_err(ierr("pressing"))?;
                tokio::time::sleep(std::time::Duration::from_millis(hold_ms)).await;
                hid.send_button(usage_page as u64, usage as u64, ButtonState::Up)
                    .await
                    .map_err(ierr("releasing"))
            }
            .await;
            gate.close().await;
            result
        })
    })
}

// MARK: - Launch

/// Launches an installed app through DVT process control. With
/// `start_suspended` it stops at the first instruction, for a debugger to attach.
///
/// # Safety
/// Arguments follow include/swift_idevice.h: strings are NUL-terminated UTF-8,
/// out-pointers are valid for writes, and sessions come from this library.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn swift_idevice_session_launch(
    session: *mut Session,
    bundle_id: *const c_char,
    arguments: *const *const c_char,
    argument_count: usize,
    start_suspended: u8,
    kill_existing: u8,
    out_pid: *mut u64,
    error: *mut *mut c_char,
) -> i32 {
    guarded(error, || {
        let session = session_ref(session)?;
        let out_pid = out(out_pid, "out_pid")?;
        let bundle_id = string_arg(bundle_id, "bundle_id")?;
        if arguments.is_null() && argument_count > 0 {
            return Err("arguments is NULL".into());
        }
        // process control takes the arguments as a dictionary's values, in order.
        let mut argv = plist::Dictionary::new();
        for index in 0..argument_count {
            let argument = string_arg(unsafe { *arguments.add(index) }, "argument")?;
            argv.insert(index.to_string(), argument.into());
        }
        let pid = RUNTIME.block_on(async {
            let mut adapter = session.adapter.clone();
            let mut handshake = session.handshake.lock().await;
            let mut remote = RemoteServerClient::connect_rsd(&mut adapter, &mut handshake)
                .await
                .map_err(ierr("connecting to the instruments server"))?;
            remote
                .read_message(0)
                .await
                .map_err(ierr("instruments server"))?;
            let mut control = ProcessControlClient::new(&mut remote)
                .await
                .map_err(ierr("opening process control"))?;
            control
                .launch_app(
                    bundle_id,
                    None,
                    Some(argv),
                    start_suspended != 0,
                    kill_existing != 0,
                )
                .await
                .map_err(ierr("launching the app"))
        })?;
        unsafe { *out_pid = pid };
        Ok(())
    })
}

// MARK: - debugserver

/// Listens on 127.0.0.1 and connects every client to the device's debugserver
/// (`com.apple.internal.dt.remote.debugproxy`), so lldb can
/// `process connect connect://127.0.0.1:<port>` (gdb-remote). Runs until the
/// session is freed. `port` 0 picks a free one; the bound port is returned.
///
/// # Safety
/// Arguments follow include/swift_idevice.h: strings are NUL-terminated UTF-8,
/// out-pointers are valid for writes, and sessions come from this library.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn swift_idevice_session_debugserver_bridge(
    session: *mut Session,
    port: u16,
    out_port: *mut u16,
    error: *mut *mut c_char,
) -> i32 {
    guarded(error, || {
        let session = session_ref(session)?;
        let out_port = out(out_port, "out_port")?;
        let (listener, service_port) = RUNTIME.block_on(async {
            let handshake = session.handshake.lock().await;
            let service_port = handshake
                .services
                .get(DEBUGPROXY)
                .map(|s| s.port)
                .ok_or_else(|| {
                    format!("the device has no {DEBUGPROXY}; is the developer disk image mounted?")
                })?;
            let listener = TcpListener::bind(("127.0.0.1", port))
                .await
                .map_err(|e| format!("listening on 127.0.0.1:{port}: {e}"))?;
            Ok::<_, String>((listener, service_port))
        })?;
        let bound = listener
            .local_addr()
            .map_err(|e| format!("listener address: {e}"))?
            .port();
        let adapter = session.adapter.clone();
        let task = RUNTIME.spawn(async move {
            while let Ok((mut client, _)) = listener.accept().await {
                let mut adapter = adapter.clone();
                tokio::spawn(async move {
                    if let Ok(mut device) = adapter.connect(service_port).await {
                        let _ = copy_bidirectional(&mut client, &mut device).await;
                    }
                });
            }
        });
        session.bridges.lock().unwrap().push(task);
        unsafe { *out_port = bound };
        Ok(())
    })
}

// MARK: - XCTest

/// Receives each test event as one NUL-terminated JSON object; `context` is the caller's.
pub type EventCallback = extern "C" fn(context: *mut c_void, event_json: *const c_char);

struct EventSink {
    callback: EventCallback,
    context: *mut c_void,
    failures: u64,
}

// The caller guarantees `context` may be used from another thread for the call's duration.
unsafe impl Send for EventSink {}

impl EventSink {
    fn emit(&self, event: serde_json::Value) {
        if let Ok(line) = CString::new(event.to_string()) {
            (self.callback)(self.context, line.as_ptr());
        }
    }
}

impl idevice::dvt::xctest::listener::XCUITestListener for EventSink {
    async fn did_begin_executing_test_plan(&mut self) -> std::result::Result<(), IdeviceError> {
        self.emit(serde_json::json!({ "event": "planStarted" }));
        Ok(())
    }

    async fn did_finish_executing_test_plan(&mut self) -> std::result::Result<(), IdeviceError> {
        self.emit(serde_json::json!({ "event": "planFinished" }));
        Ok(())
    }

    async fn test_suite_did_start(
        &mut self,
        suite: &str,
        _started_at: &str,
    ) -> std::result::Result<(), IdeviceError> {
        self.emit(serde_json::json!({ "event": "suiteStarted", "suite": suite }));
        Ok(())
    }

    async fn test_suite_did_finish(
        &mut self,
        suite: &str,
        _finished_at: &str,
        run_count: u64,
        failures: u64,
        unexpected: u64,
        test_duration: f64,
        _total_duration: f64,
        skipped: u64,
        _expected_failures: u64,
        _uncaught_exceptions: u64,
    ) -> std::result::Result<(), IdeviceError> {
        self.emit(serde_json::json!({
            "event": "suiteFinished", "suite": suite, "runCount": run_count, "failures": failures,
            "unexpected": unexpected, "skipped": skipped, "duration": test_duration,
        }));
        Ok(())
    }

    async fn test_case_did_start(
        &mut self,
        test_class: &str,
        method: &str,
    ) -> std::result::Result<(), IdeviceError> {
        self.emit(serde_json::json!({ "event": "caseStarted", "class": test_class, "method": method }));
        Ok(())
    }

    async fn test_case_did_finish(
        &mut self,
        result: idevice::dvt::xctest::listener::XCTestCaseResult,
    ) -> std::result::Result<(), IdeviceError> {
        if result.status == "failed" {
            self.failures += 1;
        }
        self.emit(serde_json::json!({
            "event": "caseFinished", "class": result.test_class, "method": result.method,
            "status": result.status, "duration": result.duration,
        }));
        Ok(())
    }

    async fn test_case_did_fail(
        &mut self,
        test_class: &str,
        method: &str,
        message: &str,
        file: &str,
        line: u64,
    ) -> std::result::Result<(), IdeviceError> {
        self.emit(serde_json::json!({
            "event": "caseFailed", "class": test_class, "method": method, "message": message,
            "file": file, "line": line,
        }));
        Ok(())
    }

    async fn log_message(&mut self, message: &str) -> std::result::Result<(), IdeviceError> {
        self.emit(serde_json::json!({ "event": "log", "message": message }));
        Ok(())
    }

    async fn initialization_for_ui_testing_did_fail(
        &mut self,
        description: &str,
    ) -> std::result::Result<(), IdeviceError> {
        self.emit(serde_json::json!({ "event": "error", "message": description }));
        Ok(())
    }

    async fn did_fail_to_bootstrap(&mut self, description: &str) -> std::result::Result<(), IdeviceError> {
        Err(IdeviceError::UnexpectedResponse(format!(
            "test runner failed to bootstrap: {description}"
        )))
    }
}

fn optional_string(value: *const c_char, name: &str) -> Result<Option<String>> {
    if value.is_null() { Ok(None) } else { string_arg(value, name).map(Some) }
}

/// Runs the test bundle of an installed XCTest runner app (bundle executable
/// `<Tests>-Runner`, the bundle in `PlugIns/<Tests>.xctest`) on the device `udid`
/// reached through usbmuxd (USB or its Wi-Fi sync), until the test plan ends.
/// `target_bundle_id` names the app under test of UI tests, or is NULL.
/// `only_testing` is NULL or a JSON array of test identifiers (`Class/method`).
/// Each event goes to `on_event` as a JSON object; `*out_failures` counts the
/// failed test cases. `timeout_seconds` 0 means no limit.
///
/// # Safety
/// Arguments follow include/swift_idevice.h: strings are NUL-terminated UTF-8
/// or NULL where allowed, out-pointers are valid for writes, and `context`
/// may be passed to `on_event` from another thread until the call returns.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn swift_idevice_run_xctest(
    udid: *const c_char,
    runner_bundle_id: *const c_char,
    target_bundle_id: *const c_char,
    only_testing: *const c_char,
    timeout_seconds: u32,
    on_event: EventCallback,
    context: *mut c_void,
    out_failures: *mut u64,
    error: *mut *mut c_char,
) -> i32 {
    guarded(error, || {
        let out_failures = out(out_failures, "out_failures")?;
        let udid = string_arg(udid, "udid")?;
        let runner = string_arg(runner_bundle_id, "runner_bundle_id")?;
        let target = optional_string(target_bundle_id, "target_bundle_id")?;
        let only_testing: Option<Vec<String>> = optional_string(only_testing, "only_testing")?
            .map(|json| serde_json::from_str(&json).map_err(|e| format!("only_testing: {e}")))
            .transpose()?;
        let mut sink = EventSink { callback: on_event, context, failures: 0 };
        RUNTIME.block_on(async {
            use idevice::installation_proxy::InstallationProxyClient;
            use idevice::dvt::xctest::{TestConfig, XCUITestService};

            let mut usbmuxd = UsbmuxdConnection::default()
                .await
                .map_err(ierr("connecting to usbmuxd"))?;
            let device = usbmuxd
                .get_device(&udid)
                .await
                .map_err(ierr("finding the device"))?;
            let provider = device.to_provider(UsbmuxdAddr::default(), LABEL);
            let mut installation = InstallationProxyClient::connect(&provider)
                .await
                .map_err(ierr("connecting to installation_proxy"))?;
            let mut config = TestConfig::from_installation_proxy(&mut installation, &runner, target.as_deref())
                .await
                .map_err(ierr("finding the test runner app"))?;
            config.tests_to_run = only_testing;
            let timeout = (timeout_seconds > 0)
                .then(|| std::time::Duration::from_secs(u64::from(timeout_seconds)));
            XCUITestService::new(std::sync::Arc::new(provider))
                .run(config, &mut sink, timeout)
                .await
                .map_err(ierr("running the tests"))
        })?;
        unsafe { *out_failures = sink.failures };
        Ok(())
    })
}

#[cfg(test)]
mod ax_probe;
#[cfg(test)]
mod tm_probe;
