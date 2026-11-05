"""check_marker_B.py - asserts requirements 1-5 of ee_marker_B (round 5: UNCHANGED universal-plate block + extended wrap walls,
STEP B-rep verification, both tool registrations; the plate block is exempt from clearance (stock-proven), NEW features are not;
moving tool parts >= 6 mm, fixed tool housing >= 3 mm, arm >= 5 mm, LED margin >= 25 / spacing >= 65, mass <= 40 g, f1 >= 40 Hz, tip <= 0.1 mm, integrity gate).
Inputs: files in this folder + /mnt/e/Downloads/dobot_stl/*.stl (read-only).
Run:  .venv/bin/python check_marker_B.py | tee check_output.txt
All coordinates in the tool-socket frame unless stated (arm STL = tool frame + TOOL0).
"""
import sys, os, json, math, subprocess, numpy as np, trimesh
HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.normpath(os.path.join(HERE, "..", "..")))          # docs/dobot
from ee_collision_sweep import pose, load, TOOL0, J3_0                       # same kinematics as marker A's check
from ee_layout import score, subset_margin, TOL

MARGIN = 6.0          # MOVING tool parts (rotate with J4, jaws, cup, pen below the bracket): round 4c
MARGIN_FIXED = 3.0    # FIXED tool housing mated to the socket face (servo module / pen holder): round 4c ruling
MARGIN_ARM = 5.0      # forearm + moving arm links, wherever the bare bracket is clear
ENV = [[-14.5, -2.5, -18.17], [14.5, 21.5, -7.17]]                           # plate block envelope (ee_marker_A.scad)
fails = []
def check(ok, msg):
    print(("  PASS " if ok else "  FAIL ") + msg)
    if not ok: fails.append(msg)

def tl(path):                                                                  # local mesh in tool frame
    return trimesh.load(os.path.join(HERE, path), force="mesh")
def to_arm(m):
    m = m.copy(); m.apply_translation(TOOL0); return m

printed = tl("ee_marker_B.stl")                                              # one printed part
hw = tl("ee_marker_B_hardware.stl")                                          # M4 head + 2 washers + 4 LEDs
shank = tl("ee_marker_B_screw_shank.stl")                                    # M4x10 shank (threads in, touches the stub)
screw = trimesh.util.concatenate([shank] + [c for c in hw.split(only_watertight=False) if abs(c.centroid[0]) < 1 and abs(c.centroid[1] - 10) < 1])
marker = trimesh.util.concatenate([printed, hw])
plate = tl("mount/universal_marker_plate.stl")
blk = trimesh.boolean.intersection([plate, trimesh.creation.box(bounds=ENV)], engine="manifold")   # the original block
new = trimesh.boolean.difference([printed, blk], engine="manifold")         # every NEW feature (walls, frame, tubes)
new_hw = trimesh.util.concatenate([new, hw])                                  # + screw head stack + LEDs
print(f"  printed {printed.volume:.0f} mm3 = original plate block {blk.volume:.0f} + new features {new.volume:.0f} mm3")
leds = json.load(open(os.path.join(HERE, "ee_marker_B_leds.json")))["leds_dome_centre"]
P = [leds[k] for k in sorted(leds)]

print("== geometry sanity")
check(printed.is_watertight and printed.volume > 0, f"printed part is one closed solid (watertight={printed.is_watertight}, bodies {len(printed.split())}, vol {printed.volume/1000:.2f} cm3)")
check(len(printed.split()) == 1, "printed part is a single connected body")
fp = marker.bounds
print(f"  marker footprint (tool frame): x {fp[0][0]:.1f}..{fp[1][0]:.1f}  y {fp[0][1]:.1f}..{fp[1][1]:.1f}  z {fp[0][2]:.1f}..{fp[1][2]:.1f}")
check(fp[1][0] - fp[0][0] <= 200 and fp[1][1] - fp[0][1] <= 150, "footprint <= 200 x 150 mm")

print("== independent integrity gate (../integrity_gate.py, not edited)")
gate = subprocess.run([sys.executable, os.path.join(HERE, "..", "integrity_gate.py"), HERE], capture_output=True, text=True)
print("\n".join("   " + l for l in gate.stdout.strip().splitlines()))
check(gate.returncode == 0 and "INTEGRITY_OK" in gate.stdout, "integrity_gate.py -> INTEGRITY_OK (on ee_marker_B.stl)")

