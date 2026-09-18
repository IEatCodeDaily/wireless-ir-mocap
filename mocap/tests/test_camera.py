"""Offline checks for the current capture detector; no camera device required."""
import cv2
import numpy as np
from irtracking.capture import PointDetector
from irtracking.params import IntrinsicParams, ProcessFlags


def detect(frame):
    detector = PointDetector(0, flags=ProcessFlags())
    intrinsic = IntrinsicParams(
        matrix=np.array([[300., 0., 80.], [0., 300., 60.], [0., 0., 1.]]),
        distortion=np.zeros(5),
    )
    try:
        return detector.detect_points(frame, intrinsic)
    finally:
        for queue in (detector.input_queue, detector.output_queue, detector.viz_queue):
            queue.close()
            queue.join_thread()


def test_dark_frame_has_no_marker():
    points, confidence, mask = detect(np.zeros((120, 160, 3), np.uint8))
    assert points.shape == (0, 2)
    assert confidence.size == 0
    assert not mask.any()


def test_separated_bright_spots_remain_separate():
    frame = np.zeros((120, 160, 3), np.uint8)
    expected = np.array([[40., 45.], [110., 80.]])
    for x, y in expected.astype(int):
        cv2.circle(frame, (int(x), int(y)), 5, (255, 255, 255), -1)
    points, confidence, _ = detect(frame)
    assert len(points) == 2
    np.testing.assert_allclose(points[np.argsort(points[:, 0])], expected, atol=0.5)
    assert np.all((confidence >= 0) & (confidence <= 1))
