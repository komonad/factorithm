"""Compare disposal strategies on identical public jobs and native withdrawals."""

import argparse
import hashlib
import json
import subprocess
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from recovery import measure, read


def save(path, value):
    path.write_text(json.dumps(value, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")


def solve(args, settings, name):
    path = args.output / name
    path.mkdir()
    save(path / "input.json", settings)

    def invoke(action, source, dest, *flags):
        with (path / (action + ".log")).open("wb") as log:
            return subprocess.run(
                [args.exe, action, path / source, *flags, "-o", path / dest],
                stdout=log, stderr=log, check=False,
            ).returncode

    row = dict(seed=settings["seed"], strategy=settings["surplus_strategy"], routed=False)
    code = invoke("generate", "input.json", ".", "--threads", "1", "--progress")
    if code:
        error = (path / "generate.log").read_text(encoding="utf-8")
        if code not in (1, 2) or "panicked" in error:
            raise RuntimeError(f"generator failed in {path}")
        row["error"] = error.splitlines()[-1]
        return row
    row["routed"] = True
    if invoke("plan", "input.json", "plan.json"):
        raise RuntimeError(f"material plan failed in {path}")

    layout = read(path / "layout.json")
    job = hashlib.sha256(str(path.resolve()).encode()).hexdigest()[:16]
    code = invoke(
        "validate", "layout.json", "game", "--job", "rc" + job,
        "--native", "--activity", "--hands", "--period", str(args.period),
        "--warmup", str(args.warmup), "--seconds", str(args.seconds),
    )
    if code not in (0, 2) or not (path / "game" / "measurement.json").is_file():
        raise RuntimeError(f"measurement failed in {path}")
    report = read(path / "game" / "measurement.json")
    if (report["seconds"] != args.seconds or report["warmup"] != args.warmup
            or str(report["period"]) != str(args.period)):
        raise RuntimeError(f"measurement window changed in {path}")
    row.update(measure(layout, read(path / "plan.json"), report))
    for key in ("area", "routing_tiles", "machine_occupancy"):
        row[key] = layout["metrics"][key]
    return row


def summary(rows):
    result = {}
    for strategy in dict.fromkeys(r["strategy"] for r in rows):
        group = [r for r in rows if r["strategy"] == strategy]
        built = [r for r in group if r["routed"]]
        passed = [r for r in built if r["passed"]]
        active = [
            r for r in passed if r["stages"] and r["first_plan_matches"]
            and all(v["working"] == v["machines"] for v in r["stages"].values())
        ]
        result[strategy] = dict(
            attempted=len(group), routed=len(built),
            passed=[r["seed"] for r in passed],
            delivered_with_planned_manufacturing=[r["seed"] for r in active],
        )
    return result


def run(args):
    args.exe = args.exe.resolve()
    base = read(args.job)
    if args.period is None:
        args.period = base.get("period", "auto")
    if args.workers < 1 or args.seconds < 1 or args.warmup < 1:
        raise ValueError("workers and windows must be positive")
    args.output.mkdir(parents=True)
    tasks = [
        (dict(base, seed=i, surplus_strategy=s), f"{i}-{s}")
        for i in dict.fromkeys(args.seeds) for s in dict.fromkeys(args.strategies)
    ]
    binary = hashlib.sha256(args.exe.read_bytes()).hexdigest()
    save(args.output / "manifest.json", dict(
        binary=binary, warmup=args.warmup, seconds=args.seconds, period=args.period,
        jobs=[name for _, name in tasks],
    ))

    def execute(task):
        row = solve(args, *task)
        name = task[1]
        save(args.output / name / "analysis.json", row)
        print(name, row.get("passed", "unrouted"), row.get("mixed_recyclers"),
              row.get("area"), sum(x["end_debt"] for x in row.get("delivery", [])),
              flush=True)
        return row

    with ThreadPoolExecutor(args.workers) as executor:
        rows = list(executor.map(execute, tasks))
    totals = summary(rows)
    save(args.output / "summary.json", dict(summary=totals, results=rows))
    print(json.dumps(totals, indent=2))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("job", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--exe", type=Path, required=True)
    parser.add_argument("--seeds", type=int, nargs="+", required=True)
    policies = ("direct", "auto", "manufacture")
    parser.add_argument("--strategies", nargs="+", choices=policies, default=policies)
    parser.add_argument("--period", help="Withdrawal period in seconds or auto (default from the job)")
    parser.add_argument("--seconds", type=int, default=600)
    parser.add_argument("--warmup", type=int, default=1800)
    parser.add_argument("--workers", type=int, default=1)
    run(parser.parse_args())
