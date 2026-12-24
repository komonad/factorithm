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
                "beacon_run_score",
                "machine_run_score",
                "arm_run_score",
                "alignment",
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


def exchanges(path, count):
    report = read(path)
    options = [v for v in report["trials"] if v.get("capacity", 0) >= 1 - 1e-7]

    def length(x):
        return x["wire"] + x["pipe_tree"]

    def changes(x):
        return x["prediction"][0] + x["prediction"][2] * 0.1

    terms = (
        lambda x: length(x) + 0.3 * changes(x) + 7 * x["beacons"] - 0.1 * x["score"],
        lambda x: length(x) + 3 * changes(x),
        lambda x: length(x) - 0.8 * x["score"] + changes(x),
        lambda x: x["wire"] + 0.25 * x["pipe_tree"] + 0.45 * changes(x),
        lambda x: x["beacons"] * 20 + length(x) + changes(x),
    )
    if report["meta"].get("belt_only"):
        terms = (
            lambda x: x["wire"],
            lambda x: x["wire"] + 0.3 * changes(x),
            lambda x: x["wire"] + changes(x),
        )
    if report["meta"].get("sampler") == "relax":
        terms = (
            lambda x: 32 * x["conflicts"] + x["wire"] + x["prediction"][0] / 15,
            lambda x: 60 * x["conflicts"] + x["prediction"][2] * 4,
            lambda x: 12 * x["conflicts"] + x["wire"],
        )
    used = set()
    for i in range(min(count, len(options))):
        term = terms[i % len(terms)]

        def value(v, term=term):
            overlap = sum(tuple(q) in used for q in v["moves"])
            penalty = 2 if report["meta"].get("sampler") == "relax" else 35
            return term(v) + penalty * overlap, v["tag"]

        choice = min(options, key=value)
        used.update(map(tuple, choice["moves"]))
        options.remove(choice)
        yield path.parent / choice["tag"] / "input.json"


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("files", type=Path, nargs="+")
    p.add_argument("--exe", type=Path, required=True)
    p.add_argument("--run", type=Path, required=True)
    p.add_argument("--workers", type=int, default=4)
    p.add_argument("--top", type=int, default=6)
    args = p.parse_args()
    args.threads = args.multiplier = 1
    args.adaptive = False
    args.exe = args.exe.resolve()
    args.binary = hashlib.sha256(args.exe.read_bytes()).hexdigest()
    args.run = args.run.resolve()
    specs = []
    for q in args.files:
        if q.name == "quotes.json":
            specs.extend(choose(q))
        elif q.name == "report.json":
            specs.extend(exchanges(q, args.top))
        else:
            specs.append(q)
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
