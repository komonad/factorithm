"""Coordinate entire production groups with parallel rows and protected beacon gaps."""

import argparse
import copy
import itertools
import json
from collections import Counter, defaultdict
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

import translate
from measure import read
from ortools.sat.python import cp_model
from size import model


def profile(stencil):
    columns = defaultdict(list)
    for x, y in sorted(stencil):
        columns[x].append(y)
    return columns


def span_edges(columns, clearance):
    # Preserve the order of every pair of occupied cells in a column.
    # Long gaps retain room for transport, narrow gaps keep their width.
    rows = defaultdict(list)
    for i, cols in enumerate(columns):
        for x, points in cols.items():
            rows[x].extend((y, i) for y in points)
    bounds = {}
    for row in rows.values():
        order = sorted(row)
        for (a, i), (b, j) in itertools.pairwise(order):
            if i == j:
                continue
            empty = b - a - 1
            if empty < 0:
                raise ValueError("overlapping source footprints")
            keep = min(empty, clearance)
            bounds[i, j] = max(keep - empty, bounds.get((i, j), -1_000_000))
    return bounds


def add_displacements(job, moves, shrink):
    output = copy.deepcopy(job)
    prior = output["floor"].get("refit", {})
    delta = defaultdict(lambda: [0, 0])
    for i, x, y in prior.get("moves", []) + moves:
        delta[i][0] += x
        delta[i][1] += y
    output["floor"]["refit"] = {
        "shrink": [a + b for a, b in zip(prior.get("shrink", [0, 0]), shrink)],
        "moves": [[i, *v] for i, v in sorted(delta.items()) if any(v)],
    }
    return output


def groups(f, transpose, protect):
    """Return old positions and sparse envelopes in transverse/normal order."""
    orient = lambda x, y: (y, x) if transpose else (x, y)
    footprints = []
    bodies = []
    ownership = {}
    size = orient(*f["size"])
    axes = []
    for i, k in enumerate(f["order"]):
        b = f["blocks"][k]
        x, y = b["at"]
        occ = {orient(x + u, y + v) for u, v in b["occupied"] + b["reserved"]}
        for name, sign in (("out", 1), ("in", -1)):
            for _, _, u, v, d in b[name]:
                dx, dy = ((0, -1), (1, 0), (0, 1), (-1, 0))[d]
                occ.add(orient(x + u + sign * dx, y + v + sign * dy))
        footprints.append(profile(occ))
        ownership.update(dict.fromkeys(occ, i))
        centers = []
        for u, v, w, h, _ in b["machines"]:
            a, z = orient(x + u, y + v)
            width, height = orient(w, h)
            centers.append((a, z, width, height))
        bodies.append(centers)
        axes.append(Counter(2 * z + h % 2 for a, z, w, h in centers))
    protect_sites = []
    if protect:
        sites = {orient(*p) for p in f["coverage"]["installed"]}
        for x, y in sorted(sites):
            if (x - 3, y) in sites:
                continue
            run = []
            while (x, y) in sites:
                run.append((x, y))
                x += 3
            index = len(footprints)
            occupied = {
                (a + dx, b + dy)
                for a, b in run
                for dx, dy in itertools.product(range(-1, 2), repeat=2)
            }
            if any(p in ownership for p in occupied):
                continue
            footprints.append(profile(occupied))
            axes.append(Counter({2 * y + 1: len(run)}))
            protect_sites.extend((index, a, b) for a, b in run)
    return size, orient, footprints, bodies, ownership, axes, protect_sites