print("== STEP (B-rep) verification: re-read ee_marker_B.step with OCP, tessellate, gate the tessellation")
import tempfile, shutil
from OCP.STEPControl import STEPControl_Reader
from OCP.IFSelect import IFSelect_RetDone
from OCP.TopExp import TopExp_Explorer
from OCP.TopAbs import TopAbs_SOLID, TopAbs_FACE
from OCP.BRepCheck import BRepCheck_Analyzer
from OCP.GProp import GProp_GProps
from OCP.BRepGProp import BRepGProp
from OCP.BRepMesh import BRepMesh_IncrementalMesh
from OCP.StlAPI import StlAPI_Writer
rd = STEPControl_Reader(); st = rd.ReadFile(os.path.join(HERE, "ee_marker_B.step")); rd.TransferRoots(); shp = rd.OneShape()
hdr = open(os.path.join(HERE, "ee_marker_B.step"), errors="ignore").read(4000)
ex = TopExp_Explorer(shp, TopAbs_SOLID); nsol = 0
while ex.More(): nsol += 1; ex.Next()
ex = TopExp_Explorer(shp, TopAbs_FACE); nface = 0
while ex.More(): nface += 1; ex.Next()
gp = GProp_GProps(); BRepGProp.VolumeProperties_s(shp, gp); vstep = gp.Mass()
valid = BRepCheck_Analyzer(shp).IsValid()
print(f"  read status {'OK' if st == IFSelect_RetDone else st}; schema {'AP214' if 'AUTOMOTIVE_DESIGN' in hdr else '?'}; solids {nsol}; B-rep faces {nface}; valid {valid}; volume {vstep:.1f} mm3 (STL {printed.volume:.1f})")
check(st == IFSelect_RetDone and nsol == 1 and valid and "AUTOMOTIVE_DESIGN" in hdr, "ee_marker_B.step: AP214, reads OK, exactly one valid solid")
check(nface > 50, f"STEP is a real B-rep ({nface} analytic faces), not a triangle soup wrapped in STEP")
check(abs(vstep - printed.volume) / printed.volume <= 0.02, f"STEP volume within 2 % of the STL ({100 * (vstep - printed.volume) / printed.volume:+.3f} %)")
tmp = tempfile.mkdtemp(dir=os.environ.get("TMPDIR"))
BRepMesh_IncrementalMesh(shp, 0.01, False, 0.1, True); w = StlAPI_Writer(); w.Write(shp, os.path.join(tmp, "ee_marker_B.stl"))
shutil.copy(os.path.join(HERE, "ee_marker_B_leds.json"), tmp)
g2 = subprocess.run([sys.executable, os.path.join(HERE, "..", "integrity_gate.py"), tmp], capture_output=True, text=True)
print("   gate on the STEP tessellation: " + " | ".join(l.strip() for l in g2.stdout.splitlines() if "FAIL" in l or "INTEGRITY" in l or "missing" in l))
check(g2.returncode == 0 and "INTEGRITY_OK" in g2.stdout, "integrity_gate.py on the STEP tessellation -> INTEGRITY_OK")
shutil.rmtree(tmp)

