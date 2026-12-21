"""Quote combinations of physical strip geometry and inlet orientation."""

import argparse
import hashlib
import itertools
import json
import subprocess
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from measure import read


def save(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(
        json.dumps(value, indent=2, ensure_ascii=False) + "\n", encoding="utf-8"
    )


def quote(child, job):
    child.stdin.write(json.dumps(job).encode() + b"\n")
    child.stdin.flush()
    line = child.stdout.readline()
    if not line:
        raise RuntimeError("floor-model exited before returning a quote")
    return json.loads(line)


def expand(spec, axes):
    for values in itertools.product(*axes.values()):
        job = {**spec, **{k: dict(spec[k]) for k in ("floor", "design", "allocation")}}
        for key, value in zip(axes, values, strict=True):
            group, name = key.split(".", 1)
            job[group][name] = value
        yield job


def scan(args):
    source = read(args.input)
    model = args.model.resolve()
    grid = read(args.grid)
    spec = source
    if "variant" not in spec.get("floor", {}):
        with subprocess.Popen(
            [model, "--quote"], stdin=subprocess.PIPE, stdout=subprocess.PIPE
        ) as child:
            opening = quote(child, source)
        if "replay" not in opening:
            raise ValueError(opening.get("error", "a shared placement is required"))
        spec = {**source, **opening["replay"]}
    jobs = list(expand(spec, grid))
    root = args.output
    metadata = {
        "input": source,
        "grid": grid,
        "model_sha256": hashlib.sha256(model.read_bytes()).hexdigest(),
        "jobs": len(jobs),
    }
    if (root / "setup.json").exists() and read(root / "setup.json") != metadata:
        raise ValueError("configuration differs from the stored scan")
    save(root / "setup.json", metadata)
    best = []

    def worker(index):
        with subprocess.Popen(
            [model, "--quote"], stdin=subprocess.PIPE, stdout=subprocess.PIPE
        ) as child:
            rows = []
            for i in range(index, len(jobs), args.workers):
                tag = f"g{i:05d}"
                path = root / tag
                if (path / "quote.json").exists():
                    value = read(path / "quote.json")
                else:
                    value = quote(child, jobs[i])
                    save(path / "input.json", jobs[i])
                    save(path / "quote.json", value)
                if value.get("coverage", 0) >= 1 - 1e-7 and value["blocked"] == 0:
                    rows.append((value["length"], tag))
                    print(
                        tag,
                        value["length"],
                        value["internal"],
                        value["wire"],
                        value["size"],
                        round(value["coverage"], 4),
                        flush=True,
                    )
            return rows

    with ThreadPoolExecutor(args.workers) as pool:
        for rows in pool.map(worker, range(args.workers)):
            best.extend(rows)
    best.sort()
    save(root / "ranking.json", best)
    print(len(best), "/", len(jobs), best[:12])


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--model", required=True, type=Path)
    p.add_argument("--input", required=True, type=Path)
    p.add_argument("--grid", required=True, type=Path)
    p.add_argument("--output", required=True, type=Path)
    p.add_argument("--workers", type=int, default=5)
    scan(p.parse_args())
