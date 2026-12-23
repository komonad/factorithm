"""Synthesize three interacting production rows from raw and internal flow demands."""

import argparse
import hashlib
import itertools
import json
import math
import subprocess
import time
from collections import Counter, defaultdict
from dataclasses import dataclass
from pathlib import Path

import numpy as np

N, E, S, W = range(4)
EPS = 1e-8


def units(q):
    return max(1, math.ceil(q - EPS))


@dataclass
class Plan:
    target: tuple
    raw: tuple
    fringe: str
    roots: tuple
    ops: dict
    capacities: dict
    rates: dict
    rows: tuple

    @classmethod
    def parse(cls, doc):
        raw = set(doc["inputs_s"])
        outputs = set(doc["outputs_s"])
        if len(raw) != 2 or len(outputs) != 2:
            raise ValueError("two raw materials and two outputs required")
        ops = {}
        rates = {}
        caps = {}
        loads = {a["recipe"]: a for a in doc["loads"]}
        for op in doc["processes"]:
            if (
                len(op["outputs"]) != 1
                or not op["machine"].startswith("assembling-machine-")
                or len(set(op["inputs"]) & raw) > 1
            ):
                raise ValueError("requires single-output assembling machines")
            k, q = next(iter(op["outputs"].items()))
            if k in ops:
                raise ValueError("ambiguous producer")
            ops[k] = op
            rates[k] = op["runs_s"] * q
            stat = loads[op["recipe"]]
            caps[k] = stat["capacity_s"] * q / stat["machines"]
        top, bottom = sorted(
            outputs, key=lambda k: -len(raw.intersection(ops[k]["inputs"]))
        )
        a = set(ops[top]["inputs"])
        b = set(ops[bottom]["inputs"])
        if len(a) != 2 or len(b) != 2 or len(raw & a) != 1 or raw & b:
            raise ValueError("incompatible terminal dependencies")
        (shared,) = a & raw
        (fringe,) = a - raw
        (single,) = raw - {shared}
        if set(ops[fringe]["inputs"]) != {single}:
            raise ValueError("upper feeder has an internal predecessor")
        share = ops[top]["inputs"][fringe] * ops[top]["runs_s"]
        rows = (
            units(share / caps[fringe]),
            units(rates[top] / caps[top]),
            units(rates[bottom] / caps[bottom]),
        )
        return cls(
            (top, bottom),
            (shared, single),
            fringe,
            tuple(sorted(b)),
            ops,
            caps,
            rates,
            rows,
        )

    def need(self, k, rate=None):
        op = self.ops[k]
        amount = self.rates[k] if rate is None else rate
        return {a: amount * q / op["outputs"][k] for a, q in op["inputs"].items()}

    def branch(self, demand):
        # Collapse equal demands only inside a connected component. Every
        # unbelted edge needs one horizontal neighbor on the finished strip.
        qty = Counter()
        links = Counter()

        def visit(k, q, path):
            if k in path:
                raise ValueError("recursive process")
            qty[k] += q
            for a, n in self.need(k, q).items():
                if a not in self.raw:
                    links[a, k] += n
                    visit(a, n, path | {k})

        for a, q in demand.items():
            visit(a, q, set())
        if any(q > self.capacities[k] + EPS for k, q in qty.items()):
            return None
        adj = defaultdict(set)
        for a, b in links:
            adj[a].add(b)
            adj[b].add(a)
        if len(qty) > 1 and (
            len(links) != len(qty) - 1 or any(len(adj[k]) > 2 for k in qty)
        ):
            return None
        line = [min(k for k in qty if len(adj[k]) <= 1)]
        while rest := adj[line[-1]] - set(line):
            line.append(min(rest))
        if len(line) != len(qty):
            return None
        return tuple(line), qty, links

    def components(self):
        a, b = self.roots
        demands = self.need(self.target[1])
        minima = []
        for k in (a, b):
            n = next((i for i in range(1, 7) if self.branch({k: demands[k] / i})), None)
            if n is None:
                raise ValueError("no single-row direct path")
            minima.append(n)
        for na in range(minima[0], min(6, minima[0] + 2) + 1):
            for nb in range(minima[1], min(6, minima[1] + 2) + 1):
                components = [
                    self.branch({k: demands[k] / n}) for k, n in zip((a, b), (na, nb))
                ]
                shared = self.branch({a: demands[a] / na, b: demands[b] / nb})
                for m in range(min(na, nb) + 1 if shared else 1):
                    counts = [na - m, nb - m, m]
                    if sum(counts) > 6:
                        continue
                    ids = tuple(i for i, n in enumerate(counts) for _ in range(n))
                    all_groups = [*components, shared]
                    width = sum(len(all_groups[i][0]) * 4 - 1 for i in ids)
                    if width > 3 * max(self.rows[0] + self.rows[1], self.rows[2]) + 12:
                        continue
                    for order in sorted(set(itertools.permutations(ids))):
                        for flip in itertools.product((False, True), repeat=len(ids)):
                            groups = []
                            for i, reverse in zip(order, flip):
                                line, qty, links = all_groups[i]
                                groups.append(
                                    (line[::-1] if reverse else line, qty, links)
                                )
                            yield groups

    def pattern(self, groups):
        # A row encodes width, machine count, group count, both supply counts,
        # six pairs of (tap, group) per lane and the last two raw taps.
        taps = defaultdict(list)
        pos = 2
        for g, (line, _, _) in enumerate(groups):
            for k in line:
                taps[k].append((pos, g))
                for mat in self.ops[k]["inputs"]:
                    if mat in self.raw:
                        taps[mat].append((pos, g))
                pos += 4
            pos -= 1
        a, b = self.roots
        if max(len(taps[a]), len(taps[b])) > 6:
            raise ValueError("too many roots for one sweep")
        if any(not taps[k] for k in self.raw):
            raise ValueError("both raw feeds must serve the middle strip")
        out = [0] * 32
        out[:5] = [
            pos - 2,
            sum(len(x[0]) for x in groups),
            len(groups),
            len(taps[a]),
            len(taps[b]),
        ]
        for t, k in enumerate([a, b]):
            for j, (x, g) in enumerate(taps[k]):
                start = 5 + 12 * t + 2 * j
                out[start : start + 2] = [x, g]
        out[29:31] = taps[self.raw[1]][-1]
        out[31] = taps[self.raw[0]][-1][0]
        return out


