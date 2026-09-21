# Onshape MCP — state and findings (2026-09-21)

Connection: mcporter + OAuth dynamic client registration, token in
`~/.mcporter/credentials.json`. Verified: whoami -> IEatCodeDaily, 14 tools.

## Tool inventory (fs-mcp.labs.onshape.app/mcp)
FeatureScript-centric: test_featurescript (raw lambda), test_feature,
create_geometry (runs code in a throwaway workspace), create/get/
put_featurescript, list/create_feature_studios, whoami/logout,
api-usage. **No document-creation tools** — a doc must exist first
(create it in the browser, then hand over did/wid).

## FeatureScript findings (all verified against the live server)
- stdlib version: 3083 (`FeatureScript 3083;`, import 3083.0)
- evaluator reachable via test_featurescript with a bare lambda; errors come
  back as notices with real messages — usable feedback loop
- `opSphere` with literal `vector([...]) * millimeter` works
- **`plane { origin : ..., normal : ..., xDirection : ... }` map literal does
  not parse** ("no features found" wrapper hides the real parse error)
- `plane(origin, normal, xDir)` function-call form parses fine
- sketch on a literal plane evaluates but yields NO faces:
  qSketchRegion/qCreatedBy both fail opExtrude with CANNOT_RESOLVE_ENTITIES.
  Suspect newSketchOnPlane needs a plane QUERY (e.g. a real datum), not a
  plane value, in this server's sandbox.

## Next step
Create an Onshape document in the browser, give me the did + wid (from the
URL), then: create_feature_studio -> put_featurescript -> iterate. The
bars-as-extruded-circles approach is sound; the sketch-plane plumbing is
what's unresolved.
