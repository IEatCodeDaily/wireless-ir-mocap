#!/usr/bin/env python3
"""Solve a diverse checkerboard recording and emit one JSON result.

The Studio server owns capture and persistence. This helper deliberately keeps
OpenCV out of the Rust process: opencv-rust's build helper currently crashes on
Windows with STATUS_DLL_NOT_FOUND, while the installed Python OpenCV runtime is
stable and already used by the thesis tooling.
"""

from __future__ import annotations

import argparse
import json
import math
import sys
from pathlib import Path

import cv2
import numpy as np


def fail(message: str) -> "None":
    raise RuntimeError(message)


def signature(corners: np.ndarray, width: int, height: int) -> np.ndarray:
    pts = corners.reshape(-1, 2)
    center = pts.mean(axis=0) / np.array([width, height], dtype=np.float64)
    span = np.ptp(pts, axis=0)
    scale = math.log(max(float(span[0] * span[1]) / (width * height), 1.0e-9))
    edge = pts[-1] - pts[0]
    # A checkerboard is unchanged by a 180-degree rotation. Embed orientation
    # as cos/sin(2a) so poses around -pi/+pi and ordering reversals stay close.
    angle = math.atan2(float(edge[1]), float(edge[0]))
    return np.array([
        center[0] / 0.12,
        center[1] / 0.12,
        scale / 0.18,
        math.cos(2.0 * angle) / 0.40,
        math.sin(2.0 * angle) / 0.40,
    ])


def detect_views(manifest: dict) -> tuple[list[np.ndarray], list[int], tuple[int, int], dict]:
    cols = int(manifest["cols"])
    rows = int(manifest["rows"])
    pattern = (cols, rows)
    accepted: list[np.ndarray] = []
    accepted_indices: list[int] = []
    signatures: list[np.ndarray] = []
    centers: list[tuple[float, float]] = []
    scales: list[float] = []
    angles: list[float] = []
    image_size: tuple[int, int] | None = None
    detected = 0

    flags = cv2.CALIB_CB_NORMALIZE_IMAGE | cv2.CALIB_CB_EXHAUSTIVE | cv2.CALIB_CB_ACCURACY
    for index, image_path in enumerate(manifest["images"]):
        gray = cv2.imread(str(image_path), cv2.IMREAD_GRAYSCALE)
        if gray is None:
            continue
        height, width = gray.shape[:2]
        if image_size is None:
            image_size = (width, height)
        elif image_size != (width, height):
            fail(f"recording mixes {image_size[0]}x{image_size[1]} and {width}x{height} frames")

        found, corners = cv2.findChessboardCornersSB(gray, pattern, flags=flags)
        if not found or corners is None or len(corners) != cols * rows:
            continue
        detected += 1
        corners = cv2.cornerSubPix(
            gray,
            corners.astype(np.float32),
            (5, 5),
            (-1, -1),
            (cv2.TERM_CRITERIA_EPS | cv2.TERM_CRITERIA_MAX_ITER, 60, 1.0e-4),
        )
        sig = signature(corners, width, height)
        if signatures and min(float(np.linalg.norm(sig - old)) for old in signatures) < 1.0:
            continue
        signatures.append(sig)
        accepted.append(corners)
        accepted_indices.append(index)
        pts = corners.reshape(-1, 2)
        center = pts.mean(axis=0)
        centers.append((float(center[0] / width), float(center[1] / height)))
        span = np.ptp(pts, axis=0)
        scales.append(float(span[0] * span[1] / (width * height)))
        edge = pts[-1] - pts[0]
        angles.append(math.atan2(float(edge[1]), float(edge[0])))

    if image_size is None:
        fail("none of the recorded images could be decoded")
    minimum = max(8, int(manifest.get("min_views", 8)))
    if len(accepted) < minimum:
        fail(
            f"only {len(accepted)} diverse checkerboard views accepted from "
            f"{detected} detections/{len(manifest['images'])} recordings; need at least {minimum}"
        )

    bins = {(min(2, int(x * 3)), min(2, int(y * 3))) for x, y in centers}
    scale_ratio = max(scales) / max(min(scales), 1.0e-9)
    wrapped_angles = sorted(angle % math.pi for angle in angles)
    circular_gaps = [
        wrapped_angles[index + 1] - wrapped_angles[index]
        for index in range(len(wrapped_angles) - 1)
    ]
    circular_gaps.append(wrapped_angles[0] + math.pi - wrapped_angles[-1])
    angle_span = math.degrees(math.pi - max(circular_gaps))
    quality = {
        "recorded": len(manifest["images"]),
        "detected": detected,
        "diverse": len(accepted),
        "coverage_bins": len(bins),
        "scale_ratio": scale_ratio,
        "angle_span_deg": angle_span,
    }
    if len(bins) < 4:
        fail("checkerboard coverage is too concentrated; record views near more image edges/corners")
    if scale_ratio < 1.20:
        fail("checkerboard scale is too uniform; record both close and far views")
    return accepted, accepted_indices, image_size, quality


