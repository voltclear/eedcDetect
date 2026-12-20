//! Receives EEDC heartbeats over IPv4 multicast.
//!
//! One background thread per [`HeartbeatEndpoint`]. Each thread binds a UDP
//! socket to `0.0.0.0:<port>`, joins the multicast group on every interface
//! with an IPv4 address (re-checking periodically so newly plugged
//! interfaces and new DHCP addresses are picked up), decodes each datagram
//! and records it in the [`ServiceRegistry`].

use std::collections::BTreeMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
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
    /// `group:port`, e.g. `239.255.238.220:61148`.
    pub endpoint: String,
    pub listening: bool,
    /// Last socket error, if any.
    pub error: Option<String>,
    /// Interfaces the group has been joined on, e.g. `eth0 (#2, 192.168.1.5)`.
    pub interfaces: Vec<String>,
    pub packets: u64,
    pub decode_errors: u64,
    /// Heartbeats of EEDC services eedcDetect doesn't show (e.g. can2modbus).
    pub ignored: u64,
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
                endpoint: SocketAddrV4::new(ep.group, ep.port).to_string(),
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
                s.error = Some(format!("bind port {}: {e}", ep.port));
            }),
        }
        thread::sleep(Duration::from_secs(5));
    }
}

/// Bind `0.0.0.0:port` with address reuse so other listeners can share
/// the port.
pub(crate) fn open_socket(port: u16) -> io::Result<UdpSocket> {
    let sock = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    sock.set_reuse_address(true)?;
    // BSD/macOS need SO_REUSEPORT to share a multicast port; on Linux
    // SO_REUSEADDR is enough (and SO_REUSEPORT would load-balance unicast).
    #[cfg(all(unix, not(any(target_os = "linux", target_os = "android"))))]
    sock.set_reuse_port(true)?;
    let addr = SocketAddr::from((Ipv4Addr::UNSPECIFIED, port));
    sock.bind(&addr.into())?;
    let sock: UdpSocket = sock.into();
    sock.set_read_timeout(Some(READ_TIMEOUT))?;
    Ok(sock)
}

/// A non-loopback interface with an IPv4 address.
struct Interface {
    index: u32,
    name: String,
    ipv4: Ipv4Addr,
}

/// Non-loopback interfaces with an IPv4 address (the first one, if several).
/// An interface carrying any loopback address is skipped whole (WSL puts
/// e.g. 10.255.255.254 on `lo`).
fn interfaces() -> Vec<Interface> {
    let mut by_index: BTreeMap<u32, (String, Vec<IpAddr>)> = BTreeMap::new();
    if let Ok(ifaces) = if_addrs::get_if_addrs() {
        for iface in ifaces {
            if let Some(index) = iface.index {
                by_index
                    .entry(index)
                    .or_insert_with(|| (iface.name.clone(), Vec::new()))
                    .1
                    .push(iface.ip());
            }
        }
    }
    by_index
        .into_iter()
        .filter(|(_, (_, ips))| !ips.iter().any(IpAddr::is_loopback))
        .filter_map(|(index, (name, ips))| {
            let ipv4 = ips.iter().find_map(|ip| match ip {
                IpAddr::V4(v4) => Some(*v4),
                IpAddr::V6(_) => None,
            })?;
            Some(Interface { index, name, ipv4 })
        })
        .collect()
}

