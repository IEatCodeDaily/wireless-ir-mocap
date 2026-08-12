import numpy as np

from irtracking.multirate_fusion import (
    PROFILES,
    SceneModel,
    all_four_camera_compositions,
    apparent_marker_diameter_px,
    make_cameras,
    project,
    run_trial,
    scene_trajectory_position,
    trajectory_position,
)


def test_all_four_camera_compositions_are_present():
    configurations = all_four_camera_compositions()
    assert len(configurations) == 15
    assert len({name for name, _ in configurations}) == 15
    assert all(len(keys) == 4 for _, keys in configurations)
    assert {keys for _, keys in configurations if len(set(keys)) == 1} == {
        ("720p",) * 4,
        ("480p",) * 4,
        ("240p",) * 4,
    }


def test_camera_projection_is_inside_native_frames():
    cameras = make_cameras(("720p", "480p", "240p", "240p"))
    for camera in cameras:
        uv = project(camera, np.array([0.0, 0.0, 1.0]))
        assert uv is not None
        assert 0 <= uv[0] < camera.profile.width
        assert 0 <= uv[1] < camera.profile.height


def test_trajectory_shapes_and_volume():
    times = np.linspace(0.0, 8.0, 100)
    for name in ("smooth", "fast", "maneuver", "chirp"):
        points = trajectory_position(times, name)
        assert points.shape == (100, 3)
        assert np.all(np.isfinite(points))
        assert np.max(np.abs(points[:, :2])) < 1.5
        assert np.all((points[:, 2] > 0.4) & (points[:, 2] < 1.8))


def test_static_and_time_scaled_trajectories():
    times = np.linspace(0.0, 2.0, 20)
    static = trajectory_position(times, "static")
    np.testing.assert_allclose(static, np.repeat([[0.25, -0.15, 1.20]], len(times), axis=0))
    np.testing.assert_allclose(
        trajectory_position(times, "fast_x0.5"),
        trajectory_position(times * 0.5, "fast"),
    )


def test_short_trial_is_deterministic_and_rejects_most_clutter():
    keys = ("720p", "720p", "240p", "240p")
    first = run_trial(keys, "smooth", duration_s=2.0, evaluation_hz=100.0, warmup_s=0.4, seed=17)
    second = run_trial(keys, "smooth", duration_s=2.0, evaluation_hz=100.0, warmup_s=0.4, seed=17)
    np.testing.assert_allclose(first.errors_mm, second.errors_mm)
    assert np.all(np.isfinite(first.errors_mm))
    assert first.metrics["accepted_updates_hz"] > 50.0
    assert first.metrics["false_candidate_rejection"] > 0.95
    assert first.metrics["position_error_mm"]["median"] < 100.0


def test_profile_rates_have_intended_order():
    assert PROFILES["720p"].fps < PROFILES["480p"].fps < PROFILES["240p"].fps
    assert PROFILES["720p"].width > PROFILES["480p"].width > PROFILES["240p"].width


def test_scene_scales_camera_square_and_active_trajectory_volume():
    scene = SceneModel(camera_half_extent_m=5.0, trajectory_xy_scale=3.0, trajectory_z_scale=2.0)
    cameras = make_cameras(("720p",) * 4, scene)
    assert np.ptp([camera.center[0] for camera in cameras]) == 10.0
    times = np.linspace(0.0, 2.0, 100)
    base = trajectory_position(times, "fast")
    scaled = scene_trajectory_position(times, "fast", scene)
    np.testing.assert_allclose(scaled[:, :2], base[:, :2] * 3.0)
    np.testing.assert_allclose(scaled[:, 2] - 1.1, (base[:, 2] - 1.1) * 2.0)


def test_higher_resolution_gives_larger_sampled_marker_diameter():
    scene = SceneModel(effective_marker_diameter_mm=15.0)
    cameras = make_cameras(("720p", "480p", "240p", "240p"), scene)
    point = np.array([0.0, 0.0, 1.1])
    diameters = [apparent_marker_diameter_px(camera, point, scene) for camera in cameras[:3]]
    assert diameters[0] > diameters[1] > diameters[2]
