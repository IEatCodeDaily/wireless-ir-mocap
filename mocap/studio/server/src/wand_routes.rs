//! Live wand calibration routes. Both listen to the `centroids` pub-sub
//! events that tracking already publishes, so the IRP1 receive loop is untouched.
//! - POST /api/extrinsics/wand  {markers_mm, seconds, baseline_mm?} -> solve + save
//! - POST /api/extrinsics/zero  {markers_mm, seconds?}              -> re-base world
use std::collections::HashMap;

use axum::{extract::State, Json};
use serde::Deserialize;
use vision_calibration::core::{Mat3, Pt2, Vec3};

use crate::bundle_extrinsics::{self, Packet};
use crate::extrinsic::{self, ExtrinsicEntry, ExtrinsicSolution};
use crate::world_origin::{self, Pose};
use crate::{publish, ApiError, ApiResult, AppState};

#[derive(Deserialize)]
pub struct WandRequest {
    markers_mm: Vec<[f64; 3]>,
    #[serde(default)]
    seconds: Option<f64>,
    #[serde(default)]
    baseline_mm: Option<f64>,
}

fn studio_dir() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).parent().expect("studio dir").to_path_buf()
}

fn validate(markers: &[[f64; 3]]) -> Result<(), ApiError> {
    if markers.is_empty() || markers.len() > 16 || markers.iter().flatten().any(|v| !v.is_finite()) {
        return Err(ApiError("calibrator needs 1..16 finite XYZ points in millimetres".into()));
    }
    // Coincident points normalise a zero vector into NaN poses.
    if markers.iter().enumerate().any(|(i, a)| markers[..i].iter().any(|b| (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f64>() < 1.0)) {
        return Err(ApiError("calibrator points must be at least 1 mm apart".into()));
    }
    Ok(())
}

/// Collect `centroids` events for `seconds`, undistorting with saved intrinsics.
async fn collect(state: &AppState, seconds: f64, resolution: &str) -> Result<(Vec<Packet>, HashMap<u8, f64>), ApiError> {
    if !state.tracking_status.lock().running {
        return Err(ApiError("start tracking first: wand calibration records the live marker stream".into()));
    }
    let saved = extrinsic::load_saved_intrinsics_at_resolution(&studio_dir(), resolution).map_err(ApiError)?;
    let mut rx = state.events.subscribe();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs_f64(seconds.clamp(0.2, 120.0));
    let (mut packets, mut intr) = (Vec::new(), HashMap::new());
    while let Ok(received) = tokio::time::timeout_at(deadline, rx.recv()).await {
        // A lagged receiver skipped packets; keep recording instead of ending early.
        let message = match received {
            Ok(message) => message,
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
            Err(_) => break,
        };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&message) else { continue };
        if v["event"] != "centroids" { continue; }
        let p = &v["payload"];
        let (Some(camera), Some(capture_us)) = (p["camera_id"].as_u64(), p["capture_us"].as_u64()) else { continue };
        let camera = camera as u8;
        // ponytail: needs hub-synced capture stamps (flag bit 0); unsynced nodes are skipped.
        if p["flags"].as_u64().unwrap_or(0) & 1 == 0 { continue; }
        if !intr.contains_key(&camera) {
            match extrinsic::parse_intrinsics(&saved, camera) { Ok(k) => { intr.insert(camera, k); } Err(_) => continue }
        }
        let k = intr[&camera];
        let points = p["markers"].as_array().into_iter().flatten().filter_map(|m| {
            let px = Pt2::new(m["x"].as_f64()?, m["y"].as_f64()?);
            extrinsic::undistort_pixel(px, k).ok().map(|n| [n.x, n.y])
        }).collect();
        packets.push(Packet { camera, capture_us, points });
    }
    let focal = intr.iter().map(|(c, k)| (*c, 0.5 * (k.k[0][0] + k.k[1][1]))).collect();
    Ok((packets, focal))
}

fn save(solution: &ExtrinsicSolution, state: &AppState) -> Result<(), ApiError> {
    let dir = studio_dir().join("extrinsic-frames");
    std::fs::create_dir_all(&dir).map_err(|e| ApiError(format!("create {}: {e}", dir.display())))?;
    let path = dir.join("last-solution.json");
    let bytes = serde_json::to_vec_pretty(solution).map_err(|e| ApiError(e.to_string()))?;
    std::fs::write(&path, bytes).map_err(|e| ApiError(format!("write {}: {e}", path.display())))?;
    *state.estimator.lock() = None; // reload on next tracking start, same as the board solve
    Ok(())
}

fn entry(camera_id: u8, p: &Pose, reproj_error: f64) -> ExtrinsicEntry {
    ExtrinsicEntry {
        camera_id,
        r: (0..3).map(|i| (0..3).map(|j| p.r[(i, j)]).collect()).collect(),
        t: vec![p.t.x, p.t.y, p.t.z],
        reproj_error,
    }
}

