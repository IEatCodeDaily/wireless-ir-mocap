"""Generate FeatureScript for the IR calibration wand v2 and save to Onshape.

Geometry (all from wand.json nominal_mm, solved here into XYZ):
  - asymmetric triangle 230/200/170 -> three bars (r9) joined by spheres
  - LED boss at each vertex: Ø16 ring, Ø5.2 bore tilted 45 deg up-and-out
  - handle: Ø22 tube x 82 from vertex A, bore Ø19, open far end
  - switch pod: 20x16x12 box on top of the handle, Ø12.2 button hole

FeatureScript strategy: ONE custom feature that takes no user inputs; it
builds the whole wand with opSketch/opExtrude pairs, using datum planes
created on the fly (cylinders along an arbitrary axis are easiest as an
extruded circle sketch on a plane whose normal IS the axis).
"""
import json
import math
import sys
import urllib.request

HERE = "./"

cfg = json.load(open(HERE + "wand.json"))
nom = cfg["nominal_mm"]
AB, AC, BC = nom["AB"], nom["AC"], nom["BC"]

# triangle vertices
A = (0.0, 0.0)
B = (AB, 0.0)
cx = (AC * AC + AB * AB - BC * BC) / (2 * AB)
C = (cx, math.sqrt(AC * AC - cx * cx))
centroid = ((A[0] + B[0] + C[0]) / 3, (A[1] + B[1] + C[1]) / 3)

hdx, hdy = A[0] - centroid[0], A[1] - centroid[1]
hl = math.hypot(hdx, hdy)
HDIR = (hdx / hl, hdy / hl)          # handle direction, outward from A

def v3(p, z=0.0):
    return f"vector([{p[0]:.4f}, {p[1]:.4f}, {z:.4f}]) * millimeter"

# For a bar from P to Q we need a sketch plane containing P with normal PQ.
# Build it in FeatureScript from three points: origin P, xDir = (Q-P), and
# normal = PQ (any orientation in-plane works for a circle).
def plane_for(p, q, name):
    px, py = p
    qx, qy = q
    dx, dy = qx - px, qy - py
    # z-normal of the head plane (0,0,1); the bar circle's plane must contain
    # the axis (dx,dy,0) and (0,0,1).
    return f'''        const {name}Plane = plane {{
            origin : {v3(p)},
            normal : vector([{dx:.4f}, {dy:.4f}, 0]) * millimeter,
            xDirection : vector([0, 0, 1]) * millimeter
        }};'''

FS = f'''FeatureScript 3083;
import(path : "onshape/std/common.fs", version : "3083.0");

annotation {{ "Feature Type Name" : "IR Calibration Wand" }}
export const irWand = defineFeature(function(context is Context, id is Id, definition is map)
    precondition {{ }}
    {{
        const pA = vector([0, 0, 0]) * millimeter;
        const pB = vector([{B[0]:.4f}, 0, 0]) * millimeter;
        const pC = vector([{C[0]:.4f}, {C[1]:.4f}, 0]) * millimeter;
        const barR = 9 * millimeter;
        const zAxis = vector([0, 0, 1]) * millimeter;

        // --- bars: circle sketch on a plane containing the axis, extruded ---
        function bar(id2, p, q) {{
            const axis = normalize(q - p);
            const len = norm(q - p);
            const pln = plane {{
                origin : p,
                normal : axis,
                xDirection : zAxis
            }};
            const sk = newSketchOnPlane(context, id2 + "sk", {{"plane" : pln}});
            skCircle(sk, "c", {{
                "center" : vector(0, 0) * millimeter,
                "radius" : barR
            }});
            opExtrude(context, id2 + "ex", {{
                "entities" : qSketchRegion(id2 + "sk", {{ "filter" : GeometryType.FACE }}),
                "direction" : axis,
                "distancePositive" : len,
                "bodyType" : ToolBodyType.SOLID,
                "defaultScope" : false
            }});
            opDeleteObjects(context, id2 + "del", {{ "objects" : qSketchRegion(id2 + "sk") }});
        }}
        bar(id + "barAB", pA, pB);
        bar(id + "barAC", pA, pC);
        bar(id + "barBC", pB, pC);

        // joint spheres at the vertices
        opSphere(context, id + "sA", {{ "center" : pA, "radius" : barR }});
        opSphere(context, id + "sB", {{ "center" : pB, "radius" : barR }});
        opSphere(context, id + "sC", {{ "center" : pC, "radius" : barR }});
    }},
    {{ }});
'''

open("wand_v2.fs", "w").write(FS)
print(f"wand_v2.fs written, {len(FS)} chars")
print("vertices:", A, B, C)
