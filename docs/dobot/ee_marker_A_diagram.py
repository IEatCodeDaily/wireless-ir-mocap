"""Diagram of end-effector marker A (built from the universal marker plate's
mount and LED tube). Reads LED positions from ee_marker_A_leds.json so the
drawing matches the model."""
import json, math, itertools, pathlib
import matplotlib; matplotlib.use("Agg")
import matplotlib.pyplot as plt
from matplotlib.patches import Circle, Rectangle, FancyArrowPatch, Polygon

HERE = pathlib.Path(__file__).parent
LEDS = list(json.load(open(HERE / "ee_marker_A_leds.json"))["leds_dome_centre"].items())
MC = (0.0, 10.0)                                   # old mount centre (screw)
CH_W, SLOT_W, PAD_R = 14, 6, 9
MOUNT = (-12.55, -1.70, 25.1, 22.7)                # old mount block footprint
Z_BOT, Z_TOP = -18.17, -13.17

fig = plt.figure(figsize=(16, 9))
ax = fig.add_axes([0.05, 0.08, 0.55, 0.85]); sx = fig.add_axes([0.65, 0.55, 0.33, 0.36]); cx = fig.add_axes([0.65, 0.07, 0.33, 0.38])

# ---- top view ---------------------------------------------------------------
for name, (x, y, z) in LEDS:
    a = math.atan2(y - MC[1], x - MC[0]); L = math.hypot(x - MC[0], y - MC[1]); c, s = math.cos(a), math.sin(a)
    def band(w, x0=0.0):
        return [(MC[0] + x0 * c + s * w / 2, MC[1] + x0 * s - c * w / 2), (MC[0] + L * c + s * w / 2, MC[1] + L * s - c * w / 2),
                (MC[0] + L * c - s * w / 2, MC[1] + L * s + c * w / 2), (MC[0] + x0 * c - s * w / 2, MC[1] + x0 * s + c * w / 2)]
    ax.add_patch(Polygon(band(CH_W), fc="#cfd8dc", ec="#455a64", lw=1))
    ax.add_patch(Polygon(band(SLOT_W, 13), fc="none", ec="#e65100", lw=1.2, ls="--"))   # slot underneath
    ax.add_patch(Circle((x, y), PAD_R, fc="#ffcc80" if z > 20 else "#fff3e0", ec="#455a64", lw=1.2))
    ax.add_patch(Circle((x, y), 6.5, fc="none", ec="#455a64", lw=.8))
    ax.add_patch(Circle((x, y), 2.6, fc="#b71c1c"))
    dx, dy, ha = {"L1": (0, -14, "center"), "L2": (-6, -14, "center"), "L3": (0, 14, "center"), "L4": (0, 14, "center")}[name]
    ax.annotate(f"{name}  ({x:.0f}, {y:.0f})  dome z {z:.1f}\n{'raised 30 mm' if z > 20 else 'low (old tube)'}", (x, y),
                xytext=(x + dx, y + dy), ha=ha, va="bottom" if dy > 0 else "top", fontsize=10, weight="bold",
                bbox=dict(fc="white", ec="none", alpha=.85, pad=1))
ax.add_patch(Rectangle(MOUNT[:2], MOUNT[2], MOUNT[3], fc="#78909c", ec="#263238", lw=1.4))
ax.add_patch(Circle(MC, 7.5, fc="none", ec="white", lw=1, ls=":")); ax.add_patch(Circle(MC, 2.3, fc="white"))
ax.annotate("mount block = universal marker plate\n(imported unchanged: same walls, lip,\nM4 hole + counterbore from below)",
            (-6, 21), xytext=(-75, 70), fontsize=9, ha="center", arrowprops=dict(arrowstyle="->"), bbox=dict(fc="white", ec="#90a4ae", pad=2))
pairs = sorted((math.dist(p, q), i, j) for (i, (_, p)), (j, (_, q)) in itertools.combinations(enumerate(LEDS), 2))
for d, i, j in pairs[:3]:
    p, q = LEDS[i][1], LEDS[j][1]
    ax.add_patch(FancyArrowPatch(p[:2], q[:2], arrowstyle="<->", color="#1565c0", lw=1, mutation_scale=10))
    mx, my = (p[0] + q[0]) / 2, (p[1] + q[1]) / 2; nx, ny = -(q[1] - p[1]), (q[0] - p[0]); k = 9 / math.hypot(nx, ny)
    if nx * (mx - MC[0]) + ny * (my - MC[1]) < 0: k = -k            # push tag outward, away from the mount
    ax.text(mx + nx * k, my + ny * k, f"{d:.0f}", color="#1565c0", fontsize=9, weight="bold", ha="center", va="center",
            bbox=dict(fc="white", ec="#1565c0", pad=1, lw=.5))
