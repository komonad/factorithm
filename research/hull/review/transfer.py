"""Compare two generator builds against identical jobs and game windows."""
import argparse
import hashlib
import json
from pathlib import Path

from benchmark import digest, dimensions, inputs
from build import HERE, ROOT, WEB, encoded, load, render
from bundle import bundle
from channels import activity, inspect


def read_run(spec):
    folder, archive = Path(spec["generation"]), Path(spec["archive"])
    layout = load(folder / "layout.json")
    measured = load(archive / "layout.json")
    raw = load(archive / "measurement.json")
    sha = digest(layout)
    if digest(measured) != sha or layout["outputs_s"] != measured["outputs_s"]:
        raise ValueError(f"Archive differs from generation in {folder}")
    case, = [c for c in raw["cases"] if c["blueprint_sha256"] == sha]
    if case["errors"] or raw["levels"] != layout["levels"]:
        raise ValueError(f"Invalid measurement in {archive}")
    output = [dict(name=v["name"], debt=v["delivery"]["end_debt"], late=v["demand"]["late_ticks"],
                   taken=v["delivery"]["withdrawn"], low=v["minimum"], high=v["maximum"],
                   missed=v["strict_failures"], target=v["target"], cycle=v["delivery"]["passed"])
              for v in case["outputs"]]
    delivery = raw["passed"] and case["passed"] and not any(o["debt"] or o["late"] for o in output)
    stats = dimensions(layout)
    for k in ("splitters", "input_belts", "underground_pairs", "equipment_gaps", "largest_equipment_gap",
              "irregular_tiles", "non_routing_occupancy"):
        if k in layout["metrics"]:
            stats[k] = layout["metrics"][k]
    replay = layout.get("search", {}).get("replay") or {}
    rows = replay.get("floor", {}).get("parallel_rows") or {}
    stats.update(sha=sha, ok=delivery, strict=case["strict_passed"], output=output,
                 beacons=layout["metrics"]["beacons"], turns=layout["metrics"]["turns"],
                 pattern=layout["metrics"].get("longest_periodic_run"),
                 paired=rows.get("paired_return"),
                 flow=rows.get("through", (rows.get("nesting") or {}).get("through", "independent")),
                 channels=inspect(layout["layout"], layout.get("inputs_s", {})))
    if layout.get("heating"):
        stats["heat"] = layout["heating"]["pipes"]
        stats["solved"] = layout["search"]["solved"]
        stats["attempts"] = layout["search"]["attempts"]
        stats["returns"] = inspect(layout["layout"], layout["outputs_s"], inlet=False)
    for channel in stats["channels"]:
        channel["measured"] = activity(case, channel["fluid"])
    for phase in ("startup", "commission"):
        if phase not in spec:
            continue
        test = Path(spec[phase])
        placed = load(test / "layout.json")
        check = load(test / "measurement.json")
        source = hashlib.sha256(layout["construction_blueprint"].encode("ascii")).hexdigest()
        if placed["construction_sha256"] != source or placed["outputs_s"] != layout["outputs_s"]:
            raise ValueError(f"Construction digest or target differs in {test}")
        record, = [c for c in check["cases"] if c["blueprint_sha256"] == digest(placed)]
        if record["errors"] or check["levels"] != raw["levels"] or check["version"] != raw["version"]:
            raise ValueError(f"Construction settings differ in {test}")
        if phase == "startup" and any(check.get(k) != raw.get(k) for k in
                                      ("seconds", "warmup", "period", "stall", "copies", "strict")):
            raise ValueError(f"Interface checks require identical measurement windows in {test}")
        heat = record.get("heating") or {}
        timely = all(v["delivery"]["passed"] and not v["demand"]["late_ticks"]
                     and not v["delivery"]["end_debt"] for v in record["outputs"])
        stats[phase] = dict(seconds=check["seconds"], warmup=check["warmup"], period=check["period"],
            stall=check.get("stall"), sha=source, strict=check["strict_passed"],
            adapter_rods=placed.get("adapter_rods", 0),
            activity=activity(record, "sulfuric-acid"),
            passed=check["passed"] and record["passed"] and timely,
            seed=heat.get("seed"), ready_tick=heat.get("ready_tick"), frozen=heat.get("frozen_ticks"),
            minimum_c=heat.get("minimum_c"), ignition=heat.get("ignition"),
            replenished=(heat.get("supply") or {}).get("replenished"),
            outputs=[dict(item=v["name"], low=v["minimum"], high=v["maximum"], target=v["target"],
                          missed=v["strict_failures"], withdrawn=v["delivery"]["withdrawn"],
                          minimum=v["delivery"]["minimum_cycle_s"], cycle=v["delivery"]["passed"],
                          debt=v["delivery"]["end_debt"], late=v["demand"]["late_ticks"],
                          peak=v["demand"].get("max_debt")) for v in record["outputs"]])
    stats["usable"] = delivery and all(stats[k]["passed"] for k in ("startup", "commission") if k in stats)
    window = [raw["warmup"], raw["seconds"], raw["period"], raw["version"]["base"]]
    protocol = {k: raw.get(k) for k in ("levels", "version", "control_sha256", "dependencies",
                                           "copies", "stall", "strict", "activity", "arm_activity",
                                           "surface_activity", "warmup_policy")}
    return stats, (inputs(folder), layout["outputs_s"], protocol, window)