/// Join `group` on every interface not joined yet or whose address changed.
/// `joined` maps interface index to `(address joined with, label)`.
/// Returns the labels.
fn join_new_interfaces(
    sock: &UdpSocket,
    group: &Ipv4Addr,
    joined: &mut BTreeMap<u32, (Ipv4Addr, String)>,
) -> Vec<String> {
    for iface in interfaces() {
        if joined.get(&iface.index).map(|(ip, _)| *ip) == Some(iface.ipv4) {
            continue;
        }
        let label = format!("{} (#{}, {})", iface.name, iface.index, iface.ipv4);
        match sock.join_multicast_v4(group, &iface.ipv4) {
            // AddrInUse: already a member through the interface's earlier address.
            Ok(()) => {
                joined.insert(iface.index, (iface.ipv4, label));
            }
            Err(e) if e.kind() == io::ErrorKind::AddrInUse => {
                joined.insert(iface.index, (iface.ipv4, label));
            }
            Err(e) => eprintln!(
                "eedcDetect: join {group} on {} (#{}): {e}",
                iface.name, iface.index
            ),
        }
    }
    // Fall back to the OS default interface if no specific one worked.
    if joined.is_empty()
        && sock
            .join_multicast_v4(group, &Ipv4Addr::UNSPECIFIED)
            .is_ok()
    {
        joined.insert(0, (Ipv4Addr::UNSPECIFIED, "default".into()));
    }
    joined.values().map(|(_, label)| label.clone()).collect()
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
            Ok(Some(hb)) => {
                lock(registry).record(source, hb, service::now_ms());
                set_status(status, idx, |s| s.packets += 1);
            }
            Ok(None) => set_status(status, idx, |s| {
                s.packets += 1;
                s.ignored += 1;
            }),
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
    use crate::service::{ENDPOINTS, EedcLoggerHeartbeat};
    use prost::Message;

    /// End to end over loopback: a socket bound like the listener receives a
    /// datagram, decodes it and records it. (Unicast, because loopback has no
    /// multicast on most systems.)
    #[test]
    fn receives_and_records_heartbeat() {
        let port = {
            let probe = UdpSocket::bind("127.0.0.1:0").unwrap();
            probe.local_addr().unwrap().port()
        };
        let ep: &'static HeartbeatEndpoint = Box::leak(Box::new(HeartbeatEndpoint {
            port,
            ..ENDPOINTS[0]
        }));
        let registry: SharedRegistry = Default::default();
        let status: SharedStatus = Default::default();
        spawn_all(std::slice::from_ref(ep), registry.clone(), status.clone());

        let hb = EedcLoggerHeartbeat {
            service_name: "eedcLogger".into(),
            sequence_number: 1,
            ip_address: "127.0.0.1".into(),
            serial: "EL-5".into(),
            ..Default::default()
        };
        let tx = UdpSocket::bind("127.0.0.1:0").unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while lock(&registry).list().is_empty() {
            assert!(Instant::now() < deadline, "no heartbeat recorded");
            tx.send_to(&hb.encode_to_vec(), ("127.0.0.1", port))
                .unwrap();
            thread::sleep(Duration::from_millis(50));
        }
        let services = lock(&registry).list();
        assert_eq!(services[0].instance_id, "EL-5");
        assert_eq!(
            services[0].web_ui_url.as_deref(),
            Some("http://127.0.0.1:8000/")
        );
        assert!(lock(&status)[0].packets >= 1);
    }

    /// Real multicast through the network stack: join the group on
    /// actual interfaces and send to it with loopback enabled, out of every
    /// interface like the services do. Needs a multicast-capable interface,
    /// so it is opt-in: `cargo test -- --ignored`.
    #[test]
    #[ignore = "needs a multicast-capable network interface"]
    fn receives_real_multicast() {
        let port = {
            let probe = UdpSocket::bind("0.0.0.0:0").unwrap();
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

        let tx = UdpSocket::bind("0.0.0.0:0").unwrap();
        tx.set_multicast_loop_v4(true).unwrap();
        let hb = EedcLoggerHeartbeat {
            service_name: "eedcLogger".into(),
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
            for iface in interfaces() {
                socket2::SockRef::from(&tx)
                    .set_multicast_if_v4(&iface.ipv4)
                    .unwrap();
                let _ = tx.send_to(&hb.encode_to_vec(), (ep.group, port));
            }
            thread::sleep(Duration::from_millis(100));
        }
        println!("status: {:?}", lock(&status));
        println!("services: {:?}", lock(&registry).list());
    }
}
