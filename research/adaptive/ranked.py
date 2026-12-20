"""Check up to K distinct layouts from exactly one public search budget."""

import argparse
import hashlib
from pathlib import Path

from bench import delivery, digest, geometry, process, read, save


def inspect(folder, score, job, first, limit):
    replay = read(folder / "job.json")
    for k in ("native", "job"):
        replay.pop(k, None)
    if digest(replay) != digest(job) or list(replay.get("per_min", {})) != list(
        job.get("per_min", {})
    ):
        raise ValueError(f"{folder} uses a different production task")
    log = read(folder / "verification.json")
    assert log["limit"] == limit and not log["repair"] and not log["sample"]
    trials = log["attempts"]
    assert 1 <= len(trials) <= limit
    assert trials[0]["trial"] == score["trial"]
    assert trials[0]["blueprint_sha256"] == score["blueprint"]
    assert len({r["blueprint_sha256"] for r in trials}) == len(trials)
    selected = log.get("selected")
    assert not log["verified"] or selected == len(trials) - 1
    evidence = []
    for i, row in enumerate(trials):
        assert row["origin"] == "search" and row["phase"] == "full"
        assert 0 <= row["trial"] < score["attempts"]
        m = row.get("measurement") or read(folder / "measurement.json")
        assert all(job[k] == m[k] for k in ("seconds", "period", "warmup"))
        d = delivery(m, row["blueprint_sha256"])
        assert d["version"] == first["version"]
        assert d["passed"] == (log["verified"] and i == selected)
        if i == 0:
            # The probe includes layout-specific power, belt and fluid hooks.
            assert d["control"] == first["control"]
            assert d["passed"] == first["passed"]
            assert len(d["outputs"]) == len(first["outputs"])
            assert all(
                old.items() <= new.items()
                for old, new in zip(first["outputs"], d["outputs"])
            )
            assert d["errors"] == first["errors"]
        evidence.append({"trial": row["trial"], **d})
    if log["verified"]:
        layout = read(folder / "layout.json")
        candidate = geometry(layout)
        assert candidate["edges"] and layout["verified"]
        assert candidate["trial"] == trials[selected]["trial"]
        assert candidate["blueprint"] == trials[selected]["blueprint_sha256"]
        for key in ("depth", "interface_width"):
            if (cap := job["constraints"].get("max_" + key)) is not None:
                assert candidate[key] <= cap
    return evidence


def evaluate(args, case):
    score = read(case / "score.json")
    if score["binary"] != args.binary:
        raise ValueError(f"generator binary differs for {case}")
    if score["exit"]:
        return
    job = read(case / "input.json")
    assert score["attempts"] == job["attempts"]
    first = read(case / "delivery.json")
    assert score["blueprint"] == first["blueprint"]
    if first["passed"]:
        return
    folder = case / "ranked"
    if not (folder / "verification.json").exists():
        folder.mkdir(exist_ok=True)
        cmd = [
            args.exe,
            "generate",
            case / "input.json",
            "--threads",
            str(args.threads),
            "--verify",
            "--native",
            "--no-repair",
            "--candidates",
            str(args.limit),
            "--job",
            "rank_" + digest([score["job"], args.binary])[:16],
            "-o",
            folder,
        ]
        process(cmd, folder / "search.log")
    if not (folder / "verification.json").exists():
        raise RuntimeError(f"verification failed, see {folder / 'search.log'}")
    evidence = inspect(folder, score, job, first, args.limit)
    save(folder / "delivery.json", {"limit": args.limit, "attempts": evidence})
    print(
        case.name, "tested", len(evidence), "passed", evidence[-1]["passed"], flush=True
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run", type=Path)
    parser.add_argument("--exe", required=True, type=Path)
    parser.add_argument("--limit", type=int, default=4)
    parser.add_argument("--threads", type=int, default=1)
    parser.add_argument("--cases", nargs="+")
    args = parser.parse_args()
    if args.threads < 1 or args.limit < 2:
        parser.error("threads must be positive and limit must be at least two")
    args.exe = args.exe.resolve()
    args.binary = hashlib.sha256(args.exe.read_bytes()).hexdigest()
    paths = sorted(p.parent for p in args.run.resolve().glob("*/score.json"))
    if args.cases:
        paths = [p for p in paths if p.name in args.cases]
        assert len(paths) == len(args.cases)
    assert paths
    for case in paths:
        evaluate(args, case)


if __name__ == "__main__":
    main()
