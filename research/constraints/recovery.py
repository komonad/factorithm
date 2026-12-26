"""Match a material plan, installed disposal stages, and measured machine activity."""

import argparse
import hashlib
import json
from collections import Counter
from pathlib import Path


def read(path):
    return json.loads(path.read_text(encoding="utf-8-sig"))


def stage(spec):
    cycle = {k: v for k, v in spec.items() if k not in ("x", "y")}
    return json.dumps(cycle, sort_keys=True, separators=(",", ":"))


def measure(layout, plan, result):
    case, = result["cases"]
    digest = hashlib.sha256(layout["blueprint"].encode()).hexdigest()
    if case["blueprint_sha256"] != digest:
        raise ValueError("measurement and layout have different blueprint hashes")
    if not result.get("activity"):
        raise ValueError("measurement requires --activity")
    planned = plan["recovery"]
    if "unavailable" in planned:
        raise ValueError(planned["unavailable"])
    preview = Counter(map(stage, planned["manufacturing"]))
    built = layout["recovery"].get("manufacturing", [])
    equipment = {
        (m["position"]["x"], m["position"]["y"]): m for m in case["machines"]
    }
    pickups = {}
    drops = {}
    for arm in case.get("hands", []):
        for side, table in [("source", drops), ("destination", pickups)]:
            point = arm.get(side)
            if point:
                table.setdefault((point["x"], point["y"]), []).append(arm)
    actual = {}
    ledger = []
    for operation in built:
        x, y = operation["x"], operation["y"]
        unit = equipment.pop((x, y), None)
        if not unit or (unit["name"], unit.get("recipe")) != (
            operation["machine"],
            operation["recipe"],
        ):
            raise ValueError(f"unexpected machine at {x}, {y}")
        name = operation["recipe"]
        if result.get("arm_activity"):
            incoming = Counter()
            returned = Counter()
            for arm in pickups.get((x, y), []):
                store = returned if arm.get("source_name") == "steel-chest" else incoming
                store.update(arm.get("items", {}))
            destinations = Counter()
            for arm in drops.get((x, y), []):
                destinations.update(arm.get("items", {}))
            if (incoming.keys() - operation["fresh_s"].keys()
                    or returned.keys() - operation["returned_s"].keys()
                    or destinations.keys() - {operation["product"]}):
                raise ValueError(f"unplanned material at {x}, {y}")
            ledger.append(dict(
                x=x, y=y, recipe=name, machine=operation["machine"],
                mixed=operation["to_mixed_belt"], crafts=unit["crafts"],
                fresh=incoming, returned=returned, discharged=destinations,
            ))
        site = actual.setdefault(
            name,
            dict(machines=0, working=0, planned_s=0.0, crafts=0, idle=[]),
        )
        site["machines"] += 1
        site["working"] += int(unit["crafts"] > 0)
        site["planned_s"] += operation["runs_s"]
        site["crafts"] += unit["crafts"]
        if not unit["crafts"]:
            site["idle"].append([x, y, unit.get("lacking")])
        # Several fabricators can share the same terminal recycling operation.
        recycle = operation["recycling"]
        site["recycling"] = recycle
        site["mixed_recycling_crafts"] = case["recovery"]["mixed_crafts"].get(recycle, 0)
        site["fixed_recycling_crafts"] = case["recovery"]["fixed_crafts"].get(recycle, 0)
    return {
        "blueprint": digest,
        "passed": result["passed"],
        "game": result["version"],
        "warmup": result["warmup"],
        "seconds": result["seconds"],
        "first_plan_matches": (
            preview == Counter(map(stage, built))
            and planned["fixed_recyclers"] == case["recovery"]["fixed"]
            and planned["mixed_recyclers"] == case["recovery"]["mixed"]
        ),
        "fixed_recyclers": case["recovery"]["fixed"],
        "mixed_recyclers": case["recovery"]["mixed"],
        "stages": actual,
        "transfers": ledger,
        "delivery": [
            {
                "name": entry["name"],
                "withdrawn": entry["delivery"]["withdrawn"],
                "end_debt": entry["delivery"]["end_debt"],
            }
            for entry in case["outputs"]
        ],
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("plan", type=Path)
    parser.add_argument("archive", type=Path)
    args = parser.parse_args()
    data = measure(
        read(args.archive / "layout.json"),
        read(args.plan),
        read(args.archive / "measurement.json"),
    )
    print(json.dumps(data, indent=2, sort_keys=True))
