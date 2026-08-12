import cv2
import numpy as np
import pytest

from irtracking.centroid_detection import (
    GlobalMomentDetector,
    PixelConnectedComponentsDetector,
    RunLengthCentroidDetector,
)
from irtracking.occlusion_tracking import known_radius_refine
from irtracking.synthetic_centroids import SCENARIOS, render_frame


def _detector():
    return RunLengthCentroidDetector(threshold=220, min_area=4, max_area=4096)


def test_circle_centroid_is_exact_to_pixel_precision():
    image = np.zeros((120, 160), dtype=np.uint8)
    cv2.circle(image, (73, 51), 11, 250, -1)
    detection = _detector().detect(image)
    assert len(detection) == 1
    assert detection[0].x == pytest.approx(73.0, abs=0.05)
    assert detection[0].y == pytest.approx(51.0, abs=0.05)


def test_rotated_oblate_ellipse_keeps_geometric_center():
    image = np.zeros((160, 200), dtype=np.uint8)
    cv2.ellipse(image, (91, 77), (19, 6), 37, 0, 360, 250, -1, cv2.LINE_AA)
    detection = _detector().detect(image)
    assert len(detection) == 1
    assert detection[0].x == pytest.approx(91.0, abs=0.3)
    assert detection[0].y == pytest.approx(77.0, abs=0.3)
    assert detection[0].eccentricity > 0.85


def test_rle_separates_components_that_global_moment_merges():
    image = np.zeros((120, 200), dtype=np.uint8)
    centers = ((35, 35), (100, 62), (165, 90))
    for center in centers:
        cv2.circle(image, center, 7, 250, -1)
    rle = _detector().detect(image)
    global_result = GlobalMomentDetector(threshold=220).detect(image)
    assert len(rle) == 3
    assert len(global_result) == 1
    measured = sorted((round(item.x), round(item.y)) for item in rle)
    assert measured == sorted(centers)


def test_touching_circles_form_one_component():
    image = np.zeros((120, 200), dtype=np.uint8)
    cv2.circle(image, (94, 60), 8, 250, -1)
    cv2.circle(image, (106, 60), 8, 250, -1)
    detections = _detector().detect(image)
    assert len(detections) == 1
    assert detections[0].x == pytest.approx(100.0, abs=0.1)


def test_one_sided_occlusion_biases_centroid_away_from_occluder():
    image = np.zeros((120, 160), dtype=np.uint8)
    cv2.circle(image, (80, 60), 20, 250, -1)
    cv2.rectangle(image, (80, 30), (120, 90), 0, -1)
    detection = _detector().detect(image)[0]
    assert detection.x < 72.0
    assert detection.y == pytest.approx(60.0, abs=0.2)


def test_known_radius_search_corrects_a_clipped_marker_without_truth():
    image = np.zeros((120, 160), dtype=np.uint8)
    cv2.circle(image, (80, 60), 20, 250, -1)
    cv2.rectangle(image, (80, 30), (120, 90), 0, -1)
    biased = _detector().detect(image)[0]
    x, y, support = known_radius_refine(image >= 220, 79.0, 60.0, 20.0, search_radius=6)
    assert abs(x - 80.0) < abs(biased.x - 80.0)
    assert y == pytest.approx(60.0, abs=1.0)
    assert support > 0.25


def test_run_length_moments_match_opencv_components_on_random_mask():
    rng = np.random.default_rng(42)
    image = np.zeros((96, 128), dtype=np.uint8)
    for _ in range(18):
        center = tuple(rng.integers((8, 8), (120, 88)).tolist())
        cv2.circle(image, center, int(rng.integers(2, 6)), 250, -1)
    rle = _detector().detect(image)
    count, labels, stats, centroids = cv2.connectedComponentsWithStats((image >= 220).astype(np.uint8), 8)
    expected = sorted(
        (stats[index, cv2.CC_STAT_AREA], centroids[index, 0], centroids[index, 1])
        for index in range(1, count)
        if 4 <= stats[index, cv2.CC_STAT_AREA] <= 4096
    )
    measured = sorted((item.area, item.x, item.y) for item in rle)
    assert len(measured) == len(expected)
    for actual, reference in zip(measured, expected):
        assert actual == pytest.approx(reference, abs=1e-9)


def test_pixel_ccl_baseline_matches_rle_component_measurements():
    rng = np.random.default_rng(9)
    image = np.zeros((100, 140), dtype=np.uint8)
    for _ in range(12):
        center = tuple(rng.integers((8, 8), (132, 92)).tolist())
        cv2.ellipse(image, center, (5, 3), int(rng.integers(0, 180)), 0, 360, 250, -1)
    pixel_ccl = PixelConnectedComponentsDetector(threshold=220, min_area=4).detect(image)
    rle = _detector().detect(image)
    assert [(item.area, item.x, item.y) for item in pixel_ccl] == pytest.approx(
        [(item.area, item.x, item.y) for item in rle], abs=1e-9
    )


def test_all_scenarios_render_deterministically():
    for scenario in SCENARIOS:
        first, first_truth = render_frame(scenario, 17)
        second, second_truth = render_frame(scenario, 17)
        assert np.array_equal(first, second)
        assert first_truth == second_truth
        assert first.shape == (240, 320, 3)
