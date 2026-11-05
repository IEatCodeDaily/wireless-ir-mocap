"""Native Onshape feature-tree builder (variables, planes, dimensioned sketches, extrudes) via REST.
Imported automatically into browser_exec; call with js passed in."""
import json, itertools

_ids = itertools.count(1)


def nid(p="e"):
    return f"{p}{next(_ids):05d}"


def q_str(s):
    return {"btType": "BTMIndividualQuery-138", "queryStatement": None, "queryString": s}


def P_q(pid, queries):
    return {"btType": "BTMParameterQueryList-148", "queries": queries, "parameterId": pid}


def P_enum(pid, enum, v):
    return {"btType": "BTMParameterEnum-145", "namespace": "", "enumName": enum, "value": v, "parameterId": pid}


def P_qty(pid, expr):
    return {"btType": "BTMParameterQuantity-147", "isInteger": False, "value": 0.0, "units": "", "expression": expr, "parameterId": pid}


def P_bool(pid, v):
    return {"btType": "BTMParameterBoolean-144", "value": v, "parameterId": pid}


def P_str(pid, v):
    return {"btType": "BTMParameterString-149", "value": v, "parameterId": pid}


def feat(ftype, name, params):
    return {"btType": "BTMFeature-134", "featureType": ftype, "name": name, "namespace": "", "suppressed": False, "parameters": params}


def variable(name, expr, desc=""):
    return feat("assignVariable", "###name = #value", [
        P_enum("mode", "VariableMode", "ASSIGNED"), P_enum("variableType", "VariableType", "LENGTH"),
        P_str("name", name), P_qty("lengthValue", expr), P_str("description", desc)])


def plane_offset(name, base_query, expr, opposite=False):
    return feat("cPlane", name, [P_q("entities", [q_str(base_query)]), P_enum("cplaneType", "CPlaneType", "OFFSET"),
                                 P_qty("offset", expr), P_bool("oppositeDirection", opposite), P_bool("flipAlignment", False),
                                 P_bool("flipNormal", False), P_qty("width", "60 mm"), P_qty("height", "60 mm")])


TOP = 'query=qCreatedBy(makeId("Top"), EntityType.FACE);'
RIGHT = 'query=qCreatedBy(makeId("Right"), EntityType.FACE);'
FRONT = 'query=qCreatedBy(makeId("Front"), EntityType.FACE);'
ORIGIN = 'query=qCreatedBy(makeId("Origin"), EntityType.VERTEX);'


def plane_of(fid):
    return f'query=qCreatedBy(makeId("{fid}"), EntityType.FACE);'


class Sketch:
    """Every vertex is a sketch point dimensioned (H and V) from the origin with an expression.
    Lines/circles are tied to those points, so all geometry follows the variables."""

    def __init__(self, name, plane_query):
        self.name, self.plane, self.ents, self.cons = name, plane_query, [], []

    def _c(self, ctype, params, eid=None):
        self.cons.append({"btType": "BTMSketchConstraint-2", "constraintType": ctype, "namespace": "", "name": "",
                          "parameters": params, "entityId": eid or nid("c")})

    def point(self, x, y, xe, ye, construction=True):
        """x,y numeric (mm) initial guess; xe, ye expressions (e.g. '#l1x'). Dimensioned from origin."""
        pid = nid("p")
        self.ents.append({"btType": "BTMSketchPoint-158", "x": x / 1000, "y": y / 1000, "isConstruction": construction,
                          "parameters": [], "namespace": "", "name": "", "entityId": pid})
        for dirn, e in (("HORIZONTAL", xe), ("VERTICAL", ye)):
            if e is None:
                continue
            if e.strip() in ("0 mm", "0"):      # on an origin axis: align instead of a zero-length dimension
                self._c("VERTICAL" if dirn == "HORIZONTAL" else "HORIZONTAL",
                        [P_str("localFirst", pid), P_q("externalSecond", [q_str(ORIGIN)])])
                continue
            self._c("DISTANCE", [P_str("localFirst", pid), P_q("externalSecond", [q_str(ORIGIN)]),
                                 P_enum("direction", "DimensionDirection", dirn), P_qty("length", f"abs({e})"),
                                 P_enum("halfSpace1", "DimensionHalfSpace", "LEFT"), P_enum("halfSpace2", "DimensionHalfSpace", "LEFT")])
        return (pid, x, y)

    def line(self, a, b, construction=False):
        lid = nid("l")
        (_, ax, ay), (_, bx, by) = a, b
        L = ((bx - ax) ** 2 + (by - ay) ** 2) ** 0.5
        self.ents.append({"btType": "BTMSketchCurveSegment-155", "isConstruction": construction,
                          "geometry": {"btType": "BTCurveGeometryLine-117", "pntX": ax / 1000, "pntY": ay / 1000,
                                       "dirX": (bx - ax) / L, "dirY": (by - ay) / L},
                          "startParam": 0.0, "endParam": L / 1000, "startPointId": f"{lid}.start", "endPointId": f"{lid}.end",
                          "centerId": "", "parameters": [], "namespace": "", "name": "", "entityId": lid})
        self._c("COINCIDENT", [P_str("localFirst", f"{lid}.start"), P_str("localSecond", a[0])])
        self._c("COINCIDENT", [P_str("localFirst", f"{lid}.end"), P_str("localSecond", b[0])])
        return lid

    def poly(self, pts, construction=False):
        return [self.line(pts[i], pts[(i + 1) % len(pts)], construction) for i in range(len(pts))]

    def circle(self, c, r_num, d_expr):
        cid = nid("o")
        (_, cx, cy) = c
        self.ents.append({"btType": "BTMSketchCurve-4", "isConstruction": False,
                          "geometry": {"btType": "BTCurveGeometryCircle-115", "radius": r_num / 1000, "clockwise": False,
                                       "xCenter": cx / 1000, "yCenter": cy / 1000, "xDir": 1.0, "yDir": 0.0},
                          "centerId": f"{cid}.center", "parameters": [], "namespace": "", "name": "", "entityId": cid})
        self._c("COINCIDENT", [P_str("localFirst", f"{cid}.center"), P_str("localSecond", c[0])])
        self._c("DIAMETER", [P_str("localFirst", cid), P_qty("length", d_expr)])
        return cid

    def json(self):
        return {"btType": "BTMSketch-151", "featureType": "newSketch", "name": self.name, "namespace": "", "suppressed": False,
                "parameters": [P_q("sketchPlane", [q_str(self.plane)]), P_bool("disableImprinting", False)],
                "entities": self.ents, "constraints": self.cons}


