"""Paired public-job evaluation. No replay or private design parameters."""

import argparse
import concurrent.futures
import hashlib
import json
import os
import subprocess
import time
from contextlib import contextmanager
from fractions import Fraction
from math import lcm
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
METRICS = [
    "depth",
    "interface_width",
    "area",
    "used",
    "belt_tiles",
    "pipe_tiles",
    "routing_tiles",
    "turns",
    "underground_pairs",
    "machines",
    "arms",
    "direct",
    "splitters",
    "beacons",
    "beacon_irregularity",
    "input_belts",
    "cost_index",
]


def read(path):
    return json.loads(path.read_text(encoding="utf-8-sig"))


def save(path, data):
    path.write_text(
        json.dumps(data, ensure_ascii=False, indent=2) + "\n", encoding="utf-8"
    )


def digest(value):
    raw = json.dumps(value, sort_keys=True, ensure_ascii=False, separators=(",", ":"))
    return hashlib.sha256(raw.encode()).hexdigest()


def period(job):
    # Solid withdrawals are indivisible. Each complete cycle must request
    # an integer count from every outlet, including fractional per-second rates.
    rates = [job["spm"]] if "spm" in job else list(job["per_min"].values())
    return lcm(*[(Fraction(str(rate)) / 60).denominator for rate in rates])


def jobs(suite):
    table = read(HERE / "cases.json")
    seen = set()
    cases = table[suite]
    if suite in {"single", "transfer"}:
        cases = [
            (
                f"{label}-{axis}{cap}",
                base,
                attempts,
                seed,
                cap if axis == "d" else None,
                cap if axis == "h" else None,
                {},
            )
            for label, base, attempts, seed, depths, heights in cases
            for axis, values in (("d", depths), ("h", heights))
            for cap in values
        ]
    for name, base, attempts, seed, depth, interface, extras in cases:
        assert name not in seen
        seen.add(name)
        fixture = HERE / "fixtures" / (base + ".json")
        job = read(fixture if fixture.is_file() else ROOT / "examples" / (base + ".json"))
        # Placement is the independent variable of each paired run.
        job.pop("placement", None)
        limits = job.setdefault("constraints", {})
        for key, value in [("max_depth", depth), ("max_interface_width", interface)]:
            limits.pop(key, None)
            if value is not None:
                limits[key] = value
        limits.update(extras.pop("constraints", {}))
        job.update(extras, attempts=attempts, seed=seed, keep=1, seconds=600)
        job["period"] = period(job)
        assert job["seconds"] % job["period"] == 0
        job["warmup"] = max(600, job.get("warmup", 0))
        assert not {"floor", "design", "allocation", "effort"} & set(job)
        yield name, base, job


def process(cmd, log):
    start = time.perf_counter()
    with log.open("wb") as stream:
        result = subprocess.run(
            cmd, cwd=ROOT, stdout=stream, stderr=subprocess.STDOUT, check=False
        )
    elapsed = round((time.perf_counter() - start) * 1000)
    return result.returncode, elapsed


def geometry(layout):
    m = layout["metrics"]
    board = layout["layout"]
    pins = layout["ports"]
    occupied = sum(
        w * h
        for x, y, w, h, d, name, *_ in board["entities"]
        if name.endswith(("transport-belt", "underground-belt", "splitter"))
        or name in {"pipe", "pipe-to-ground", "overflow-valve", "pump"}
    )
    row = {k: m[k] for k in METRICS}
    for field in ("machine_tiles", "machine_occupancy"):
        if field in m:
            row[field] = m[field]
    row.update(
        non_transport_tiles=m["used"] - occupied,
        edges=all(
            p["x"] == (0.5 if p["role"] == "input" else board["width"] - 0.5)
            for p in pins
        ),
        blueprint=hashlib.sha256(layout["blueprint"].encode()).hexdigest(),
        trial=layout["search"]["trial"],
    )
    return row


