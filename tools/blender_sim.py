# Render a checkerboard from several cameras with known poses (Blender CLI).
#
# Purpose: exercise the full extrinsic pipeline without the physical rig. Four
# virtual cameras look at one shared board; Blender renders what each would see.
# The solver then recovers each camera's pose from its image alone, and the test
# compares recovered poses against the truth Blender rendered with.
#
# Run:
#   blender -b -P blender_sim.py -- --out E:/.../blender-sim [--engine blender_4.3]
#
# Writes per camera:
#   cam<N>.png            the render (OpenCV-readable)
#   cam<N>_truth.json     K (3x3), R (3x3), t (3x1) in OpenCV convention
# and sim_manifest.json describing the board.

import bpy
import json
import math
import os
import sys

# OpenCV convention: X right, Y down, Z into the scene. Blender: X right,
# Y out of screen, Z up. A camera placed by (location, rotation) below looks at
# the board origin; the JSON emitted here uses the SAME convention the Rust
# solver expects, so no hand-conversion happens outside this file.


def parse_args():
    argv = sys.argv
    argv = argv[argv.index("--") + 1:] if "--" in argv else []
    out = "blender-sim"
    if "--out" in argv:
        out = argv[argv.index("--out") + 1]
    return out


def clear_scene():
    bpy.ops.wm.read_factory_settings(use_empty=True)


def add_board(cols, rows, square_m):
    """One flat plane carrying a generated checker texture, plus an asymmetry
    marker.

    Building the board from individual plane objects looked right in a render
    but failed detection ("no full 8x6 checkerboard"): adjacent planes leave
    hairline seams and coplanar z-fighting, so the squares are not the clean
    contiguous quads findChessboardCornersSB expects. A single plane with a
    procedural checker texture has no seams.

    Note the convention: `cols`/`rows` are INNER corners, so the physical board
    needs cols+1 by rows+1 squares.

    A plain checkerboard is rotationally symmetric, so a detector cannot tell
    corner (0,0) from corner (cols-1,rows-1) - both reproject identically and
    the resulting poses differ by a 180 deg in-plane rotation. That is a real
    property of the target, not a solver bug, and it cannot be resolved from
    the images. The marker below breaks the symmetry so the board has a
    well-defined origin.
    """
    squares_x, squares_y = cols + 1, rows + 1
    width = squares_x * square_m
    height = squares_y * square_m
    # primitive_plane_add(size=S) already produces an S x S plane, so scale is
    # the full width, not half of it. Using width/2 here made the board half its
    # intended size, which the solver correctly read back as every camera being
    # ~2x too far away (measured ratios 1.99-2.16).
    bpy.ops.mesh.primitive_plane_add(size=1.0, location=(0, 0, 0))
    plane = bpy.context.object
    plane.scale = (width, height, 1.0)

    mat = bpy.data.materials.new("board")
    mat.use_nodes = True
    nodes = mat.node_tree.nodes
    links = mat.node_tree.links
    bsdf = nodes["Principled BSDF"]
    bsdf.inputs["Roughness"].default_value = 0.9
    if "Specular IOR Level" in bsdf.inputs:
        bsdf.inputs["Specular IOR Level"].default_value = 0.0

    checker = nodes.new("ShaderNodeTexChecker")
    # Checker scale counts squares across the LONGER UV axis; the plane's UVs
    # span 0..1 in both directions, so scale by the square count per axis.
    checker.inputs["Scale"].default_value = float(squares_x)
    checker.inputs["Color1"].default_value = (0.95, 0.95, 0.95, 1)
    checker.inputs["Color2"].default_value = (0.02, 0.02, 0.02, 1)

    mapping = nodes.new("ShaderNodeMapping")
    mapping.inputs["Scale"].default_value = (1.0, float(squares_y) / squares_x, 1.0)
    texcoord = nodes.new("ShaderNodeTexCoord")
    links.new(texcoord.outputs["UV"], mapping.inputs["Vector"])
    links.new(mapping.outputs["Vector"], checker.inputs["Vector"])
    links.new(checker.outputs["Color"], bsdf.inputs["Base Color"])
    plane.data.materials.append(mat)

    # Asymmetry marker: a small bright disc just outside one corner of the
    # grid. A plain checkerboard is rotationally symmetric, so corner (0,0) and
    # corner (cols-1,rows-1) are indistinguishable - both reproject at ~0.05 px
    # and both keep multi-view rays consistent, so NO amount of solver cleverness
    # can choose between them. Measured: with the correct labelling supplied the
    # rig recovers to 0.23 mm; without it the solver lands 656 mm out.
    # The marker sits off the board's active area so it cannot disturb corner
    # detection, and gives the solver an observable origin.
    marker_r = square_m * 0.35
    offset = square_m * 0.75
    bpy.ops.mesh.primitive_circle_add(
        radius=marker_r, fill_type='NGON',
        location=(-width / 2.0 + offset, -height / 2.0 + offset, 0.001))
    marker = bpy.context.object
    marker_mat = bpy.data.materials.new("marker")
    marker_mat.use_nodes = True
    m_bsdf = marker_mat.node_tree.nodes["Principled BSDF"]
    m_bsdf.inputs["Base Color"].default_value = (1.0, 0.1, 0.1, 1)
    m_bsdf.inputs["Roughness"].default_value = 0.9
    marker.data.materials.append(marker_mat)


