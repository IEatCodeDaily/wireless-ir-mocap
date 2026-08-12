import numpy as np

from irtracking.anonymous_benchmark import (
    SCENARIOS,
    TRUTH_COUNT,
    Snapshot,
    TrackSnapshot,
    TrackerRun,
    evaluate_tracker_run,
    generate_anonymous_events,
    run_async_tracker,
    run_frame_tracker,
    truth_positions,
)
from irtracking.multirate_fusion import make_cameras


def _scenario(key):
    return next(item for item in SCENARIOS if item.key == key)


def test_truth_contains_three_independently_moving_rigid_constellations():
    first = truth_positions(0.2)
    second = truth_positions(1.7)
    assert first.shape == (TRUTH_COUNT, 3)
    for start in (0, 4, 8):
        first_distances = np.linalg.norm(first[start:start + 4, None] - first[None, start:start + 4], axis=2)
        second_distances = np.linalg.norm(second[start:start + 4, None] - second[None, start:start + 4], axis=2)
        assert np.max(np.abs(first_distances - second_distances)) < 1e-9
    assert not np.allclose(first[:4].mean(axis=0), second[:4].mean(axis=0))


def test_combined_generator_contains_every_required_adversity():
    cameras = make_cameras(("480p",) * 4)
    events, diagnostics = generate_anonymous_events(
        cameras, _scenario("combined_adversarial"), 5.0, seed=91,
    )
    assert events
    assert diagnostics["clutter_candidates"] > 0
    assert diagnostics["merged_blobs"] > 0
    assert diagnostics["partial_occlusion_detections"] > 0
    assert diagnostics["coherent_reflections"] > 0
    assert diagnostics["near_reflections"] > 0
    assert diagnostics["complete_occlusion_episodes"] == 8


def test_event_driven_tracker_keeps_clean_crossing_identities():
    cameras = make_cameras(("480p",) * 4)
    scenario = _scenario("clean_crossing")
    events, _ = generate_anonymous_events(cameras, scenario, 1.6, seed=17)
    run = run_async_tracker(events, cameras)
    metrics = evaluate_tracker_run(run, scenario, cameras, 1.6, evaluation_hz=80, warmup_s=0.55)
    assert metrics["precision"] > 0.995
    assert metrics["recall_all"] > 0.98
    assert metrics["id_switches"] == 0
    assert metrics["fragmentations"] == 0


def test_frame_grouped_baseline_is_bounded_by_anchor_camera_rate():
    cameras = make_cameras(("480p",) * 4)
    scenario = _scenario("clean_crossing")
    events, _ = generate_anonymous_events(cameras, scenario, 1.3, seed=27)
    run = run_frame_tracker(events, cameras, "frame_consensus_hungarian")
    assert 25.0 <= len(run.snapshots) / 1.3 <= 32.0


def test_identity_evaluator_counts_deliberate_two_marker_swap():
    cameras = make_cameras(("480p",) * 4)
    scenario = _scenario("clean_crossing")
    snapshots = []
    for timestamp in np.arange(0.8, 1.4, 0.02):
        points = truth_positions(timestamp)
        tracks = []
        for truth_id, position in enumerate(points):
            if timestamp < 1.1:
                track_id = truth_id
            elif truth_id == 0:
                track_id = 1
            elif truth_id == 1:
                track_id = 0
            else:
                track_id = truth_id
            tracks.append(TrackSnapshot(track_id, position, np.zeros(3), timestamp))
        snapshots.append(Snapshot(timestamp, tuple(tracks)))
    run = TrackerRun("synthetic_swap", snapshots, [], [], [])
    metrics = evaluate_tracker_run(run, scenario, cameras, 1.4, evaluation_hz=50, warmup_s=0.8)
    assert metrics["precision"] == 1.0
    assert metrics["recall_all"] == 1.0
    assert metrics["id_switches"] == 2
