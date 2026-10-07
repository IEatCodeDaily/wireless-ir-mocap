LAYOUT CHANGE (supersedes the LED layout in BRIEF.md — adjust what you're building, don't restart):

1. Tool / end effector: the pen now carries a RIGID 4-LED marker T1..T4 (not 2). It is a full 6-DoF rigid body on its own — register it as a constellation and use it as the tool frame. LED centres in the marker frame (z up along the pen, origin on the pen axis at the marker's bottom face, LED tips ~16 mm up), mm:
   T1 (34.00, 0.00)   T2 (17.94, 32.36)   T3 (-32.89, 11.97)   T4 (-16.22, -33.26)
   All 6 pairwise distances are distinct (36.1 / 48.2 / 54.8 / 60.2 / 68.0 / 74.0 mm) -> identity is unambiguous. Calibration still solves the marker-to-tool offset (pen tip) since the clip height on the pen is set by hand.
   Follow mode: tool point = the solved pen tip from this marker, not a 2-LED midpoint.
2. Arm link LED holders: the user is modelling these himself — LED count/positions on the upper arm and forearm are NOT final. Make link LEDs data-driven (a config listing LEDs per link with nominal positions, any count >= 1), and keep IK-from-LEDs working with whatever is configured; the 4-LED tool + 3-LED base alone must already give a usable arm estimate (tool pose + base frame -> J1..J3 by IK).
3. Base: unchanged (B1..B3 on the L rim).
Files: /mnt/e/Downloads/dobot_stl/pen_marker_leds.json has the same numbers.