def add_light():
    light = bpy.data.lights.new("sun", type='SUN')
    light.energy = 3.0
    obj = bpy.data.objects.new("sun", light)
    obj.rotation_euler = (math.radians(15), math.radians(-10), 0)
    bpy.context.collection.objects.link(obj)
    # read_factory_settings(use_empty=True) leaves scene.world as None, so the
    # world has to be created before its nodes can be touched.
    scene = bpy.context.scene
    if scene.world is None:
        scene.world = bpy.data.worlds.new("world")
    scene.world.use_nodes = True
    bg = scene.world.node_tree.nodes["Background"]
    bg.inputs[0].default_value = (0.05, 0.05, 0.05, 1)
    bg.inputs[1].default_value = 1.0


def add_camera(index, location, res):
    """Camera at `location`, aimed at the world origin.

    Hand-picked Euler angles do not reliably point at the board - three of four
    first-attempt renders were empty because the camera looked past it. Deriving
    the rotation from the direction vector is both shorter and correct: a
    Blender camera looks down its local -Z, so pointing -Z at the target and
    keeping +Y up is one quaternion.
    """
    import mathutils
    cam_data = bpy.data.cameras.new(f"cam{index}")
    cam_data.lens = 6.0           # wide, like the OV5640 modules
    cam_data.sensor_width = 3.6   # mm; typical for small modules
    obj = bpy.data.objects.new(f"cam{index}", cam_data)
    obj.location = location
    direction = mathutils.Vector((0.0, 0.0, 0.0)) - mathutils.Vector(location)
    obj.rotation_euler = direction.to_track_quat('-Z', 'Y').to_euler()
    bpy.context.collection.objects.link(obj)
    bpy.context.scene.camera = obj
    return obj


def intrinsics_json(obj, res_w, res_h):
    """K for this camera in pixel units, from Blender's focal length."""
    cam = obj.data
    f_px = res_w * cam.lens / cam.sensor_width
    return [[f_px, 0.0, res_w / 2],
            [0.0, f_px, res_h / 2],
            [0.0, 0.0, 1.0]]


