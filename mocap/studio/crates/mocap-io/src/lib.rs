//! mocap-io: the I/O layer for the ESP32-S3 IR mocap system.
//!
//! Talks to the ftm_clocksync firmware nodes over:
//!   - USB-CDC / UART serial console  (control plane: `status`, `mode`, ...)
//!   - Wi-Fi TCP :8081                (control-plane mirror, same console protocol)
//!   - Wi-Fi TCP :8080                (data plane: raw grayscale fallback)
//!   - UDP :7777                      (telemetry: clock-sync health CSV rows)
//!
//! Sync (std::net + serialport), no Tauri dependency → fast to build + exercise
//! via the `io-probe` binary. The Tauri app wraps this (phase 4) and runs the
//! long-lived listeners on a tokio runtime via spawn_blocking.

pub mod arm;
#[cfg(feature = "calibration")]
pub mod calibration;
pub mod irp1;
pub mod net;
pub mod node;
pub mod recording;
pub mod registry;
pub mod scan;
pub mod serial;
pub mod tcp_stream;
pub mod telemetry;
pub mod tracking;

pub use net::NetworkSession;
pub use node::{
    discover_net, discover_net_subnet, discover_udp, discover_usb, merge, Connection, NodeState,
};
pub use registry::NodeRegistry;
pub use scan::scan_subnet_port;
pub use serial::{enumerate_node_ports, parse_status, SerialSession, StatusResponse};
