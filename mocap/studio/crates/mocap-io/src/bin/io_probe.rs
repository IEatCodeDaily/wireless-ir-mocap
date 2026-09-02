//! io-probe: one-shot CLI that exercises the full mocap-io I/O layer against
//! live nodes — USB-CDC + Wi-Fi discovery, status parse, frame grab, telemetry.
//!
//! Run: `cargo run -p mocap-io --bin io-probe -- --frame 192.168.137.56`

use std::time::Duration;

use clap::Parser;

use mocap_io::tcp_stream;
use mocap_io::telemetry;
use mocap_io::{
    discover_net, discover_net_subnet, discover_usb, enumerate_node_ports, merge, NodeState,
};

#[derive(Parser)]
#[command(
    name = "io-probe",
    about = "Probe ESP32-S3 mocap nodes via USB-CDC + Wi-Fi"
)]
struct Args {
    /// Wi-Fi node IPs to probe on TCP:8081 (comma-separated).
    #[arg(
        long,
        value_delimiter = ',',
        default_value = "192.168.137.21,192.168.137.56,192.168.137.251"
    )]
    nodes: Vec<String>,
    /// Discover Wi-Fi nodes across 192.168.137.0/24 using Studio's live scan.
    #[arg(long)]
    subnet: bool,
    /// Pull one camera frame from this node's TCP:8080 stream.
    #[arg(long)]
    frame: Option<String>,
    /// Seconds to listen for UDP telemetry (0 = skip).
    #[arg(long, default_value_t = 3)]
    telemetry: u64,
}

fn main() -> anyhow::Result<()> {
    let args = Args::parse();

    println!("== USB port inventory ==");
    for port in enumerate_node_ports() {
        println!(
            "  {} {:04x}:{:04x} serial={:?} product={:?}",
            port.name, port.vid, port.pid, port.serial, port.product
        );
    }

    println!("== USB-CDC / UART nodes ==");
    let usb = discover_usb();
    print_nodes(&usb);

    println!("\n== Wi-Fi TCP:8081 nodes ==");
    let net = if args.subnet {
        discover_net_subnet("192.168.137")
    } else {
        discover_net(&args.nodes)
    };
    print_nodes(&net);

    println!("\n== merged (by node_id) ==");
    let merged = merge(usb, net);
    print_nodes(&merged);

    if let Some(ip) = &args.frame {
        println!("\n== grab one frame from {}:8080 ==", ip);
        match tcp_stream::grab_one_frame(ip) {
            Ok(f) => println!(
                "  OK: {}x{} {}, {} bytes (tick={} cap={})",
                f.width,
                f.height,
                if f.is_gray { "GRAY8" } else { "JPEG" },
                f.data.len(),
                f.tick_us,
                f.cap_us
            ),
            Err(e) => println!("  FAIL: {}", e),
        }
    }

    if args.telemetry > 0 {
        println!("\n== UDP telemetry on :7777 for {}s ==", args.telemetry);
        let rows = telemetry::listen_for(Duration::from_secs(args.telemetry));
        if rows.is_empty() {
            println!("  (no rows — port in use, or nodes send to a non-PC dest)");
        }
        for r in rows.iter().take(10) {
            println!("  {}", r.raw);
        }
        if rows.len() > 10 {
            println!("  ... ({} total)", rows.len());
        }
    }
    Ok(())
}

fn print_nodes(nodes: &[NodeState]) {
    if nodes.is_empty() {
        println!("  (none)");
        return;
    }
    for n in nodes {
        println!(
            "  {:>16}  role={:<9} id={:?}  ip={:?}  conn={:?}",
            n.key, n.role, n.node_id, n.ip, n.connection
        );
        if let Some(st) = &n.status {
            if st.model_valid {
                println!(
                    "         model: valid drift={:?} ppm resid_std={:?} ns resid_max={:?} ns r2={:?} rtt={:?} ns",
                    st.drift_ppm, st.resid_ns_std, st.resid_ns_max, st.r2, st.rtt_med_ns
                );
            } else {
                println!("         model: not valid");
            }
        }
    }
}
