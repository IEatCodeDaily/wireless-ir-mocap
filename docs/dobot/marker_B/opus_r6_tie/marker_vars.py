"""ee_marker_B round 6: single source of truth for the variables (Onshape #variables == CadQuery twin).
Opus round-5 mount + LED layout, raised arm like the GPT design: base bars on the bed -> two piers -> arms at #armZ
-> plain LED tubes (no conical feet, no gussets). Frame: tool-socket frame, mm, +Y into the socket, +Z up."""
import re

VARS = [
    # mount (stock universal plate block)
    ("zBot", "-18.17 mm", "print bed / bottom of the plate"),
    ("floorT", "5 mm", "plate floor thickness"),
    ("zFloor", "#zBot + #floorT", "top of the floor"),
    ("railH", "6 mm", "side rail height above the floor"),
    ("zRail", "#zFloor + #railH", "rail top"),
    ("xIn", "10.15 mm", "bracket half-width = rail inner face x"),
    ("railT", "2.4 mm", "rail thickness"),
    ("xOut", "#xIn + #railT", "rail outer face x"),
    ("y0", "-1.7 mm", "block front y"),
    ("y1", "21 mm", "block back y"),
    ("lipD", "1.6 mm", "front lip depth"),
    ("lipH", "3 mm", "front lip height above floor"),
    ("screwY", "9.93 mm", "M4 screw axis y (x = 0), stock plate"),
    ("cbD", "15 mm", "counterbore diameter"),
    ("cbDepth", "3.8 mm", "counterbore depth from the bed"),
    ("boreM4", "4.5 mm", "screw clearance bore"),
    # side walls: grip the bracket's side faces (stop yaw about the single M4), x #xIn..#wallX each side.
    # Top slopes down toward the wrist: the forearm cheeks sweep over it (5 mm clearance) - that is the height limit.
    ("wallX", "16 mm", "side wall outer face x"),
    ("wallY0", "4.4 mm", "side wall front y (fixed tool housing in front of this)"),
    ("wallZf", "-4 mm", "side wall top at the front (y = #wallY0)"),
    ("wallZb", "-13.5 mm", "side wall top at the back (y = #y1)"),
    # frame: base bars on the bed -> piers -> raised arms
    ("barW", "6.5 mm", "bar / arm / pier width (y)"),
    ("barH", "9 mm", "arm height, pier depth (x)"),
    ("baseH", "8 mm", "base bar height (forearm limits it)"),
    ("envX", "14.5 mm", "base bars start at the block side x = +-envX"),
    ("rootRY", "10 mm", "right base bar / pier y"),
    ("rootLY", "12 mm", "left base bar / pier y"),
    ("pierX", "30 mm", "pier centre |x|"),
    ("stubL", "15 mm", "straight stub from the pier top outward to the hub"),
    ("hubD", "13 mm", "hub disc where the LED arms branch"),
    ("armZ", "54 mm", "underside of the raised arms"),
    ("chW", "2.2 mm", "wire channel width"),
    ("chD", "3 mm", "wire channel depth (from the underside)"),
    ("chSkip", "6 mm", "base-bar channel starts this far from the block"),
    # LED tubes
    ("tubeD", "9 mm", "LED tube OD"),
    ("boreD", "5.2 mm", "LED bore"),
    ("mouthD", "6 mm", "LED flange seat diameter"),
    ("mouthH", "0.8 mm", "LED flange seat depth"),
    ("dome", "5.6 mm", "LED dome centre above the seat"),
    ("l1x", "92 mm", "L1 x"), ("l1y", "-46.6 mm", "L1 y"), ("l1z", "74 mm", "L1 dome z"),
    ("l2x", "73 mm", "L2 x"), ("l2y", "19.8 mm", "L2 y"), ("l2z", "104 mm", "L2 dome z"),
    ("l3x", "-92 mm", "L3 x"), ("l3y", "43.5 mm", "L3 y"), ("l3z", "74 mm", "L3 dome z"),
    ("l4x", "-40 mm", "L4 x"), ("l4y", "-6 mm", "L4 y"), ("l4z", "108 mm", "L4 dome z"),
]

LEDS = ["l1", "l2", "l3", "l4"]
SIDE = {"l1": "R", "l2": "R", "l3": "L", "l4": "L"}
ARMS = [("R", "l1"), ("R", "l2"), ("L", "l3"), ("L", "l4"), ("R", "L")]   # raised arms; R/L = hub (no L1-L2 tie: FE showed it lowers f1, 40.3 -> 47.0 Hz without)
WIRED = [("R", "l1"), ("R", "l2"), ("L", "l3"), ("L", "l4")]                 # arms with a wire channel (not the tie)


def evaluate(over=None):
    v = {}
    for n, e, _ in VARS:
        e = (over or {}).get(n, e)
        s = re.sub(r"#(\w+)", lambda m: repr(v[m.group(1)]), e).replace("mm", "")
        v[n] = float(eval(s))
    return v


def pier_xy(v, s):
    return (v["pierX"], v["rootRY"]) if s == "R" else (-v["pierX"], v["rootLY"])


def pier_expr(s):
    return ("#pierX", "#rootRY") if s == "R" else ("-#pierX", "#rootLY")


def hub_xy(v, s):
    px, py = pier_xy(v, s); sg = 1 if s == "R" else -1
    return (px + sg * v["stubL"], py)


def hub_expr(s):
    return ("#pierX + #stubL", "#rootRY") if s == "R" else ("-(#pierX + #stubL)", "#rootLY")


def xy(v, k):
    return hub_xy(v, k) if k in ("R", "L") else (v[k + "x"], v[k + "y"])


def xy_expr(k):
    return hub_expr(k) if k in ("R", "L") else (f"#{k}x", f"#{k}y")
