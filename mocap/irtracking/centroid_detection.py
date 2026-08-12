"""Centroid detectors shared by synthetic tests and the embedded design.

The run-length implementation deliberately mirrors the intended ESP32-S3
pipeline: threshold rows, connect overlapping horizontal runs, and accumulate
zeroth/first/second moments without allocating a full label image.
"""

from __future__ import annotations

from dataclasses import dataclass
from math import atan2, degrees, sqrt
from typing import Iterable

import cv2
import numpy as np


@dataclass(frozen=True)
class CentroidDetection:
    x: float
    y: float
    area: int
    bbox: tuple[int, int, int, int]
    eccentricity: float
    angle_deg: float
    major_diameter: float
    minor_diameter: float
    mean_luma: float


@dataclass
class _Moments:
    area: int = 0
    sum_x: int = 0
    sum_y: int = 0
    sum_xx: int = 0
    sum_yy: int = 0
    sum_xy: int = 0
    sum_luma: int = 0
    min_x: int = 1 << 30
    min_y: int = 1 << 30
    max_x: int = -1
    max_y: int = -1

    def add_run(self, y: int, x0: int, x1: int, luma_sum: int) -> None:
        count = x1 - x0 + 1
        sum_x = count * (x0 + x1) // 2
        # sum(k^2, k=0..n) lets us accumulate second moments analytically.
        sum_xx = (
            x1 * (x1 + 1) * (2 * x1 + 1)
            - (x0 - 1) * x0 * (2 * x0 - 1)
        ) // 6
        self.area += count
        self.sum_x += sum_x
        self.sum_y += y * count
        self.sum_xx += sum_xx
        self.sum_yy += y * y * count
        self.sum_xy += y * sum_x
        self.sum_luma += luma_sum
        self.min_x = min(self.min_x, x0)
        self.max_x = max(self.max_x, x1)
        self.min_y = min(self.min_y, y)
        self.max_y = max(self.max_y, y)

    def merge(self, other: "_Moments") -> None:
        self.area += other.area
        self.sum_x += other.sum_x
        self.sum_y += other.sum_y
        self.sum_xx += other.sum_xx
        self.sum_yy += other.sum_yy
        self.sum_xy += other.sum_xy
        self.sum_luma += other.sum_luma
        self.min_x = min(self.min_x, other.min_x)
        self.max_x = max(self.max_x, other.max_x)
        self.min_y = min(self.min_y, other.min_y)
        self.max_y = max(self.max_y, other.max_y)

    def detection(self) -> CentroidDetection:
        cx = self.sum_x / self.area
        cy = self.sum_y / self.area
        cov_xx = max(0.0, self.sum_xx / self.area - cx * cx)
        cov_yy = max(0.0, self.sum_yy / self.area - cy * cy)
        cov_xy = self.sum_xy / self.area - cx * cy
        trace = cov_xx + cov_yy
        root = sqrt(max(0.0, (cov_xx - cov_yy) ** 2 + 4.0 * cov_xy**2))
        lambda_major = max(0.0, 0.5 * (trace + root))
        lambda_minor = max(0.0, 0.5 * (trace - root))
        eccentricity = (
            sqrt(max(0.0, 1.0 - lambda_minor / lambda_major))
            if lambda_major > 1e-12
            else 0.0
        )
        angle = 0.5 * degrees(atan2(2.0 * cov_xy, cov_xx - cov_yy))
        return CentroidDetection(
            x=cx,
            y=cy,
            area=self.area,
            bbox=(self.min_x, self.min_y, self.max_x, self.max_y),
            eccentricity=eccentricity,
            angle_deg=angle,
            # For a uniformly filled ellipse, covariance eigenvalues are a^2/4.
            major_diameter=4.0 * sqrt(lambda_major),
            minor_diameter=4.0 * sqrt(lambda_minor),
            mean_luma=self.sum_luma / self.area,
        )


class _UnionFind:
    def __init__(self) -> None:
        self.parent: list[int] = []
        self.rank: list[int] = []

    def make(self) -> int:
        label = len(self.parent)
        self.parent.append(label)
        self.rank.append(0)
        return label

    def find(self, label: int) -> int:
        root = label
        while self.parent[root] != root:
            root = self.parent[root]
        while self.parent[label] != label:
            parent = self.parent[label]
            self.parent[label] = root
            label = parent
        return root

    def union(self, first: int, second: int) -> int:
        first = self.find(first)
        second = self.find(second)
        if first == second:
            return first
        if self.rank[first] < self.rank[second]:
            first, second = second, first
        self.parent[second] = first
        if self.rank[first] == self.rank[second]:
            self.rank[first] += 1
        return first


def _gray(frame: np.ndarray) -> np.ndarray:
    if frame.ndim == 2:
        return frame
    if frame.ndim == 3 and frame.shape[2] == 3:
        return cv2.cvtColor(frame, cv2.COLOR_BGR2GRAY)
    raise ValueError(f"Expected grayscale or BGR frame, got shape {frame.shape}")


