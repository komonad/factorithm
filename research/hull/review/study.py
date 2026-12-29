"""Build a fluid-box comparison from audited bundles and the placement trace."""
import argparse
import hashlib
import json
import zlib
from pathlib import Path
import re
from tempfile import TemporaryDirectory
from zipfile import ZIP_DEFLATED, ZipFile

from benchmark import digest
from build import HERE, ROOT, WEB, encoded, load, module
from channels import shared_boxes


def measurements(site):
    with ZipFile(site / "evidence.zip") as package:
        data = json.loads(package.read("comparison.json"))
    rows = data["rows"]
    return dict(count=len(rows),
                smaller=sum(r["b"]["area"] < r["a"]["area"] for r in rows),
                shorter=sum(r["b"]["routing_tiles"] < r["a"]["routing_tiles"] for r in rows),
                passed=[sum(r[k]["ok"] for r in rows) for k in "ab"],
                startup=sum(bool(r["b"].get("startup")) for r in rows),
                long_run=sum(bool(r["b"].get("commission")) for r in rows),
                selected=len(data.get("choices", [])), probe=data.get("probe"))


def panel(folder, spec, label, rules):
    root, key, fluid, direction = spec["site"], spec["id"], spec["fluid"], spec.get("direction", "input")
    with ZipFile(folder / root / "evidence.zip") as package:
        plan = json.loads(package.read("manifest.json"))
        data = json.loads(package.read("comparison.json"))
        row = next(v for v in data["rows"] if v["id"] == key)
        item = next(v for v in plan["cases"] if v["id"] == key)
        sides = []
        for side in "ab":
            stats = row[side]
            channel = next(c for c in stats["channels" if direction == "input" else "returns"]
                           if c["fluid"] == fluid)
            if channel["supplied"] != channel["boxes"]:
                raise ValueError(f"Incomplete reference network {key} {side}")
            path = item[side]["generation"]
            doc = json.loads(package.read(path + "/layout.json"))
            if digest(doc) != stats["sha"]:
                raise ValueError(f"Invalid blueprint digest in {key}")
            view = {k: doc[k] for k in ("layout", "ports", "processes")}
            physical = view["layout"]
            if "bidirectional_ports" not in physical:
                physical["fluid_boxes"] = shared_boxes(physical, rules)
                physical["bidirectional_ports"] = [i for group in physical["fluid_boxes"] for i in group]
            payload = encoded(zlib.compress(json.dumps(view, separators=(",", ":")).encode(), 9))
            sides.append(dict(title=data[side], plan=payload, flow=channel,
                              **{k: stats[k] for k in ("width", "height", "area", "routing_tiles",
                                                        "pipe_tiles", "belt_tiles", "turns", "ok", "strict")}))
    view = channel.get("view", "fluids")
    return dict(**spec, fluid_name=label[fluid], sides=sides, rate=row["title"],
                gallery=f"{root}/gallery.html?view={view}#{key}", window=row["window"])


def trials(path):
    rows = [json.loads(line) for line in path.read_text("utf-8-sig").splitlines() if line.startswith("{")]
    last = rows[-1]
    if last["step"] != last["steps"]:
        raise ValueError(f"Incomplete search trace in {path}")
    return dict(rounds=last["steps"], solved=last["solved"], unique=last["unique"],
                seconds=last["elapsed_ms"] / 1000, failures=last["failures"])


def placements(site, groups, records):
    observed = {entry["id"]: entry for entry in records}
    entities = 0
    count = 0
    for group in groups:
        folder = group["site"]
        with ZipFile(site / folder / "evidence.zip") as package:
            for row in json.loads(package.read("manifest.json"))["cases"]:
                key = row["id"]
                result = observed[f"{folder}-{key}"]
                suffix = "-verified" if "verified" in row else ""
                text = package.read(f"construction/{key}{suffix}.txt").strip()
                if (hashlib.sha256(text).hexdigest() != result["sha"] or result.get("fault")
                        or result["entries"] != result["revived"]):
                    raise ValueError(f"Construction import differs in {key}")
                entities += result["revived"]
                count += 1
    return dict(count=count, entities=entities)