def main():
    out = parse_args()
    os.makedirs(out, exist_ok=True)

    cols, rows = 8, 6
    square_m = 0.030
    res_w, res_h = 640, 480

    clear_scene()
    add_board(cols, rows, square_m)
    add_light()

    scene = bpy.context.scene
    scene.render.resolution_x = res_w
    scene.render.resolution_y = res_h
    scene.render.resolution_percentage = 100
    scene.render.image_settings.file_format = 'JPEG'
    # The Studio's solve endpoint accepts JPEG frames (that is what the nodes
    # send), so render JPEG directly rather than making every consumer convert.
    scene.render.image_settings.quality = 95
    # EEVEE's identifier changed across Blender versions ('BLENDER_EEVEE' in
    # 3.x/4.x, 'BLENDER_EEVEE_NEXT' in 4.2+/5.x). Pick whichever this build has
    # rather than hardcoding one and failing on the other.
    engines = scene.render.bl_rna.properties['engine'].enum_items.keys()
    for candidate in ('BLENDER_EEVEE_NEXT', 'BLENDER_EEVEE', 'CYCLES'):
        if candidate in engines:
            scene.render.engine = candidate
            break

    import mathutils  # noqa: F401  (used implicitly by matrix inversion)

    # Four cameras ringing the board at varied distances and heights, all aimed
    # at the origin. Distances suit a 270x210 mm board on a 6 mm lens: closer
    # than ~0.6 m and the board overflows the frame, which shows up as
    # "no full 8x6 checkerboard" rather than as a bad pose.
    poses = [
        (-0.30, -0.45, 0.85),
        ( 0.40, -0.50, 0.80),
        ( 0.20,  0.56, 0.76),
        (-0.44,  0.40, 0.90),
    ]
    manifest = {"cols": cols, "rows": rows, "square_mm": square_m * 1000,
                "images": []}

    for i, loc in enumerate(poses):
        obj = add_camera(i, loc, (res_w, res_h))
        scene.render.filepath = os.path.join(out, f"cam{i}.jpg")
        bpy.ops.render.render(write_still=True)

        # Truth pose, in the SOLVER's board frame, OpenCV convention.
        #
        # Two conventions must be reconciled or the comparison is silently off
        # by a constant:
        #  1. Axes: a Blender camera looks down -Z with +Y up; OpenCV looks down
        #     +Z with +Y down, i.e. cv = S * blender with S = diag(1,-1,-1).
        #  2. Origin: the solver puts the board origin at the FIRST INNER
        #     CORNER, while this scene centres the board on the world origin.
        #     Omitting this shifts every camera by the board's half-diagonal -
        #     measured here as exactly 129.0 mm on all four cameras.
        import numpy as np
        vm = obj.matrix_world.inverted()
        R = vm.to_3x3()
        t = vm.translation
        S = np.diag([1.0, -1.0, -1.0])
        R_cv = S @ np.array([[R[r][c] for c in range(3)] for r in range(3)])
        t_cv = S @ np.array([t.x, t.y, t.z])

        # Move the origin to the first inner corner: the inner corners are
        # centred on the world origin, so that corner is at -(half span).
        corner0 = np.array([-(cols - 1) * square_m / 2.0,
                            -(rows - 1) * square_m / 2.0,
                            0.0])
        t_cv = t_cv + R_cv @ corner0

        with open(os.path.join(out, f"cam{i}_truth.json"), "w") as fh:
            json.dump({
                "camera_id": i,
                "K": intrinsics_json(obj, res_w, res_h),
                "R": R_cv.tolist(),
                "t": t_cv.tolist(),
                "location_blender": list(loc),
            }, fh, indent=1)
        manifest["images"].append({"camera_id": i,
                                   "path": os.path.join(out, f"cam{i}.jpg")})

        # Self-check, in-process: does this exported pose actually describe the
        # image just rendered? Project the board's inner corners with the
        # exported R/t/K and confirm they land inside the frame and match the
        # board's rendered extent. Catching this here is the difference between
        # a five-minute fix and hours of blaming the solver.
        pts = []
        for r_i in range(rows):
            for c_i in range(cols):
                p = np.array([c_i * square_m * 1000.0,
                              r_i * square_m * 1000.0, 0.0])
                cam_pt = R_cv @ p + t_cv * 1000.0
                if cam_pt[2] <= 0:
                    continue
                K = intrinsics_json(obj, res_w, res_h)
                u = K[0][0] * cam_pt[0] / cam_pt[2] + K[0][2]
                v = K[1][1] * cam_pt[1] / cam_pt[2] + K[1][2]
                pts.append((u, v))
        if pts:
            us = [p[0] for p in pts]
            vs = [p[1] for p in pts]
            inside = sum(1 for u, v in pts
                         if 0 <= u < res_w and 0 <= v < res_h)
            print(f"  cam{i} truth self-check: {inside}/{len(pts)} corners in "
                  f"frame, u[{min(us):.0f},{max(us):.0f}] "
                  f"v[{min(vs):.0f},{max(vs):.0f}]")

    with open(os.path.join(out, "sim_manifest.json"), "w") as fh:
        json.dump(manifest, fh, indent=1)
    print(f"WROTE {len(manifest['images'])} renders to {out}")


main()
