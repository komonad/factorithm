"""Run complete placement and routing on a reproducible shortlist of jobs."""

import argparse
import hashlib
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import run
from measure import read


def solve(args, source):
    folder = source.parent
    tag = folder.parent.name + "-" + folder.name
    spec = read(source)
    dest = args.run / tag
    if (dest / "score.json").is_file():
        row = read(dest / "score.json")
        assert row["job"] == run.bench.digest(spec) and row["binary"] == args.binary
    else:
        row = run.bench.generate(args, (tag, folder.parent.name, spec))
    if row["exit"]:
        return {"tag": tag, "error": row.get("error", "")[:200]}
    m = read(dest / "layout.json")["metrics"]
    return {
        "tag": tag,
        **{
            k: m[k]
            for k in (
                "area",
                "compact",
                "logistics_tiles",
                "belt_tiles",
                "pipe_tiles",
                "arms",
                "machines",
                "direct",
                "beacons",
                "splitters",
                "beacon_joins",
                "beacon_stagger",
                "cost_index",
            )
        },
        "sha": row["blueprint"],
    }


def choose(path):
    info = read(path)
    caps = info["input"].get("constraints", {})
    for v in info["variants"]:
        if v.get("capacity", 0) < 0.999999:
            continue
        x, y = v["size"]
        if (
            x - 2 > caps.get("max_depth", 1e5)
            or y > caps.get("max_interface_width", 1e5)
            or (x - 2) * y > caps.get("max_area", 1e9)
        ):
            continue
        yield path.parent / f"b{v['id']}n{v['to']}" / "input.json"


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("files", type=Path, nargs="+")
    p.add_argument("--exe", type=Path, required=True)
    p.add_argument("--run", type=Path, required=True)
    p.add_argument("--workers", type=int, default=4)
    args = p.parse_args()
    args.threads = args.multiplier = 1
    args.adaptive = False
    args.exe = args.exe.resolve()
    args.binary = hashlib.sha256(args.exe.read_bytes()).hexdigest()
    args.run = args.run.resolve()
    specs = [
        s for q in args.files for s in (choose(q) if q.name == "quotes.json" else [q])
    ]
    print("jobs", len(specs), flush=True)
    with ThreadPoolExecutor(args.workers) as pool:
        rows = list(pool.map(lambda f: solve(args, f), specs))
    if rows:
        run.bench.save(args.run / "report.json", rows)
        best = sorted([r for r in rows if "error" not in r], key=lambda v: v["compact"])
        print("solved", len(best))
        for r in best[:10]:
            print(
                *(
                    r[k]
                    for k in (
                        "tag",
                        "compact",
                        "area",
                        "belt_tiles",
                        "pipe_tiles",
                        "arms",
                        "machines",
                        "direct",
                        "beacons",
                        "splitters",
                        "cost_index",
                    )
                )
            )
