"""Track-aware 2-D marker measurements built on the RLE component extractor.

This is deliberately a small, embedded-friendly correction layer.  RLE still
does all segmentation; the tracker only chooses the component near each
predicted marker and, when that component is clipped or shared, searches a
small window for the centre of a *known-radius* circle.  A full geometric
circle fit is unnecessary for the first hardware prototype and is considerably
harder to port and bound on an ESP32-S3.
"""

from __future__ import annotations

from dataclasses import dataclass
from functools import lru_cache
from math import cos, pi, sin, sqrt

import cv2
import numpy as np

from .centroid_detection import CentroidDetection, RunLengthCentroidDetector, _gray


@dataclass(frozen=True)
class TrackMeasurement:
    marker_id: int
    x: float
    y: float
    source: str  # "moment", "radius_fit", or "coast"
    support: float
    component_area: int | None
    radius: float


@dataclass
class _Track:
    marker_id: int
    x: float
    y: float
    vx: float
    vy: float
    radius: float
    nominal_area: float


@lru_cache(maxsize=64)
def _perimeter_offsets(radius: int, samples: int) -> tuple[tuple[int, int], ...]:
    """Unique integer samples on a circle just inside its bright boundary."""
    r = max(1, radius - 1)
    offsets = {
        (round(r * cos(2 * pi * index / samples)), round(r * sin(2 * pi * index / samples)))
        for index in range(samples)
    }
    return tuple(sorted(offsets))


def known_radius_refine(
    binary: np.ndarray,
    predicted_x: float,
    predicted_y: float,
    radius: float,
    search_radius: int = 6,
    samples: int = 32,
) -> tuple[float, float, float]:
    """Find the locally best-supported fixed-radius circular marker centre.

    A candidate is scored by how much of its expected outer perimeter remains
    bright.  The bounded integer-pixel search maps directly to the firmware:
    for radius 10 and a +-6 window it is 169 candidates x <=32 reads.
    """
    height, width = binary.shape
    offsets = _perimeter_offsets(max(1, round(radius)), samples)
    px, py = round(predicted_x), round(predicted_y)
    best_score = -1
    best_distance_sq = float("inf")
    best_x, best_y = float(px), float(py)
    total = len(offsets)
    for cy in range(py - search_radius, py + search_radius + 1):
        if cy < 1 or cy >= height - 1:
            continue
        for cx in range(px - search_radius, px + search_radius + 1):
            if cx < 1 or cx >= width - 1:
                continue
            score = 0
            for dx, dy in offsets:
                sx, sy = cx + dx, cy + dy
                if 0 <= sx < width and 0 <= sy < height and binary[sy, sx]:
                    score += 1
            distance_sq = (cx - predicted_x) ** 2 + (cy - predicted_y) ** 2
            if score > best_score or (score == best_score and distance_sq < best_distance_sq):
                best_score, best_distance_sq = score, distance_sq
                best_x, best_y = float(cx), float(cy)
    return best_x, best_y, max(0.0, best_score / max(1, total))


class OcclusionAwareTracker:
    """Constant-velocity association plus fixed-radius correction.

    ``initial_tracks`` must come from a short unobstructed acquisition or a
    calibration motion.  Ground truth is not used after initialization.
    """

    def __init__(
        self,
        initial_tracks: list[tuple[int, float, float, float]],
        *,
        threshold: int = 220,
        min_area: int = 4,
        search_radius: int = 6,
        moment_only: bool = False,
    ) -> None:
        self.detector = RunLengthCentroidDetector(threshold=threshold, min_area=min_area)
        self.threshold = threshold
        self.search_radius = search_radius
        self.moment_only = moment_only
        self.tracks = {
            marker_id: _Track(marker_id, x, y, 0.0, 0.0, radius, pi * radius * radius)
            for marker_id, x, y, radius in initial_tracks
        }

    def step(self, frame: np.ndarray) -> list[TrackMeasurement]:
        gray = _gray(frame)
        binary = gray >= self.threshold
        components = self.detector.detect(gray)
        predictions = {
            marker_id: (track.x + track.vx, track.y + track.vy)
            for marker_id, track in self.tracks.items()
        }
        nearest: dict[int, CentroidDetection | None] = {}
        sharing: dict[int, int] = {}
        for marker_id, track in self.tracks.items():
            px, py = predictions[marker_id]
            gate_sq = (2.2 * track.radius + 7.0) ** 2
            candidates = [
                component
                for component in components
                if (component.x - px) ** 2 + (component.y - py) ** 2 <= gate_sq
            ]
            selected = min(candidates, key=lambda c: (c.x - px) ** 2 + (c.y - py) ** 2) if candidates else None
            nearest[marker_id] = selected
            if selected is not None:
                sharing[id(selected)] = sharing.get(id(selected), 0) + 1

        output: list[TrackMeasurement] = []
        for marker_id, track in self.tracks.items():
            predicted_x, predicted_y = predictions[marker_id]
            component = nearest[marker_id]
            suspicious = component is None
            if component is not None:
                area_ratio = component.area / max(1.0, track.nominal_area)
                # A clean round, unshared blob is an opportunity to update the
                # projected marker radius.  This handles changing range while
                # deliberately refusing to learn an occluded crescent or a
                # merged pair as the new radius.
                clean_scale_observation = (
                    sharing[id(component)] == 1
                    and component.eccentricity < 0.48
                    and 0.48 <= area_ratio <= 2.05
                )
                if clean_scale_observation:
                    observed_radius = sqrt(component.area / pi)
                    track.radius = 0.62 * track.radius + 0.38 * observed_radius
                    track.nominal_area = pi * track.radius * track.radius
                    area_ratio = component.area / max(1.0, track.nominal_area)
                suspicious = not clean_scale_observation or area_ratio < 0.66 or area_ratio > 1.52

            if component is not None and (self.moment_only or not suspicious):
                x, y, source, support = component.x, component.y, "moment", 1.0
            elif not self.moment_only:
                x, y, support = known_radius_refine(
                    binary, predicted_x, predicted_y, track.radius, self.search_radius
                )
                # A very short visible arc cannot be distinguished safely from
                # a glint; preserve the prediction rather than hallucinating.
                if support < 0.18:
                    x, y, source = predicted_x, predicted_y, "coast"
                else:
                    source = "radius_fit"
            else:
                x, y, source, support = predicted_x, predicted_y, "coast", 0.0

            # Modest velocity smoothing avoids feeding an occlusion-biased
            # moment directly into the next search window.
            measured_vx, measured_vy = x - track.x, y - track.y
            if source != "coast":
                track.vx = 0.58 * track.vx + 0.42 * measured_vx
                track.vy = 0.58 * track.vy + 0.42 * measured_vy
                track.x, track.y = x, y
            else:
                track.x, track.y = predicted_x, predicted_y
                track.vx *= 0.96
                track.vy *= 0.96
            output.append(
                TrackMeasurement(
                    marker_id, x, y, source, support,
                    component.area if component is not None else None,
                    track.radius,
                )
            )
        return output
