"""Package measured blueprint pairs as a portable, self-contained viewer."""
import argparse
import base64
import hashlib
import json
import subprocess
from functools import lru_cache
import zlib
from pathlib import Path

from channels import inspect, shared_boxes
from activity import output_hands

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
WEB = ROOT / "web"


def load(path):
    return json.loads(path.read_text("utf-8-sig"))


@lru_cache(maxsize=1)
def price_table():
    return load(ROOT / "resources/prices.json")


def common_cost(metrics):
    """Compare bills from multiple generator versions at the same unit prices."""
    prices = price_table()
    total = 0
    for key, count in metrics["bill"].items():
        name, quality = key.split("@")
        total += prices["unit"].get(name, 1) * prices["quality"].get(quality, 1) * count
    return round(total, 4)


def encoded(data):
    return base64.b64encode(data).decode("ascii")


def module(name):
    source = (WEB / name).read_text(encoding="utf-8")
    for dep in ("materials.js", "tracks.js"):
        if f'"./{dep}"' in source:
            source = source.replace(f'"./{dep}"', f'"{module(dep)}"')
    return "data:text/javascript;base64," + encoded(source.encode("utf-8"))


def perimeter(layout):
    extents = [[layout["width"], 0] for _ in range(layout["height"])]
    for x, y, w, h, _, name, *_ in layout["entities"]:
        if name.startswith("ee-infinity-"):
            continue
        for row in range(int(y - h / 2), int(y + h / 2)):
            l, r = extents[row]
            extents[row] = [min(l, int(x - w / 2)), max(r, int(x + w / 2))]

    def sweep(seq):
        left, right = layout["width"], 0
        for l, r in seq:
            left, right = min(left, l), max(right, r)
            yield left, right

    below = list(sweep(reversed(extents)))[::-1]
    return [
        [y, max(l, a), min(r, b)]
        for y, ((l, r), (a, b)) in enumerate(zip(sweep(extents), below))
        if max(l, a) < min(r, b)
    ]


def electrical(layout, machines, poles):
    consumers = {"pump", "lightning-rod", "roboport", "beacon",
                 "decider-combinator", "arithmetic-combinator", "selector-combinator",
                 "ee-infinity-accumulator-primary-output"}
    sources, loads = [], []
    for i, e in enumerate(layout["entities"]):
        name = e[5]
        if name in poles:
            spec = poles[name][e[9] or "normal"]
            sources.append([i, spec["supply"], spec["reach"]])
        elif (name in consumers or (name.endswith("inserter") and name != "burner-inserter")
              or ((e[6] or name in machines) and not machines.get(name, {}).get("burner"))):
            loads.append(i)
    return dict(sources=sources, loads=loads)