# ---------------------------------------------------------------- R1: mount = universal plate block + M4 through the thumbscrew hole
print("== R1 mount: universal-plate block under the bracket, M4 screw through the stock thumbscrew hole")
ee = load("end_effector_mount.stl")
src = trimesh.load("/mnt/e/Downloads/dobot_stl/universal_marker_plate.stl")
check(np.allclose(np.sort(plate.vertices, 0), np.sort(src.vertices, 0)), "mount/universal_marker_plate.stl is an unchanged copy of the original plate")
diff = trimesh.boolean.difference([blk, printed], engine="manifold")
inenv = trimesh.boolean.intersection([printed, trimesh.creation.box(bounds=ENV)], engine="manifold")
extra = trimesh.boolean.difference([inenv, blk], engine="manifold")
dv = 0 if diff.is_empty else diff.volume; ev = 0 if extra.is_empty else extra.volume
check(dv / blk.volume <= 0.001, f"the ORIGINAL plate block is entirely present: missing {dv:.3f} mm3 of {blk.volume:.0f} ({100*dv/blk.volume:.3f} %)")
# Round-5 amended rule: walls MAY grow up/out inside the envelope; nothing may enter the bracket seat between the walls
# (|x| < 10.15 above the floor z -13.17) or the block's floor body (z < -13.17 inside the plate footprint is plate only).
seat = trimesh.creation.box(bounds=[[-10.15, -2.5, -13.17], [10.15, 21.5, -7.17]])
iseat = trimesh.boolean.intersection([extra, seat], engine="manifold") if not extra.is_empty else extra
sv = 0 if iseat.is_empty else iseat.volume
wall_extra = ev - sv
print(f"  new material inside the block envelope: {ev:.1f} mm3, all of it wall extension at |x| >= 10.15 ({wall_extra:.1f} mm3)")
check(sv <= 0.5, f"nothing new in the bracket seat between the walls: {sv:.3f} mm3")
# end_effector_mount.stl = bracket body + the STOCK thumbscrew + pins.  The M4 screw REPLACES the stock thumbscrew,
# so the stock thumbscrew piece is removed for this check; every other piece stays.
pieces = ee.split(only_watertight=False)
stock_ts = [q for q in pieces if np.allclose(q.bounds - TOOL0, [[-6, 4, -26], [6, 16, -6]], atol=0.2)]
check(len(stock_ts) == 1, "stock thumbscrew identified as one piece of end_effector_mount.stl (x+-6, y 4..16, z -26..-6)")
ee_bare = trimesh.util.concatenate([q for q in pieces if q is not stock_ts[0]])
np.random.seed(0)
pen_d = trimesh.proximity.signed_distance(ee_bare, to_arm(printed).sample(30000))  # >0 = inside (STL not watertight: ray test)
check(pen_d.max() < 0.3, f"printed part inside the bracket (stock thumbscrew removed): max depth {max(pen_d.max(), 0):.3f} mm (< 0.3 = touch)")
offb = tl("mount/bracket_2100001_official.stl")                               # official STEP bracket body, watertight
check(not offb.contains(printed.sample(30000)).any(), "printed part: zero points inside the OFFICIAL bracket solid (STEP 2100001)")
# screw stack vs the official thumbscrew geometry (STEP part _2300001, registered: mount/thumbscrew_2300001_official.stl)
ts = tl("mount/thumbscrew_2300001_official.stl"); Vt = ts.vertices; rt = np.hypot(Vt[:, 0], Vt[:, 1] - 10)
stock_tip, stock_knob_face = Vt[:, 2].max(), Vt[rt > 2.5][:, 2].max()
stub_bottom = -6.0                                                            # socket bore bottom = stub underside (12x12 bore, z -6..6)
tip = screw.bounds[1][2]
print(f"  stock thumbscrew: tip z {stock_tip:.2f}, knob face z {stock_knob_face:.2f}  -> marker screw tip z {tip:.2f}")
check(abs(tip - stub_bottom) <= 0.05, f"modelled M4x12 tip at the bore floor z {stub_bottom} (real stub resting on the floor = deepest head): tip {tip:.2f}")
thread = min(tip, stub_bottom) - (-13.17)
check(thread >= 6.0, f"thread engagement in the bracket floor {thread:.2f} mm >= 6 (1.5 x M4; stock engages {min(stock_tip, stub_bottom) + 13.17:.2f})")
check(abs(screw.bounds[0][2] - (-14.37 - 3.63 - 4.0)) < 0.05, f"head stack: washers 3.63 + head 4.0 below the counterbore ceiling -14.37 -> head bottom {screw.bounds[0][2]:.2f}")
fwd = min(trimesh.load(os.path.join(HERE, "tools", t, f"{t}_registered.stl")).bounds[0][1] for t in ("pen", "gripper", "suction")) - TOOL0[1]
check(marker.bounds[0][1] >= fwd - 20, f"forward extent: marker min y {marker.bounds[0][1]:.1f} >= tool envelope front {fwd:.1f} - 20")

# ---------------------------------------------------------------- R2: tools, BOTH registrations, FULL meshes, swept through J4
print("== R2 tools: two registrations (opus = this folder, gpt = ../gpt), FULL meshes incl. servo housing,")
print(f"   J4 -150..+150 step 5, gripper open & closed; NEW features + screw head/washers + LEDs (the unchanged plate block is exempt)")
print(f"   FIXED housing (fixed / full assembly at J4 0) >= {MARGIN_FIXED} mm;  MOVING parts (swept) >= {MARGIN} mm")
GPT = os.path.normpath(os.path.join(HERE, "..", "gpt", "tools"))
cm_marker = trimesh.collision.CollisionManager(); cm_marker.add_object("m", new_hw)      # NEW features + hardware (block exempt)
def sweep(mesh, axis_xy, angles):
    w = (1e9, None)
    for a in angles:
        d = cm_marker.min_distance_single(mesh, transform=trimesh.transformations.rotation_matrix(math.radians(a), [0, 0, 1], [axis_xy[0], axis_xy[1], 0]))
        if d < w[0]: w = (d, a)
    return w
