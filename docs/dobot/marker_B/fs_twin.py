"""CadQuery twin of ee_marker_B.fs (same features, same numbers, same order), used only to prove the
FeatureScript's geometry is a valid, gate-passing part, since FeatureScript can't run outside Onshape.
Run: gpt/.venv/bin/python fs_twin.py <outdir>  -> <outdir>/ee_marker_B.stl + leds.json, prints volume."""
import sys, os, math, json, cadquery as cq
O = sys.argv[1]; os.makedirs(O, exist_ok=True)
# ---- mount interface (stock plate + bracket)
ZBOT, ZFLOOR, ZRAIL, ZLIP = -18.17, -13.17, -7.17, -10.17
XIN, XOUT, Y0, Y1, YLIP = 10.15, 12.55, -1.70, 21.00, -0.10
SCREW = (0.0, 10.0); CB_D, CB_TOP, BORE_M4 = 15.0, -14.37, 4.5
ENV = ((-14.5, -2.5), (14.5, 21.5))
# ---- design parameters (= the FeatureScript dialog)
WALL_X = 16.0; WALL_Y0, WALL_Y1 = 3.0, 21.0; WALL_ZF, WALL_ZB = -4.4, -14.1; WALL_YS = 3.5
BAR_W, BAR_H = 6.0, 8.0; CH_W, CH_D, CH_SKIP = 2.2, 3.0, 6.0
TUBE_D, FOOT_D, FOOT_H, BORE_D, MOUTH_D, MOUTH_H, DOME = 9.0, 15.0, 8.0, 5.2, 6.0, 0.8, 5.6
LEDS = [(92.0, -46.6, 40.0), (73.0, 19.8, 50.0), (-92.0, 43.5, 40.0), (-29.6, 11.2, 50.0)]
ROOT_R, ROOT_L = (14.5, 10.0), (-14.5, 8.0)
BARS = [(ROOT_R, 0), (ROOT_R, 1), (0, 1), (ROOT_L, 2), (ROOT_L, 3)]

box = lambda x0, y0, z0, x1, y1, z1: cq.Workplane("XY").box(x1 - x0, y1 - y0, z1 - z0, centered=False).translate((x0, y0, z0))
cyl = lambda x, y, z0, z1, d: cq.Workplane("XY", origin=(x, y, z0)).circle(d / 2).extrude(z1 - z0)
def yz(x0, x1, pts): return cq.Workplane("YZ", origin=(x0, 0, 0)).polyline(pts).close().extrude(x1 - x0)
def rect(a, b, w, z0, h):
    dx, dy = b[0] - a[0], b[1] - a[1]; L = math.hypot(dx, dy); px, py = -dy / L * w / 2, dx / L * w / 2
    return cq.Workplane("XY", origin=(0, 0, z0)).polyline([(a[0] + px, a[1] + py), (b[0] + px, b[1] + py), (b[0] - px, b[1] - py), (a[0] - px, a[1] - py)]).close().extrude(h)
P = lambda e: LEDS[e][:2] if isinstance(e, int) else e
zl = lambda y: WALL_ZF + (WALL_ZB - WALL_ZF) * (y - WALL_YS) / (WALL_Y1 - WALL_YS)

# 1 plate block (native rebuild of the stock plate's locating features)
part = box(-XOUT, Y0, ZBOT, XOUT, Y1, ZFLOOR)
for s in (1, -1):
    part = part.union(box(*( (XIN, Y0, ZFLOOR, XOUT, Y1, ZRAIL) if s > 0 else (-XOUT, Y0, ZFLOOR, -XIN, Y1, ZRAIL) )))
part = part.union(box(-XOUT, Y0, ZFLOOR, XOUT, YLIP, ZLIP))
part = part.cut(cyl(*SCREW, ZBOT - 1, CB_TOP, CB_D)).cut(cyl(*SCREW, ZBOT - 1, ZFLOOR + 1, BORE_M4))
# 2 wrap walls (buttress x XOUT..WALL_X, rail cap x XIN..XOUT), sloped top = forearm-limited plane
ycap = WALL_YS + (ZRAIL - WALL_ZF) * (WALL_Y1 - WALL_YS) / (WALL_ZB - WALL_ZF)
butt = [(WALL_Y0, ZBOT), (WALL_Y0, ZRAIL - 0.23), (WALL_YS, WALL_ZF), (WALL_Y1, WALL_ZB), (WALL_Y1, ZBOT)]
cap = [(5.0, ZRAIL - 0.5), (5.0, zl(5.0)), (ycap, ZRAIL), (ycap, ZRAIL - 0.5)]
for x0, x1, pts in ((XOUT, WALL_X, butt), (-WALL_X, -XOUT, butt), (XIN, XOUT, cap), (-XOUT, -XIN, cap)):
    part = part.union(yz(x0, x1, pts))
# 3 frame: bars + tubes + conical feet, minus the block envelope
frame = None
for a, b in BARS:
    f = rect(P(a), P(b), BAR_W, ZBOT, BAR_H); frame = f if frame is None else frame.union(f)
for x, y, z in LEDS:
    frame = frame.union(cyl(x, y, ZBOT, z - DOME, TUBE_D))
    frame = frame.union(cq.Workplane("XY").add(cq.Solid.makeCone(FOOT_D / 2, TUBE_D / 2, FOOT_H, cq.Vector(x, y, ZBOT))))
frame = frame.cut(box(ENV[0][0], ENV[0][1], ZBOT - 1, ENV[1][0], ENV[1][1], ZRAIL))
part = part.union(frame)
# 4 LED bores, mouths, wire channels
for x, y, z in LEDS:
    top = z - DOME
    part = part.cut(cyl(x, y, ZBOT - 1, top + 1, BORE_D)).cut(cyl(x, y, top - MOUTH_H, top + 5, MOUTH_D))
for a, b in BARS:
    A, Bp = P(a), P(b)
    if not isinstance(a, int):
        L = math.hypot(Bp[0] - A[0], Bp[1] - A[1]); A = (A[0] + (Bp[0] - A[0]) / L * CH_SKIP, A[1] + (Bp[1] - A[1]) / L * CH_SKIP)
    part = part.cut(rect(A, Bp, CH_W, ZBOT - 1, CH_D + 1))
sol = part.solids().vals(); assert len(sol) == 1 and sol[0].isValid(), len(sol)
cq.exporters.export(part, f"{O}/ee_marker_B.stl", tolerance=0.01, angularTolerance=0.1)
json.dump({"leds_dome_centre": {f"L{i+1}": list(p) for i, p in enumerate(LEDS)}}, open(f"{O}/ee_marker_B_leds.json", "w"))
print(f"twin: 1 valid solid, {sol[0].Volume()/1000:.2f} cm3, {sol[0].Volume()/1000*1.24:.1f} g PLA")
