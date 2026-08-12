"""Deterministic synthetic IR-marker footage with per-marker ground truth."""

from __future__ import annotations

from dataclasses import asdict, dataclass
from math import cos, pi, sin

import cv2
import numpy as np


@dataclass(frozen=True)
class Scenario:
    name: str
    description: str


@dataclass(frozen=True)
class MarkerState:
    marker_id: int
    x: float
    y: float
    radius_x: float
    radius_y: float
    angle_deg: float = 0.0
    intensity: float = 250.0


SCENARIOS = [
    Scenario("single_static", "One clean stationary circular marker"),
    Scenario("subpixel_motion", "Slow diagonal motion through fractional pixel positions"),
    Scenario("separated_16", "Sixteen independently moving, separated markers"),
    Scenario("crossing_pair", "Two markers cross without touching"),
    Scenario("near_touching", "Two circles approach to a one-pixel gap and separate"),
    Scenario("bright_overlap", "Two bright circles merge completely and split"),
    Scenario("three_way_merge", "Three markers form one connected bright component"),
    Scenario("dark_bar_occlusion", "A marker passes behind a dark vertical occluder"),
    Scenario("circle_occluder", "Moving dark circular occluder clips several markers"),
    Scenario("edge_clipping", "Markers enter and leave through every image edge"),
    Scenario("oblate_rotation", "Oblate ellipses rotate and change aspect ratio"),
    Scenario("scale_sweep", "Marker diameter sweeps from tiny to saturated bloom"),
    Scenario("motion_blur", "Fast marker motion with directional exposure blur"),
    Scenario("defocus_bloom", "Defocus and optical bloom vary over time"),
    Scenario("low_contrast_flicker", "LED intensity crosses the fixed threshold"),
    Scenario("sensor_noise", "Read noise, shot-like noise, and persistent hot pixels"),
    Scenario("background_gradient", "Strong gradient and moving background illumination"),
    Scenario("false_glints", "Untracked point and streak-shaped IR reflections"),
    Scenario("dropout_blink", "Independent marker packet/exposure-like dropouts"),
    Scenario("dense_swarm", "Twenty-four small markers with close approaches"),
    Scenario("mixed_stress", "Occlusion, ellipses, blur, noise, glints, and dropout together"),
]


def _marker(marker_id: int, x: float, y: float, radius: float = 6.0, **kwargs) -> MarkerState:
    return MarkerState(marker_id, x, y, radius, kwargs.pop("radius_y", radius), **kwargs)


