//! Receives EEDC heartbeats over IPv6 link-local multicast.
//!
//! One background thread per [`HeartbeatEndpoint`]. Each thread binds a UDP
//! socket to `[::]:<port>`, joins the multicast group on every IPv6-capable
//! interface (re-checking periodically so newly plugged interfaces are
//! picked up), decodes each datagram and records it in the [`ServiceRegistry`].

use std::collections::BTreeMap;
use std::io;
use std::net::{Ipv6Addr, SocketAddr, SocketAddrV6, UdpSocket};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde::Serialize;
use socket2::{Domain, Protocol, Socket, Type};

use crate::service::{self, HeartbeatEndpoint, ServiceRegistry};

/// How often to look for new network interfaces to join the group on.
const REJOIN_INTERVAL: Duration = Duration::from_secs(10);
/// Socket read timeout, so the loop wakes up to re-check interfaces.
const READ_TIMEOUT: Duration = Duration::from_secs(1);
/// Largest datagram accepted.
const MAX_DATAGRAM: usize = 2048;

/// Listener health for one endpoint, shown in the UI.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListenerStatus {
    pub name: String,
    /// `[group]:port`.
    pub endpoint: String,
    pub listening: bool,
    /// Last socket error, if any.
    pub error: Option<String>,
    /// Interfaces the group has been joined on, e.g. `eth0 (#2)`.
    pub interfaces: Vec<String>,
    pub packets: u64,
    pub decode_errors: u64,
}

pub type SharedRegistry = Arc<Mutex<ServiceRegistry>>;
pub type SharedStatus = Arc<Mutex<Vec<ListenerStatus>>>;

/// Start one listener thread per endpoint. Returns immediately.
pub fn spawn_all(
    endpoints: &'static [HeartbeatEndpoint],
    registry: SharedRegistry,
    status: SharedStatus,
) {
    {
        let mut st = lock(&status);
        *st = endpoints
            .iter()
            .map(|ep| ListenerStatus {
                name: ep.name.to_owned(),
                endpoint: SocketAddrV6::new(ep.group, ep.port, 0, 0).to_string(),
                ..Default::default()
            })
            .collect();
    }
    for (idx, ep) in endpoints.iter().enumerate() {
        let registry = registry.clone();
        let status = status.clone();
        thread::Builder::new()
            .name(format!("heartbeat-{}", ep.name))
            .spawn(move || run(ep, idx, &registry, &status))
            .expect("spawn heartbeat listener thread");
    }
}

/// Listener loop for one endpoint. Retries socket setup forever.
fn run(ep: &HeartbeatEndpoint, idx: usize, registry: &SharedRegistry, status: &SharedStatus) {
    loop {
        match open_socket(ep.port) {
            Ok(sock) => {
                let err = receive_loop(ep, idx, &sock, registry, status);
                set_status(status, idx, |s| {
                    s.listening = false;
                    s.error = Some(err.to_string());
                });
            }
            Err(e) => set_status(status, idx, |s| {
                s.listening = false;
                s.error = Some(format!("bind [::]:{}: {e}", ep.port));
            }),
        }
        thread::sleep(Duration::from_secs(5));
    }
}

/// Bind `[::]:port` with address reuse so other listeners (e.g.
/// `can2modbus --listen`) can share the port.
pub(crate) fn open_socket(port: u16) -> io::Result<UdpSocket> {
    let sock = Socket::new(Domain::IPV6, Type::DGRAM, Some(Protocol::UDP))?;
    sock.set_only_v6(true)?;
    sock.set_reuse_address(true)?;
    // BSD/macOS need SO_REUSEPORT to share a multicast port; on Linux
    // SO_REUSEADDR is enough (and SO_REUSEPORT would load-balance unicast).
    #[cfg(all(unix, not(any(target_os = "linux", target_os = "android"))))]
    sock.set_reuse_port(true)?;
    let addr = SocketAddr::V6(SocketAddrV6::new(Ipv6Addr::UNSPECIFIED, port, 0, 0));
    sock.bind(&addr.into())?;
    let sock: UdpSocket = sock.into();
    sock.set_read_timeout(Some(READ_TIMEOUT))?;
    Ok(sock)
}

/// IPv6-capable, non-loopback interfaces as `index -> name`.
fn ipv6_interfaces() -> BTreeMap<u32, String> {
    let mut out = BTreeMap::new();
    if let Ok(ifaces) = if_addrs::get_if_addrs() {
        for iface in ifaces {
            if iface.is_loopback() || !matches!(iface.addr, if_addrs::IfAddr::V6(_)) {
                continue;
            }
            if let Some(index) = iface.index {
                out.entry(index).or_insert(iface.name);
            }
        }
    }
    out
}

/// Join `group` on every interface not joined yet. Returns joined names.
fn join_new_interfaces(
    sock: &UdpSocket,
    group: &Ipv6Addr,
    joined: &mut BTreeMap<u32, String>,
) -> Vec<String> {
    for (index, name) in ipv6_interfaces() {
        if joined.contains_key(&index) {
            continue;
        }
        match sock.join_multicast_v6(group, index) {
            Ok(()) => {
                joined.insert(index, name);
            }
            Err(e) => eprintln!("eedcDetect: join {group} on {name} (#{index}): {e}"),
        }
    }
    // Fall back to the OS default interface if no specific one worked.
    if joined.is_empty() && sock.join_multicast_v6(group, 0).is_ok() {
        joined.insert(0, "default".into());
    }
    joined.iter().map(|(i, n)| format!("{n} (#{i})")).collect()
}