def merge_controls(trials):
    """Compare lane changes at the same machine positions and hand capacity."""
    variants, pairs, records = {}, [], []
    common = None
    for trial in trials:
        stats, (job, rate, protocol, window) = read_run(trial)
        shape = job["floor"]["parallel_rows"]
        swap = shape.pop("side_transfer")
        batch = 4 * shape.pop("stack_layers")
        layout = load(Path(trial["generation"]) / "layout.json")["layout"]
        anchors = sorted((x, y, d, name, recipe) for x, y, _, _, d, name, recipe, *_ in layout["entities"]
                         if recipe or name == "beacon")
        signature = job, rate, protocol, window, anchors, stats["width"], stats["height"]
        if common is None:
            common = signature
        if signature != common or (batch, swap) in variants:
            raise ValueError("Merge trials require matching production geometry and distinct settings")
        arms = {(x, y, d) for x, y, _, _, d, name, *_ in layout["entities"] if name == "stack-inserter"}
        variants[batch, swap] = (stats, Path(trial["archive"]), arms)
    if not variants:
        return pairs, records
    for batch in sorted({k for k, _ in variants}):
        a, src, left = variants[batch, False]
        b, dest, right = variants[batch, True]
        if len(left) != len(right):
            raise ValueError("Merge variants have different discharge hand counts")
        key = f"merge-{batch}"
        mid = [b["width"] / 2, b["height"] / 2]
        changed = len(left - right)
        pairs.append(dict(id=key, group="paired", short="合流实验", category="合流实验", benchmark=True,
                          title=f"每次抓取 {batch} 件", edition=f"抓取 {batch} 件", badge="出口合流",
                          reference="直行", scope="中段换边", paths=[src, dest],
                          diagnostic=not (a["ok"] and b["ok"]),
                          views=[dict(id="change", label="换边位置", center=[mid, mid], span=[24, 18], tunnels=True)],
                          note=f"两侧设备、塔位和抓取上限一致。右图调整 {changed} 个出料机械臂位置，改变上、下两条传送带汇合前的带道分配。"))
        records.append(dict(id=key, batch=batch, a=a, b=b, moved=changed, window=window))
    return pairs, records


def channel_views(a, b, labels, views):
    """Frame matching fluid boxes at the same scale on both plans."""
    left = {c["fluid"]: c for c in a["channels"]}
    for current in b["channels"]:
        fluid = current["fluid"]
        if fluid not in left:
            continue
        pair = [left[fluid], current]
        key = "acid" if fluid == "sulfuric-acid" else "fluid-" + fluid
        for c in pair:
            c.update(view=key, label=labels.get(fluid, fluid))
        if any(v["id"] == key for v in views):
            continue
        boxes = [c["bounds"] for c in pair]
        center = [[(l + r) / 2, (t + d) / 2] for l, t, r, d in boxes]
        width = max(r - l for l, _, r, _ in boxes) + 8
        height = max(d - t for _, t, _, d in boxes) + 8
        views.append(dict(id=key, label=current["label"] + "管网", span=[max(width, 14), max(height, 10)],
                          center=center, layer="pipes", tunnels=True))


