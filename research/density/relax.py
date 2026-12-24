"""Sample joint rigid translations with tabulated overlap and access costs."""

from collections import defaultdict
from pathlib import Path

import numpy as np

MOTION = 11
RADIUS = MOTION * 2
DIRECTIONS = ((0, -1), (1, 0), (0, 1), (-1, 0))


def contacts(block):
    x, y = block["at"]
    for key, sign in (("in", -1), ("out", 1)):
        for _, _, u, v, heading in block[key]:
            dx, dy = DIRECTIONS[heading]
            yield x + u + sign * dx, y + v + sign * dy


def masks(block):
    x, y = block["at"]
    fixed = {(x + u, y + v) for u, v in block["occupied"] + block["reserved"]}
    fixed.update(contacts(block))
    if not fixed:
        raise ValueError("cannot relax an empty block")
    x0, y0 = map(min, zip(*fixed))
    x1, y1 = map(max, zip(*fixed))
    access = defaultdict(int)
    for u, v in fixed:
        for dx, dy in DIRECTIONS:
            access[u + dx, v + dy] = 1
    above = below = 1
    for pads in block["fluids"].values():
        for a, b in pads:
            u, v = x + a, y + b
            above += 8 * (v == y0)
            below += 8 * (v == y1)
            for dx, dy in DIRECTIONS:
                for i in range(1, 4):
                    spot = u + dx * i, v + dy * i
                    if spot in fixed:
                        break
                    access[spot] += 2 * (4 - i)
    for u, v in contacts(block):
        for dx, dy in DIRECTIONS:
            spot = u + dx, v + dy
            if spot not in fixed:
                access[spot] += 6
    return fixed, access, [x0, x1, y0, y1, above, below, 4, 4]


def penalties(shapes):
    """Zero padding isolates the requested offsets from circular overlap."""
    import cupy as cp

    n = len(shapes)
    coords = [pt for fixed, access, _ in shapes for pt in (*fixed, *access)]
    x0, y0 = map(min, zip(*coords))
    x1, y1 = map(max, zip(*coords))
    width = max(RADIUS, x1 - x0) + 1 + RADIUS
    height = max(RADIUS, y1 - y0) + 1 + RADIUS
    matrix = np.zeros((n, 2, height, width), dtype=np.float64)
    for i, (fixed, access, _) in enumerate(shapes):
        for x, y in fixed:
            matrix[i, 0, y - y0, x - x0] = 1
        for (x, y), charge in access.items():
            matrix[i, 1, y - y0, x - x0] = charge
    spectra = cp.fft.rfft2(cp.asarray(matrix), axes=(-2, -1))
    hard, soft = spectra[:, 0], spectra[:, 1]
    limit = RADIUS * 2 + 1

    def correlate(z):
        c = cp.fft.irfft2(z, s=(height, width), axes=(-2, -1))
        center = cp.roll(c, (RADIUS, RADIUS), axis=(-2, -1))[:, :, :limit, :limit]
        return cp.rint(center).astype(cp.int32)

    # Batch the inverse transforms to bound peak device memory.
    table = cp.empty((n, n, limit, limit), dtype=cp.int32)
    for i in range(n):
        hits = correlate(hard[i].conj() * hard[None])
        pressure = correlate(hard[i].conj() * soft[None] + soft[i].conj() * hard[None])
        table[i] = (hits[0] << 16) + pressure[0]
    return table


