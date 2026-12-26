//! EEDC services discovered through their broadcast heartbeats.
//!
//! Each heartbeat shape is a protobuf message in `proto/*.proto` (Rust types
//! generated into [`crate::proto`]) and one variant of [`Heartbeat`].
//! Everything else (listener, registry, Tauri commands, UI table) works on
//! the common [`Service`] wrapper. Today the only type is eedcLogger's.
//!
//! # Adding a new heartbeat type
//!
//! 1. Put its `.proto` file in `proto/` and add its package to `proto.rs`.
//! 2. Add a variant to [`Heartbeat`] wrapping the generated message, with a
//!    `#[serde(rename = "...")]` kind tag.
//! 3. Fill in the `match` arms in [`Heartbeat`]'s methods (the compiler will
//!    point at every one).
//! 4. If it uses the shared EEDC endpoint, match it by `service_name` in
//!    [`decode_eedc`]; otherwise add a [`HeartbeatEndpoint`] to [`ENDPOINTS`].
//! 5. Mirror the message in `src/api.ts` (`Heartbeat` union) and add a case
//!    to `columnsOf` / `derivedOf` in `src/main.ts`.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use prost::Message;
use serde::Serialize;

use crate::proto;

/// Default time after the last heartbeat before a service is considered lost.
pub const DEFAULT_TIMEOUT_MS: u64 = 5_000;

// ---------------------------------------------------------------------------
// Heartbeat types
// ---------------------------------------------------------------------------

/// Heartbeat sent by eedcLogger (`proto/eedclogger.proto`).
pub type EedcLoggerHeartbeat = proto::eedclogger::v1::Heartbeat;

/// `service_name` eedcLogger sends (compared case-insensitively).
pub const EEDCLOGGER_SERVICE_NAME: &str = "eedcLogger";

/// eedcLogger's web UI port, used if a heartbeat has no usable `web_url`.
pub const EEDCLOGGER_DEFAULT_WEB_PORT: u16 = 8000;

/// A decoded heartbeat. Serialized with a `kind` tag so the frontend can tell
/// the types apart, e.g. `{ "kind": "eedclogger", "serviceName": ..., ... }`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind")]
pub enum Heartbeat {
    #[serde(rename = "eedclogger")]
    EedcLogger(EedcLoggerHeartbeat),
    // New service types go here, e.g.:
    // #[serde(rename = "foo")]
    // Foo(proto::foo::v1::Heartbeat),
}

impl Heartbeat {
    /// Short identifier of the heartbeat type (same as the serde `kind` tag).
    pub fn kind(&self) -> &'static str {
        match self {
            Heartbeat::EedcLogger(_) => "eedclogger",
        }
    }

    /// Human-readable name the service announces.
    pub fn service_name(&self) -> &str {
        match self {
            Heartbeat::EedcLogger(h) => &h.service_name,
        }
    }

    /// Value that, together with kind, name and source IP, identifies one
    /// service instance. Use whatever the heartbeat type offers (serial
    /// number, UUID, ...); return an empty string if it has nothing.
    pub fn instance_id(&self) -> String {
        match self {
            Heartbeat::EedcLogger(h) if !h.serial.is_empty() => h.serial.clone(),
            Heartbeat::EedcLogger(h) => h.serial_number.to_string(),
        }
    }

    /// Per-packet counter, if the heartbeat type has one.
    pub fn sequence_number(&self) -> Option<u32> {
        match self {
            Heartbeat::EedcLogger(h) => Some(h.sequence_number),
        }
    }

    /// The service's web UI (where to log in), if it has one. `source` is
    /// the heartbeat's source address, used when the heartbeat carries no
    /// usable address of its own.
    pub fn web_ui_url(&self, source: IpAddr) -> Option<String> {
        match self {
            Heartbeat::EedcLogger(h) => Some(eedclogger_web_ui(h, source, || {
                from_local_docker_bridge(source)
            })),
        }
    }
}