def adaptive_stats(samples):
    # A trial can produce both a shelf alternative and a joint solution.
    # Count trial coverage once and preserve the per-solver evidence.
    attempts = [s["joint"] for s in samples if "joint" in s]

    def routed(attempt):
        return any(
            "area" in trial
            for trial in [
                attempt, attempt.get("native", {}), attempt.get("fixed_taps", {}),
                attempt.get("relaxed", {}),
            ]
        )

    relax = [s["relaxed"]["relax"] for s in attempts if "relax" in s.get("relaxed", {})]
    return dict(
        alternatives=len(samples),
        feasible_alternatives=sum(
            "area" in s or routed(s.get("joint", {})) for s in samples
        ),
        rescued=sum(
            (s.get("standard") is False and "area" in s)
            or (s.get("joint", {}).get("baseline") is False and s["joint"].get("improved") is True)
            for s in samples
        ),
        joint_attempts=len(attempts),
        joint_routed=sum(map(routed, attempts)),
        relax_sampled=sum(s["sampled"] for s in relax),
        relax_contributed=sum(s["contributed"] for s in relax),
        relax_lowered=sum(s["lowered"] for s in relax),
        joint_improved=sum(s.get("improved") is True for s in attempts),
    )


def generate(args, spec):
    name, base, job = spec
    job = dict(job)
    row = {
        "case": name,
        "family": base,
        "job": digest(job),
        "attempts": job["attempts"],
    }
    row["binary"] = args.binary
    row["threads"] = args.threads
    if args.adaptive:
        job["placement"] = "adaptive"
    if args.multiplier != 1:
        job["attempts"] *= args.multiplier
        row["attempts"] = job["attempts"]
    dest = args.run / name
    dest.mkdir(parents=True, exist_ok=False)
    save(dest / "input.json", job)
    cmd = [
        args.exe,
        "generate",
        dest / "input.json",
        "--threads",
        str(args.threads),
        "--progress",
        "-o",
        dest,
    ]
    if args.solver_worker:
        worker = args.solver_worker.resolve(strict=True)
        row["solver_worker"] = worker.name
        row["worker_sha256"] = hashlib.sha256(worker.read_bytes()).hexdigest()
        cmd.extend(("--solver-worker", worker))
    log = dest / "search.log"
    code, row["ms"] = process(cmd, log)
    progress = []
    for line in log.read_text(encoding="utf-8").splitlines():
        if line.startswith('{"step":'):
            progress.append(json.loads(line))
    if progress:
        end = progress[-1]
        row.update({k: end[k] for k in ("solved", "unique", "refining")})
        row["first"] = next((p["step"] for p in progress if p["solved"]), None)
        row["failures"] = end["failures"]
        trials = [p["adaptive"] for p in progress if "adaptive" in p]
        if trials:
            row.update(adaptive_stats(trials))
            workers = [t["joint"]["worker"] for t in trials if t.get("joint", {}).get("worker")]
            if workers:
                row["backend"] = workers[0]["name"]
                for field in ("sampled", "contributed", "invalid", "lowered"):
                    row[f"worker_{field}"] = sum(w[field] for w in workers)
                row["worker_errors"] = [w["error"] for w in workers if w.get("error")]
    row["exit"] = code
    if not code:
        assert len(progress) == job["attempts"]
        layout = read(dest / "layout.json")
        row.update(geometry(layout))
        if args.suite == "constraints":
            for key in ("open_area", "belt_backtrack"):
                row[key] = layout["metrics"][key]
    else:
        row["error"] = log.read_text(encoding="utf-8").splitlines()[-1][:220]
        if code not in (1, 2) or "panicked" in log.read_text(encoding="utf-8"):
            raise RuntimeError(f"solver failed: {name} ({code})")
    save(dest / "score.json", row)
    print(
        name,
        row["ms"],
        row.get("depth"),
        row.get("interface_width"),
        row.get("routing_tiles"),
        row.get("solved"),
        flush=True,
    )
    return row


@contextmanager
def measurement_lock(folder):
    """A shared result and its native game directory have one writer."""
    folder.mkdir(parents=True, exist_ok=True)
    with (folder / "measurement.lock").open("a+b") as lock:
        if os.name == "nt":
            import msvcrt

            lock.seek(0)
            while True:
                try:
                    msvcrt.locking(lock.fileno(), msvcrt.LK_NBLCK, 1)
                    break
                except PermissionError:
                    time.sleep(0.2)
        else:
            import fcntl

            fcntl.flock(lock.fileno(), fcntl.LOCK_EX)
        yield