def edges(f):
    net = defaultdict(list)
    ids = f["order"]
    for a, b, _, _ in f["paths"]:

        def loc(index, side):
            k, p = index
            bk = f["blocks"][k]
            _, _, u, v, _ = bk[side][p]
            return ids.index(k), u + bk["at"][0], v + bk["at"][1]

        if a is None and b[0] in ids:
            j, x, y = loc(b, "in")
            net[j].append([-1, x, 0, 2, 0])
        elif a is None or a[0] not in ids:
            continue
        elif b[0] not in ids:
            j, x, y = loc(a, "out")
            net[j].append([-1, x - f["size"][0], 0, 4, 0])
        else:
            i, x, y = loc(a, "out")
            j, u, v = loc(b, "in")
            net[i].append([j, x - u, y - v, 5, 0])
            net[j].append([i, u - x, v - y, 5, 0])
    groups = defaultdict(dict)
    for i, k in enumerate(ids):
        bk = f["blocks"][k]
        x, y = bk["at"]
        for name, pts in bk["fluids"].items():
            if pts:
                groups[name][i] = [(x + u, y + v) for u, v in pts]
    for ports in groups.values():
        connected = {min(ports)}
        while len(ports) > len(connected):
            _, i, j, dx, dy = min(
                (abs(x - u) + abs(y - v), i, j, x - u, y - v)
                for i in connected
                for j in ports.keys() - connected
                for x, y in ports[i]
                for u, v in ports[j]
            )
            net[i].append([j, dx, dy, 4, 0])
            net[j].append([i, -dx, -dy, 4, 0])
            connected.add(j)
    arcs = []
    first = [0]
    for i in range(len(ids)):
        arcs.extend(net[i])
        first.append(len(arcs))
    return arcs, first


def select(rows, count):
    """Interleave access, length and displacement preferences with a distance penalty."""
    weights = ((2, 1, 1), (7, 1, 4), (1, 3, 45), (0, 2, 0), (1, 1, 8))
    available = np.unique(rows, axis=0)
    if not len(available):
        return
    scores = np.asarray(weights, dtype=np.int64) @ available[:, 1:4].T
    diversity = np.zeros(len(available), dtype=np.int64)
    for step in range(min(count, len(available))):
        idx = np.argmin(scores[step % len(weights)] + diversity)
        chosen = available[idx]
        yield chosen
        distance = np.abs(available[:, 4:] - chosen[4:]).sum(axis=1)
        diversity += np.maximum(0, 15 - distance) * 10
        diversity[idx] = 1 << 60


def proposals(frame, seed, samples, keep, shrink):
    import cupy as cp

    ids = frame["order"]
    n = len(ids)
    if not 2 <= n <= 32 or not 1 <= samples < 2**31 // (4 + 2 * n):
        raise ValueError(
            "the relaxation kernel accepts 2 to 32 blocks and 32-bit result offsets"
        )
    w, h = (a - b for a, b in zip(frame["size"], shrink))
    if min(shrink) < 0 or w <= 2 or h <= 0:
        raise ValueError("invalid frame reduction")
    shapes = [masks(frame["blocks"][k]) for k in ids]
    rect = [bounds for _, _, bounds in shapes]
    meta = {
        "sampler": "relax",
        "samples": samples,
        "blocks": n,
        "valid": 0,
        "quoted": 0,
    }
    for left, right, top, bottom, *_ in rect:
        if max(-MOTION, 1 - left) > min(MOTION, w - 2 - right) or max(
            -MOTION, -top
        ) > min(MOTION, h - 1 - bottom):
            return meta, []
    arcs, first = edges(frame)
    source = Path(__file__).with_suffix(".cu").read_text(encoding="utf8")
    kernel = cp.RawKernel(source, "pack_groups")
    arrays = [cp.asarray(a, dtype=cp.int32) for a in (rect, arcs, first)]
    result = cp.empty((samples, 4 + n * 2), dtype=cp.int32)
    kernel(
        ((samples + 127) // 128,),
        (128,),
        (
            np.int32(n),
            np.int32(RADIUS),
            np.int32(samples),
            np.uint32(seed),
            *arrays,
            penalties(shapes),
            cp.asarray([w, h, *shrink], dtype=cp.int32),
            result,
        ),
    )
    valid = result[result[:, 0] == 0].get()
    jobs = []
    for row in select(valid, keep):
        moves = [
            [k, int(x), int(y)]
            for k, (x, y) in zip(ids, row[4:].reshape(n, 2))
            if x or y
        ]
        if moves or any(shrink):
            jobs.append({"moves": moves, "prediction": row[1:4].tolist()})
    meta.update(valid=len(valid), quoted=len(jobs))
    return meta, jobs