def standalone(site, groups, overview, comparisons, records, path):
    with ZipFile(path, "w", compression=ZIP_DEFLATED) as dest:
        dest.writestr("index.html", overview)
        if records:
            dest.writestr("placement.json", json.dumps(records, ensure_ascii=False, indent=2))
        for group in groups:
            name = group["site"]
            source = site / name / "evidence.zip"
            dest.write(source, f"{name}/evidence.zip")
            with ZipFile(source) as package:
                summary = package.read("summary.html").decode()
                summary = summary.replace("<nav>", '<nav><a href="../index.html">管口总览</a>')
                summary = summary.replace("</nav>", '<a href="evidence.zip" download>原始资料</a></nav>')
                dest.writestr(f"{name}/summary.html", summary)
                dest.writestr(f"{name}/gallery.html", package.read("gallery.html"))
                for entry in package.namelist():
                    if entry.startswith("construction/") and entry.endswith(".txt"):
                        dest.writestr(f"construction/{name}/{Path(entry).name}", package.read(entry))
        source = (site / "banks.html").read_text("utf8")
        start = '<script id="model" type="application/json">'
        top, rest = source.split(start, 1)
        payload, bottom = rest.split("</script>", 1)
        model = json.loads(payload)
        model["pairs"] = [p for p in model["pairs"] if p["id"] in comparisons]
        model["catalog"] = "index.html"
        if {p["id"] for p in model["pairs"]} != set(comparisons):
            raise ValueError("Incomplete routing comparisons")
        top = re.sub(r'<a href="[^"]+" class="audit[^"]*">[^<]*</a>', "", top)
        top = top.replace("</header>", '<a class="audit" href="index.html">管口总览</a></header>')
        payload = json.dumps(model, ensure_ascii=False).replace("<", r"\u003c")
        dest.writestr("banks.html", top + start + payload + "</script>" + bottom)
        trace = (site / "nesting.html").read_text("utf8")
        trace = trace.replace('href="cascades/summary.html"', 'href="transfer/summary.html"')
        trace = trace.replace('href="summary.html"', 'href="index.html"')
        dest.writestr("nesting.html", trace)


def render(site, selection):
    files = selection.parent
    selection = load(selection)
    rules = load(ROOT / "resources/rules.json")
    labels = load(ROOT / "resources/labels.json")
    groups = [dict(**g, **measurements(site / g["site"])) for g in selection["groups"]]
    panels = [panel(site, row, labels, rules) for row in selection["views"]]
    source = (site / "nesting.html").read_text("utf8")
    trace = json.loads(source.split('<script id="trace" type="application/json">')[1].split("</script>")[0])
    model = dict(groups=groups, panels=panels, labels=labels, trace=trace["comparison"])
    if "search" in selection:
        model["search"] = []
        for task in selection["search"]:
            base, current = [files / folder for folder in task]
            job = load(current / "job.json")
            if load(base / "job.json") != job:
                raise ValueError("Search logs need matching jobs")
            model["search"].append(dict(target=next(iter(job["per_min"].values())),
                                        before=trials(base / "log"), after=trials(current / "log")))
    records = load(files / selection["imports"]) if "imports" in selection else []
    if records:
        model["imports"] = placements(site, groups, records)
    packed = json.dumps(model, ensure_ascii=False, separators=(",", ":")).replace("<", r"\u003c")
    page = (HERE / "study.html").read_text("utf8").replace("__MODEL__", packed)
    page = page.replace("__ICON__", encoded((WEB / "favicon.svg").read_bytes()))
    page = page.replace('"./preview.js"', f'"{module("preview.js")}"')
    if selection.get("comparisons"):
        with TemporaryDirectory(dir=site) as scratch:
            path = Path(scratch) / "pipes.zip"
            standalone(site, groups, page, selection["comparisons"], records, path)
            with ZipFile(path) as archive:
                if archive.testzip() is not None:
                    raise ValueError("Corrupt offline comparison")
            path.replace(site / path.name)
        page = page.replace("</nav>", '<a href="pipes.zip" download>下载离线资料</a></nav>')
    (site / "pipes.html").write_text(page, encoding="utf8")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("site", type=Path)
    parser.add_argument("selection", type=Path)
    args = parser.parse_args()
    render(args.site, args.selection)
