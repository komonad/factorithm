"""Compare native delivery with the selected mixed-belt pickup and adjacent hand sizes."""

import argparse
import csv
import hashlib
from pathlib import Path

from bench import ROOT, read
from discharge import checksum, control, decode, point, source


def change(before, after):
    a, b = (decode(layout) for layout in (before, after))
    [meter] = after["metrics"]["metered_pickups"]
    pos = tuple(v + 0.5 for v in meter["pickup"])
    [hand] = [e for e in a["blueprint"]["entities"] if point(e["position"]) == pos]
    assert hand["name"] == "bulk-inserter" and "control_behavior" not in hand
    assert "override_stack_size" not in hand
    hand["override_stack_size"] = meter["batch"]
    assert a == b
    return pos, meter


def experiment(args):
    assert read(args.before / "input.json") == read(args.after / "input.json")
    before, ref = source(args.before, args.cache)
    after, verified = source(args.after, args.cache)
    pos, meter = change(before, after)
    timing = {k: ref[k] for k in ("period", "warmup", "seconds")}
    [product] = [
        o["name"] for o in ref["cases"][0]["outputs"] if o["delivery"]["end_debt"] > 0
    ]
    yield from observations(None, before, ref, ref, pos, meter, product)
    yield from observations(meter["batch"], after, verified, ref, pos, meter, product)
    for n in (meter["batch"] - 1, meter["batch"] + 1):
        if 0 < n < 12:
            layout, run = control(before, pos, n, args, timing)
            yield from observations(n, layout, run, ref, pos, meter, product)


def observations(n, layout, run, ref, pos, meter, product):
    assert all(
        run[k] == ref[k]
        for k in ("period", "seconds", "warmup", "control_sha256", "version")
    )
    [case] = run["cases"]
    assert not case["errors"] and case["blueprint_sha256"] == checksum(layout)
    [hand] = [h for h in case["hands"] if point(h["position"]) == pos]
    [host] = [
        m
        for m in case["machines"]
        if point(m["position"]) == point(hand["destination"])
    ]
    assert host["recipe"] == meter["recipe"]
    [out] = [o for o in case["outputs"] if o["name"] == product]
    yield {
        "pickup": f"{pos[0]},{pos[1]}",
        "recipe": meter["recipe"],
        "belt_crafts_s": meter["belt_crafts_s"],
        "downstream_min_s": meter["downstream_min_s"],
        "batch": "default" if n is None else n,
        "moved": "|".join(f"{k}={q}" for k, q in sorted(hand["items"].items())),
        "product": product,
        "goal": out["target"] * run["seconds"],
        "withdrawn": out["delivery"]["withdrawn"],
        "end_debt": out["delivery"]["end_debt"],
        "other_debt": sum(
            o["delivery"]["end_debt"] for o in case["outputs"] if o["name"] != product
        ),
        "all_outlets_passed": run["passed"],
        "game": run["version"]["base"],
        "warmup": run["warmup"],
        "seconds": run["seconds"],
        "period": run["period"],
        "control": run["control_sha256"],
        "blueprint": checksum(layout),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("before", type=Path)
    parser.add_argument("after", type=Path)
    parser.add_argument("--exe", required=True, type=Path)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--cache", type=Path, default=ROOT / "output" / "measurements")
    parser.add_argument("--csv", type=Path, required=True)
    args = parser.parse_args()
    args.exe = args.exe.resolve()
    args.binary = hashlib.sha256(args.exe.read_bytes()).hexdigest()
    args.out = args.out.resolve()
    rows = [{"case": args.after.name, **row} for row in experiment(args)]
    with args.csv.open("w", encoding="utf-8", newline="") as f:
        writer = csv.DictWriter(f, list(rows[0]), lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)


if __name__ == "__main__":
    main()
