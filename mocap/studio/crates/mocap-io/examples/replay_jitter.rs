//! Offline replay: recorded centroids (.mcap) -> the live Estimator -> jitter + ID churn.
//! usage: cargo run --release --example replay_jitter -- <studio_dir> <file.mcap> [pixel_updates]
//! ponytail: point mode mirrors live default; body solving and late-packet reordering skipped.
use mocap_io::tracking::{Estimator, Observation, Rig};
use std::collections::{BTreeMap, HashMap};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let studio = std::path::Path::new(&a[1]);
    let mut intr = serde_json::Map::new();
    for e in std::fs::read_dir(studio.join("calibrations")).unwrap().flatten() {
        let n = e.file_name().to_string_lossy().to_string();
        if !(n.starts_with("board-") && n.ends_with("-vga.json")) { continue; }
        let v: serde_json::Value = serde_json::from_slice(&std::fs::read(e.path()).unwrap()).unwrap();
        intr.insert(v["node_id"].to_string(), v["solution"].clone());
    }
    let ext: serde_json::Value = serde_json::from_slice(&std::fs::read(studio.join("extrinsic-frames/last-solution.json")).unwrap()).unwrap();
    let mut est = Estimator::new(Rig::from_json(&serde_json::Value::Object(intr), &ext).unwrap());
    if let Ok(b) = std::fs::read(studio.join("tracking.json")) { est.cfg = serde_json::from_slice(&b).unwrap(); }
    est.cfg.pixel_updates = a.get(3).is_some_and(|s| s == "pixel");
    // Optional knob overrides as JSON, merged over the loaded config.
    if let Some(o) = a.get(4) {
        // No tracking.json in this studio, so defaults + overrides == what live would run.
        let pu = est.cfg.pixel_updates;
        est.cfg = serde_json::from_str(o).unwrap();
        est.cfg.pixel_updates = pu;
    }
    est.sync_window_s = 0.5 / 30.0;
    // Per update: camera subset -> jump (measured - predicted) and residual.
    type Dbg = std::sync::Arc<std::sync::Mutex<BTreeMap<String, Vec<(f64, f64)>>>>;
    let dbg: Dbg = Default::default();
    let d2 = dbg.clone();
    est.set_debug_sink(Box::new(move |rays, track| {
        let (Some(t), Some(res)) = (track, rays.max_residual_mm) else { return };
        if t.reset { return; }
        let mut cams: Vec<u8> = rays.rays.iter().map(|r| r.0).collect(); cams.sort(); cams.dedup();
        let key: String = cams.iter().map(|c| c.to_string()).collect();
        d2.lock().unwrap().entry(key).or_default().push((t.jump_mm, res));
    }));
    est.min_cameras = 2;

    let bytes = std::fs::read(&a[2]).unwrap();
    let mut pkts: Vec<serde_json::Value> = mcap::MessageStream::new(&bytes).unwrap().flatten()
        .filter_map(|m| serde_json::from_slice(&m.data).ok()).collect();
    pkts.sort_by_key(|p| p["host_time_ns"].as_u64());
    let mut hub: Option<f64> = None;
    let t_first = pkts.first().map(|p| p["host_time_ns"].as_u64().unwrap() as f64 / 1e9).unwrap_or(0.0);
    let (mut births, mut outputs) = (BTreeMap::<u64, (f64, f64)>::new(), 0usize);
    let mut per_id: HashMap<u64, Vec<[f64; 3]>> = HashMap::new();
    let mut raw_cams: BTreeMap<u64, usize> = BTreeMap::new();
    let mut last: HashMap<u64, ([f64; 3], &'static str, f64)> = HashMap::new();
    let (mut born_near, mut born_far, mut died_confirmed) = (0usize, 0usize, 0usize);
    let mut death_gap: Vec<f64> = Vec::new();
    // DUMP_CSV=<path>: every confirmed output as t,id,x,y,z (offline length checks).
    let mut dump = std::env::var("DUMP_CSV").ok().map(|f| std::io::BufWriter::new(std::fs::File::create(f).unwrap()));
    for p in &pkts {
        let host = p["host_time_ns"].as_u64().unwrap() as f64 / 1e9;
        let valid = p["flags"].as_u64().unwrap_or(0) & 1 != 0;
        let cap = p["capture_us"].as_u64().unwrap() as f64 / 1e6;
        let t = if valid { let o = *hub.get_or_insert(host - cap); cap + o } else { host };
        let row_ns = p["row_period_ns"].as_u64().unwrap_or(0) as f64;
        let ms = p["markers"].as_array().unwrap();
        let corrected = !ms.is_empty() && ms.iter().all(|m| m["flags"].as_u64().unwrap_or(0) & 2 != 0);
        let obs: Vec<Observation> = ms.iter().filter(|_| corrected).map(|m| {
            let (x, y) = (m["x"].as_f64().unwrap(), m["y"].as_f64().unwrap());
            Observation { camera_id: p["camera_id"].as_u64().unwrap() as u8, pixel: (x, y),
                t_offset_s: if valid { y * row_ns / 1e9 } else { 0.0 } }
        }).collect();
        *raw_cams.entry(ms.len() as u64).or_default() += 1;
        let out = est.ingest(t, &obs);
        if !out.is_empty() || !obs.is_empty() {
            let now: std::collections::HashSet<u64> = out.iter().map(|m| m.id).collect();
            for tm in &out {
                if !last.contains_key(&tm.id) {
                    let near = last.values().any(|(q, st, _)| *st != "tentative" &&
                        ((q[0]-tm.position[0]).powi(2)+(q[1]-tm.position[1]).powi(2)+(q[2]-tm.position[2]).powi(2)).sqrt() < 80.0);
                    if near { born_near += 1 } else { born_far += 1 }
                }
            }
            if !out.is_empty() {
                for (id, (_, st, seen)) in last.iter() { if !now.contains(id) && *st != "tentative" { died_confirmed += 1; death_gap.push(t - seen); } }
                last.retain(|id, _| now.contains(id));
            }
            for tm in &out { last.insert(tm.id, (tm.position, tm.state, t)); }
        }
        for tm in out {
            outputs += 1;
            births.entry(tm.id).or_insert((t, t)).1 = t;
            if tm.state == "confirmed" {
                if let Some(w) = dump.as_mut() { use std::io::Write; writeln!(w, "{:.4},{},{:.3},{:.3},{:.3}", t - t_first, tm.id, tm.position[0], tm.position[1], tm.position[2]).unwrap(); }
                let v = per_id.entry(tm.id).or_default();
                if let Some(q) = v.last() { let d = ((q[0]-tm.position[0]).powi(2)+(q[1]-tm.position[1]).powi(2)+(q[2]-tm.position[2]).powi(2)).sqrt();
                    if d > 1000.0 { println!("BLOWUP id {} t {:.2} step {:.0}mm hits {} vel {:?} obs {}", tm.id, t - t_first, d, tm.hits, tm.velocity.map(|x| x as i64), obs.len()); } }
                v.push(tm.position);
            }
        }
    }
    let t0 = pkts.first().map(|p| p["host_time_ns"].as_u64().unwrap() as f64 / 1e9).unwrap_or(0.0);
    let t1 = pkts.last().map(|p| p["host_time_ns"].as_u64().unwrap() as f64 / 1e9).unwrap_or(0.0);
    let dur = t1 - t0;
    let lives: Vec<f64> = births.values().map(|(b, e)| e - b).collect();
    let long = lives.iter().filter(|&&l| l > 1.0).count();
    println!("packets {} over {:.1}s, markers/packet histogram {:?}", pkts.len(), dur, raw_cams);
    println!("ids {} ({:.1}/s), lived>1s {}, median life {:.2}s, outputs {}", births.len(), births.len() as f64 / dur.max(1e-9), long,
        { let mut l = lives.clone(); l.sort_by(f64::total_cmp); l.get(l.len() / 2).copied().unwrap_or(0.0) }, outputs);
    // Jitter: frame-to-frame step of each confirmed track (static marker => pure noise).
    let mut steps: Vec<f64> = per_id.values().flat_map(|v| v.windows(2).map(|w| {
        ((w[1][0]-w[0][0]).powi(2) + (w[1][1]-w[0][1]).powi(2) + (w[1][2]-w[0][2]).powi(2)).sqrt() })).collect();
    steps.sort_by(f64::total_cmp);
    let q = |f: f64| steps.get(((steps.len() as f64 - 1.0) * f) as usize).copied().unwrap_or(f64::NAN);
    println!("confirmed step mm: n {} p50 {:.2} p90 {:.2} p99 {:.2} max {:.2}", steps.len(), q(0.5), q(0.9), q(0.99), q(1.0));
    // Jitter vs motion: second difference cancels constant velocity.
    let mut acc: Vec<f64> = per_id.values().flat_map(|v| v.windows(3).map(|w| {
        (0..3).map(|k| (w[2][k] - 2.0 * w[1][k] + w[0][k]).powi(2)).sum::<f64>().sqrt() })).collect();
    acc.sort_by(f64::total_cmp);
    let qa = |f: f64| acc.get(((acc.len() as f64 - 1.0) * f) as usize).copied().unwrap_or(f64::NAN);
    println!("2nd-diff mm (jitter): p50 {:.2} p90 {:.2} p99 {:.2}; steps>50mm {}", qa(0.5), qa(0.9), qa(0.99), steps.iter().filter(|&&x| x > 50.0).count());
    // Jitter while (nearly) still: real motion can't be told from noise otherwise.
    let mut still: Vec<f64> = per_id.values().flat_map(|v| v.windows(3).filter_map(|w| {
        let sp = (0..3).map(|k| (w[2][k] - w[0][k]).powi(2)).sum::<f64>().sqrt() * 15.0; // mm/s at 30 fps
        (sp < 100.0).then(|| (0..3).map(|k| (w[2][k] - 2.0 * w[1][k] + w[0][k]).powi(2)).sum::<f64>().sqrt()) })).collect();
    still.sort_by(f64::total_cmp);
    let qs = |f: f64| still.get(((still.len() as f64 - 1.0) * f) as usize).copied().unwrap_or(f64::NAN);
    println!("still jitter mm (n {}): p50 {:.3} p90 {:.3} p99 {:.3}", still.len(), qs(0.5), qs(0.9), qs(0.99));
    println!("births near a live track (<80mm, id renewal) {born_near}, births elsewhere {born_far}, confirmed deaths {died_confirmed}");
    death_gap.sort_by(f64::total_cmp);
    println!("learned pixel bias {:?}", est.pixel_bias().iter().map(|(c, b)| (c, (b.0 * 100.0).round() / 100.0, (b.1 * 100.0).round() / 100.0)).collect::<Vec<_>>());
    for (k, v) in dbg.lock().unwrap().iter() {
        let mut j: Vec<f64> = v.iter().map(|x| x.0).collect(); j.sort_by(f64::total_cmp);
        let mut rr: Vec<f64> = v.iter().map(|x| x.1).collect(); rr.sort_by(f64::total_cmp);
        let q = |x: &Vec<f64>, f: f64| x[((x.len() as f64 - 1.0) * f) as usize];
        if v.len() > 50 { println!("  cams {k:>5}: n {:>6} jump p50 {:>6.2} p90 {:>6.2} | ray residual p50 {:>5.2} p90 {:>5.2}", v.len(), q(&j, 0.5), q(&j, 0.9), q(&rr, 0.5), q(&rr, 0.9)); }
    }
    let mut ids: Vec<_> = per_id.iter().filter(|(_, v)| v.len() > 30).collect();
    ids.sort_by_key(|(_, v)| std::cmp::Reverse(v.len()));
    for (id, v) in ids.iter().take(6) {
        let n = v.len() as f64; let m = [0, 1, 2].map(|k| v.iter().map(|p| p[k]).sum::<f64>() / n);
        let sd = [0, 1, 2].map(|k| (v.iter().map(|p| (p[k] - m[k]).powi(2)).sum::<f64>() / n).sqrt());
        println!("  id {id}: n {} mean [{:.0} {:.0} {:.0}] sd mm [{:.2} {:.2} {:.2}]", v.len(), m[0], m[1], m[2], sd[0], sd[1], sd[2]);
    }
}
