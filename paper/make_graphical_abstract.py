"""Graphical abstract for the IEEE Sensors Letters submission (IEEE spec: 660x295 px landscape, labels only,
sans-serif >= 16 px). Rendered at 4x (2640x1180 px, 400 dpi) so it downsamples cleanly.
Panels: (1) the real bench - four ESP32-S3 + OV5640 nodes and the logic analyzer, (2) Wi-Fi FTM clock alignment,
(3) IR tracking of the robot-arm LED calibrator. Every number comes from figures/numbers.tex (make_figures.py,
asserted there) or from the dataset file it plots; nothing is typed by hand.
Output: figures/graphical_abstract.{png,pdf,jpg}."""
import json, re
from pathlib import Path
import numpy as np
import matplotlib
matplotlib.use("Agg")
import matplotlib.pyplot as plt
from matplotlib.patches import FancyArrowPatch, FancyBboxPatch
from PIL import Image

HERE = Path(__file__).resolve().parent
DATA = next(d for d in (HERE.parent, Path("/mnt/e/Projects/ftm-camera-timesync-dataset")) if (d / "timesync-2026-09-09").is_dir())
N = dict(re.findall(r"\\newcommand\{\\(\w+)\}\{([^}]*)\}", (HERE / "figures/numbers.tex").read_text()))
for k in ("LiveFourSdLo", "LiveFourSdHi", "HwJitMed", "SwJitMed", "DynVmax"):
    assert k in N, k
PHOTO = HERE / "figures/bench_photo.png"          # timesync bench (4 nodes + 24 MHz logic analyzer), Thesis v2 timesync-report

plt.rcParams.update({"font.family": "sans-serif", "font.sans-serif": ["DejaVu Sans", "Arial"], "pdf.fonttype": 42})
fig = plt.figure(figsize=(6.6, 2.95), dpi=400)
BLUE, RED, INK, GREY = "#1f5fa8", "#b03a2e", "#1a1a1a", "#4d4d4d"
FS_HEAD, FS_LAB, FS_BIG = 10, 7.2, 14
PW = 1 / 3                                                              # three equal panels
cx = [PW * (k + .5) for k in range(3)]


def head(k, l1, l2, color):
    fig.text(cx[k], .955, l1, ha="center", va="top", fontsize=FS_HEAD, weight="bold", color=color)
    fig.text(cx[k], .875, l2, ha="center", va="top", fontsize=FS_LAB, color=GREY)


def foot(k, text, color=GREY, bold=False):
    fig.text(cx[k], .045, text, ha="center", va="center", fontsize=FS_LAB, color=color, weight="bold" if bold else "normal")


# ---- panel 1: real bench photo -------------------------------------------------------------------------------
im = Image.open(PHOTO).convert("RGB"); w, h = im.size
im = im.crop((int(.115 * w), int(.315 * h), int(.835 * w), int(.895 * h)))
a1 = fig.add_axes([.012, .13, PW - .024, .66]); a1.imshow(im, aspect="auto"); a1.set_axis_off()
head(0, "Low-cost camera nodes", "ESP32-S3 + OV5640", INK)
cw, ch = im.size
for i, fx in enumerate((.065, .335, .635, .895)):                      # node labels on each board (x from the photo)
    a1.text(fx * cw, .03 * ch, f"N{i + 1}", ha="center", va="top", fontsize=FS_LAB, weight="bold", color="white",
            bbox=dict(boxstyle="round,pad=.18", fc=BLUE, ec="none"))
a1.annotate("logic analyzer", xy=(.84 * cw, .86 * ch), xytext=(.40 * cw, .80 * ch), ha="center", va="center",
            fontsize=FS_LAB - .5, color="white", weight="bold", bbox=dict(boxstyle="round,pad=.2", fc="0.12", ec="none"),
            arrowprops=dict(arrowstyle="-|>", color="white", lw=1, mutation_scale=8))
foot(0, "wires: USB power + analyzer probes only")

