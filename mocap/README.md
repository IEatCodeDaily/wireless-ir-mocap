# Offline tracking and Mocap Studio

Reviewed 5 September 2026. `irtracking/` is the offline Python library; `studio/server/` and `studio/frontend/` implement the current standalone Studio. The former `studio/backend` FastAPI package no longer exists. The old `sim_crossmatch_test.py` and `sim_kalman_test.py` still import it and fail; use the current benchmark scripts and record that migration gap.

## Python environment

The manifest targets Python 3.10. Install the project and the optional dev dependency group with Poetry, for example `poetry install --with dev`, or create a separate interpreter environment and install the required analysis packages plus pytest. The existing local `.venv` is a WSL/Linux environment and cannot be launched as `.venv/Scripts/python.exe` from Windows.

Run `python -m pytest tests -ra` from this directory. The pytest path is now the actual package root (`.`). The audit installed pytest in the existing WSL environment, corrected obsolete fixtures, replaced empty old-package tests with real capture/reconstruction checks, and made the None-guard regression discoverable. The new bright-spot test intentionally remains failing evidence of a detector defect; see [testing](../docs/TESTING.md).

For scripts launched as files, use `PYTHONPATH=.` (PowerShell: `$env:PYTHONPATH='.'`) or install the package. Full experimental matrices can take substantially longer than unit tests. Never overwrite the historical result corpus with a fresh run.

## Experiments

Current drivers live in `scripts/`: centroid and occlusion simulation, multirate fusion/ablation, resolution-area sensitivity, sensor-mode Pareto, OV9281 tradeoffs, mixed-sensor cost benefit, known-association comparison and anonymous-marker comparison. Their historical notes and result JSON/CSV files live in the thesis workspace at `E:/OneDrive/College/Thesis v2/docs/notes` and `experiments/outputs`.

The old async simulations remain comparison evidence. They do not establish the behavior of the native Rust estimator or the physical camera array. Correct-association trials, anonymous-marker trials, sensor specification assumptions and measured hardware timings must stay separately labeled.

## Studio

Follow the [repository setup](../README.md). Runtime calibration uses `studio/server/tools/calibrate_intrinsics.py` and `solve_extrinsics.py`; the current extrinsic solver uses a common static checkerboard with per-camera solvePnP. The more elaborate continuous-time moving-marker calibration remains offline.

`scripts/mcap_to_rerun.py` converts MCAP observations to a derived Rerun recording. MCAP is authoritative; capture timestamps remain node-local unless a separately validated mapping is provided. A position visualization is not evidence of orientation estimation or physical accuracy.
