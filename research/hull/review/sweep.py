"""Build a stand-alone viewer for a one-dimensional layout constraint sweep."""

import argparse
import base64
import hashlib
import json
from pathlib import Path

from build import HERE, ROOT, WEB, load, module

AXES = {"d": "max_depth", "w": "max_interface_width"}


def measurements(path, output, task):
    if not path.is_file():
        return None
    reports = load(path)
    delays = []
    for mode in ("game", "startup"):
        folder = reports.get(mode, {}).get("path")
        if not folder:
            return None
        folder = Path(folder)
        layout = load(folder / "layout.json")
        report = load(folder / "measurement.json")
        case, = report["cases"]
        measured = hashlib.sha256(layout["blueprint"].encode("ascii")).hexdigest()
        if case["blueprint_sha256"] != measured or report["levels"] != output["levels"]:
            raise ValueError(f"Wrong measurement at {folder}")
        if mode == "game":
            matches = layout["blueprint"] == output["blueprint"]
        else:
            built = output["construction_blueprint"]
            matches = layout["construction_sha256"] == hashlib.sha256(built.encode("ascii")).hexdigest()
        if not matches or any(report[k] != task[k] for k in ("warmup", "seconds", "period") if k in task):
            raise ValueError(f"Wrong production settings at {folder}")
        if not report["passed"] or case.get("errors") or any(
                o["delivery"]["end_debt"] for o in case["outputs"]):
            return "failed"
        delays.append(sum(o["demand"]["late_ticks"] for o in case["outputs"]))
    return "delay" if any(delays) else "passed"


def preview(output, status=None):
    solution = {k: output[k] for k in ("ports", "processes", "layout")}
    solution["metrics"] = {k: v for k, v in output["metrics"].items()
                           if isinstance(v, (int, float))}
    solution["verified"] = status
    solution["construction"] = output.get("construction_blueprint")
    return solution


def scan(path, direct=False):
    result = load(path)
    axis = next(a for a, key in AXES.items() if key == result["axis"])
    samples = {a: [] for a in AXES}
    solutions = {}
    sources = {}
    keys = []
    for entry in result["entries"]:
        output = entry["layout"]
        code = hashlib.sha256(output["blueprint"].encode("ascii")).hexdigest()
        keys.append(code)
        probe = entry["probe"]
        check = path.parent / "checks" / code / "checks.json"
        solutions[code] = preview(output, measurements(check, output, result["job"]))
        sources[code] = [axis, probe, output["search"]["attempts"]]
        if not direct:
            samples[axis].append([probe, code])
    report = dict(task=result["job"], solutions=solutions, samples=samples,
                  labels=load(ROOT / "resources/labels.json"))
    if direct:
        skipped = []
        for row in result["choices"]:
            if row["choice"] is None:
                skipped.append(row["limit"])
                continue
            samples[axis].append([row["limit"], keys[row["choice"]]])
        if not samples[axis]:
            raise ValueError("No requested limit has a feasible layout")
        report["frontier"] = dict(sources=sources, pool=keys, probes=len(result["probes"]),
                                  candidates=result["candidates"], unavailable=skipped)
    return report


def collect(directory, partial=False):
    task = None
    solutions = {}
    samples = {axis: [] for axis in AXES}
    for path in sorted(directory.glob("*/layout.json")):
        axis = path.parent.name[0]
        if axis not in AXES:
            continue
        cfg = load(path.parent / "job.json")
        cap = cfg["constraints"].pop(AXES[axis])
        if task is None:
            task = cfg
        if task != cfg and (not partial or production(task) != production(cfg) or
                            task.get("attempts") != cfg.get("attempts")):
            raise ValueError(f"Different production or search settings at {path}")
        output = load(path)
        code = hashlib.sha256(output["blueprint"].encode("ascii")).hexdigest()
        samples[axis].append([cap, code])
        status = measurements(path.parent / "checks.json", output, cfg)
        if code in solutions and status:
            solutions[code]["verified"] = status
        if code in solutions:
            continue
        solutions[code] = preview(output, status)
    if not any(samples.values()) or not partial and not all(samples.values()):
        raise ValueError("Expected depth and interface bounds")
    for values in samples.values():
        values.sort()
        if len(values) != len({cap for cap, _ in values}):
            raise ValueError("Expected one result per bound")
    return dict(task=task, solutions=solutions, samples=samples, labels=load(ROOT / "resources/labels.json"))


