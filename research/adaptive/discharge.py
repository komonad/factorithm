"""Measure one batch-size edit at each machine on a shared straight discharge lane."""

import argparse
import base64
import csv
import hashlib
import json
import zlib
from pathlib import Path

from bench import ROOT, digest, process, read, save


def decode(layout):
    code = layout["blueprint"]
    assert code.startswith("0")
    return json.loads(zlib.decompress(base64.b64decode(code[1:])))


def checksum(layout):
    return hashlib.sha256(layout["blueprint"].encode()).hexdigest()


def point(record):
    return record["x"], record["y"]


def source(case, cache):
    layout = read(case / "layout.json")
    meta = read(case / "delivery.json")
    measurement = read(cache / meta["key"] / "measurement.json")
    assert meta["blueprint"] == checksum(layout)
    return layout, measurement


def difference(before, after):
    a, b = decode(before), decode(after)
    first, second = (v["blueprint"]["entities"] for v in (a, b))
    [(index, arm)] = [(i, e) for i, e in enumerate(first) if e != second[i]]
    assert arm["name"] == "stack-inserter" and "control_behavior" not in arm
    assert "override_stack_size" not in arm
    n = second[index]["override_stack_size"]
    arm["override_stack_size"] = n
    assert a == b
    return point(arm["position"]), n


def downstream(original, position, measurement):
    entities = decode(original)["blueprint"]["entities"]
    at = {point(e["position"]): e for e in entities}
    hands = {point(e["position"]): e for e in measurement["cases"][0]["hands"]}
    arm = hands[position]
    x, y = point(arm["destination"])
    belt = at[x, y]
    d = belt.get("direction", 0)
    u, v = {0: (0, -1), 4: (1, 0), 8: (0, 1), 12: (-1, 0)}[d]
    sites = []
    for i in range(len(entities)):
        pos = x + i * u, y + i * v
        tile = at.get(pos, {})
        if tile.get("name") != belt["name"] or tile.get("direction", 0) != d:
            break
        site = position[0] + i * u, position[1] + i * v
        if site in hands and point(hands[site]["destination"]) == pos:
            assert hands[site]["source_name"] == arm["source_name"]
            assert hands[site]["name"] == "stack-inserter"
            assert (
                "override_stack_size" not in at[site]
                and "control_behavior" not in at[site]
            )
            sites.append(site)
    assert len(sites) >= 2 and sites[0] == position
    return sites


def control(layout, position, count, args, timing):
    body = decode(layout)
    [arm] = [
        e for e in body["blueprint"]["entities"] if point(e["position"]) == position
    ]
    arm["override_stack_size"] = count
    raw = json.dumps(body, separators=(",", ":")).encode()
    doc = dict(
        layout,
        verified=False,
        search={},
        blueprint="0" + base64.b64encode(zlib.compress(raw, 9)).decode(),
    )
    key = digest([args.binary, timing, doc])
    folder = args.out / key
    folder.mkdir(parents=True, exist_ok=True)
    if not (folder / "measurement.json").exists():
        save(folder / "source.json", doc)
        cmd = [
            args.exe,
            "validate",
            folder / "source.json",
            "--native",
            "--job",
            "lane_" + key[:16],
            "-o",
            folder,
        ]
        for k, q in timing.items():
            cmd.extend(["--" + k, str(q)])
        code, _ = process(cmd, folder / "run.log")
        if code and not (folder / "measurement.json").exists():
            raise RuntimeError(f"Validation failed, see {folder / 'run.log'}")
    return doc, read(folder / "measurement.json")


def experiment(name, args):
    a, b = (run / name for run in (args.before, args.after))
    assert read(a / "input.json") == read(b / "input.json")
    original, ref = source(a, args.cache)
    changed, measured = source(b, args.cache)
    start, batch = difference(original, changed)
    sites = downstream(original, start, ref)
    timing = {k: ref[k] for k in ("period", "warmup", "seconds")}
    seconds = timing["seconds"]
    [product] = [
        o["name"] for o in ref["cases"][0]["outputs"] if o["delivery"]["end_debt"] > 0
    ]
    cases = [(None, original, ref), (start, changed, measured)]
    cases.extend((p, *control(original, p, batch, args, timing)) for p in sites[1:])
    for pos, layout, run in cases:
        assert all(run[k] == n for k, n in timing.items())
        assert (
            run["version"] == ref["version"]
            and run["control_sha256"] == ref["control_sha256"]
        )
        [m] = run["cases"]
        assert not m["errors"] and m["blueprint_sha256"] == checksum(layout)
        [out] = [o for o in m["outputs"] if o["name"] == product]
        hands = {point(h["position"]): h for h in m["hands"]}
        [item] = hands[start]["items"].keys()
        values = [hands[p]["items"].get(item, 0) for p in sites]
        yield {
            "case": name,
            "product": product,
            "item": item,
            "seconds": seconds,
            "warmup": timing["warmup"],
            "order": "|".join(f"{x},{y}" for x, y in sites),
            "changed": "none" if pos is None else f"{pos[0]},{pos[1]}",
            "batch": 16 if pos is None else batch,
            "delivered": "|".join(map(str, values)),
            "goal": out["target"] * seconds,
            "withdrawn": out["delivery"]["withdrawn"],
            "end_debt": out["delivery"]["end_debt"],
            "peak_debt": out["demand"]["max_debt"],
            "all_outlets_passed": run["passed"],
            "game": run["version"]["base"],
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
    parser.add_argument("--cases", nargs="+", default=["normal-h122", "bus-h22"])
    args = parser.parse_args()
    args.exe = args.exe.resolve()
    args.binary = hashlib.sha256(args.exe.read_bytes()).hexdigest()
    args.out = args.out.resolve()
    rows = [row for name in args.cases for row in experiment(name, args)]
    with args.csv.open("w", encoding="utf-8", newline="") as f:
        writer = csv.DictWriter(f, list(rows[0]), lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)


if __name__ == "__main__":
    main()
