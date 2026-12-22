"""Reproduce public plate-fed jobs and measure each generated floor."""

import argparse
import csv
import hashlib
import json
import math
import subprocess
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from walk import metrics

DEFAULT = Path(__file__).with_name("plates.json")
FIELDS = (
    "depth",
    "height",
    "area",
    "open_area",
    "largest_void",
    "belt_tiles",
    "pipe_tiles",
    "underground_pairs",
    "belt_turns",
    "input_belts",
    "splitters",
    "direct",
    "machines",
)


def job(path, seed, attempts, area_only=False, seconds=None):
    request = json.loads(path.read_bytes())
    for k in ("floor", "allocation", "design"):
        if request.get(k):
            raise ValueError(f"{path} contains resolved solver settings in {k}")
        request.pop(k, None)
    request.setdefault(
        "optimize",
        [{"underground": 0.25}, {"belts": 0.06}, "open_area", "belt_backtrack"],
    )
    if area_only:
        request.update(objective="area", optimize=["area"])
    if seconds is not None:
        request["seconds"] = seconds
    return dict(request, seed=seed, attempts=attempts)


def separation(model):
    blocks = model["blocks"]

    def rect(i):
        b = blocks[i]
        x, y = b["at"]
        l, t, w, h = b["core"]
        return (x + l, y + t, x + l + w, y + t + h)

    close = cost = total = 0.0
    for root, dest, _, _share in model["paths"]:
        if root is None or dest[0] in model["goals"] or dest[0] == root[0]:
            continue
        a, b, c, d = rect(root[0])
        e, f, g, h = rect(dest[0])
        gap = max(a - g, e - c, 0) + max(b - h, f - d, 0)
        weight = math.sqrt(blocks[dest[0]]["in"][dest[1]][1])
        cost += gap * weight
        total += weight
        if gap <= 5:
            close += weight
    products = {flow[0] for i in model["goals"] for flow in blocks[i]["in"]}
    lengths = [
        abs(x - u) + abs(y - v)
        for item, _, (x, y), (u, v) in model["links"]
        if item in products
    ]
    return {
        "near_pct": round(close * 100 / total, 2) if total else None,
        "mean_gap": round(cost / total, 2) if total else None,
        "longest_exit": max(lengths, default=None),
    }


def inspect(folder, model):
    layout = json.loads((folder / "layout.json").read_bytes())
    stats = {k: layout["metrics"].get(k) for k in FIELDS}
    detour, peak, count = metrics(layout)
    stats.update(
        backtrack=detour,
        worst=peak,
        runs_ge16=count,
        sha256=hashlib.sha256(layout["blueprint"].strip().encode("ascii")).hexdigest(),
    )
    if model is not None:
        replay = json.loads((folder / "replay.json").read_bytes())
        line = json.dumps(replay) + "\n"
        output = subprocess.check_output([model], input=line.encode())
        data = json.loads(output)
        if "error" in data or "mount_error" in data:
            raise RuntimeError(data.get("error", data.get("mount_error")))
        stats.update(separation(data))
    return stats


def run(args, seed):
    folder = args.out / f"s{seed}"
    folder.mkdir(parents=True, exist_ok=False)
    request = folder / "input.json"
    request.write_text(
        json.dumps(
            job(args.job, seed, args.attempts, args.area_only, args.seconds),
            indent=2,
            ensure_ascii=False,
        )
        + "\n",
        encoding="utf-8",
    )
    with (folder / "run.log").open("wb") as log:
        proc = subprocess.run(
            [
                args.exe,
                "generate",
                request,
                "--threads",
                "1",
                "--progress",
                "-o",
                folder,
            ],
            check=False,
            stdout=log,
            stderr=subprocess.STDOUT,
        )
    row = {"seed": seed, "exit": proc.returncode}
    if proc.returncode == 0:
        row.update(inspect(folder, args.model))
    return row


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", required=True, type=Path)
    parser.add_argument("--model", type=Path)
    parser.add_argument("--job", type=Path, default=DEFAULT)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--start", type=int, default=906)
    parser.add_argument("--seeds", type=int, default=36)
    parser.add_argument("--attempts", type=int, default=10)
    parser.add_argument("--workers", type=int, default=4)
    parser.add_argument(
        "--area-only", action="store_true", help="rank layouts by footprint"
    )
    parser.add_argument("--seconds", type=int, help="measurement duration in the job")
    args = parser.parse_args()
    if min(args.attempts, args.seeds, args.workers) < 1 or args.start < 0:
        parser.error("invalid job range")
    if args.seconds is not None and args.seconds <= 0:
        parser.error("measurement duration must be positive")
    args.out.mkdir(parents=True, exist_ok=False)
    manifest = {
        "binary_sha256": hashlib.sha256(args.exe.read_bytes()).hexdigest(),
        "start": args.start,
        "seeds": args.seeds,
        "attempts": args.attempts,
        "area_only": args.area_only,
        "seconds": args.seconds,
        "model_sha256": hashlib.sha256(args.model.read_bytes()).hexdigest()
        if args.model
        else None,
    }
    (args.out / "manifest.json").write_text(
        json.dumps(manifest, indent=2) + "\n", encoding="utf-8"
    )
    fields = [
        "seed",
        "exit",
        *FIELDS,
        "backtrack",
        "worst",
        "runs_ge16",
        "near_pct",
        "mean_gap",
        "longest_exit",
        "sha256",
    ]
    with (
        (args.out / "results.csv").open("w", newline="", encoding="utf-8") as out,
        ThreadPoolExecutor(args.workers) as pool,
    ):
        writer = csv.DictWriter(out, fields)
        writer.writeheader()
        for row in pool.map(
            lambda s: run(args, s), range(args.start, args.start + args.seeds)
        ):
            writer.writerow(row)
            out.flush()


if __name__ == "__main__":
    main()