def _scenario_state(
    name: str, frame_index: int, frame_count: int, width: int, height: int
) -> tuple[list[MarkerState], list[tuple], dict]:
    t = frame_index / max(1, frame_count - 1)
    wave = sin(2 * pi * t)
    markers: list[MarkerState] = []
    occluders: list[tuple] = []
    effects: dict = {}

    if name == "single_static":
        markers = [_marker(0, 179.0, 121.0, 11.0)]

    elif name == "subpixel_motion":
        markers = [_marker(0, 35.2 + 250.4 * t, 35.7 + 165.6 * t, 7.0)]

    elif name == "separated_16":
        marker_id = 0
        for row in range(4):
            for column in range(4):
                phase = marker_id * 0.71
                markers.append(
                    _marker(
                        marker_id,
                        42 + column * 78 + 5 * sin(2 * pi * t + phase),
                        34 + row * 57 + 4 * cos(2 * pi * t * 1.3 + phase),
                        4.5 + (marker_id % 3),
                    )
                )
                marker_id += 1

    elif name == "crossing_pair":
        markers = [
            _marker(0, 35 + 250 * t, 108 + 12 * sin(pi * t), 7),
            _marker(1, 285 - 250 * t, 132 - 12 * sin(pi * t), 7),
        ]

    elif name == "near_touching":
        separation = 13 + 42 * abs(2 * t - 1)
        markers = [_marker(0, 160 - separation / 2, 120, 6), _marker(1, 160 + separation / 2, 120, 6)]

    elif name == "bright_overlap":
        separation = 38 * abs(2 * t - 1)
        markers = [_marker(0, 160 - separation / 2, 120, 9), _marker(1, 160 + separation / 2, 120, 9)]

    elif name == "three_way_merge":
        separation = 34 * abs(2 * t - 1)
        markers = [
            _marker(0, 160 - separation, 128, 8),
            _marker(1, 160 + separation, 128, 8),
            _marker(2, 160, 128 - 0.75 * separation, 8),
        ]

    elif name == "dark_bar_occlusion":
        markers = [_marker(0, 30 + 260 * t, 120 + 18 * wave, 11)]
        occluders = [("rect", 135, 60, 185, 180)]

    elif name == "circle_occluder":
        markers = [
            _marker(0, 92, 120, 10),
            _marker(1, 160, 120, 10),
            _marker(2, 228, 120, 10),
        ]
        # Keep a crescent visible as the occluder passes, which directly tests
        # centroid bias under partial circular occlusion rather than dropout.
        occluders = [("circle", int(20 + 280 * t), 109, 15)]

    elif name == "edge_clipping":
        markers = [
            _marker(0, -8 + 45 * t, 42, 10),
            _marker(1, width + 8 - 45 * t, 90, 10),
            _marker(2, 105, -8 + 45 * t, 10),
            _marker(3, 230, height + 8 - 45 * t, 10),
        ]

    elif name == "oblate_rotation":
        for marker_id, (x, y) in enumerate(((75, 70), (160, 70), (245, 70), (118, 165), (205, 165))):
            aspect = 0.3 + 0.65 * (0.5 + 0.5 * sin(2 * pi * t + marker_id))
            markers.append(
                MarkerState(marker_id, x, y, 12, 12 * aspect, 180 * t + 31 * marker_id, 250)
            )

    elif name == "scale_sweep":
        radii = (2.0 + 14.0 * t, 16.0 - 13.5 * t, 5.0 + 5.0 * (0.5 + 0.5 * wave))
        markers = [_marker(index, 75 + 85 * index, 120, radius) for index, radius in enumerate(radii)]
        effects["bloom"] = 0.8 + 1.2 * max(radii) / 16.0

    elif name == "motion_blur":
        markers = [
            _marker(0, 25 + 270 * t, 55 + 22 * sin(4 * pi * t), 6),
            _marker(1, 295 - 270 * t, 120 + 28 * sin(3 * pi * t), 6),
            _marker(2, 35 + 250 * t, 190 - 25 * sin(5 * pi * t), 6),
        ]
        effects["motion_blur"] = (3 + int(14 * abs(cos(2 * pi * t))), 8 * sin(2 * pi * t))

    elif name == "defocus_bloom":
        markers = [_marker(index, 65 + 63 * index, 120 + 28 * sin(2 * pi * t + index), 7) for index in range(4)]
        effects["gaussian_blur"] = 0.2 + 4.2 * (0.5 + 0.5 * wave)
        effects["bloom"] = 0.5 + 2.0 * (0.5 + 0.5 * wave)

    elif name == "low_contrast_flicker":
        intensities = [180 + 75 * (0.5 + 0.5 * sin(2 * pi * t + phase)) for phase in (0, 1.7, 3.1, 4.6)]
        markers = [
            _marker(index, 55 + index * 70, 120 + 25 * sin(2 * pi * t + index), 8, intensity=intensity)
            for index, intensity in enumerate(intensities)
        ]
        effects["noise_sigma"] = 5.0

    elif name == "sensor_noise":
        markers = [_marker(index, 55 + 70 * index, 80 + 65 * (index % 2), 7) for index in range(4)]
        effects.update(noise_sigma=16.0, hot_pixels=90, poisson=True)

    elif name == "background_gradient":
        markers = [_marker(index, 48 + 56 * index, 80 + 75 * (index % 2), 7) for index in range(5)]
        effects.update(gradient=150 + 55 * wave, vignette=75)

    elif name == "false_glints":
        markers = [_marker(index, 60 + 65 * index, 75 + 90 * (index % 2), 7) for index in range(4)]
        effects.update(glints=14, streaks=5, noise_sigma=3.0)

    elif name == "dropout_blink":
        for marker_id in range(8):
            dropped = ((frame_index + marker_id * 7) % (17 + marker_id % 3)) in (0, 1, 2)
            markers.append(
                _marker(
                    marker_id,
                    42 + (marker_id % 4) * 78,
                    75 + (marker_id // 4) * 90,
                    7,
                    intensity=18 if dropped else 250,
                )
            )

    elif name == "dense_swarm":
        for marker_id in range(24):
            column, row = marker_id % 6, marker_id // 6
            phase = marker_id * 1.37
            markers.append(
                _marker(
                    marker_id,
                    28 + column * 53 + 12 * sin(2 * pi * t + phase),
                    28 + row * 61 + 10 * cos(2 * pi * t * 1.2 + phase),
                    3.5 + (marker_id % 2),
                )
            )

    elif name == "mixed_stress":
        markers = [
            _marker(0, 35 + 250 * t, 48, 6),
            MarkerState(1, 80 + 170 * t, 104 + 20 * wave, 11, 5, 130 * t, 245),
            _marker(2, 245 - 160 * t, 160, 9),
            _marker(3, 70 + 180 * t, 205, 5, intensity=205 + 48 * wave),
            _marker(4, 160, 120, 10),
        ]
        occluders = [("rect", 145, 82, 178, 158), ("circle", int(310 - 280 * t), 160, 18)]
        effects.update(
            motion_blur=(7 + int(5 * abs(wave)), 4 * wave),
            gaussian_blur=1.2,
            noise_sigma=9.0,
            hot_pixels=25,
            glints=8,
            gradient=85,
        )
    else:
        raise KeyError(f"Unknown scenario {name!r}")

    return markers, occluders, effects


def _ellipse_mask(width: int, height: int, marker: MarkerState) -> np.ndarray:
    mask = np.zeros((height, width), dtype=np.uint8)
    shift = 4
    cv2.ellipse(
        mask,
        (round(marker.x * (1 << shift)), round(marker.y * (1 << shift))),
        (max(1, round(marker.radius_x * (1 << shift))), max(1, round(marker.radius_y * (1 << shift)))),
        marker.angle_deg,
        0,
        360,
        255,
        -1,
        lineType=cv2.LINE_AA,
        shift=shift,
    )
    return mask


def _motion_kernel(length: int, slope: float) -> np.ndarray:
    length = max(1, length | 1)
    kernel = np.zeros((length, length), dtype=np.float32)
    center = (length - 1) / 2
    for index in range(length):
        y = int(round(center + slope * (index - center) / max(1, length - 1)))
        if 0 <= y < length:
            kernel[y, index] = 1.0
    total = float(kernel.sum())
    return kernel / total if total else np.eye(1, dtype=np.float32)


def render_frame(
    scenario: Scenario,
    frame_index: int,
    frame_count: int = 72,
    width: int = 320,
    height: int = 240,
    seed: int = 20260807,
) -> tuple[np.ndarray, dict]:
    markers, occluders, effects = _scenario_state(scenario.name, frame_index, frame_count, width, height)
    rng = np.random.default_rng(seed + frame_index + 1009 * SCENARIOS.index(scenario))

    y_grid, x_grid = np.mgrid[0:height, 0:width]
    frame = np.full((height, width), 12.0, dtype=np.float32)
    if "gradient" in effects:
        strength = effects["gradient"]
        frame += strength * (0.65 * x_grid / max(1, width - 1) + 0.35 * y_grid / max(1, height - 1))
    if "vignette" in effects:
        nx = (x_grid - width / 2) / (width / 2)
        ny = (y_grid - height / 2) / (height / 2)
        frame -= effects["vignette"] * np.clip(nx * nx + ny * ny, 0, 1)

    marker_masks: dict[int, np.ndarray] = {}
    for marker in markers:
        mask = _ellipse_mask(width, height, marker)
        marker_masks[marker.marker_id] = mask
        alpha = mask.astype(np.float32) / 255.0
        frame = np.maximum(frame, marker.intensity * alpha + 12.0 * (1.0 - alpha))

    if effects.get("bloom", 0) > 0:
        sigma = float(effects["bloom"])
        bloom = cv2.GaussianBlur(np.maximum(frame - 160, 0), (0, 0), sigmaX=sigma)
        frame += 0.42 * bloom

    if effects.get("glints", 0):
        for _ in range(int(effects["glints"])):
            x, y = int(rng.integers(0, width)), int(rng.integers(0, height))
            radius = int(rng.integers(1, 4))
            cv2.circle(frame, (x, y), radius, float(rng.integers(225, 256)), -1, cv2.LINE_AA)
    if effects.get("streaks", 0):
        for _ in range(int(effects["streaks"])):
            x, y = int(rng.integers(0, width)), int(rng.integers(0, height))
            dx, dy = int(rng.integers(-14, 15)), int(rng.integers(-5, 6))
            cv2.line(frame, (x, y), (x + dx, y + dy), float(rng.integers(225, 256)), 2, cv2.LINE_AA)

    occlusion_mask = np.zeros((height, width), dtype=np.uint8)
    for occluder in occluders:
        if occluder[0] == "rect":
            _, x0, y0, x1, y1 = occluder
            cv2.rectangle(occlusion_mask, (x0, y0), (x1, y1), 255, -1)
        elif occluder[0] == "circle":
            _, x, y, radius = occluder
            cv2.circle(occlusion_mask, (x, y), radius, 255, -1, cv2.LINE_AA)
    frame[occlusion_mask >= 128] = 8.0

    if "motion_blur" in effects:
        length, slope = effects["motion_blur"]
        frame = cv2.filter2D(frame, -1, _motion_kernel(int(length), float(slope)), borderType=cv2.BORDER_REPLICATE)
    if effects.get("gaussian_blur", 0) > 0:
        sigma = float(effects["gaussian_blur"])
        frame = cv2.GaussianBlur(frame, (0, 0), sigmaX=sigma)
    if effects.get("poisson"):
        frame = rng.poisson(np.clip(frame, 0, 255)).astype(np.float32)
    if effects.get("noise_sigma", 0) > 0:
        frame += rng.normal(0, effects["noise_sigma"], frame.shape)
    if effects.get("hot_pixels", 0):
        for _ in range(int(effects["hot_pixels"])):
            frame[int(rng.integers(0, height)), int(rng.integers(0, width))] = 255

    frame = np.clip(frame, 0, 255).astype(np.uint8)
    truth_markers = []
    for marker in markers:
        mask = marker_masks[marker.marker_id] >= 128
        visible = mask & (occlusion_mask < 128) & (marker.intensity >= 220)
        ideal_area = max(1.0, pi * marker.radius_x * marker.radius_y)
        truth_markers.append(
            {
                **asdict(marker),
                "visible_fraction": float(np.count_nonzero(visible) / ideal_area),
                "geometric_visible_fraction": float(np.count_nonzero(mask & (occlusion_mask < 128)) / ideal_area),
            }
        )

    truth = {
        "scenario": scenario.name,
        "description": scenario.description,
        "frame": frame_index,
        "markers": truth_markers,
        "effects": effects,
    }
    return cv2.cvtColor(frame, cv2.COLOR_GRAY2BGR), truth
