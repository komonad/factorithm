"""Generate an initial layout, search refits and select a measured winner."""

import argparse
import contextlib
import hashlib
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import route
import run
import translate
from measure import read, sha

bench = run.bench


def fingerprint(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def task(args):
    if args.case:
        spec = next((job for name, _, job in run.tasks() if name == args.case), None)
        if spec is None:
            raise ValueError(f"unknown benchmark {args.case}")
    else:
        spec = read(args.input)
    if args.attempts:
        spec.pop("effort", None)
        spec["attempts"] = args.attempts
    if "effort" in spec or not isinstance(spec.get("attempts"), int):
        raise ValueError("provide a finite --attempts budget")
    spec.setdefault("period", bench.period(spec))
    spec.setdefault("seconds", 600)
    spec.setdefault("warmup", 1800)
    return spec


def invoice(folder):
    m = read(folder / "layout.json")
    fields = (
        "depth",
        "height",
        "area",
        "belt_tiles",
        "pipe_tiles",
        "arms",
        "machines",
        "machine_tiles",
        "machine_occupancy",
        "beacons",
        "cost_index",
        "beacon_run_score",
        "machine_run_score",
        "arm_run_score",
        "row_score",
        "longest_beacon_run",
        "beacon_stagger",
        "alignment",
        "compact",
    )
    return {
        "case": folder.name,
        "sha256": sha(m["blueprint"]),
        **{k: m["metrics"][k] for k in fields},
    }


def score(m, rank):
    if rank == "belt_tiles":
        return m[rank], m["case"]
    return (
        -m[rank] if rank in {"alignment", "machine_occupancy"} else m[rank],
        m["compact"],
        -m["alignment"],
        m["cost_index"],
        m["case"],
    )


def main(args):
    args.exe = args.exe.resolve()
    args.model = args.model.resolve()
    args.binary = fingerprint(args.exe)
    args.run = args.run.resolve()
    args.cache = args.cache.resolve()
    args.threads = args.multiplier = 1
    args.adaptive = False
    spec = task(args)
    sampler = Path(translate.__file__)
    kernel = sampler.with_name("relax.cu" if args.relax else "shifts.cu")
    state = {
        "config": spec,
        "initial_sha256": bench.digest(spec),
        "engine": args.binary,
        "model": fingerprint(args.model),
        "sampler": fingerprint(sampler),
        "kernel": fingerprint(kernel),
        "settings": {
            k: getattr(args, k)
            for k in (
                "samples",
                "keep",
                "top",
                "generations",
                "rank",
                "verify",
                "shrink",
                "ejections",
                "relax",
            )
        },
    }
    if args.relax:
        state["relaxation"] = fingerprint(sampler.with_name("relax.py"))
    root = args.run
    root.mkdir(parents=True, exist_ok=True)
    path = root / "experiment.json"
    if path.exists() and read(path) != state:
        raise ValueError("experiment configuration differs from the stored run")
    bench.save(path, state)
    if not (root / "initial/score.json").exists():
        bench.generate(args, ("initial", args.case or args.input.stem, spec))
    if not (root / "initial/replay.json").exists():
        raise ValueError(
            f"a resolved shelf or sequence replay is required. See {root / 'initial/search.log'}"
        )
    initial = invoice(root / "initial")
    best = initial
    trace = {"initial": initial, "generations": []}

    def select(candidates):
        for row in sorted(candidates, key=lambda r: score(r, args.rank)):
            if not args.verify:
                return row
            dest = root / row["case"]
            bench.validate(args, read(dest / "score.json"))
            delivery = read(dest / "delivery.json")
            if delivery["blueprint"] != row["sha256"]:
                raise ValueError("delivery fingerprint mismatch")
            row["check"] = delivery
            if delivery["passed"] and delivery["window_filled"]:
                return row
        return None

    for i in range(args.generations):
        parent = best or initial
        folder = root / parent["case"]
        output = root / "geometry" / f"round{i + 1:02d}"
        options = argparse.Namespace(
            input=folder / "replay.json",
            exe=args.model,
            output=output,
            samples=args.samples,
            keep=args.keep,
            workers=args.workers,
            reference=folder / "layout.json",
            belt_only=args.rank == "belt_tiles",
            ejections=args.ejections,
            shrink=args.shrink,
            relax=args.relax,
        )
        output.mkdir(parents=True, exist_ok=True)
        report = output / "report.json"
        if not report.is_file():
            with (
                (output / "model.log").open("w", encoding="utf-8") as log,
                contextlib.redirect_stdout(log),
            ):
                translate.campaign(options)
        proposals = read(report)
        if proposals["meta"]["reference"] != parent["sha256"]:
            raise ValueError("reference fingerprint differs from the routed incumbent")
        shortlist = list(route.exchanges(report, args.top))
        print(
            "search",
            i + 1,
            proposals["meta"],
            len(shortlist),
            "routed attempts",
            flush=True,
        )
        with ThreadPoolExecutor(args.workers) as pool:
            results = list(pool.map(lambda p: route.solve(args, p), shortlist))
        successes = [invoice(root / r["tag"]) for r in results if "error" not in r]
        rejected = [r for r in results if "error" in r]
        best = select([parent, *successes])
        trace["generations"].append(
            {
                "meta": proposals["meta"],
                "candidates": successes,
                "errors": rejected,
                "winner": best["case"] if best else None,
            }
        )
        trace["winner"] = best
        bench.save(root / "selection.json", trace)
        if best is None:
            raise ValueError("no validated candidates")
        print(
            "winner",
            best["case"],
            args.rank,
            best[args.rank],
            best["sha256"],
            flush=True,
        )
        if best["sha256"] == parent["sha256"]:
            break
    folder = root / best["case"]
    print(folder / "layout.json")
    print(folder / "blueprint.txt")


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    choice = p.add_mutually_exclusive_group(required=True)
    choice.add_argument("--case")
    choice.add_argument("--input", type=Path)
    p.add_argument("--run", type=Path, required=True)
    p.add_argument("--exe", type=Path, required=True)
    p.add_argument("--model", type=Path, required=True)
    p.add_argument("--attempts", type=int)
    p.add_argument(
        "--rank",
        choices=[
            "area",
            "machine_occupancy",
            "compact",
            "alignment",
            "belt_tiles",
            "pipe_tiles",
            "cost_index",
        ],
        default="compact",
    )
    p.add_argument("--verify", action="store_true")
    p.add_argument("--cache", type=Path, default=bench.ROOT / "output/measurements")
    p.add_argument("--generations", type=int, default=2)
    p.add_argument("--workers", type=int, default=5)
    p.add_argument("--samples", type=int, default=1048576)
    p.add_argument("--keep", type=int, default=144)
    p.add_argument("--top", type=int, default=6)
    p.add_argument("--ejections", type=int, default=0)
    p.add_argument(
        "--relax",
        action="store_true",
        help="Price simultaneous block translations on CUDA",
    )
    p.add_argument("--shrink", type=int, nargs=2, default=[0, 0])
    args = p.parse_args()
    if args.relax and args.ejections:
        p.error("--ejections applies only to the rigid group sampler")
    if (
        min(
            args.generations,
            args.workers,
            args.samples,
            args.keep,
            args.top,
            args.attempts or 1,
        )
        <= 0
        or min(args.shrink) < 0
        or args.ejections < 0
    ):
        p.error("budgets must be positive and crop sizes non-negative")
    main(args)
