//! EEDC services discovered through their multicast heartbeats.
//!
//! Different EEDC services send differently shaped heartbeats. Each shape is a
//! protobuf message in `proto/*.proto` (Rust types generated into
//! [`crate::proto`]) and one variant of [`Heartbeat`]. Everything else
//! (listener, registry, Tauri commands, UI table) works on the common
//! [`Service`] wrapper.
//!
//! # Adding a new heartbeat type
//!
//! 1. Put its `.proto` file in `proto/` and add its package to `proto.rs`.
//! 2. Add a variant to [`Heartbeat`] wrapping the generated message, with a
//!    `#[serde(rename = "...")]` kind tag.
//! 3. Fill in the `match` arms in [`Heartbeat`]'s methods (the compiler will
//!    point at every one).
//! 4. Add a [`HeartbeatEndpoint`] to [`ENDPOINTS`] with its multicast group,
//!    port and decoder. If it uses the shared EEDC endpoint, add it to
//!    [`decode_eedc`] instead, matched by `service_name`.
//! 5. Mirror the message in `src/api.ts` (`Heartbeat` union) and add a case
//!    to `detailsOf` in `src/main.ts`.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr, SocketAddr};

use prost::Message;
use serde::Serialize;

use crate::proto;

/// Default time after the last heartbeat before a service is considered gone.
pub const DEFAULT_TIMEOUT_MS: u64 = 5_000;

// ---------------------------------------------------------------------------
// Heartbeat types
// ---------------------------------------------------------------------------

/// Heartbeat sent by can2modbus (`proto/can2modbus.proto`).
pub type Can2ModbusHeartbeat = proto::can2modbus::v1::Heartbeat;

/// Heartbeat sent by ModbusTCP2TCP (`proto/modbustcp2tcp.proto`).
pub type ModbusTcp2TcpHeartbeat = proto::modbustcp2tcp::v1::Heartbeat;

/// `service_name` ModbusTCP2TCP sends by default (compared case-insensitively).
pub const MODBUSTCP2TCP_SERVICE_NAME: &str = "ModbusTCP2TCP";

/// A decoded heartbeat. Serialized with a `kind` tag so the frontend can tell
/// the types apart, e.g. `{ "kind": "can2modbus", "serviceName": ..., ... }`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind")]
pub enum Heartbeat {
    #[serde(rename = "can2modbus")]
    Can2Modbus(Can2ModbusHeartbeat),
    #[serde(rename = "modbustcp2tcp")]
    ModbusTcp2Tcp(ModbusTcp2TcpHeartbeat),
    // New service types go here, e.g.:
    // #[serde(rename = "foo")]
    // Foo(proto::foo::v1::Heartbeat),
}

impl Heartbeat {
    /// Short identifier of the heartbeat type (same as the serde `kind` tag).
    pub fn kind(&self) -> &'static str {
        match self {
            Heartbeat::Can2Modbus(_) => "can2modbus",
            Heartbeat::ModbusTcp2Tcp(_) => "modbustcp2tcp",
        }
    }

    /// Human-readable name the service announces.
    pub fn service_name(&self) -> &str {
        match self {
            Heartbeat::Can2Modbus(h) => &h.service_name,
            Heartbeat::ModbusTcp2Tcp(h) => &h.service_name,
        }
    }

    /// Value that, together with kind, name and source IP, identifies one
    /// service instance. Use whatever the heartbeat type offers (serial
    /// number, UUID, ...); return an empty string if it has nothing.
    pub fn instance_id(&self) -> String {
        match self {
            Heartbeat::Can2Modbus(h) => h.serial_number.to_string(),
            Heartbeat::ModbusTcp2Tcp(h) => h.serial_number.to_string(),
        }
    }

    /// Per-packet counter, if the heartbeat type has one.
    pub fn sequence_number(&self) -> Option<u32> {
        match self {
            Heartbeat::Can2Modbus(h) => Some(h.sequence_number),
            Heartbeat::ModbusTcp2Tcp(h) => Some(h.sequence_number),
        }
    }
}

// ---------------------------------------------------------------------------
// Where heartbeats arrive
// ---------------------------------------------------------------------------

/// A multicast group/port the listener joins, and how to decode its packets.
#[derive(Debug, Clone, Copy)]
pub struct HeartbeatEndpoint {
    /// Label shown in the UI and logs.
    pub name: &'static str,
    /// IPv6 multicast group (link-local `ff02::/16`).
    pub group: Ipv6Addr,
    pub port: u16,
    pub decode: fn(&[u8]) -> Result<Heartbeat, prost::DecodeError>,
}

/// Every endpoint the listener joins. One socket/thread each.
pub const ENDPOINTS: &[HeartbeatEndpoint] = &[HeartbeatEndpoint {
    name: "eedc",
    // ff02::eedc:1
    group: Ipv6Addr::new(0xff02, 0, 0, 0, 0, 0, 0xeedc, 1),
    port: 61148,
    decode: decode_eedc,
}];

