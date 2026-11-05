"""Independent integrity gate for ee_marker_B (Zephyr). The agents' checkers verify clearances against
claimed numbers; this verifies the STL actually IS a usable part:
  1. one closed solid;
  2. every LED in ee_marker_B_leds.json has a real seat in the STL: an open 5.2-ish bore on the LED axis
     whose top lies 3..9 mm below the claimed dome centre, inside a tube wall >= 1.6 mm thick (solid ring
     r = 4.2 mm) for >= 8 mm below the seat top;
  3. the universal-plate mount still works: open M4 bore on (0, 10), solid ceiling around it for the
     screw head (annulus r 4.6..6.5 at z -14.0), floor bearing on the bracket underside (z -13.4 slice
     over x +-9, y 1..20) >= 200 mm2, and saddle walls on both sides of the bracket (x +-11.3).
Run: python integrity_gate.py <design_dir>   -> prints INTEGRITY_OK or INTEGRITY_FAILED, exit 0/1."""
import json, sys, math
import numpy as np, trimesh

d = sys.argv[1]
m = trimesh.load(f"{d}/ee_marker_B.stl", force="mesh")
leds = json.load(open(f"{d}/ee_marker_B_leds.json"))["leds_dome_centre"]
fail = []
ok = lambda c, msg: print(("  PASS " if c else "  FAIL ") + msg) or (None if c else fail.append(msg))
inside = lambda pts: m.contains(np.asarray(pts, float))
ring = lambda x, y, z, r, n=24: [[x + r * math.cos(a), y + r * math.sin(a), z] for a in np.linspace(0, 2 * math.pi, n, endpoint=False)]

bodies = m.split(only_watertight=False)
ok(m.is_watertight and len(bodies) == 1, f"one closed solid (watertight {m.is_watertight}, bodies {len(bodies)})")

for name, (x, y, zd) in leds.items():
    # seat top = highest z below the dome where the axis is open but a ring at r 3.4 is solid (bore wall)
    top = None
    for z in np.arange(zd - 1, zd - 40, -0.25):
        if not inside([[x, y, z]])[0] and inside(ring(x, y, z, 3.4)).mean() > 0.9:
            top = z; break
    if top is None:
        ok(False, f"{name} ({x},{y},{zd}): no bored LED seat anywhere below the claimed dome"); continue
    gap = zd - top
    wall = [inside(ring(x, y, z, 4.2)).mean() for z in np.arange(top - 0.5, top - 8.5, -1.0)]
    bore = inside([[x, y, z] for z in np.arange(top - 0.5, top - 8.5, -1.0)]).mean()
    ok(3 <= gap <= 9, f"{name}: seat top z {top:.2f}, dome {zd} -> dome {gap:.1f} mm above seat (3..9)")
    ok(min(wall) >= 0.95, f"{name}: tube wall >= 1.6 mm all round for 8 mm (worst ring fill {min(wall)*100:.0f}%)")
    ok(bore == 0, f"{name}: bore open on axis for 8 mm (solid {bore*100:.0f}%)")

axis = inside([[0, 10, z] for z in np.arange(-18, -7.5, 0.5)]).mean()
ok(axis == 0, f"mount: M4 bore on (0,10) open (solid {axis*100:.0f}%)")
ceil = inside(ring(0, 10, -14.0, 4.6) + ring(0, 10, -14.0, 5.5) + ring(0, 10, -14.0, 6.5)).mean()
ok(ceil >= 0.9, f"mount: solid ceiling for the screw head around the bore (fill {ceil*100:.0f}% >= 90)")
g = np.array([[gx, gy, -13.4] for gx in np.arange(-9, 9.01, 0.5) for gy in np.arange(1, 20.01, 0.5)])
area = inside(g).mean() * 18 * 19
ok(area >= 200, f"mount: floor bearing under the bracket {area:.0f} mm2 >= 200")
for s in (-1, 1):
    w = inside([[s * 11.3, gy, gz] for gy in np.arange(5, 18.1, 1) for gz in (-12, -11, -10)]).mean()
    ok(w >= 0.8, f"mount: saddle wall at x {s*11.3:+.1f} (fill {w*100:.0f}% >= 80)")

# 4. The mount must CONSTRAIN like the original plate block (user: need not be an exact copy). The
#    locating/bearing features of the plate must all be present, and nothing foreign may intrude into the
#    space the bracket / screw / tool stub needs. Walls MAY grow upward/outward to wrap the bracket more.
plate = trimesh.load("/mnt/e/Downloads/dobot_stl/universal_marker_plate.stl", force="mesh")
lo, hi = np.array([-14.5, -2.5, -18.17]), np.array([14.5, 21.5, -7.17])   # ee_marker_A.scad mount_block() envelope
rg = np.random.default_rng(0); P = lo + rg.random((40000, 3)) * (hi - lo)
inp, inm = plate.contains(P), inside(P)
missing = (inp & ~inm).sum() / inp.sum() * 100
ok(missing <= 10.0, f"mount block: plate material missing {missing:.2f} % (<= 10 %; the locating faces below are checked exactly)")
# bracket-occupied space (between the saddle walls, above the plate floor) and the screw/stub column must stay clear
brk = np.array([[gx, gy, gz] for gx in np.arange(-9.5, 9.51, 1) for gy in np.arange(0.5, 20.6, 1) for gz in np.arange(-12.9, -7.3, 0.8)])
pl = plate.contains(brk)
intr = (inside(brk) & ~pl).mean() * 100
ok(intr <= 0.5, f"mount: nothing intrudes into the bracket's seat between the walls ({intr:.2f} % <= 0.5)")
# side walls: full height of the plate's walls over the bracket's length (y 1..20), both sides, may extend higher
for s in (-1, 1):
    w = inside([[s * 11.3, gy, gz] for gy in np.arange(1, 20.1, 1) for gz in np.arange(-13, -7.4, 0.8)]).mean()
    ok(w >= 0.9, f"mount: side wall x {s*11.3:+.1f} spans the bracket length, full height (fill {w*100:.0f}% >= 90)")

print("\nINTEGRITY_OK" if not fail else f"\nINTEGRITY_FAILED ({len(fail)})")
sys.exit(1 if fail else 0)