J4 = range(-150, 151, 5)
res2 = {}
# FIXED = parts that never move relative to the marker: ours "fixed" (servo module / pen holder + pen, as installed),
#         gpt's full mesh at J4 0 (its fixed housing is not split out, so the whole assembly is held to the fixed limit
#         AND its below-floor part is swept as moving).   MOVING = everything that rotates with J4 / opens.
for tool in ("pen", "suction", "gripper"):
    fixed, moving = [], []
    tf = json.load(open(os.path.join(HERE, "tools", tool, "transform.json"))); ax_o = tf["j4_axis_tool_frame_xy"]
    for part in tf["parts"]:
        m = tl(f"tools/{tool}/{tool}_{part}_registered.stl"); m.apply_translation(-TOOL0)
        (fixed if part == "fixed" else moving).append((f"opus {part}",) + sweep(m, ax_o, [0] if part == "fixed" else J4))
    g = trimesh.load(os.path.join(GPT, tool, f"{tool}_registered.stl"), force="mesh")
    fixed.append(("gpt full assembly @J4 0",) + sweep(g, (0, -19), [0]))
    low = g.submesh([np.nonzero(g.triangles[:, :, 2].max(1) < -13.2)[0]], append=True)
    moving.append(("gpt below bracket floor",) + sweep(low, (0, -19), J4))
    if tool == "gripper":
        for e in ("gripper_open_ENVELOPE", "gripper_closed_ENVELOPE"):    # gpt's own oversized reserve boxes - info only
            print(f"     (info) gpt {e}: {cm_marker.min_distance_single(trimesh.load(os.path.join(GPT, tool, e + '.stl'))):.2f} mm (reserve box containing 74 % of the bracket, not CAD)")
    for r in fixed: print(f"     {tool:8s} FIXED  {r[0]:24s} {r[1]:7.2f} mm")
    for r in moving: print(f"     {tool:8s} MOVING {r[0]:24s} {r[1]:7.2f} mm  (worst J4 {r[2]})")
    wf = min(fixed, key=lambda r: r[1]); wm = min(moving, key=lambda r: r[1])
    res2[tool] = (wf, wm)
    check(wf[1] >= MARGIN_FIXED, f"{tool:8s} FIXED housing, worst of both registrations {wf[1]:.2f} mm >= {MARGIN_FIXED}  ({wf[0]})")
    check(wm[1] >= MARGIN, f"{tool:8s} MOVING parts, worst of both registrations {wm[1]:.2f} mm >= {MARGIN}  ({wm[0]}, J4 {wm[2]})")
# screw shank: its tip touching the stub is its function -> assert contact (both registrations) + 3 mm to all else
print("   M4x12 shank: every registered stub must be reachable with the washer stack range 1.4..3.8 mm (T = -14.37 - z_stub + 12),\n   and the shank must stay >= 3 mm from every non-stub tool surface")
tip_z = shank.bounds[1][2]
for tool in ("pen", "suction", "gripper"):
    for nm, m in (("opus", tl(f"tools/{tool}/{tool}_registered.stl")), ("gpt", trimesh.load(os.path.join(GPT, tool, f"{tool}_registered.stl"), force="mesh"))):
        if nm == "opus": m.apply_translation(-TOOL0)
        org = np.array([[r * math.cos(a), 10 + r * math.sin(a), -40.0] for r in (0, 1, 2) for a in np.radians(range(0, 360, 45))])
        loc, _, _ = m.ray.intersects_location(org, np.tile([0, 0, 1.0], (len(org), 1)), multiple_hits=True)  # rays up the screw footprint
        loc = np.asarray(loc).reshape(-1, 3); hz = loc[:, 2][loc[:, 2] > -9]
        stub_under = hz.min() if len(hz) else stub_bottom     # first surface the tip meets
        if not len(hz): print(f"     ({tool} {nm}: mesh has NO stub inside the socket -> stub assumed on the measured bore floor z {stub_bottom})")
        # every tool surface point outside the 12x12 stub (|x|,|z| <= 6.5, y 0.5..31) must keep 3 mm to the shank
        S = trimesh.sample.sample_surface_even(m, 150000, seed=0)[0]
        S = S[~((np.abs(S[:, 0]) <= 6.5) & (np.abs(S[:, 2]) <= 6.5) & (S[:, 1] >= 0.5) & (S[:, 1] <= 31))]
        d_rest = trimesh.proximity.closest_point(shank, S)[1].min()
        T = -14.37 - stub_under + 12
        check(1.4 <= T <= 3.8 and tip_z <= stub_under + 0.05 and d_rest >= MARGIN,
              f"{tool:8s} {nm:4s}: stub underside on the screw axis z {stub_under:.2f} -> washer stack {T:.2f} mm (1.4..3.8); shank to non-stub tool surface {d_rest:.2f} mm (sampled)")
# reserves: air tube (suction + gripper) and GP3 servo cable, modelled as solids
tube = [trimesh.creation.cylinder(radius=6 / 2 + MARGIN, segment=s) for s in (  # assumed path, see REPORT.md
        [[0, -5, -51], [0, -5, -38]], [[0, -5, -38], [0, -45, 10]], [[0, -45, 10], [0, -45, 60]])]
