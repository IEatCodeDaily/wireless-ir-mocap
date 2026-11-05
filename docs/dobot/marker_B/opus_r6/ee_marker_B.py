"""CadQuery twin of the round-6 Onshape feature tree (same features, same order, same #variables from marker_vars.py).
Writes ee_marker_B.step / .stl, ee_marker_B_hardware.stl, ee_marker_B_screw_shank.stl, ee_marker_B_leds.json.
Run: ../gpt/.venv/bin/python ee_marker_B.py [name=expr ...]   (overrides, e.g. l4x="-50 mm")"""
import os, sys, math, json, cadquery as cq
HERE = os.path.dirname(os.path.abspath(__file__)); sys.path.insert(0, HERE)
import marker_vars as mv

over = dict(a.split("=", 1) for a in sys.argv[1:])
V = mv.evaluate(over)
Z = V["zBot"]


def box(x0, y0, z0, x1, y1, z1):
    return cq.Workplane("XY").box(abs(x1 - x0), abs(y1 - y0), z1 - z0, centered=False).translate((min(x0, x1), min(y0, y1), z0))


def cyl(x, y, z0, z1, d):
    return cq.Workplane("XY", origin=(x, y, z0)).circle(d / 2).extrude(z1 - z0)


def bar(a, b, w, z0, h):                     # = Onshape thin extrude of a sketch line (square ends)
    dx, dy = b[0] - a[0], b[1] - a[1]; L = math.hypot(dx, dy); px, py = -dy / L * w / 2, dx / L * w / 2
    pts = [(a[0] + px, a[1] + py), (b[0] + px, b[1] + py), (b[0] - px, b[1] - py), (a[0] - px, a[1] - py)]
    return cq.Workplane("XY", origin=(0, 0, z0)).polyline(pts).close().extrude(h)


def build():
    # Plate floor, Rails, Front lip
    p = box(-V["xOut"], V["y0"], Z, V["xOut"], V["y1"], V["zFloor"])
    for s in (1, -1):
        p = p.union(box(s * V["xIn"], V["y0"] + V["lipD"], V["zFloor"], s * V["xOut"], V["y1"], V["zRail"]))
    p = p.union(box(-V["xOut"], V["y0"], V["zFloor"], V["xOut"], V["y0"] + V["lipD"], V["zFloor"] + V["lipH"]))
    # Side wall R / L (YZ profile), x #xIn..#wallX
    prof = [(V["wallY0"], Z), (V["y1"], Z), (V["y1"], V["wallZb"]), (V["wallY0"], V["wallZf"])]
    for s in (1, -1):
        x0 = V["xIn"] if s > 0 else -V["wallX"]
        p = p.union(cq.Workplane("YZ", origin=(x0, 0, 0)).polyline(prof).close().extrude(V["wallX"] - V["xIn"]))
    # Base bars (bed) block side -> pier, Piers, Stubs (pier top -> hub, straight along x), Hubs, Arms, Tubes
    for s in ("R", "L"):
        px, py = mv.pier_xy(V, s); sg = 1 if s == "R" else -1
        p = p.union(bar((sg * V["envX"], py), (px, py), V["barW"], Z, V["baseH"]))
        hx, hy = V["barH"] / 2, V["barW"] / 2                    # pier = arm section
        p = p.union(box(px - hx, py - hy, Z, px + hx, py + hy, V["armZ"] + V["barH"]))
        p = p.union(bar((px, py), mv.hub_xy(V, s), V["barW"], V["armZ"], V["barH"]))
        p = p.union(cyl(*mv.hub_xy(V, s), V["armZ"], V["armZ"] + V["barH"], V["hubD"]))
    for a, b in mv.ARMS:
        p = p.union(bar(mv.xy(V, a), mv.xy(V, b), V["barW"], V["armZ"], V["barH"]))
    for k in mv.LEDS:
        p = p.union(cyl(V[k + "x"], V[k + "y"], V["armZ"], V[k + "z"] - V["dome"], V["tubeD"]))
    # Cuts: counterbore, screw bore, LED bores, seats, channels
    p = p.cut(cyl(0, V["screwY"], Z - 1, Z + V["cbDepth"], V["cbD"])).cut(cyl(0, V["screwY"], Z - 1, V["zFloor"] + 1, V["boreM4"]))
    for k in mv.LEDS:
        top = V[k + "z"] - V["dome"]
        p = p.cut(cyl(V[k + "x"], V[k + "y"], V["armZ"] - 1, top + 1, V["boreD"]))
        p = p.cut(cyl(V[k + "x"], V[k + "y"], top - V["mouthH"], top + 5, V["mouthD"]))
    # one continuous wire path per side, all on one straight line y = pier y until the hub:
    # base channel (bed underside) -> groove up the pier's outer face -> stub channel (underside) -> hub -> arm channels
    for s in ("R", "L"):
        px, py = mv.pier_xy(V, s); sg = 1 if s == "R" else -1; xg = px + sg * (V["barH"] / 2 - V["chD"])   # groove floor
        p = p.cut(bar((sg * (V["envX"] + V["chSkip"]), py), (px + sg * V["barH"] / 2, py), V["chW"], Z - 1, V["chD"] + 1))
        p = p.cut(box(xg, py - V["chW"] / 2, Z - 1, px + sg * (V["barH"] / 2 + 1), py + V["chW"] / 2, V["armZ"]))
        p = p.cut(bar((xg, py), mv.hub_xy(V, s), V["chW"], V["armZ"] - 1, V["chD"] + 1))
    for a, b in mv.WIRED:
        p = p.cut(bar(mv.xy(V, a), mv.xy(V, b), V["chW"], V["armZ"] - 1, V["chD"] + 1))
    return p