def production(task):
    return {k: v for k, v in task.items()
            if k not in {"attempts", "seed", "objective", "optimize", "placement"}}


def frontier(report, batches):
    """Select the shortest opposite span under each bound from one pool."""
    solutions = report["solutions"]
    sources = {}
    for data in [report, *batches]:
        if production(data["task"]) != production(report["task"]):
            raise ValueError("Cannot share layouts across production tasks")
        for side, cases in data["samples"].items():
            for cap, key in cases:
                candidate = data["solutions"][key]
                prior = solutions.setdefault(key, candidate)
                if candidate.get("verified"):
                    prior["verified"] = candidate["verified"]
                sources.setdefault(key, [side, cap, data["task"].get("attempts")])

    pool = []
    for key, solution in solutions.items():
        m = solution["metrics"]
        if solution.get("verified") == "failed":
            continue
        if m.get("connected_supply", 1) < 1 - 1e-7 or m.get("lane_collisions", 0) or m.get("foreign_contacts", 0):
            continue
        if report["task"]["constraints"].get("minimum_input_belts") and m["input_belts"] > m["input_belt_minimum"]:
            continue
        pool.append(key)
    if not pool:
        raise ValueError("No layouts satisfy production and inlet constraints")
    report["frontier"] = {"pool": pool, "sources": sources}
    report["reference"] = {a: dict(rows) for a, rows in report["samples"].items()}
    previous = report["samples"]
    report["samples"] = {}
    for axis, (bound, other) in {"d": ("depth", "interface_width"), "w": ("interface_width", "depth")}.items():
        caps = [v for data in batches for v, _ in data["samples"][axis]]
        caps.extend(v for v, _ in previous[axis])
        rows = []
        if not caps:
            report["samples"][axis] = []
            continue
        for limit in range(min(caps), max(caps) + 1):
            def rank(key):
                m = solutions[key]["metrics"]
                return (max(0, m[bound] - limit), m[other], m[bound],
                        -m["pattern_score"], m["routing_tiles"], key)
            rows.append([limit, min(pool, key=rank)])
        report["samples"][axis] = rows


def render(directory, output, baseline=None, portfolio=None):
    if directory.is_file() and (baseline or portfolio):
        raise ValueError("A native sweep already contains the solver's choices")
    report = scan(directory, direct=True) if directory.is_file() else collect(directory)
    if portfolio:
        if baseline:
            raise ValueError("The original per-limit results are already the reference")
        frontier(report, [scan(p) if p.is_file() else collect(p, partial=True) for p in portfolio])
    elif baseline:
        reference = collect(baseline)
        def settings(task):
            return {k: v for k, v in task.items() if k != "attempts"}

        if settings(reference["task"]) != settings(report["task"]):
            raise ValueError("Reference uses another task")
        report["reference_attempts"] = reference["task"].get("attempts")
        report["reference"] = {a: dict(rows) for a, rows in reference["samples"].items()}
        for a, rows in report["samples"].items():
            for cap, _ in rows:
                previous = report["reference"][a].get(cap)
                if previous:
                    report["solutions"].setdefault(previous, reference["solutions"][previous])
    data = json.dumps(report, ensure_ascii=False, separators=(",", ":"))
    html = (HERE / "sweep.html").read_text(encoding="utf8")
    html = html.replace("__ICON__", base64.b64encode((WEB / "favicon.svg").read_bytes()).decode())
    html = html.replace("__PREVIEW__", module("preview.js"))
    html = html.replace("__DATA__", data.replace("<", r"\u003c"))
    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_text(html, encoding="utf8")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--baseline", type=Path)
    parser.add_argument("--portfolio", type=Path, nargs="+")
    args = parser.parse_args()
    render(args.directory, args.output, args.baseline, args.portfolio)
