//! Probe of the accessibility audit service (what Accessibility Inspector uses):
//! `cargo test --lib ax_probe -- --ignored --nocapture` with XTOOL_AX_ADDR and XTOOL_AX_RECORD.
//! XTOOL_AX_PRESS=<caption prefix> stops there and queries that element.

use crate::{RUNTIME, lockdown_tcp_tunnel};
use idevice::dvt::message::AuxValue;
use idevice::dvt::remote_server::RemoteServerClient;
use idevice::provider::RsdProvider;
use plist::{Dictionary, Value};
use std::time::Duration;

fn passthrough(v: Value) -> Value {
    let mut d = Dictionary::new();
    d.insert("ObjectType".into(), "passthrough".into());
    d.insert("Value".into(), v);
    Value::Dictionary(d)
}

/// Drops the {ObjectType, Value} wrappers.
fn simplify(v: &Value) -> serde_json::Value {
    match v {
        Value::Dictionary(d) => {
            if let (Some(t), Some(inner)) = (d.get("ObjectType"), d.get("Value")) {
                let s = simplify(inner);
                return match t.as_string() {
                    Some("passthrough") | None => s,
                    Some(t) => serde_json::json!({ "@": t, "v": s }),
                };
            }
            serde_json::Value::Object(d.iter().map(|(k, v)| (k.clone(), simplify(v))).collect())
        }
        Value::Array(a) => serde_json::Value::Array(a.iter().map(simplify).collect()),
        Value::String(s) => s.clone().into(),
        Value::Integer(i) => i.as_signed().unwrap_or(0).into(),
        Value::Real(r) => (*r).into(),
        Value::Boolean(b) => (*b).into(),
        Value::Data(d) => d.iter().map(|b| format!("{b:02x}")).collect::<String>().into(),
        other => format!("{other:?}").into(),
    }
}

fn show(label: &str, m: &idevice::dvt::message::Message) {
    if matches!(&m.data, Some(Value::String(s)) if s == "hostAppStateChanged:") {
        return;
    }
    let mut out = format!("{label}: data={}", m.data.as_ref().map(|d| simplify(d).to_string()).unwrap_or_default());
    if let Some(aux) = &m.aux {
        for v in &aux.values {
            match v {
                AuxValue::Array(b) => match ns_keyed_archive::decode::from_bytes(b) {
                    Ok(p) => out += &format!("\n  arg {}", simplify(&p)),
                    Err(_) => out += &format!("\n  arg bytes {}", b.len()),
                },
                other => out += &format!("\n  arg {other:?}"),
            }
        }
    }
    eprintln!("{}", out.chars().take(1500).collect::<String>());
}

/// The AXAuditElementAttribute_v1 object named `name` anywhere inside `v`.
fn find_attribute(v: &Value, name: &str) -> Option<Value> {
    match v {
        Value::Dictionary(d) => {
            if d.get("ObjectType").and_then(|t| t.as_string()) == Some("AXAuditElementAttribute_v1")
                && simplify(v)["v"]["AttributeNameValue_v1"].as_str() == Some(name)
            {
                return Some(v.clone());
            }
            d.values().find_map(|x| find_attribute(x, name))
        }
        Value::Array(a) => a.iter().find_map(|x| find_attribute(x, name)),
        _ => None,
    }
}

/// `attr` with its AttributeNameValue_v1 replaced by `name`.
fn renamed(attr: &Value, name: &str) -> Value {
    fn walk(v: &mut Value, name: &str) -> bool {
        if let Value::Dictionary(d) = v {
            if let Some(Value::Dictionary(n)) = d.get_mut("AttributeNameValue_v1") {
                n.insert("Value".into(), name.into());
                return true;
            }
            for x in d.values_mut() {
                if walk(x, name) {
                    return true;
                }
            }
        }
        false
    }
    let mut a = attr.clone();
    walk(&mut a, name);
    a
}

struct Focus {
    caption: String,
    id: String,
    element: Option<Value>,
    raw: Value,
}

async fn call(client: &mut RemoteServerClient<Box<dyn idevice::ReadWrite>>, sel: &str, args: Vec<Value>) {
    let args = args.into_iter().map(AuxValue::archived_value).collect::<Vec<_>>();
    client
        .call_method(0, Some(sel), if args.is_empty() { None } else { Some(args) }, true)
        .await
        .unwrap();
}

async fn drain(client: &mut RemoteServerClient<Box<dyn idevice::ReadWrite>>, label: &str, wait: u64) {
    while let Ok(Ok(m)) = tokio::time::timeout(Duration::from_millis(wait), client.read_message(0)).await {
        show(label, &m);
    }
}

