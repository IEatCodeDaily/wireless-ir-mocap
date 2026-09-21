"""Illustrate the calibration wand: coplanar fixture, multi-Z waving.

Two panels:
  1. The flat plate itself (top view) - all three LEDs coplanar, that is fine.
  2. The wave path (side + top) - the OPERATOR provides the Z variation by
     sweeping the plate through the volume at different heights and tilts.
"""
import math

import matplotlib
matplotlib.use("Agg")
import matplotlib.pyplot as plt
import numpy as np

# triangle from the build sheet
A = np.array([0.0, 0.0])
B = np.array([230.0, 0.0])
cx = (200.0**2 + 230.0**2 - 170.0**2) / (2 * 230.0)
C = np.array([cx, math.sqrt(200.0**2 - cx**2)])
cent = (A + B + C) / 3
hdir = (A - cent) / np.linalg.norm(A - cent)

fig = plt.figure(figsize=(14, 6), facecolor="white")

# ---- panel 1: the plate, top view ------------------------------------------
ax1 = fig.add_subplot(1, 2, 1)
tri = plt.Polygon([A, B, C], closed=True, fill=True,
                  facecolor="#dce6f2", edgecolor="#2b4c7e", lw=2.5)
ax1.add_patch(tri)

# offset outline (12 mm) - approximate by scaling about centroid
scale = 1.14
for p, q, name in ((A, B, "AB=230"), (A, C, "AC=200"), (B, C, "BC=170")):
    m = (p + q) / 2
    d = (q - p) / np.linalg.norm(q - p)
    n = np.array([-d[1], d[0]])
    if np.dot(cent - m, n) < 0:
        n = -n
    off = n * 12
    ax1.annotate("", xy=tuple((q - m) * scale + m + off),
                 xytext=tuple((p - m) * scale + m + off),
                 arrowprops=dict(arrowstyle="<->", color="#888", lw=1))
    mtxt = (m - cent) * 1.05 + cent + off * 2.2
    ax1.text(*mtxt, name, ha="center", va="center", fontsize=10, color="#444")

for p, name in ((A, "A"), (B, "B"), (C, "C")):
    ax1.plot(*p, "o", ms=14, color="#d62728", zorder=5)
    ax1.annotate(f"{name}\nLED", p, textcoords="offset points", xytext=(0, 14),
                 ha="center", fontsize=11, fontweight="bold", color="#7a1010")

# handle + switch marks along AB
for x, label, col in ((40, "ziptie", "#666"), (115, "ziptie", "#666"),
                      (190, "ziptie", "#666")):
    pos = A + (B - A) * (x / 230)
    ax1.plot(*pos, "s", ms=9, color=col, zorder=5)
sw = B + (A - B) * (30 / 230)
ax1.plot(*sw, "D", ms=11, color="#2ca02c", zorder=6)
ax1.annotate("latch\nswitch", sw, textcoords="offset points", xytext=(6, -26),
             fontsize=9, color="#1a6b1a")
hold_c = A + (B - A) * (115 / 230) - hdir * 14
ax1.annotate("18650 holder\n(zip to this edge)", hold_c,
             textcoords="offset points", xytext=(-10, -34), fontsize=9)
ax1.set_title("1. The PLATE: all 3 LEDs coplanar (Z identical)\n"
              "that is fine - the plate is just a rigid ruler",
              fontsize=11)
ax1.set_aspect("equal")
ax1.set_xlim(-80, 290)
ax1.set_ylim(-90, 210)
ax1.axis("off")

# ---- panel 2: the waving provides Z ----------------------------------------
ax2 = fig.add_subplot(1, 2, 2, projection="3d")
ax2.set_facecolor("white")

# a few plate poses through the volume: (x, y, z, tilt)
poses = [
    (-40, 0,   40,  25, "far"),
    (-10, 30,  160, 0,  ""),
    (30, -20,  300, -20, ""),
    (70, 40,   450, 15, "near"),
    (0,  0,    580, -10, ""),
]
cam_x, cam_y = -520, 0          # one camera position for illustration

for i, (px, py, pz, tilt, tag) in enumerate(poses):
    # plate local axes rotated about Y (pitch) then placed
    t = math.radians(tilt)
    ex = np.array([math.cos(t), 0, -math.sin(t)]) * 115   # half of AB
    ey = np.array([0, 1, 0]) * (100 / 2)
    o = np.array([px, py, pz])
    vA, vB = o - ex, o + ex
    vC = o + np.array([-ex[0] * 0.61, 100.0, -ex[2] * 0.61])
    tri = np.array([vA, vB, vC])
    tri2 = np.vstack([tri, tri[0]])
    col = "#2b4c7e" if i % 2 == 0 else "#6d8fc0"
    ax2.plot(tri2[:, 0], tri2[:, 1], tri2[:, 2], color=col, lw=1.6, alpha=0.9)
    # LED dots
    for v in (vA, vB, vC):
        ax2.scatter(*v, color="#d62728", s=14, alpha=0.9)
    # camera rays from one LED to the camera to show varying rays
    if i in (0, 2, 4):
        for v in (vA, vB, vC):
            ax2.plot([v[0], cam_x], [v[1], cam_y], [v[2], v[2] * 0 + 300],
                     color="#d62728", lw=0.4, alpha=0.25)
    if tag:
        ax2.text(px, py, pz + 70, tag, fontsize=9, color="#2b4c7e")

ax2.scatter(*[cam_x, cam_y, 300], color="black", marker="^", s=90)
ax2.text(cam_x, cam_y, 380, "camera", fontsize=9)

ax2.set_title("2. The WAVE: same plate, swept far/near + tilted\n"
              "Z (and angle) VARIATION comes from this - it is what makes "
              "the solve non-degenerate", fontsize=11)
ax2.set_xlabel("toward cameras")
ax2.set_ylabel("lateral")
ax2.set_zlabel("height (the Z variation)")
ax2.view_init(elev=22, azim=-60)
ax2.set_box_aspect((2.2, 1.0, 1.0))

plt.tight_layout()
out = r"E:\Projects\wireless-ir-mocap\mocap\extrinsic\wand_wave_illustration.png"
plt.savefig(out, dpi=130, bbox_inches="tight")
print("wrote", out)
