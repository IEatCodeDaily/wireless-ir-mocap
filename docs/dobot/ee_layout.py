"""Score and search end-effector LED layouts for the studio rigid-body matcher.

The matcher (mocap-io tracking.rs BodyMatch) assigns tracks to body points by
pairwise distance within body_tolerance_mm (8 mm) and needs >= 3 points.
A layout is robust when, for every visible subset of >= 3 LEDs (i.e. any one
or two hidden), the subset's distance set matches NO other assignment of the
body within tolerance - including mirror/permutation of itself.

Run: python ee_layout.py            (scores current + searches a better 5-LED)
"""
import itertools, math, random, json, sys

TOL = 8.0                      # tracking.rs body_tolerance_mm


def dist(a, b): return math.dist(a, b)


def subset_margin(P, idx):
    """Smallest max-edge mismatch between the subset's labelled edges and any
    OTHER injective labelling of len(idx) body points. Larger = safer; a value
    <= 2*TOL can be confused with noise."""
    k = len(idx)
    true = {(a, b): dist(P[idx[a]], P[idx[b]]) for a, b in itertools.combinations(range(k), 2)}
    best = math.inf
    for cand in itertools.permutations(range(len(P)), k):
        if list(cand) == list(idx): continue
        worst = max(abs(true[(a, b)] - dist(P[cand[a]], P[cand[b]])) for a, b in true)
        best = min(best, worst)
    return best


def score(P, max_hidden):
    n = len(P)
    worst = math.inf
    for h in range(0, max_hidden + 1):
        for vis in itertools.combinations(range(n), n - h):
            if len(vis) < 3: continue
            worst = min(worst, subset_margin(P, vis))
    md = min(dist(a, b) for a, b in itertools.combinations(P, 2))
    return worst, md


def objective(P, min_spacing):
    """Lexicographic: margin with 1 hidden, then with 2 hidden, then spacing.
    Layouts with any pair closer than min_spacing are rejected outright."""
    m1, md = score(P, 1)
    if md < min_spacing: return (-1.0, -1.0, md)
    if len(P) < 5: return (round(min(m1, 40), 1), round(min(m1, 40), 1), round(md, 1))
    m2, _ = score(P, 2)          # any 2 hidden -> every triangle must be unique
    return (round(min(m2, 40), 1), round(min(m1, 40), 1), round(md, 1))


def search(n, box, z_levels, min_spacing, iters, seed=1, ok=lambda x, y: True):
    """Random restarts + hill-climb on a 1-mm grid inside the footprint box."""
    rnd = random.Random(seed)
    (x0, x1), (y0, y1) = box
    best_key, best = None, None
    for _ in range(iters):
        P = []
        while len(P) < n:                      # rejection-sample inside the allowed region
            x, y = rnd.uniform(x0, x1), rnd.uniform(y0, y1)
            if ok(x, y): P.append([x, y, rnd.choice(z_levels)])
        k = objective(P, min_spacing)
        for _ in range(150):
            Q = [q[:] for q in P]; i = rnd.randrange(n)
            Q[i][0] = min(x1, max(x0, Q[i][0] + rnd.uniform(-10, 10)))
            Q[i][1] = min(y1, max(y0, Q[i][1] + rnd.uniform(-10, 10)))
            if not ok(Q[i][0], Q[i][1]): continue
            if rnd.random() < 0.2: Q[i][2] = rnd.choice(z_levels)
            kq = objective(Q, min_spacing)
            if kq > k: P, k = Q, kq
        if best_key is None or k > best_key: best_key, best = k, P
    return [[round(p[0]), round(p[1]), p[2]] for p in best], best_key


if __name__ == "__main__":
    iters = int(sys.argv[1]) if len(sys.argv) > 1 else 300
    cur = [(-42, 10, 6.43), (-58, 36, 6.43), (68, 34, 6.43), (33, 13, 6.43)]
    m, md = score(cur, 1)
    print(f"current 4-LED: margin(any 1 hidden)={m:.1f} mm  min spacing={md:.1f} mm  (safe if margin > {2*TOL:.0f})")
    for i in range(4):
        print(f"  hide LED {i+1}: margin {subset_margin(cur, [j for j in range(4) if j != i]):.1f} mm")
    box = ((-80, 80), (-55, 55))            # ponytail: 160x110 mm footprint guess; set to the real plate
    for n, z in ((4, [6.43]), (5, [6.43]), (5, [6.43, 31.43])):
        P, k = search(n, box, z, 50.0, iters)
        m1, _ = score(P, 1); m2, _ = score(P, 2) if n >= 5 else (m1, 0)
        print(f"{n}-LED z={z}: margin 1-hidden={m1:.1f} 2-hidden={m2:.1f} min spacing={k[2]} -> {json.dumps(P)}")
    sq = [(0, 0, 0), (100, 0, 0), (100, 100, 0), (0, 100, 0)]
    assert score(sq, 1)[0] < 1e-6, "square is self-symmetric; scorer must flag it"
    assert score(P, 1)[0] > score(cur, 1)[0], "search must beat the current layout"
    print("checks ok")
