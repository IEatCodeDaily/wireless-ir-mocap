//! Read-only architecture audit probes. These expose current behavior; they
//! deliberately do not bless that behavior as an acceptance test.
use mocap_io::tracking::{CameraPose, Estimator, Intrinsics, Observation, Rig};

fn rig(count: usize) -> Rig {
    let centers = [[-100.0, 0.0, 0.0], [100.0, 0.0, 0.0], [0.0, 100.0, 0.0]];
    Rig { cameras: centers[..count].iter().enumerate().map(|(id, c)| (
        id as u8,
        Intrinsics { fx: 500.0, fy: 500.0, cx: 320.0, cy: 240.0 },
        CameraPose::from_rows([[1.0,0.0,0.0],[0.0,1.0,0.0],[0.0,0.0,1.0]], [-c[0],-c[1],-c[2]])
    )).collect() }
}
fn observation(id: u8, behind: bool) -> Observation {
    let offset = if behind { -50.0 } else { 50.0 };
    Observation { camera_id: id, pixel: (320.0 + if id==0 {offset} else {-offset}, 240.0), t_offset_s: 0.0 }
}
fn pair(delay: f64, behind: bool) -> serde_json::Value {
    let mut e = Estimator::new(rig(2));
    let _ = e.ingest(1.0, &[observation(0,behind)]);
    let result = e.ingest(1.0+delay, &[observation(1,behind)]);
    serde_json::json!({"arrival_separation_s": delay, "output": result})
}
fn main() {
    let mut e = Estimator::new(rig(3));
    let mut emitted = 0;
    for i in 0..200 {
        let t = 1.0 + f64::from(i)*0.02;
        emitted += e.ingest(t, &[observation(0,false)]).len();
        emitted += e.ingest(t+0.001, &[observation(1,false)]).len();
    }
    println!("{}", serde_json::to_string_pretty(&serde_json::json!({
        "scope": "synthetic public-API probes of current Estimator, no hardware or code changes",
        "simultaneous_control": pair(0.001,false),
        "half_second_stale_pair": pair(0.5,false),
        "behind_camera_pair": pair(0.001,true),
        "one_of_three_cameras_missing": {"input_packets":400,"seconds":4,"emitted":emitted}
    })).unwrap());
}
