"""Measure straight runs and backtracking from individual belt and hand positions."""

import argparse
import base64
import csv
import hashlib
import json
import math
import re
import sys
import urllib.request
import zlib
from pathlib import Path

from walk import metrics

HERE = Path(__file__).parent
TIERS = json.loads((HERE.parents[1] / "resources/rules.json").read_bytes())["belts"]
DIR = [(0, -1), (1, 0), (0, 1), (-1, 0)]


def pages(archive):
    if "blueprint" in archive:
        yield archive["blueprint"]
    for entry in archive.get("blueprint_book", {}).get("blueprints", []):
        yield from pages(entry)


def load_book(ref, folder, fetch):
    path = folder / (ref["key"] + ".txt")
    if path.exists():
        stored = path.read_bytes()
    elif fetch:
        request = urllib.request.Request(
            ref["source"], headers={"User-Agent": "Factorithm geometry study"}
        )
        with urllib.request.urlopen(request, timeout=30) as response:
            stored = response.read(4 << 20)
    else:
        raise FileNotFoundError(path)
    for raw in re.findall(rb"0e[A-Za-z0-9+/=]{60,}", stored):
        if hashlib.sha256(raw).hexdigest() == ref["sha256"]:
            if not path.exists():
                path.parent.mkdir(exist_ok=True, parents=True)
                path.write_bytes(raw)
            return list(pages(json.loads(zlib.decompress(base64.b64decode(raw[1:])))))
    raise ValueError(f"Unrecognized source digest for {ref['key']}")


def skeleton(bp):
    scale = 2 if bp["version"] >> 48 < 2 else 1
    entities = []
    belts = {}
    for e in bp["entities"]:
        k = e["name"]
        if not k.endswith(("inserter", "belt", "splitter")):
            continue
        pos = e["position"]
        x, y = math.floor(pos["x"]), math.floor(pos["y"])
        d = e.get("direction", 0) * scale
        if d not in (0, 4, 8, 12):
            raise ValueError(f"Non-orthogonal {k}")
        role = e.get("type", "")
        if k.endswith("belt"):
            belts[x, y] = (k, d, role)
        entities.append((x, y, 1, 1, d, k, "", "", role, "", []))
    links = []
    for (x, y), (k, d, role) in belts.items():
        if role != "input":
            continue
        tier = k.removesuffix("underground-belt").rstrip("-") or "basic"
        dx, dy = DIR[d // 4]
        for span in range(1, TIERS[tier]["reach"] + 1):
            u, v = x + span * dx, y + span * dy
            mate = belts.get((u, v))
            if not mate or mate[:2] != (k, d):
                continue
            if mate[2] == "output":
                links.append((x, y, u, v, False))
            break
    return {"layout": {"entities": entities, "links": links}}


def record(key, doc):
    v = doc["layout"]
    forks = sum(e[5].endswith("splitter") for e in v["entities"])
    length = 2 * forks + sum(e[5].endswith("belt") for e in v["entities"])
    length += sum(
        int(abs(x - u) + abs(y - w)) - 1
        for x, y, u, w, liquid in v["links"]
        if not liquid
    )
    total, peak, large = metrics(doc)
    return [
        key,
        length,
        forks,
        total,
        peak,
        large,
        round(100 * total / max(length, 1), 2),
    ]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cache", type=Path, default=Path("output/lowtech/references"))
    parser.add_argument("--fetch", action="store_true")
    parser.add_argument("layouts", type=Path, nargs="*")
    opts = parser.parse_args()
    writer = csv.writer(sys.stdout, lineterminator="\n")
    writer.writerow(
        [
            "id",
            "belt_tiles",
            "splitters",
            "backtrack",
            "worst",
            "runs_ge16",
            "backtrack_pct",
        ]
    )
    for ref in json.loads((HERE / "references.json").read_bytes()):
        book = load_book(ref, opts.cache, opts.fetch)
        for index in ref["indices"]:
            writer.writerow(record(f"{ref['key']}/{index}", skeleton(book[index])))
    for path in opts.layouts:
        writer.writerow(record(str(path), json.loads(path.read_bytes())))


if __name__ == "__main__":
    main()