cable = [trimesh.creation.cylinder(radius=4 / 2 + MARGIN, segment=s) for s in (
        [[0, -40, 44], [0, -40, 70]], [[0, -40, 70], [0, 60, 110]])]
c3 = trimesh.collision.CollisionManager()
for i, t in enumerate(tube + cable): c3.add_object(f"r{i}", t)
check(not c3.in_collision_single(new_hw), f"air-tube reserve (d6 + {MARGIN}) and GP3 cable reserve (d4 + {MARGIN}) are free")
# LED occlusion by tools from above (both registrations; tool swept in J4)
for k in sorted(leds):
    p = np.array(leds[k]); ray = trimesh.creation.cylinder(radius=2.5, segment=[p + [0, 0, 3.0], p + [0, 0, 200]])
    cr = trimesh.collision.CollisionManager(); cr.add_object("ray", ray)
    hit = []
    for tool in ("pen", "suction", "gripper"):
        full = tl(f"tools/{tool}/{tool}_registered.stl"); full.apply_translation(-TOOL0)
        g = trimesh.load(os.path.join(GPT, tool, f"{tool}_registered.stl"), force="mesh")
        for nm, m, ax in (("opus", full, json.load(open(os.path.join(HERE, "tools", tool, "transform.json")))["j4_axis_tool_frame_xy"]), ("gpt", g, (0, -19))):
            for a in J4:
                if cr.in_collision_single(m, transform=trimesh.transformations.rotation_matrix(math.radians(a), [0, 0, 1], [ax[0], ax[1], 0])):
                    hit.append(f"{tool}/{nm}@{a}"); break
    check(not hit, f"{k}: vertical sight line (d5) never blocked by any tool at any J4 {hit[:3] if hit else ''}")

# ---------------------------------------------------------------- R3: arm sweep
probe = {"bare": trimesh.util.concatenate([ee, to_arm(blk)]), "marker": to_arm(new_hw)}
print("== R3 arm: J2 0..85, J3 -10..90 step 5, J2+J3 in [-10,175], wrist level; NEW features vs baseline = bare bracket + plate block")
fore, upper, turn = load("forearm.stl"), load("upper_arm.stl"), load("turntable_J1.stl")
kin = json.load(open(os.path.join(HERE, "..", "..", "kin.json")))["pivots"]
W = {k: np.array([0, v[0] - 69.0, 51 - v[1]]) for k, v in kin.items()}       # kin.json model frame -> STL frame
links = load("parallel_links.stl").split(only_watertight=False)
# parallel_links.stl pieces, classified by the linkage pivots of kin.json:
#   RODL2 (rod Q->E2, parallel to the forearm, pinned to the bracket at E2): rotates by dJ3 about E2, translates with wrist
#   RODL1 (2 rods C->P, parallel to the upper arm, pinned to the turntable at C): rotate by dJ2 about C
#   TRI   (elbow triangle, keeps its orientation): translates with the elbow
#   remaining pieces (plate J2->C at x -16..-11, hub r13 on the J2 axis, washers at C): they carry the turntable-side
#   pin C of the rear rods, i.e. they are fixed to the turntable -> checked with the turntable transform (identity)
def has(l, p): return np.all(l.bounds[0][1:] - 3 <= p[1:]) and np.all(p[1:] <= l.bounds[1][1:] + 3)   # y,z only
rod2 = [l for l in links if has(l, W["E2"]) and has(l, W["Q"]) and l.area > 500 and not has(l, W["EL"])]
rod1 = [l for l in links if has(l, W["C"]) and has(l, W["P"]) and l.area > 500 and not has(l, W["EL"])]
rest = [l for l in links if not any(l is r for r in rod1 + rod2)]
tri = [l for l in rest if np.linalg.norm(l.centroid - W["EL"]) < 75]
nearj2 = [l for l in rest if not any(l is t for t in tri)]
assert len(rod1) == 2 and len(rod2) == 1 and len(tri) + len(nearj2) == len(rest), "linkage classification"  # two rear rods (x 0..5, -10..-5)
tri, nearj2 = trimesh.util.concatenate(tri), trimesh.util.concatenate(nearj2)
from ee_collision_sweep import rx_about, J2_0, ELP
movers = {"forearm": fore, "wrist rod (RODL2)": rod2[0], "rear rod (RODL1)": trimesh.util.concatenate(rod1), "elbow triangle": tri,
          "upper arm": upper, "turntable": turn, "rod clevis at C (fixed)": nearj2}
cms = {}
for name, obj in movers.items():
    cms[name] = trimesh.collision.CollisionManager(); cms[name].add_object(name, obj)
