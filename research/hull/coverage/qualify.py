"""Run ranked plans through both fixture and physical-interface acceptance."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import sys

from commission import commission
from progression import read


def store(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")


def digest(exchange):
    return hashlib.sha256(exchange.encode("ascii")).hexdigest()


def portfolio(tool, job, count, threads):
    request = dict(job=job, count=count, threads=threads, include_layouts=True)
    run = subprocess.run([tool, "--portfolio"], check=True, capture_output=True,
                         input=json.dumps(request) + "\n", encoding="utf-8")
    plans = json.loads(run.stdout)
    if "error" in plans:
        raise ValueError(plans["error"])
    if any("layout" not in row for row in plans["ranked"]):
        raise ValueError("The floor model must support include_layouts")
    return plans


def delivered(report, layout):
    case, = report["cases"]
    if case["blueprint_sha256"] != digest(layout["blueprint"]) or case["errors"]:
        raise ValueError("The measurement does not describe a valid import of the candidate")
    return report["passed"] and case["passed"] and all(
        o["delivery"]["passed"] and not o["demand"]["late_ticks"] and not o["delivery"]["end_debt"]
        for o in case["outputs"])


def measure(tool, layout, dest, settings):
    store(dest / "layout.json", layout)
    name = "qualify-" + digest(layout["blueprint"])[:18]
    command = [tool, "validate", dest, "--native", "--job", name, "-o", dest]
    for key in ("seconds", "period", "warmup", "copies"):
        if key in settings:
            command.extend(["--" + key, str(settings[key])])
    if settings.get("stall"):
        command.extend(["--stall", *map(str, settings["stall"])])
    status = subprocess.run(command, stdout=subprocess.DEVNULL).returncode
    if status not in (0, 2):
        raise RuntimeError(f"Validation failed for {dest}")
    audit = subprocess.run([tool, "audit", dest], stdout=subprocess.DEVNULL).returncode
    if audit != status:
        raise ValueError(f"Audit disagrees with the game result in {dest}")
    return delivered(read(dest / "measurement.json"), layout)


def qualify(job, plans, tool, dest, soak):
    seen = set()
    result = dict(verified=False, selected=None, rounds=plans["rounds"],
                  available=plans["available"], attempts=[])
    for index, row in enumerate(plans["ranked"]):
        layout = row["layout"]
        sha = digest(layout["blueprint"])
        if sha in seen:
            continue
        seen.add(sha)
        base = dest / str(index)
        path = base / "generation"
        store(path / "job.json", job)
        store(path / "layout.json", layout)
        if layout["search"].get("replay"):
            store(path / "replay.json", {**job, **layout["search"]["replay"]})
        record = dict(rank=index + 1, trial=row["trial"], blueprint_sha256=sha)
        result["attempts"].append(record)
        if not layout.get("construction_blueprint"):
            record["reason"] = "no_construction"
        else:
            adapted = commission(layout)
            record["construction_sha256"] = adapted["construction_sha256"]
            tests = [("game", layout, job), ("startup", adapted, job)]
            if soak:
                warmup, seconds, start, end = soak
                tests.append(("commission", adapted, dict(job, warmup=warmup, seconds=seconds, stall=[start, end])))
            for key, blueprint, settings in tests:
                record[key] = measure(tool, blueprint, base / key, settings)
                if not record[key]:
                    break
            else:
                result.update(verified=True, selected=len(result["attempts"]) - 1)
                (path / "construction.txt").write_text(layout["construction_blueprint"] + "\n", encoding="ascii")
        store(dest / "qualification.json", result)
        print(json.dumps(record), flush=True)
        if result["verified"]:
            break
    store(dest / "qualification.json", result)
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("input", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--generator", default="factorithm")
    parser.add_argument("--floor-model", default="floor-model")
    parser.add_argument("--count", type=int, default=8)
    parser.add_argument("--threads", type=int, default=1)
    parser.add_argument("--soak", nargs=4, type=int, metavar=("WARMUP", "SECONDS", "STOP", "RESUME"))
    args = parser.parse_args()
    if args.output.exists() and any(args.output.iterdir()):
        parser.error("Use an empty output directory to keep runs separate")
    job = read(args.input)
    plans = portfolio(args.floor_model, job, args.count, args.threads)
    result = qualify(job, plans, args.generator, args.output, args.soak)
    return 0 if result["verified"] else 2


if __name__ == "__main__":
    sys.exit(main())