/// eedcLogger's web UI: its `web_url` if that is plain `http(s)://<ip>[:port]/...`
/// on the heartbeat's own `ip_address`; else `http://<ip_address>:8000/`. If
/// `ip_address` is missing or unspecified, the heartbeat's source IP is used.
///
/// One exception: a `web_url` on `localhost` / `127.0.0.1` is used as given if
/// `local_container()` says the sender is a container on this machine. That
/// is eedcLogger's test container, whose own address the browser may not
/// reach (Windows under WSL), announcing the port Docker publishes.
///
/// Only URLs built this way are opened, so a heartbeat can't make eedcDetect
/// open anything but a web page on the device that announced it.
fn eedclogger_web_ui(
    h: &EedcLoggerHeartbeat,
    source: IpAddr,
    local_container: impl FnOnce() -> bool,
) -> String {
    let ip = match h.ip_address.parse::<Ipv4Addr>() {
        Ok(ip) if !ip.is_unspecified() => IpAddr::V4(ip),
        _ => source,
    };
    let host = match ip {
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(v6) => format!("[{v6}]"),
    };
    if let Some((scheme, rest)) = h
        .web_url
        .strip_prefix("http://")
        .map(|r| ("http", r))
        .or_else(|| h.web_url.strip_prefix("https://").map(|r| ("https", r)))
    {
        let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
        // An unparsable port leaves no host, so it doesn't match.
        let (url_host, port) = match authority.rsplit_once(':') {
            Some((hst, p)) => match p.parse::<u16>() {
                Ok(p) => (hst, Some(p)),
                Err(_) => ("", None),
            },
            None => (authority, None),
        };
        let path_ok = path
            .chars()
            .all(|c| c.is_ascii_graphic() && !matches!(c, '"' | '<' | '>' | '\\' | '`'));
        let is_localhost = matches!(url_host, "localhost" | "127.0.0.1");
        if path_ok && (url_host == host || (is_localhost && local_container())) {
            let path = if path.is_empty() { "/" } else { path };
            return match port {
                Some(p) => format!("{scheme}://{url_host}:{p}{path}"),
                None => format!("{scheme}://{url_host}{path}"),
            };
        }
    }
    format!("http://{host}:{EEDCLOGGER_DEFAULT_WEB_PORT}/")
}

/// Whether `source` is on a local Docker bridge: in the subnet of this
/// machine's `docker0` or a Docker network's `br-<id>` (12 hex digits), so the
/// sender is a container here.
pub fn from_local_docker_bridge(source: IpAddr) -> bool {
    let IpAddr::V4(src) = source else {
        return false;
    };
    let Ok(ifaces) = if_addrs::get_if_addrs() else {
        return false;
    };
    ifaces.iter().any(|iface| {
        let docker = iface.name == "docker0"
            || iface
                .name
                .strip_prefix("br-")
                .is_some_and(|id| id.len() == 12 && id.chars().all(|c| c.is_ascii_hexdigit()));
        match &iface.addr {
            if_addrs::IfAddr::V4(a) if docker => {
                let mask = u32::from(a.netmask);
                u32::from(a.ip) & mask == u32::from(src) & mask && a.ip != src
            }
            _ => false,
        }
    })
}

// ---------------------------------------------------------------------------
// Where heartbeats arrive
// ---------------------------------------------------------------------------

/// Result of decoding one datagram: a heartbeat, or `None` for a valid
/// heartbeat of a service type eedcDetect doesn't show.
pub type Decoded = Result<Option<Heartbeat>, prost::DecodeError>;

/// A UDP port heartbeats are broadcast to, and how to decode its packets.
#[derive(Debug, Clone, Copy)]
pub struct HeartbeatEndpoint {
    /// Label shown in the UI and logs.
    pub name: &'static str,
    pub port: u16,
    pub decode: fn(&[u8]) -> Decoded,
}

/// Every endpoint the listener listens on. One socket/thread each.
pub const ENDPOINTS: &[HeartbeatEndpoint] = &[HeartbeatEndpoint {
    name: "eedc",
    port: 61148,
    decode: decode_eedc,
}];

/// Decoder for port 61148, which every EEDC service shares.
///
/// The heartbeats have no type field, but all of them put `service_name` in
/// field 1, so the type is told by that name. Heartbeats of other services
/// decode too, as protobuf skips or reinterprets fields, so they are
/// recognized by name and ignored.
fn decode_eedc(buf: &[u8]) -> Decoded {
    let hb = EedcLoggerHeartbeat::decode(buf)?;
    if hb
        .service_name
        .eq_ignore_ascii_case(EEDCLOGGER_SERVICE_NAME)
    {
        Ok(Some(Heartbeat::EedcLogger(hb)))
    } else {
        Ok(None)
    }
}

