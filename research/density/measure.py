"""Compare deployed geometry, transport spans and fixed-window delivery evidence."""

import argparse
import csv
import hashlib
import json
from collections import Counter, defaultdict
from itertools import combinations
from pathlib import Path

FIELDS = (
    "depth",
    "interface_width",
    "area",
    "belt_tiles",
    "pipe_tiles",
    "heat_pipes",
    "arms",
    "splitters",
    "machines",
    "beacons",
    "direct",
    "belt_turns",
    "beacon_stagger",
    "cost_index",
    "entities",
)
PARTS = ("area", "belt_tiles", "pipe_tiles", "transfer")


def read(file):
    return json.loads(Path(file).read_text(encoding="utf-8-sig"))


def sha(bp):
    return hashlib.sha256(bp.strip().encode()).hexdigest()


MACHINES = set(read(Path(__file__).parents[2] / "resources" / "rules.json")["machines"])


def equipment(doc):
    # Count pairs of physical entity IDs once across all shared baselines.
    pairs = set()
    columns = defaultdict(list)
    hands = set()
    for idx, (x, y, w, h, d, kind, recipe, *_) in enumerate(doc["layout"]["entities"]):
        if kind.endswith("inserter"):
            hands.add((x, y, d))
        if kind in MACHINES or recipe:
            for axis, u, v, a, b in [(0, x, y, w, h), (1, y, x, h, w)]:
                for edge in (-1, 0, 1):
                    columns[axis, edge, v + edge * b / 2].append(
                        (u - a / 2, u + a / 2, v - b / 2, v + b / 2, idx)
                    )
    bridges = defaultdict(list)
    arm_score = long_arm = 0
    for x, y, w, h, d, kind, *_ in doc["layout"]["entities"]:
        if not kind.endswith("inserter"):
            continue
        u, v = (x, y) if d % 8 else (y, x)
        extent = 1.5 if kind == "long-handed-inserter" else 0.5
        bridges[int(not d % 8), u - extent, u + extent].append(v)
        dx, dy = (0, 1) if d % 8 else (1, 0)
        if (x - dx, y - dy, d) not in hands:
            n = 1
            while (x + dx * n, y + dy * n, d) in hands:
                n += 1
            long_arm = max(long_arm, n)
            arm_score += n * n
    longest = 0
    for (axis, _, _), group in columns.items():
        seq = []
        end = lo = hi = 0
        for left, right, top, bottom, idx in sorted(group):
            if (
                seq
                and left != end
                and not any(
                    max(top, lo) < y < min(bottom, hi)
                    for y in bridges.get((axis, end, left), ())
                )
            ):
                pairs.update(combinations(seq, 2))
                seq = []
            end, lo, hi = right, top, bottom
            seq.append(idx)
            longest = max(longest, len(seq))
        pairs.update(combinations(seq, 2))
    return {
        "machine_run_score": doc["metrics"]["machines"] + 2 * len(pairs),
        "arm_run_score": arm_score,
        "longest_machine_run": longest,
        "longest_arm_run": long_arm,
    }


def opposing(sites, entities):
    """Measure contiguous facing edges between outward-only beacon rows."""
    machines = [e for e in entities if e[5] in MACHINES]
    spans = defaultdict(set)
    for axis in (0, 1):
        other = 1 - axis
        faces = {}
        for site in sites:
            directions = set()
            for e in machines:
                if (
                    abs(e[0] - site[0]) >= (e[2] + 9) / 2
                    or abs(e[1] - site[1]) >= (e[3] + 9) / 2
                ):
                    continue
                gap = e[axis] - site[axis]
                if abs(gap) < (3 + e[axis + 2]) / 2:
                    directions.add(0)
                else:
                    directions.add(1 if gap > 0 else -1)
            if len(directions) == 1:
                faces[site[axis], site[other]] = directions.pop()
        for (a, t), sign in faces.items():
            if sign != -1:
                continue
            for dx in range(-2, 3):
                if faces.get((a + 3, t + dx)) == 1:
                    spans[axis, a].update(
                        t + i for i in range(-1, 2) if abs(i - dx) <= 1
                    )
    lengths = []
    for columns in spans.values():
        for x in columns:
            if x - 1 in columns:
                continue
            n = 1
            while x + n in columns:
                n += 1
            if n >= 6:
                lengths.append(n)
    return sum(lengths), sum(x * x for x in lengths) / 9


