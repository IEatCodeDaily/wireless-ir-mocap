"""config_io.py — schema-exact read/write of the host-side JSON configs.

These are the files the irtracking pipeline loads via
`irtracking/params.py` `CameraParamsManager`. Schemas verified against
`IntrinsicParams.from_dict` / `ExtrinsicParams.from_dict` (params.py:14-43):

  camera-intrinsic.json:
    [{ camera_id: int,
       intrinsic_matrix: [[fx,0,cx],[0,fy,cy],[0,0,1]],
       distortion_coef:  [k1,k2,p1,p2,k3],   # 5-vector
       rotation: int }]

  camera-extrinsic.json:
    [{ camera_id: int,
       R: [[..3x3..]],
       t: [x,y,z] }]

  objects.json (read-only in v1):
    [{ name, type, dimensions, metadata:{units}, points:[[..]] }]

Writes preserve formatting (indent=4) to match the existing files and keep
git diffs clean.
"""
from __future__ import annotations

import json
import logging
from pathlib import Path
from typing import Optional

from .config import EXTRINSIC_FILE, INTRINSIC_FILE, OBJECTS_FILE

logger = logging.getLogger(__name__)


def _read(path: Path) -> list[dict]:
    if not path.exists():
        return []
    with path.open("r", encoding="utf-8") as f:
        return json.load(f)


def _write(path: Path, data: list[dict]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("w", encoding="utf-8") as f:
        json.dump(data, f, indent=4)
        f.write("\n")


# ---- intrinsics ---------------------------------------------------------

def read_intrinsics() -> list[dict]:
    return _read(INTRINSIC_FILE)


def upsert_intrinsic(camera_id: int, matrix3x3: list[list[float]],
                     dist5: list[float], rotation: int = 0) -> None:
    """Replace (or append) the entry for `camera_id`.

    Ensures the 3x3 matrix and 5-coef distortion are stored in the exact
    shape irtracking expects.
    """
    assert len(matrix3x3) == 3 and all(len(r) == 3 for r in matrix3x3), \
        "intrinsic_matrix must be 3x3"
    assert len(dist5) == 5, "distortion_coef must have 5 elements"
    data = _read(INTRINSIC_FILE)
    entry = {
        "camera_id": int(camera_id),
        "intrinsic_matrix": [[float(v) for v in row] for row in matrix3x3],
        "distortion_coef": [float(v) for v in dist5],
        "rotation": int(rotation),
    }
    # Replace existing entry with same camera_id, else append.
    for i, e in enumerate(data):
        if e.get("camera_id") == camera_id:
            data[i] = entry
            break
    else:
        data.append(entry)
    _write(INTRINSIC_FILE, data)
    logger.info("wrote intrinsic for camera_id=%d to %s", camera_id, INTRINSIC_FILE)


def get_intrinsic(camera_id: int) -> Optional[dict]:
    for e in _read(INTRINSIC_FILE):
        if e.get("camera_id") == camera_id:
            return e
    return None


# ---- extrinsics ---------------------------------------------------------

def read_extrinsics() -> list[dict]:
    return _read(EXTRINSIC_FILE)


def upsert_extrinsic(camera_id: int, R: list[list[float]],
                     t: list[float]) -> None:
    assert len(R) == 3 and all(len(r) == 3 for r in R), "R must be 3x3"
    assert len(t) == 3, "t must be 3-vector"
    data = _read(EXTRINSIC_FILE)
    entry = {
        "camera_id": int(camera_id),
        "R": [[float(v) for v in row] for row in R],
        "t": [float(v) for v in t],
    }
    for i, e in enumerate(data):
        if e.get("camera_id") == camera_id:
            data[i] = entry
            break
    else:
        data.append(entry)
    _write(EXTRINSIC_FILE, data)
    logger.info("wrote extrinsic for camera_id=%d to %s", camera_id, EXTRINSIC_FILE)


# ---- objects (read-only for v1) -----------------------------------------

def read_objects() -> list[dict]:
    return _read(OBJECTS_FILE)
