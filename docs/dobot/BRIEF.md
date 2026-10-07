New task: implement Dobot Magician tracking + control in Studio (wireless-ir-mocap). Work it end to end, verify with real runs, then report.

## Starting point (already done, build on it — do not restart)
- Worktree: zephyr `~/wt/mocap-arm` (branch `feat/arm-control`, commits 5595d94 + d42bf1e, NOT pushed). Main checkout `/mnt/e/Projects/wireless-ir-mocap` has the user's uncommitted work: do not touch it.
- Already there: `crates/mocap-io/src/arm.rs` (`Arm` trait, Dobot Magician serial driver per Communication Protocol V1.1.5: 115200, header AA AA, GetPose 10, HOME 31, PTP 84, CP 90/91, queue 240-246; `SimArm`; follow law; calibration = alternating Kabsch + tool-offset solve), `server/src/arm_routes.rs` (20 Hz worker, `/api/arm/*`, `arm` WS event, `arm.json`), frontend `/arm` page + `?window=1` chrome-less pop-out windows, `RecordedArm` in the session .rrd. Tests were green (mocap-io 43/43, studio-server 166 + 1 ignored).
- Docs for you in `~/wt/mocap-arm/docs/dobot/`: `led_nominal.json` (nominal LED positions), `kin.json` (pivots, link lengths 135.00/147.00 mm), `mounts_on_arm.png`. Model frame: mm, z DOWN, J1 axis x=69.03 y=69.0.

## The physical LED layout (printed mounts, final)
- Base (fixed, one L-shaped rim on the base's right + front walls): B1, B2, B3, all facing up, same height. Scalene triangle, sides ~116/136/190 mm.
- Upper arm: one plate, U1 + U2 (45 mm apart). Forearm: one plate, F1 + F2 (~64 mm apart). LEDs face sideways (+x, the LED side).
- Tool: pen end effector (wrist is STATIC, no J4) with a clip carrying T1 + T2, 48 mm apart.
- 9 LEDs total. Only B1-B3 form a rigid ≥3-point body; every moving link has exactly 2 LEDs.

## What to build
1. **Arm pose from IR** (the point of the hardware): identify and track the 9 LEDs. Base = rigid 3-LED constellation (registered object) → gives the robot base frame in world. Each link's 2 LEDs + the joint chain (J1 vertical through base, J2/J3 parallelogram, link lengths 135/147) → solve J1, J2, J3 from IR alone (2 LEDs on a link can't give full 6-DoF; use the kinematic chain — a least-squares fit of (J1, J2, J3) to all 6 moving LEDs given the base frame is the clean way). Report IR-estimated joints vs Dobot-reported joints live; record both in the .rrd (`RecordedArm` already exists — extend it).
2. **Calibration update**: current code expects a 4-LED rigid `dobot-ee` tool plate. Replace with the real layout: solve base-frame registration from B1-B3 + per-LED offsets on each link (nominal values in `led_nominal.json` as the initial guess; LED positions on links are NOT precise — calibration must solve them). Calibration = drive the arm through a pose set, collect (reported joints, observed LEDs), solve offsets + base transform, report per-LED residual RMS. Freeze after calibration (no continuous re-fitting except in follow mode).
3. **Control**: keep the existing jog/home/PTP/stop and follow-a-dot; follow mode should use the T1/T2 midpoint (pen) as the tool point and must stop on target loss. Workspace clamp + a no-go zone so the arm never drives the end effector below the base rim height near the base (z < ~55 mm above the table within ~120 mm of the J1 axis) — the printed base rim is there.
4. **UI** on the existing `/arm` page: live 3D of IR-estimated arm skeleton overlaid on the reported one, per-joint error (deg) and per-LED residual (mm) color-coded, calibration wizard (start / progress / result with RMS), and LED identity status (which of the 9 are seen). Dense, color-coded, 2-3 columns, explicit numbers.

## Rules
- Load skills first with skill_view: `terminus-fxbuilder-offload` (compile/test offload), `rendered-ui-acceptance`, `test-driven-development`. No delegate_task.
- Keep it simple: no new crates unless unavoidable; reuse tracking/registration code that already exists (rigid-body constellations, Kabsch).
- Tests: unit tests on synthetic data for (a) IK-from-LEDs recovering joints to <0.5° with noise-free LEDs and a stated bound with 1 mm noise, (b) calibration recovering perturbed LED offsets + base transform, (c) follow-mode stop-on-loss + no-go clamp. Run the FULL suites (mocap-io + studio-server, `-v`), not changed-files only.
- UI: run the server headless with SimArm, drive the page in a browser, screenshot both states (calibration result + live tracking), vision-review before committing.
- Commit to `feat/arm-control` in the worktree. Do NOT push, do NOT touch the main checkout or the dev/main branches.
- Real hardware isn't attached to this session: everything must work end to end against SimArm + simulated LED observations (add a sim LED source that renders the 9 LEDs from SimArm's pose + noise + dropouts). Say clearly what is untested on real hardware.

## Final message shape
## Result (what works, verified how) / ## Evidence (test counts, commands, screenshot paths) / ## Commits / ## Untested on hardware / ## What I need from you
