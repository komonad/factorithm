"""Attribute realized belt tiles to connected spans between physical contacts.

The span bound keeps belt access sites fixed. It permits obstacles to disappear
and relaxes lane, capacity and heading constraints. It is a geometric bound only.
"""

import argparse
import json
from collections import Counter, defaultdict
from pathlib import Path

from measure import read, sha

EAST = 4
DIR = {0: (0, -1), 4: (1, 0), 8: (0, 1), 12: (-1, 0)}


def step(p, heading, distance=1):
    dx, dy = DIR[heading]
    return p[0] + dx * distance, p[1] + dy * distance


def label(e):
    return e[6] or e[5]


def audit(doc):
    entities = doc["layout"]["entities"]
    tiles = {}
    ground = {}
    contacts = defaultdict(list)
    direct = Counter()
    edges = defaultdict(set)
    tunnels = {}
    for x, y, x1, y1, *_ in doc["layout"]["links"]:
        tunnels[int(x), int(y)] = (int(x1), int(y1))
        tunnels[int(x1), int(y1)] = (int(x), int(y))
    for i, e in enumerate(entities):
        x, y, w, h, _, name = e[:6]
        if name.startswith("ee-"):
            continue
        occupied = [
            (int(x - w / 2) + a, int(y - h / 2) + b) for a in range(w) for b in range(h)
        ]
        for p in occupied:
            tiles[p] = i
        if name.endswith(("belt", "splitter")):
            for p in occupied:
                ground[p] = i
                edges[p].update(occupied)
    lo = min(tiles)[0]
    hi = max(tiles)[0]
    for x, y, _, _, d, name, *_ in entities:
        if not name.endswith("inserter"):
            continue
        reach = 2 if name == "long-handed-inserter" else 1
        a, b = (step((int(x), int(y)), d, k) for k in (reach, -reach))
        if a not in tiles or b not in tiles:
            continue
        u = entities[tiles[a]]
        v = entities[tiles[b]]
        if a in ground:
            contacts[a].append(("to", label(v)))
        if b in ground:
            contacts[b].append(("from", label(u)))
        if all(e[6] or e[5].endswith("-furnace") for e in (u, v)):
            direct[f"{label(u)} -> {label(v)}"] += 1
    hidden = Counter()
    incoming = set()
    outgoing = set()
    for p, i in ground.items():
        e = entities[i]
        if e[5].endswith("underground-belt") and e[8] == "input":
            if p not in tunnels:
                continue
            q = tunnels[p]
            hidden[p] = sum(abs(a - b) for a, b in zip(p, q, strict=True)) - 1
        else:
            q = step(p, e[4])
        if q in ground:
            incoming.add(q)
            outgoing.add(p)
            edges[q].add(p)
            edges[p].add(q)
    todo = set(ground)
    runs = []
    while todo:
        sites = set()
        stack = [min(todo)]
        while stack:
            p = stack.pop()
            if p in todo:
                todo.remove(p)
                sites.add(p)
                stack.extend(edges[p])
        west = {
            p
            for p in sites
            if p[0] == lo and p not in incoming and entities[ground[p]][4] == EAST
        }
        east = {
            p
            for p in sites
            if p[0] == hi and p not in outgoing and entities[ground[p]][4] == EAST
        }
        taps = west | east | {p for p in sites if contacts[p]}

        def by_role(role, group=sites):
            return sorted(
                {
                    recipe
                    for p in group
                    for action, recipe in contacts[p]
                    if action == role
                }
            )

        sources = by_role("from")
        targets = by_role("to")
        if west and sources:
            kind = "mixed"
        elif west:
            kind = "feed"
        elif east or any(name.endswith("-science-pack") for name in sources):
            kind = "delivery"
        elif sources or targets:
            kind = "internal"
        else:
            kind = "other"
        length = sum(1 + hidden[p] for p in sites)
        span = 1 + sum(max(a) - min(a) for a in zip(*taps, strict=True)) if taps else 0
        assert span <= length
        runs.append(
            {
                "kind": kind,
                "length": length,
                "span": span,
                "sources": sources,
                "targets": targets,
                "pins": sorted(taps),
            }
        )
    runs.sort(key=lambda r: -r["length"])
    assert sum(r["length"] for r in runs) == doc["metrics"]["belt_tiles"]
    assert sum(direct.values()) == doc["metrics"]["direct"]
    return {
        "blueprint": sha(doc["blueprint"]),
        "direct": dict(sorted(direct.items())),
        "runs": runs,
    }


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("files", nargs="+", type=Path)
    p.add_argument("--save", type=Path)
    p.add_argument("--top", type=int, default=5)
    args = p.parse_args()
    out = []
    for file in args.files:
        row = audit(read(file))
        out.append(row)
        print(file)
        for kind in ("feed", "mixed", "internal", "delivery", "other"):
            group = [r for r in row["runs"] if r["kind"] == kind]
            if group:
                print(
                    kind,
                    len(group),
                    sum(r["length"] for r in group),
                    sum(r["span"] for r in group),
                )
        for r in row["runs"][: args.top]:
            print(
                r["length"],
                r["span"],
                ",".join(r["sources"]),
                "->",
                ",".join(r["targets"]),
            )
    if args.save:
        args.save.write_text(json.dumps(out, indent=2) + "\n", encoding="utf8")


if __name__ == "__main__":
    main()