CB_TOP, T_STACK, SCREW_L = -14.37, 3.63, 12.0          # M4x12 ISO 4762 + washer stack (tip on the stub at z -6.0)


def hardware():
    hf = CB_TOP - T_STACK
    h = cq.Workplane("XY", origin=(0, V["screwY"], hf)).circle(4.0).extrude(T_STACK)
    h = h.union(cq.Workplane("XY", origin=(0, V["screwY"], hf - 4)).circle(3.5).extrude(4))
    for k in mv.LEDS:
        x, y, z = V[k + "x"], V[k + "y"], V[k + "z"]; top = z - V["dome"]
        h = h.union(cq.Workplane("XY", origin=(x, y, top - V["mouthH"])).circle(2.9).extrude(V["mouthH"] + 1))
        h = h.union(cq.Workplane("XY", origin=(x, y, top - V["mouthH"])).circle(2.5).extrude(V["dome"] + V["mouthH"]))
        h = h.union(cq.Workplane("XY").add(cq.Solid.makeSphere(2.5, cq.Vector(x, y, z))))
    return h, cq.Workplane("XY", origin=(0, V["screwY"], hf)).circle(2.0).extrude(SCREW_L)


if __name__ == "__main__":
    part = build(); sol = part.solids().vals()
    assert len(sol) == 1 and sol[0].isValid(), f"part must be one valid solid ({len(sol)})"
    cq.exporters.export(part, os.path.join(HERE, "ee_marker_B.step"), opt={"write_pcurves": True})
    cq.exporters.export(part, os.path.join(HERE, "ee_marker_B.stl"), tolerance=0.01, angularTolerance=0.1)
    h, shank = hardware()
    cq.exporters.export(h, os.path.join(HERE, "ee_marker_B_hardware.stl"), tolerance=0.01, angularTolerance=0.1)
    cq.exporters.export(shank, os.path.join(HERE, "ee_marker_B_screw_shank.stl"), tolerance=0.01, angularTolerance=0.1)
    json.dump({"frame": "tool-socket frame, mm; arm STL = this + (0,-275.85,158.7)", "overrides": over,
               "leds_dome_centre": {k.upper(): [V[k + "x"], V[k + "y"], V[k + "z"]] for k in mv.LEDS}},
              open(os.path.join(HERE, "ee_marker_B_leds.json"), "w"), indent=1)
    print(f"round 6: 1 valid solid, {sol[0].Volume():.1f} mm3, {sol[0].Volume() * 1.24e-3:.1f} g PLA")