async fn move_focus(client: &mut RemoteServerClient<Box<dyn idevice::ReadWrite>>, direction: i64) -> Option<Focus> {
    let mut opts = Dictionary::new();
    opts.insert("allowNonAX".into(), passthrough(false.into()));
    opts.insert("direction".into(), passthrough(direction.into()));
    opts.insert("includeContainers".into(), passthrough(true.into()));
    call(client, "deviceInspectorMoveWithOptions:", vec![passthrough(Value::Dictionary(opts))]).await;
    while let Ok(Ok(m)) = tokio::time::timeout(Duration::from_millis(2000), client.read_message(0)).await {
        if !matches!(&m.data, Some(Value::String(s)) if s == "hostInspectorCurrentElementChanged:") {
            continue;
        }
        let Some(AuxValue::Array(b)) = m.aux.as_ref().and_then(|a| a.values.first()) else { return None };
        let raw = ns_keyed_archive::decode::from_bytes(b).ok()?;
        let j = simplify(&raw);
        let f = &j["v"];
        let element = raw
            .as_dictionary()
            .and_then(|d| d.get("Value"))
            .and_then(|v| v.as_dictionary())
            .and_then(|d| d.get("Value"))
            .and_then(|v| v.as_dictionary())
            .and_then(|d| d.get("ElementValue_v1"))
            .cloned();
        return Some(Focus {
            caption: f["CaptionTextValue_v1"].as_str().unwrap_or("").replace('\n', " / "),
            id: f["ElementValue_v1"]["v"]["PlatformElementValue_v1"].to_string(),
            element,
            raw,
        });
    }
    None
}

#[test]
#[ignore]
fn ax_probe() {
    let addr = std::env::var("XTOOL_AX_ADDR").unwrap();
    let record = std::env::var("XTOOL_AX_RECORD").unwrap();
    let target = std::env::var("XTOOL_AX_PRESS").ok().filter(|t| !t.is_empty());
    let steps: usize = std::env::var("XTOOL_AX_STEPS").ok().and_then(|v| v.parse().ok()).unwrap_or(60);
    RUNTIME.block_on(async {
        let (mut adapter, handshake, _keep) = lockdown_tcp_tunnel(&addr, &record).await.unwrap();
        let name = "com.apple.accessibility.axAuditDaemon.remoteserver.shim.remote";
        let port = handshake.services.get(name).expect("no axAudit service").port;
        let stream = adapter.connect_to_service_port(port).await.unwrap();
        let mut idev = idevice::Idevice::new(stream, "");
        idev.rsd_checkin().await.unwrap();
        let mut client = RemoteServerClient::new(idev.get_socket().unwrap());

        call(&mut client, "deviceCapabilities", vec![]).await;
        call(&mut client, "deviceSetAppMonitoringEnabled:", vec![true.into()]).await;
        call(&mut client, "deviceInspectorSetMonitoredEventType:", vec![0i64.into()]).await;
        call(&mut client, "deviceInspectorShowVisuals:", vec![false.into()]).await;
        call(&mut client, "deviceInspectorEnable:", vec![true.into()]).await;
        while tokio::time::timeout(Duration::from_millis(800), client.read_message(0)).await.is_ok() {}

        if std::env::var("XTOOL_AX_FETCH").is_ok() {
            let mut pt = Dictionary::new();
            pt.insert("x".into(), 0.09f64.into());
            pt.insert("y".into(), 0.093f64.into());
            let variants: Vec<(&str, Value)> = vec![
                ("string", passthrough("{0.09, 0.093}".into())),
                ("dict", passthrough(Value::Dictionary(pt.clone()))),
                ("array", passthrough(Value::Array(vec![0.09f64.into(), 0.093f64.into()]))),
            ];
            for (label, arg) in variants {
                let t = std::time::Instant::now();
                call(&mut client, "deviceFetchElementAtNormalizedDeviceCoordinate:", vec![arg]).await;
                drain(&mut client, &format!("fetch {label}"), 1200).await;
                eprintln!("fetch {label} {} ms", t.elapsed().as_millis());
            }
            return;
        }
        let start = std::time::Instant::now();
        let mut seen = std::collections::HashSet::new();
        for i in 0..steps {
            let t0 = std::time::Instant::now();
            let Some(focus) = move_focus(&mut client, if i == 0 { 5 } else { 4 }).await else {
                eprintln!("{i}: no element");
                if i < 2 {
                    continue;
                }
                break;
            };
            eprintln!("{i:2} {:4}ms  {}", t0.elapsed().as_millis(), focus.caption);
            if let (Some(t), Some(el)) = (&target, &focus.element) {
                if focus.caption.starts_with(t.as_str()) {
                    if let Ok(text) = std::env::var("XTOOL_AX_SET") {
                        let value_attr = find_attribute(&focus.raw, "Value")
                            .unwrap_or_else(|| renamed(&find_attribute(&focus.raw, "Label").unwrap(), "Value"));
                        let t = std::time::Instant::now();
                        call(&mut client, "deviceElement:setValue:attribute:", vec![el.clone(), passthrough(text.clone().into()), value_attr]).await;
                        drain(&mut client, "set", 1000).await;
                        eprintln!("set value {} ms", t.elapsed().as_millis());
                        break;
                    }
                    let label = find_attribute(&focus.raw, "Label").expect("no Label attribute");
                    for name in ["2003", "AXAttribute-2003", "AXFrame-2003", "AX-2003", "AXFrameAttribute", "ElementFrameValue_v1", "Frame_v1"] {
                        call(&mut client, "deviceElement:valueForAttribute:", vec![el.clone(), renamed(&label, name)]).await;
                        drain(&mut client, &format!("attr {name}"), 800).await;
                    }
                    break;
                }
            }
            if !seen.insert(focus.id.clone() + &focus.caption) {
                eprintln!("(wrapped)");
                break;
            }
        }
        eprintln!("total {} ms", start.elapsed().as_millis());
        call(&mut client, "devicePerformFinalCleanup", vec![]).await;
        drain(&mut client, "cleanup", 500).await;
    });
}
