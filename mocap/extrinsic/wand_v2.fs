FeatureScript 3083;
import(path : "onshape/std/common.fs", version : "3083.0");

// cylinder between two points, radius r
function wandBar(context is Context, id is Id, p is Vector, q is Vector, r is ValueWithUnits)
{
    const axis = normalize(q - p);
    const pln = plane(p, axis, vector([0, 0, 1]) * millimeter);
    const sk = newSketchOnPlane(context, id + "sk", { "sketchPlane" : pln });
    skCircle(sk, "c", { "center" : vector(0, 0) * millimeter, "radius" : r });
    skSolve(sk);
    opExtrude(context, id + "ex", {
            "entities" : qSketchRegion(id + "sk"),
            "direction" : axis,
            "endBound" : BoundingType.BLIND,
            "endDepth" : norm(q - p),
            "defaultScope" : false,
            "bodyType" : ToolBodyType.SOLID
    });
}

annotation { "Feature Type Name" : "IR Calibration Wand" }
export const irWand = defineFeature(function(context is Context, id is Id, definition is map)
    precondition { }
    {
        const pA = vector([0.0000, 0.0000, 0]) * millimeter;
        const pB = vector([230.0000, 0.0000, 0]) * millimeter;
        const pC = vector([139.1304, 143.6758, 0]) * millimeter;
        const headR = 9 * millimeter;

        // head truss: three bars + joint spheres
        wandBar(context, id + "barAB", pA, pB, headR);
        wandBar(context, id + "barAC", pA, pC, headR);
        wandBar(context, id + "barBC", pB, pC, headR);
        opSphere(context, id + "sphA", { "center" : pA, "radius" : headR });
        opSphere(context, id + "sphB", { "center" : pB, "radius" : headR });
        opSphere(context, id + "sphC", { "center" : pC, "radius" : headR });

    },
    { });
