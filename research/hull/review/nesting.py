"""Build an offline placement and routing audit from generator progress records."""
import argparse
import hashlib
import json
from pathlib import Path


def load(path):
    return json.loads(path.read_text(encoding="utf-8-sig"))


def snapshot(path, validation):
    data = load(path / "layout.json")
    layout = data["metrics"]
    progress = []
    for line in (path / "log").read_text("utf-8-sig").splitlines():
        if not line.startswith("{"):
            continue
        item = json.loads(line).get("adaptive", {}).get("parallel_rows")
        if item and item.get("routes"):
            progress.append(item)
    if not progress:
        raise ValueError("No placement trace in generator progress")
    if validation:
        other = load(validation / "layout.json")
        if other["blueprint"] != data["blueprint"]:
            raise ValueError("Measurement and generation differ")
        measure = load(validation / "measurement.json")
        game = dict(version=measure["version"]["base"], seconds=measure["seconds"],
                    passed=measure["passed"], strict=measure["strict_passed"])
    else:
        game = None
    job = load(path / "job.json")
    replay = data.get("search", {}).get("replay", {})
    spec = replay.get("floor", {}).get("parallel_rows", {})
    power = replay.get("power", job.get("power", {}))
    matches = []
    for batch in progress:
        for row in batch["routes"]:
            form = row.get("form", {})
            if row.get("area") != layout["area"] or not spec:
                continue
            if row.get("placement") != spec.get("nesting"):
                continue
            if form and any(form.get(key) != spec.get(field) for key, field in (
                ("inset", "reverse"), ("paired_feeds", "dual_side_feed"),
                ("capacity_reserve_percent", "capacity_reserve_percent")
            )):
                continue
            if "through" in form and form["through"] != spec.get("through", "independent"):
                continue
            if "paired_return" in form and form["paired_return"] != spec.get("paired_return", False):
                continue
            if any(row.get(k, layout[k]) != layout[k] for k in ("routing_tiles", "poles", "turns")):
                continue
            if form.get("power", power) == power:
                matches.append(row)
    if len(matches) == 1:
        matches[0]["selected"] = True
    return dict(records=progress, job=job,
                result={k: layout.get(k) for k in ("width", "height", "area", "non_routing_occupancy",
                                                   "routing_tiles", "pipe_tiles", "cost_index", "parallel", "beacons",
                                                   "longest_periodic_run", "beacon_periodic_sites", "underground_pairs")},
                game=game, sha=hashlib.sha256(data["blueprint"].encode("ascii")).hexdigest())


def population(state):
    routes = [r for record in state["records"] for r in record["routes"]]
    feasible = [r for r in routes if r.get("area")]

    def positions(items):
        return len({tuple(map(tuple, r["placement"]["offsets"])) for r in items
                    if r.get("placement", {}).get("offsets")})

    winner = state["result"]
    return dict(attempts=len(routes), feasible=len(feasible), positions=positions(routes),
                connected=positions(feasible), width=winner["width"], height=winner["height"],
                routing=winner["routing_tiles"], occupancy=winner["non_routing_occupancy"])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--validation", type=Path)
    parser.add_argument("--pair")
    parser.add_argument("--baseline", type=Path)
    args = parser.parse_args()
    data = snapshot(args.source, args.validation)
    data["pair"] = args.pair
    if args.baseline:
        base = snapshot(args.baseline, None)
        if base["job"] != data["job"]:
            raise ValueError("Comparison requires equal input jobs")
        data["comparison"] = [population(base), population(data)]
    template = Path(__file__).with_suffix(".html").read_text("utf8")
    raw = json.dumps(data, ensure_ascii=False, separators=(",", ":")).replace("<", r"\u003c")
    args.output.write_text(template.replace("__TRACE__", raw), "utf8")


if __name__ == "__main__":
    main()
