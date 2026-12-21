"""Inspect maximal unbranched belt runs in a Factorithm layout."""

import json
import sys
from collections import Counter
from itertools import pairwise
from pathlib import Path


def backtracks(doc):
    v = doc["layout"]
    es = v["entities"]
    surface = {}
    visit = set()

    def step(p, d, n=1):
        return p[0] + (0, 1, 0, -1)[d] * n, p[1] + (-1, 0, 1, 0)[d] * n

    for (
        x,
        y,
        _width,
        _height,
        d,
        name,
        _recipe,
        _color,
        _type,
        _quality,
        items,
        *_,
    ) in es:
        p = int(x), int(y)
        if name.endswith("inserter"):
            r = 2 if name == "long-handed-inserter" else 1
            visit.update(step(p, d // 4, sign * r) for sign in [-1, 1])
        if name.endswith("belt"):
            surface[p] = d // 4, items
    tunnel = {
        (int(x), int(y)): (int(u), int(v))
        for x, y, u, v, liquid in v["links"]
        if not liquid
    }
    targets = {}
    incoming = Counter()
    for p, (d, _items) in surface.items():
        q = tunnel.get(p, step(p, d))
        if q not in surface:
            continue
        targets[p] = q
        incoming[q] += 1
    out = []
    for first in surface:
        if incoming[first] == 1:
            continue
        nodes = [first]
        labels = Counter()
        while nodes[-1] in targets:
            p = nodes[-1]
            labels.update(surface[p][1])
            q = targets[p]
            nodes.append(q)
            if incoming[q] != 1:
                break
        taps = [p for p in nodes if p in visit]
        points = [first, *taps, nodes[-1]]

        def axis(i, nodes=nodes, points=points):
            travel = sum(abs(a[i] - b[i]) for a, b in pairwise(nodes))
            extent = max(p[i] for p in points) - min(p[i] for p in points)
            return travel - (2 * extent - abs(points[0][i] - points[-1][i]))

        extra = axis(0) + axis(1)
        if extra <= 0:
            continue
        legs = []
        for p in nodes[:-1]:
            if not legs or legs[-1][1] != surface[p][0]:
                legs.append((p, surface[p][0]))
        out.append(
            (
                extra,
                labels.most_common(1)[0][0] if labels else "?",
                first,
                nodes[-1],
                len(taps),
                [p for p, d in legs],
            )
        )
    return sorted(out, reverse=True)


def metrics(doc):
    bends = backtracks(doc)
    return (
        sum(row[0] for row in bends),
        max((row[0] for row in bends), default=0),
        sum(row[0] >= 16 for row in bends),
    )


if __name__ == "__main__":
    for p in sys.argv[1:]:
        doc = json.loads(Path(p).read_bytes())
        print(p, *metrics(doc))
        for t in backtracks(doc)[:4]:
            print(*t[:5], t[5][:14])
