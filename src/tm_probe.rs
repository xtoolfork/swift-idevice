//! Probe of testmanagerd's remote automation (what Xcode drives UI tests with):
//! `cargo test --lib tm_probe -- --ignored --nocapture` with XTOOL_AX_ADDR and XTOOL_AX_RECORD.

use crate::{RUNTIME, lockdown_tcp_tunnel};
use idevice::dvt::message::AuxValue;
use idevice::dvt::remote_server::RemoteServerClient;
use idevice::provider::RsdProvider;
use plist::Value;
use std::time::Duration;

fn show(label: &str, m: &idevice::dvt::message::Message) {
    let mut out = format!("{label}: data={:?}", m.data);
    if let Some(aux) = &m.aux {
        for v in &aux.values {
            match v {
                AuxValue::Array(b) => match ns_keyed_archive::decode::from_bytes(b) {
                    Ok(p) => out += &format!("\n  arg {p:?}"),
                    Err(_) => out += &format!("\n  arg bytes {}", b.len()),
                },
                other => out += &format!("\n  arg {other:?}"),
            }
        }
    }
    eprintln!("{}", out.chars().take(3000).collect::<String>());
}

#[test]
#[ignore]
fn tm_probe() {
    let addr = std::env::var("XTOOL_AX_ADDR").unwrap();
    let record = std::env::var("XTOOL_AX_RECORD").unwrap();
    let service = std::env::var("XTOOL_TM_SERVICE").unwrap_or("com.apple.dt.testmanagerd.remote.automation".into());
    let channel = std::env::var("XTOOL_TM_CHANNEL").ok();
    RUNTIME.block_on(async {
        let (mut adapter, handshake, _keep) = lockdown_tcp_tunnel(&addr, &record).await.unwrap();
        for (name, s) in &handshake.services {
            if name.contains("testmanager") || name.contains("pasteboard") || name.contains("automation") || name.contains("accessib") {
                eprintln!("service {name} port={} xpc={} ent={}", s.port, s.uses_remote_xpc, s.entitlement);
            }
        }
        let port = handshake.services.get(&service).expect("no service").port;
        let stream = adapter.connect_to_service_port(port).await.unwrap();
        let mut idev = idevice::Idevice::new(stream, "");
        if let Err(e) = idev.rsd_checkin().await {
            eprintln!("checkin failed: {e:?}");
            return;
        }
        eprintln!("checked in to {service}");
        let mut client = RemoteServerClient::new(idev.get_socket().unwrap());
        while let Ok(r) = tokio::time::timeout(Duration::from_millis(1500), client.read_message(0)).await {
            match r { Ok(m) => show("root", &m), Err(e) => { eprintln!("read err {e:?}"); return; } }
        }
        if let Some(name) = channel {
            match tokio::time::timeout(Duration::from_secs(5), client.make_channel(name.clone())).await {
                Ok(Ok(_)) => eprintln!("channel {name} opened"),
                other => { eprintln!("channel {name}: {other:?}"); return; }
            }
            if let Ok(sel) = std::env::var("XTOOL_TM_CALL") {
                let code = 1;
                let args: Vec<AuxValue> = std::env::var("XTOOL_TM_ARG").ok().map(|a| {
                    let v: Value = a.parse::<i64>().map(Value::from).unwrap_or(Value::String(a));
                    vec![AuxValue::archived_value(v)]
                }).unwrap_or_default();
                client.call_method(code, Some(sel.as_str()), if args.is_empty() { None } else { Some(args) }, true).await.unwrap();
                while let Ok(r) = tokio::time::timeout(Duration::from_millis(3000), client.read_message(code)).await {
                    match r { Ok(m) => show("reply", &m), Err(e) => { eprintln!("read err {e:?}"); break; } }
                }
                while let Ok(Ok(m)) = tokio::time::timeout(Duration::from_millis(500), client.read_message(-code)).await { show("rev", &m); }
            }
        }
    });
}

/// Puts the PNG at XTOOL_PASTE_PNG on the device pasteboard and presses Cmd+V.
#[test]
#[ignore]
fn paste_png() {
    use idevice::core_device::hid::{ButtonState, IndigoHidClient};
    use idevice::core_device::{GENERAL_PASTEBOARD, PasteboardServiceClient, UTI_PNG};
    use idevice::RsdService;
    let addr = std::env::var("XTOOL_AX_ADDR").unwrap();
    let record = std::env::var("XTOOL_AX_RECORD").unwrap();
    let png = std::fs::read(std::env::var("XTOOL_PASTE_PNG").unwrap()).unwrap();
    RUNTIME.block_on(async {
        let (mut adapter, mut handshake, _keep) = lockdown_tcp_tunnel(&addr, &record).await.unwrap();
        let mut pb = PasteboardServiceClient::connect_rsd(&mut adapter, &mut handshake).await.unwrap();
        pb.set_image(&png, UTI_PNG, GENERAL_PASTEBOARD).await.unwrap();
        eprintln!("pasteboard set ({} bytes)", png.len());
        let gate = crate::MediaGate::open(&mut adapter, &mut handshake).await.unwrap();
        let mut hid = IndigoHidClient::connect_rsd(&mut adapter, &mut handshake).await.unwrap();
        let pause = Duration::from_millis(60);
        hid.send_keyboard(0xE3, ButtonState::Down).await.unwrap();
        tokio::time::sleep(pause).await;
        hid.send_keyboard(0x19, ButtonState::Down).await.unwrap();
        tokio::time::sleep(pause).await;
        hid.send_keyboard(0x19, ButtonState::Up).await.unwrap();
        tokio::time::sleep(pause).await;
        hid.send_keyboard(0xE3, ButtonState::Up).await.unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;
        gate.close().await;
        eprintln!("pasted");
    });
}
