"""Ablate contact choices on an existing production problem. Diagnostic only."""

import argparse
import hashlib
import json
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import run
from measure import metrics, read


def edges(layout):
    used = set(layout["inputs_s"])
    supplied = {
        k
        for op in layout["processes"]
        if len(op["outputs"]) == 1
        for k in op["outputs"]
    }
    items = set()
    for row in layout["layout"]["entities"]:
        if row[5].endswith(("belt", "inserter")):
            items.update(row[10])
    for op in layout["processes"]:
        if len(op["outputs"]) == 1:
            out = next(iter(op["outputs"]))
            if out not in items:
                continue
            for k in op["inputs"]:
                if k in supplied and k not in used and k in items:
                    yield (out, k)


def inputs(folder, trials=None, cases=None):
    layout = read(folder / "layout.json")
    base = read(folder / "input.json")
    for i, (out, k) in enumerate(edges(layout)):
        if cases and not any(q in out or q in k for q in cases):
            continue
        spec = dict(base)
        if trials is None:
            spec.update(layout["search"]["replay"])
        else:
            spec["attempts"] = trials
        params = spec.setdefault("design", {}).copy()
        params["shared"] = True
        params["choices"] = params.get("choices", []) + [[out, "contact", k]]
        spec["design"] = params
        yield f"{folder.name}-{i}", f"{out}<-{k}", spec


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("folders", type=Path, nargs="+")
    p.add_argument("--exe", type=Path, required=True)
    p.add_argument("--run", type=Path, required=True)
    p.add_argument("--attempts", type=int)
    p.add_argument("--workers", type=int, default=4)
    p.add_argument("--cases", nargs="+")
    args = p.parse_args()
    args.exe = args.exe.resolve()
    args.binary = hashlib.sha256(args.exe.read_bytes()).hexdigest()
    args.threads = 1
    args.run = args.run.resolve()
    args.adaptive = False
    args.multiplier = 1
    cases = [
        c for folder in args.folders for c in inputs(folder, args.attempts, args.cases)
    ]
    assert len(cases) == len({c[0] for c in cases})

    def generate(job):
        f = args.run / job[0]
        row = (
            read(f / "score.json")
            if (f / "score.json").exists()
            else run.bench.generate(args, job)
        )
        if row["job"] != run.bench.digest(job[2]) or row["binary"] != args.binary:
            raise ValueError(job[0])
        if row["exit"]:
            return (job[0], row["family"], row.get("error", "")[:100])
        m = metrics(read(f / "layout.json"))
        return (
            job[0],
            row["family"],
            *(
                m[k]
                for k in [
                    "compact",
                    "area",
                    "belt_tiles",
                    "pipe_tiles",
                    "arms",
                    "direct",
                    "machines",
                    "splitters",
                ]
            ),
        )

    with ThreadPoolExecutor(args.workers) as pool:
        rows = list(pool.map(generate, cases))
    for r in rows:
        print(*r)
    (args.run / "summary.json").write_text(
        json.dumps(rows, ensure_ascii=False, indent=2), encoding="utf-8"
    )


if __name__ == "__main__":
    main()