def solve(manifest: dict) -> dict:
    image_points, source_indices, image_size, quality = detect_views(manifest)
    cols = int(manifest["cols"])
    rows = int(manifest["rows"])
    square = float(manifest["square_size_mm"])
    if cols < 3 or rows < 3 or not math.isfinite(square) or square <= 0:
        fail("invalid checkerboard geometry")

    object_template = np.zeros((rows * cols, 3), np.float32)
    object_template[:, :2] = np.mgrid[0:cols, 0:rows].T.reshape(-1, 2) * square

    def calibrate(points: list[np.ndarray]):
        objects = [object_template.copy() for _ in points]
        result = cv2.calibrateCameraExtended(
            objects,
            points,
            image_size,
            None,
            None,
            flags=0,
            criteria=(cv2.TERM_CRITERIA_EPS | cv2.TERM_CRITERIA_MAX_ITER, 100, 1.0e-9),
        )
        rms, camera_matrix, distortion, _, _, _, _, per_view = result
        return float(rms), camera_matrix, distortion.reshape(-1), per_view.reshape(-1)

    rms, camera_matrix, distortion, per_view = calibrate(image_points)
    median = float(np.median(per_view))
    mad = float(np.median(np.abs(per_view - median)))
    threshold = max(0.80, median + 2.5 * 1.4826 * mad, median * 1.50)
    keep = [i for i, error in enumerate(per_view) if float(error) <= threshold]
    rejected: list[int] = []
    minimum = max(8, int(manifest.get("min_views", 8)))
    if len(keep) < minimum:
        fail(
            f"only {len(keep)} views remain after reprojection outlier rejection; "
            f"record more sharp, diverse views (need {minimum})"
        )
    if len(keep) < len(image_points):
        rejected = [source_indices[i] for i in range(len(source_indices)) if i not in keep]
        image_points = [image_points[i] for i in keep]
        source_indices = [source_indices[i] for i in keep]
        rms, camera_matrix, distortion, per_view = calibrate(image_points)

    values = np.concatenate([camera_matrix.reshape(-1), distortion.reshape(-1)])
    if not np.all(np.isfinite(values)) or not math.isfinite(rms):
        fail("calibration produced non-finite parameters")
    width, height = image_size
    fx, fy = float(camera_matrix[0, 0]), float(camera_matrix[1, 1])
    cx, cy = float(camera_matrix[0, 2]), float(camera_matrix[1, 2])
    if not (0.2 * width < fx < 10 * width and 0.2 * width < fy < 10 * width):
        fail("calibration produced implausible focal lengths")
    if not (-0.1 * width < cx < 1.1 * width and -0.1 * height < cy < 1.1 * height):
        fail("calibration produced an implausible principal point")
    if rms > 2.0:
        fail(f"RMS reprojection error {rms:.3f}px is too high; record sharper, more diverse views")

    padded = np.zeros(8, dtype=np.float64)
    padded[: min(8, len(distortion))] = distortion[:8]
    if np.max(np.abs(padded)) > 10.0 or abs(float(padded[2])) > 1.0 or abs(float(padded[3])) > 1.0:
        fail("calibration produced implausibly large distortion coefficients")
    x_domain = np.linspace(-cx / fx, (width - 1.0 - cx) / fx, 9)
    y_domain = np.linspace(-cy / fy, (height - 1.0 - cy) / fy, 9)
    for x in x_domain:
        for y in y_domain:
            r2 = x * x + y * y
            r4 = r2 * r2
            r6 = r4 * r2
            numerator = 1.0 + padded[0] * r2 + padded[1] * r4 + padded[4] * r6
            denominator = 1.0 + padded[5] * r2 + padded[6] * r4 + padded[7] * r6
            if abs(denominator) < 0.05 or not (0.05 < numerator / denominator < 20.0):
                fail("distortion model is singular or nonphysical inside the image")

    padded_distortion = [float(v) for v in padded]
    quality["diverse"] = len(image_points)
    quality["outliers_rejected"] = len(rejected)
    return {
        "rms": rms,
        "k": [[float(v) for v in row] for row in camera_matrix],
        "dist": padded_distortion,
        "image_size": [width, height],
        "n_images": len(image_points),
        "per_image_errors": [float(v) for v in per_view],
        "accepted_indices": source_indices,
        "rejected_indices": rejected,
        "quality": quality,
        "fov_x_deg": math.degrees(2.0 * math.atan(width / (2.0 * fx))),
        "fov_y_deg": math.degrees(2.0 * math.atan(height / (2.0 * fy))),
    }


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--manifest", required=True)
    args = parser.parse_args()
    manifest = json.loads(Path(args.manifest).read_text(encoding="utf-8"))
    print(json.dumps(solve(manifest), separators=(",", ":"), allow_nan=False))
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except Exception as error:
        print(f"calibration failed: {error}", file=sys.stderr)
        raise SystemExit(1)