# ---- panel 2: Wi-Fi FTM clock alignment ------------------------------------------------------------------------
a2 = fig.add_axes([PW + .01, .13, PW - .02, .66]); a2.set_xlim(0, 1); a2.set_ylim(0, 1); a2.set_axis_off()
head(1, "Wi-Fi FTM clock sync", "802.11 FTM hardware time stamps", BLUE)
a2.add_patch(FancyBboxPatch((.25, .80), .5, .16, boxstyle="round,pad=.015", fc=BLUE, ec="none"))
a2.text(.5, .88, "reference node", ha="center", va="center", color="white", fontsize=FS_LAB, weight="bold")
xs = (.12, .37, .63, .88)
for i, x in enumerate(xs):
    a2.add_patch(FancyBboxPatch((x - .095, .40), .19, .14, boxstyle="round,pad=.01", fc="white", ec=BLUE, lw=1.3))
    a2.text(x, .47, f"N{i + 1}", ha="center", va="center", color=BLUE, fontsize=FS_LAB, weight="bold")
    a2.add_patch(FancyArrowPatch((.5 + (x - .5) * .45, .79), (x, .555), arrowstyle="<|-|>", mutation_scale=8, lw=1,
                                 color=BLUE, linestyle=(0, (3, 1.5))))
a2.text(.5, .66, "Wi-Fi", ha="center", va="center", fontsize=FS_LAB, color=BLUE, weight="bold", bbox=dict(fc="white", ec="none", pad=.5))
a2.text(.5, .19, f"SD {N['LiveFourSdLo']}–{N['LiveFourSdHi']} µs", ha="center", va="center", fontsize=FS_BIG, weight="bold", color=BLUE)
foot(1, "offset vs reference")

# ---- panel 3: IR tracking of the robot-arm calibrator ---------------------------------------------------------
dyn = json.load((DATA / "arm-reference/dynamic/dynamic.json").open())["rows"]
P = np.array([r["pos"] for r in dyn["0.0"]]); S = np.array([r["speed_mm_s"] for r in dyn["0.0"]])
a3 = fig.add_axes([2 * PW - .005, .17, PW + .01, .66], projection="3d")
order = np.argsort(S)
sc = a3.scatter(P[order, 0], P[order, 1], P[order, 2], c=S[order], cmap="viridis", s=.3, vmin=0, vmax=float(N["DynVmax"]),
                depthshade=False, rasterized=True)
a3.view_init(elev=28, azim=-62); a3.set_box_aspect(np.ptp(P, axis=0)); a3.set_proj_type("ortho")
for ax in (a3.xaxis, a3.yaxis, a3.zaxis):
    ax.pane.set_alpha(0); ax.line.set_color("0.75")
a3.grid(False); a3.set_xticks([]); a3.set_yticks([]); a3.set_zticks([])
head(2, "Synchronized IR tracking", "LED path of a robot-arm sweep", RED)
cb = fig.add_axes([2 * PW + .06, .22, PW - .12, .02]); c = fig.colorbar(sc, cax=cb, orientation="horizontal")
c.outline.set_linewidth(.4); c.set_ticks([0, 200, 400, float(N["DynVmax"])]); c.ax.tick_params(labelsize=FS_LAB - 1.5, length=2, pad=1)
c.set_label("LED speed (mm/s)", fontsize=FS_LAB - 1, labelpad=1)
foot(2, f"capture spread {N['HwJitMed']} vs {N['SwJitMed']} µs", RED, bold=True)
fig.text(cx[2], .105, "hardware vs software trigger", ha="center", va="center", fontsize=FS_LAB - 1, color=GREY)

for x in (PW, 2 * PW):                                                 # panel dividers
    fig.add_artist(plt.Line2D([x, x], [.03, .97], color="0.82", lw=.7))
out = HERE / "figures"
fig.savefig(out / "graphical_abstract.png", dpi=400); fig.savefig(out / "graphical_abstract.pdf")
Image.open(out / "graphical_abstract.png").convert("RGB").save(out / "graphical_abstract.jpg", quality=92)
print("graphical abstract ->", out, Image.open(out / "graphical_abstract.png").size)
