"""Search permutations of rigid production groups on the GPU and reprice them with the solver."""

import argparse
import hashlib
import json
import time
from collections import defaultdict
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import numpy as np
from measure import read
from size import model


def save(path, value):
    path.parent.mkdir(exist_ok=True, parents=True)
    path.write_text(
        json.dumps(value, ensure_ascii=False, indent=2) + "\n", encoding="utf-8"
    )


def pipes(m):
    # Recompute a rectilinear spanning tree for each fluid at the new sockets.
    # Its edges are a length proxy. Pipe paths may share additional segments.
    for name, points in m.get("terminals", {}).items():
        nodes = sorted(set(map(tuple, points)))
        if len(nodes) < 2:
            continue
        reached = [nodes.pop()]
        distance = {}
        while nodes:
            x, y = reached[-1]
            for pt in nodes:
                value = (abs(pt[0] - x) + abs(pt[1] - y), (x, y))
                distance[pt] = min(distance.get(pt, value), value)
            pt = min(nodes, key=distance.get)
            length, start = distance[pt]
            yield name, length, start, pt
            nodes.remove(pt)
            reached.append(pt)


def stencils(f):
    """Collect rigid groups whose reserved access tiles intersect."""
    cells = {}
    solid = set()
    owner = {}
    parent = {key: key for key in f["order"]}

    def root(k):
        while k != parent[k]:
            parent[k] = parent[parent[k]]
            k = parent[k]
        return k

    for key in f["order"]:
        g = f["blocks"][key]
        x, y = g["at"]
        body = {(x + a, y + b) for a, b in g["occupied"]}
        if not body.isdisjoint(solid):
            raise ValueError("overlapping production entities")
        solid.update(body)
        occupied = body | {(x + a, y + b) for a, b in g["reserved"]}
        for label, sign in (("out", 1), ("in", -1)):
            for _, _, a, b, face in g[label]:
                dx, dy = ((0, -1), (1, 0), (0, 1), (-1, 0))[face]
                occupied.add((x + a + sign * dx, y + b + sign * dy))
        cells[key] = occupied
        for p in sorted(occupied):
            other = owner.setdefault(p, key)
            parent[root(key)] = root(other)
    groups = defaultdict(list)
    for key in f["order"]:
        groups[root(key)].append(key)
    for keys in groups.values():
        yield keys, sorted(set().union(*(cells[k] for k in keys)))


