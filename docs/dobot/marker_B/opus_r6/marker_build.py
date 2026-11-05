"""Round-6 native Onshape feature tree for ee_marker_B. Variables come from marker_vars.py (same file the CadQuery
twin ee_marker_B.py builds from), so Onshape and the verified STL/STEP are the same model.
Tree:  Variables -> plane Bed -> Plate floor / Rails / Front lip -> Side wall profile -> Side wall R/L -> Base bars
       -> Piers -> plane Arm level -> Stubs -> Hubs -> Arms -> Tubes -> Counterbore / Screw bore -> LED bores -> Seats
       -> Base channels -> Pier grooves -> Stub channels -> Channel (per wired arm)"""
from onshape_native import *  # noqa
import marker_vars as mv


def build(api, js, D, W, E, log=print, done=None):
    """done: {feature name: featureId} already in the studio -> skipped (resume after a dropped connection)."""
    V = mv.evaluate(); done = done or {}

    def post(f, label):
        if f.get("name") in done and f.get("name") != "###name = #value":
            return done[f["name"]]
        if f.get("featureType") == "assignVariable" and label in done:
            return done[label]
        fid, st = post_feature(api, js, D, W, E, f)
        log(f"{label:24s} {st}")
        if st != "OK":
            raise RuntimeError(f"{label}: {st}")
        return fid

    def rect(sk, x0, y0, x1, y1, ex0, ey0, ex1, ey1):
        sk.poly([sk.point(x0, y0, ex0, ey0), sk.point(x1, y0, ex1, ey0), sk.point(x1, y1, ex1, ey1), sk.point(x0, y1, ex0, ey1)])

    def line(sk, a, b, ea, eb):
        sk.line(sk.point(a[0], a[1], *ea), sk.point(b[0], b[1], *eb))

    for n, e, desc in mv.VARS:
        post(variable(n, e, desc), f"#{n}")
    BED = plane_of(post(plane_offset("Bed", TOP, "-#zBot", opposite=True), "plane Bed"))
    ARM = plane_of(post(plane_offset("Arm level", BED, "#armZ - #zBot"), "plane Arm level"))

    sk = Sketch("Plate floor", BED); rect(sk, -V["xOut"], V["y0"], V["xOut"], V["y1"], "-#xOut", "#y0", "#xOut", "#y1")
    post(extrude("Plate floor", post(sk.json(), "sketch Plate floor"), "#floorT"), "Plate floor")
    sk = Sketch("Rails", BED)
    yl = V["y0"] + V["lipD"]
    rect(sk, V["xIn"], yl, V["xOut"], V["y1"], "#xIn", "#y0 + #lipD", "#xOut", "#y1")
    rect(sk, -V["xOut"], yl, -V["xIn"], V["y1"], "-#xOut", "#y0 + #lipD", "-#xIn", "#y1")
    post(extrude("Rails", post(sk.json(), "sketch Rails"), "#railH", op="ADD", start="#floorT"), "Rails")
    sk = Sketch("Front lip", BED); rect(sk, -V["xOut"], V["y0"], V["xOut"], V["y0"] + V["lipD"], "-#xOut", "#y0", "#xOut", "#y0 + #lipD")
    post(extrude("Front lip", post(sk.json(), "sketch Front lip"), "#lipH", op="ADD", start="#floorT"), "Front lip")

    sk = Sketch("Side wall profile", RIGHT)
    sk.poly([sk.point(V["wallY0"], V["zBot"], "#wallY0", "#zBot"), sk.point(V["y1"], V["zBot"], "#y1", "#zBot"),
             sk.point(V["y1"], V["wallZb"], "#y1", "#wallZb"), sk.point(V["wallY0"], V["wallZf"], "#wallY0", "#wallZf")])
    wp = post(sk.json(), "sketch Side wall profile")
    post(extrude("Side wall R", wp, "#wallX - #xIn", op="ADD", start="#xIn"), "Side wall R")
    post(extrude("Side wall L", wp, "#wallX - #xIn", op="ADD", start="#xIn", start_opp=True, opposite=True), "Side wall L")

    sk = Sketch("Base bars", BED)
    for s, sg in (("R", 1), ("L", -1)):
        px, py = mv.pier_xy(V, s); ex, ey = mv.pier_expr(s)
        line(sk, (sg * V["envX"], py), (px, py), ("#envX" if sg > 0 else "-#envX", ey), (ex, ey))
    post(extrude("Base bars", post(sk.json(), "sketch Base bars"), "#baseH", op="ADD", thin="#barW"), "Base bars")
    sk = Sketch("Piers", BED)
    for s in ("R", "L"):
        px, py = mv.pier_xy(V, s); ex, ey = mv.pier_expr(s); hx, hy = V["barH"] / 2, V["barW"] / 2   # pier = arm section
        rect(sk, px - hx, py - hy, px + hx, py + hy, f"{ex} - #barH/2", f"{ey} - #barW/2", f"{ex} + #barH/2", f"{ey} + #barW/2")
    post(extrude("Piers", post(sk.json(), "sketch Piers"), "#armZ + #barH - #zBot", op="ADD"), "Piers")
    sk = Sketch("Stubs", ARM)    # straight from the pier top outward along x, so the wire channel stays on one line
    for s in ("R", "L"):
        line(sk, mv.pier_xy(V, s), mv.hub_xy(V, s), mv.pier_expr(s), mv.hub_expr(s))
    post(extrude("Stubs", post(sk.json(), "sketch Stubs"), "#barH", op="ADD", thin="#barW"), "Stubs")
    sk = Sketch("Hubs", ARM)
    for s in ("R", "L"):
        sk.circle(sk.point(*mv.hub_xy(V, s), *mv.hub_expr(s)), V["hubD"] / 2, "#hubD")
    post(extrude("Hubs", post(sk.json(), "sketch Hubs"), "#barH", op="ADD"), "Hubs")

    for a, b in mv.ARMS:    # thin extrude can't take a closed loop -> one sketch per arm
        n = f"Arm {a}-{b.upper()}"; sk = Sketch(n, ARM)
        line(sk, mv.xy(V, a), mv.xy(V, b), mv.xy_expr(a), mv.xy_expr(b))
        post(extrude(n, post(sk.json(), "sketch " + n), "#barH", op="ADD", thin="#barW"), n)
    for k in mv.LEDS:   # one sketch + extrude per tube: each height is its own formula
        sk = Sketch(f"Tube {k.upper()}", ARM)
        sk.circle(sk.point(V[k + "x"], V[k + "y"], f"#{k}x", f"#{k}y"), V["tubeD"] / 2, "#tubeD")
        post(extrude(f"Tube {k.upper()}", post(sk.json(), f"sketch Tube {k}"), f"#{k}z - #dome - #armZ", op="ADD"), f"Tube {k}")

    sk = Sketch("Counterbore", BED); sk.circle(sk.point(0, V["screwY"], "0 mm", "#screwY"), V["cbD"] / 2, "#cbD")
    post(extrude("Counterbore", post(sk.json(), "sketch Counterbore"), "#cbDepth", op="REMOVE"), "Counterbore")
    sk = Sketch("Screw bore", BED); sk.circle(sk.point(0, V["screwY"], "0 mm", "#screwY"), V["boreM4"] / 2, "#boreM4")
    post(extrude("Screw bore", post(sk.json(), "sketch Screw bore"), "#floorT", op="REMOVE"), "Screw bore")
    sk = Sketch("LED bores", ARM)
    for k in mv.LEDS:
        sk.circle(sk.point(V[k + "x"], V[k + "y"], f"#{k}x", f"#{k}y"), V["boreD"] / 2, "#boreD")
    post(extrude("LED bores", post(sk.json(), "sketch LED bores"), "#l2z - #armZ", op="REMOVE"), "LED bores")
    for k in mv.LEDS:
        pl = plane_of(post(plane_offset(f"Seat {k.upper()}", ARM, f"#{k}z - #dome - #mouthH - #armZ"), f"plane Seat {k}"))
        sk = Sketch(f"Seat {k.upper()}", pl)
        sk.circle(sk.point(V[k + "x"], V[k + "y"], f"#{k}x", f"#{k}y"), V["mouthD"] / 2, "#mouthD")
        post(extrude(f"Seat {k.upper()}", post(sk.json(), f"sketch Seat {k}"), "#mouthH + 5 mm", op="REMOVE"), f"Seat {k}")

    # one wire path per side on the line y = pier y: base channel -> pier groove (outer face) -> stub channel -> hub
    sk = Sketch("Base channels", BED)
    for s, sg in (("R", 1), ("L", -1)):
        px, py = mv.pier_xy(V, s); ex, ey = mv.pier_expr(s); o = "+" if sg > 0 else "-"
        st = "#envX + #chSkip" if sg > 0 else "-(#envX + #chSkip)"
        line(sk, (sg * (V["envX"] + V["chSkip"]), py), (px + sg * V["barH"] / 2, py), (st, ey), (f"{ex} {o} #barH/2", ey))
    post(extrude("Base channels", post(sk.json(), "sketch Base channels"), "#chD", op="REMOVE", thin="#chW"), "Base channels")
    sk = Sketch("Pier grooves", BED)
    for s, sg in (("R", 1), ("L", -1)):
        px, py = mv.pier_xy(V, s); ex, ey = mv.pier_expr(s); o = "+" if sg > 0 else "-"
        xg = px + sg * (V["barH"] / 2 - V["chD"]); xo = px + sg * (V["barH"] / 2 + 1)
        rect(sk, xg, py - V["chW"] / 2, xo, py + V["chW"] / 2,
             f"{ex} {o} (#barH/2 - #chD)", f"{ey} - #chW/2", f"{ex} {o} (#barH/2 + 1 mm)", f"{ey} + #chW/2")
    post(extrude("Pier grooves", post(sk.json(), "sketch Pier grooves"), "#armZ - #zBot", op="REMOVE"), "Pier grooves")
    sk = Sketch("Stub channels", ARM)
    for s, sg in (("R", 1), ("L", -1)):
        px, py = mv.pier_xy(V, s); ex, ey = mv.pier_expr(s); o = "+" if sg > 0 else "-"
        line(sk, (px + sg * (V["barH"] / 2 - V["chD"]), py), mv.hub_xy(V, s), (f"{ex} {o} (#barH/2 - #chD)", ey), mv.hub_expr(s))
    post(extrude("Stub channels", post(sk.json(), "sketch Stub channels"), "#chD", op="REMOVE", thin="#chW"), "Stub channels")
    for a, b in mv.WIRED:
        n = f"Channel {a}-{b.upper()}"; sk = Sketch(n, ARM)
        line(sk, mv.xy(V, a), mv.xy(V, b), mv.xy_expr(a), mv.xy_expr(b))
        post(extrude(n, post(sk.json(), "sketch " + n), "#chD", op="REMOVE", thin="#chW"), n)
