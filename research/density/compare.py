"""Build a standalone synchronized viewer for pairs of measured layouts."""

import argparse
import base64
import json
from pathlib import Path

from measure import analyze, read

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]


def pack(path):
    doc = read(path)
    info = analyze(path)
    fields = (
        "blueprint",
        "ports",
        "processes",
        "recipe_materials",
        "layout",
        "levels",
        "outputs_s",
    )
    info["arm_pairs"] = doc["metrics"]["arm_pairs"]
    info["largest_void"] = doc["metrics"].get("largest_void")
    summary = path.with_name("summary.json")
    if summary.exists():
        record = read(summary)
        if record.get("hash") == info["sha256"]:
            info["elapsed"] = record.get("elapsed")
    return {k: doc.get(k) for k in fields if k in doc} | {"stats": info}


def bundle():
    modules = {}
    for name in ("materials", "tracks", "preview"):
        source = (ROOT / "web" / (name + ".js")).read_text(encoding="utf-8")
        if name == "preview":
            source = source.replace('"./materials.js"', '"materials"').replace(
                '"./tracks.js"', '"tracks"'
            )
            source += "\nexport {paint,fullPlan,layer};\n"
        modules[name] = (
            "data:text/javascript;base64," + base64.b64encode(source.encode()).decode()
        )
    return {"imports": modules}


def dumps(data):
    return json.dumps(data, ensure_ascii=False, separators=(",", ":")).replace(
        "<", "\\u003c"
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--pair",
        nargs=3,
        action="append",
        required=True,
        metavar=("NAME", "BASE", "CANDIDATE"),
    )
    parser.add_argument("-o", "--output", type=Path, required=True)
    parser.add_argument("--title", default="蓝图对比")
    parser.add_argument(
        "--labels", nargs=2, metavar=("LEFT", "RIGHT"), default=["原版", "候选"]
    )
    args = parser.parse_args()
    pairs = []
    for name, a, b in args.pair:
        left, right = [pack(Path(p)) for p in [a, b]]
        if left.get("outputs_s") != right.get("outputs_s") or left.get(
            "levels"
        ) != right.get("levels"):
            raise ValueError("mismatched order or research levels")
        pairs.append({"label": name, "docs": [left, right]})
    db = {
        "title": args.title,
        "names": args.labels,
        "pairs": pairs,
        "labels": read(ROOT / "resources/labels.json"),
    }
    html = (
        (HERE / "compare.html")
        .read_text(encoding="utf8")
        .replace("/*modules*/", dumps(bundle()))
        .replace("/*data*/", dumps(db))
    )
    args.output.parent.mkdir(exist_ok=True, parents=True)
    args.output.write_text(html, encoding="utf8", newline="\n")


if __name__ == "__main__":
    main()
