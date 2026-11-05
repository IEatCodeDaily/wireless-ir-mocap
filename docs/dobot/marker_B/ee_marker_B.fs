FeatureScript 2384;
import(path : "onshape/std/geometry.fs", version : "2384.0");

// ee_marker_B - Dobot Magician end-effector IR LED marker (universal-plate mount + 4 LED tubes).
// Paste into a new Feature Studio, commit, then in a Part Studio: Insert > "ee_marker_B".
// Every dimension is a parameter in the feature dialog; derived values are formulas below.
// Frame (Onshape Top plane = XY): origin on the socket axis at the socket front face, +Y into the
// socket (toward the wrist), +Z up. Print with the plate floor (z = zBot) on the bed.
// CadQuery twin used to verify this geometry: docs/dobot/marker_B/fs_twin.py (same order, same numbers).

annotation { "Feature Type Name" : "ee_marker_B", "Feature Type Description" : "Dobot end-effector IR LED marker" }
export const eeMarkerB = defineFeature(function(context is Context, id is Id, definition is map)
    precondition
    {
        // ---- mount interface (stock universal plate + Dobot bracket)
        annotation { "Group Name" : "Mount (stock plate)", "Collapsed By Default" : false }
        {
            annotation { "Name" : "Bottom z (bed)" }
            isLength(definition.zBot, { (millimeter) : [-500, -18.17, 500] } as LengthBoundSpec);
            annotation { "Name" : "Floor thickness" }
            isLength(definition.floorT, { (millimeter) : [0.5, 5.0, 50] } as LengthBoundSpec);
            annotation { "Name" : "Rail height above floor" }
            isLength(definition.railH, { (millimeter) : [0.5, 6.0, 50] } as LengthBoundSpec);
            annotation { "Name" : "Bracket half-width (rail inner x)" }
            isLength(definition.xIn, { (millimeter) : [1, 10.15, 100] } as LengthBoundSpec);
            annotation { "Name" : "Rail thickness" }
            isLength(definition.railT, { (millimeter) : [0.5, 2.4, 50] } as LengthBoundSpec);
            annotation { "Name" : "Block front y" }
            isLength(definition.y0, { (millimeter) : [-100, -1.70, 100] } as LengthBoundSpec);
            annotation { "Name" : "Block back y" }
            isLength(definition.y1, { (millimeter) : [-100, 21.00, 200] } as LengthBoundSpec);
            annotation { "Name" : "Front lip depth (y)" }
            isLength(definition.lipD, { (millimeter) : [0, 1.6, 20] } as LengthBoundSpec);
            annotation { "Name" : "Front lip height" }
            isLength(definition.lipH, { (millimeter) : [0, 3.0, 20] } as LengthBoundSpec);
            annotation { "Name" : "Screw y (x = 0)" }
            isLength(definition.screwY, { (millimeter) : [-100, 10.0, 100] } as LengthBoundSpec);
            annotation { "Name" : "Counterbore dia" }
            isLength(definition.cbD, { (millimeter) : [1, 15.0, 50] } as LengthBoundSpec);
            annotation { "Name" : "Counterbore depth" }
            isLength(definition.cbDepth, { (millimeter) : [0, 3.8, 50] } as LengthBoundSpec);
            annotation { "Name" : "Screw bore dia" }
            isLength(definition.boreM4, { (millimeter) : [1, 4.5, 20] } as LengthBoundSpec);
        }
        // ---- wrap walls: buttress outside the rails, sloped top (forearm-limited plane)
        annotation { "Group Name" : "Wrap walls", "Collapsed By Default" : false }
        {
            annotation { "Name" : "Wall outer x" }
            isLength(definition.wallX, { (millimeter) : [1, 16.0, 100] } as LengthBoundSpec);
            annotation { "Name" : "Wall start y" }
            isLength(definition.wallY0, { (millimeter) : [-100, 3.0, 100] } as LengthBoundSpec);
            annotation { "Name" : "Wall slope start y" }
            isLength(definition.wallYs, { (millimeter) : [-100, 3.5, 100] } as LengthBoundSpec);
            annotation { "Name" : "Wall top z at slope start (front)" }
            isLength(definition.wallZf, { (millimeter) : [-500, -4.4, 500] } as LengthBoundSpec);
            annotation { "Name" : "Wall top z at back" }
            isLength(definition.wallZb, { (millimeter) : [-500, -14.1, 500] } as LengthBoundSpec);
            annotation { "Name" : "Rail cap start y" }
            isLength(definition.capY0, { (millimeter) : [-100, 5.0, 100] } as LengthBoundSpec);
        }
        // ---- frame
        annotation { "Group Name" : "Frame", "Collapsed By Default" : false }
        {
            annotation { "Name" : "Bar width" }
            isLength(definition.barW, { (millimeter) : [1, 6.0, 50] } as LengthBoundSpec);
            annotation { "Name" : "Bar height" }
            isLength(definition.barH, { (millimeter) : [1, 8.0, 50] } as LengthBoundSpec);
            annotation { "Name" : "Right root y (on block side x = +envX)" }
            isLength(definition.rootRY, { (millimeter) : [-100, 10.0, 100] } as LengthBoundSpec);
            annotation { "Name" : "Left root y (on block side x = -envX)" }
            isLength(definition.rootLY, { (millimeter) : [-100, 8.0, 100] } as LengthBoundSpec);
            annotation { "Name" : "Block envelope half-width (bars stop here)" }
            isLength(definition.envX, { (millimeter) : [1, 14.5, 100] } as LengthBoundSpec);
            annotation { "Name" : "Wire channel width" }
            isLength(definition.chW, { (millimeter) : [0, 2.2, 20] } as LengthBoundSpec);
            annotation { "Name" : "Wire channel depth" }
            isLength(definition.chD, { (millimeter) : [0, 3.0, 20] } as LengthBoundSpec);
            annotation { "Name" : "Channel start offset from root" }
            isLength(definition.chSkip, { (millimeter) : [0, 6.0, 50] } as LengthBoundSpec);
        }
        // ---- LED tubes
        annotation { "Group Name" : "LED tubes", "Collapsed By Default" : false }
        {
            annotation { "Name" : "Tube OD" }
            isLength(definition.tubeD, { (millimeter) : [1, 9.0, 50] } as LengthBoundSpec);
            annotation { "Name" : "Foot base dia" }
            isLength(definition.footD, { (millimeter) : [1, 15.0, 50] } as LengthBoundSpec);
            annotation { "Name" : "Foot height" }
            isLength(definition.footH, { (millimeter) : [0.1, 8.0, 50] } as LengthBoundSpec);
            annotation { "Name" : "LED bore dia" }
            isLength(definition.boreD, { (millimeter) : [1, 5.2, 20] } as LengthBoundSpec);
            annotation { "Name" : "LED mouth dia (flange seat)" }
            isLength(definition.mouthD, { (millimeter) : [1, 6.0, 20] } as LengthBoundSpec);
            annotation { "Name" : "LED mouth depth" }
            isLength(definition.mouthH, { (millimeter) : [0, 0.8, 20] } as LengthBoundSpec);
            annotation { "Name" : "Dome centre above seat" }
            isLength(definition.dome, { (millimeter) : [0, 5.6, 20] } as LengthBoundSpec);
            annotation { "Name" : "L1 x" } isLength(definition.l1x, { (millimeter) : [-500, 92.0, 500] } as LengthBoundSpec);
            annotation { "Name" : "L1 y" } isLength(definition.l1y, { (millimeter) : [-500, -46.6, 500] } as LengthBoundSpec);
            annotation { "Name" : "L1 dome z" } isLength(definition.l1z, { (millimeter) : [-500, 40.0, 500] } as LengthBoundSpec);
            annotation { "Name" : "L2 x" } isLength(definition.l2x, { (millimeter) : [-500, 73.0, 500] } as LengthBoundSpec);
            annotation { "Name" : "L2 y" } isLength(definition.l2y, { (millimeter) : [-500, 19.8, 500] } as LengthBoundSpec);
            annotation { "Name" : "L2 dome z" } isLength(definition.l2z, { (millimeter) : [-500, 50.0, 500] } as LengthBoundSpec);
            annotation { "Name" : "L3 x" } isLength(definition.l3x, { (millimeter) : [-500, -92.0, 500] } as LengthBoundSpec);
            annotation { "Name" : "L3 y" } isLength(definition.l3y, { (millimeter) : [-500, 43.5, 500] } as LengthBoundSpec);
            annotation { "Name" : "L3 dome z" } isLength(definition.l3z, { (millimeter) : [-500, 40.0, 500] } as LengthBoundSpec);
            annotation { "Name" : "L4 x" } isLength(definition.l4x, { (millimeter) : [-500, -29.6, 500] } as LengthBoundSpec);
            annotation { "Name" : "L4 y" } isLength(definition.l4y, { (millimeter) : [-500, 11.2, 500] } as LengthBoundSpec);
            annotation { "Name" : "L4 dome z" } isLength(definition.l4z, { (millimeter) : [-500, 50.0, 500] } as LengthBoundSpec);
        }
    }
    {
        const d = definition;
        // ---- derived values (formulas)
        const zFloor = d.zBot + d.floorT;
        const zRail = zFloor + d.railH;
        const zLip = zFloor + d.lipH;
        const xOut = d.xIn + d.railT;
        const cbTop = d.zBot + d.cbDepth;
        const slope = (d.wallZb - d.wallZf) / (d.y1 - d.wallYs);
        const capY1 = d.wallYs + (zRail - d.wallZf) / slope;            // where the sloped wall top meets the rail top
        const leds = [vector(d.l1x, d.l1y, d.l1z), vector(d.l2x, d.l2y, d.l2z), vector(d.l3x, d.l3y, d.l3z), vector(d.l4x, d.l4y, d.l4z)];
        const rootR = vector(d.envX, d.rootRY);
        const rootL = vector(-d.envX, d.rootLY);
        // bars: [start, end, startIsRoot]
        const bars = [[rootR, xy(leds[0]), true], [rootR, xy(leds[1]), true], [xy(leds[0]), xy(leds[1]), false],
                      [rootL, xy(leds[2]), true], [rootL, xy(leds[3]), true]];

        var adds = [];   // bodies to union
        var n = 0;
        // 1. plate block: floor, two rails, front lip
        adds = append(adds, mkBox(context, id + ("b" ~ n), vector(-xOut, d.y0, d.zBot), vector(xOut, d.y1, zFloor))); n += 1;
        adds = append(adds, mkBox(context, id + ("b" ~ n), vector(d.xIn, d.y0, zFloor), vector(xOut, d.y1, zRail))); n += 1;
        adds = append(adds, mkBox(context, id + ("b" ~ n), vector(-xOut, d.y0, zFloor), vector(-d.xIn, d.y1, zRail))); n += 1;
        adds = append(adds, mkBox(context, id + ("b" ~ n), vector(-xOut, d.y0, zFloor), vector(xOut, d.y0 + d.lipD, zLip))); n += 1;
        // 2. wrap walls: buttress (x xOut..wallX) and rail cap (x xIn..xOut), YZ profiles extruded along X, mirrored
        const butt = [vector(d.wallY0, d.zBot), vector(d.wallY0, zRail - 0.23 * millimeter), vector(d.wallYs, d.wallZf),
                      vector(d.y1, d.wallZb), vector(d.y1, d.zBot)];
        const zCap0 = d.wallZf + slope * (d.capY0 - d.wallYs);
        const cap = [vector(d.capY0, zRail - 0.5 * millimeter), vector(d.capY0, zCap0), vector(capY1, zRail), vector(capY1, zRail - 0.5 * millimeter)];
        for (var side in [1, -1])
        {
            adds = append(adds, yzPrism(context, id + ("w" ~ n), butt, side > 0 ? xOut : -d.wallX, side > 0 ? d.wallX : -xOut)); n += 1;
            if (capY1 > d.capY0)
            {
                adds = append(adds, yzPrism(context, id + ("w" ~ n), cap, side > 0 ? d.xIn : -xOut, side > 0 ? xOut : -d.xIn)); n += 1;
            }
        }
        // 3. frame: bars + tubes + conical feet, then remove the block envelope so nothing enters the seat
        var frame = [];
        for (var b in bars)
        {
            frame = append(frame, bar(context, id + ("f" ~ n), b[0], b[1], d.barW, d.zBot, d.barH)); n += 1;
        }
        for (var p in leds)
        {
            const top = p[2] - d.dome;
            frame = append(frame, cyl(context, id + ("f" ~ n), xy(p), d.zBot, top, d.tubeD)); n += 1;
            fCone(context, id + ("f" ~ n), { "topCenter" : vector(p[0], p[1], d.zBot + d.footH), "bottomCenter" : vector(p[0], p[1], d.zBot),
                                             "topRadius" : d.tubeD / 2, "bottomRadius" : d.footD / 2 });
            frame = append(frame, qCreatedBy(id + ("f" ~ n), EntityType.BODY)); n += 1;
        }
        const env = mkBox(context, id + "env", vector(-d.envX, d.y0 - 0.8 * millimeter, d.zBot - 1 * millimeter), vector(d.envX, d.y1 + 0.5 * millimeter, zRail));
        opBoolean(context, id + "frameCut", { "targets" : qUnion(frame), "tools" : env, "operationType" : BooleanOperationType.SUBTRACTION });
        adds = concatenateArrays([adds, frame]);
        opBoolean(context, id + "all", { "tools" : qUnion(adds), "operationType" : BooleanOperationType.UNION });

        // 4. cuts: counterbore + screw bore, LED bores + mouths, downward-open wire channels
        var cuts = [];
        cuts = append(cuts, cyl(context, id + ("c" ~ n), vector(0 * millimeter, d.screwY), d.zBot - 1 * millimeter, cbTop, d.cbD)); n += 1;
        cuts = append(cuts, cyl(context, id + ("c" ~ n), vector(0 * millimeter, d.screwY), d.zBot - 1 * millimeter, zFloor + 1 * millimeter, d.boreM4)); n += 1;
        for (var p in leds)
        {
            const top = p[2] - d.dome;
            cuts = append(cuts, cyl(context, id + ("c" ~ n), xy(p), d.zBot - 1 * millimeter, top + 1 * millimeter, d.boreD)); n += 1;
            cuts = append(cuts, cyl(context, id + ("c" ~ n), xy(p), top - d.mouthH, top + 5 * millimeter, d.mouthD)); n += 1;
        }
        for (var b in bars)
        {
            var a = b[0];
            if (b[2])
                a = a + normalize(b[1] - a) * d.chSkip;
            cuts = append(cuts, bar(context, id + ("c" ~ n), a, b[1], d.chW, d.zBot - 1 * millimeter, d.chD + 1 * millimeter)); n += 1;
        }
        opBoolean(context, id + "cuts", { "targets" : qSubtraction(qCreatedBy(id, EntityType.BODY), qUnion(cuts)), "tools" : qUnion(cuts), "operationType" : BooleanOperationType.SUBTRACTION });
    });

