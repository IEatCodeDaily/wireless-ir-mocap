"""config.py — resolve paths to the mocap config directory.

The studio backend reads/writes the host-side JSON configs that the
irtracking pipeline consumes. These live at `code/mocap/config/`.
"""
from __future__ import annotations

from pathlib import Path

# This file lives at studio/backend/mocap_studio/config.py.
# config/ is at code/mocap/config/, which is 3 levels up:
# mocap_studio -> backend -> studio -> mocap
_BACKEND_PKG = Path(__file__).resolve().parent
_REPO_ROOT = _BACKEND_PKG.parents[3]  # code/mocap/

CONFIG_DIR = _REPO_ROOT / "config"

INTRINSIC_FILE = CONFIG_DIR / "camera-intrinsic.json"
EXTRINSIC_FILE = CONFIG_DIR / "camera-extrinsic.json"
OBJECTS_FILE = CONFIG_DIR / "objects.json"


def ensure_config_dir() -> Path:
    """Create the config dir if missing (first run on a fresh checkout)."""
    CONFIG_DIR.mkdir(parents=True, exist_ok=True)
    return CONFIG_DIR
