"""Summarize measured case pairs, optionally with an offline blueprint viewer."""

import argparse
import base64
import csv
import gzip
import hashlib
import json
from pathlib import Path
from statistics import median

from bench import HERE, METRICS, ROOT, adaptive_stats, digest, geometry, jobs, read


def status(score):
    if score["exit"]:
        return "unsolved"
    if not score["edges"]:
        return "interface"
    if "delivery" not in score:
        return "unmeasured"
    check = score["delivery"]
    if check["errors"]:
        return "invalid"
    if not check["passed"] or not all(o["passed"] for o in check["outputs"]):
        return "shortfall"
    return "passed"


def window_filled(score):
    if score["status"] not in ("shortfall", "passed"):
        return False
    outputs = score["delivery"]["outputs"]
    return bool(outputs) and all(o["debt"] <= 1e-6 for o in outputs)


def load(folder, name, job, limit=1):
    path = folder / name
    score = read(path / "score.json")
    assert score["job"] == digest(job)
    actual = read(path / "input.json")
    public = dict(actual)
    public.pop("placement", None)
    assert public == job and list(actual.get("per_min", {})) == list(
        job.get("per_min", {})
    )
    if not score["exit"]:
        layout = read(path / "layout.json")
        measured = geometry(layout)
        for k in ("non_transport_tiles", "machine_tiles", "machine_occupancy"):
            if k in measured:
                score.setdefault(k, measured[k])
        assert measured.items() <= score.items()
        if (path / "delivery.json").is_file():
            score["delivery"] = read(path / "delivery.json")
            assert score["blueprint"] == score["delivery"]["blueprint"]
        log = (path / "search.log").read_text(encoding="utf-8").splitlines()
        samples = [
            json.loads(line)["adaptive"]
            for line in log
            if line.startswith('{"step":') and '"adaptive":' in line
        ]
        if samples:
            score.update(adaptive_stats(samples))
    else:
        layout = None
    score["status"] = status(score)
    score["input"] = actual
    if limit > 1 and layout:
        score["head_status"] = score["status"]
        score["head_blueprint"] = score["blueprint"]
        score["head_window_filled"] = window_filled(score)
        if score["status"] == "passed":
            score["rank"] = 1
        else:
            from ranked import inspect

            evidence = inspect(path / "ranked", score, actual, score["delivery"], limit)
            if evidence[-1]["passed"]:
                layout = read(path / "ranked" / "layout.json")
                score.update(geometry(layout))
                score["delivery"] = evidence[-1]
                score["rank"] = len(evidence)
                score["status"] = status(score)
    return score, layout


def flatten(score):
    fields = [
        "case",
        "family",
        "attempts",
        "status",
        "first",
        "solved",
        "unique",
        "alternatives",
        "feasible_alternatives",
        "rescued",
        "joint_attempts",
        "joint_routed",
        "joint_improved",
        "relax_sampled",
        "relax_contributed",
        "relax_lowered",
        "backend",
        "worker_sampled",
        "worker_contributed",
        "worker_lowered",
        "worker_invalid",
        *METRICS,
        "machine_tiles",
        "machine_occupancy",
        "non_transport_tiles",
        "trial",
        "blueprint",
        "job",
    ]
    row = {k: score.get(k) for k in fields}
    if "limit" in score:
        for key in (
            "limit",
            "rank",
            "head_status",
            "head_blueprint",
            "head_window_filled",
        ):
            row[key] = score.get(key)
    limits = score["input"]["constraints"]
    row.update(
        seed=score["input"]["seed"],
        warmup=score["input"]["warmup"],
        period=score["input"]["period"],
        depth_cap=limits.get("max_depth"),
        interface_cap=limits.get("max_interface_width"),
    )
    check = score.get("delivery", {})
    row["withdrawn"] = "|".join(
        f"{o['item']}={o['withdrawn']:g}" for o in check.get("outputs", [])
    )
    row["debt"] = "|".join(
        f"{o['item']}={o['debt']:g}" for o in check.get("outputs", [])
    )
    row["errors"] = "|".join(check.get("errors", []))
    if "limit" in score:
        row["window_filled"] = window_filled(score) if check else None
        row["peak_debt"] = "|".join(
            f"{o['item']}={o['peak_debt']:g}" for o in check.get("outputs", [])
        )
        row["control"] = check.get("control")
        row["game"] = check.get("version")
    return row