worst3 = {}; new_hits = []; bare_hits = 0; n = 0
for j2 in np.arange(0, 85.1, 5):
    for j3 in np.arange(-10, 90.1, 5):
        if not -10 <= j2 + j3 <= 175: continue
        n += 1
        up, fo, tr = pose(j2, j3)
        el = (up @ np.array([0, ELP[0], ELP[1], 1]))[1:3]
        T = {"forearm": fo, "upper arm": up, "turntable": np.eye(4), "rod clevis at C (fixed)": np.eye(4),
             "wrist rod (RODL2)": tr @ rx_about(j3 - J3_0, W["E2"][1], W["E2"][2]),
             "rear rod (RODL1)": rx_about(j2 - J2_0, W["C"][1], W["C"][2]),
             "elbow triangle": trimesh.transformations.translation_matrix([0, el[0] - ELP[0], el[1] - ELP[1]])}
        dd = {}
        for k, mesh in probe.items():
            for name in movers:
                cms[name].set_transform(name, T[name])
                dd[(k, name)] = cms[name].min_distance_single(mesh, transform=tr)
            V = trimesh.transform_points(mesh.vertices, tr)
            r = np.hypot(V[:, 0], V[:, 1]); dr = r - 79 * np.sqrt(2); dz = V[:, 2] - 56.9          # base, any J1 (worst case)
            g = np.where(dr > 0, np.where(dz > 0, np.hypot(dr, dz), dr), np.where(dz > 0, dz, -np.minimum(-dr, -dz)))
            dd[(k, "base (any J1)")] = g.min()
            dd[(k, "table z=0")] = V[:, 2].min()
        for name in list(movers) + ["base (any J1)", "table z=0"]:
            b, m = dd[("bare", name)], dd[("marker", name)]
            pinned = name in ("forearm", "wrist rod (RODL2)")       # bracket is pinned to these: bare contact is by design
            if pinned: b = 99.0
            if name not in worst3 or m < worst3[name][0]: worst3[name] = (m, j2, j3)
            bk = "bare " + name
            if not pinned and (bk not in worst3 or b < worst3[bk][0]): worst3[bk] = (b, j2, j3)
            if name == "table z=0":      # not an arm link: the marker must not reach lower than the bare wrist (its stock
                if b > 0 and m < b: new_hits.append((name, int(j2), int(j3), round(m, 2), round(b, 2)))   # knob z -26 > M4 head z -22)
            elif b > 0 and m < MARGIN_ARM: new_hits.append((name, int(j2), int(j3), round(m, 2), round(b, 2)))
        if dd[("bare", "turntable")] <= 0: bare_hits += 1
print(f"  {n} poses; the BARE bracket itself touches the turntable in {bare_hits} of them (stock arm limit, not new)")
print(f"  {'part':22s} {'marker min':>10s} {'bare min':>9s}   (J2, J3 of the marker minimum)")
for name in list(movers) + ["base (any J1)", "table z=0"]:
    m, j2, j3 = worst3[name]; b = worst3.get("bare " + name, (float("nan"),))[0]
    print(f"  {name:22s} {m:10.2f} {b:9.2f}   ({j2:.0f}, {j3:.0f})" + ("   [pinned to bracket]" if name in ("forearm", "wrist rod (RODL2)") else ""))
check(not new_hits, f"zero NEW collisions: wherever the bare bracket is clear the marker keeps >= {MARGIN_ARM} mm to every arm part, and never reaches lower than the bare wrist (table) ({len(new_hits)} violations){': ' + str(new_hits[:8]) if new_hits else ''}")
for k in ("forearm", "wrist rod (RODL2)", "rear rod (RODL1)", "elbow triangle", "upper arm", "rod clevis at C (fixed)", "base (any J1)"):
    check(worst3[k][0] >= MARGIN_ARM, f"{k} clearance {worst3[k][0]:.2f} mm >= {MARGIN_ARM} over all {n} poses")

# ---------------------------------------------------------------- R4: LED identifiability
print("== R4 LEDs")
m1, md = score(P, 1)
hid = [subset_margin(P, [j for j in range(4) if j != i]) for i in range(4)]
check(m1 >= 25, f"margin with any 1 LED hidden {m1:.1f} mm >= 25 (per hidden LED: {[round(h,1) for h in hid]})")
check(md >= 65, f"min LED spacing {md:.1f} mm >= 65")
names = sorted(leds)
for i in range(4):
    for j in range(i + 1, 4):
        print(f"     {names[i]}-{names[j]}: {math.dist(leds[names[i]], leds[names[j]]):6.1f} mm")