def objective_controls(trials, labels):
    """Compare ranking policies with identical equipment and production targets."""
    pairs, records = [], []
    for trial in trials:
        a, (cfg_a, *test_a) = read_run(trial["a"])
        b, (cfg_b, *test_b) = read_run(trial["b"])
        first, second = cfg_a.pop("objective"), cfg_b.pop("objective")
        if cfg_a != cfg_b or first == second or test_a != test_b:
            raise ValueError("Only the ranking objective may differ in this comparison")

        def machines(spec):
            layout = load(Path(spec["generation"]) / "layout.json")
            return sorted((e[5], e[6], e[9]) for e in layout["layout"]["entities"] if e[6] or e[5] == "beacon")

        devices = machines(trial["a"])
        if devices != machines(trial["b"]):
            raise ValueError("Objective comparison requires matching machine and beacon counts")
        views = []
        channel_views(a, b, labels, views)
        key, title = trial["id"], trial["title"]
        records.append(dict(id=key, title=title, a=a, b=b, first=first, second=second, window=test_a[-1]))
        pairs.append(dict(id=key, group="paired", short="目标对比", category="目标对比", benchmark=True,
                          title=title, edition=title, badge="目标对比", reference=first, scope=second,
                          paths=[Path(trial[k]["archive"]) for k in ("a", "b")],
                          diagnostic=not (a["ok"] and b["ok"]), views=views,
                          note="两侧的配方、设备数量、科技、原料与测量窗口相同。只切换求解目标。"))
    return pairs, records


def verified_choices(cases, rows, labels):
    """Link the first measured candidate to the accepted layout in a verification log."""
    pairs, choices = [], []
    for item, row in zip(cases, rows, strict=True):
        if "verified" not in item:
            continue
        spec = item["verified"]
        selected, (job, *other) = read_run(spec)
        first, (base, *settings) = read_run(item["b"])
        for config in (base, job):
            config.pop("job", None)
            config.pop("native", None)
        if job != base or other != settings:
            raise ValueError(f"Verification conditions differ in {item['id']}")
        result = load(Path(spec["qualification"]) if "qualification" in spec else
                      Path(spec["generation"]) / "verification.json")
        runs, index = result["attempts"], result["selected"]
        if not (result["verified"] and selected["usable"] and isinstance(index, int)
                and 0 <= index < len(runs) and runs[0]["blueprint_sha256"] == first["sha"]
                and runs[index]["blueprint_sha256"] == selected["sha"]):
            raise ValueError(f"Verification trace differs in {item['id']}")
        if "qualification" in spec:
            for key, record in ((0, first), (index, selected)):
                if (runs[key]["construction_sha256"] != record["startup"]["sha"]
                        or runs[key]["startup"] != record["startup"]["passed"]):
                    raise ValueError(f"Construction verdict differs in {item['id']}")
        key = row["id"] + "-verified"
        views = list(item.get("views", []))
        channel_views(first, selected, labels, views)
        pairs.append(dict(id=key, group="paired", short="游戏验收", category="游戏验收", benchmark=True,
                          title=row["title"], edition=row["title"], badge="游戏验收",
                          reference="静态首选", scope="实测选中", diagnostic=not first["ok"], views=views,
                          physical=[first.get("startup"), selected.get("startup")],
                          paths=[Path(item[k]["archive"]) for k in ("b", "verified")],
                          note=f"同一输入和测量条件。游戏验收选中第 {index + 1} 个候选。"))
        choices.append(dict(id=key, case=row["id"], index=index + 1, chosen=selected,
                            products=[labels.get(o["name"], o["name"]) for o in selected["output"]]))
    return pairs, choices


