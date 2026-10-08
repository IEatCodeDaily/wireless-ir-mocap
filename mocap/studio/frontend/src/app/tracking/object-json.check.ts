/* ponytail: Paste JSON accepts the shapes people copy. Run: node --experimental-strip-types src/app/tracking/object-json.check.ts */
import assert from "node:assert/strict";
import { parseObjectJson } from "./tracks.ts";

const leds = '{"frame":"tool","leds_dome_centre":{"T1":[-50,-6,32.75],"T2":[47,-21,32.75],"T3":[-28,-66,32.75],"T4":[48,-71,32.75]}}';
assert.deepEqual(parseObjectJson(leds).rows, [["-50", "-6", "32.75"], ["47", "-21", "32.75"], ["-28", "-66", "32.75"], ["48", "-71", "32.75"]]);
assert.equal(parseObjectJson('{"name":"wand","points_mm":[[0,0,0],[150,0,0],[0,200,0]]}').name, "wand");
assert.equal(parseObjectJson("[[1,2,3],[4,5,6],[7,8,9]]").rows.length, 3);
assert.throws(() => parseObjectJson('{"a":1}'));
console.log("PASS object-json.check");