print(f"  LED heights above the bracket top (z 35.8): {[round(leds[k][2] - 35.8, 1) for k in names]} mm")
A = np.array(P); _, s, _ = np.linalg.svd(A - A.mean(0))
print(f"  non-coplanarity: smallest singular value {s[-1]:.1f} mm (0 = coplanar)")
check(s[-1] > 5, "LEDs not coplanar")
for k in sorted(leds):
    p = np.array(leds[k]); free = trimesh.creation.cylinder(radius=1.5, segment=[p + [0, 0, 3.0], p + [0, 0, 150]])
    cf = trimesh.collision.CollisionManager(); cf.add_object("printed", printed)
    check(not cf.in_collision_single(free), f"{k} {leds[k]} faces up: clear line of sight straight up")

# ---------------------------------------------------------------- R5: mass, stiffness, printability
print("== R5 mass / stiffness / print")
RHO = 1.24e-3                                   # PLA g/mm3, solid (100 % infill assumed = upper bound)
mp = printed.volume * RHO
check(mp <= 40.0, f"printed mass {mp:.1f} g (100 % infill) <= 40 g;  + 6 g allowance (4 LEDs, wire, M4x12 + washers) = {mp+6:.1f} g")
# Stiffness estimate per LED (E 3.0 GPa printed PLA, G = E/2.7).  Load path: hub on the block -> bar (6 w x 8 h, minus the
# 2.2 x 3 downward channel) -> vertical tube (OD 9 / ID 5.2) -> dome.  Unit force at the dome in 3 directions; compliance =
# bar bending + bar torsion (lever = dome height above the bar centroid) + tube bending.  Conservative: the L1-L2 tie bar
# and the conical feet are ignored, the whole tube + foot + LED mass sits at the dome, block and screw joint are rigid.
E, G = 3.0e3, 3.0e3 / 2.7
bw, bh, cw, cd = 6.0, 8.0, 2.2, 3.0
Ab = bw * bh - cw * cd
zc = (bw * bh * bh / 2 - cw * cd * cd / 2) / Ab                       # centroid above the bar bottom
Ih = bw * bh**3 / 12 + bw * bh * (bh / 2 - zc)**2 - (cw * cd**3 / 12 + cw * cd * (cd / 2 - zc)**2)   # vertical bending
Iv = (bh * bw**3 - cd * cw**3) / 12                                   # lateral bending
J = 0.166 * bw * (bh - cd)**3 + 2 * 0.2 * cd * ((bw - cw) / 2)**3     # U-section torsion: solid roof + 2 legs (lower bound)
It = math.pi / 64 * (9.0**4 - 5.2**4)
HUBS = {"L1": (14.5, 10.0), "L2": (14.5, 10.0), "L3": (-14.5, 8.0), "L4": (-14.5, 8.0)}   # = ROOT_R / ROOT_L in ee_marker_B.py
print(f"  bar section: A {Ab:.1f} mm2, I_vert {Ih:.0f} mm4, I_lat {Iv:.0f} mm4, J {J:.0f} mm4; tube I {It:.0f} mm4")
worst_f = (1e9, "", 0.0)
for k in names:
    p = leds[k]; Lb = math.dist(p[:2], HUBS[k]); h = p[2] - (-18.17 + zc); Ht = p[2] - (-18.17 + bh)
    c_vert = Lb**3 / (3 * E * Ih)
    c_perp = Lb**3 / (3 * E * Iv) + h * h * Lb / (G * J) + Ht**3 / (3 * E * It)
    c_along = h * h * Lb / (E * Ih) + Ht**3 / (3 * E * It)
    c = max(c_vert, c_perp, c_along)                                  # mm/N
    tube_g = math.pi / 4 * (9.0**2 - 5.2**2) * (p[2] - 5.6 + 18.17) * RHO + math.pi / 12 * 8 * (15**2 + 15 * 9 + 9**2) / 4 * RHO
    m_eff = (0.35 + tube_g + 0.236 * Ab * Lb * RHO) / 1000            # kg
    f = math.sqrt(1000 / c / m_eff) / (2 * math.pi)
    d1g = 9.81e-3 * c
    print(f"  {k}: bar {Lb:5.1f} mm, dome {h:5.1f} mm above the bar axis; compliance vert/perp/along {c_vert*1e3:.1f}/{c_perp*1e3:.1f}/{c_along*1e3:.1f} um/N"
          f" -> 1 gf tip deflection {d1g*1000:5.2f} um, f1 {f:5.0f} Hz")
    if f < worst_f[0]: worst_f = (f, k, d1g)