/// Receive until a fatal socket error, which is returned.
fn receive_loop(
    ep: &HeartbeatEndpoint,
    idx: usize,
    sock: &UdpSocket,
    registry: &SharedRegistry,
    status: &SharedStatus,
) -> io::Error {
    let mut joined = BTreeMap::new();
    let mut next_join = Instant::now();
    let mut buf = [0u8; MAX_DATAGRAM];

    loop {
        if Instant::now() >= next_join {
            let names = join_new_interfaces(sock, &ep.group, &mut joined);
            set_status(status, idx, |s| {
                s.listening = true;
                s.error = if names.is_empty() {
                    Some(format!("could not join {} on any interface", ep.group))
                } else {
                    None
                };
                s.interfaces = names;
            });
            next_join = Instant::now() + REJOIN_INTERVAL;
        }

        let (len, source) = match sock.recv_from(&mut buf) {
            Ok(r) => r,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                ) =>
            {
                continue;
            }
            Err(e) => return e,
        };

        match (ep.decode)(&buf[..len]) {
            Ok(hb) => {
                lock(registry).record(source, hb, service::now_ms());
                set_status(status, idx, |s| s.packets += 1);
            }
            Err(_) => set_status(status, idx, |s| s.decode_errors += 1),
        }
    }
}

fn set_status(status: &SharedStatus, idx: usize, f: impl FnOnce(&mut ListenerStatus)) {
    if let Some(s) = lock(status).get_mut(idx) {
        f(s);
    }
}

/// Lock, recovering from a poisoned mutex (a panicked holder can't leave
/// these structures in an invalid state).
pub fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::{Can2ModbusHeartbeat, ENDPOINTS};
    use prost::Message;

    /// End to end over loopback: a socket bound like the listener receives a
    /// datagram, decodes it and records it. (Unicast, because loopback has no
    /// multicast on most systems.)
    #[test]
    fn receives_and_records_heartbeat() {
        let port = {
            let probe = UdpSocket::bind("[::1]:0").unwrap();
            probe.local_addr().unwrap().port()
        };
        let ep: &'static HeartbeatEndpoint = Box::leak(Box::new(HeartbeatEndpoint {
            port,
            ..ENDPOINTS[0]
        }));
        let registry: SharedRegistry = Default::default();
        let status: SharedStatus = Default::default();
        spawn_all(std::slice::from_ref(ep), registry.clone(), status.clone());

        let hb = Can2ModbusHeartbeat {
            service_name: "can2modbus".into(),
            serial_number: 5,
            sequence_number: 1,
            dbc_filename: "SimpBMS.dbc".into(),
            ..Default::default()
        };
        let tx = UdpSocket::bind("[::1]:0").unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while lock(&registry).list().is_empty() {
            assert!(Instant::now() < deadline, "no heartbeat recorded");
            tx.send_to(&hb.encode_to_vec(), ("::1", port)).unwrap();
            thread::sleep(Duration::from_millis(50));
        }
        let services = lock(&registry).list();
        assert_eq!(services[0].instance_id, "5");
        assert!(lock(&status)[0].packets >= 1);
    }

    /// Real multicast through the network stack: join the group on actual
    /// interfaces and send to it with loopback enabled. Needs a
    /// multicast-capable IPv6 interface, so it is opt-in:
    /// `cargo test -- --ignored`.
    #[test]
    #[ignore = "needs a multicast-capable IPv6 interface"]
    fn receives_real_multicast() {
        let port = {
            let probe = UdpSocket::bind("[::]:0").unwrap();
            probe.local_addr().unwrap().port()
        };
        let ep: &'static HeartbeatEndpoint = Box::leak(Box::new(HeartbeatEndpoint {
            port,
            ..ENDPOINTS[0]
        }));
        let registry: SharedRegistry = Default::default();
        let status: SharedStatus = Default::default();
        spawn_all(std::slice::from_ref(ep), registry.clone(), status.clone());
        thread::sleep(Duration::from_millis(300));

        let ifaces = ipv6_interfaces();
        let tx = UdpSocket::bind("[::]:0").unwrap();
        tx.set_multicast_loop_v6(true).unwrap();
        let hb = Can2ModbusHeartbeat {
            serial_number: 77,
            ..Default::default()
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        while lock(&registry).list().is_empty() {
            assert!(
                Instant::now() < deadline,
                "no multicast heartbeat; status: {:?}",
                lock(&status)
            );
            for index in ifaces.keys() {
                socket2::SockRef::from(&tx)
                    .set_multicast_if_v6(*index)
                    .unwrap();
                let _ = tx.send_to(&hb.encode_to_vec(), (ep.group, port));
            }
            thread::sleep(Duration::from_millis(100));
        }
        println!("status: {:?}", lock(&status));
        println!("services: {:?}", lock(&registry).list());
    }
}
