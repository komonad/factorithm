"""Compare audited layouts, including translated machine/hand signatures."""
import argparse
import base64
import csv
import hashlib
import importlib.util
import json
import math
import zlib
from collections import Counter, defaultdict
from pathlib import Path

from players import MACHINES, VECTORS, components, grid, hull

DENSITY = Path(__file__).resolve().parents[1] / "density" / "measure.py"
spec = importlib.util.spec_from_file_location("density_measure", DENSITY)
density = importlib.util.module_from_spec(spec)
spec.loader.exec_module(density)


def fraction(n, total):
    return n / total if total else None


def signatures(bp, products):
    entities = bp["entities"]
    owners, boxes, exclusions = grid(entities)
    if exclusions:
        raise ValueError(f"Unsupported geometry {sorted(exclusions)}")
    groups, direct = components(entities, owners, boxes)
    machines = set().union(*groups)
    beacons = set()
    contacts = defaultdict(list)
    for i, (x, y, w, h) in boxes.items():
        part = entities[i]
        if part["name"] == "beacon":
            beacons.add((x + 1, y + 1))
        if not part["name"].endswith("inserter"):
            continue
        d = part.get("direction", 0) // 4
        dx, dy = VECTORS[d]
        n = 2 if part["name"] == "long-handed-inserter" else 1
        for sign in [1, -1]:
            recipient = owners.get((x + sign * n * dx, y + sign * n * dy))
            if recipient in machines:
                a, b, u, v = boxes[recipient]
                contacts[recipient].append((x-a-u//2, y-b-v//2, part["name"], d))

    receivers = Counter()
    patterns = Counter()
    final = Counter()
    terminal_hits = []
    for i in machines:
        e = entities[i]
        x, y, w, h = boxes[i]
        served = [(u, v) for u in range(x-4, x+w+4) for v in range(y-4, y+h+4)
                  if (u, v) in beacons]
        receivers.update(served)
        key = e["name"], e.get("recipe"), tuple(sorted(contacts[i]))
        patterns[key] += 1
        if e.get("recipe") in products:
            terminal_hits.append(len(served))
            final[key] += 1

    def repeated(counts):
        return fraction(sum(n for n in counts.values() if n > 1), sum(counts.values()))

    adjacent = sum(any((x + 3*dx, y + 3*dy) in beacons for dx, dy in VECTORS)
                   for x, y in beacons)
    area = sum(r-l for l, y, r in hull(owners))
    return {
        "manhattan_hull": area,
        "hull_void": area-len(owners),
        "direct_destinations": fraction(len({v for _, _, v in direct}), len(machines)),
        "largest_direct_component": max(map(len, groups), default=0),
        "adjacent_beacons": fraction(adjacent, len(beacons)),
        "shared_beacon_sites": sum(v >= 2 for v in receivers.values()),
        "mean_recipients": fraction(sum(receivers.values()), len(beacons)),
        "repeat": repeated(patterns),
        "terminal_repeat": repeated(final),
        "terminal_coverage": fraction(sum(terminal_hits), len(terminal_hits)),
        "terminal_machines": len(terminal_hits),
    }


def measurement(path, doc, digest):
    proof = json.loads((path / "measurement.json").read_bytes())
    case, = proof["cases"]
    audit = json.loads((path / "audit.out").read_bytes()) if (path / "audit.out").exists() else None
    if audit and (not audit["passed"] or audit["cases"][0]["blueprint_sha256"] != digest):
        raise ValueError(f"Audit mismatch {path}")
    if not (proof["passed"] and case["passed"] and case["blueprint_sha256"] == digest
            and proof["levels"] == doc["levels"] and proof["period"] == 1):
        raise ValueError(f"Invalid demand test {path}")
    withdrawals = Counter()
    contracts = Counter()
    peak = 0
    for item in case["outputs"]:
        name = item["name"]
        contracts[name] += item["target"]
        reading = item["demand"]
        withdrawals[name] += reading["withdrawn"]
        peak = max(peak, reading["max_debt"])
        if len(reading["series"]) != proof["seconds"] or not item["passed"]:
            raise ValueError(f"Incomplete series {name}")
    for name, rate in doc["outputs_s"].items():
        if (not math.isclose(contracts[name], rate, abs_tol=1e-7)
                or not math.isclose(withdrawals[name], rate * proof["seconds"], abs_tol=1e-7)):
            raise ValueError(f"Different demand contract {name}")
    surface = case.get("surface_usage", {})
    recovery = case.get("recovery", {})
    pickup = recovery.get("pickup_returns", {})
    return {
        "control_sha256": proof["control_sha256"], "game": proof["version"]["base"],
        "warmup": proof["warmup"], "seconds": proof["seconds"], "period": proof["period"],
        "withdrawn": sum(withdrawals.values()), "peak_debt": peak,
        "demand_passed": case["passed"], "strict_passed": case["strict_passed"],
        "surface_occupied_fraction": surface.get("occupied_fraction"),
        "surface_idle_tiles": surface.get("idle"),
        "actual_feed_s": recovery.get("feed_s"),
        "pickup_arms": pickup.get("arms", 0), "pickup_items": pickup.get("picked", 0),
    }


def row(path):
    doc = json.loads((path / "layout.json").read_bytes())
    digest = hashlib.sha256(doc["blueprint"].encode("ascii")).hexdigest()
    data = json.loads(zlib.decompress(base64.b64decode(doc["blueprint"][1:])))["blueprint"]
    m = doc["metrics"]
    geometry = signatures(data, doc["outputs_s"])
    if ("manhattan_hull" in m and geometry["manhattan_hull"] != m["manhattan_hull"]
            or geometry["manhattan_hull"] - m["used"] != geometry["hull_void"]):
        raise ValueError(f"Exchange and layout differ {path}")
    info = {**density.metrics(doc), **{k: v for k, v in m.items() if isinstance(v, (int, float))},
            **geometry, **measurement(path, doc, digest)}
    info.update({f"regularity_{k}": v for k, v in m.get("regularity", {}).items()})
    info.update({
        "non_routing_hull": m["non_routing_tiles"]/geometry["manhattan_hull"],
        "outside_hull": m["area"] - geometry["manhattan_hull"],
        "direct_share": fraction(m["direct"], m["arms"]),
        "output_rate_s": sum(doc["outputs_s"].values()),
    })
    for key, name in [("area", "area"), ("used", "used"), ("machine_tiles", "machine"),
                      ("belt_tiles", "belt"), ("pipe_tiles", "pipe"),
                      ("routing_tiles", "routing"), ("beacons", "beacon"), ("arms", "arm")]:
        info[name+"_per_machine"] = fraction(m[key], m["machines"])
        info[name+"_per_output_s"] = fraction(m[key], info["output_rate_s"])
        info[name+"_density"] = fraction(m[key] * (9 if key == "beacons" else 1), m["area"])
    return info


def table(rows, file):
    keys = list(dict.fromkeys(k for entry in rows for k in entry))
    with file.open("w", encoding="utf-8-sig", newline="") as stream:
        writer = csv.DictWriter(stream, fieldnames=keys)
        writer.writeheader()
        writer.writerows(rows)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("paths", type=Path, nargs="+", help="Directories with layout.json and measurement.json")
    parser.add_argument("-o", "--output", type=Path, required=True)
    args = parser.parse_args()
    table([{"directory": str(p), **row(p)} for p in args.paths], args.output)


if __name__ == "__main__":
    main()
