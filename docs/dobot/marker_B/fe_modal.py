"""First natural frequencies of a printed marker STL by voxel hex8 FE (linear elastic, PLA E 3.0 GPa, nu 0.35,
rho 1.24 g/cm3 solid). Clamp: every voxel inside the plate-block envelope (the part the M4 + bracket hold).
LEDs: 0.35 g point mass at each dome (from ee_marker_B_leds.json), lumped on the nearest tube nodes.
Run: ../gpt/.venv/bin/python fe_modal.py <dir with ee_marker_B.stl + leds.json> [voxel_mm=1.0]"""
import sys, os, json, numpy as np, trimesh, scipy.sparse as sp, scipy.sparse.linalg as sla

E, NU, RHO, LED_KG = 3.0e9, 0.35, 1240.0, 0.35e-3
CLAMP = ((-14.5, -2.5, -19.0), (14.5, 21.5, -7.17))


def hex8_ke(h):
    lam, mu = E * NU / ((1 + NU) * (1 - 2 * NU)), E / (2 * (1 + NU))
    C = np.full((3, 3), lam) + np.eye(3) * 2 * mu; C = np.block([[C, np.zeros((3, 3))], [np.zeros((3, 3)), np.eye(3) * mu]])
    nod = np.array([[i, j, k] for k in (0, 1) for j in (0, 1) for i in (0, 1)], float) * 2 - 1
    K = np.zeros((24, 24)); g = 1 / np.sqrt(3)
    for gp in np.array([[a, b, c] for a in (-g, g) for b in (-g, g) for c in (-g, g)]):
        dN = np.array([nod[:, d] * np.prod([1 + nod[:, e] * gp[e] for e in range(3) if e != d], axis=0) / 8 for d in range(3)]) * 2 / h
        B = np.zeros((6, 24))
        for n in range(8):
            x, y, z = dN[:, n]; B[:, 3 * n:3 * n + 3] = [[x, 0, 0], [0, y, 0], [0, 0, z], [y, x, 0], [0, z, y], [z, 0, x]]
        K += B.T @ C @ B * (h / 2) ** 3
    return K, nod


def modal(d, h=1.0, n=3):
    m = trimesh.load(os.path.join(d, "ee_marker_B.stl")); h_m = h * 1e-3
    vg = m.voxelized(h).fill(); occ = vg.matrix; T = vg.transform
    idx = np.argwhere(occ); ctr = trimesh.transform_points(idx.astype(float), T)        # voxel centres (mm)
    Ke, nod = hex8_ke(h_m)
    corner = (nod > 0).astype(int)                                                       # node offsets 0/1
    nid = {}; conn = np.empty((len(idx), 8), int)
    keys = (idx[:, None, :] + corner[None]).reshape(-1, 3)
    uniq, inv = np.unique(keys, axis=0, return_inverse=True); conn = inv.reshape(-1, 8)
    npos = trimesh.transform_points(uniq.astype(float) - 0.5, T)                         # node coords (mm)
    dof = (conn[:, :, None] * 3 + np.arange(3)).reshape(len(idx), 24)
    r = np.repeat(dof, 24, 1).ravel(); c = np.tile(dof, (1, 24)).ravel()
    N = len(uniq) * 3
    K = sp.coo_matrix((np.tile(Ke.ravel(), len(idx)), (r, c)), shape=(N, N)).tocsr()
    mn = np.zeros(len(uniq)); np.add.at(mn, conn.ravel(), RHO * h_m ** 3 / 8)
    for p in json.load(open(os.path.join(d, "ee_marker_B_leds.json")))["leds_dome_centre"].values():
        near = np.argsort(np.linalg.norm(npos - p, axis=1))[:8]; mn[near] += LED_KG / 8
    lo, hi = np.array(CLAMP[0]), np.array(CLAMP[1])
    fixed = np.all((npos >= lo) & (npos <= hi), axis=1)
    free = np.flatnonzero(np.repeat(~fixed, 3))
    Kf = K[free][:, free]; M = sp.diags(np.repeat(mn, 3)[free])
    w2, v = sla.eigsh(Kf, k=n, M=M, sigma=0, which="LM")
    f = np.sqrt(np.abs(w2)) / (2 * np.pi)
    # where does mode 1 move most?
    u = np.zeros(N); u[free] = v[:, 0]; un = np.linalg.norm(u.reshape(-1, 3), axis=1)
    return f, npos[un.argmax()], len(idx), m.volume * RHO * 1e-6


if __name__ == "__main__":
    d = sys.argv[1]; h = float(sys.argv[2]) if len(sys.argv) > 2 else 1.0
    f, where, nv, g = modal(d, h)
    print(f"{d}: voxel {h} mm, {nv} voxels, {g:.1f} g; modes {np.round(f, 1).tolist()} Hz; mode-1 peak at {np.round(where, 1).tolist()}")