// ---------------------------------------------------------------------------
// Tracked services
// ---------------------------------------------------------------------------

/// Identifies one service instance across heartbeats. The source port is left
/// out on purpose: senders may use an ephemeral port.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ServiceKey {
    pub kind: &'static str,
    pub ip: IpAddr,
    pub service_name: String,
    pub instance_id: String,
}

impl ServiceKey {
    fn new(source: SocketAddr, hb: &Heartbeat) -> Self {
        Self {
            kind: hb.kind(),
            ip: source.ip(),
            service_name: hb.service_name().to_owned(),
            instance_id: hb.instance_id(),
        }
    }
}

/// A discovered service: its latest heartbeat plus receive metadata.
/// Serialized as camelCase to match `Service` in `src/api.ts`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Service {
    /// Stable id for the UI, derived from [`ServiceKey`].
    pub id: String,
    /// Copied from [`Heartbeat::service_name`] so the UI needn't know each type.
    pub service_name: String,
    /// Copied from [`Heartbeat::instance_id`].
    pub instance_id: String,
    /// Source address of the latest heartbeat datagram.
    pub source_addr: SocketAddr,
    /// Unix time in ms of the first heartbeat seen from this service.
    pub first_seen_ms: u64,
    /// Unix time in ms of the latest heartbeat.
    pub last_seen_ms: u64,
    /// Number of heartbeats received.
    pub heartbeat_count: u64,
    /// Heartbeats missed according to the sequence number, if the type has one.
    pub missed_count: u64,
    /// The service's web UI, from [`Heartbeat::web_ui_url`]; opened by the
    /// Open button (`open_web_ui` in `lib.rs`).
    pub web_ui_url: Option<String>,
    /// No heartbeat within the timeout (see [`ServiceRegistry::mark_lost`]).
    /// The service stays listed, but its web UI can't be opened.
    pub lost: bool,
    pub heartbeat: Heartbeat,
}

/// Keeps track of every service heard from. Not thread-safe by itself; wrap it
/// in a `Mutex` when shared (see `lib.rs`).
#[derive(Debug, Default)]
pub struct ServiceRegistry {
    services: HashMap<ServiceKey, Service>,
}

impl ServiceRegistry {
    /// Record a heartbeat received from `source` at `now_ms`.
    /// The listener calls this for every decoded datagram.
    ///
    /// A heartbeat can arrive twice, e.g. if this machine is on the same subnet
    /// by both cable and Wi-Fi. Copies have the same sequence number and count
    /// once.
    pub fn record(&mut self, source: SocketAddr, heartbeat: Heartbeat, now_ms: u64) {
        let key = ServiceKey::new(source, &heartbeat);
        match self.services.get_mut(&key) {
            Some(svc) => {
                if let (Some(prev), Some(cur)) =
                    (svc.heartbeat.sequence_number(), heartbeat.sequence_number())
                {
                    if cur == prev {
                        svc.last_seen_ms = now_ms;
                        svc.lost = false;
                        return;
                    }
                    // A smaller number means the service restarted; don't count it as missed.
                    let gap = cur.wrapping_sub(prev);
                    if cur > prev && gap > 1 {
                        svc.missed_count += u64::from(gap - 1);
                    }
                }
                svc.source_addr = source;
                svc.last_seen_ms = now_ms;
                svc.heartbeat_count += 1;
                svc.web_ui_url = heartbeat.web_ui_url(source.ip());
                svc.lost = false;
                svc.heartbeat = heartbeat;
            }
            None => {
                let id = format!(
                    "{}/{}/{}/{}",
                    key.kind, key.ip, key.service_name, key.instance_id
                );
                let svc = Service {
                    id,
                    service_name: key.service_name.clone(),
                    instance_id: key.instance_id.clone(),
                    source_addr: source,
                    first_seen_ms: now_ms,
                    last_seen_ms: now_ms,
                    heartbeat_count: 1,
                    missed_count: 0,
                    web_ui_url: heartbeat.web_ui_url(source.ip()),
                    lost: false,
                    heartbeat,
                };
                self.services.insert(key, svc);
            }
        }
    }

    /// Mark services not heard from within `timeout_ms` as lost. They stay
    /// listed; the next heartbeat clears the mark.
    pub fn mark_lost(&mut self, now_ms: u64, timeout_ms: u64) {
        for svc in self.services.values_mut() {
            svc.lost = now_ms.saturating_sub(svc.last_seen_ms) > timeout_ms;
        }
    }

