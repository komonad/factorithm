"""Measure changes in the placement, assignment of shared beacons and material spans."""

import argparse
import hashlib
import json
import subprocess
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from measure import read


def model(exe, job, *flags):
    response = subprocess.run(
        [exe, *flags],
        input=json.dumps(job).encode() + b"\n",
        capture_output=True,
        check=True,
    )
    return json.loads(response.stdout)


def quote(m, price):
    if "coverage" not in m:
        return {"error": m.get("error", m.get("mount_error", "no model"))}
    cov = m["coverage"]
    a = (m["size"][0] - 2) * m["size"][1]
    t = len(cov["installed"])
    service = sum(b.get("cost", 0) for b in m["blocks"] if b["count"])
    total = service + price * t
    conflicts = [
        (d["owner"], d["recipe"], round(d["rate"] / max(d["need"], 1e-7), 5))
        for d in cov["groups"]
        if d["weak"]
    ]
    return {
        "area": a,
        "network": m["wire"],
        "beacons": t,
        "capacity": cov["minimum"],
        "cost": round(total, 3),
        "weak": conflicts,
        "fixed_routes": sum(b["transport"] for b in m["blocks"]),
        "size": m["size"],
    }


def variants(m):
    for i in m["order"]:
        b = m["blocks"][i]
        for v in b.get("resize", []):
            yield i, b["count"], v["count"], b["item"]


def run(args):
    root = args.output
    root.mkdir(exist_ok=True, parents=True)
    job = read(args.input)
    base = model(args.exe, job)
    if "coverage" not in base:
        raise ValueError(str(quote(base, 0)))
    price = read("resources/prices.json")
    grade = job.get("quality", {}).get("beacons", "legendary")
    module = job.get("modules", {}).get("beacon", {})
    tier = module.get("tier", 3)
    name = "speed-module" + ("-" + str(tier) if tier != 1 else "")
    overhead = job.get("build_prices", {})

    def unit(name, grade):
        return overhead.get(
            name + "@" + grade,
            overhead.get(name, price["unit"][name]) * price["quality"].get(grade, 1),
        )

    beacon = unit("beacon", grade) + 2 * unit(
        name, module.get("quality", job.get("quality", {}).get("modules", "legendary"))
    )
    header = quote(base, beacon)

    def inspect(v):
        i, old, n, item = v
        spec = dict(job, design=dict(job["design"], machine_counts=[[i, n]]))
        result = model(args.exe, spec)
        row = {"id": i, "from": old, "to": n, "item": item, **quote(result, beacon)}
        d = root / f"b{i}n{n}"
        d.mkdir(exist_ok=True)
        (d / "input.json").write_text(
            json.dumps(spec, ensure_ascii=False, indent=2) + "\n", encoding="utf8"
        )
        if args.store and "coverage" in result:
            (d / "model.json").write_text(json.dumps(result), encoding="utf8")
        return row

    with ThreadPoolExecutor(args.workers) as pool:
        rows = list(pool.map(inspect, variants(base)))
    evidence = {
        "input": job,
        "model_sha": hashlib.sha256(args.exe.read_bytes()).hexdigest(),
        "tower_cost": beacon,
        "base": header,
        "variants": rows,
    }
    (root / "quotes.json").write_text(
        json.dumps(evidence, ensure_ascii=False, indent=2) + "\n", encoding="utf8"
    )
    viable = [v for v in rows if v.get("capacity", 0) >= 1.0 - 1e-7]
    print(header, len(rows), "viable", len(viable))
    for v in sorted(viable, key=lambda v: v["area"] + v["network"] + v["fixed_routes"])[
        :10
    ]:
        print(
            v["id"],
            v["item"],
            v["from"],
            v["to"],
            v["area"],
            v["network"],
            v["beacons"],
            round(v["cost"] - header["cost"]),
        )


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("input", type=Path)
    p.add_argument("--output", type=Path, required=True)
    p.add_argument("--exe", type=Path, required=True)
    p.add_argument("--workers", type=int, default=4)
    p.add_argument("--store", action="store_true")
    run(p.parse_args())
