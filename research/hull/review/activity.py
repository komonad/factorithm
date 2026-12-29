"""Map measured machine states to their physical layout and assigned roles."""

from collections import defaultdict
from hashlib import sha256


def bind(layout, installed, report):
    """Commissioned fixtures have a separate digest from the construction string."""
    case, = report["cases"]
    digest = sha256(installed["blueprint"].encode("ascii")).hexdigest()
    if digest != case["blueprint_sha256"] or report["levels"] != layout["levels"]:
        raise ValueError("Measurement settings do not match the tested blueprint")
    if installed["blueprint"] != layout["blueprint"]:
        expected = sha256(layout["construction_blueprint"].encode("ascii")).hexdigest()
        if installed.get("construction_sha256") != expected:
            raise ValueError("Commissioned blueprint does not match the construction string")
    return case


def translation(entities, machines):
    """Locate a single common offset, including repeated identical machines."""
    sites = defaultdict(set)
    for x, y, _, _, _, name, *_ in entities:
        sites[name].add((x, y))
    observed = {(m["name"], m["position"]["x"], m["position"]["y"]) for m in machines}
    if len(observed) != len(machines):
        raise ValueError("Duplicate machine position")
    name, x, y = min(observed, key=lambda q: len(sites[q[0]]))
    matches = [(u - x, v - y) for u, v in sites[name]
               if all((a + u - x, b + v - y) in sites[k] for k, a, b in observed)]
    if len(matches) != 1:
        raise ValueError("Ambiguous or incomplete machine positions")
    return matches[0]


def summarize(layout, case, seconds):
    machines = case.get("machines") or []
    if not machines:
        return []
    entities = layout["layout"]["entities"]
    offset_x, offset_y = translation(entities, machines)
    places = {(e[0], e[1], e[5]): i for i, e in enumerate(entities)}
    recovery = layout.get("recovery") or {}
    intakes = {(a["x"], a["y"]) for a in recovery.get("intakes", [])}
    fixed = {(a["x"], a["y"]): a["recipe"] for a in recovery.get("fixed", [])}
    rows = {}
    for machine in machines:
        pos = machine["position"]
        x, y = pos["x"] + offset_x, pos["y"] + offset_y
        i = places[x, y, machine["name"]]
        if i in rows:
            raise ValueError("Duplicate machine position")
        recipe = fixed.get((x, y)) or entities[i][6]
        if machine["name"] == "recycler" and not recipe:
            # The recipe read at the final tick only describes the last input item.
            recipe = "intake" if (x, y) in intakes else "return" if intakes else "mixed"
        states = machine.get("states") or {}
        if not states:
            continue
        if sum(states.values()) != 60 * seconds or any(t < 0 for t in states.values()):
            raise ValueError("Machine status ticks do not span the measurement window")
        completed = machine.get("completions") or {}
        rows[i] = dict(index=i, recipe=recipe or machine.get("recipe"), states=states,
                       crafts=machine["crafts"], speed=machine["speed"], towers=machine["beacons"],
                       changes=machine.get("changes", 0), mix=sorted(completed.items(), key=lambda pair: -pair[1]))
    return list(rows.values())


def output_hands(entities, case, seconds, origin=(0, 0)):
    """Pair delivery counts and extraction samples at the same arm base."""
    loc = {(e[0], e[1], e[5]): i for i, e in enumerate(entities)}
    ledgers = {}
    for machine in case.get("machines") or []:
        log = (machine.get("recovery") or {}).get("extraction")
        if log and log.get("activity"):
            position = machine["position"]
            if log["samples"] != seconds or log["ticks"] != 60 * seconds:
                raise ValueError("Extraction series has the wrong duration")
            ledgers[position["x"], position["y"]] = log
    result = []
    for hand in case.get("hands") or []:
        if hand.get("source_name") != "recycler" or not hand.get("source"):
            continue
        x, y = hand["position"]["x"], hand["position"]["y"]
        index = loc.get((x + origin[0], y + origin[1], hand["name"]))
        if index is None:
            continue
        row = dict(index=index, rate=hand["moved"] / seconds, cycles=hand["transfers"] / seconds,
                   items=hand["items"], held=hand["occupied_ticks"] / (60 * seconds))
        log = ledgers.get((hand["source"]["x"], hand["source"]["y"]))
        if log:
            options = [j for j, m in enumerate(log["activity"]) if m.get("center") == [x, y]]
            if not options:
                options = [j for j, counts in enumerate(log["counts"]) if counts.keys() & hand["items"].keys()]
            if len(options) == 1:
                data = log["activity"][options[0]]
                row.update(avg_stock=data["stock_sum"] / seconds, max_stock=data["stock_max"],
                           states={k: v / log["ticks"] for k, v in data["states"].items()})
        result.append(row)
    return result