def rows(doc):
    sites = {
        (x, y) for x, y, _, _, _, k, *_ in doc["layout"]["entities"] if k == "beacon"
    }
    score = len(sites)
    longest = int(bool(sites))
    members = set()
    lengths = []
    long_members = set()
    for x, y in sites:
        for dx, dy in ((3, 0), (0, 3)):
            if (x - dx, y - dy) in sites:
                continue
            group = []
            a, b = x, y
            while (a, b) in sites:
                group.append((a, b))
                a, b = a + dx, b + dy
            n = len(group)
            if n > 1:
                lengths.append(n)
            if n >= 3:
                members.update(group)
            if n >= 8:
                long_members.update(group)
            longest = max(longest, n)
            score += n * (n - 1)
    # Count collinear pairs across gaps separately from contiguous runs.
    # The denser axis is invariant under a quarter-turn of the factory.
    axis_pairs = max(
        sum(n * (n - 1) for n in Counter(p[axis] for p in sites).values())
        for axis in (0, 1)
    )
    total = len(sites)
    span, penalty = opposing(sites, doc["layout"]["entities"])
    return {
        "double_beacon_span": span,
        "double_beacon_score": penalty,
        "beacons_in_rows": len(members),
        "long_beacon_share": round(len(long_members) / max(total, 1), 6),
        "beacon_axis_share": round(axis_pairs / max(total * (total - 1), 1), 6),
        "beacon_run_score": score,
        "longest_beacon_run": longest,
        "long_runs": sum(n >= 8 for n in lengths),
    }


def cover(sites, gap):
    """Minimum straight lines to cover all sites, by bipartite matching."""

    def runs(axis):
        spans = []
        for i, e in enumerate(sites):
            span = e[2 + axis] / 2
            spans.append((e[1 - axis], e[axis] - span, e[axis] + span, i))
        ids = [None] * len(sites)
        group = -1
        prev = None
        for cross, lo, hi, i in sorted(spans):
            if prev is None or cross != prev[0] or lo > prev[1] + gap:
                group += 1
            ids[i] = group
            prev = cross, hi
        return ids

    links = defaultdict(list)
    for row, col in zip(runs(0), runs(1)):
        links[row].append(col)
    horizontal = {}
    vertical = {}
    for start in links:
        queue = [start]
        came = {}
        for row in queue:
            for col in links[row]:
                if col in came:
                    continue
                came[col] = row
                if col in vertical:
                    queue.append(vertical[col])
                    continue
                while col is not None:
                    row = came[col]
                    vertical[col] = row
                    col, horizontal[row] = horizontal.get(row), col
                break
            else:
                continue
            break
    return len(horizontal)


def complexity(doc):
    m = doc["metrics"]
    e = doc["layout"]["entities"]
    machines = cover([x for x in e if x[5] in MACHINES or x[6]], 3)
    towers = cover([x for x in e if x[5] == "beacon"], 0)
    changes = sum(
        m.get(k, 0)
        for k in (
            "belt_turns",
            "inline_merges",
            "opposed_merges",
            "lane_filters",
            "splitters",
            "underground_pairs",
        )
    )
    return {
        "machine_lines": machines,
        "beacon_lines": towers,
        "belt_changes": changes,
        "layout_complexity": machines + towers + changes,
    }


def metrics(doc):
    m = doc["metrics"]
    v = {k: m[k] for k in FIELDS}
    geometry = {**rows(doc), **equipment(doc), **complexity(doc)}
    for key in ("machine_lines", "beacon_lines"):
        if key in m.get("regularity", {}) and m["regularity"][key] != geometry[key]:
            raise ValueError(f"{key} differs from geometry")
    v["underground_pairs"] = m["underground_pairs"]
    v["belt_backtrack"] = m.get("belt_backtrack", 0)
    v.update(geometry)
    fields = [
        ("beacons", "beacon_run_score"),
        ("machines", "machine_run_score"),
        ("arms", "arm_run_score"),
    ]
    v["row_score"] = sum(v[k] for _, k in fields)
    # Earlier reports preserve their published ranking formula.
    penalty = v["double_beacon_score"] if "double_beacon_score" in m else 0
    v["alignment"] = sum((v[k] - v[n]) / v[n] for n, k in fields if v[n]) - (
        2 * v["beacon_stagger"] + penalty
    ) / max(v["beacons"], 1)
    if "alignment" in m and abs(v["alignment"] - m["alignment"]) > 1e-7:
        raise ValueError("alignment differs from geometry")
    body = 0
    transfer = 0
    machine = 0
    belt = pipe = 0
    grid = {}
    for x, y, w, h, d, name, recipe, *_ in doc["layout"]["entities"]:
        if name.startswith("ee-"):
            continue
        if name.endswith(("belt", "splitter")):
            belt += w * h
            grid[x, y] = "belt"
        elif name in {"pipe", "pipe-to-ground", "overflow-valve", "pump"}:
            pipe += w * h
            grid[x, y] = "pipe"
        else:
            body += w * h
            if name.endswith(("inserter", "-chest")) or name in {
                "storage-tank",
                "heat-pipe",
            }:
                transfer += w * h
            if recipe or name in MACHINES:
                machine += w * h
    if body + belt + pipe != m["used"]:
        raise ValueError("body area mismatch")
    for x, y, x1, y1, *_ in doc["layout"]["links"]:
        length = int(abs(x1 - x) + abs(y1 - y)) - 1
        if grid.get((x, y)) == "belt":
            belt += length
        elif grid.get((x, y)) == "pipe":
            pipe += length
        else:
            raise ValueError(f"unknown tunnel at {x},{y}")
    if belt != m["belt_tiles"] or pipe != m["pipe_tiles"]:
        raise ValueError("span mismatch")
    v.update(
        transfer=transfer,
        non_routing_tiles=body,
        machine_tiles=machine,
        non_routing_occupancy=round(body / m["area"], 6),
        machine_occupancy=round(machine / m["area"], 6),
        logistics_tiles=transfer + belt + pipe,
        compact=m["area"] + transfer + belt + pipe,
        sha256=sha(doc["blueprint"]),
    )
    for k in [
        "compact",
        "logistics_tiles",
        "machine_tiles",
        "non_routing_tiles",
        "row_score",
        *geometry,
    ]:
        if k in m and v[k] != m[k]:
            raise ValueError(f"{k} disagrees with geometry")
    return v


