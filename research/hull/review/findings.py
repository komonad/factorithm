"""Build a compact, printable analysis of a measured benchmark and selected pairs."""
import argparse
from collections import defaultdict
from html import escape
from pathlib import Path

from benchmark import process
from build import HERE, ROOT, WEB, encoded, load, sample


def sketch(layout, metrics, poles, span):
    """Fit both plans to the same scale. A path per class keeps the SVG compact."""
    groups = defaultdict(list)
    cells = [v for v in layout["entities"] if not v[5].startswith("ee-infinity-")]
    x0 = min(x - w / 2 for x, _, w, *_ in cells)
    y0 = min(y - h / 2 for _, y, _, h, *_ in cells)
    for x, y, w, h, _, name, *_ in cells:
        kind = ("pole" if name in poles else "long" if name == "long-handed-inserter"
                else "arm" if name.endswith("inserter")
                else "line" if name.endswith(("belt", "splitter", "pipe", "to-ground")) else "machine")
        groups[kind].append(f"M{x-w/2-x0:g} {y-h/2-y0:g}h{w:g}v{h:g}h{-w:g}z")
    width, height = span
    edges = f'<rect x="0" y="0" width="{metrics["width"]}" height="{metrics["height"]}" fill="#e5ebf4"/>'
    shapes = "".join(f'<path class="{key}" d="{"".join(path)}"/>' for key, path in groups.items())
    return (f'<svg role="img" aria-label="{size(metrics)}" viewBox="0 0 {width} {height}" '
            f'xmlns="http://www.w3.org/2000/svg">{edges}{shapes}</svg>')


def size(m):
    return f'{m["width"]} × {m["height"]}'


def change(a, b):
    if a == b:
        return '<span>持平</span>'
    if not a:
        return f'<em>+{b:,}</em>'
    tag = "strong" if b < a else "em"
    return f'<{tag}>{(b / a - 1) * 100:+.1f}%</{tag}>'


def score(rows, key, title):
    left, right = [[r[side][key] for r in rows] for side in ("a", "b")]
    fewer = sum(a > b for a, b in zip(left, right))
    more = sum(a < b for a, b in zip(left, right))
    same = len(rows) - fewer - more
    bar = "".join(f'<i class="{c}" style="flex:{n}"></i>'
                  for c, n in zip(("fewer", "same", "more"), (fewer, same, more)))
    return (f'<tr><th>{title}</th><td><div class="bar">{bar}</div></td>'
            f'<td>{fewer}</td><td>{same}</td><td>{more}</td>'
            f'<td>{sum(left):,} → {sum(right):,}</td><td>{change(sum(left), sum(right))}</td></tr>')


def study(entry, selection, rules):
    machines, poles, slots = rules
    a, b = [sample(v, machines, poles, slots) for v in entry["paths"]]
    for k in ("target", "seconds", "period", "warmup", "game"):
        if a[k] != b[k]:
            raise ValueError(f"{entry['id']} differs on {k}")
    left, right = a["metrics"], b["metrics"]
    link = "index.html#" + escape(entry["id"], quote=True)
    names = [o["count"] for o in b["outputs"]]
    qty = (f"{len(names)} 种各 " if len(names) > 1 else "") + f"{names[0]:,.0f}"
    if len(set(names)) > 1:
        qty = " / ".join(f"{n:,.0f}" for n in names)
    name = escape(selection["title"])
    method = escape(selection["method"])
    line = f'<tr><th><a href="{link}">{name} ↗</a><small>{method}</small></th>'
    line += f'<td>{size(left)} → {size(right)}<small>{change(left["area"], right["area"])}</small></td>'
    for k in ("routing_tiles", "diagonal_wires", "poles"):
        x, y = left[k], right[k]
        line += f'<td>{x:,} → {y:,}<small>{change(x, y)}</small></td>'
    line += f'<td>{qty} 件<small>{b["seconds"] / 60:g} 分钟 · {b["period"]} 秒周期</small></td></tr>'
    return line, (a, b)


def report(plan, items, selection, output):
    examples = [process(r, []) for r in plan["cases"]]
    if len(examples) != len(set(r["id"] for r in examples)):
        raise ValueError("Duplicate benchmark row")
    rows = [r for r in examples if r["status"] in {"identical", "passed"}]
    if not rows:
        raise ValueError("No verified examples")
    totals = "".join(score(rows, *v) for v in (("area", "占地"), ("routing_tiles", "带管长度"),
                                             ("diagonal_wires", "斜线"), ("poles", "电杆与变电站")))
    failed = "、".join(escape(r["title"]) for r in examples if r not in rows)
    pending = "未计入汇总的示例有 " + failed + "。" if failed else "全部示例按时交付。"
    rules = (load(ROOT / "resources/base.json")["machines"], load(ROOT / "resources/poles.json"),
             load(ROOT / "resources/rules.json")["steel_chest_slots"])
    index = {item["id"]: item for item in items}
    studies = [study(index[s["id"]], s, rules) for s in selection["cases"]]
    pair = studies[0][1]
    span = [max(obj["metrics"][k] for obj in pair) for k in ("width", "height")]
    panels = []
    for data, title in zip(pair, selection["captions"], strict=True):
        m = data["metrics"]
        fig = sketch(data["layout"], m, rules[1], span)
        caption = (f'<b>{escape(title)} · {size(m)}</b>'
                   f'<div>{m["machines"]} 台机器 · {m["arms"]} 个机械臂，其中 {m["long"]} 个加长臂</div>')
        panels.append(f'<figure><figcaption>{caption}</figcaption>{fig}</figure>')
    stages = "".join(f'<div><b>{escape(k)}</b><p>{escape(v)}</p></div>' for k, v in selection["methods"])
    axial = sum(r["b"]["diagonal_wires"] == 0 for r in rows)
    page = (HERE / "findings.html").read_text("utf8")
    fields = dict(icon=encoded((WEB / "favicon.svg").read_bytes()), cohort=escape(plan["version"]),
                  passed=f"{len(rows)} / {len(examples)}", total=totals, panels="".join(panels), pending=pending,
                  studies="".join(row[0] for row in studies), methods=stages, axial=str(axial),
                  game=escape(pair[0]["game"]), caption=escape(selection["caption"]))
    for key, content in fields.items():
        page = page.replace("__" + key.upper() + "__", content)
    output.parent.mkdir(exist_ok=True, parents=True)
    output.write_text(page, "utf8")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    for key in ("manifest", "pairs", "selection", "output"):
        cli.add_argument(key, type=Path)
    args = cli.parse_args()
    report(load(args.manifest), load(args.pairs), load(args.selection), args.output)