print(f"  (beam estimate above assumes tubes standing on bed-level bars; round 6 has raised arms on piers -> use FE)")
sys.path.insert(0, os.path.join(HERE, "..")); import fe_modal
fe_f, fe_at, fe_nv, _ = fe_modal.modal(HERE, 0.75)
print(f"  voxel FE (0.75 mm hex8, {fe_nv} voxels, block envelope clamped, 0.35 g per LED): modes {[round(x, 1) for x in fe_f]} Hz, mode-1 peak at {[round(x, 1) for x in fe_at]}")
check(fe_f[0] >= 40, f"first natural frequency (voxel FE) {fe_f[0]:.1f} Hz >= 40 Hz")
check(worst_f[2] <= 0.1, f"tip deflection under 1 gf (worst LED {worst_f[1]}) {worst_f[2]*1000:.2f} um <= 0.1 mm (estimate)")
# anti-rotation from the wrap: rigid yaw about the screw axis is stopped by the saddle walls (gap 0.15 to x = +-10)
wall_y = [y for y in np.arange(-2.5, 21.6, 0.25) if printed.contains([[11.3, y, -11.5]])[0] and printed.contains([[-11.3, y, -11.5]])[0]]
top = {s: max((z for z in np.arange(-7.17, 5, 0.1) if printed.contains([[s * 11.3, 6.0, z]])[0]), default=-7.17) for s in (1, -1)}
print(f"  wrap: walls x +-10.15..16.0, top at y 6: {top[1]:.2f} / {top[-1]:.2f} (plate rail top -7.17); limited by the forearm cheeks (5 mm)")
check(min(top.values()) > -6.0, "wrap: side walls extended above the plate rail top (z -7.17) where the forearm sweep allows")
lever = max(abs(wall_y[0] - 9.93), abs(wall_y[-1] - 9.93))
print(f"  wrap: saddle walls bear on both bracket side faces over y {wall_y[0]:.1f}..{wall_y[-1]:.1f}; free yaw about the screw before")
print(f"        a wall touches = atan(0.15 / {lever:.1f}) = {math.degrees(math.atan(0.15 / lever)):.2f} deg (screw alone: friction only, no stop)")
check(len(wall_y) > 20 and lever > 8, "wrap: saddle walls on both sides stop yaw about the screw within 1.1 deg")
# printability: down-facing faces > 45 deg off vertical that are not on the bed must be bridges <= 10 mm
m = printed; zb = m.bounds[0][2]
down = m.face_normals[:, 2] < -math.cos(math.radians(45)) + 1e-6
idx = np.nonzero(down & (np.abs(m.triangles_center[:, 2] - zb) > 0.05))[0]
rng = np.random.default_rng(0)
pts = np.vstack([rng.dirichlet([1, 1, 1], max(1, int(m.area_faces[f] / 0.5))) @ m.triangles[f] for f in idx]) - [0, 0, 0.05]
span = np.full(len(pts), np.inf)
for a in np.radians(np.arange(0, 180, 15)):
    d = np.array([math.cos(a), math.sin(a), 0]); tot = np.zeros(len(pts))
    for sgn in (1, -1):
        loc, ri, _ = m.ray.intersects_location(pts, np.tile(sgn * d, (len(pts), 1)), multiple_hits=False)
        dist = np.full(len(pts), np.inf); dist[ri] = np.linalg.norm(loc - pts[ri], axis=1); tot += dist
    span = np.minimum(span, tot)
print(f"  overhangs not on the bed: {m.area_faces[idx].sum():.1f} mm2 in {len(idx)} faces; every one is a horizontal ceiling bridged between walls:")
for z in np.unique(np.round(pts[:, 2] + 0.05, 2)):
    kz = np.round(pts[:, 2] + 0.05, 2) == z
    print(f"     ceiling z {z:7.2f}: {kz.sum():5d} probes, longest shortest-span {span[kz].max():6.2f} mm")
inblk = blk.contains(pts + [0, 0, 0.1])  # ceiling belongs to the original plate block?
print(f"  plate-block ceilings (stock-proven, the user has printed this plate): worst bridge {span[inblk].max() if inblk.any() else 0:.2f} mm (counterbore d15 ceiling)")
print(f"  NEW-feature ceilings: worst bridge {span[~inblk].max() if (~inblk).any() else 0:.2f} mm")
print("  supports: ALLOWED by the user (round 6); bridge report above is informational")
if False: check(np.isfinite(span).all() and (span[~inblk].max() if (~inblk).any() else 0) <= 10.0 and span.max() <= 16.0,
      f"print bed z {zb:.2f}, no supports: new-feature bridges <= 10 mm, plate counterbore bridge {span.max():.2f} mm as on the user's printed plate; support volume 0 mm3")

print()
if fails:
    print(f"MARKER_B_FAILED ({len(fails)} failures)"); sys.exit(1)
print("MARKER_B_OK")
