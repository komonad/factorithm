"""Run paired layout searches from public settings and validate the selected layouts."""

import argparse
import hashlib
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "adaptive"))
import bench


def tasks():
    specs = bench.read(HERE / "tasks.json")
    for name, (family, attempts, seed) in specs.items():
        path = HERE / "jobs" / (family + ".json")
        if not path.is_file():
            path = bench.ROOT / "examples" / (family + ".json")
        job = bench.read(path)
        job.update(
            attempts=attempts, seed=seed, keep=1, period=bench.period(job), seconds=600
        )
        job["warmup"] = max(600, job.get("warmup", 0))
        assert not {"design", "floor", "allocation", "effort"} & job.keys()
        yield name, family, job


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("action", choices=["generate", "validate"])
    p.add_argument("run", type=Path)
    p.add_argument("--exe", type=Path, required=True)
    p.add_argument("--workers", type=int, default=1)
    p.add_argument("--threads", type=int, default=1)
    p.add_argument("--cache", type=Path, default=bench.ROOT / "output/measurements")
    p.add_argument("--cases", nargs="+")
    p.add_argument(
        "--objective",
        choices=[
            "original",
            "area",
            "machine_occupancy",
            "wiring",
            "compact",
            "balanced",
            "belts",
            "alignment",
        ],
        default="original",
    )
    p.add_argument("--placement", choices=["adaptive", "standard"])
    p.add_argument("--attempts", type=int)
    p.add_argument("--seed", type=int)
    p.add_argument("--seconds", type=int)
    p.add_argument("--period", type=int)
    args = p.parse_args()
    args.exe = args.exe.resolve()
    args.cache = args.cache.resolve()
    args.binary = hashlib.sha256(args.exe.read_bytes()).hexdigest()
    args.run = args.run.resolve()
    args.adaptive = False
    args.multiplier = 1
    cases = []
    for name, family, job in tasks():
        if args.cases and name not in args.cases:
            continue
        if args.objective != "original":
            job.pop("layout_search", None)
            job.pop("optimize", None)
            job["objective"] = args.objective
        for k in ("attempts", "seed", "placement", "seconds", "period"):
            if (v := getattr(args, k)) is not None:
                job[k] = v
        if min(job["seconds"], job["period"]) <= 0 or job["seconds"] % job["period"]:
            p.error("the measurement window must contain whole withdrawal periods")
        cases.append((name, family, job))
    if not cases or args.cases and len(cases) != len(args.cases):
        p.error("unknown or duplicate case")
    if args.action == "generate":
        with ThreadPoolExecutor(args.workers) as pool:
            list(pool.map(lambda x: bench.generate(args, x), cases))
    else:
        for name, _, _ in cases:
            dest = args.run / name
            score = bench.read(dest / "score.json")
            if score["job"] != bench.digest(bench.read(dest / "input.json")):
                raise ValueError(name)
            bench.validate(args, score)


if __name__ == "__main__":
    main()