class GlobalMomentDetector:
    """Single-target reference for the current firmware behavior.

    This intentionally returns one centroid for all thresholded pixels. It is a
    valid single-marker estimator, but not a multi-marker detector and should
    not be used as a baseline in multi-object detection metrics.
    """

    def __init__(self, threshold: int = 220, min_area: int = 1) -> None:
        self.threshold = threshold
        self.min_area = min_area

    def detect(self, frame: np.ndarray) -> list[CentroidDetection]:
        gray = _gray(frame)
        ys, xs = np.nonzero(gray >= self.threshold)
        if xs.size < self.min_area:
            return []
        moments = _Moments()
        # This detector is only a baseline, so direct sums keep it concise.
        moments.area = int(xs.size)
        moments.sum_x = int(xs.sum(dtype=np.int64))
        moments.sum_y = int(ys.sum(dtype=np.int64))
        moments.sum_xx = int(np.square(xs, dtype=np.int64).sum())
        moments.sum_yy = int(np.square(ys, dtype=np.int64).sum())
        moments.sum_xy = int((xs.astype(np.int64) * ys).sum())
        moments.sum_luma = int(gray[ys, xs].sum(dtype=np.int64))
        moments.min_x, moments.max_x = int(xs.min()), int(xs.max())
        moments.min_y, moments.max_y = int(ys.min()), int(ys.max())
        return [moments.detection()]


class PixelConnectedComponentsDetector:
    """Conventional pixel-labelled CCL baseline for multi-marker evaluation.

    OpenCV creates a full integer label image, then this reference accumulates
    the same geometric moments as the RLE detector for each component. It is a
    *functional* baseline: its Python runtime must not be compared with a
    firmware implementation or with the pure-Python RLE reference.
    """

    def __init__(
        self,
        threshold: int = 220,
        min_area: int = 4,
        max_area: int = 4096,
        max_eccentricity: float | None = None,
    ) -> None:
        self.threshold = threshold
        self.min_area = min_area
        self.max_area = max_area
        self.max_eccentricity = max_eccentricity

    def detect(self, frame: np.ndarray) -> list[CentroidDetection]:
        gray = _gray(frame)
        binary = (gray >= self.threshold).astype(np.uint8)
        label_count, labels, stats, _ = cv2.connectedComponentsWithStats(
            binary, connectivity=8, ltype=cv2.CV_32S
        )
        detections = []
        for label in range(1, label_count):
            area = int(stats[label, cv2.CC_STAT_AREA])
            if not self.min_area <= area <= self.max_area:
                continue
            ys, xs = np.nonzero(labels == label)
            moments = _Moments(
                area=area,
                sum_x=int(xs.sum(dtype=np.int64)),
                sum_y=int(ys.sum(dtype=np.int64)),
                sum_xx=int(np.square(xs, dtype=np.int64).sum()),
                sum_yy=int(np.square(ys, dtype=np.int64).sum()),
                sum_xy=int((xs.astype(np.int64) * ys).sum()),
                sum_luma=int(gray[ys, xs].sum(dtype=np.int64)),
                min_x=int(stats[label, cv2.CC_STAT_LEFT]),
                min_y=int(stats[label, cv2.CC_STAT_TOP]),
                max_x=int(stats[label, cv2.CC_STAT_LEFT] + stats[label, cv2.CC_STAT_WIDTH] - 1),
                max_y=int(stats[label, cv2.CC_STAT_TOP] + stats[label, cv2.CC_STAT_HEIGHT] - 1),
            )
            detection = moments.detection()
            if (
                self.max_eccentricity is None
                or detection.eccentricity <= self.max_eccentricity
            ):
                detections.append(detection)
        detections.sort(key=lambda detection: (detection.y, detection.x))
        return detections


class RunLengthCentroidDetector:
    """Single-threshold, 8-connected run-length component centroid detector."""

    def __init__(
        self,
        threshold: int = 220,
        min_area: int = 4,
        max_area: int = 4096,
        max_eccentricity: float | None = None,
    ) -> None:
        self.threshold = threshold
        self.min_area = min_area
        self.max_area = max_area
        self.max_eccentricity = max_eccentricity

    @staticmethod
    def _row_runs(row_mask: np.ndarray) -> Iterable[tuple[int, int]]:
        padded = np.empty(row_mask.size + 2, dtype=np.bool_)
        padded[0] = False
        padded[-1] = False
        padded[1:-1] = row_mask
        transitions = np.diff(padded.view(np.int8))
        starts = np.flatnonzero(transitions == 1)
        ends = np.flatnonzero(transitions == -1) - 1
        return zip(starts.tolist(), ends.tolist())

    def detect(self, frame: np.ndarray) -> list[CentroidDetection]:
        gray = _gray(frame)
        binary = gray >= self.threshold
        union_find = _UnionFind()
        run_moments: list[tuple[int, _Moments]] = []
        previous: list[tuple[int, int, int]] = []

        for y, row_mask in enumerate(binary):
            current: list[tuple[int, int, int]] = []
            previous_start = 0
            for x0, x1 in self._row_runs(row_mask):
                label = union_find.make()
                while previous_start < len(previous) and previous[previous_start][1] < x0 - 1:
                    previous_start += 1
                index = previous_start
                while index < len(previous) and previous[index][0] <= x1 + 1:
                    label = union_find.union(label, previous[index][2])
                    index += 1

                moments = _Moments()
                moments.add_run(y, x0, x1, int(gray[y, x0 : x1 + 1].sum(dtype=np.int64)))
                run_moments.append((label, moments))
                current.append((x0, x1, label))
            previous = current

        components: dict[int, _Moments] = {}
        for label, moments in run_moments:
            root = union_find.find(label)
            if root not in components:
                components[root] = moments
            else:
                components[root].merge(moments)

        detections = []
        for moments in components.values():
            if not self.min_area <= moments.area <= self.max_area:
                continue
            detection = moments.detection()
            if (
                self.max_eccentricity is not None
                and detection.eccentricity > self.max_eccentricity
            ):
                continue
            detections.append(detection)
        detections.sort(key=lambda detection: (detection.y, detection.x))
        return detections
