#!/usr/bin/env python3
"""Generate the Rerun blueprint the Studio viewer loads beside a recording.

Without a blueprint Rerun auto-creates one view per ENTITY LEAF, so
camera/skew_us/node0 .. node3 land in four separate tiles and the spread
between nodes - the actual sync quality - has to be compared by eye across
panels. The whole point of the metric-first entity layout is one chart per
metric with every node as a series, and only a blueprint expresses that.

The layout is fixed, so this is generated once and served as a static file
rather than rebuilt per recording. Re-run it if the stream set changes.

    py -3.12 mocap/scripts/make_preview_blueprint.py
"""

from pathlib import Path

import rerun.blueprint as rrb

# Application id must match the recording's, or the viewer ignores the
# blueprint. The Rust recorder maps source -> a static id (frame_recorder.rs).
APP_IDS = {
    "preview": "mocap_preview",
    "tracking": "mocap_tracking",
    "intrinsic": "mocap_intrinsic",
    "extrinsic": "mocap_extrinsic",
}

# One chart per metric. `camera/skew_us/**` picks up every node under it, so
# nodes join and leave the fleet without touching this file.
CAMERA_METRICS = ["capture_us", "skew_us", "bytes", "sequence", "tick_us"]

OUT_DIR = Path(__file__).resolve().parents[1] / "studio" / "frontend" / "public" / "blueprints"


def camera_views():
    """Per-metric time series, plus one image view per node.

    Images are the exception to the merge: they do not share an axis, so each
    node keeps its own tile. Four nodes is the current fleet; extra nodes fall
    back to Rerun's own handling rather than silently vanishing.
    """
    views = [
        rrb.TimeSeriesView(origin=f"/camera/{metric}", name=metric)
        for metric in CAMERA_METRICS
    ]
    views += [
        rrb.Spatial2DView(origin=f"/camera/image/node{n}", name=f"node{n}")
        for n in range(4)
    ]
    return views


def tracking_views():
    """World 3D (rig frustums, tracks, rays) + each camera's image plane.

    frame_recorder.rs logs the rig as Pinhole + Transform3D at
    world/cameras/nodeN with centroids beneath it, so a 2D view rooted there
    shows that camera's centroids in its own pixel frame.
    """
    views = [rrb.Spatial3DView(origin="/world", name="world")]
    views += [
        rrb.Spatial2DView(origin=f"/world/cameras/node{n}", name=f"node{n}")
        for n in range(4)
    ]
    views += [
        rrb.TimeSeriesView(origin=f"/tracks/{metric}", name=metric)
        for metric in ("quality", "hits")
    ]
    views += [
        rrb.TimeSeriesView(origin="/estimator", name="estimator"),
        rrb.TimeSeriesView(origin="/camera/marker_count", name="marker_count"),
    ]
    return views


def build(source: str) -> rrb.Blueprint:
    views = tracking_views() if source == "tracking" else camera_views()
    return rrb.Blueprint(
        rrb.Grid(*views),
        # The operator picks the recording in the Studio list, so the viewer's
        # own selection panel is noise; the time panel is the scrub control and
        # stays.
        rrb.BlueprintPanel(state="collapsed"),
        rrb.SelectionPanel(state="collapsed"),
        rrb.TimePanel(state="expanded"),
    )


def main() -> None:
    OUT_DIR.mkdir(parents=True, exist_ok=True)
    for source, app_id in APP_IDS.items():
        path = OUT_DIR / f"{source}.rbl"
        build(source).save(app_id, str(path))
        print(f"{path}  ({path.stat().st_size} bytes, app_id={app_id})")


if __name__ == "__main__":
    main()
