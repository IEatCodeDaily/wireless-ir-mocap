"""marker_detect.py — production-grade IR marker detection.

Ports the exact pipeline from irtracking/capture.py:164-213:
  1. Matched-filter convolution with a 5x5 Laplacian-of-Gaussian-style kernel
     that amplifies small bright peaks and suppresses gradients.
  2. Hard threshold at 0.8 * max_brightness (the IR LEDs saturate near white).
  3. Morphological erosion with a plus-shaped 3x3 kernel (removes noise).
  4. Contour finding + first-moment centroids (sub-pixel accuracy).
  5. Coordinate-only undistortion: undistort the ~10 centroids, NOT the full
     640x480 frame (the key latency optimization from capture.py:168-170).
  6. Confidence from area: max(0, 1 - area/1000).

Shared between extrinsic calibration and live tracking.
"""
from __future__ import annotations

import logging
from dataclasses import dataclass
from typing import Optional

import cv2
import numpy as np

logger = logging.getLogger(__name__)

# The matched-filter kernel from capture.py:35-41 — a peaked-centroid blob
# enhancer (Laplacian-of-Gaussian style). Materially better at separating
# close blobs than a plain threshold.
_POINT_KERNEL = np.array([
    [-2, -1, -1, -1, -2],
    [-1,  1,  3,  1, -1],
    [-1,  3,  4,  3, -1],
    [-1,  1,  3,  1, -1],
    [-2, -1, -1, -1, -2],
], dtype=np.float32)

# Plus-shaped erosion kernel from capture.py:34 — preserves plus-connected
# blobs while removing single-pixel noise.
_MORPH_KERNEL = np.array([[0, 1, 0],
                           [1, 1, 1],
                           [0, 1, 0]], dtype=np.uint8)


@dataclass
class Marker:
    """One detected IR marker centroid."""
    cx: float       # pixel x (undistorted)
    cy: float       # pixel y (undistorted)
    area: float     # contour area in pixels
    confidence: float  # max(0, 1 - area/1000)
    bbox: tuple[int, int, int, int]  # (x, y, w, h) in the raw image


def detect_markers(
    gray: np.ndarray,
    K: Optional[np.ndarray] = None,
    dist: Optional[np.ndarray] = None,
    threshold_factor: float = 0.8,
    min_area: float = 2.0,
    max_area: float = 1000.0,
    max_markers: int = 64,
) -> list[Marker]:
    """Detect bright IR markers in a grayscale frame.

    Uses the matched-filter pipeline from capture.py. If K and dist are
    provided, the returned centroids are undistorted (coordinate-only, not
    full-frame — the key latency optimization).

    Args:
        gray: grayscale image (H, W), uint8.
        K: 3x3 camera matrix (for undistortion). None = skip.
        dist: distortion coefficients (for undistortion). None = skip.
        threshold_factor: fraction of max pixel value (default 0.8 = 204/255).
        min_area / max_area: contour area filter in pixels.
        max_markers: cap on number of markers returned (brightest first).

    Returns list of Marker, sorted by area descending.
    """
    if gray is None or gray.size == 0:
        return []

    # 1. Matched-filter convolution (amplifies small bright peaks).
    filtered = cv2.filter2D(gray, -1, _POINT_KERNEL)

    # 2. Hard threshold at threshold_factor * max.
    thresh_val = int(min(255, max(1, filtered.max() * threshold_factor)))
    thresh_val = max(thresh_val, 50)  # floor to reject noise
    _, binary = cv2.threshold(filtered, thresh_val, 255, cv2.THRESH_BINARY)

    # 3. Morphological erosion (plus-shaped kernel).
    binary = cv2.erode(binary, _MORPH_KERNEL, iterations=1)

    # 4. Contour finding.
    contours, _ = cv2.findContours(binary, cv2.RETR_EXTERNAL, cv2.CHAIN_APPROX_SIMPLE)

    # 5. First-moment centroids.
    raw_points: list[tuple[float, float, float, tuple[int, int, int, int]]] = []
    for c in contours:
        area = cv2.contourArea(c)
        if area < min_area or area > max_area:
            continue
        m = cv2.moments(c)
        if m["m00"] == 0:
            continue
        cx = m["m10"] / m["m00"]
        cy = m["m01"] / m["m00"]
        x, y, w, h = cv2.boundingRect(c)
        confidence = max(0.0, 1.0 - area / 1000.0)
        raw_points.append((cx, cy, area, confidence, (x, y, w, h)))

    if not raw_points:
        return []

    # Sort by area descending, cap.
    raw_points.sort(key=lambda p: p[2], reverse=True)
    raw_points = raw_points[:max_markers]

    # 6. Coordinate-only undistortion (the key optimization from capture.py:197-204).
    if K is not None and dist is not None:
        pts_array = np.array([[p[0], p[1]] for p in raw_points],
                             dtype=np.float32).reshape(-1, 1, 2)
        pts_ud = cv2.undistortPoints(pts_array, K, dist, P=K)
        pts_ud = pts_ud.reshape(-1, 2)
    else:
        pts_ud = np.array([[p[0], p[1]] for p in raw_points])

    markers: list[Marker] = []
    for i, (_, _, area, conf, bbox) in enumerate(raw_points):
        markers.append(Marker(
            cx=float(pts_ud[i, 0]),
            cy=float(pts_ud[i, 1]),
            area=area,
            confidence=conf,
            bbox=bbox,
        ))
    return markers


def draw_markers(gray: np.ndarray, markers: list[Marker]) -> np.ndarray:
    """Annotate a grayscale frame with detected marker centroids (for preview)."""
    vis = cv2.cvtColor(gray, cv2.COLOR_GRAY2BGR)
    for i, m in enumerate(markers):
        cx, cy = int(m.cx), int(m.cy)
        cv2.circle(vis, (cx, cy), 6, (0, 255, 0), 1)
        cv2.putText(vis, str(i), (cx + 8, cy - 4),
                    cv2.FONT_HERSHEY_SIMPLEX, 0.4, (0, 255, 0), 1)
    return vis