def compare(manifest, dest, inspector=None):
    pairs, rows, periods = [], [], []
    labels = load(ROOT / "resources/labels.json")
    for item in manifest["cases"]:
        a, settings = read_run(item["a"])
        b, other = read_run(item["b"])
        if settings != other:
            raise ValueError(f"Job or game settings differ in {item['id']}")
        key = item["id"]
        if key in {r["id"] for r in rows}:
            raise ValueError(f"Duplicate id {key}")
        rows.append(dict(id=key, title=item["title"], section=item["section"], a=a, b=b,
                         window=settings[-1], job=settings[0], link=f"gallery.html#{key}"))
        pair = dict(id=key, group="paired", short="同参对比", category=item["section"], benchmark=True,
                    title=item["title"], edition=item["title"], badge=item["section"],
                    reference=manifest["a"], scope=manifest["b"],
                    paths=[Path(item[k]["archive"]) for k in ("a", "b")],
                    diagnostic=not (a["ok"] and b["ok"]),
                    physical=[a.get("startup"), b.get("startup")],
                    note="两侧使用相同原料、科技、产量目标和测量窗口。管带长度含地下跨度。")
        views = list(item.get("views", []))
        channel_views(a, b, labels, views)
        if views:
            pair["views"] = views
        pairs.append(pair)
        if "other_period" in item:
            record = dict(id=key, title=item["title"], link=f"gallery.html#{key}")
            for side, first in (("a", a), ("b", b)):
                check, (*same, window) = read_run(item["other_period"][side])
                if (check["sha"] != first["sha"] or same != list(settings[:-1])
                        or window[:2] + window[3:] != settings[-1][:2] + settings[-1][3:]
                        or window[2] == settings[-1][2] or record.get("window", window) != window):
                    raise ValueError(f"Only the measurement period may differ in {key}")
                record[side] = check
                record["window"] = window
            periods.append(record)
    probes, controls = merge_controls(manifest.get("merges", []))
    variants, policies = objective_controls(manifest.get("objectives", []), labels)
    extra, choices = verified_choices(manifest["cases"], rows, labels)
    render(pairs + probes + variants + extra, dest / "gallery.html", overview=True, inspector=inspector)
    payload = dict(a=manifest["a"], b=manifest["b"], rows=rows, probe=manifest.get("probe"),
                   controls=controls, policies=policies, choices=choices, periods=periods)
    page = (HERE / "transfer.html").read_text("utf8")
    if (dest.parent / "lab.html").is_file():
        page = page.replace('<small id="rules">', '<a href="../lab.html?view=iron#early-trio">入口与共带</a><small id="rules">')
    if (dest.parent / "pipes.html").is_file():
        page = page.replace("<b>Factorithm</b>", '<b>Factorithm</b><a href="../pipes.html">管口总览</a>')
    if (dest.parent / "current/summary.html").exists() or dest.name == "current":
        page = page.replace('<small id="rules">', '<a href="../current/summary.html">当前样例</a><small id="rules">')
    if (dest.parent / "thermal/summary.html").exists() or dest.name == "thermal":
        page = page.replace('<small id="rules">', '<a href="../thermal/summary.html#heat">玄冥星</a><small id="rules">')
    if (dest.parent / "extended/summary.html").exists() or dest.name == "extended":
        page = page.replace('<small id="rules">', '<a href="../extended/summary.html">其他电磁配方</a><small id="rules">')
    page = page.replace("__ICON__", encoded((WEB / "favicon.svg").read_bytes()))
    content = json.dumps(payload, ensure_ascii=False, separators=(",", ":")).replace("<", r"\u003c")
    page = page.replace("__DATA__", content)
    if manifest.get("bundle"):
        bundle(dest, manifest, payload, page)
        page = page.replace("</nav>", '<a download href="evidence.zip">下载离线资料</a></nav>', 1)
    (dest / "summary.html").write_text(page, "utf8")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("manifest", type=Path)
    cli.add_argument("output", type=Path)
    cli.add_argument("--inspector", type=Path)
    args = cli.parse_args()
    compare(load(args.manifest), args.output, args.inspector)