def sample(folder, machines, poles, slots, diagnostic=False):
    path = Path(folder)
    data = load(path / "layout.json")
    report = load(path / "measurement.json")
    digest = hashlib.sha256(data["blueprint"].encode("ascii")).hexdigest()
    case, = [c for c in report["cases"] if c["blueprint_sha256"] == digest]
    verified = report["passed"] and case["passed"]
    if not verified and (not diagnostic or case.get("errors") or not case.get("shortfalls")):
        raise ValueError(f"Unverified layout {path}")
    layout = data["layout"]
    if "power" not in layout:
        layout["power"] = electrical(layout, machines, poles)
    spans = perimeter(layout)
    layout["hull_rows"] = spans
    area = sum(r - l for _, l, r in spans)
    m = data["metrics"]
    if m.get("manhattan_hull", area) != area:
        raise ValueError(f"Hull mismatch {path}")
    m["manhattan_hull"] = area
    metrics = {k: v for k, v in m.items() if isinstance(v, (int, float))}
    metrics["cost_index"] = common_cost(m)
    metrics["long"] = m["counts"].get("long-handed-inserter", 0)
    metrics["chests"] = m["counts"].get("steel-chest", 0)
    loads = [e[11] for e in layout["entities"] if e[6] and len(e) > 11 and e[11]]
    metrics["equipped"] = len(loads)
    metrics["installed_modules"] = sum(n for slots in loads for _, _, n in slots)
    outputs = [dict(item=e["name"], count=e["delivery"]["withdrawn"],
                    late=e["demand"]["late_ticks"], debt=e["delivery"]["end_debt"],
                    strict=e.get("strict_failures", 0)) for e in case["outputs"]]
    if any(o["debt"] or o["late"] for o in outputs):
        if not diagnostic:
            raise ValueError(f"Incomplete delivery {path}")
        verified = False
    raw = json.loads(zlib.decompress(base64.b64decode(data["blueprint"][1:])))["blueprint"]
    entities = raw["entities"]
    x0 = min(e["position"]["x"] for e in entities)
    y0 = min(e["position"]["y"] for e in entities)
    origin = [min(e[0] for e in layout["entities"]) - x0,
              min(e[1] for e in layout["entities"]) - y0]
    if "drains" not in layout:
        units = {(e[0], e[1]): i for i, e in enumerate(layout["entities"])}
        for e in entities:
            if not e.get("control_behavior", {}).get("set_recipe"):
                continue
            center = (e["position"]["x"] + origin[0], e["position"]["y"] + origin[1])
            if center not in units:
                continue
            i = units[center]
            _, _, w, h, *_ = layout["entities"][i]
            for pump in entities:
                if pump["name"] != "pump":
                    continue
                condition = pump.get("control_behavior", {}).get("circuit_condition", {})
                if condition.get("comparator") != ">":
                    continue
                dx, dy = ((0,-1), (1,0), (0,1), (-1,0))[pump.get("direction", 0)//4]
                px = pump["position"]["x"] + origin[0] + dx*1.5
                py = pump["position"]["y"] + origin[1] + dy*1.5
                if abs(px-center[0]) < w/2 and abs(py-center[1]) < h/2:
                    layout.setdefault("drains", {})[str(i)] = [condition["first_signal"]["name"], condition["constant"]]
    boxes = [[e["position"]["x"]+origin[0],e["position"]["y"]+origin[1],e.get("bar", slots)]
             for e in entities if e["name"]=="steel-chest"]
    record = dict(layout=layout, metrics=metrics, ports=data["ports"], processes=data["processes"],
                  blueprint=data["blueprint"], construction=data.get("construction_blueprint"),
                  blocked=any(e["name"].endswith("-valve") for e in entities),
                  capacity=data.get("inserter_capacity_level", 7), layers=data.get("belt_stack_size", 4), boxes=boxes, target=data["outputs_s"], inputs=data.get("inputs_s", {}), sha=digest,
                  game=report["version"]["base"], warmup=report["warmup"], seconds=report["seconds"],
                  period=report["period"], strict=case["strict_passed"], outputs=outputs, rate=case.get("recovery",{}).get("feed_s"))
    record["inlet"] = data.get("belts", {}).get("input")
    if data.get("heating") and not data["heating"].get("self_fueled") and record["construction"]:
        physical = json.loads(zlib.decompress(base64.b64decode(record["construction"][1:])))["blueprint"]
        record["unprimed"] = not any(e["name"] == "heating-tower" and e.get("items")
                                     for e in physical["entities"])
    recovery = data.get("recovery") or {}
    fixed = {(v["x"], v["y"]) for v in recovery.get("fixed", [])}
    intakes = {(v["x"], v["y"]) for v in recovery.get("intakes", [])}
    units = {(e[0], e[1], e[5]): i for i, e in enumerate(layout["entities"])}
    activity = []
    for machine in case.get("machines") or []:
        pos = machine.get("position")
        if not pos or "utilization" not in machine:
            continue
        coord = pos["x"], pos["y"]
        index = units.get((coord[0] + origin[0], coord[1] + origin[1], machine["name"]))
        if index is None:
            continue
        role = "production"
        if machine["name"] == "recycler" and recovery:
            point = tuple(layout["entities"][index][:2])
            if point not in fixed:
                role = "intake" if point in intakes else "return" if intakes else "mixed"
            elif machine.get("recipe") == recovery.get("feed", "") + "-recycling":
                role = "source"
            else:
                role = "secondary"
        states = [(ticks, name) for name, ticks in (machine.get("states") or {}).items()
                  if name != "working" and ticks > 0]
        ticks, reason = max(states, default=(0, ""))
        delay = sum(n for n, code in states if code in {"full_output", "waiting_for_space_in_destination"})
        activity.append([index, machine.get("utilization") or 0, machine.get("busy_fraction"),
                         role, reason, ticks / (60 * report["seconds"]), machine.get("crafts"),
                         delay / (60 * report["seconds"]) if machine.get("states") else None])
    if activity:
        record["activity"] = activity
    hands = output_hands(layout["entities"], case, report["seconds"], origin)
    if hands:
        record["output_hands"] = hands
    record["passed"] = verified
    if not verified:
        record["shortfalls"] = case["shortfalls"]
    return record


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("pairs", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    render(load(args.pairs), args.output)


def restart(folder, record):
    report = load(Path(folder) / "measurement.json")
    case, = [c for c in report["cases"] if c["blueprint_sha256"] == record["sha"]]
    start, release = report["stall"]
    duration = report["seconds"]
    wait = report["warmup"] - release
    if report["version"]["base"] != record["game"] or not (0 <= start < release and wait >= 0):
        raise ValueError(f"Invalid restart conditions {folder}")
    storage = case.get("storage") or []
    pressure = case.get("storage_pressure") or {}
    if record["boxes"]:
        if sorted(e["open"] for e in storage) != sorted(e[2] for e in record["boxes"]):
            raise ValueError(f"Storage limits differ {folder}")
        if pressure.get("samples") != (report["warmup"] + duration - start) * 60 + 1:
            raise ValueError(f"Incomplete storage time series {folder}")
    recovery = case.get("recovery") or {}
    outputs = case["outputs"]
    return dict(seconds=duration, delay=wait, stalled=release - start,
                passed=report["passed"] and case["passed"] and all(
                    not e["delivery"]["end_debt"] and not e["demand"]["late_ticks"] for e in outputs),
                counts=[[e["name"], e["delivery"]["withdrawn"]] for e in outputs],
                peak=pressure.get("peak"), release=pressure.get("at_release"),
                occupied=max((e["peak_slots"] for e in storage), default=0),
                limit=max((e["open"] for e in storage), default=0),
                mixed=recovery.get("mixed"), active=recovery.get("mixed_active"))


def pattern_report(executable, record):
    """Measure archived layouts with the same geometry implementation."""
    process = subprocess.run([executable, "inspect", "-"], input=record["blueprint"],
                             capture_output=True, text=True, encoding="utf8", check=True)
    info = json.loads(process.stdout)
    bp = json.loads(zlib.decompress(base64.b64decode(record["blueprint"][1:])))["blueprint"]
    offsets = set()
    for entity, (x, y, _, _, _, name, *_) in zip(bp["entities"], record["layout"]["entities"], strict=True):
        if entity["name"] != name:
            raise ValueError("Imported and rendered entities use different indices")
        offsets.add((x - entity["position"]["x"], y - entity["position"]["y"]))
    if len(offsets) != 1:
        raise ValueError("Imported and rendered entities use different origins")
    record["layout"]["pattern"] = info["pattern"]
    for k in ("pattern_score", "pattern_coverage", "pattern_alignment", "pattern_detail",
              "arm_symmetry", "mirrored_arms", "adjacent_arms"):
        record["metrics"][k] = info[k]


def render(items, output, overview=False, inspector=None):
    labels = load(ROOT / "resources/labels.json")
    rules = load(ROOT / "resources/rules.json")
    machines = load(ROOT / "resources/base.json")["machines"]
    poles = load(ROOT / "resources/poles.json")
    pairs = []
    for entry in items:
        item = dict(entry)
        a, b = [sample(p, machines, poles, rules["steel_chest_slots"], item.get("diagnostic", False))
                for p in item.pop("paths")]
        physical = item.pop("physical", (None, None))
        stalls = item.pop("stalls", (None, None))
        for entry_data, test, stall in zip((a, b), physical, stalls, strict=True):
            if inspector:
                pattern_report(inspector, entry_data)
            if stall:
                entry_data["restart"] = restart(stall, entry_data)
            if test:
                if not entry_data["construction"] or test["sha"] != hashlib.sha256(
                        entry_data["construction"].encode("ascii")).hexdigest():
                    raise ValueError(f"Commissioning digest differs in {item['id']}")
                entry_data["startup"] = test
            layout = entry_data["layout"]
            if "bidirectional_ports" not in layout:
                layout["fluid_boxes"] = shared_boxes(layout, rules)
                layout["bidirectional_ports"] = [i for group in layout["fluid_boxes"] for i in group]
            if layout.get("fluid_boxes"):
                entry_data["relays"] = [
                    dict(fluid=c["fluid"], boxes=c["boxes"], lost=c["lost"], outlet=not inlet)
                    for inlet, key in ((True, "inputs"), (False, "target"))
                    for c in inspect(layout, entry_data[key], inlet=inlet)
                    if c["supplied"] == c["boxes"]
                ]
        for field in ("target", "seconds", "warmup", "game", "period"):
            if a[field] != b[field]:
                raise ValueError(f"{field} differs in {item['id']}")
        payload = json.dumps([a, b], ensure_ascii=False, separators=(",", ":")).encode()
        pairs.append(dict(**item, data=encoded(zlib.compress(payload, 9))))
        print(item["id"], a["sha"][:8], b["sha"][:8])
    catalog = "summary.html" if overview or (output.parent / "summary.html").is_file() else None
    model = dict(catalog=catalog, pairs=pairs, labels=labels, hands=rules["inserters"], belts=rules["belts"], slots=rules["steel_chest_slots"])
    js = (HERE / "review.js").read_text(encoding="utf-8")
    js = js.replace('"./preview.js"', f'"{module("preview.js")}"')
    template = (HERE / "review.html").read_text(encoding="utf-8")
    audit = output.parent / "coverage/index.html"
    link = '<a href="coverage/index.html" class="audit">求解空间检查 ↗</a>' if audit.exists() else ""
    if (output.parent / "pipes.html").is_file():
        link = '<a href="pipes.html" class="audit">管口总览</a>' + link
    if (output.parent / "cascades/summary.html").is_file():
        link = '<a href="cascades/summary.html" class="audit">独立蓝板</a>' + link
    if (output.parent / "transfer/summary.html").is_file():
        link = '<a href="transfer/summary.html" class="audit">同参实测</a>' + link
    if (output.parent / "nesting.html").is_file() and output.stem == "banks":
        link = '<a href="nesting.html" class="audit">排布记录</a>' + link
    if (output.parent / "stages.html").is_file():
        link = '<a href="stages.html" class="audit">建造条件</a>' + link
    if (output.parent / "results.html").is_file():
        link = ('<div class="reference"><a href="results.html" class="audit findings">实验报告</a>'
                + link + '</div>')
    html = (template.replace("__AUDIT__", link).replace("__STYLE__", (HERE / "review.css").read_text(encoding="utf-8"))
            .replace("__ICON__", encoded((WEB / "favicon.svg").read_bytes()))
            .replace("__DATA__", json.dumps(model,ensure_ascii=False).replace("<", r"\u003c"))
            .replace("__SCRIPT__", js))
    output.parent.mkdir(parents=True,exist_ok=True)
    output.write_text(html, encoding="utf-8")


if __name__ == "__main__":
    main()