/// Decoder for `[ff02::eedc:1]:61148`, which several EEDC services share.
///
/// Their heartbeats have no type field, but all of them put `service_name` in
/// field 1. So the packet is decoded as can2modbus first (protobuf skips
/// fields it doesn't know), and decoded again with the matching message if
/// `service_name` names another service type. Anything else is can2modbus,
/// whose `service_name` is configurable.
fn decode_eedc(buf: &[u8]) -> Result<Heartbeat, prost::DecodeError> {
    let c2m = Can2ModbusHeartbeat::decode(buf)?;
    if c2m
        .service_name
        .eq_ignore_ascii_case(MODBUSTCP2TCP_SERVICE_NAME)
    {
        return ModbusTcp2TcpHeartbeat::decode(buf).map(Heartbeat::ModbusTcp2Tcp);
    }
    Ok(Heartbeat::Can2Modbus(c2m))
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
    pub fn record(&mut self, source: SocketAddr, heartbeat: Heartbeat, now_ms: u64) {
        let key = ServiceKey::new(source, &heartbeat);
        match self.services.get_mut(&key) {
            Some(svc) => {
                if let (Some(prev), Some(cur)) =
                    (svc.heartbeat.sequence_number(), heartbeat.sequence_number())
                {
                    // A smaller number means the service restarted; don't count it as missed.
                    let gap = cur.wrapping_sub(prev);
                    if cur > prev && gap > 1 {
                        svc.missed_count += u64::from(gap - 1);
                    }
                }
                svc.source_addr = source;
                svc.last_seen_ms = now_ms;
                svc.heartbeat_count += 1;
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
                    heartbeat,
                };
                self.services.insert(key, svc);
            }
        }
    }

    /// Drop services not heard from within `timeout_ms`.
    pub fn prune(&mut self, now_ms: u64, timeout_ms: u64) {
        self.services
            .retain(|_, svc| now_ms.saturating_sub(svc.last_seen_ms) <= timeout_ms);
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

    fn c2m(serial: u32, seq: u32) -> Heartbeat {
        Heartbeat::Can2Modbus(Can2ModbusHeartbeat {
            service_name: "can2modbus".into(),
            serial_number: serial,
            sequence_number: seq,
            modbus_addr: "0.0.0.0:502".into(),
            can_interface: "can0".into(),
            modbus_bind: "0.0.0.0:502".into(),
            dbc_filename: "SimpBMS.dbc".into(),
        })
    }

    fn mt2t(serial: u32, seq: u32) -> ModbusTcp2TcpHeartbeat {
        ModbusTcp2TcpHeartbeat {
            service_name: MODBUSTCP2TCP_SERVICE_NAME.into(),
            serial_number: serial,
            sequence_number: seq,
            rs485_port: "/dev/ttyUSB0".into(),
            modbus_addr: "0.0.0.0:502".into(),
            modbus_bind: "0.0.0.0:502".into(),
        }
    }

    fn addr(s: &str) -> SocketAddr {
        s.parse().unwrap()
    }

    #[test]
    fn tracks_updates_and_missed_heartbeats() {
        let mut reg = ServiceRegistry::default();
        reg.record(addr("[fe80::1]:40000"), c2m(1, 10), 1_000);
        // Different source port, same instance.
        reg.record(addr("[fe80::1]:40001"), c2m(1, 13), 2_000);

        let list = reg.list();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].heartbeat_count, 2);
        assert_eq!(list[0].missed_count, 2);
        assert_eq!(list[0].first_seen_ms, 1_000);
        assert_eq!(list[0].last_seen_ms, 2_000);
    }

    #[test]
    fn separates_instances_and_prunes_stale() {
        let mut reg = ServiceRegistry::default();
        reg.record(addr("[fe80::1]:1"), c2m(1, 0), 0);
        reg.record(addr("[fe80::1]:1"), c2m(2, 0), 4_000);
        reg.record(addr("[fe80::2]:1"), c2m(1, 0), 4_000);
        assert_eq!(reg.list().len(), 3);

        reg.prune(6_000, DEFAULT_TIMEOUT_MS);
        assert_eq!(reg.list().len(), 2);
    }

    #[test]
    fn decodes_can2modbus_packet() {
        let Heartbeat::Can2Modbus(original) = c2m(42, 9) else {
            unreachable!()
        };
        let bytes = original.encode_to_vec();
        assert_eq!((ENDPOINTS[0].decode)(&bytes).unwrap(), c2m(42, 9));
        assert!((ENDPOINTS[0].decode)(&[0xff, 0xff]).is_err());
    }

    #[test]
    fn decodes_modbustcp2tcp_packet_on_shared_endpoint() {
        let bytes = mt2t(7, 3).encode_to_vec();
        let decoded = (ENDPOINTS[0].decode)(&bytes).unwrap();
        assert_eq!(decoded, Heartbeat::ModbusTcp2Tcp(mt2t(7, 3)));
        assert_eq!(decoded.kind(), "modbustcp2tcp");
        assert_eq!(decoded.instance_id(), "7");

        // Matched case-insensitively.
        let lower = ModbusTcp2TcpHeartbeat {
            service_name: "modbustcp2tcp".into(),
            ..mt2t(7, 3)
        };
        assert_eq!(
            (ENDPOINTS[0].decode)(&lower.encode_to_vec())
                .unwrap()
                .kind(),
            "modbustcp2tcp"
        );
    }

    #[test]
    fn same_host_and_serial_are_separate_services_per_kind() {
        let mut reg = ServiceRegistry::default();
        reg.record(addr("[fe80::1]:1"), c2m(1, 0), 0);
        reg.record(addr("[fe80::1]:2"), Heartbeat::ModbusTcp2Tcp(mt2t(1, 0)), 0);
        assert_eq!(reg.list().len(), 2);
    }

    #[test]
    fn serializes_with_kind_tag() {
        let mut reg = ServiceRegistry::default();
        reg.record(addr("[fe80::1]:61148"), c2m(7, 1), 0);
        let json = serde_json::to_value(&reg.list()[0]).unwrap();
        assert_eq!(json["sourceAddr"], "[fe80::1]:61148");
        assert_eq!(json["instanceId"], "7");
        assert_eq!(json["heartbeat"]["kind"], "can2modbus");
        assert_eq!(json["heartbeat"]["serialNumber"], 7);
    }
}
