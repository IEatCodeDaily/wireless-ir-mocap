import numpy as np

from irtracking.algorithm_benchmark import TimedObservation, triangulate_dlt
from irtracking.multirate_fusion import make_cameras, project


def test_noise_free_dlt_recovers_world_point():
    cameras = make_cameras(("720p",) * 4)
    point = np.array([0.25, -0.15, 1.2])
    observations = [
        TimedObservation(camera.camera_id, project(camera, point), 1.0, 1.0, 1.001)
        for camera in cameras
    ]
    reconstructed, reprojection = triangulate_dlt(observations, cameras, 1.0)
    assert np.linalg.norm(reconstructed - point) < 1e-8
    assert reprojection < 1e-8


def test_timestamp_compensation_recovers_constant_velocity_reference_point():
    cameras = make_cameras(("720p",) * 4)
    reference = 1.0
    point = np.array([0.2, -0.1, 1.15])
    velocity = np.array([1.0, -0.4, 0.2])
    times = [0.990, 0.995, 1.000, 1.005]
    observations = []
    for camera, timestamp in zip(cameras, times):
        position = point + velocity * (timestamp - reference)
        observations.append(TimedObservation(
            camera.camera_id, project(camera, position), timestamp, timestamp, timestamp + 0.001,
        ))
    reconstructed, _ = triangulate_dlt(
        observations, cameras, reference, velocity_m_s=velocity, compensate_timestamps=True,
    )
    assert np.linalg.norm(reconstructed - point) < 1e-8