assert pairs[0][0] > 110, "LEDs closer than the blob-merge limit"
ax.plot([], [], color="#e65100", ls="--", label="cable slot under each arm (C channel, open downward)")
ax.plot([], [], color="#1565c0", label="3 closest LED pairs, 3-D mm (>= 110 keeps blobs apart)")
ax.scatter([], [], s=80, fc="#fff3e0", ec="#455a64", label="low LED: old tube on 5 mm arm")
ax.scatter([], [], s=80, fc="#ffcc80", ec="#455a64", label="raised LED: old tube on 30 mm riser")
ax.legend(loc="lower right", fontsize=8, framealpha=.95)
ax.set_aspect("equal"); ax.set_xlim(-195, 175); ax.set_ylim(-235, 105); ax.grid(alpha=.25)
ax.set_xlabel("X (mm)"); ax.set_ylabel("Y (mm), +Y = into socket / toward wrist")
ax.set_title("Marker A - top view (tool frame, same as universal marker plate)", weight="bold")

# ---- side elevation (view from -Y, so L1/L4 at same X are offset by depth) ----
sx.add_patch(Rectangle((-145, Z_BOT), 250, Z_TOP - Z_BOT, fc="#cfd8dc", ec="#455a64", alpha=.6))
sx.add_patch(Rectangle((MOUNT[0], Z_BOT), MOUNT[2], -7.17 - Z_BOT, fc="#78909c", ec="#263238"))
for name, (x, y, z) in LEDS:
    top = 0.83 + (30 if z > 20 else 0)
    if z > 20: sx.add_patch(Rectangle((x - PAD_R, Z_BOT), 2 * PAD_R, 30 + Z_TOP - Z_BOT, fc="#ffcc80", ec="#455a64", alpha=.9))
    sx.add_patch(Rectangle((x - 6.5, top - 14), 13, 14, fc="#eceff1", ec="#455a64"))
    sx.plot([x, x], [Z_BOT, top], color="#e65100", lw=1.4, ls="--")
    sx.add_patch(Circle((x, z), 2.6, fc="#b71c1c"))
    label = {"L4": "L4 (L1 hidden behind)", "L1": None}.get(name, name)
    if label: sx.text(x, (top + 9) if z > 20 else (Z_BOT - 8), label, ha="center", fontsize=8, weight="bold")
sx.annotate("", (118, 36.43), (118, 6.43), arrowprops=dict(arrowstyle="<->")); sx.text(121, 21, "30", fontsize=9, va="center")
sx.set_xlim(-160, 135); sx.set_ylim(-32, 52); sx.set_aspect("equal"); sx.grid(alpha=.25)
sx.set_title("Side elevation (X-Z): dashed = straight hole, bottom to LED", weight="bold", fontsize=10)
sx.set_xlabel("X (mm)"); sx.set_ylabel("Z (mm)")

# ---- arm cross-section ------------------------------------------------------
cx.add_patch(Polygon([(-7, 0), (7, 0), (7, 5), (-7, 5)], fc="#cfd8dc", ec="#455a64"))
cx.add_patch(Rectangle((-3, -0.01), 6, 3.0, fc="white", ec="#e65100", lw=1.2))
for k, dx in enumerate((-1.2, 1.2)): cx.add_patch(Circle((dx, 1.4), 0.55, fc="#e65100" if k else "#212121"))
cx.annotate("cable slot 6 x 3 mm,\nopen at the bottom", (2.5, 1.4), xytext=(9, 1.0), fontsize=9, arrowprops=dict(arrowstyle="->"))
cx.annotate("roof 2 mm", (0, 4.2), xytext=(9, 6.5), fontsize=9, arrowprops=dict(arrowstyle="->"))
cx.text(-12.5, -1.6, "arm 14 x 5 mm (same thickness as old plate)", ha="left", fontsize=9)
cx.text(-12.5, 10.5, "Arm section (C channel facing down)", weight="bold", fontsize=10)
cx.text(-12.5, -3.6, "Wiring: from the old mount area, each LED pair runs\nalong its arm slot to the pad, then straight up the\n5.2 mm hole into the LED tube (like the old plate).\nCaliper the printed dome centres -> rigid_bodies.json.", fontsize=8.5, va="top")
cx.set_xlim(-13, 20); cx.set_ylim(-9, 11); cx.set_aspect("equal"); cx.axis("off")

out = HERE / "ee_marker_A_diagram.png"; fig.savefig(out, dpi=110); print(out)
