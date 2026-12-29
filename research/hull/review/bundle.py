"""Portable input jobs, measured runs and construction blueprints for a comparison."""
import base64
import csv
import io
import json
import re
import zlib
from copy import deepcopy
from hashlib import sha256
from pathlib import Path
from tempfile import TemporaryDirectory
from zipfile import ZIP_DEFLATED, ZipFile


def key(item):
    name = item["id"]
    if not re.fullmatch(r"[A-Za-z0-9_-]+", name):
        raise ValueError(f"Invalid archive identifier {name}")
    return name


def save_run(package, spec, prefix, use=None):
    source = Path(spec["generation"])
    game = Path(spec["archive"])
    locations = {"generation": prefix, "archive": f"{prefix}/game"}
    for name in ("job.json", "layout.json", "replay.json"):
        if name != "replay.json" or (source / name).is_file():
            package.write(source / name, f"{prefix}/{name}")
    if (source / "verification.json").is_file():
        package.write(source / "verification.json", f"{prefix}/verification.json")
    if "qualification" in spec:
        locations["qualification"] = f"{prefix}/qualification.json"
        package.write(spec["qualification"], locations["qualification"])
    for kind in ("archive", "startup", "commission"):
        if kind in spec:
            locations.setdefault(kind, f"{prefix}/{kind}")
            for name in ("layout.json", "measurement.json", "options.json"):
                package.write(Path(spec[kind]) / name, f"{locations[kind]}/{name}")
    spec.clear()
    spec.update(locations)
    if not use:
        return ""
    layout = json.loads((source / "layout.json").read_bytes())
    text = layout.get("construction_blueprint")
    if not text:
        return ""
    actual = json.loads((game / "layout.json").read_bytes())
    if actual.get("blueprint") != layout["blueprint"]:
        raise ValueError(f"Measurement differs from export for {prefix}")
    data = json.loads(zlib.decompress(base64.b64decode(text[1:])))["blueprint"]
    if any(e["name"].startswith("ee-infinity-") or e["name"].endswith("-valve")
           for e in data["entities"]):
        return ""
    package.writestr(f"construction/{use}.txt", text + "\n")
    return sha256(text.encode("ascii")).hexdigest()


def export(package, manifest, model, gallery, summary):
    plan = deepcopy(manifest)
    plan.pop("bundle", None)
    results = io.StringIO(newline="")
    writer = None
    for item, stats in zip(plan["cases"], model["rows"], strict=True):
        name = key(item)
        for side, folder in (("a", "baseline"), ("b", "current")):
            row = stats[side]
            use = name if side == "b" and row["usable"] else None
            digest = save_run(package, item[side], f"cases/{name}/{folder}", use)
            measures = {k: row[k] for k in ("width", "height", "area", "routing_tiles", "pipe_tiles",
                                             "belt_tiles", "poles", "beacons", "turns", "cost_index")}
            long_run = row.get("commission", {})
            record = dict(case=name, title=item["title"], build=plan[side], **measures,
                          window_seconds=stats["window"][1], period_seconds=stats["window"][2],
                          demand_passed=row["ok"], strict_passed=row["strict"],
                          startup_passed=row.get("startup", {}).get("passed"),
                          construction_demand=long_run.get("passed"), construction_strict=long_run.get("strict"),
                          fixture_sha256=row["sha"], construction_sha256=digest)
            if writer is None:
                writer = csv.DictWriter(results, fieldnames=list(record))
                writer.writeheader()
            writer.writerow(record)
        if "other_period" in item:
            for side in ("a", "b"):
                save_run(package, item["other_period"][side], f"controls/period/{name}/{side}")
        if "verified" in item:
            save_run(package, item["verified"], f"cases/{name}/verified", name + "-verified")
    for index, spec in enumerate(plan.get("merges", [])):
        save_run(package, spec, f"controls/merge/{index}")
    for trial in plan.get("objectives", []):
        for side in ("a", "b"):
            save_run(package, trial[side], f"controls/objective/{key(trial)}/{side}")
    for name, data in (("manifest", plan), ("comparison", model)):
        package.writestr(name + ".json", json.dumps(data, ensure_ascii=False, indent=2) + "\n")
    package.writestr("results.csv", results.getvalue().encode("utf-8-sig"))
    package.write(gallery, "gallery.html")
    package.writestr("summary.html", re.sub(r'<a href="\.\./[^"]+"[^>]*>[^<]+</a>', "", summary))
    package.writestr("说明.txt", """打开 summary.html 查看同参对比，点击场景查看并排蓝图。
construction 目录提供当前按需交付通过的普通施工蓝图。外部供料与供电另计。
cases 下的 baseline、current 分别保存两次生成的输入 job.json 和结果 layout.json。支持固定排布回放的任务还带有 replay.json。
game 保存实测蓝图、参数和原始记录。verified 保存游戏验收选中的候选及验证过程。startup 保存施工图接入普通接口的同窗复测，commission 保存施工图长测。外接测试设备不计入蓝图。
results.csv 为指标摘要。comparison.json 保存分项交付和连通性。controls 下的实验单独计量。
manifest.json 使用相对于解压目录的路径。
""")


def bundle(dest, manifest, model, summary):
    with TemporaryDirectory(dir=dest) as scratch:
        path = Path(scratch) / "evidence.zip"
        with ZipFile(path, "w", compression=ZIP_DEFLATED) as package:
            export(package, manifest, model, dest / "gallery.html", summary)
        with ZipFile(path) as package:
            if package.testzip() is not None:
                raise ValueError("Invalid comparison archive")
        path.replace(dest / path.name)
