"""Measure the Nauvis competition exchange strings from a local git checkout.

Pages are observations, including construction stages and isolated component
experiments. They are not independent competitors or verified game throughput.
"""
import argparse
import base64
import collections
import csv
import hashlib
import json
import math
import zlib
from pathlib import Path
from urllib.parse import quote

SOURCE = "competitions/2025-Q1-Nauvis"
REVISION = "4634e85ae4572355f0ece1eae9e16c6db3e9e89b"
REPO = "https://github.com/abucnasty/factorio-benchmarks"
EXPERIMENTS = (
    "benchmarks/2026-07-05-automation-science-2.1.9/blueprints.txt",
    "benchmarks/inserter-clocking-methods/blueprints.txt",
)
RULES = Path(__file__).resolve().parents[2] / "resources" / "rules.json"
MACHINES = json.loads(RULES.read_text(encoding="utf8"))["machines"]
SQUARE = {
    **{name: spec["size"] for name, spec in MACHINES.items()},
    "substation": 2, "big-electric-pole": 2, "beacon": 3, "roboport": 4,
    "big-mining-drill": 5, "electric-mining-drill": 3, "storage-tank": 3,
    "pumpjack": 3, "radar": 3, "heating-tower": 3,
}
EXTERNAL = {"infinity-chest", "infinity-pipe", "electric-energy-interface"}
SPECIAL = {"car", "cargo-wagon", "locomotive", "straight-rail", "curved-rail-a", "curved-rail-b",
           "rail-signal", "rail-chain-signal", "train-stop"}
PIPES = {"pipe", "pipe-to-ground", "overflow-valve", "pump"}
VECTORS = [(0, -1), (1, 0), (0, 1), (-1, 0)]


def pages(root, indices=()):
    if "blueprint" in root:
        yield indices, root["blueprint"]
    for i, child in enumerate(root.get("blueprint_book", {}).get("blueprints", [])):
        yield from pages(child, indices + (i,))


def files(directory, experiments=False):
    sources = [f for f in sorted((directory / SOURCE).rglob("*.txt"))
               if f.parent.name == "blueprints" or f.name == "blueprints.txt"]
    if not sources:
        raise ValueError(f"No competition blueprints in {directory / SOURCE}")
    if experiments:
        sources.extend(directory / f for f in EXPERIMENTS)
    for f in sources:
        value = f.read_text(encoding="utf-8-sig").strip()
        if not value.startswith("0"):
            raise ValueError(f"unknown exchange format in {f}")
        doc = json.loads(zlib.decompress(base64.b64decode(value[1:])))
        for index, item in pages(doc):
            yield f.relative_to(directory).as_posix(), index, item, value


def bounds(entity):
    name = entity["name"]
    d = entity.get("direction", 0) // 4
    w = h = SQUARE.get(name, 1)
    if name.endswith("splitter"):
        w, h = 2, 1
    elif name == "recycler":
        w, h = 2, 4
    elif name == "pump" or name.endswith("-loader") or name in {
        "arithmetic-combinator", "decider-combinator", "selector-combinator",
    }:
        w, h = 1, 2
    if d % 2:
        w, h = h, w
    x, y = (math.floor(entity["position"][k]) for k in ("x", "y"))
    return x - w // 2, y - h // 2, w, h


def grid(entities):
    owners, boxes, flags = {}, {}, set()
    for i, e in enumerate(entities):
        name = e["name"]
        if name.startswith("ee-") or name in EXTERNAL:
            continue
        if name in SPECIAL:
            flags.add("rolling-stock-or-rail")
            continue
        x, y, w, h = boxes[i] = bounds(e)
        for u in range(x, x + w):
            for v in range(y, y + h):
                if (u, v) in owners:
                    flags.add("overlap")
                owners[u, v] = i
    return owners, boxes, flags


def hull(tiles):
    """Return half-open horizontal spans of the four-quadrant hull."""
    rows = {}
    for x, y in tiles:
        a, b = rows.get(y, (x, x + 1))
        rows[y] = (min(a, x), max(b, x + 1))
    if not rows:
        return []
    low, high = min(rows), max(rows)
    def scan(order):
        a, b = math.inf, -math.inf
        for y in order:
            if y in rows:
                l, r = rows[y]
                a, b = min(l, a), max(r, b)
            yield a, b
    north = scan(range(low, high + 1))
    south = reversed(list(scan(range(high, low - 1, -1))))
    return [(max(a, c), y, min(b, d))
            for y, ((a, b), (c, d)) in enumerate(zip(north, south), low)
            if max(a, c) < min(b, d)]


