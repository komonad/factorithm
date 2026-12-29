"""Build a portable review of technology requirements and game-tested candidates."""
import argparse
import hashlib
import json
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
sys.path.insert(0, str(HERE.parent / "coverage"))
from progression import Research, profiles, read
from build import common_cost
from commission import commission


def stats(layout):
    m = layout["metrics"]
    return dict(width=m["width"], height=m["height"], area=m["area"], wire=m["routing_tiles"],
                cost=common_cost(m), diagonal=m["diagonal_wires"], direct=m.get("direct", 0))


def verified(directory, key, model, stage, record):
    path = Path(directory)
    layout = read(path / "layout.json")
    test = read(path / "measurement.json")
    report = model.audit(layout, stage)
    case, = test["cases"]
    if not (test["passed"] and case["passed"] and report["fits"]
            and case["blueprint_sha256"] == report["sha"] and test["levels"] == layout["levels"]
            and test["version"]["base"] == record["game"]
            and test["period"] == record.get("period_s", 1)
            and test["warmup"] == record["warmup_s"] and test["seconds"] == record["window_s"]):
        raise ValueError(f"Evidence mismatch for {key}: {directory}")
    if "inserter_capacity_level" in layout:
        limits = case["environment"]["hand_limits"]
        if limits["level"] != report["capacity"] or limits["layers"] != report["layers"]:
            raise ValueError(f"Research mismatch in {key}")
    delivered = receipts(key, case, report, test["seconds"])
    return dict(report, surface=layout["surface"], seconds=test["seconds"], strict=test["strict_passed"], period=test["period"],
                delivered=delivered, metrics=stats(layout), build=layout.get("construction_blueprint"),
                feed=case.get("recovery", {}).get("feed_s"))


def receipts(key, case, report, seconds):
    delivered = {}
    for port in case["outputs"]:
        delivery = port["delivery"]
        if not delivery["passed"] or port["demand"]["late_ticks"] or delivery["end_debt"] > 1e-6:
            raise ValueError(f"Delivery missed for {key}")
        item = port["name"]
        delivered[item] = delivered.get(item, 0) + delivery["withdrawn"]
    for item, target in report["production"].items():
        if abs(delivered.get(item, 0) - target * seconds) > 1e-5:
            raise ValueError(f"Rate mismatch in {key}")
    if not delivered or set(delivered) != set(report["production"]):
        raise ValueError(f"Product ports differ for {key}")
    return delivered


def commissioned(item, key, report, record):
    path = Path(item["commission"])
    setup = commission(read(Path(item["path"]) / "layout.json"))
    actual = read(path / "layout.json")
    test = read(path / "measurement.json")
    case, = test["cases"]
    digest = hashlib.sha256(setup["blueprint"].encode("ascii")).hexdigest()
    stall = test.get("stall")
    if not (actual.pop("verified", False) and actual == setup
            and test["passed"] and case["passed"] and case["blueprint_sha256"] == digest
            and test["levels"] == setup["levels"] and test["version"]["base"] == record["game"]
            and test["seconds"] >= report["seconds"] and test["warmup"] >= 0
            and test["period"] == report["period"] and test["copies"] == 1
            and (not stall or 0 <= stall[0] < stall[1] < test["warmup"])):
        raise ValueError(f"Construction evidence mismatch for {key}")
    if "inserter_capacity_level" in setup:
        limits = case["environment"]["hand_limits"]
        if limits["level"] != report["capacity"] or limits["layers"] != report["layers"]:
            raise ValueError(f"Construction research mismatch for {key}")
    result = dict(seconds=test["seconds"], delivered=receipts(key, case, report, test["seconds"]),
                  stall=stall[1] - stall[0] if stall else 0, sha=setup["construction_sha256"])
    if setup["surface"] == "aquilo":
        heat = case["heating"]
        if heat["checked_ticks"] != 60 * test["seconds"] or heat["frozen_ticks"]:
            raise ValueError(f"Temperature check failed for {key}")
        result["minimum"] = heat["minimum_c"]
    return result


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("prototypes", type=Path)
    cli.add_argument("release", type=Path)
    cli.add_argument("manifest", type=Path)
    cli.add_argument("-o", "--output", required=True, type=Path)
    cli.add_argument("--placements", type=Path)
    cli.add_argument("--checked", type=Path)
    args = cli.parse_args()
    model = Research(read(args.prototypes))
    catalog = {s["id"]: s for s in read(ROOT / "web/gallery.json")}
    records = read(args.release / "measurements.json")
    published = read(ROOT / "web/measurements.json")
    current = read(args.manifest)
    stages = profiles()
    if not set(records) <= set(stages) or not set(current) <= set(stages):
        raise ValueError("Unknown stage or missing release measurement")
    rows, placements = [], []
    checked = {(r["id"], r["sha"]): r for r in read(args.checked)} if args.checked else {}
    args.output.parent.mkdir(exist_ok=True, parents=True)
    builds = args.output.parent / "construction"
    builds.mkdir(exist_ok=True)
    for key, stage in stages.items():
        entry = catalog[key]
        if entry.get("stage", stage["chapter"]) != stage["chapter"]:
            raise ValueError(f"Chapter mismatch for {key}")
        old = None
        if key in records:
            layout = read(args.release / key / "layout.json")
            old = model.audit(layout, stage)
            if old["sha"] != records[key]["blueprint_sha256"]:
                raise ValueError(f"Release blueprint mismatch in {key}")
            old.update(metrics=stats(layout))
        row = dict(id=key, title=entry["title"], chapter=stage["chapter"],
                   stage=stage["name"], old=old, focus=entry.get("focus", ""))
        if key in current:
            item = current[key]
            baseline = records.get(key) or published[key]
            new = verified(item["path"], key, model, stage, baseline)
            if old is None and new["sha"] != published[key]["blueprint_sha256"]:
                raise ValueError(f"New example mismatch in {key}")
            if old and old["production"] != new["production"]:
                raise ValueError(f"Target changed in {key}")
            if item.get("commission"):
                new["commission"] = commissioned(item, key, new, baseline)
            if build := new.pop("build"):
                dest = builds / (key + ".txt")
                dest.write_text(build, encoding="ascii")
                row["build"] = dest.relative_to(args.output.parent).as_posix()
                sha=hashlib.sha256(build.encode("ascii")).hexdigest()
                placement=dict(id=key, text=build, sha=sha, surface=new["surface"],
                               capacity=new["capacity"], layers=new["layers"],
                               technologies=new["technologies"])
                placements.append(placement)
                if (key, sha) in checked:
                    proof=checked[key, sha]
                    if proof["id"]!=key or proof["revived"]!=proof["entries"] or proof.get("fault"):
                        raise ValueError(f"Invalid construction record for {key}")
                    row["placed"]=proof["revived"]
            row.update(new=new, pair=item.get("pair"))
        rows.append(row)
    if args.placements:
        args.placements.write_text(json.dumps(placements,ensure_ascii=False),encoding="utf8")
    labels = read(ROOT / "resources/labels.json")
    names = set()
    for row in rows:
        for label in ("old", "new"):
            if report := row.get(label):
                for field in ("equipment", "installed", "supply", "production"):
                    names.update(report[field])
    payload = dict(rows=rows, labels={k: labels.get(k, k) for k in names})
    source = json.dumps(payload, ensure_ascii=False, separators=(",", ":")).replace("<", r"\u003c")
    template = (HERE / "stages.html").read_text(encoding="utf-8")
    args.output.write_text(template.replace("__DATA__", source), encoding="utf-8")
    print(f"{len(current)} measured / {len(rows)} profiles")


if __name__ == "__main__":
    main()
