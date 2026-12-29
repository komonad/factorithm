"""Check which bidirectional inlet boxes depend on through connections."""
from collections import defaultdict
from functools import lru_cache

import json
from math import floor
from pathlib import Path


DIRECTIONS = ((0, -1), (1, 0), (0, 1), (-1, 0))


@lru_cache(maxsize=1)
def rules():
    path = Path(__file__).resolve().parents[3] / "resources/rules.json"
    return json.loads(path.read_text(encoding="utf-8-sig"))


def shared_boxes(layout, rules):
    """Recover shared socket groups for archives with ordered fluid ports."""
    hosts = {}
    for i, (x, y, w, h, _, name, recipe, *_) in enumerate(layout["entities"]):
        groups = rules["recipes"].get(recipe, {}).get("shared_sockets", {}).get(name)
        machine = rules["machines"].get(name, {})
        if not groups or not machine.get("bidirectional_ports"):
            continue
        for u in range(floor(x)-w//2, floor(x)-w//2+w):
            for v in range(floor(y)-h//2, floor(y)-h//2+h):
                hosts[u, v] = (i, groups, recipe, machine)
    boxes = {}
    for idx, port in enumerate(layout.get("fluid_ports", [])):
        if len(port) < 5:
            continue
        x, y, heading, item, inlet = port
        dx, dy = [(0,-1), (1,0), (0,1), (-1,0)][heading // 4]
        host = hosts.get((floor(x)-dx, floor(y)-dy))
        if host is None:
            continue
        i, groups, recipe, machine = host
        kind = "input" if inlet else "output"
        fluids = [f for f in rules["recipes"][recipe][kind+"s"] if f in rules["fluids"]]
        if item not in fluids or kind not in groups:
            continue
        j = fluids.index(item)
        if j >= len(groups[kind]):
            continue
        indices = [n for n, v in enumerate(machine["fluid_ports"]) if v[0] == kind]
        members = groups[kind][j]
        if len(members) > 1 and all(indices[m] in machine["bidirectional_ports"] for m in members):
            boxes.setdefault((i, kind, item), []).append(idx)
    return [group for group in boxes.values() if len(group) > 1]


def reach(edges, sources):
    seen, todo = set(sources), list(sources)
    while todo:
        p = todo.pop()
        for q in edges[p]:
            if q not in seen:
                seen.add(q)
                todo.append(q)
    return seen


def inspect(layout, external, *, inlet=True):
    ports = layout.get("fluid_ports", [])
    boxes = layout.get("fluid_boxes", [])
    if "bidirectional_ports" not in layout:
        boxes = shared_boxes(layout, rules())
    else:
        valid = set(layout["bidirectional_ports"])
        boxes = [[i for i in group if i in valid] for group in boxes]
    by_fluid = defaultdict(list)
    for group in boxes:
        if len(group) < 2:
            continue
        fluid = ports[group[0]][3]
        if all(ports[i][4] == inlet and ports[i][3] == fluid for i in group):
            by_fluid[fluid].append(group)
    return [measure(layout, fluid, groups, fluid in external, inlet) for fluid, groups in by_fluid.items()]


def measure(layout, fluid, groups, external, intake=True):
    """Measure reachability with and without internal edges on the same geometry."""
    pipes, sources = {}, set()
    length = bores = 0
    for entity in layout["entities"]:
        if len(entity) < 11:
            continue
        x, y, _, _, heading, name, _, _, _, _, cargo, *_ = entity
        if fluid not in cargo:
            continue
        if name == "ee-infinity-pipe":
            if external:
                sources.add((x, y))
        elif name in ("pipe", "pipe-to-ground"):
            length += 1
        else:
            continue
        pipes[x, y] = heading // 4 if name == "pipe-to-ground" else 4

    edges = defaultdict(set)

    def join(a, b):
        edges[a].add(b)
        edges[b].add(a)

    for (x, y), d in pipes.items():
        for i, (dx, dy) in enumerate(DIRECTIONS):
            q = (x + dx, y + dy)
            if d in (4, i) and pipes.get(q) in (4, i ^ 2):
                join((x, y), q)
    for x, y, u, v, layer in layout["links"]:
        if layer == 1 and (x, y) in pipes and (u, v) in pipes:
            join((x, y), (u, v))
            length += int(abs(x - u) + abs(y - v)) - 1
            bores += 1

    members = {i for group in groups for i in group}
    contacts, faces = {}, {}
    for index, (x, y, heading, item, inlet) in enumerate(layout["fluid_ports"]):
        if item != fluid:
            continue
        d = heading // 4
        if pipes.get((x, y)) in (4, d ^ 2):
            contacts[index] = (x, y)
            if inlet != intake:
                sources.add((x, y))
        elif index in members or inlet != intake:
            dx, dy = DIRECTIONS[d]
            face = (x - dx / 2, y - dy / 2)
            peer = faces.get(face)
            if peer and peer[0] == d ^ 2:
                contacts[index] = contacts[peer[1]] = face
                if inlet != intake or peer[2] != intake:
                    sources.add(face)
            else:
                faces[face] = (d, index, inlet)

    connected = [[contacts[i] for i in group if i in contacts] for group in groups]
    isolated = reach(edges, sources)
    for active in connected:
        for a, b in zip(active, active[1:]):
            join(a, b)
    joined = reach(edges, sources)
    delivered = sum(not joined.isdisjoint(c) for c in connected)
    lost = [g[0] for g, c in zip(groups, connected) if not joined.isdisjoint(c) and isolated.isdisjoint(c)]
    points = [layout["fluid_ports"][i][:2] for i in members]
    x, y = zip(*points, *pipes)
    return dict(fluid=fluid, boxes=len(groups), active=sum(len(c) > 1 for c in connected),
                supplied=delivered, dependent=len(lost), lost=lost, length=length, bores=bores,
                bounds=[min(x), min(y), max(x), max(y)])


def shared_inlet(machine, fluid):
    db = rules()
    recipe = db["recipes"].get(machine.get("recipe"), {})
    kind = machine["name"]
    spec = db["machines"].get(kind, {})
    indices = [i for i, p in enumerate(spec.get("fluid_ports", [])) if p[0] == "input"]
    groups = recipe.get("shared_sockets", {}).get(kind, {}).get("input", [])
    inputs = [k for k in recipe.get("inputs", {}) if k in db["fluids"]]
    return any(k == fluid and sum(indices[j] in spec.get("bidirectional_ports", []) for j in group) >= 2
               for k, group in zip(inputs, groups))


def activity(case, fluid):
    """Count actual production on the monitored segments during the test window."""
    segments = {int(k) for k, item in case.get("fluid_segments", {}).items() if item == fluid}
    if not segments:
        return None
    recipients = [m for m in case.get("machines", []) if shared_inlet(m, fluid)]
    if not recipients or any("segments" not in m or "crafts" not in m for m in recipients):
        return None
    active = [m for m in recipients if not segments.isdisjoint(m["segments"])]
    return dict(machines=len(recipients), recorded=len(active),
                running=sum(m["crafts"] > 0 for m in active),
                blocked=sum(m["crafts"] == 0 and set(m.get("states", {})) == {"full_output"}
                            for m in active),
                segments=len({s for m in active for s in m["segments"] if s in segments}),
                shortage_ticks=sum(m.get("lacking", {}).get(fluid, 0) for m in active))