def extrude(name, sketch_fid, depth, op="NEW", thin=None, draft=None, start=None, opposite=False, edges=None, through=False, scope=None, draft_flip=True, start_opp=False):
    regions = P_q("entities", [{"btType": "BTMIndividualSketchRegionQuery-140", "queryStatement": None, "filterInnerLoops": True,
                                "queryString": f'query = qSketchRegion(id + "{sketch_fid}", true);', "featureId": sketch_fid}])
    ps = [P_enum("domain", "OperationDomain", "MODEL"), P_enum("bodyType", "ExtendedToolBodyType", "THIN" if thin else "SOLID"),
          P_enum("operationType", "NewBodyOperationType", op)]
    if thin:
        ps += [P_q("entities", []), P_q("wallShape", [q_str(f'query=qCreatedBy(makeId("{sketch_fid}"), EntityType.EDGE);')]),
               P_bool("midplane", True), P_qty("thickness1", thin), P_qty("thickness", thin), P_qty("thickness2", "0 mm"), P_bool("flipWall", False)]
    else:
        ps.append(regions)
    ps += [P_enum("endBound", "BoundingType", "THROUGH_ALL" if through else "BLIND"), P_qty("depth", depth),
           P_bool("oppositeDirection", opposite)]
    if draft:
        ps += [P_bool("hasDraft", True), P_qty("draftAngle", draft), P_bool("draftPullDirection", draft_flip)]
    if start:
        ps += [P_bool("startOffset", True), P_enum("startOffsetBound", "StartOffsetType", "BLIND"), P_qty("startOffsetDistance", start),
               P_bool("startOffsetOppositeDirection", start_opp)]
    if op != "NEW":
        ps += [P_bool("defaultScope", scope is None)] + ([P_q("booleanScope", [q_str(scope)])] if scope else [])
    return feat("extrude", name, ps)


def mirror_features(name, fids, plane_query):
    return feat("mirror", name, [P_enum("patternType", "MirrorType", "FEATURE"),
                                 {"btType": "BTMParameterFeatureList-1749", "featureIds": fids, "parameterId": "instanceFunction"},
                                 P_q("mirrorPlane", [q_str(plane_query)]), P_enum("operationType", "NewBodyOperationType", "ADD"),
                                 P_bool("defaultScope", True)])


def post_feature(api, js, D, W, E, f):
    st, r = api(js, "POST", f"/api/v6/partstudios/d/{D}/w/{W}/e/{E}/features", {"feature": f})
    if st != 200:
        return None, f"HTTP {st}: {str(r)[:400]}"
    return r["feature"]["featureId"], r.get("featureState", {}).get("featureStatus")


def bboxes(api, js, D, W, E):
    st, r = api(js, "GET", f"/api/partstudios/d/{D}/w/{W}/e/{E}/boundingboxes?includeHidden=false")
    if st != 200 or "lowX" not in r:
        return (st, str(r)[:160])
    return [round(r[k] * 1000, 2) for k in ("lowX", "lowY", "lowZ", "highX", "highY", "highZ")]


def volumes(api, js, D, W, E):
    st, mp = api(js, "GET", f"/api/partstudios/d/{D}/w/{W}/e/{E}/massproperties")
    return [round(b["volume"][0] * 1e9, 2) for b in mp.get("bodies", {}).values()] if st == 200 else (st, str(mp)[:200])


def new_studio(api, js, D, W, name):
    st, ps = api(js, "POST", f"/api/partstudios/d/{D}/w/{W}", {"name": name})
    return ps["id"]


def delete_element(api, js, D, W, E):
    return api(js, "DELETE", f"/api/elements/d/{D}/w/{W}/e/{E}")[0]
