LAYOUT CHANGE (supersedes the LED layout in BRIEF.md — adjust what you're building, don't restart):

1. Tool / end effector: a CUSTOM rigid end effector now slides into the Dobot's 12 mm square end socket (clamped by the stock thumbscrew) and carries a RIGID 4-LED marker T1..T4 plus a vertical 10 mm pen. It is a full 6-DoF rigid body on its own — register it as a constellation and use it as the tool frame.
   Tool frame (mm): origin = shank axis at the socket front face, +Y into the socket (toward the wrist), +Z up, X across. Pen axis vertical at (X 0, Y -14).
   LED dome centres:  T1 (8.0, -53.0, 14.75)   T2 (-31.0, -47.0, 14.75)   T3 (-32.0, -17.0, 14.75)   T4 (31.0, -12.0, 14.75)
   All 6 pairwise distances are distinct (30.0 / 39.5 / 47.0 / 53.8 / 63.2 / 71.2 mm) -> identity is unambiguous.
   It is keyed into the socket (square shank), so the tool->wrist transform is nominally fixed; calibration still refines it (print tolerance) and solves the pen tip height (pen is set by hand).
   Follow mode: tool point = the pen tip.
2. Arm link LED holders: the user is modelling these himself — LED count/positions on the upper arm and forearm are NOT final. Make link LEDs data-driven (a config listing LEDs per link with nominal positions, any count >= 1), and keep IK-from-LEDs working with whatever is configured; the 4-LED tool + 3-LED base alone must already give a usable arm estimate (tool pose + base frame -> J1..J3 by IK).
3. Base: unchanged (B1..B3 on the L rim).
Files: /mnt/e/Downloads/dobot_stl/end_effector_leds.json has the same numbers.