def place(f, radius, clearance, protect, price, shrink, transpose, budget, seed):
    size, orient, columns, bodies, owner, axes, anchors = groups(f, transpose, protect)
    n = len(bodies)
    lo = 1 if transpose else 0
    hi = size[1] - lo - shrink
    engine = cp_model.CpModel()
    shifts = []
    costs = []
    gains = []
    for i, col in enumerate(columns):
        lower = max(-radius, lo - min(min(c) for c in col.values()))
        upper = min(radius, hi - 1 - max(max(c) for c in col.values()))
        if lower > upper:
            return None
        d = engine.new_int_var(lower, upper, f"s{i}")
        shifts.append(d)
        distance = engine.new_int_var(0, radius, "")
        engine.add_abs_equality(distance, d)
        costs.append((3 if i < n else 1) * distance)
        engine.add_hint(d, min(upper, max(lower, 0)))
    for (a, b), gap in span_edges(columns, clearance).items():
        if gap > -2 * radius:
            engine.add(shifts[b] >= shifts[a] + gap)
    if protect:
        for bit, x, y in anchors:
            for i, units in enumerate(bodies):
                for mx, my, w, h in units:
                    left = mx - w // 2 - 4
                    top = my - h // 2 - 4
                    if left <= x < left + w + 8 and top <= y < top + h + 8:
                        engine.add(shifts[bit] - shifts[i] >= top - y)
                        engine.add(shifts[bit] - shifts[i] <= top + h + 7 - y)
    for _, _, p, q in [*f["links"], *translate.pipes(f)]:
        u, a = orient(*p)
        v, b = orient(*q)
        i = owner.get((u, a))
        j = owner.get((v, b))
        if i == j:
            continue
        x = shifts[i] if i is not None else 0
        y = shifts[j] if j is not None else 0
        length = engine.new_int_var(0, size[1] + 2 * radius, "")
        engine.add_abs_equality(length, x + a - y - b)
        costs.append(6 * length)
    # A pair contributes twice to a squared row length. Pairs near each
    # other can also form a physically uninterrupted run across the seam.
    limits = [(min(c), max(c)) for c in columns]
    for a, ax in enumerate(axes):
        l, r = limits[a]
        for b in range(a + 1, len(axes)):
            if (a < n) != (b < n):
                continue
            left, right = limits[b]
            gap = max(l - right, left - r)
            if gap <= 0 or gap > size[0] // 2:
                continue
            weights = Counter()
            for u, mult in ax.items():
                for v, other in axes[b].items():
                    if (u - v) % 2 or abs(u - v) > radius * 4:
                        continue
                    weights[(u - v) // 2] += 2 * mult * other
            for delta, value in weights.items():
                match = engine.new_bool_var("")
                engine.add(shifts[b] - shifts[a] == delta).only_enforce_if(match)
                engine.add_hint(match, int(delta == 0))
                gains.append(match * value * (3 if gap < 7 else (2 if gap < 24 else 1)))
    engine.minimize(sum(costs) - price * sum(gains))
    solver = cp_model.CpSolver()
    solver.parameters.num_search_workers = 1
    solver.parameters.random_seed = seed % 2147483647
    solver.parameters.max_deterministic_time = budget
    status = solver.solve(engine)
    if status not in (cp_model.OPTIMAL, cp_model.FEASIBLE):
        return None
    return [
        [k, *orient(0, solver.value(shifts[i]))]
        for i, k in enumerate(f["order"])
        if solver.value(shifts[i])
    ]


def machine_axes(f):
    x = Counter()
    y = Counter()
    for i in f["order"]:
        b = f["blocks"][i]
        left, top = b["at"]
        for a, z, w, h, _ in b["machines"]:
            x[2 * (left + a) + w % 2] += 1
            y[2 * (top + z) + h % 2] += 1
    return max(sum(v * v for v in c.values()) for c in (x, y))


def experiment(request):
    root, binary, job, params, idx = request
    f = read(root / "model.json")
    moves = place(f, **params, seed=job["seed"])
    if not moves:
        return None
    shrink = params["shrink"]
    proposal = add_displacements(
        job, moves, [shrink, 0] if params["transpose"] else [0, shrink]
    )
    tag = f"g{idx:03d}"
    translate.save(root / tag / "input.json", proposal)
    q = model(binary, proposal)
    info = translate.stats(q)
    if "coverage" in q:
        info["machine_axes"] = machine_axes(q)
    info.update(
        tag=tag,
        params=params,
        moves=moves,
        prediction=[len(moves), 0, sum(abs(x) + abs(y) for _, x, y in moves)],
    )
    if info.get("capacity", 0) >= 1 - 1e-7:
        print(
            tag,
            len(moves),
            info["wire"],
            info["pipe_tree"],
            info["machine_axes"],
            info["score"],
            info["beacons"],
            flush=True,
        )
    return info


def main(args):
    job = read(args.input)
    root = args.output
    f = model(args.exe, job)
    base = translate.stats(f)
    if "coverage" not in f:
        raise ValueError(base)
    base["machine_axes"] = machine_axes(f)
    print("base", base, flush=True)
    translate.save(root / "model.json", f)
    specs = []
    for r, c, h, a, p in itertools.product(
        args.radius, args.clearance, args.shrink, args.axis, args.price
    ):
        specs.append(
            {
                "radius": r,
                "clearance": c,
                "shrink": h,
                "transpose": a == "x",
                "price": p,
                "protect": args.protect,
                "budget": args.budget,
            }
        )
    unique = {}
    with ProcessPoolExecutor(max_workers=args.workers) as pool:
        results = pool.map(
            experiment, ((root, args.exe, job, p, i) for i, p in enumerate(specs))
        )
        for item in results:
            if item:
                unique.setdefault(
                    json.dumps([item["moves"], item["params"]["shrink"]]), item
                )
    trials = list(unique.values())
    valid = [v for v in trials if v.get("capacity", 0) >= 1 - 1e-7]
    print(
        "screened",
        len(specs),
        "unique",
        len(trials),
        "feasible",
        len(valid),
        flush=True,
    )
    translate.save(
        root / "report.json", {"input": job, "baseline": base, "trials": trials}
    )


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("input", type=Path)
    p.add_argument("--exe", required=True, type=Path)
    p.add_argument("--output", required=True, type=Path)
    p.add_argument("--workers", type=int, default=5)
    p.add_argument("--radius", type=int, nargs="+", default=[2, 4, 7])
    p.add_argument("--clearance", type=int, nargs="+", default=[0, 1, 2, 3])
    p.add_argument("--price", type=int, nargs="+", default=[1, 4, 16])
    p.add_argument("--shrink", type=int, nargs="+", default=[0])
    p.add_argument("--axis", choices=["x", "y"], nargs="+", default=["y"])
    p.add_argument("--budget", type=float, default=0.35)
    p.add_argument("--protect", action="store_true")
    main(p.parse_args())
