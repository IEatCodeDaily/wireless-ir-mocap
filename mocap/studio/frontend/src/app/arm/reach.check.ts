/* ponytail: the page's reach check must agree with the server's (arm.rs
 * reach_golden_table_for_the_page). Run: node --experimental-strip-types src/app/arm/reach.check.ts */
import assert from "node:assert/strict";
import { nearest, reachable } from "./reach.ts";

const ws = { floor_z_mm: -128, no_go_r_mm: 120, no_go_z_mm: -83, joint_limits: [[-90, 90], [0, 85], [-10, 90]] as [number, number][] };
const tool: [number, number, number] = [59.7, 0, 0];
const golden: [[number, number, number], boolean][] = [[[230, 60, 40], true], [[175, 0, 105], false], [[300, 0, 100], false], [[240, 0, 60], true], [[150, -150, -30], true],
  [[140, 0, 0], true], [[125, 0, 0], false], [[160, 0, 120], false], [[220, 0, 150], true], [[260, 0, -133], false], [[400, 0, 0], false], [[100, 0, -120], false],
  [[10, -250, 0], true], [[-10, -250, 0], false]];
for (const [p, want] of golden) assert.equal(reachable(p, ws, tool) === null, want, `${p}: ${reachable(p, ws, tool)}`);
const n = nearest([450, 0, 0], [250, 0, 0], ws, tool)!;
assert.ok(!reachable(n, ws, tool) && reachable([n[0] + 0.5, 0, 0], ws, tool), `nearest ${n}`);
console.log("PASS reach.check");