def validate(args, row):
    dest = args.run / row["case"]
    if row["exit"]:
        return
    job = read(dest / "input.json")
    layout = read(dest / "layout.json")
    timing = {k: job[k] for k in ("warmup", "seconds", "period")}
    key = digest(
        [args.binary, timing, {k: v for k, v in layout.items() if k != "search"}]
    )
    folder = args.cache / key
    file = folder / "measurement.json"
    with measurement_lock(folder):
        if not file.exists():
            cmd = [
                args.exe,
                "validate",
                dest / "layout.json",
                "--native",
                "--job",
                "ab_" + key[:16],
                "-o",
                folder,
            ]
            for k, v in timing.items():
                cmd.extend(["--" + k, str(v)])
            process(cmd, folder / "validation.log")
        if not file.exists():
            raise RuntimeError(f"no measurement for {row['case']}, see {folder}")
        d = read(file)
    assert all(d[k] == v for k, v in timing.items())
    assert read(folder / "layout.json")["blueprint"] == layout["blueprint"]
    check = delivery(d, row["blueprint"])
    check["key"] = key
    print(
        row["case"],
        check["passed"],
        check["errors"],
        [o["debt"] for o in check["outputs"]],
        flush=True,
    )
    save(dest / "delivery.json", check)


def delivery(d, blueprint):
    [c] = d["cases"]
    if c["blueprint_sha256"] != blueprint:
        raise ValueError("measurement belongs to a different blueprint")
    outputs = [
        {
            "item": o["name"],
            "target": o["target"],
            "withdrawn": o["delivery"]["withdrawn"],
            "debt": o["delivery"]["end_debt"],
            "peak_debt": o["demand"]["max_debt"],
            "late_ticks": o["demand"]["late_ticks"],
            "stock_change": o["delivery"]["stock_change"],
            "passed": o["passed"],
        }
        for o in c["outputs"]
    ]
    return {
        "version": d["version"]["base"],
        "passed": d["passed"],
        "window_filled": all(row["debt"] <= 1e-6 for row in outputs),
        "blueprint": blueprint,
        "control": d["control_sha256"],
        "errors": c["errors"],
        "outputs": outputs,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["generate", "validate", "report"])
    parser.add_argument(
        "suite",
        choices=["development", "holdout", "controls", "single", "transfer", "bounds", "constraints"],
    )
    parser.add_argument("run", type=Path)
    parser.add_argument("--exe", type=Path)
    parser.add_argument("--solver-worker", type=Path, help="Trusted native placement worker")
    parser.add_argument("--workers", type=int, default=1)
    parser.add_argument("--threads", type=int, default=1)
    parser.add_argument("--cases", nargs="+")
    parser.add_argument("--cache", type=Path, default=ROOT / "output" / "measurements")
    parser.add_argument("--adaptive", action="store_true")
    parser.add_argument("--multiplier", type=int, default=1)
    args = parser.parse_args()
    if min(args.threads, args.workers, args.multiplier) < 1:
        parser.error("threads, workers and multiplier must be positive")
    args.run = args.run.resolve()
    args.cache = args.cache.resolve()
    if args.action != "report":
        if not args.exe:
            parser.error("--exe is required for generation and validation")
        args.exe = args.exe.resolve()
        args.binary = hashlib.sha256(args.exe.read_bytes()).hexdigest()
    specs = [s for s in jobs(args.suite) if not args.cases or s[0] in args.cases]
    assert specs and (not args.cases or len(specs) == len(args.cases))
    if args.action == "generate":
        args.run.mkdir(parents=True, exist_ok=True)
        with concurrent.futures.ThreadPoolExecutor(args.workers) as pool:
            list(pool.map(lambda s: generate(args, s), specs))
    rows = []
    for name, _, job in specs:
        path = args.run / name
        row = read(path / "score.json")
        assert row["job"] == digest(job)
        actual = read(path / "input.json")
        actual.pop("placement", None)
        assert actual.pop("attempts") == row["attempts"]
        job.pop("attempts")
        assert actual == job and list(actual.get("per_min", {})) == list(
            job.get("per_min", {})
        )
        if not row["exit"]:
            measured = geometry(read(path / "layout.json"))
            assert measured["blueprint"] == row["blueprint"]
            row.update(measured)
        if args.action == "validate":
            validate(args, row)
        if (path / "delivery.json").exists():
            row["delivery"] = read(path / "delivery.json")
            if row["delivery"].get("blueprint") != row["blueprint"]:
                raise ValueError(
                    f"run validate again to bind the measurement to {name}"
                )
        rows.append(row)
    if not args.cases:
        save(args.run / "summary.json", rows)


if __name__ == "__main__":
    main()
