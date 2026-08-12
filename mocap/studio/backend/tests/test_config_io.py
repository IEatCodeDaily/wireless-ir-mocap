"""Tests for config_io.py — schema-exact round-trip of the host JSON configs.

Writes an intrinsic entry, reads it back, and verifies it loads correctly
via the exact shape irtracking.params expects. Uses a temp config dir so
the real config/ isn't touched.
"""
import json
import os
import tempfile
from pathlib import Path

import pytest

from unittest.mock import patch


@pytest.fixture
def temp_config():
    """Patch config_io module to use a temp directory.

    Uses an explicit temp dir under the repo to avoid the Windows
    C:\\Users\\...\\Temp permission issue that pytest's tmp_path hits here.
    """
    # Create a temp dir we definitely can write to (next to the tests).
    base = Path(__file__).resolve().parent / "_tmp_config_test"
    base.mkdir(exist_ok=True)
    config_dir = base / "config"
    config_dir.mkdir(exist_ok=True)

    import mocap_studio.config_io as cio
    patches = [
        patch.object(cio, "INTRINSIC_FILE", config_dir / "camera-intrinsic.json"),
        patch.object(cio, "EXTRINSIC_FILE", config_dir / "camera-extrinsic.json"),
        patch.object(cio, "OBJECTS_FILE", config_dir / "objects.json"),
    ]
    for p in patches:
        p.start()
    yield config_dir
    for p in patches:
        p.stop()
    # cleanup
    import shutil
    shutil.rmtree(base, ignore_errors=True)


class TestIntrinsicRoundTrip:
    def test_upsert_then_read(self, temp_config):
        from mocap_studio import config_io
        K = [[540.0, 0.0, 320.0], [0.0, 540.0, 240.0], [0.0, 0.0, 1.0]]
        dist = [-0.1, 0.14, 0.0, 0.0, 0.0]
        config_io.upsert_intrinsic(0, K, dist, rotation=0)

        data = config_io.read_intrinsics()
        assert len(data) == 1
        entry = data[0]
        assert entry["camera_id"] == 0
        assert entry["intrinsic_matrix"] == K
        assert entry["distortion_coef"] == dist
        assert entry["rotation"] == 0

    def test_upsert_replaces_existing(self, temp_config):
        from mocap_studio import config_io
        K1 = [[500.0, 0, 320.0], [0, 500.0, 240.0], [0, 0, 1.0]]
        K2 = [[550.0, 0, 330.0], [0, 550.0, 250.0], [0, 0, 1.0]]
        dist = [-0.1, 0.14, 0, 0, 0]

        config_io.upsert_intrinsic(1, K1, dist)
        config_io.upsert_intrinsic(1, K2, dist)  # same camera_id → replace

        data = config_io.read_intrinsics()
        assert len(data) == 1  # not duplicated
        assert data[0]["intrinsic_matrix"] == K2

    def test_multiple_cameras(self, temp_config):
        from mocap_studio import config_io
        K = [[540.0, 0, 320.0], [0, 540.0, 240.0], [0, 0, 1.0]]
        dist = [-0.1, 0.14, 0, 0, 0]
        for cid in range(4):
            config_io.upsert_intrinsic(cid, K, dist)
        data = config_io.read_intrinsics()
        assert len(data) == 4
        ids = sorted(e["camera_id"] for e in data)
        assert ids == [0, 1, 2, 3]

    def test_schema_matches_irtracking(self, temp_config):
        """The written JSON must be loadable by irtracking.params.IntrinsicParams."""
        from mocap_studio import config_io
        K = [[539.36, 0.0, 344.26], [0.0, 539.51, 242.51], [0.0, 0.0, 1.0]]
        dist = [-0.1046, 0.1401, 0.0, 0.0, 0.0]
        config_io.upsert_intrinsic(0, K, dist, rotation=0)

        # Simulate what irtracking.params does (from_dict).
        import numpy as np
        data = config_io.read_intrinsics()[0]
        matrix = np.array(data["intrinsic_matrix"], dtype=np.float64)
        distortion = np.array(data["distortion_coef"], dtype=np.float64)
        assert matrix.shape == (3, 3)
        assert distortion.shape == (5,)
        assert matrix[0, 0] == 539.36
        assert distortion[0] == -0.1046


class TestExtrinsicRoundTrip:
    def test_upsert_then_read(self, temp_config):
        from mocap_studio import config_io
        R = [[1, 0, 0], [0, 1, 0], [0, 0, 1]]
        t = [100.0, 200.0, 3000.0]
        config_io.upsert_extrinsic(0, R, t)

        data = config_io.read_extrinsics()
        assert len(data) == 1
        assert data[0]["camera_id"] == 0
        assert data[0]["R"] == R
        assert data[0]["t"] == t
