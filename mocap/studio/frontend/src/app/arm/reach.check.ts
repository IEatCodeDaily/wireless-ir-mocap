/* ponytail: the page's reach check must agree with the server's (arm.rs
 * reach_golden_table_for_the_page). Run: node --experimental-strip-types src/app/arm/reach.check.ts */
import assert from "node:assert/strict";
import { reachable } from "./reach.ts";

const ws = { r_min_mm: 150, r_max_mm: 300, z_min_mm: -30, z_max_mm: 130, yaw_max_deg: 90, no_go_r_mm: 120, no_go_z_mm: -83 };
const tool: [number, number, number] = [59.7, 0, 0];
const golden: [[number, number, number], boolean][] = [[[230, 60, 40], true], [[175, 0, 105], false], [[300, 0, 100], true], [[150, -150, -30], true],
  [[290, 0, 125], true], [[160, 0, 120], false], [[200, 0, -30], true], [[260, 0, 130], true], [[400, 0, 0], false], [[100, 0, -120], false]];
for (const [p, want] of golden) assert.equal(reachable(p, ws, tool) === null, want, `${p}: ${reachable(p, ws, tool)}`);
console.log("PASS reach.check");
