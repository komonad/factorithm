"""Replay identical plant assignments through both the estimator and full router."""
import argparse
import concurrent.futures as futures
import gzip
import hashlib
import json
import itertools
import subprocess
import tempfile
import time
from pathlib import Path


def dump(data):
    return json.dumps(data, ensure_ascii=False, separators=(",", ":"), allow_nan=False)


def save(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    body = dump(data).encode()
    path.write_bytes(gzip.compress(body, mtime=0) if path.suffix == ".gz" else body)


def load(path):
    raw = path.read_bytes()
    return json.loads(gzip.decompress(raw) if raw.startswith(b"\x1f\x8b") else raw)


def identity(job):
    s = json.dumps(job, sort_keys=True, ensure_ascii=False, separators=(",", ":"))
    return hashlib.sha256(s.encode()).hexdigest()


def query(tool, mode, jobs):
    source = "".join(dump(j) + "\n" for j in jobs).encode()
    v = subprocess.run([tool, mode], input=source, capture_output=True, check=True)
    rows = [json.loads(line) for line in v.stdout.splitlines()]
    if len(rows) != len(jobs):
        raise ValueError("Missing floor-model replies")
    return rows


def full(tool, job, roundtrip=False):
    with tempfile.TemporaryDirectory() as name:
        folder = Path(name)
        save(folder / "job.json", job)
        v = subprocess.run([tool, "generate", folder / "job.json", "--threads", "1", "-o", folder],
                           stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        if v.returncode:
            reason = v.stderr.decode("utf8", "replace").strip().splitlines()
            if not reason or v.returncode != 1:
                raise RuntimeError(f"Solver process failed {v.returncode} {reason[-1:]}")
            return {"error": reason[-1]}
        data = load(folder / "layout.json")
        m = data["metrics"]
        result = {k: m[k] for k in ("area", "width", "height", "routing_tiles",
                                    "manhattan_hull", "diagonal_wires")}
        result["sha"] = hashlib.sha256(data["blueprint"].encode("ascii")).hexdigest()
        for key in ("connected_supply","lane_collisions","foreign_contacts","separated_feeds","isolated_pickups"):
            if key in m:
                result[key]=m[key]
        if roundtrip:
            replay=load(folder/"replay.json")
            repeated=full(tool,replay)
            result["reproduced"]=result["sha"]==repeated.get("sha")
            if not result["reproduced"]:
                result["second"]=repeated
        return result


def stage(estimate):
    if "error" in estimate:
        return "unresolved"
    if estimate.get("blocked", 0):
        return "blocked"
    if "conflicts" not in estimate:
        raise ValueError("Missing probe status")
    return "congested" if estimate["conflicts"] else "clear"


def record(job, estimate, result):
    return dict(key=identity(job), stage=stage(estimate), conflicts=estimate.get("conflicts"),
                reason=estimate.get("error"), result=result)


def report(cases):
    index = set()
    counts = {k: [0, 0] for k in ("unresolved", "blocked", "congested", "clear")}
    misses = []
    for i, case in enumerate(cases):
        if case["key"] in index:
            raise ValueError("Duplicate candidate")
        index.add(case["key"])
        key = case["stage"]
        solved = "area" in case["result"]
        counts[key][0] += 1
        counts[key][1] += int(solved)
        if solved and key in ("unresolved", "blocked"):
            misses.append(i)
    return dict(counts=counts, missed=misses, cases=cases)


def compare(previous, current):
    old = {c["key"]: c["result"] for c in previous["cases"]}
    new = {c["key"]: c["result"] for c in current["cases"]}
    if (len(old) != len(previous["cases"]) or len(new) != len(current["cases"])
            or old.keys() != new.keys()):
        raise ValueError("Expected the same distinct candidate assignments")
    changes = {"lost": [], "gained": [], "retained": 0}
    for index, case in enumerate(current["cases"]):
        key = case["key"]
        if "area" in old[key]:
            if "area" in new[key]:
                changes["retained"] += 1
            else:
                changes["lost"].append(index)
        elif "area" in new[key]:
            changes["gained"].append(index)
    return changes


def replay(args):
    jobs = load(args.cases)
    if not jobs or any("assignment" not in c.get("floor", {}) or c.get("attempts") != 1
                       or c.get("joint_search_steps") != 0 for c in jobs):
        raise ValueError("A comparison needs fixed single-trial assignments")
    forecasts = []
    chunks = (jobs[i:i+32] for i in range(0, len(jobs), 32))
    with futures.ThreadPoolExecutor(args.workers) as pool:
        for group in pool.map(lambda batch: query(args.model, "--probe", batch), chunks):
            forecasts.extend(group)
    # Routing every assignment, including the rejected ones, is essential
    # to measure the estimator's false-negative rate.
    start = time.monotonic()
    with futures.ThreadPoolExecutor(args.workers) as pool:
        results = pool.map(lambda job: full(args.solver, job, args.roundtrip), jobs)
        cases = []
        for i, (job, guess, result) in enumerate(zip(jobs, forecasts, results)):
            cases.append(record(job, guess, result))
            if (i+1) % 100 == 0:
                print(i+1, len(jobs), round(time.monotonic() - start, 1), flush=True)
    data = report(cases)
    if args.baseline:
        data["comparison"] = compare(load(args.baseline), data)
    failed = [i for i, c in enumerate(cases) if c["result"].get("reproduced") is False]
    if args.roundtrip:
        data["unreproduced"] = failed
    save(args.out, data)
    print(dump(data["counts"]))
    lost = data.get("comparison", {}).get("lost", [])
    if args.baseline:
        print(dump({k: len(v) if isinstance(v, list) else v
                    for k, v in data["comparison"].items()}))
    if args.roundtrip:
        print(dump({"unreproduced": len(failed)}))
    for label, indices in [("miss", data["missed"]), ("lost", lost), ("unstable", failed)]:
        for i in indices[:8]:
            save(args.out.parent / f"{label}-{i}.json", jobs[i])
    return int(bool(failed or lost or (args.fail_on_miss and data["missed"])))


def sample(args):
    jobs = {}
    for source in args.replays:
        job = load(source)
        if "assignment" not in job.get("floor", {}):
            raise ValueError(f"Expected an assignment in {source}")
        job.update(attempts=1, joint_search_steps=0, best_effort=False)
        jobs[identity(job)] = job
        requests = [dict(job=job, trial=0, revisit=True, placements_only=True,
                         count=args.count, seed=seed) for seed in range(args.seeds)]
        for answer in query(args.model, "--survey", requests):
            if "error" in answer:
                raise ValueError(answer["error"])
            for entry in answer["samples"]:
                j = dict(job, floor=dict(job["floor"], assignment=entry["assignment"]))
                jobs[identity(j)] = j
    save(args.out, list(jobs.values()))
    print(len(jobs))


def direct_translations(job, units, shrink=None, drift=(0, 0)):
    """Enumerate independent translations of dry equipment by occupied tile."""
    initial = job["floor"]["assignment"]
    shapes = {(unit["id"], shape["code"]): shape
              for unit in units for shape in unit["shapes"]}
    if any(s["pipes"] for s in shapes.values()):
        raise ValueError("The tile oracle requires dry equipment")
    for dx, dy in ([shrink] if shrink is not None else ((1, 0), (0, 1))):
        width = initial["size"][0] - dx
        height = initial["size"][1] - dy
        if min(width, height) < 3:
            continue
        columns = []
        for i, code, x, y in initial["sites"]:
            shape = shapes[i, code]
            w, h = shape["size"]
            points = itertools.product(range(x-max(0, dx)-drift[0], x-min(0, dx)+drift[0]+1),
                                       range(y-max(0, dy)-drift[1], y-min(0, dy)+drift[1]+1))
            columns.append([([i, code, px, py],
                             {(px+u, py+v) for u, v in shape["body"]},
                             {(px+u, py+v) for u, v in shape["clear"]})
                            for px, py in points if 1 <= px and px+w < width and 0 <= py <= height-h])
        order = sorted(range(len(columns)), key=lambda k: len(columns[k]))
        sites = [None] * len(columns)

        def place(level, used, guards, contested):
            if level == len(order):
                yield dict(initial, sites=sites.copy(), size=[width, height]), contested
                return
            key = order[level]
            for site, body, clear in columns[key]:
                if body & used:
                    continue
                blocked = contested or bool(body & guards or clear & used)
                blocked |= any(not (0 <= x < width and 0 <= y < height) for x, y in clear)
                sites[key] = site
                yield from place(level + 1, used | body, guards | clear, blocked)

        yield from place(0, set(), set(), False)


def boundary(args):
    jobs = {}
    contested = set()
    for source in args.replays:
        job = load(source)
        assignment = job.get("floor", {}).get("assignment", {})
        if not assignment.get("free") or assignment.get("pads"):
            raise ValueError(f"Expected an independent assignment without fixed beacons in {source}")
        job.update(attempts=1, joint_search_steps=0, best_effort=False)
        request = dict(job=job, one_tile=True, count=8192, placements_only=True, shapes=True)
        if args.shrink is not None:
            request.update(one_tile=False, shrink=args.shrink, drift=args.drift, nodes=1000000)
        result, = query(args.model, "--survey", [request])
        if "error" in result:
            raise ValueError(result["error"])
        window = result.get("window")
        if args.shrink is not None and window is None:
            raise ValueError("Missing displacement statistics")
        limited = (not window["exhausted"] or window["retained"] == window["limit"]
                   if window else any(result["one_tile"]["truncated"]))
        if limited or len(result["samples"]) != result["proposals"]:
            raise ValueError(f"Enumeration limit reached for {source}")
        generated = {identity(s["assignment"]) for s in result["samples"]}
        direct = set()
        for pose, blocked in direct_translations(job, result["units"], args.shrink, args.drift):
            direct.add(identity(pose))
            new = dict(job, floor=dict(job["floor"], assignment=pose))
            key = identity(new)
            jobs[key] = new
            if blocked:
                contested.add(key)
        if generated != direct or len(generated) != result["proposals"]:
            raise ValueError(f"{source} missing={len(direct-generated)} extra={len(generated-direct)}")
    save(args.out, list(jobs.values()))
    if args.manifest:
        save(args.manifest, dict(shrink=args.shrink, drift=args.drift, parents=len(args.replays),
                                 keys=list(jobs), contested=sorted(contested)))
    stats = dict(parents=len(args.replays), placements=len(jobs), contested=len(contested))
    if args.routed:
        rows = {c["key"]: c for c in load(args.routed)["cases"]}
        if set(rows) != set(jobs):
            raise ValueError("The reference uses different placements")
        stats.update(routed=sum("sha" in r["result"] for r in rows.values()),
                     contested_routed=sum("sha" in rows[key]["result"] for key in contested))
    print(dump(stats))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_subparsers(required=True)
    s = modes.add_parser("sample")
    s.add_argument("replays", type=Path, nargs="+")
    s.add_argument("--seeds", type=int, default=4)
    s.add_argument("--count", type=int, default=32)
    s.set_defaults(func=sample)
    r = modes.add_parser("replay")
    r.add_argument("cases", type=Path)
    r.add_argument("--solver", type=Path, required=True)
    r.add_argument("--workers", type=int, default=2)
    r.add_argument("--fail-on-miss", action="store_true")
    r.add_argument("--baseline", type=Path,
                   help="Fail if a formerly routed assignment no longer routes")
    r.add_argument("--roundtrip", action="store_true",
                   help="Check every successful blueprint against its generated replay")
    r.set_defaults(func=replay)
    b = modes.add_parser("boundary", help="Cross-check translations of dry production units")
    b.add_argument("replays", type=Path, nargs="+")
    b.add_argument("--routed", type=Path)
    b.add_argument("--manifest", type=Path)
    b.add_argument("--shrink", type=int, nargs=2, metavar=("DX", "DY"))
    b.add_argument("--drift", type=int, nargs=2, default=(0, 0), metavar=("X", "Y"))
    b.set_defaults(func=boundary)
    for v in (s, r, b):
        v.add_argument("--model", type=Path, required=True)
        v.add_argument("-o", "--out", type=Path, required=True)
    args = parser.parse_args()
    return args.func(args)


if __name__ == "__main__":
    raise SystemExit(main())