    /// The service with this [`Service::id`].
    pub fn get(&self, id: &str) -> Option<&Service> {
        self.services.values().find(|s| s.id == id)
    }

    /// Snapshot of all services, sorted for a stable display order.
    pub fn list(&self) -> Vec<Service> {
        let mut out: Vec<Service> = self.services.values().cloned().collect();
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }
}

/// Current Unix time in milliseconds.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn logger(serial: &str, seq: u32) -> EedcLoggerHeartbeat {
        EedcLoggerHeartbeat {
            service_name: EEDCLOGGER_SERVICE_NAME.into(),
            serial_number: 0,
            sequence_number: seq,
            ip_address: "192.168.1.20".into(),
            interface: "br-eth1".into(),
            web_url: "http://192.168.1.20:8000/".into(),
            serial: serial.into(),
            version: "0.1.0".into(),
            description: "Inverter 3".into(),
            location: "Cabinet B".into(),
        }
    }

    fn hb(serial: &str, seq: u32) -> Heartbeat {
        Heartbeat::EedcLogger(logger(serial, seq))
    }

    fn addr(s: &str) -> SocketAddr {
        s.parse().unwrap()
    }

    fn url(h: EedcLoggerHeartbeat, source: &str) -> Option<String> {
        Some(eedclogger_web_ui(&h, source.parse().unwrap(), || false))
    }

    #[test]
    fn counts_duplicate_copies_once() {
        let mut reg = ServiceRegistry::default();
        for (seq, ms) in [(1, 1_000), (2, 2_000), (4, 4_000)] {
            reg.record(addr("192.168.1.20:40000"), hb("EL-1", seq), ms);
            reg.record(addr("192.168.1.20:40000"), hb("EL-1", seq), ms + 5);
        }
        let list = reg.list();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].heartbeat_count, 3);
        assert_eq!(list[0].missed_count, 1); // number 3
        assert_eq!(list[0].last_seen_ms, 4_005);
    }

    #[test]
    fn tracks_updates_and_missed_heartbeats() {
        let mut reg = ServiceRegistry::default();
        reg.record(addr("192.168.1.20:40000"), hb("EL-1", 10), 1_000);
        // Different source port, same instance.
        reg.record(addr("192.168.1.20:40001"), hb("EL-1", 13), 2_000);

        let list = reg.list();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].heartbeat_count, 2);
        assert_eq!(list[0].missed_count, 2);
        assert_eq!(list[0].first_seen_ms, 1_000);
        assert_eq!(list[0].last_seen_ms, 2_000);
        assert_eq!(reg.get(&list[0].id).unwrap().instance_id, "EL-1");
    }

    #[test]
    fn separates_instances_and_keeps_lost() {
        let mut reg = ServiceRegistry::default();
        reg.record(addr("192.168.1.20:1"), hb("EL-1", 0), 0);
        reg.record(addr("192.168.1.20:1"), hb("EL-2", 0), 4_000);
        reg.record(addr("192.168.1.21:1"), hb("EL-1", 0), 4_000);
        assert_eq!(reg.list().len(), 3);

        reg.mark_lost(6_000, DEFAULT_TIMEOUT_MS);
        let list = reg.list();
        assert_eq!(list.len(), 3, "lost services stay listed");
        let lost: Vec<_> = list
            .iter()
            .filter(|s| s.lost)
            .map(|s| s.id.as_str())
            .collect();
        assert_eq!(lost, ["eedclogger/192.168.1.20/eedcLogger/EL-1"]);

        // A new heartbeat brings it back.
        reg.record(addr("192.168.1.20:1"), hb("EL-1", 1), 7_000);
        reg.mark_lost(7_000, DEFAULT_TIMEOUT_MS);
        assert!(reg.list().iter().all(|s| !s.lost));
    }

    #[test]
    fn decodes_eedclogger_and_ignores_other_services() {
        let bytes = logger("EL-1", 9).encode_to_vec();
        assert_eq!((ENDPOINTS[0].decode)(&bytes).unwrap(), Some(hb("EL-1", 9)));

        // Matched case-insensitively.
        let lower = EedcLoggerHeartbeat {
            service_name: "eedclogger".into(),
            ..logger("", 1)
        };
        assert!(
            (ENDPOINTS[0].decode)(&lower.encode_to_vec())
                .unwrap()
                .is_some()
        );

        // Other services on the same port are not detected.
        for name in ["CAN2Modbus", "ModbusRTU2TCP", ""] {
            let other = EedcLoggerHeartbeat {
                service_name: name.into(),
                ..logger("", 1)
            };
            assert_eq!(
                (ENDPOINTS[0].decode)(&other.encode_to_vec()).unwrap(),
                None,
                "{name}"
            );
        }

        assert!((ENDPOINTS[0].decode)(&[0xff, 0xff]).is_err());
    }

    #[test]
    fn instance_id_falls_back_to_serial_number() {
        let h = Heartbeat::EedcLogger(EedcLoggerHeartbeat {
            serial_number: 42,
            ..logger("", 1)
        });
        assert_eq!(h.instance_id(), "42");
        assert_eq!(hb("EL-1", 1).instance_id(), "EL-1");
    }

    #[test]
    fn web_ui_url_uses_heartbeat_address() {
        assert_eq!(
            url(logger("", 1), "10.0.0.9").as_deref(),
            Some("http://192.168.1.20:8000/")
        );
        let https = EedcLoggerHeartbeat {
            web_url: "https://192.168.1.20/login".into(),
            ..logger("", 1)
        };
        assert_eq!(
            url(https, "10.0.0.9").as_deref(),
            Some("https://192.168.1.20/login")
        );
    }

    #[test]
    fn web_ui_url_falls_back_safely() {
        // No address in the heartbeat: the source IP, default port.
        let none = EedcLoggerHeartbeat {
            ip_address: String::new(),
            web_url: String::new(),
            ..logger("", 1)
        };
        assert_eq!(
            url(none, "10.0.0.9").as_deref(),
            Some("http://10.0.0.9:8000/")
        );
        let unspecified = EedcLoggerHeartbeat {
            ip_address: "0.0.0.0".into(),
            web_url: "http://0.0.0.0:8000/".into(),
            ..logger("", 1)
        };
        assert_eq!(
            url(unspecified, "10.0.0.9").as_deref(),
            Some("http://10.0.0.9:8000/")
        );
        // web_url pointing elsewhere, or not http(s): not opened as given.
        for bad in [
            "http://evil.example/",
            "http://192.168.1.20.evil.example:8000/",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "http://192.168.1.20:8000/\"x",
            "http://192.168.1.20:99999/",
        ] {
            let h = EedcLoggerHeartbeat {
                web_url: bad.into(),
                ..logger("", 1)
            };
            assert_eq!(
                url(h, "10.0.0.9").as_deref(),
                Some("http://192.168.1.20:8000/"),
                "{bad}"
            );
        }
    }

    #[test]
    fn web_ui_url_localhost_only_for_local_container() {
        let docker = EedcLoggerHeartbeat {
            ip_address: "172.17.0.4".into(),
            web_url: "http://localhost:18000/".into(),
            ..logger("", 1)
        };
        let source: IpAddr = "172.17.0.4".parse().unwrap();
        assert_eq!(
            eedclogger_web_ui(&docker, source, || true),
            "http://localhost:18000/"
        );
        // From the network: not opened as given.
        assert_eq!(
            eedclogger_web_ui(&docker, source, || false),
            "http://172.17.0.4:8000/"
        );
        // Only localhost; other hosts still have to be the heartbeat's address.
        let other = EedcLoggerHeartbeat {
            web_url: "http://evil.example/".into(),
            ..docker.clone()
        };
        assert_eq!(
            eedclogger_web_ui(&other, source, || true),
            "http://172.17.0.4:8000/"
        );
        // Not asked unless the URL is on localhost.
        eedclogger_web_ui(&logger("", 1), source, || panic!("asked"));
    }

    #[test]
    fn serializes_with_kind_tag() {
        let mut reg = ServiceRegistry::default();
        reg.record(addr("192.168.1.20:61148"), hb("EL-7", 1), 0);
        let json = serde_json::to_value(&reg.list()[0]).unwrap();
        assert_eq!(json["sourceAddr"], "192.168.1.20:61148");
        assert_eq!(json["instanceId"], "EL-7");
        assert_eq!(json["webUiUrl"], "http://192.168.1.20:8000/");
        assert_eq!(json["heartbeat"]["kind"], "eedclogger");
        assert_eq!(json["heartbeat"]["ipAddress"], "192.168.1.20");
    }
}