def components(entities, owners, boxes):
    # Endpoints are determined by actual pickup/drop tiles. This includes
    # long inserters and multiple parallel hands on the same pair of machines.
    groups = {i: set() for i in boxes if entities[i]["name"] in MACHINES}
    edges = []
    for i, (x, y, w, h) in boxes.items():
        e = entities[i]
        if not e["name"].endswith("inserter"):
            continue
        dx, dy = VECTORS[e.get("direction", 0) // 4]
        n = 2 if e["name"] == "long-handed-inserter" else 1
        u, v = (owners.get((x + sign * n * dx, y + sign * n * dy)) for sign in (1, -1))
        if u in groups and v in groups and u != v:
            groups[u].add(v)
            groups[v].add(u)
            edges.append((u, i, v))
    bundles = []
    left = set(groups)
    while left:
        pending, group = [left.pop()], set()
        while pending:
            i = pending.pop()
            group.add(i)
            pending.extend(groups[i] & left)
            left.difference_update(groups[i])
        bundles.append(group)
    return bundles, edges


def motifs(entities, boxes, groups, edges):
    # Two blocks match only under translation, including every internal hand.
    signatures = collections.defaultdict(list)
    for g in groups:
        if len(g) < 2:
            continue
        parts = g | {i for u, i, _ in edges if u in g}
        left = min(boxes[i][0] for i in parts)
        top = min(boxes[i][1] for i in parts)
        signature = tuple(sorted((
            boxes[i][0] - left, boxes[i][1] - top,
            entities[i]["name"], entities[i].get("recipe") or "",
            entities[i].get("direction", 0), entities[i].get("quality", "normal"),
        ) for i in parts))
        signatures[signature].append((left, top))
    return signatures


def analyse(bp):
    es = bp.get("entities", [])
    owners, boxes, flags = grid(es)
    groups, edges = components(es, owners, boxes)
    signatures = motifs(es, boxes, groups, edges)
    anchors = [i for i in boxes if es[i]["name"] == "beacon"]
    shared = 0
    for i in anchors:
        x, y = boxes[i][:2]
        served = sum(1 for j in {
            owners.get((u, v)) for u in range(x - 3, x + 6) for v in range(y - 3, y + 6)
        } if j is not None and es[j]["name"] in MACHINES)
        shared += served > 1
    runs = [len(ps) for ps in signatures.values()]
    structural = {
        "machines": sum(len(g) for g in groups),
        "beacons": len(anchors), "shared_beacon_sites": shared,
        "direct_hands": len(edges),
        "direct_machines": sum(len(g) for g in groups if len(g) > 1),
        "largest_component": max(map(len, groups), default=0),
        "largest_repeat": max(runs, default=0),
        "repeated_components": sum(n for n in runs if n >= 2),
    }
    if not owners:
        flags.add("empty")
    if flags:
        return {**structural, "exclusions": "|".join(sorted(flags))}
    xs, ys = zip(*owners)
    w, h = max(xs) - min(xs) + 1, max(ys) - min(ys) + 1
    def transport(name):
        return name.endswith(("belt", "splitter", "loader")) or name in PIPES
    fixed = sum(w * h for i, (_, _, w, h) in boxes.items() if not transport(es[i]["name"]))
    return dict(structural, exclusions="", width=w, height=h, area=w * h,
                non_routing_tiles=fixed, non_routing_occupancy=round(fixed / (w * h), 8),
                manhattan_hull=sum(r - l for l, _, r in hull(owners)))


def collect(directory, experiments=False):
    for f, path, bp, text in files(directory, experiments):
        raw = json.dumps(bp, ensure_ascii=False, sort_keys=True, separators=(",", ":"))
        yield {
            "file": f, "page": "/".join(map(str, path)),
            "exchange_sha256": hashlib.sha256(text.encode()).hexdigest(),
            "page_sha256": hashlib.sha256(raw.encode()).hexdigest(),
            **analyse(bp),
            "source": f"{REPO}/blob/{REVISION}/{quote(f)}",
        }


def main():
    p = argparse.ArgumentParser()
    p.add_argument("checkout", type=Path)
    p.add_argument("-o", "--output", type=Path, required=True)
    p.add_argument("--experiments", action="store_true")
    args = p.parse_args()
    rows = list(collect(args.checkout, args.experiments))
    columns = dict.fromkeys(k for r in rows for k in r)
    with args.output.open("w", newline="", encoding="utf8") as handle:
        writer = csv.DictWriter(handle, fieldnames=list(columns))
        writer.writeheader()
        writer.writerows(rows)
    print(len({r["file"] for r in rows}), "files,", len(rows), "pages,",
          sum(not r["exclusions"] for r in rows), "with tile metrics")


if __name__ == "__main__":
    main()
