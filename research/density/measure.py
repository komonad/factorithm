"""Compare deployed geometry, transport spans and fixed-window delivery evidence."""

import argparse
import csv
import hashlib
import json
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


def metrics(doc):
    m = doc["metrics"]
    v = {k: m[k] for k in FIELDS}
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
            if recipe:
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
        logistics_tiles=transfer + belt + pipe,
        compact=m["area"] + transfer + belt + pipe,
        sha256=sha(doc["blueprint"]),
    )
    for k in ["compact", "logistics_tiles", "non_routing_tiles"]:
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
