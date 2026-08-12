import numpy as np

from irtracking.association import (
    AssociationConfig,
    SpatiotemporalMarkerTracker,
    project_point,
)
from irtracking.params import ExtrinsicParams, IntrinsicParams


TEMPLATE = np.array(
    [
        [-240.0, -170.0, 0.0],
        [-80.0, -210.0, 0.0],
        [110.0, -180.0, 0.0],
        [250.0, -70.0, 0.0],
        [190.0, 130.0, 0.0],
        [30.0, 220.0, 0.0],
        [-150.0, 160.0, 0.0],
        [-270.0, 30.0, 0.0],
    ],
    dtype=np.float64,
)


def _look_at(center, target):
    forward = target - center
    forward /= np.linalg.norm(forward)
    right = np.cross(forward, np.array([0.0, 0.0, 1.0]))
    if np.linalg.norm(right) < 1e-8:
        right = np.cross(forward, np.array([0.0, 1.0, 0.0]))
    right /= np.linalg.norm(right)
    down = np.cross(forward, right)
    rotation = np.vstack((right, down, forward))
    return ExtrinsicParams(t=-rotation @ center, R=rotation)


def _cameras():
    intrinsic = IntrinsicParams(
        matrix=np.array([[850.0, 0.0, 320.0], [0.0, 850.0, 240.0], [0.0, 0.0, 1.0]]),
        distortion=np.zeros(5),
    )
    centers = [
        np.array([-1600.0, -1300.0, 1100.0]),
        np.array([1600.0, -1250.0, 1000.0]),
        np.array([1450.0, 1450.0, 1200.0]),
        np.array([-1500.0, 1350.0, 900.0]),
    ]
    return (
        {camera_id: intrinsic for camera_id in range(4)},
        {camera_id: _look_at(center, np.zeros(3)) for camera_id, center in enumerate(centers)},
    )


def _rotation_z(angle):
    cosine, sine = np.cos(angle), np.sin(angle)
    return np.array([[cosine, -sine, 0.0], [sine, cosine, 0.0], [0.0, 0.0, 1.0]])


def _detections(points_at_camera_time, intrinsics, extrinsics, rng, distractors=0):
    detections = {}
    for camera_id in intrinsics:
        points = np.asarray(
            [project_point(point, intrinsics[camera_id], extrinsics[camera_id]) for point in points_at_camera_time[camera_id]]
        )
        points += rng.normal(0.0, 0.15, points.shape)
        if distractors:
            noise = rng.uniform([15.0, 15.0], [625.0, 465.0], size=(distractors, 2))
            points = np.vstack((points, noise))
        detections[camera_id] = points[rng.permutation(len(points))]
    return detections


def _tracker():
    return SpatiotemporalMarkerTracker(
        AssociationConfig(
            confirmation_hits=1,
            maximum_reprojection_rmse_px=2.0,
            bootstrap_reprojection_gate_px=4.0,
            track_reprojection_gate_px=12.0,
            constellation_distance_tolerance=18.0,
        ),
        TEMPLATE,
    )


def test_known_constellation_keeps_ids_with_shuffled_detections_and_clutter():
    intrinsics, extrinsics = _cameras()
    tracker = _tracker()
    rng = np.random.default_rng(7)

    for frame in range(12):
        timestamp = frame * 0.05
        rotation = _rotation_z(0.012 * frame)
        translation = np.array([8.0 * frame, -3.0 * frame, 20.0 * np.sin(frame / 5.0)])
        expected = (rotation @ TEMPLATE.T).T + translation
        points_by_camera = {camera_id: expected for camera_id in intrinsics}
        detections = _detections(points_by_camera, intrinsics, extrinsics, rng, distractors=5)

        points, diagnostics = tracker.update(
            detections,
            intrinsics,
            extrinsics,
            {camera_id: timestamp for camera_id in intrinsics},
        )

        assert [point.track_id for point in points] == list(range(len(TEMPLATE)))
        reconstructed = np.asarray([[point.x, point.y, point.z] for point in points])
        assert np.max(np.linalg.norm(reconstructed - expected, axis=1)) < 10.0
        assert diagnostics.active_tracks == len(TEMPLATE)
        assert tracker.next_track_id == len(TEMPLATE)


def test_camera_timestamps_are_used_for_a_moving_constellation():
    intrinsics, extrinsics = _cameras()
    tracker = _tracker()
    rng = np.random.default_rng(19)
    camera_offsets = {0: -0.012, 1: -0.004, 2: 0.006, 3: 0.014}
    velocity = np.array([700.0, -220.0, 80.0])

    for frame in range(10):
        reference_timestamp = 1.0 + frame * 0.05
        camera_timestamps = {
            camera_id: reference_timestamp + offset
            for camera_id, offset in camera_offsets.items()
        }
        points_by_camera = {
            camera_id: TEMPLATE + velocity * camera_timestamps[camera_id]
            for camera_id in intrinsics
        }
        detections = _detections(points_by_camera, intrinsics, extrinsics, rng)
        points, _ = tracker.update(
            detections, intrinsics, extrinsics, camera_timestamps,
        )

    output_timestamp = max(camera_timestamps.values())
    expected = TEMPLATE + velocity * output_timestamp
    reconstructed = np.asarray([[point.x, point.y, point.z] for point in points])
    assert [point.track_id for point in points] == list(range(len(TEMPLATE)))
    assert np.max(np.linalg.norm(reconstructed - expected, axis=1)) < 18.0


