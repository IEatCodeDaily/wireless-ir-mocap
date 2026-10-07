# UPDATE-2 — full reachable workspace + arm feedback ("was it moved?")

Commit on `feat/arm-control` only, no push. Small commits; keep tests green
(`mocap-io` + `studio-server`). Run builds/tests the way you have been.

## 1. Use the full allowable workspace

Today `Workspace::default()` (arm.rs ~470) is a box: r 150..300, z -30..130, yaw ±90.
It cuts off a lot of what the joints can reach (wrist can come to ~45 mm from J1 and
higher than 130). `reach()` (IK + JOINT_LIMITS) already exists — make IT the gate.

- `JOINT_LIMITS` J3 upper is 95; the Dobot manual (Magician V2 user guide, spec table)
  says forearm **-10..+90**. Set it to 90. J1 ±90, J2 0..85 are right.
- Model the J2/J3 coupling the `ponytail:` note mentions, from the manual / firmware
  behaviour: if you can't find the exact rule, reject poses with J2+J3 outside the
  range seen in our self-collision scan (docs/dobot: feasible poses have
  J2 0..85, J3 -10..90; elbow proxy J2+J3 in [-10, 175]) — keep it a single named const.
- `Workspace` becomes only: `reach()` + the base-rim no-go (keep `no_go_r_mm`/`no_go_z_mm`,
  needed once base LEDs are fitted) + a table floor `z_min` (tool tip never below the
  table; tool length comes from the current tool offset). Drop r_min/r_max/z_max/yaw as
  hard limits (yaw is J1's limit, already in reach()).
- `clamp()` today clamps in r/z/yaw space. Replace with: if `reach(p)` fails, find the
  nearest reachable point (bisect from p toward the current pose; reuse the existing
  "slide along the limit" logic in the follow step). Unit tests: points just inside each
  joint limit reach; just outside don't; nothing below the table; the old box corners
  that ARE reachable now pass.
- UI (/arm): draw the reachable envelope (side view r–z slice of reach() at current J1,
  plus J1 ±90 arc in the top view) so the user sees the real limits. Jog/click targets
  outside it snap to the nearest reachable point with a visible "clamped" hint.
- Keep a per-arm override (settings) so the user can tighten limits after a jog test.

## 2. Show feedback + detect "someone moved the arm"

Facts (Dobot protocol v1.1.3, wiki.idiot.io/_media/dobot-magician-communication-protocol-v1.1.3.pdf):
- Steppers are open loop. `GetPose` (id 10) returns the controller's **step-count**
  pose (x,y,z,r + 4 joint angles) — it does NOT change if the arm is pushed.
- Rear-arm/forearm have angle sensors, base has an encoder; firmware uses them for
  homing and **lost-step detection**: `SetLostStepParams` (id 170, float threshold) and
  `SetLostStepCmd` (id 171, queued) → raises an alarm in `GetAlarmsState` (id 20,
  16-byte bitfield) when the sensors disagree with the step count.
- There is no documented live "read angle sensor" command (only static-error cal, id 140).
  Before relying on that, probe ids 140/141 and any sensor-read ids your pydobot/protocol
  source shows; if a raw-angle read exists, use it directly. Report what you found.

Implement, in order of trust:
1. **IR cross-check (primary, independent):** we already track the end-effector marker
   (4 LEDs, docs/dobot/end_effector_leds.json in E:\Downloads… — the current file is in
   docs/dobot below). Each tick: IR tool pose vs `cal.to_world(GetPose)`. Residual
   > threshold (default 5 mm, configurable) for > N frames while the arm is idle or
   moving = **"arm moved / lost steps"** state. Show the residual live (number + small
   sparkline) on /arm.
2. **Controller lost-step check:** enable it at connect (`SetLostStepParams` with a sane
   threshold, default 5°, configurable), issue `SetLostStepCmd` after each move completes
   (and periodically while idle, e.g. 2 s), decode `GetAlarmsState` bits into named alarms
   (joint limit vs lost step vs other) instead of today's any-byte-non-zero bool.
3. **UI:** on /arm show live joint angles J1–J3 + xyz (from GetPose), IR pose, residual,
   alarm list with names, and a red banner "Arm position no longer trusted — re-home"
   when 1 or 2 fires, with a **Re-home** button (existing home()) and **Clear alarms**.
   Pause follow mode and any streaming while the banner is up.
4. Record these (residual, alarms, trusted flag) into the session recording next to
   `RecordedArm` so ground-truth runs can drop untrusted frames.

Sim: SimArm gets a `bump(dx)` test hook that offsets the true tool pose without changing
GetPose; test that the IR residual trips the state and follow pauses.

## Files
- docs/dobot/end_effector_leds.json — updated: posts raised 15 mm, LED dome centres now
  z = 32.75 in the tool frame (x,y unchanged). Update anything that hard-codes 14.75/17.75.
