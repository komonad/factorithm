"""Search for disjoint shared outlet paths on a physical Factorithm floor."""

import argparse
import hashlib
import json
import subprocess
import time
from collections import Counter, defaultdict
from dataclasses import dataclass
from pathlib import Path

import numpy as np

DIR = ((0, -1), (1, 0), (0, 1), (-1, 0))
E = 1
INF = 0x1FFFFFFF
GROUND = "turbo-transport-belt"
TUNNEL = "turbo-underground-belt"


def step(p, d, r=1):
    return p[0] + DIR[d][0] * r, p[1] + DIR[d][1] * r


def occupied(e):
    x, y, w, h = e[:4]
    for u in range(int(x - w / 2), int(x + w / 2)):
        for v in range(int(y - h / 2), int(y + h / 2)):
            yield u, v


def distance(a, b):
    return abs(a[0] - b[0]) + abs(a[1] - b[1])


@dataclass
class Product:
    item: str
    pin: tuple
    row: int
    clear: set
    # Each segment is a surface belt (length 0) or an underground pair.
    original: tuple
    buffer: int


def read(v):
    layout = v["layout"]
    ents = layout["entities"]
    grid = {p: e for e in ents for p in occupied(e)}
    tunnels = {
        (int(x), int(y)): (int(u), int(t)) for x, y, u, t, f in layout["links"] if not f
    }
    pred = defaultdict(list)
    drop = defaultdict(list)
    protected = set()
    for p, e in grid.items():
        name, d = e[5], e[4] // 4
        if name.endswith("belt"):
            pred[tunnels.get(p, step(p, d))].append(p)
        if name.endswith("inserter"):
            r = 2 if name.startswith("long-handed") else 1
            protected.update((step(p, d, r), step(p, d, -r)))
            drop[step(p, d, -r)].append(d)
        if name.endswith("splitter"):
            protected.add(step(p, d))
    # A wired belt is part of a control circuit.
    for x, y, u, t, _ in layout["wires"]:
        protected.update(((int(x), int(y)), (int(u), int(t))))

    def back(p):
        path = [p]
        while len(pred[p]) == 1 and p not in protected:
            q = pred[p][0]
            if q in path or grid[q][5] not in (GROUND, TUNNEL):
                break
            path.append(q)
            p = q
        return path

    def segments(clear):
        ans = []
        for p in sorted(clear):
            e = grid[p]
            if e[8] == "output":
                continue
            r = distance(p, tunnels[p]) if p in tunnels else 0
            ans.append((*p, e[4] // 4, r))
        return tuple(ans)

    products = []
    for port in v["ports"]:
        if port["role"] != "output":
            continue
        y = int(port["y"])
        meter = int(port["x"]) - 1, y
        tail = back(meter)
        joint = tail[-1]
        if (
            meter not in grid
            or meter[0] != layout["width"] - 2
            or len(pred[joint]) != 2
            or joint in protected
            or grid[meter][4] != 4
            or {grid[p][4] // 4 for p in pred[joint]}
            != {grid[joint][4] // 4 ^ 1, grid[joint][4] // 4 ^ 3}
        ):
            continue
        legs = [back(p) for p in sorted(pred[joint])]
        pins = tuple(leg[-1] for leg in legs)
        clear = set(tail).union(*(leg[:-1] for leg in legs))
        if (
            len(set(pins)) != 2
            or clear.intersection(pins)
            or clear & protected
            or any(grid[p][5] != GROUND for p in pins)
            or any(
                grid[p][5] not in (GROUND, TUNNEL) or grid[p][10] != [port["item"]]
                for p in clear
            )
            or any((a in clear) != (b in clear) for a, b in tunnels.items())
        ):
            continue
        products.append(
            Product(
                port["item"],
                pins,
                y,
                clear,
                segments(clear),
                min(sum(distance(u, v) for u, v in zip([joint] + p, p)) for p in legs),
            )
        )

    # All deposits on the same side of a straight line imply one free lane.
    # Return the feed direction relative to travel that can use that lane.
    def side(p):
        if p not in grid or grid[p][5] != GROUND or len(pred[p]) != 2 or p in drop:
            return None
        d = grid[p][4] // 4
        forward = [q for q in pred[p] if grid[q][4] // 4 == d]
        if len(forward) != 1:
            return None
        arm = (d - grid[next(q for q in pred[p] if q != forward[0])][4] // 4) % 4
        if arm not in (1, 3):
            return None
        # If a feed arrives from the south into an eastbound line, the
        # straight branch must carry only the right lane as well.
        line = back_line(forward[0], grid, pred)
        if not line or pred[line[-1]]:
            return None
        previous = grid.get(step(line[-1], grid[line[-1]][4] // 4, -1))
        if previous and previous[5].endswith(("splitter", "loader")):
            return None
        taps = []
        for pos in line:
            for direction in drop[pos]:
                if pred[pos] and grid[pred[pos][0]][4] != grid[pos][4]:
                    return None
                taps.append((grid[pos][4] // 4 - direction) % 4)
        if not taps or set(taps) != {arm}:
            return None
        return arm

    free_lane = {p: side(p) for product in products for p in product.pin}
    return grid, tunnels, pred, products, free_lane


def back_line(p, grid, pred):
    path = [p]
    while len(pred[p]) == 1:
        p = pred[p][0]
        if p in path or not grid[p][5].endswith("belt"):
            return []
        path.append(p)
    return path


def resources(tracks):
    for x, y, d, r in tracks:
        p = (x, y)
        yield (*p, 0)
        if r:
            yield (*step(p, d, r), 0)
            for i in range(r + 1):
                yield (*step(p, d, i), 1 + d % 2)


def length(tracks):
    return sum(r + 1 for x, y, d, r in tracks)


class Graph:
    def __init__(self, v, width, products, board, reserve=0, inside_hull=False):
        grid, tunnels, _pred, _, self.lane = board
        self.grid = grid
        self.depth = width
        self.height = v["layout"]["height"]
        self.products = products
        self.pins = [p for f in products for p in f.pin]
        freed = set().union(*(f.clear for f in products))
        freed.update((v["layout"]["width"] - 1, f.row) for f in products)
        self.base = set(grid) - freed
        if any(p[0] > width and not grid[p][5].startswith("ee-") for p in self.base):
            raise ValueError("fixed equipment exceeds depth")
        blocked = set()
        for p in self.base:
            e = grid[p]
            if (
                (
                    e[5].endswith(("belt", "splitter"))
                    and e[8] != "input"
                    and p not in self.pins
                )
                or e[5] == "ee-infinity-loader"
                and e[8] == "output"
            ):
                blocked.add(step(p, e[4] // 4))
            if e[5].endswith("inserter"):
                reach = 2 if e[5].startswith("long-handed") else 1
                blocked.update(step(p, e[4] // 4, r) for r in [reach, -reach])
        forbidden = set()
        for p, q in tunnels.items():
            if p in self.base and grid[p][5] == TUNNEL:
                d = grid[p][4] // 4
                for k in range(distance(p, q) + 1):
                    forbidden.add((step(p, d, k), d % 2))
        if inside_hull:
            # Every straight bore lies in the orthogonal hull of its mouths.
            spans = {y: (l, r) for y, l, r in v["layout"]["hull_rows"]}
        else:
            spans = {}
        self.free = {
            (x, y)
            for y in range(self.height)
            for x in range(
                max(1, spans.get(y, (1, 0))[0]),
                min(width + 1, spans.get(y, (1, 0))[1]) if inside_hull else width + 1,
            )
            if (x, y) not in self.base and (x, y) not in blocked
        }
        self.roots = [(p, grid[p][4] // 4) for p in self.pins]
        self.keys = self.roots + [(p, d) for p in sorted(self.free) for d in range(4)]
        self.nodes = {k: i for i, k in enumerate(self.keys)}
        self.exits = [
            self.nodes[((width, y), E)]
            for y in range(self.height)
            if (width, y) in self.free
        ]
        if not self.exits:
            raise ValueError("no open meter cells")
        self.rows = [self.keys[i][0][1] for i in self.exits]
        self.n = len(self.nodes)
        self.edges = []
        for i, (p, d) in enumerate(self.keys):
            q = step(p, d)
            if q not in self.free:
                continue
            for h in (d, d ^ 1, d ^ 3):
                if q[0] == width and h == E and h != d:
                    continue
                self.edges.append((i, self.nodes[q, h], (*q, h, 0), int(h != d)))
            if (q, d % 2) in forbidden:
                continue
            for r in range(1, 12):
                z = step(q, d, r)
                if (z, d % 2) in forbidden:
                    break
                if r >= 2 and z in self.free:
                    self.edges.append((i, self.nodes[z, d], (*q, d, r), 0))
        # At a tee the two feeds may exchange faces. A proven half belt
        # can alternatively continue straight while the other feeds sideways.
        self.meets = []
        lookup = {}
        for lane in (None, 1, 3):
            joins = []
            for m, (p, d) in enumerate(self.keys):
                if p not in self.free:
                    continue
                left = d ^ 1 if lane is None else d
                right = d ^ 3 if lane is None else (d + lane) % 4
                a = self.nodes.get((step(p, left, -1), left))
                b = self.nodes.get((step(p, right, -1), right))
                if a is not None and b is not None:
                    joins.append((a, b, m))
            lookup[lane] = joins
        for i, product in enumerate(products):
            ans = []
            for z in (0, 1):
                f = 2 * i + z
                g = f ^ 1
                ans.extend((f, a, g, b, m) for a, b, m in lookup[None])
                lane = self.lane[product.pin[z]]
                if lane:
                    ans.extend((f, a, g, b, m) for a, b, m in lookup[lane])
            if reserve and all(self.lane[p] is None for p in product.pin):
                reserve_len = min(product.buffer, reserve)
                ans = [
                    m
                    for m in ans
                    if all(
                        distance(self.keys[m[4]][0], p) >= reserve_len
                        for p in product.pin
                    )
                ]
            self.meets.append(np.array(ans, dtype=np.int32).reshape((-1, 5)))


class Device:
    def __init__(self, g):
        import cupy as cp

        self.cp = cp
        self.g = g
        self.device = cp.cuda.runtime.getDeviceProperties(0)["name"].decode()
        mod = cp.RawModule(code=Path(__file__).with_suffix(".cu").read_text("utf8"))
        self.relax = mod.get_function("relax")
        self.rate = mod.get_function("price_meets")
        offsets = []
        arcs = []
        for f in (0, 1):
            deg = np.zeros(g.n, dtype=np.int32)
            base = len(arcs)
            for j, e in sorted(enumerate(g.edges), key=lambda kv: kv[1][f]):
                a = e[f]
                deg[a] += 1
                arcs.append((e[1 - f], j))
            offsets.extend([base, *(base + np.cumsum(deg))])
        self.off = cp.asarray(offsets, dtype=cp.int32)
        self.arcs = cp.asarray(arcs, dtype=cp.int32)
        self.meets = [cp.asarray(a) for a in g.meets]
        self.roots = cp.asarray(list(range(len(g.roots))) + g.exits, dtype=cp.int32)
        self.work = 0
        self.rounds = []
        self.elapsed = 0
        self.examined = 0

    def run(self, cost, price, limit):
        g, cp = self.g, self.cp
        ns = len(g.roots)
        k = len(self.roots)
        start = cp.cuda.Event()
        end = cp.cuda.Event()
        start.record()
        cost = cp.asarray(cost, dtype=cp.int32)
        price = cp.asarray(price, dtype=cp.int32)
        labels = cp.full((k, g.n), np.uint64(INF << 32), dtype=cp.uint64)
        front = cp.zeros(labels.shape, dtype=cp.int32)
        nextfront = cp.zeros_like(front)
        labels[cp.arange(k), self.roots] = np.uint64(0xFFFFFFFF)
        front[cp.arange(k), self.roots] = 1
        batch = 16
        changed = cp.empty(batch, dtype=cp.int32)
        for offset in range(0, g.n, batch):
            changed.fill(0)
            for j in range(batch):
                nextfront.fill(0)
                self.relax(
                    ((g.n + 255) // 256, k),
                    (256,),
                    (
                        np.int32(g.n),
                        np.int32(ns),
                        np.int32(j),
                        self.off,
                        self.arcs,
                        cost,
                        labels,
                        front,
                        nextfront,
                        changed,
                    ),
                )
                front, nextfront = nextfront, front
            if not int(changed[-1].get()):
                break
        else:
            raise RuntimeError("distance fields did not converge")
        self.rounds.append(offset + batch)
        self.work += g.n * k
        out = []
        for m in self.meets:
            n = len(m)
            if not n:
                raise ValueError("no admissible merges")
            score = cp.empty((k - ns, n), dtype=cp.int32)
            self.rate(
                ((n + 255) // 256, k - ns),
                (256,),
                (np.int32(g.n), np.int32(n), np.int32(ns), m, labels, price, score),
            )
            self.examined += int(score.size)
            # A deterministic tie-break survives parallel k-selection.
            keys = score.astype(cp.int64) * n + cp.arange(n)
            best = cp.partition(keys, min(limit, n) - 1, axis=1)[:, :limit]
            out.append(cp.sort(best, axis=1).get())
        end.record()
        end.synchronize()
        self.elapsed += cp.cuda.get_elapsed_time(start, end) * 0.001
        return (labels & 0xFFFFFFFF).astype(cp.int32).get(), out

    def stats(self):
        return {
            "device": self.device,
            "field_labels": self.work,
            "meet_exit_pairs": self.examined,
            "seconds": round(self.elapsed, 4),
            "sweeps": self.rounds,
        }


@dataclass
class Route:
    item: int
    row: int
    tracks: tuple
    used: frozenset
    turns: int
    join: tuple

    @property
    def measure(self):
        return (
            length(self.tracks),
            self.turns,
            sum(r > 0 for x, y, d, r in self.tracks),
        )

    @property
    def key(self):
        n, b, u = self.measure
        return 10 * n + 5 * b + 2 * u


def recover(g, labels, bests, keep):
    # Reconstruct only the top few non-self-crossing trees per interface row.
    # A root has no incoming arc. Reversing the graph preserves the physical
    # orientation and the two surface mouths of an underground span.
    cache = {}

    def path(row, node):
        tracks = []
        turns = 0
        while (edge := labels[row, node]) >= 0:
            i, j, track, b = g.edges[edge]
            tracks.append(track)
            turns += b
            node = i if row < len(g.roots) else j
            if len(tracks) > g.n:
                raise RuntimeError("parent cycle")
        return tuple(tracks), turns

    def piece(row, node):
        if (row, node) not in cache:
            tracks, turns = path(row, node)
            res = list(resources(tracks))
            s = frozenset(res)
            cache[row, node] = (tracks, turns, s) if len(s) == len(res) else None
        return cache[row, node]

    for i, keys in enumerate(bests):
        meets = g.meets[i]
        for row, top in enumerate(keys):
            accepted = 0
            for value in top:
                if value // len(meets) >= INF:
                    break
                a, u, b, v, m = map(int, meets[value % len(meets)])
                p, d = g.keys[m]
                space = {(*p, 0)}
                ls = []
                bend = 0
                for field, node in ((a, u), (b, v), (len(g.roots) + row, m)):
                    leg = piece(field, node)
                    if leg is None or not leg[2].isdisjoint(space):
                        break
                    ls.extend(leg[0])
                    bend += leg[1]
                    space.update(leg[2])
                else:
                    ls.append((*p, d, 0))
                    yield Route(
                        i, g.rows[row], tuple(sorted(ls)), frozenset(space), bend, p
                    )
                    accepted += 1
                    if accepted >= keep:
                        break


def pack(pool, budget):
    # Bit parallel set packing. Each row is a complete tree for one product.
    # The lower bound sums the cheapest still-compatible tree of every color.
    ordered = [
        sorted(options.values(), key=lambda r: (r.key, r.row, r.tracks))
        for options in pool
    ]
    if not all(ordered):
        return None, 0
    reverse = defaultdict(int)
    rows = []
    choices = []
    scores = []
    for routes in ordered:
        mask = 0
        for route in routes:
            bit = 1 << len(rows)
            for key in route.used:
                reverse[key] |= bit
            mask |= bit
            rows.append(route)
            scores.append(route.key)
        choices.append(mask)
    conflicts = {}
    best = None
    calls = 0

    def visit(available, cost, chosen):
        nonlocal best, calls
        calls += 1
        if calls > budget:
            return
        if not available:
            if best is None or cost < best[0]:
                best = cost, chosen
            return
        if not all(available):
            return
        cheapest = [scores[(mask & -mask).bit_length() - 1] for mask in available]
        bound = cost + sum(cheapest)
        if best and bound >= best[0]:
            return
        i = min(range(len(available)), key=lambda i: available[i].bit_count())
        options = available[i]
        rest = available[:i] + available[i + 1 :]
        while options and calls <= budget:
            bit = options & -options
            options -= bit
            j = bit.bit_length() - 1
            if best and bound - cheapest[i] + scores[j] >= best[0]:
                break
            if j not in conflicts:
                hits = 0
                for key in rows[j].used:
                    hits |= reverse[key]
                conflicts[j] = ~hits
            visit(
                [mask & conflicts[j] for mask in rest], cost + scores[j], chosen + [j]
            )

    visit(choices, 0, [])
    if not best:
        return None, calls
    return sorted((rows[i] for i in best[1]), key=lambda r: r.item), calls


def collision(g, labels, best, i):
    # The single-path state does not encode previously used tiles. A shortest
    # walk may enter the same tile twice with different headings. Split on
    # the two conflicting actions and solve the resulting fields again.
    m = g.meets[i]
    row = int(best[i][:, 0].argmin())
    z = best[i][row, 0]
    if z // len(m) >= INF:
        return None
    a, u, b, v, p = map(int, m[z % len(m)])
    owner = {(*g.keys[p][0], 0): (*g.keys[p][0], g.keys[p][1], 0)}
    for field, node in ((a, u), (b, v), (len(g.roots) + row, p)):
        tracks = []
        while (edge := labels[field, node]) >= 0:
            src, dst, t, _ = g.edges[edge]
            tracks.append(t)
            node = src if field < len(g.roots) else dst
        if field < len(g.roots):
            tracks.reverse()
        for track in tracks:
            for q in resources([track]):
                if q in owner:
                    return owner[q], track
                owner[q] = track
    return None


def bends(f, grid):
    tracks = {p: grid[p][4] // 4 for p in f.clear}
    total = 0
    for x, y, d, r in f.original:
        p = step((x, y), d, r + 1)
        if p in tracks and tracks[p] != d:
            total += 1
    return total


def solve(g, args):
    dev = Device(g)
    print(dev.device, "vertices", g.n, "edges", len(g.edges), "exits", len(g.exits))
    pool = [{} for _ in g.products]
    if g.depth == args.original:
        for i, f in enumerate(g.products):
            pool[i][f.original] = Route(
                i,
                f.row,
                f.original,
                frozenset(resources(f.original)),
                bends(f, g.grid),
                (),
            )
    indices = defaultdict(list)
    tracks = defaultdict(list)
    for j, (_, _, t, _) in enumerate(g.edges):
        for q in resources([t]):
            indices[q].append(j)
        tracks[t].append(j)
    queue = [((), (), 0)]
    seen = set()
    answer = []
    nodes = 0
    conflicts = 0
    while queue and len(seen) < args.passes:
        fixed, ban, mode = queue.pop(0)
        occupied = frozenset().union(*(t.used for t in fixed))
        signature = occupied, frozenset(ban), mode
        if signature in seen:
            continue
        seen.add(signature)
        pair, bend = [(2, 5), (0, 1), (7, 12), (18, 2)][mode]
        cost = np.array(
            [
                10 * (r + 1) + bend * b + pair * (r > 0)
                for _, _, (x, y, d, r), b in g.edges
            ],
            np.int32,
        )
        for q in occupied:
            cost[indices[q]] = INF
        for t in ban:
            cost[tracks[t]] = INF
        price = [10 if (*p, 0) not in occupied else INF for p, d in g.keys]
        labels, best = dev.run(cost, price, args.top)
        batch = [[] for f in g.products]
        for route in recover(g, labels, best, args.keep):
            batch[route.item].append(route)
            pool[route.item].setdefault(route.tracks, route)
        first = [min(b, key=lambda a: a.key) for b in batch if b]
        demand = Counter(q for a in first for q in a.used)
        if len(ban) < args.repair:
            for i, options in enumerate(batch):
                if options or any(z.item == i for z in fixed):
                    continue
                pair = collision(g, labels, best, i)
                if pair:
                    conflicts += 1
                    for t in reversed(pair):
                        if t not in ban:
                            queue.insert(0, (fixed, ban + (t,), mode))
                    break
        if not fixed and not ban:
            for r in sorted(first, key=lambda t: -sum(demand[q] > 1 for q in t.used)):
                if any(demand[q] > 1 for q in r.used):
                    queue.append(((r,), (), mode))
            if mode < 3:
                queue.append(((), (), mode + 1))
        routes, calls = pack(pool, args.budget)
        nodes += calls
        print(
            "pass",
            len(seen),
            "locked",
            [t.item for t in fixed],
            "cuts",
            len(ban),
            "pool",
            list(map(len, pool)),
            "nodes",
            calls,
            "joint",
            sum(r.key for r in routes) if routes else None,
        )
        if routes and (
            not answer or sum(r.key for r in answer) > sum(r.key for r in routes)
        ):
            answer = routes
    return answer, dict(dev.stats(), cuts=conflicts, pack_nodes=nodes)


def replay(args, job, v, patches):
    data = json.dumps(
        {"job": job, "base": v, "changes": patches}, ensure_ascii=False
    ).encode("utf8")
    r = subprocess.run(
        [str(args.model), "--outlets"],
        input=data + b"\n",
        stdout=subprocess.PIPE,
        check=True,
    )
    target = json.loads(r.stdout)
    if "error" in target:
        raise ValueError(target["error"])
    return target


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--model", type=Path)
    parser.add_argument("--depth", type=int)
    parser.add_argument("--passes", type=int, default=12)
    parser.add_argument("--repair", type=int, default=3)
    parser.add_argument("--budget", type=int, default=50000)
    parser.add_argument("--top", type=int, default=128)
    parser.add_argument("--keep", type=int, default=3)
    parser.add_argument("--only", nargs="+")
    parser.add_argument("--reserve", type=int, default=0)
    parser.add_argument("--inside-hull", action="store_true")
    parser.add_argument("--replay", type=Path)
    args = parser.parse_args()
    start = time.perf_counter()
    v = json.loads((args.source / "layout.json").read_bytes())
    job = json.loads((args.source / "input.json").read_bytes())
    if (
        min(args.passes, args.budget, args.top, args.keep) <= 0
        or min(args.repair, args.reserve) < 0
    ):
        parser.error(
            "positive search budgets and nonnegative repair and reserve required"
        )
    if args.out.exists() and any(args.out.iterdir()):
        parser.error("choose a new output directory")
    args.original = v["layout"]["width"] - 2
    depth = args.depth or args.original
    if depth < 1 or depth > args.original:
        parser.error("depth must fit within the source layout")
    args.out.mkdir(exist_ok=True, parents=True)

    def write(k, info):
        (args.out / k).write_text(
            json.dumps(info, ensure_ascii=False, indent=2), encoding="utf8"
        )

    digest = hashlib.sha256(v["blueprint"].encode()).hexdigest()
    if args.replay:
        report = json.loads(args.replay.read_bytes())
        if report["base"] != digest:
            raise ValueError("source digest differs")
        changes = report["changes"]
    else:
        board = read(v)
        products = [q for q in board[3] if not args.only or q.item in args.only]
        if not products:
            raise ValueError("no eligible products")
        if {p.item for p in products} != set(args.only or [p.item for p in products]):
            raise ValueError("ineligible product")
        g = Graph(v, depth, products, board, args.reserve, args.inside_hull)
        routes, stats = solve(g, args)
        changes = []
        for r in routes:
            prod = products[r.item]
            print(
                prod.item,
                length(prod.original),
                "->",
                r.measure,
                "meter",
                r.row,
                "join",
                r.join,
            )
            if prod.original != r.tracks:
                changes.append(
                    {
                        "item": prod.item,
                        "old_row": prod.row,
                        "meter": (depth, r.row),
                        "clear": sorted(prod.clear),
                        "tracks": r.tracks,
                    }
                )
        print(stats)
        report = {
            "base": digest,
            "depth": depth,
            "statistics": stats,
            "changes": changes,
            "options": {
                k: getattr(args, k)
                for k in (
                    "passes",
                    "top",
                    "keep",
                    "repair",
                    "reserve",
                    "inside_hull",
                    "budget",
                    "only",
                )
            },
            "seconds": round(time.perf_counter() - start, 3),
        }
        write("routes.json", report)
        if not routes:
            raise SystemExit("no disjoint solution found in this search")
    if args.model:
        target = replay(args, job, v, changes)
        if args.inside_hull:
            spans = {y: (l, r) for y, l, r in v["layout"]["hull_rows"]}
            if any(
                y not in spans or l < spans[y][0] or r > spans[y][1]
                for y, l, r in target["layout"]["hull_rows"]
            ):
                raise ValueError("outlet escapes the original hull")
        write("input.json", job)
        write("layout.json", target)
        (args.out / "blueprint.txt").write_text(target["blueprint"], encoding="ascii")
        m = target["metrics"]
        print(
            "body",
            *(
                m[k]
                for k in (
                    "width",
                    "height",
                    "belt_tiles",
                    "underground_pairs",
                    "pipe_tiles",
                    "belt_backtrack",
                )
            ),
        )


if __name__ == "__main__":
    main()