def decode(code):
    d = code % 4
    code //= 4
    arm = code % 6
    code //= 6
    slot = code % 9
    code //= 9
    lead = code % 13
    code //= 13
    a = arm // 2
    b = arm % 2 + int((arm % 2) >= a)
    return (
        [(d >> i) & 1 for i in range(2)],
        (a, b),
        (slot % 3 - 1, slot // 3 - 1),
        lead,
        code % 17,
        code // 17,
    )


def propose(plan):
    import cupy as cp

    start = time.perf_counter()
    groups = list(plan.components())
    if not groups:
        raise ValueError("no layouts in budget")
    matrix = np.array([plan.pattern(x) for x in groups], np.int32)
    top_width = 3 * (plan.rows[0] + plan.rows[1]) + 3
    variants = 4 * 6 * 9 * 13 * 17 * int(matrix[:, 2].max())
    calc = cp.RawKernel(Path(__file__).with_suffix(".cu").read_text("utf8"), "evaluate")
    winners = cp.full((len(groups), 4), 2**64 - 1, cp.uint64)
    valid = cp.zeros(1, cp.uint64)
    kernel_start = cp.cuda.Event()
    kernel_end = cp.cuda.Event()
    calc.compile()
    kernel_start.record()
    for i in range(0, len(groups), 4096):
        batch = matrix[i : i + 4096]
        calc(
            ((variants + 255) // 256, len(batch)),
            (256,),
            (
                cp.asarray(batch),
                np.int32(len(batch)),
                np.int32(variants),
                np.int32(top_width),
                np.int32(plan.rows[2]),
                np.int32(21),
                winners[i:],
                valid,
            ),
        )
    kernel_end.record()
    data = winners.get()
    summary = {
        "gpu": cp.cuda.runtime.getDeviceProperties(0)["name"].decode(),
        "orders": len(groups),
        "assigned": len(groups) * variants,
        "accepted": int(valid.get()[0]),
        "elapsed": round(time.perf_counter() - start, 5),
        "device_ms": round(cp.cuda.get_elapsed_time(kernel_start, kernel_end), 3),
    }
    print("search", summary)
    answers = []
    for j in np.argsort(data.ravel(), kind="stable"):
        value = int(data.flat[j])
        if value == 2**64 - 1:
            break
        i = int(j) // 4
        code = value & 0xFFFFFFFF
        answers.append((value >> 32, i, code, groups[i]))
    return summary, answers


def build(plan, job, groups, code, near=0):
    dirs, pick, offset, lead, gap, split = decode(code)
    first, upper, bottom = plan.rows
    a, b = plan.target
    fringe = plan.fringe
    head = 3
    top_width = 3 * (first + upper) + head
    width = max(top_width, plan.pattern(groups)[0] + gap, lead + 3 * bottom)
    machines = []
    arms = []
    tracks = []
    spans = []
    ports = []
    use = defaultdict(float)

    def machine(x, y, k, rate):
        machines.append((x, y, N, plan.ops[k]["recipe"]))
        use[k] += rate
        if rate > plan.capacities[k] + EPS:
            raise ValueError("capacity exceeded")

    def hand(x, y, d, item, rate, long=False):
        which = (
            "long-handed-inserter"
            if long
            else ("fast-inserter" if rate > 0.8 else "inserter")
        )
        if which not in job["inserters"]:
            raise ValueError("missing arm type")
        arms.append((x, y, d, which, item, {}))

    def line(y, x1, x2, k):
        route = E if x2 >= x1 else W
        for x in range(min(x1, x2), max(x1, x2) + 1):
            tracks.append((x, y, route, "turbo-transport-belt", k, {}))

    def output(y, x, k):
        line(y, x, width, k)
        ports.append((y, True, k))

    def feed(y, end, k, q):
        if q > 15 + EPS:
            raise ValueError("basic inlet saturated")
        if y == 5:
            if q > 7.5 + EPS:
                raise ValueError("shared inlet exceeds one basic lane")
            line(5, 1, 1, k)
            spans.append(((2, 5), (5, 5), E, 1, k))
            tracks.append((6, 5, S, "turbo-transport-belt", k, {}))
        elif y == 7:
            line(1, 1, 2, k)
            for j in range(1, 7):
                tracks.append((3, j, S, "turbo-transport-belt", k, {}))
            line(7, 3, end, k)
            y = 1
        else:
            line(y, 1, end, k)
        ports.append((y, False, k))

    # The upper raw inlet terminates before the first finished product.
    # Its last tap and the first output drop are separated by a free tile.
    upper_need = plan.need(a)
    feed(
        0,
        3 * first - 1 + head,
        plan.raw[1],
        plan.need(fringe, upper_need[fringe])[plan.raw[1]],
    )
    for j in range(first):
        x = head + 2 + 3 * j
        qty = upper_need[fringe] / first
        machine(x, 3, fringe, qty)
        hand(x, 1, N, plan.raw[1], plan.need(fringe, qty)[plan.raw[1]])
        hand(x - int(j == 0), 5, N, fringe, qty)
    for j in range(upper):
        x = head + 3 * first + 2 + 3 * j
        qty = plan.rates[a] / upper
        machine(x, 3, a, qty)
        hand(x, 5, S, fringe + "|" + plan.raw[0], sum(plan.need(a, qty).values()))
        hand(x, 1, S, a, qty)
    output(0, head + 3 * first + 2, a)
    line(6, 4, 5, fringe)
    taps = defaultdict(list)
    materials = Counter()
    materials[plan.raw[0]] = upper_need[plan.raw[0]]
    taps[plan.raw[0]].append(top_width - 1)
    pos = 2
    for j, (group, work, links) in enumerate(groups):
        if j == split:
            pos += gap
        for i, k in enumerate(group):
            qty = work[k]
            machine(pos, 10, k, qty)
            for c, rate in plan.need(k, qty).items():
                if c not in plan.raw:
                    continue
                hand(
                    max(3, pos) if c == plan.raw[1] else pos,
                    8,
                    N,
                    c,
                    rate,
                    c == plan.raw[0],
                )
                taps[c].append(pos)
                materials[c] += rate
            if i:
                before = group[i - 1]
                src, dest, d = (
                    (before, k, W) if (before, k) in links else (k, before, E)
                )
                rate = links[src, dest]
                hand(pos - 2, 10, d, src, rate)
            if k in plan.roots:
                t = plan.roots.index(k)
                x = pos + offset[t]
                hand(x, 12, N, k, qty, t != near)
                taps[k].append(x)
            pos += 4
        pos -= 1
    for i, k in enumerate(plan.raw):
        feed((5, 7)[i], max(taps[k]), k, materials[k])
    line(6, 6, max(taps[plan.raw[0]]), fringe + "|" + plan.raw[0])
    for t, k in enumerate(plan.roots):
        y = 13 + int(t != near)
        points = taps[k]
        start = lead + 1 + pick[t]
        end = start + (bottom - 1) * 3
        if dirs[t]:
            line(y, max(points), start, k)
        else:
            line(y, min(points), end, k)
        for i in range(bottom):
            x = start + 3 * i
            n = sum(1 for p in points if (p >= x if dirs[t] else p <= x))
            if n * bottom < (bottom - i if dirs[t] else i + 1) * len(points):
                raise ValueError("infeasible cumulative supply")
            hand(x, 15, N, k, plan.need(b)[k] / bottom, t == near)
    for j in range(bottom):
        x = lead + 2 + 3 * j
        machine(x, 17, b, plan.rates[b] / bottom)
        hand(x, 19, N, b, plan.rates[b] / bottom)
    output(20, lead + 2, b)
    if any(abs(use[k] - q) > EPS for k, q in plan.rates.items()):
        raise ValueError("unserved demand")
    return {
        "job": job,
        "size": [width + 2, 21],
        "ports": ports,
        "machines": machines,
        "tracks": arms + tracks,
        "links": [],
        "spans": spans,
    }


def raw_taps(plan, groups, gap, split):
    x = 2
    for j, (group, _, _) in enumerate(groups):
        if j == split:
            x += gap
        for k in group:
            for item in plan.need(k):
                if item in plan.raw:
                    yield x, item
            x += 4
        x -= 1


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--source", type=Path, required=True)
    p.add_argument("--model", type=Path, required=True)
    p.add_argument("--out", type=Path, required=True)
    p.add_argument("--limit", type=int, default=6)
    args = p.parse_args()
    if args.out.exists() and any(args.out.iterdir()):
        p.error("new output directory required")
    args.out.mkdir(exist_ok=True, parents=True)
    doc = json.loads((args.source / "layout.json").read_bytes())
    job = json.loads((args.source / "input.json").read_bytes())
    if args.limit < 1:
        p.error("positive candidate limit required")
    if (
        job.get("beacons", True)
        or job.get("machine_modules", True)
        or job["belts"]["input"]["tier"] != "basic"
    ):
        raise ValueError("unmoduled assembly lines with basic inputs required")
    plan = Plan.parse(doc)
    print("topology", plan.target, plan.roots, plan.rows, plan.raw)
    summary, answers = propose(plan)
    summary["candidates"] = []
    summary["baseline"] = hashlib.sha256(doc["blueprint"].encode()).hexdigest()

    def write(file, info):
        file.write_text(json.dumps(info, ensure_ascii=False, indent=2), encoding="utf8")

    count = 0
    tried = set()
    errors = Counter()
    for score, index, code, groups in answers:
        dirs, pick, offset, lead, gap, split = decode(code)
        signature = tuple(dirs), sum(len(a) for a, b, c in groups), len(groups)
        if signature in tried:
            continue
        if any(
            k == plan.raw[0] and x < 7 for x, k in raw_taps(plan, groups, gap, split)
        ):
            continue
        for near in range(2):
            design = build(plan, job, groups, code, near)
            raw = json.dumps(design, ensure_ascii=False).encode("utf8")
            result = json.loads(
                subprocess.run(
                    [str(args.model), "--compose"],
                    input=raw + b"\n",
                    stdout=subprocess.PIPE,
                    check=True,
                ).stdout
            )
            if "error" in result:
                errors.update([result["error"]])
                if len(errors) < 4:
                    print("blocked", index, code, result["error"][:80])
                continue
            key = f"pattern-{count:02}"
            folder = args.out / key
            folder.mkdir()
            write(folder / "input.json", job)
            write(folder / "layout.json", result)
            write(folder / "design.json", design)
            (folder / "blueprint.txt").write_text(result["blueprint"], encoding="ascii")
            m = result["metrics"]
            report = {
                "name": key,
                "index": index,
                "score": score,
                "code": code,
                "near": near,
                "shape": [g[0] for g in groups],
                "directions": dirs,
                "offset": offset,
                "lead": lead,
                "pick": pick,
                "gap": gap,
                "split": split,
                "hash": hashlib.sha256(result["blueprint"].encode()).hexdigest(),
            }
            summary["candidates"].append(report)
            print(
                key,
                index,
                code,
                near,
                dirs,
                "x",
                lead,
                gap,
                "actual",
                *[
                    m[k]
                    for k in (
                        "width",
                        "height",
                        "area",
                        "machines",
                        "arms",
                        "direct",
                        "belt_tiles",
                        "underground_pairs",
                        "splitters",
                    )
                ],
            )
            tried.add(signature)
            count += 1
            if count >= args.limit:
                break
        if count >= args.limit or sum(errors.values()) >= 120:
            break
    summary["errors"] = errors
    write(args.out / "study.json", summary)
    if not count:
        raise SystemExit("no applicable candidates")


if __name__ == "__main__":
    main()
