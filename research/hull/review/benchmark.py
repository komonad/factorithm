"""Build a local gallery from paired runs and original game measurements."""
from collections import Counter
from itertools import combinations
import argparse
import hashlib
import json
from pathlib import Path

from build import HERE, WEB, common_cost, encoded, load, render


def digest(layout):
    return hashlib.sha256(layout["blueprint"].encode("ascii")).hexdigest()


def inputs(folder):
    source = load(folder / "job.json")
    for k in ("strict", "warmup", "seconds", "copies", "sample", "period"):
        source.pop(k, None)
    source.setdefault("seed", 0)
    return source


def dimensions(layout):
    points = [(x, y) for x, y, _, _, _, name, *_ in layout["layout"]["entities"]
              if name == "substation" or name.endswith("-electric-pole")]
    close = sum((x - u) ** 2 + (y - v) ** 2 <= 4 for (x, y), (u, v) in combinations(points, 2))
    stats = dict(layout["metrics"], cost_index=common_cost(layout["metrics"]), close_poles=close)
    return {k: stats[k] for k in ("area", "width", "height", "routing_tiles", "diagonal_wires", "close_poles",
                                   "poles", "cost_index", "belt_tiles", "pipe_tiles")}


def measurement(folder, sha, record):
    if not (folder / "measurement.json").is_file() or not (folder / "layout.json").is_file():
        return None
    report = load(folder / "measurement.json")
    if ((report["warmup"], report["seconds"], report["period"], report["version"]["base"]) !=
            (record["warmup_s"], record["window_s"], record["period_s"], record["game"])):
        return None
    case = next((v for v in report["cases"] if v["blueprint_sha256"] == sha), None)
    if case is None or digest(load(folder / "layout.json")) != sha:
        return None
    if report.get("levels") != record["levels"]:
        return None
    return dict(ok=bool(case["passed"] and report["passed"]), strict=case["strict_passed"],
                debt=sum(v["delivery"]["end_debt"] for v in case["outputs"]),
                late=sum(v["demand"]["late_ticks"] for v in case["outputs"]))


def process(spec, pairs):
    identifier = spec["id"]
    base = Path(spec["baseline"])
    current = Path(spec["current"])
    a = load(base / "layout.json")
    record = a["measurement"]
    if not a.get("verified") or digest(a) != record["blueprint_sha256"] or a["levels"] != record["levels"]:
        raise ValueError(f"Invalid baseline for {identifier}")
    row = dict(id=identifier, title=spec["title"], stage=spec["stage"], a=dimensions(a),
               period=record["period_s"], window=record["window_s"], status="running")
    if not (current / "layout.json").exists():
        if (current / "metrics.json").exists() and "error" in load(current / "metrics.json"):
            row.update(status="unsolved")
        return row
    b = load(current / "layout.json")
    if inputs(current) != inputs(base) or a["outputs_s"] != b["outputs_s"] or a["levels"] != b["levels"]:
        raise ValueError(f"Inputs differ for {identifier}")
    row.update(b=dimensions(b), status="checking")
    left = Path(spec["source"])
    right = Path(spec["result"])
    if digest(b) == digest(a):
        row.update(status="identical")
        right = left
    validation = measurement(right, digest(b), record)
    if validation is None:
        row.update(status="checking")
        return row
    row.update(validation)
    if not validation["ok"] or validation["late"] or validation["debt"]:
        row.update(status="failed")
    elif right != left:
        row.update(status="passed")
    original = measurement(left, digest(a), record)
    if original is None or not original["ok"] or original["late"] or original["debt"]:
        return row
    failed = row["status"] == "failed"
    if failed:
        case, = load(right / "measurement.json")["cases"]
        if case.get("errors") or not case.get("shortfalls"):
            return row
    key = "case-" + identifier
    row["link"] = "gallery.html#" + key
    pairs.append(dict(id=key, group="gallery", title=spec["title"], short="示例对比",
                      scope="自动生成", reference="版本基准", benchmark=True, edition=spec["title"],
                      category=spec["stage"], badge=spec["stage"], paths=[left, right], diagnostic=failed,
                      note="两次生成使用同一份示例配置。对比计入电网和地下跨度，排除测试接口。"))
    return row


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("manifest", type=Path)
    cli.add_argument("output", type=Path)
    args = cli.parse_args()
    plan = load(args.manifest)
    pairs = []
    cases = [process(row, pairs) for row in plan["cases"]]
    if len(set(row["id"] for row in cases)) != len(cases):
        raise ValueError("Duplicate example identifier")
    if pairs:
        render(pairs, args.output / "gallery.html", overview=True)
    snapshot = dict(cases=cases, version=plan["version"])
    payload = json.dumps(snapshot, ensure_ascii=False, separators=(",", ":")).replace("<", r"\u003c")
    page = (HERE / "summary.html").read_text("utf8").replace("__DATA__", payload)
    page = page.replace("__ICON__", encoded((WEB / "favicon.svg").read_bytes()))
    args.output.mkdir(parents=True, exist_ok=True)
    (args.output / "summary.html").write_text(page, "utf8")
    print(dict(Counter(c["status"] for c in cases)), "pairs", len(pairs))


if __name__ == "__main__":
    main()