def test_ambiguous_image_measurements_are_dropped_not_double_assigned():
    intrinsics, extrinsics = _cameras()
    tracker = _tracker()
    rng = np.random.default_rng(31)
    base = {camera_id: TEMPLATE for camera_id in intrinsics}
    detections = _detections(base, intrinsics, extrinsics, rng)
    tracker.update(detections, intrinsics, extrinsics, 0.0)

    detections = _detections(base, intrinsics, extrinsics, rng)
    predicted = project_point(TEMPLATE[0], intrinsics[0], extrinsics[0])
    detections[0] = np.vstack((detections[0], predicted + np.array([0.2, 0.0])))
    points, diagnostics = tracker.update(detections, intrinsics, extrinsics, 0.05)

    assert diagnostics.rejected_ambiguous_assignments >= 1
    assert [point.track_id for point in points] == list(range(len(TEMPLATE)))
    assert diagnostics.active_tracks == len(TEMPLATE)


def test_unknown_marker_groups_can_move_independently_without_global_rigidity():
    intrinsics, extrinsics = _cameras()
    tracker = SpatiotemporalMarkerTracker(
        AssociationConfig(
            confirmation_hits=1,
            maximum_reprojection_rmse_px=2.0,
            track_reprojection_gate_px=14.0,
        )
    )
    rng = np.random.default_rng(43)
    first_template = np.array([
        [-260.0, -190.0, -70.0],
        [-70.0, -220.0, 90.0],
        [130.0, -160.0, 10.0],
    ])
    second_template = np.array([
        [230.0, 120.0, 80.0],
        [20.0, 250.0, -40.0],
        [-190.0, 130.0, 30.0],
    ])
    initial_ids = None
    for frame in range(10):
        first_body = first_template + np.array([14.0 * frame, -2.0 * frame, 0.0])
        second_body = second_template + np.array([-11.0 * frame, 5.0 * frame, 4.0 * frame])
        scene = np.vstack((first_body, second_body))
        detections = _detections(
            {camera_id: scene for camera_id in intrinsics},
            intrinsics,
            extrinsics,
            rng,
        )
        points, diagnostics = tracker.update(detections, intrinsics, extrinsics, frame * 0.05)
        ids = tuple(point.track_id for point in points)
        initial_ids = ids if initial_ids is None else initial_ids
        assert ids == initial_ids
        assert diagnostics.active_tracks == len(scene)

    assert tracker.reference_track_distances == {}


def test_unknown_markers_coast_through_short_occlusion_and_reacquire_same_ids():
    intrinsics, extrinsics = _cameras()
    tracker = SpatiotemporalMarkerTracker(AssociationConfig(
        confirmation_hits=1,
        maximum_reprojection_rmse_px=2.0,
        maximum_coast_seconds=0.25,
    ))
    rng = np.random.default_rng(71)
    template = np.array([
        [-180.0, -120.0, -40.0],
        [10.0, -160.0, 70.0],
        [150.0, 80.0, 20.0],
    ])
    velocity = np.array([420.0, -90.0, 30.0])

    for frame in range(4):
        timestamp = frame / 60.0
        scene = template + velocity * timestamp
        detections = _detections(
            {camera_id: scene for camera_id in intrinsics},
            intrinsics, extrinsics, rng,
        )
        points, _ = tracker.update(detections, intrinsics, extrinsics, timestamp)

    ids_before = [point.track_id for point in points]
    last_observed = np.asarray([[point.x, point.y, point.z] for point in points])
    empty = {camera_id: np.empty((0, 2)) for camera_id in intrinsics}
    predicted, diagnostics = tracker.update(empty, intrinsics, extrinsics, 4 / 60.0)
    predicted_positions = np.asarray([[point.x, point.y, point.z] for point in predicted])

    assert [point.track_id for point in predicted] == ids_before
    assert all(not point.observed for point in predicted)
    assert diagnostics.predicted_tracks == len(template)
    assert np.mean(np.linalg.norm(predicted_positions - last_observed, axis=1)) > 1.0

    timestamp = 5 / 60.0
    scene = template + velocity * timestamp
    detections = _detections(
        {camera_id: scene for camera_id in intrinsics},
        intrinsics, extrinsics, rng,
    )
    reacquired, _ = tracker.update(detections, intrinsics, extrinsics, timestamp)
    assert [point.track_id for point in reacquired] == ids_before
    assert all(point.observed for point in reacquired)
