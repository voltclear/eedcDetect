//! Receives EEDC heartbeats over IPv4 broadcast.
//!
//! One background thread per [`HeartbeatEndpoint`]. Each thread binds a UDP
//! socket to `0.0.0.0:<port>`, decodes each datagram and records it in the
//! [`ServiceRegistry`].
//!
//! Bound to `0.0.0.0`, the socket receives heartbeats sent to the broadcast
//! address of any subnet this machine is on, including interfaces that come up
//! later. It joins no multicast group, so multicast copies are not received.

use std::io;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde::Serialize;
use socket2::{Domain, Protocol, Socket, Type};

use crate::service::{self, HeartbeatEndpoint, ServiceRegistry};

/// Largest datagram accepted.
const MAX_DATAGRAM: usize = 2048;

/// Listener health for one endpoint, shown in the UI.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListenerStatus {
    pub name: String,
    /// What is listened for, e.g. `broadcast:61148`.
    pub endpoint: String,
    pub listening: bool,
    /// Last socket error, if any.
    pub error: Option<String>,
    pub packets: u64,
    pub decode_errors: u64,
    /// Heartbeats of EEDC services eedcDetect doesn't show.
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
                endpoint: format!("broadcast:{}", ep.port),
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
    // BSD/macOS need SO_REUSEPORT to share a broadcast port; on Linux
    // SO_REUSEADDR is enough (and SO_REUSEPORT would load-balance unicast).
    #[cfg(all(unix, not(any(target_os = "linux", target_os = "android"))))]
    sock.set_reuse_port(true)?;
    // By default Linux also delivers groups joined by other programs.
    #[cfg(target_os = "linux")]
    sock.set_multicast_all_v4(false)?;
    let addr = SocketAddr::from((Ipv4Addr::UNSPECIFIED, port));
    sock.bind(&addr.into())?;
    Ok(sock.into())
}

/// Receive until a fatal socket error, which is returned.
fn receive_loop(
    ep: &HeartbeatEndpoint,
    idx: usize,
    sock: &UdpSocket,
    registry: &SharedRegistry,
    status: &SharedStatus,
) -> io::Error {
    set_status(status, idx, |s| {
        s.listening = true;
        s.error = None;
    });
    let mut buf = [0u8; MAX_DATAGRAM];

    loop {
        let (len, source) = match sock.recv_from(&mut buf) {
            Ok(r) => r,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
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
    use std::time::Instant;

    /// End to end over loopback: a socket bound like the listener receives a
    /// datagram, decodes it and records it. (Unicast, because loopback has no
    /// broadcast address on most systems.)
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

    /// A heartbeat sent to a subnet's broadcast address, as eedcLogger
    /// does. Needs a network interface with a broadcast address, so it is
    /// opt-in: `cargo test -- --ignored`.
    #[test]
    #[ignore = "needs a broadcast-capable network interface"]
    fn receives_real_broadcast() {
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

        let tx = UdpSocket::bind("0.0.0.0:0").unwrap();
        tx.set_broadcast(true).unwrap();
        let hb = EedcLoggerHeartbeat {
            service_name: "eedcLogger".into(),
            serial_number: 78,
            ..Default::default()
        };
        let broadcasts: Vec<Ipv4Addr> = if_addrs::get_if_addrs()
            .unwrap()
            .into_iter()
            .filter(|i| !i.is_loopback())
            .filter_map(|i| match i.addr {
                if_addrs::IfAddr::V4(v4) => v4.broadcast,
                if_addrs::IfAddr::V6(_) => None,
            })
            .collect();
        let deadline = Instant::now() + Duration::from_secs(5);
        while lock(&registry).list().is_empty() {
            assert!(
                Instant::now() < deadline,
                "no broadcast heartbeat via {broadcasts:?}; status: {:?}",
                lock(&status)
            );
            for b in &broadcasts {
                let _ = tx.send_to(&hb.encode_to_vec(), (*b, port));
            }
            thread::sleep(Duration::from_millis(100));
        }
    }

    /// Multicast is not received, even if another socket on this machine has
    /// joined the group.
    #[test]
    #[ignore = "needs a multicast-capable network interface"]
    fn ignores_multicast() {
        let group = Ipv4Addr::new(239, 255, 238, 220);
        let port = {
            let probe = UdpSocket::bind("0.0.0.0:0").unwrap();
            probe.local_addr().unwrap().port()
        };
        let sock = open_socket(port).unwrap();
        let member = open_socket(port).unwrap();
        member
            .join_multicast_v4(&group, &Ipv4Addr::UNSPECIFIED)
            .unwrap();
        for s in [&sock, &member] {
            s.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        }

        let tx = UdpSocket::bind("0.0.0.0:0").unwrap();
        tx.set_multicast_loop_v4(true).unwrap();
        tx.send_to(b"x", (group, port)).unwrap();

        let mut buf = [0u8; 8];
        assert!(member.recv_from(&mut buf).is_ok(), "multicast not working");
        assert!(sock.recv_from(&mut buf).is_err(), "multicast was received");
    }
}
