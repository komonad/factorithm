"""Deterministic batched min-conflicts for finite floor models. Requires CuPy."""

from pathlib import Path

import cupy as cp
import numpy as np

from worker import serve


kernel = cp.RawKernel(Path(__file__).with_name("relax.cu").read_text("utf-8"), "relax")
i32 = np.int32


def solve(request, samples=8192, sweeps=10):
    unary = request["unary"]
    n = len(unary)
    widths = list(map(len, unary))
    if not 0 < n <= 8192 or not all(1 <= w <= 64 for w in widths):
        raise ValueError("unsupported variable count or domain width")
    incident = [[] for _ in unary]
    entries = []
    offset = 0
    for a, b, terms in request["pairs"]:
        matrix = np.asarray(terms, dtype=i32).reshape(widths[a], widths[b])
        for i, j, table in ((a, b, matrix.T), (b, a, matrix)):
            incident[i].append((j, offset))
            entries.append(table.ravel())
            offset += matrix.size
    edges = [e for row in incident for e in row]
    hints = request.get("hints", [])
    scores = cp.empty(samples, dtype=cp.int64)
    states = cp.empty((samples, n), dtype=cp.int32)

    def device(data):
        return cp.asarray(np.asarray(data, dtype=i32))

    kernel(
        (samples,),
        (64,),
        (
            i32(n),
            i32(sweeps),
            np.uint32(request["seed"]),
            i32(request["blocked"]),
            device(np.cumsum([0] + widths)),
            device([price for row in unary for price in row]),
            device(np.cumsum([0] + list(map(len, incident)))),
            device(edges),
            device(np.concatenate(entries) if entries else []),
            i32(len(hints)),
            device(hints),
            states,
            scores,
        ),
        shared_mem=4*n,
    )
    costs = scores.get()
    ids = np.argsort(costs, kind="stable")
    ids = ids[costs[ids] < (1 << 44)]
    if not len(ids):
        return [], samples
    # Keep both the lowest-energy configurations and distinct neighbourhoods.
    # A route probe can disagree with the projected length in the factor model.
    ordered = states[cp.asarray(ids)].get()
    best = []
    seen = set()
    for row in ordered:
        key = row.tobytes()
        if key not in seen:
            seen.add(key)
            best.append(row)
            if len(best) == 128:
                break
    selected = best[:4]
    if len(best) > 4:
        pool = np.stack(best)
        distance = np.full(len(best), n)
        for row in selected:
            distance = np.minimum(distance, np.count_nonzero(pool != row, axis=1))
        while len(selected) < min(16, len(best)):
            row = pool[distance.argmax()]
            selected.append(row)
            distance = np.minimum(distance, np.count_nonzero(pool != row, axis=1))
    return [row.tolist() for row in selected], samples


if __name__ == "__main__":
    kernel.compile()
    hardware = cp.cuda.runtime.getDeviceProperties(0)["name"].decode()
    serve(f"CUDA / {hardware}", solve)
