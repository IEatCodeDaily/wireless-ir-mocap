//! Parallel Wi-Fi subnet scan: find hosts with a TCP port open (e.g. :8081 the
//! cmd_server). Used by the NodeRegistry to discover nodes on the local net.

use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

/// Probe `<base>.1..<base>.254:<port>` in parallel; return IPs that accept the
/// connection within `timeout_ms`. `base` is the first three octets, e.g.
/// `"192.168.137"`.
pub fn scan_subnet_port(base: &str, port: u16, timeout_ms: u64) -> Vec<String> {
    let timeout = Duration::from_millis(timeout_ms);
    let targets: Vec<String> = (1..255u8).map(|i| format!("{base}.{i}")).collect();
    let found: Mutex<Vec<String>> = Mutex::new(Vec::new());
    thread::scope(|s| {
        // Spread the 254 targets across several threads so the scan finishes in
        // ~1-2 s instead of ~50 s.
        for chunk in targets.chunks(8) {
            let found = &found;
            s.spawn(move || {
                for ip in chunk {
                    let addr = format!("{ip}:{port}");
                    if let Ok(mut addrs) = addr.to_socket_addrs() {
                        if let Some(sa) = addrs.next() {
                            if TcpStream::connect_timeout(&sa, timeout).is_ok() {
                                found.lock().unwrap().push(ip.clone());
                            }
                        }
                    }
                }
            });
        }
    });
    let mut v = found.into_inner().unwrap();
    v.sort();
    v
}