def describe(pairs):
    for arm in ("base", "candidate"):
        rows = [p[arm] for p in pairs]
        passed = [s for s in rows if s["status"] == "passed"]
        print(
            arm,
            "generated",
            sum(not s["exit"] for s in rows),
            "passed",
            len(passed),
            "of",
            len(rows),
            "unique passed",
            len({s["blueprint"] for s in passed}),
            "first window filled",
            sum(s.get("head_window_filled", window_filled(s)) for s in rows),
            "first period checks passed",
            sum(s.get("head_status", s["status"]) == "passed" for s in rows),
        )
    shared = [
        (p["base"], p["candidate"])
        for p in pairs
        if p["base"]["status"] == p["candidate"]["status"] == "passed"
    ]
    print(
        "paired delivery",
        len(shared),
        "changed",
        sum(a["blueprint"] != b["blueprint"] for a, b in shared),
    )
    occupancy = [
        100 * (b["machine_occupancy"] - a["machine_occupancy"])
        for a, b in shared
        if "machine_occupancy" in a and "machine_occupancy" in b
    ]
    if occupancy:
        print("machine occupancy median pp", round(median(occupancy), 2), "pairs", len(occupancy))
    for metric in ("area", "routing_tiles", "belt_tiles", "pipe_tiles"):
        delta = [b[metric] - a[metric] for a, b in shared]
        relative = [100 * (b[metric] / a[metric] - 1) for a, b in shared if a[metric]]
        print(
            metric,
            "lower/equal/higher",
            sum(x < 0 for x in delta),
            delta.count(0),
            sum(x > 0 for x in delta),
            "median %",
            round(median(relative), 2) if relative else "-",
        )
    for p in pairs:
        if p["candidate"]["status"] != p["base"]["status"]:
            print(p["case"], p["base"]["status"], "->", p["candidate"]["status"])


def url(source):
    return "data:text/javascript;base64," + base64.b64encode(source.encode()).decode()


def offline(out, pairs, boards, titles=None):
    preview = (ROOT / "web/preview.js").read_text(encoding="utf-8")
    for module in ("materials", "tracks"):
        body = (ROOT / "web" / (module + ".js")).read_text(encoding="utf-8")
        preview = preview.replace(f"./{module}.js", url(body))
    source = (HERE / "viewer.html").read_text(encoding="utf-8")
    source = source.replace("@@PREVIEW@@", url(preview))
    payload = {
        "pairs": pairs,
        "boards": boards,
        "titles": titles,
        "labels": read(ROOT / "resources/labels.json"),
    }
    raw = json.dumps(payload, ensure_ascii=False, separators=(",", ":")).encode()
    packed = base64.b64encode(gzip.compress(raw, mtime=0)).decode()
    out.write_text(source.replace("@@PAYLOAD@@", packed), encoding="utf-8")


def include(boards, score, doc):
    bp = doc["blueprint"]
    assert hashlib.sha256(bp.encode()).hexdigest() == score["blueprint"]
    boards[score["blueprint"]] = {
        k: doc[k]
        for k in ("blueprint", "layout", "ports", "processes", "outputs_s", "inputs_s")
    }


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument(
        "--pair",
        nargs=3,
        action="append",
        required=True,
        metavar=("SUITE", "BASE", "CANDIDATE"),
    )
    p.add_argument("--csv", type=Path)
    p.add_argument("--html", type=Path)
    p.add_argument("--titles", nargs=2, metavar=("BASE", "CANDIDATE"))
    p.add_argument("--limit", type=int, default=1)
    args = p.parse_args()
    if args.limit < 1:
        p.error("limit must be positive")
    boards, rows, all_pairs = {}, [], []
    for suite, base, variant in args.pair:
        cases = []
        for name, family, job in jobs(suite):
            item = {"suite": suite, "case": name, "family": family}
            for arm, folder in (("base", base), ("candidate", variant)):
                score, doc = load(Path(folder), name, job, args.limit)
                if args.limit > 1:
                    score["limit"] = args.limit
                item[arm] = score
                rows.append(dict(suite=suite, arm=arm, **flatten(score)))
                if args.html and doc:
                    include(boards, score, doc)
                    if (score.get("rank") or 1) > 1:
                        head, original = load(Path(folder), name, job)
                        assert head["blueprint"] == score["head_blueprint"]
                        include(boards, head, original)
                        score["head"] = head
            cases.append(item)
        print(suite)
        describe(cases)
        all_pairs.extend(cases)
    if args.csv:
        with args.csv.open("w", encoding="utf-8", newline="") as out:
            writer = csv.DictWriter(out, list(rows[0]), lineterminator="\n")
            writer.writeheader()
            writer.writerows(rows)
    if args.html:
        offline(args.html, all_pairs, boards, args.titles)


if __name__ == "__main__":
    main()