// ---------- helpers ----------
function xy(p is Vector) returns Vector
{
    return vector(p[0], p[1]);
}

function mkBox(context is Context, id is Id, lo is Vector, hi is Vector) returns Query
{
    fCuboid(context, id, { "corner1" : lo, "corner2" : hi });
    return qCreatedBy(id, EntityType.BODY);
}

function cyl(context is Context, id is Id, c is Vector, z0 is ValueWithUnits, z1 is ValueWithUnits, dia is ValueWithUnits) returns Query
{
    fCylinder(context, id, { "bottomCenter" : vector(c[0], c[1], z0), "topCenter" : vector(c[0], c[1], z1), "radius" : dia / 2 });
    return qCreatedBy(id, EntityType.BODY);
}

// straight bar of width w from a to b (xy), z0..z0+h, square ends (no end caps)
function bar(context is Context, id is Id, a is Vector, b is Vector, w is ValueWithUnits, z0 is ValueWithUnits, h is ValueWithUnits) returns Query
{
    const u = normalize(b - a);
    const nrm = vector(-u[1], u[0]) * (w / 2);
    const pl = plane(vector(0, 0, 1) * z0, vector(0, 0, 1), vector(1, 0, 0));
    const pts = [a + nrm, b + nrm, b - nrm, a - nrm];
    var sk = newSketchOnPlane(context, id + "sk", { "sketchPlane" : pl });
    skPolyline(sk, "p", { "points" : concatenateArrays([pts, [pts[0]]]) });
    skSolve(sk);
    opExtrude(context, id + "ex", { "entities" : qSketchRegion(id + "sk"), "direction" : vector(0, 0, 1), "endBound" : BoundingType.BLIND, "endDepth" : h });
    opDeleteBodies(context, id + "del", { "entities" : qCreatedBy(id + "sk", EntityType.BODY) });
    return qCreatedBy(id + "ex", EntityType.BODY);
}

// polygon in the YZ plane (points as (y, z)), extruded along +X from x0 to x1
function yzPrism(context is Context, id is Id, pts is array, x0 is ValueWithUnits, x1 is ValueWithUnits) returns Query
{
    const pl = plane(vector(x0, 0 * millimeter, 0 * millimeter), vector(1, 0, 0), vector(0, 1, 0));
    var pts2 = [];
    for (var p in pts)
        pts2 = append(pts2, vector(p[0], p[1]));   // plane x-dir = world Y, plane y-dir = normal x xDir = world Z
    var sk = newSketchOnPlane(context, id + "sk", { "sketchPlane" : pl });
    skPolyline(sk, "p", { "points" : concatenateArrays([pts2, [pts2[0]]]) });
    skSolve(sk);
    opExtrude(context, id + "ex", { "entities" : qSketchRegion(id + "sk"), "direction" : vector(1, 0, 0), "endBound" : BoundingType.BLIND, "endDepth" : x1 - x0 });
    opDeleteBodies(context, id + "del", { "entities" : qCreatedBy(id + "sk", EntityType.BODY) });
    return qCreatedBy(id + "ex", EntityType.BODY);
}
