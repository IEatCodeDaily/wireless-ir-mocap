//! Replay a Studio tracking .mcap through the live Estimator exactly as studio-server's
//! centroid loop does (paced trigger grouping, bodies on), and dump what the server would
//! publish: one JSON line per centroid packet ("c") and per closed pose group ("p").
//! usage: replay_dump <studio_dir> <file.mcap> <fps> <out.jsonl>
use mocap_io::irp1::{Irp1Marker, Irp1Packet};
use mocap_io::tracking::{Estimator, Observation, RigidBody, Rig};
use std::io::Write;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let studio = std::path::Path::new(&a[1]);
    let fps: f64 = a[3].parse().unwrap();
    let mut intr = serde_json::Map::new();
    for e in std::fs::read_dir(studio.join("calibrations")).unwrap().flatten() {
        let n = e.file_name().to_string_lossy().to_string();
        if !(n.starts_with("board-") && n.ends_with("-vga.json")) { continue; }
        let v: serde_json::Value = serde_json::from_slice(&std::fs::read(e.path()).unwrap()).unwrap();
        intr.insert(v["node_id"].to_string(), v["solution"].clone());
    }
    let ext: serde_json::Value = serde_json::from_slice(&std::fs::read(studio.join("extrinsic-frames/last-solution.json")).unwrap()).unwrap();
    let mut est = Estimator::new(Rig::from_json(&serde_json::Value::Object(intr), &ext).unwrap());
    let bodies: Vec<RigidBody> = serde_json::from_slice(&std::fs::read(studio.join("rigid_bodies.json")).unwrap()).unwrap();
    est.set_bodies(bodies);
    // set_tracking_selected(): paced grouping, knobs from tracking_start.json (min_cameras 2, gate 5 mm).
    est.slot_period_ps = (1e12 / fps) as u64;
    est.sync_window_s = 0.0;
    est.min_cameras = 2;
    est.cfg.two_ray_gate_mm = 5.0;

    let bytes = std::fs::read(&a[2]).unwrap();
    let mut pkts: Vec<serde_json::Value> = mcap::MessageStream::new(&bytes).unwrap().flatten()
        .filter_map(|m| serde_json::from_slice(&m.data).ok()).collect();
    pkts.sort_by_key(|p| p["host_time_ns"].as_u64());
    let t0 = pkts[0]["host_time_ns"].as_u64().unwrap() as f64 / 1e9;
    let mut out = std::io::BufWriter::new(std::fs::File::create(&a[4]).unwrap());
    let mut hub: Option<f64> = None;
    let (mut prev, mut groups, mut stray) = (std::collections::HashMap::<u8, (u32, u64, f64)>::new(), 0usize, 0usize);
    for p in &pkts {
        let host_s = p["host_time_ns"].as_u64().unwrap() as f64 / 1e9 - t0;
        let ms = p["markers"].as_array().unwrap();
        let pkt = Irp1Packet {
            version: 2, camera_id: p["camera_id"].as_u64().unwrap() as u8, flags: p["flags"].as_u64().unwrap() as u8,
            sequence: p["sequence"].as_u64().unwrap() as u32, capture_us: p["capture_us"].as_u64().unwrap(),
            frame_ready_us: 0, detection_us: 0, preprocess_us: 0, clock_rev: 0, clock_uncertainty_us: 0,
            boot_nonce: 0, row_period_ns: p["row_period_ns"].as_u64().unwrap() as u32,
            markers: ms.iter().map(|m| Irp1Marker { x_q16: (m["x"].as_f64().unwrap() * 16.0).round() as u16,
                y_q16: (m["y"].as_f64().unwrap() * 16.0).round() as u16, area: m["area"].as_u64().unwrap() as u16,
                peak: m["peak"].as_u64().unwrap() as u8, flags: m["flags"].as_u64().unwrap() as u8 }).collect(),
        };
        // detection_fps() in main.rs: frames between packets / capture dt, EMA 0.9.
        let fps_cam = match prev.get(&pkt.camera_id) {
            Some(&(s, c, f)) if pkt.sequence > s && pkt.capture_us > c && pkt.capture_us - c <= 2_000_000 => {
                let inst = (pkt.sequence - s) as f64 * 1e6 / (pkt.capture_us - c) as f64;
                if f <= 0.0 { inst } else { f * 0.9 + inst * 0.1 } }
            _ => 0.0,
        };
        prev.insert(pkt.camera_id, (pkt.sequence, pkt.capture_us, fps_cam));
        // estimator_input() in main.rs, verbatim logic.
        let slot_us = pkt.trigger_slot_us(est.slot_period_ps);
        let is_stray = slot_us.is_none();
        if is_stray { stray += 1; }
        let base_us = slot_us.unwrap_or(pkt.capture_us as f64);
        let capture_s = (pkt.flags & 0x01 != 0).then(|| {
            let capture = base_us / 1.0e6;
            let offset = *hub.get_or_insert(host_s - capture);
            if (capture + offset - host_s).abs() > 1.0 { hub = Some(host_s - capture); }
            capture + hub.unwrap_or(0.0)
        });
        let corrected = !pkt.markers.is_empty() && pkt.markers.iter().all(|m| m.flags & 0x02 != 0);
        let obs: Vec<Observation> = pkt.markers.iter().filter(|_| corrected && !is_stray).map(|m| Observation {
            camera_id: pkt.camera_id, pixel: (f64::from(m.x()), f64::from(m.y())),
            t_offset_s: if capture_s.is_some() { (pkt.marker_capture_us(m) - base_us) / 1.0e6 } else { 0.0 } }).collect();
        let m: Vec<[f64; 4]> = pkt.markers.iter().map(|m| [m.x() as f64, m.y() as f64, m.area as f64, m.peak as f64]).collect();
        writeln!(out, "{}", serde_json::json!({"k": "c", "t": host_s, "cam": pkt.camera_id, "seq": pkt.sequence, "fps": fps_cam, "m": m})).unwrap();
        let f = est.flushes();
        let tracks = est.ingest_from(pkt.camera_id, capture_s.unwrap_or(host_s), &obs);
        if est.flushes() != f && !tracks.is_empty() {
            groups += 1;
            writeln!(out, "{}", serde_json::json!({"k": "p", "t": host_s, "g": est.last_flush(), "tracks": tracks,
                "bodies": est.body_poses(), "qy": est.quorum_yield(), "late": est.late_observations()})).unwrap();
        }
    }
    eprintln!("packets {} pose groups {} stray {} quorum_yield {:?}", pkts.len(), groups, stray, est.quorum_yield());
}
