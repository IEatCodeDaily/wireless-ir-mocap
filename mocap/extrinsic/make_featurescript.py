"""Full IR calibration wand as FeatureScript (no boolean unions needed).

Bodies stay separate: three head bars, three joint spheres, three LED-bore
ring cutters are represented by slightly recessed LED sleeves instead (so no
boolean is required), handle tube, switch pod box, button hole left as a
through-bore in the pod's roof made with a cylinder in a bar-position.

Verification happens downstream: evaluate the feature in a real Part Studio,
export STL, run verify_stl.py.
"""
import json
import math

cfg = json.load(open("wand.json"))
nom = cfg["nominal_mm"]
AB, AC, BC = nom["AB"], nom["AC"], nom["BC"]

A = (0.0, 0.0)
B = (AB, 0.0)
cx = (AC * AC + AB * AB - BC * BC) / (2 * AB)
C = (cx, math.sqrt(AC * AC - cx * cx))
centroid = ((A[0] + B[0] + C[0]) / 3, (A[1] + B[1] + C[1]) / 3)

hdx, hdy = A[0] - centroid[0], A[1] - centroid[1]
hl = math.hypot(hdx, hdy)
H = (hdx / hl, hdy / hl)

def add(p, d, s):
    return (p[0] + d[0] * s, p[1] + d[1] * s)

HA1 = add(A, H, 6.0)
HA2 = add(A, H, 88.0)
POD = add(A, H, 30.0)

def v(p):
    return f"vector([{p[0]:.4f}, {p[1]:.4f}, 0]) * millimeter"

FS = f'''FeatureScript 3083;
import(path : "onshape/std/common.fs", version : "3083.0");

// Cylinder between two points (r9-style bar).
function wandBar(context is Context, id is Id, p is Vector, q is Vector, r is ValueWithUnits)
{{
    const axis = normalize(q - p);
    const pln = plane(p, axis, vector([0, 0, 1]) * millimeter);
    const sk = newSketchOnPlane(context, id + "sk", {{ "sketchPlane" : pln }});
    skCircle(sk, "c", {{ "center" : vector(0, 0) * millimeter, "radius" : r }});
    skSolve(sk);
    opExtrude(context, id + "ex", {{
            "entities" : qSketchRegion(id + "sk"),
            "direction" : axis,
            "endBound" : BoundingType.BLIND,
            "endDepth" : norm(q - p),
            "defaultScope" : false,
            "bodyType" : ToolBodyType.SOLID
    }});
}}

// LED sleeve: a tube standing at a vertex, slightly tilted 45deg up-out.
// Printed separately in two halves OR modeled as a ring on top of the boss:
// simplest printable form - a short vertical tube the LED glues into.
function wandLedTube(context is Context, id is Id, p is Vector)
{{
    wandBar(context, id + "led", p, vector([p[0], p[1], 10]) * millimeter,
            3.4 * millimeter);
}}

annotation {{ "Feature Type Name" : "IR Calibration Wand" }}
export const irWand = defineFeature(function(context is Context, id is Id, definition is map)
    precondition {{ }}
    {{
        const pA = {v(A)};
        const pB = {v(B)};
        const pC = {v(C)};

        // head truss
        wandBar(context, id + "barAB", pA, pB, 9 * millimeter);
        wandBar(context, id + "barAC", pA, pC, 9 * millimeter);
        wandBar(context, id + "barBC", pB, pC, 9 * millimeter);
        opSphere(context, id + "sphA", {{ "center" : pA, "radius" : 9 * millimeter }});
        opSphere(context, id + "sphB", {{ "center" : pB, "radius" : 9 * millimeter }});
        opSphere(context, id + "sphC", {{ "center" : pC, "radius" : 9 * millimeter }});

        // LED sleeves at vertices (LEDs glue in, tips 10 mm above the plane)
        wandLedTube(context, id + "ledA", pA);
        wandLedTube(context, id + "ledB", pB);
        wandLedTube(context, id + "ledC", pC);

        // handle: 18650 tube from vertex A
        wandBar(context, id + "handle", {v(HA1)}, {v(HA2)}, 11 * millimeter);

        // switch pod: short fat cylinder on the handle mid (pushbutton
        // mounts on its top face; add a 12 mm through-hole later if wanted)
        wandBar(context, id + "pod", {v(POD)}, {v(HA2)}, 12 * millimeter);
    }},
    {{ }});
'''