pub async fn solve_wand(State(state): State<AppState>, Json(req): Json<WandRequest>) -> ApiResult<Json<serde_json::Value>> {
    validate(&req.markers_mm)?;
    let resolution = state.tracking_status.lock().resolution.clone();
    let seconds = req.seconds.unwrap_or(30.0);
    publish(&state, "calibration", serde_json::json!({ "phase": "wand-recording", "seconds": seconds, "message": "wave the calibrator through the whole volume" }));
    let (packets, focal) = collect(&state, seconds, &resolution).await?;
    let n_packets = packets.len();
    publish(&state, "calibration", serde_json::json!({ "phase": "wand-solving", "packets": n_packets, "message": "solving wand bundle" }));
    let markers = req.markers_mm.clone();
    let (solution, rms, notes, n_ticks) = tokio::task::spawn_blocking(move || {
        // 5 ms groups packets from one synchronized capture; 300 ticks keeps the solve ~tens of seconds.
        let ticks = bundle_extrinsics::ticks_from_packets(packets, &markers, 5_000, 300);
        if ticks.len() < 20 {
            return Err(format!("only {} usable synchronized ticks (need 20): every camera must see exactly {} blob(s) at once", ticks.len(), markers.len()));
        }
        let solved = bundle_extrinsics::solve_bundle(&markers, &ticks, &focal, 0, req.baseline_mm)?;
        let extrinsics: Vec<ExtrinsicEntry> = solved.cameras.iter().map(|(c, p, e)| entry(*c, p, *e)).collect();
        let n = extrinsics.len();
        Ok((ExtrinsicSolution { world: "wand".into(), n_images: n, extrinsics }, solved.rms_px, solved.notes, ticks.len()))
    }).await.map_err(|e| ApiError(format!("wand solver worker failed: {e}")))?.map_err(ApiError)?;
    save(&solution, &state)?;
    let body = serde_json::json!({ "solution": solution, "rms_px": rms, "ticks": n_ticks, "packets": n_packets, "notes": notes });
    publish(&state, "calibration", serde_json::json!({ "phase": "extrinsics-solved", "n_images": solution.n_images, "message": format!("wand solve complete · RMS {rms:.2} px") }));
    Ok(Json(body))
}

pub async fn zero_world(State(state): State<AppState>, Json(req): Json<WandRequest>) -> ApiResult<Json<serde_json::Value>> {
    validate(&req.markers_mm)?;
    let path = studio_dir().join("extrinsic-frames").join("last-solution.json");
    let current: ExtrinsicSolution = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok())
        .ok_or_else(|| ApiError("no extrinsic solution saved yet; calibrate extrinsics first".into()))?;
    let resolution = state.tracking_status.lock().resolution.clone();
    let (packets, _) = collect(&state, req.seconds.unwrap_or(1.0), &resolution).await?;
    let poses: HashMap<u8, Pose> = current.extrinsics.iter().map(|e| {
        let r = Mat3::from_fn(|i, j| e.r[i][j]);
        (e.camera_id, Pose { r, t: Vec3::new(e.t[0], e.t[1], e.t[2]) })
    }).collect();
    let ticks = bundle_extrinsics::ticks_from_packets(packets, &req.markers_mm, 5_000, 1_000);
    // Average each marker's triangulated position over the still capture.
    let mut sums = vec![(Vec3::zeros(), 0usize); req.markers_mm.len()];
    for tick in &ticks {
        for (m, sum) in sums.iter_mut().enumerate() {
            let rays: Vec<(Pose, [f64; 2])> = tick.iter().filter(|o| o.marker == m).filter_map(|o| poses.get(&o.camera).map(|p| (*p, o.xy))).collect();
            if let Some(x) = world_origin::triangulate(&rays) { sum.0 += x; sum.1 += 1; }
        }
    }
    if sums.iter().any(|(_, n)| *n == 0) {
        return Err(ApiError(format!("calibrator not seen: need every marker in 2+ cameras ({} usable ticks)", ticks.len())));
    }
    let seen: Vec<Vec3> = sums.iter().map(|(s, n)| s / *n as f64).collect();
    let body: Vec<Vec3> = req.markers_mm.iter().map(|p| Vec3::new(p[0], p[1], p[2]) / 1000.0).collect();
    // Current "up" = mean camera up (image -Y), which is what a hand-held rig usually shares.
    let up = poses.values().map(|p| p.r.transpose() * Vec3::new(0.0, -1.0, 0.0)).sum::<Vec3>().normalize();
    let (rot, trans, note) = world_origin::fit_frame(&body, &seen, up);
    let ids: Vec<u8> = current.extrinsics.iter().map(|e| e.camera_id).collect();
    let rebased = world_origin::rebase(&ids.iter().map(|c| poses[c]).collect::<Vec<_>>(), rot, trans);
    let extrinsics = current.extrinsics.iter().zip(&rebased).map(|(e, p)| entry(e.camera_id, p, e.reproj_error)).collect();
    let solution = ExtrinsicSolution { world: "calibrator".into(), n_images: current.n_images, extrinsics };
    save(&solution, &state)?;
    publish(&state, "calibration", serde_json::json!({ "phase": "world-zeroed", "message": "world origin set from calibrator" }));
    Ok(Json(serde_json::json!({ "solution": solution, "ticks": ticks.len(), "notes": note.into_iter().collect::<Vec<_>>() })))
}