class Board:
    def __init__(self, f, layout, belt_only=False):
        shapes = list(stencils(f))
        self.groups = [keys for keys, _ in shapes]
        self.n = n = len(self.groups)
        self.w, self.h = f["size"]
        # The inlet manifold is inserted after strip packing. Link terminals
        # and installed beacons use the expanded frame, cell moves use the
        # strip frame. Input sources outside it remain fixed at the boundary.
        width, height = f.get("placed_size", f["size"])
        origin = width - self.w
        if origin < 0 or height != self.h:
            raise ValueError("inconsistent inlet frame")
        self.pads = np.zeros((self.h, self.w), dtype=np.int32)
        for x, y in f["coverage"]["installed"]:
            x -= origin
            self.pads[max(y - 1, 0) : max(y + 2, 0), max(x - 1, 0) : max(x + 2, 0)] = 1
        self.occ = np.full_like(self.pads, -1)
        self.ext = []
        self.points = []
        self.starts = [0]
        for i, (_, sites) in enumerate(shapes):
            left, top = map(min, zip(*sites))
            right, bottom = map(max, zip(*sites))
            self.ext.append([left, top, right - left + 1, bottom - top + 1])
            for u, v in sites:
                if not (0 <= u < self.w and 0 <= v < self.h):
                    raise ValueError("contact outside placement frame")
                self.occ[v, u] = i
                self.points.append((u - left, v - top))
            self.starts.append(len(self.points))
        if layout:
            # Charge the footprint that must be freed on the routed board.
            # Stencils already include all immutable internal routes.
            board = layout["layout"]
            # The exported origin follows the last edge trim. Recover the
            # translation from production machines before pricing overlaps.
            expected = sorted(
                (v["at"][0] + x, v["at"][1] + y, recipe)
                for k in f["order"]
                for v in [f["blocks"][k]]
                for x, y, _, _, recipe in v["machines"]
                if recipe
            )
            actual = sorted(
                (int(x), int(y), recipe)
                for x, y, _, _, _, _, recipe, *_ in board["entities"]
                if recipe
            )
            if not expected or not actual:
                raise ValueError("missing machine coordinates")
            ox = expected[0][0] - actual[0][0]
            oy = expected[0][1] - actual[0][1]
            if expected != [(x + ox, y + oy, r) for x, y, r in actual]:
                raise ValueError("reference machines differ from model")
            for x, y, w, h, _, kind, *_ in board["entities"]:
                if kind.startswith("ee-"):
                    continue
                price = 3 if kind in ("beacon", "substation", "roboport") else 1
                left, top = int(x - w / 2) + ox, int(y - h / 2) + oy
                if left < 0 or top < 0 or left + w > self.w or top + h > self.h:
                    continue
                self.pads[top : top + h, left : left + w] += price
            self.pads[self.occ >= 0] = 0
        self.wires = []
        self.ports = []
        self.incident = []
        self.ranges = [0]
        by_owner = defaultdict(list)
        links = f["links"] if belt_only else [*f["links"], *pipes(f)]
        for _, _, (x, y), (x1, y1) in links:
            x, x1 = max(0, x - origin), max(0, x1 - origin)
            a, b = int(self.occ[y, x]), int(self.occ[y1, x1])
            if a == b:
                continue
            dx, dy = x - x1, y - y1
            port = int(
                (a < 0 and (x < 4 or x > self.w - 5))
                or (b < 0 and (x1 < 4 or x1 > self.w - 5))
            )
            by_owner[a].append((dx, dy, port, 0))
            by_owner[b].append((-dx, -dy, port, 0))
            self.wires.append((a if a >= 0 else n, b if b >= 0 else n, dx, dy))
            self.ports.append(port)
        for i in range(n):
            self.incident.extend(by_owner[i])
            self.ranges.append(len(self.incident))

    def fit(self, cuda, ejections):
        import cupy as cp

        size = self.w * self.h * self.n
        out = cp.empty((self.n, self.h, self.w, 4), dtype=cp.int32)
        extra = cp.full((self.n, self.h, self.w, 2), -1, dtype=cp.int32)
        kernel = cuda.get_function("placements")
        arrays = [
            self.occ,
            self.pads,
            self.points,
            self.ext,
            self.starts,
            self.incident,
            self.ranges,
        ]
        kernel(
            ((size + 127) // 128,),
            (128,),
            (
                np.int32(self.w),
                np.int32(self.h),
                np.int32(self.n),
                *(cp.asarray(a, dtype=cp.int32) for a in arrays),
                out,
                extra,
                np.int32(ejections > 0),
            ),
        )
        by_slot = defaultdict(list)
        legal = out[..., 0] >= -1
        indices = cp.nonzero(legal & (extra[..., 0] < 0))
        candidates = cp.column_stack((*indices, out[indices])).get().tolist()
        for i, y, x, owner, blocked, delta, steps in candidates:
            if steps:
                dx, dy = x - self.ext[i][0], y - self.ext[i][1]
                by_slot[i, owner].append((delta, blocked, steps, i, dx, dy))
        targets = []
        if ejections:
            valid = legal & (extra[..., 0] >= 0)
            # Preserve a range of destinations for an owner. Equal neighboring
            # cells have similar wire deltas but different displacement sets.
            for i in range(self.n):
                y, x = cp.nonzero(valid[i])
                if x.size == 0:
                    continue
                v = out[i, y, x]
                ids = cp.argsort(32 * v[:, 2] + 2 * v[:, 1] + v[:, 3])[: ejections * 12]
                seen = set()
                packed = (
                    cp.column_stack((x[ids], y[ids], v[ids], extra[i, y[ids], x[ids]]))
                    .get()
                    .tolist()
                )
                for a, b, first, hits, _, _, second, third in packed:
                    blockers = tuple(
                        sorted(k for k in (first, second, third) if k >= 0)
                    )
                    signature = (blockers, a // 3, b // 3)
                    if signature in seen:
                        continue
                    seen.add(signature)
                    targets.append(
                        ((i, a - self.ext[i][0], b - self.ext[i][1], hits), blockers)
                    )
                    if len(seen) >= ejections:
                        break
        return by_slot, len(candidates), targets

    def verify(self, moves):
        # Check the exact stencil and link delta independently of the kernel.
        delta = [(0, 0)] * (self.n + 1)
        changes = {}
        hits = 0
        for i, x, y, _ in moves:
            if i in changes:
                return None
            changes[i] = (x, y)
            delta[i] = (x, y)
        occupied = set()
        for i, (dx, dy) in changes.items():
            x, y = self.ext[i][:2]
            for u, v in self.points[self.starts[i] : self.starts[i + 1]]:
                a, b = x + dx + u, y + dy + v
                if not 1 <= a < self.w - 1 or not 0 <= b < self.h or (a, b) in occupied:
                    return None
                t = int(self.occ[b, a])
                if t >= 0 and t not in changes:
                    return None
                hits += int(self.pads[b, a])
                occupied.add((a, b))
        cost = 0
        for (a, b, dx, dy), port in zip(self.wires, self.ports):
            cost += abs(dx + delta[a][0] - delta[b][0]) - abs(dx)
            if not port:
                cost += abs(dy + delta[a][1] - delta[b][1]) - abs(dy)
        return hits, cost, sum(abs(a) + abs(b) for _, a, b, _ in moves)


def best_nearby(choices, k):
    seen = set()
    for order in [
        lambda v: v[0] + v[1] + v[2] * 0.04,
        lambda v: (v[1], v[0], v[2]),
        lambda v: v[0] + 0.1 * v[1],
        lambda v: (v[2], v[0] + v[1]),
    ]:
        for v in sorted(choices, key=order)[:k]:
            if v not in seen:
                seen.add(v)
                yield (v[3], v[4], v[5], v[1])


def exchanges(slots):
    actions = []
    for (i, j), group in sorted(slots.items()):
        if j == -1:
            actions.extend((a,) for a in best_nearby(group, 6))
        elif i < j and (j, i) in slots:
            reverse = list(best_nearby(slots[j, i], 2))
            for a in best_nearby(group, 2):
                actions.extend((a, b) for b in reverse)
    # One move can displace an owner into an empty pocket elsewhere.
    destinations = defaultdict(list)
    for (i, j), group in slots.items():
        if j >= 0:
            destinations[i].append(j)
    for i, possible in destinations.items():
        for j in possible:
            if (j, -1) in slots:
                a = next(best_nearby(slots[i, j], 1))
                actions.extend((a, b) for b in best_nearby(slots[j, -1], 1))
            if i >= j:
                continue
            for k in destinations.get(j, ()):
                if k <= i or (k, i) not in slots:
                    continue
                actions.append(
                    tuple(
                        next(best_nearby(slots[pair], 1))
                        for pair in ((i, j), (j, k), (k, i))
                    )
                )
    return actions


def clear_slots(slots, targets, seed):
    """Each displaced owner occupies a vacancy or a departing owner's site."""
    rng = np.random.default_rng(seed)
    cache = {}
    for start, blocked in targets:
        owners = (start[0], *blocked)
        pools = []
        for i in blocked:
            choices = []
            for dst in (-1, *owners):
                if i == dst or (i, dst) not in slots:
                    continue
                if (i, dst) not in cache:
                    cache[i, dst] = list(best_nearby(slots[i, dst], 5))
                choices.extend(cache[i, dst])
            if not choices:
                break
            pools.append(choices)
        else:
            seen = set()
            for indices in rng.integers([len(q) for q in pools], size=(56, len(pools))):
                move = (start, *(q[j] for q, j in zip(pools, indices, strict=True)))
                if move not in seen:
                    seen.add(move)
                    yield move


class Batch:
    def __init__(self, cuda, board, actions, exact):
        import cupy as cp

        self.kernel = cuda.get_function("bundles")
        self.n = board.n + 1
        self.actions = actions
        self.occupancy = (
            cp.asarray(board.occ, dtype=cp.int32),
            np.int32(board.w),
            np.int32(exact),
        )
        moves = []
        ranges = []
        for action in actions:
            r = len(moves)
            moves.extend(action)
            ranges.append((r, len(moves)))
        self.args = (
            np.int32(self.n),
            np.int32(len(board.wires)),
            *(
                cp.asarray(a, dtype=cp.int32)
                for a in (board.ext, board.wires, board.ports, moves, ranges)
            ),
        )

    def score(self, batches):
        import cupy as cp

        k, arity = batches.shape
        out = cp.empty((k, 4), dtype=cp.int32)
        assert arity <= 128
        self.kernel(
            (k,),
            (128,),
            (
                np.int32(k),
                *self.args,
                cp.asarray(batches, dtype=cp.int32, order="C"),
                np.int32(arity),
                out,
                *self.occupancy,
            ),
            shared_mem=4 * (self.n * 3 + 128 * 4),
        )
        return out.get()

    def moves(self, row):
        return sorted(m for i in row if i >= 0 for m in self.actions[i])


def proposals(f, seed, budget, keep, layout, belt_only=False, ejections=0):
    import cupy as cp

    cuda = cp.RawModule(
        code=Path(__file__).with_name("shifts.cu").read_text(encoding="utf8")
    )
    g = Board(f, layout, belt_only)
    slots, legal, targets = g.fit(cuda, ejections)
    actions = exchanges(slots)
    ordinary = len(actions)
    actions.extend(clear_slots(slots, targets, seed))
    if not actions:
        raise ValueError("no exchanges fit this floor")
    engine = Batch(cuda, g, actions, ejections > 0)
    singles = np.arange(len(actions), dtype=np.int32)[:, None]
    scores = engine.score(singles)
    valid = np.flatnonzero(scores[:, 0] == 0)

    def rank(a, w):
        wall, movement = w
        return a[:, 2] + wall * a[:, 1] + a[:, 3] * movement

    def shortlist(ordered, k):
        seen = set()
        for i in ordered:
            terms = tuple(sorted(m[0] for m in actions[i]))
            if terms not in seen:
                seen.add(terms)
                yield i
                if len(seen) >= k:
                    return

    common = [(0.04, 0.05), (0.3, 0.06), (1.0, 0.1), (0.1, 0.75), (2.0, 1.2)]
    if belt_only:
        common = [(0.0, 0.0), (0.2, 0.0), (0.06, 0.04), (1.0, 0.05)]
    keys = []
    for w in common:
        order = valid[np.argsort(rank(scores[valid], w), kind="stable")]
        keys.extend(shortlist(order, 48))
    pool = np.array(sorted(set(keys)), dtype=np.int32)
    if not len(pool):
        raise ValueError("no disjoint moves")
    rng = np.random.default_rng(seed)
    batches = rng.choice(pool, size=(budget, 6), replace=True)
    batches[np.arange(6)[None, :] >= rng.integers(2, 7, size=(budget, 1))] = -1
    multi = engine.score(batches)
    found = np.flatnonzero(multi[:, 0] == 0)
    queue = []
    # Interleave single and compound moves. A distant exchange with a
    # favorable wire estimate can still lose to a much smaller repair.
    for arr, s, ids in [(singles, scores, valid), (batches, multi, found)]:
        for w in common:
            order = ids[np.argsort(rank(s[ids], w), kind="stable")]
            candidates = []
            seen = set()
            for i in order:
                moves = engine.moves(arr[i])
                group = tuple(m[0] for m in moves)
                if group in seen:
                    continue
                seen.add(group)
                if g.verify(moves) != tuple(s[i, 1:]):
                    raise AssertionError("kernel/stencil discrepancy")
                candidates.append((tuple(moves), s[i, 1:].tolist()))
                if len(candidates) >= keep:
                    break
            queue.append(iter(candidates))
    choices = {}
    while len(choices) < keep and queue:
        rest = []
        for q in queue:
            v = next(q, None)
            if v:
                rest.append(q)
                choices[v[0]] = v[1]
                if len(choices) >= keep:
                    break
        queue = rest
    meta = {
        "belt_only": belt_only,
        "stencil_groups": [keys for keys in g.groups if len(keys) > 1],
        "device": cp.cuda.runtime.getDeviceProperties(0)["name"].decode(),
        "stencils": g.w * g.h * g.n,
        "legal": legal,
        "actions": len(actions),
        "ejections": len(actions) - ordinary,
        "valid_ejections": int((valid >= ordinary).sum()),
        "valid": len(valid),
        "bundles": budget,
        "disjoint": len(found),
        "pool": len(pool),
        "quoted": len(choices),
    }
    jobs = [
        {
            "moves": sorted([[key, x, y] for i, x, y, _ in p for key in g.groups[i]]),
            "prediction": s,
        }
        for p, s in choices.items()
    ]
    return meta, jobs


def stats(m):
    if not m.get("coverage"):
        return {"error": m.get("error", m.get("mount_error", "no coverage"))}
    c = m["coverage"]
    anchors = set(map(tuple, c["installed"]))
    score = len(anchors)
    longest = int(bool(anchors))
    for x, y in anchors:
        for dx, dy in [(3, 0), (0, 3)]:
            if (x - dx, y - dy) in anchors:
                continue
            n = 1
            while (x + n * dx, y + n * dy) in anchors:
                n += 1
            score += n * (n - 1)
            longest = max(n, longest)
    return {
        "wire": m["wire"],
        "pipe_tree": sum(v[1] for v in pipes(m)),
        "capacity": c["minimum"],
        "beacons": len(anchors),
        "score": score,
        "longest": longest,
        "weak": sorted({g["recipe"] for g in c["groups"] if g["weak"]}),
    }


def campaign(args):
    start = time.perf_counter()
    spec = read(args.input)
    f = model(args.exe, spec)
    root = args.output
    base = stats(f)
    if "error" in base:
        raise ValueError(base)
    seed = spec.get("seed", 0)
    print("base", base, flush=True)
    layout = read(args.reference) if args.reference else None
    if getattr(args, "relax", False):
        import relax

        meta, jobs = relax.proposals(f, seed, args.samples, args.keep, args.shrink)
        meta["belt_only"] = args.belt_only
    else:
        meta, jobs = proposals(
            f, seed, args.samples, args.keep, layout, args.belt_only, args.ejections
        )
    if layout:
        meta["reference"] = hashlib.sha256(
            layout["blueprint"].strip().encode()
        ).hexdigest()
    print(
        "proposal", meta, "seconds", round(time.perf_counter() - start, 2), flush=True
    )
    save(root / "model.json", f)
    save(root / "proposals.json", jobs)
    details = {
        "meta": meta,
        "baseline": base,
        "seed": seed,
        "input": spec,
        "model_sha256": hashlib.sha256(args.exe.read_bytes()).hexdigest(),
    }

    def query(pair):
        i, edit = pair
        tag = f"p{i:04d}"
        job = {**spec, "floor": dict(spec["floor"])}
        changed = defaultdict(lambda: [0, 0])
        old = spec["floor"].get("refit", {})
        for k, x, y in old.get("moves", []) + edit["moves"]:
            changed[k][0] += x
            changed[k][1] += y
        job["floor"]["refit"] = {
            **old,
            "shrink": [a + b for a, b in zip(old.get("shrink", [0, 0]), args.shrink)],
            "moves": [[k, *v] for k, v in sorted(changed.items()) if any(v)],
        }
        save(root / tag / "input.json", job)
        if meta.get("sampler") == "relax":
            probe = model(args.exe, job, "--probe")
            if "conflicts" not in probe:
                return dict(
                    tag=tag, **edit, error=probe.get("error", "blocked approach")
                )
            return dict(
                tag=tag,
                **edit,
                capacity=probe["coverage"],
                wire=probe["wire"],
                conflicts=probe["conflicts"],
            )
        value = stats(model(args.exe, job))
        if value.get("capacity", 0) >= 1 - 1e-7:
            print(
                tag,
                *[value[k] for k in ["wire", "score", "beacons"]],
                edit["moves"],
                flush=True,
            )
        return dict(tag=tag, **edit, **value)

    with ThreadPoolExecutor(args.workers) as pool:
        result = list(pool.map(query, enumerate(jobs)))
    feasible = [p for p in result if p.get("capacity", 0) >= 1 - 1e-7]
    details["trials"] = result
    save(root / "report.json", details)
    print(
        len(feasible),
        "feasible",
        round(time.perf_counter() - start, 2),
        "s",
        flush=True,
    )
    return details


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("input", type=Path)
    p.add_argument("--exe", required=True, type=Path)
    p.add_argument("--output", required=True, type=Path)
    p.add_argument("--workers", type=int, default=5)
    p.add_argument("--samples", type=int, default=262144)
    p.add_argument("--keep", type=int, default=96)
    p.add_argument("--reference", type=Path)
    p.add_argument("--belt-only", action="store_true")
    p.add_argument("--ejections", type=int, default=0)
    p.add_argument("--shrink", type=int, nargs=2, default=(0, 0))
    campaign(p.parse_args())
