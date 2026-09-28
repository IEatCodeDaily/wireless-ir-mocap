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

import rerun as rr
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


def world_view(name, **kw):
    # World is millimetres, Z up (calibrator/board frame): 100 mm grid on the floor.
    return rrb.Spatial3DView(
        origin="/world", name=name,
        line_grid=rrb.LineGrid3D(visible=True, spacing=100.0, plane=rr.components.Plane3D.XY, color=[90, 100, 120, 160]),
        background=[16, 18, 24],  # dark: the default light gradient hides the grid and white rays
        # Default eye for a ~2 m rig around the origin; the user orbits from there.
        eye_controls=rrb.EyeControls3D(kind=rrb.Eye3DKind.Orbital, eye_up=[0, 0, 1],
                                       position=[0, -3000, 2500], look_target=[0, 0, 300]),
        **kw,
    )


def series(name, *paths, **kw):
    return rrb.TimeSeriesView(origin="/", contents=list(paths), name=name,
                              plot_legend=rrb.PlotLegend(corner="LeftTop"), **kw)


def tracking_layout():
    """Answer, then why: 3D scene big on the left, each camera's centroids
    under it, and on the right one question per chart, each in one unit.

    The old grid gave 11 equal tiles and put every estimator scalar (a 0-1
    yield, a 0-3 reject code, mm residuals, a ray count) on one axis, where
    the small ones read as flat zero. frame_recorder.rs owns the entity paths.
    """
    scene = rrb.Tabs(
        world_view("Live"),
        # Just the objects (axes, origin, heading) and the camera frustums.
        world_view("Objects", contents=["/world/bodies/**", "/world/cameras/**", "- /world/cameras/*/centroids"]),
        # Tracks only, last 2 s on the capture timeline: where things went.
        world_view("Trails 2 s", contents=["/world/tracks/**", "/world/bodies/**", "/world/cameras/**"],
                   time_ranges=[rr.VisibleTimeRange("tick", start=rrb.TimeRangeBoundary.cursor_relative(seconds=-2.0),
                                                    end=rrb.TimeRangeBoundary.cursor_relative())]),
    )
    cams = rrb.Grid(*[rrb.Spatial2DView(origin=f"/world/cameras/node{n}", name=f"cam {n}") for n in range(4)],
                    grid_columns=2, name="Cameras")
    health = rrb.Vertical(
        series("Blobs per camera", "/camera/marker_count/**"),
        # Residual vs its gate on one mm axis: a near-miss is visible before it becomes a reject.
        series("Ray miss vs gate (mm)", "/estimator/max_residual_mm", "/estimator/gate_mm", "/track/jump_mm"),
        rrb.Tabs(
            series("Quorum", "/estimator/quorum_yield", axis_y=rrb.ScalarAxis(range=(0.0, 1.05))),  # 0-1
            series("Reject reason", "/estimator/rejected", "/track/reset"),  # 0 ok · 1 quorum · 2 no intersection · 3 gate
            series("Rays", "/estimator/ray_count", "/estimator/min_cameras"),
            series("Quality", "/tracks/quality/**"),
            series("Late", "/estimator/late_observations"),
        ),
        name="Health",
    )
    # Right column tabs: health charts, or the 4 camera views big enough to read blobs.
    return rrb.Horizontal(scene, rrb.Tabs(health, cams), column_shares=[3, 2])


def build(source: str) -> rrb.Blueprint:
    layout = tracking_layout() if source == "tracking" else rrb.Grid(*camera_views())
    return rrb.Blueprint(
        layout,
        # The operator picks the recording in the Studio list, so the viewer's
        # own selection panel is noise; the time panel is the scrub control and
        # stays.
        rrb.BlueprintPanel(state="collapsed"),
        rrb.SelectionPanel(state="collapsed"),
        # `tick` = seconds from the first capture; `trigger` is raw microsecond slot ids.
        rrb.TimePanel(state="expanded", timeline="tick"),
    )


def main() -> None:
    OUT_DIR.mkdir(parents=True, exist_ok=True)
    for source, app_id in APP_IDS.items():
        path = OUT_DIR / f"{source}.rbl"
        build(source).save(app_id, str(path))
        print(f"{path}  ({path.stat().st_size} bytes, app_id={app_id})")


if __name__ == "__main__":
    main()
