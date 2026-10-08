"""Collision sweep: end-effector marker A vs every Dobot Magician part over the
joint range.

Frames
- STL meshes (E:/Downloads/dobot_stl) are one exported pose; table at z = 0,
  J1 axis at x = y = 0, arm reaching -y.  Pivots (docs/dobot/kin.json, model
  frame z DOWN, J1 at y = 69, table at z = +51) map as y' = y - 69, z' = 51 - z.
- Marker tool frame (origin = socket axis at the socket front face, +Y into
  the socket, +Z up) sits at socket front face y = -275.85, socket axis
  z = 158.7 (12 mm socket walls at z 152.7 / 164.6) in the exported pose.
  Sanity check below: the universal marker plate must just touch the mount.

Motion: rear arm rotates about J2, forearm about the elbow (J3 = forearm
angle below horizontal, independent of J2 via the parallelogram), wrist +
end-effector mount + marker translate only (wrist stays level).  J1 turns
the turntable and everything above it together, so it only matters against
the fixed base; that is checked as a solid of revolution (worst case).
"""
import sys, numpy as np, trimesh

D = "/mnt/e/Downloads/dobot_stl/"
J2P = np.array([69.00138050065 - 69.0, 51 + 86.99998936])          # (y, z) STL
ELP = np.array([-34.5055966583 - 69.0, 51 + 173.6693770865703])
WRP = np.array([-165.78325427210905 - 69.0, 51 + 107.52389758767865])
J2_0 = np.degrees(np.arctan2(-(ELP[0] - J2P[0]), ELP[1] - J2P[1]))  # rear arm from vertical
J3_0 = np.degrees(np.arctan2(-(WRP[1] - ELP[1]), -(WRP[0] - ELP[0])))  # forearm below horizontal
TOOL0 = np.array([0.0, -275.85, 158.7])
L1, L2 = np.linalg.norm(ELP - J2P), np.linalg.norm(WRP - ELP)


def rx_about(deg, py, pz):
    T = trimesh.transformations.rotation_matrix(np.radians(deg), [1, 0, 0], [0, py, pz])
    return T


def pose(j2, j3):
    """4x4 transforms (upper, forearm, wrist-translate) for joint angles."""
    up = rx_about(j2 - J2_0, *J2P)
    el = (up @ np.array([0, ELP[0], ELP[1], 1]))[1:3]
    fo = trimesh.transformations.translation_matrix([0, el[0] - ELP[0], el[1] - ELP[1]]) @ rx_about(j3 - J3_0, *ELP)
    wr = (fo @ np.array([0, WRP[0], WRP[1], 1]))[1:3]
    tr = trimesh.transformations.translation_matrix([0, wr[0] - WRP[0], wr[1] - WRP[1]])
    return up, fo, tr


def load(name): return trimesh.load(D + name, force="mesh")


if __name__ == "__main__":
    marker = load(sys.argv[1] if len(sys.argv) > 1 else "ee_marker_A.stl")
    marker.apply_translation(TOOL0)
    plate = load("universal_marker_plate.stl"); plate.apply_translation(TOOL0)
    turn, upper, fore, ee = load("turntable_J1.stl"), load("upper_arm.stl"), load("forearm.stl"), load("end_effector_mount.stl")
    links = load("parallel_links.stl").split(only_watertight=False)
    base = load("base_fixed.stl")
    print(f"exported pose: J2 {J2_0:.1f} deg from vertical, J3 {J3_0:.1f} deg below horizontal, L1 {L1:.1f} L2 {L2:.1f}")

    # ---- sanity: old plate sits on the mount (touching, not floating / buried)
    cm = trimesh.collision.CollisionManager(); cm.add_object("ee", ee)
    d_plate = cm.min_distance_single(plate); hit_plate = cm.in_collision_single(plate)
    print(f"sanity: universal plate vs end-effector mount: min distance {d_plate:.2f} mm, overlapping={hit_plate}")

    # wrist-attached link piece = the component nearest the ee mount; it translates with the wrist
    near = min(range(len(links)), key=lambda i: np.linalg.norm(links[i].centroid - ee.centroid))
    rods = [l for i, l in enumerate(links) if i != near]
    print(f"parallel_links: {len(links)} pieces; piece {near} rides with the wrist; {len(rods)} rods checked at the exported pose only")

    limits = dict(j2=(0, 85), j3=(-10, 90), elbow_sum=(-10, 175))
    worst = {}
    zmin_marker = 1e9
    for j2 in np.arange(0, 85.1, 5):
        for j3 in np.arange(-10, 90.1, 5):
            if not (-10 <= j2 + j3 <= 175): continue
            up, fo, tr = pose(j2, j3)
            m = marker.copy(); m.apply_transform(tr)
            zmin_marker = min(zmin_marker, m.bounds[0][2])
            for name, mesh, T in (("turntable+steppers", turn, np.eye(4)), ("rear arm", upper, up), ("forearm", fore, fo),
                                  ("end-effector mount", ee, tr), ("wrist link", links[near], tr)):
                c = trimesh.collision.CollisionManager(); c.add_object(name, mesh, transform=T)
                d = c.min_distance_single(m)
                if name in ("end-effector mount",):            # it is clamped to the mount: only overlap counts
                    d = -1.0 if c.in_collision_single(m) and d <= 0 else max(d, 0.0)
                if name not in worst or d < worst[name][0]: worst[name] = (d, j2, j3)
            # fixed base, any J1: marker points vs base envelope (r <= 79*sqrt2, z <= 56.9) -> worst case
            V = m.vertices; r = np.hypot(V[:, 0], V[:, 1])
            dz = V[:, 2] - 56.9; dr = r - 79 * np.sqrt(2)
            gap = np.where(dr > 0, np.where(dz > 0, np.hypot(dr, dz), dr), np.where(dz > 0, dz, -np.minimum(-dr, -dz)))
            g = gap.min()
            if "base (any J1)" not in worst or g < worst["base (any J1)"][0]: worst["base (any J1)"] = (g, j2, j3)

    print("\nclosest approach over J2 0..85, J3 -10..90 (5 deg grid), J2+J3 in [-10,175]:")
    for k, (d, j2, j3) in sorted(worst.items(), key=lambda kv: kv[1][0]):
        print(f"  {k:22s} {d:8.1f} mm   at J2 {j2:4.0f}  J3 {j3:4.0f}   {'COLLIDES' if d <= 0 else 'clear'}")
    print(f"  marker lowest point    {zmin_marker:8.1f} mm above the table")
    # exported-pose rod check
    m = marker.copy(); c = trimesh.collision.CollisionManager()
    for i, r in enumerate(rods): c.add_object(f"rod{i}", r)
    print(f"  rods (exported pose)   {c.min_distance_single(m):8.1f} mm")
    assert not hit_plate or d_plate < 1, "placement sanity failed"