def delivery(doc, file):
    e = doc.get("measurement")
    if e and e.get("blueprint_sha256") == sha(doc["blueprint"]):
        goals = doc["outputs_s"]
        if {r["product"]: r["target"] for r in e["products"]} != goals:
            raise ValueError("outlets differ from the report")
        filled = all(
            abs(r["target"] * e["window_s"] - r["withdrawn"]) < 1e-6
            for r in e["products"]
        )
        return {
            "withdrawals": filled,
            "periodic": e["mode"] == "demand" and filled,
            "seconds": e["window_s"],
            "game": e["game"],
        }
    proof = file.with_name("delivery.json")
    if not proof.exists():
        return {"withdrawals": None, "periodic": None, "seconds": None, "game": None}
    m = read(proof)
    if m["blueprint"] != sha(doc["blueprint"]):
        raise ValueError("stale measurement")
    spec = read(file.with_name("input.json"))
    targets = doc["outputs_s"]
    if {r["item"]: r["target"] for r in m["outputs"]} != targets:
        raise ValueError("measured a different order")
    return {
        "withdrawals": not m["errors"] and m["window_filled"],
        "periodic": m["passed"],
        "seconds": spec["seconds"],
        "game": m["version"],
    }


def compare(a, b):
    """One score permits tradeoffs, the other preserves every positive overrun."""
    paid = sum(max(0, a[k] - b[k]) for k in PARTS)
    saved = sum(max(0, b[k] - a[k]) for k in PARTS)
    assert paid - saved == a["compact"] - b["compact"]
    land = a["area"] / b["area"]
    movement = a["logistics_tiles"] / max(1, b["logistics_tiles"])
    return {
        "change_pct": round((paid - saved) * 100 / b["compact"], 3),
        "excess_tiles": paid,
        "savings_tiles": saved,
        "excess_pct": round(paid * 100 / b["compact"], 3),
        "land_ratio": round(land, 5),
        "logistics_ratio": round(movement, 5),
        "cost_ratio": round(a["cost_index"] / b["cost_index"], 5)
        if b["cost_index"]
        else None,
    }


def analyze(file):
    doc = read(file)
    return dict(**metrics(doc), **delivery(doc, file))


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("layouts", type=Path, nargs="+")
    p.add_argument("--reference", type=Path)
    p.add_argument("--csv", type=Path)
    args = p.parse_args()
    ref = metrics(read(args.reference)) if args.reference else None
    rows = []
    for file in args.layouts:
        cur = analyze(file)
        name = file.parent.name if file.name == "layout.json" else file.stem
        delta = compare(cur, ref) if ref else {}
        rows.append(dict(case=name, **cur, **delta))
        print(
            name,
            *(
                cur[k]
                for k in [*PARTS, "compact", "direct", "splitters", "withdrawals"]
            ),
            delta,
        )
    if args.csv:
        with args.csv.open("w", encoding="utf-8", newline="") as out:
            writer = csv.DictWriter(out, fieldnames=list(rows[0]), lineterminator="\n")
            writer.writeheader()
            writer.writerows(rows)


if __name__ == "__main__":
    main()
