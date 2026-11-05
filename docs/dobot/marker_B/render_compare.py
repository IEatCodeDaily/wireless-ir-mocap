"""Side-by-side render of both ee_marker_B designs with the same views/colours (Zephyr review).
Rows: opus, gpt. Cols: iso, front (x-z), side (y-z), top (x-y). Gripper (largest tool, opus registration, J4 0) shown in each.
Run: colenv/bin/python render_compare.py -> compare_both.png"""
import json, numpy as np, trimesh, matplotlib
matplotlib.use("Agg")
import matplotlib.pyplot as plt
from mpl_toolkits.mplot3d.art3d import Poly3DCollection
B = "/mnt/e/Projects/wireless-ir-mocap/docs/dobot/marker_B"; S = "/mnt/e/Downloads/dobot_stl"
T0 = np.array([0, -275.85, 158.7])
L = lambda f: trimesh.load(f, force="mesh")


def tf(m):
    m = m.copy(); m.apply_translation(-T0); return m


def dec(m, n):
    return m if len(m.faces) <= n else trimesh.Trimesh(m.vertices, m.faces[np.random.default_rng(0).choice(len(m.faces), n, replace=False)])  # ponytail: random face subsample, render only


bracket = dec(tf(L(f"{S}/end_effector_mount.stl")), 3000)
fore = dec(tf(L(f"{S}/forearm.stl")), 3000)
grip = dec(tf(L(f"{B}/opus/tools/gripper/gripper_registered.stl")), 4000)
leds = {k: list(json.load(open(f"{B}/{k}/ee_marker_B_leds.json"))["leds_dome_centre"].values()) for k in ("opus", "gpt")}
mk = {"opus": L(f"{B}/opus/ee_marker_B.stl"), "gpt": L(f"{B}/gpt/ee_marker_B.stl")}
hw = {"opus": L(f"{B}/opus/ee_marker_B_hardware.stl"), "gpt": L(f"{B}/gpt/fasteners.stl")}
views = [("iso", 22, -60), ("front (x-z)", 0, -90), ("side (y-z)", 0, 0), ("top (x-y)", 90, -90)]
fig = plt.figure(figsize=(20, 10.5))
for r, k in enumerate(("opus", "gpt")):
    for c, (name, el, az) in enumerate(views):
        ax = fig.add_subplot(2, 4, r * 4 + c + 1, projection="3d")
        for m, col, a in ((fore, "0.75", 0.12), (bracket, "0.25", 0.5), (grip, "tab:blue", 0.18),
                          (dec(mk[k], 6000), "tab:orange", 1.0), (hw[k], "red", 1.0)):
            ax.add_collection3d(Poly3DCollection(m.vertices[m.faces], facecolor=col, alpha=a, edgecolor="none"))
        for i, p in enumerate(leds[k]):
            ax.scatter(*p, s=40, c="red", depthshade=False); ax.text(p[0], p[1], p[2] + 8, f"L{i+1}", fontsize=8)
        ax.set_xlim(-110, 110); ax.set_ylim(-110, 110); ax.set_zlim(-110, 110); ax.set_box_aspect((1, 1, 1))
        ax.view_init(el, az); ax.set_xlabel("x"); ax.set_ylabel("y (into socket)"); ax.set_zlabel("z")
        ax.set_title(f"{k.upper()} - {name}", fontsize=11)
fig.suptitle("ee_marker_B round 3: marker orange, screw/LEDs red, gripper blue (J4 0), wrist bracket dark, forearm light  [socket frame, mm]", fontsize=13)
plt.tight_layout(); plt.savefig(f"{B}/compare_both.png", dpi=90)
print("ok")
