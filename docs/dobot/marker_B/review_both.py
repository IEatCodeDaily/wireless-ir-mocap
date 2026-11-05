"""Independent cross-review of both ee_marker_B designs (Zephyr). Same script, same tools, same sweep for both.
Tools: opus split meshes (fixed housing + J4-rotating parts, gripper jaws open/closed), each also via gpt registration (full mesh,
lower part rotated about the same J4 axis). Arm: bare-bracket-relative check is in the agents' own checkers; here: forearm/links at
the 378-pose sweep is NOT redone (both checkers do it), only tools, LEDs, mass, footprint, coplanarity.
Run: colenv/bin/python review_both.py   -> prints a table; asserts nothing (review, not gate)."""
import json, math, itertools, sys
import numpy as np, trimesh
from scipy.spatial import cKDTree
sys.path.insert(0, "/mnt/e/Projects/wireless-ir-mocap/docs/dobot")
from ee_layout import score
B = "/mnt/e/Projects/wireless-ir-mocap/docs/dobot/marker_B"
T0 = np.array([0, -275.85, 158.7])
L = lambda f: trimesh.load(f, force="mesh")
rng = np.random.default_rng(0)
smp = lambda m, n: trimesh.sample.sample_surface(m, n, seed=1)[0]


def rot(p, axy, a):
    c, s = math.cos(math.radians(a)), math.sin(math.radians(a)); x = p[:, 0] - axy[0]; y = p[:, 1] - axy[1]
    return np.c_[axy[0] + c * x - s * y, axy[1] + s * x + c * y, p[:, 2]]


def tools():
    out = {}
    for t, parts in (("pen", ["fixed", "rotating"]), ("suction", ["fixed", "rotating"]), ("gripper", ["fixed", "rotating", "jaws_open", "jaws_closed"])):
        axy = json.load(open(f"{B}/opus/tools/{t}/transform.json"))["j4_axis_tool_frame_xy"]
        ps = []
        for p in parts:
            m = L(f"{B}/opus/tools/{t}/{t}_{p}_registered.stl"); m.apply_translation(-T0); ps.append((f"opus-{p}", smp(m, 30000), p != "fixed"))
        g = smp(L(f"{B}/gpt/tools/{t}/{t}_registered.stl"), 40000)
        ps += [("gpt-upper", g[g[:, 2] >= -13], False), ("gpt-lower", g[g[:, 2] < -13], True)]
        out[t] = (axy, ps)
    return out


TL = tools()
for k in ("opus", "gpt"):
    m = L(f"{B}/{k}/ee_marker_B.stl"); hw = [f for f in ("ee_marker_B_hardware.stl", "fasteners.stl")]
    leds = list(json.load(open(f"{B}/{k}/ee_marker_B_leds.json"))["leds_dome_centre"].values())
    tree = cKDTree(smp(m, 120000))
    print(f"\n== {k}: watertight {m.is_watertight}, bodies {len(m.split(only_watertight=False))}, printed {m.volume/1000*1.24:.1f} g, "
          f"bounds {np.round(m.bounds,1).tolist()}, footprint {np.ptp(m.bounds[:,0]):.0f} x {np.ptp(m.bounds[:,1]):.0f} x {np.ptp(m.bounds[:,2]):.0f} mm")
    worst = (1e9, "")
    for t, (axy, ps) in TL.items():
        row = []
        for name, p, rotates in ps:
            d = min(tree.query(rot(p, axy, a))[0].min() for a in (range(-150, 151, 5) if rotates else [0]))
            row.append(f"{name} {d:.1f}"); worst = min(worst, (d, f"{t}/{name}"))
        print(f"  {t:8s} " + " | ".join(row))
    print(f"  WORST tool clearance {worst[0]:.2f} mm ({worst[1]})  -> {'PASS' if worst[0] >= 3 else 'FAIL'} (>= 3)")
    m1, md = score(leds, 1)
    sv = np.linalg.svd(np.array(leds) - np.mean(leds, 0))[1][-1]
    print(f"  LEDs {leds}\n  identifiability margin (1 hidden) {m1:.1f} mm (>16), min spacing {md:.1f} (>=50), non-coplanarity {sv:.1f} mm, "
          f"max forward reach y {min(l[1] for l in leds):.0f}")
    # LED top-down visibility: any tool point (any J4) within r 4 mm of the LED's vertical line above the LED?
    blk = []
    for i, l in enumerate(leds):
        for t, (axy, ps) in TL.items():
            for name, p, rotates in ps:
                for a in (range(-150, 151, 10) if rotates else [0]):
                    q = rot(p, axy, a); h = (q[:, 2] > l[2] + 2) & (np.hypot(q[:, 0] - l[0], q[:, 1] - l[1]) < 4)
                    if h.any(): blk.append(f"LED{i+1}:{t}/{name}@{a}"); break
    print(f"  LED straight-up sight line blocked: {sorted(set(blk)) or 'never'}")
