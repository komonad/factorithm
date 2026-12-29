"""Build a local, searchable schematic catalogue from a pinned checkout."""
import argparse
import base64
import collections
import gzip
import hashlib
import json
import os
from pathlib import Path
from urllib.parse import quote

from players import MACHINES, PIPES, REPO, REVISION, analyse, components, files, grid, hull, motifs

FEATURED = [
    "red_360_abucnasty", "design_hybrid_06_abucnasty", "design_01_undertow",
    "design_12_phlap", "automation-science-480-zepher24", "01_geist",
    "17_akaravortex", "22_warbaque", "design_14_abucnasty",
]


def family(name):
    if name in MACHINES:
        return "machine"
    if name == "beacon":
        return "beacon"
    if name in PIPES:
        return "pipe"
    if name.endswith(("belt", "loader", "splitter")):
        return "belt"
    if name.endswith("inserter"):
        return "arm"
    return "other"


def schematic(bp, valid):
    entities = bp.get("entities", [])
    owners, boxes, _ = grid(entities)
    if not owners:
        return None
    groups, edges = components(entities, owners, boxes)
    signatures = motifs(entities, boxes, groups, edges)
    left = min(x for x, _ in owners)
    top = min(y for _, y in owners)
    local = {k: i for i, k in enumerate(boxes)}
    equipment = []
    for i, (x, y, w, h) in boxes.items():
        e = entities[i]
        name = e["name"]
        equipment.append([x-left, y-top, w, h, family(name), name, e.get("recipe", ""),
                          e.get("direction", 0) // 4, e.get("type", ""), e.get("quality", "normal")])
    islands = []
    for signature, starts in sorted(signatures.items(), key=lambda s: (-len(s[1]), -len(s[0]), s[0])):
        machines = collections.Counter(v[3] or v[2] for v in signature if v[2] in MACHINES)
        width = max(x+equipment[local[owners[x+starts[0][0], y+starts[0][1]]]][2]
                    for x, y, *_ in signature)
        height = max(y+equipment[local[owners[x+starts[0][0], y+starts[0][1]]]][3]
                     for x, y, *_ in signature)
        islands.append({"units": machines, "w": width, "h": height,
                        "sites": sorted((x-left, y-top) for x,y in starts)})
    return {
        "w": max(x for x, _ in owners) - left + 1,
        "h": max(y for _, y in owners) - top + 1,
        "parts": equipment,
        "hands": [[local[u], local[i], local[v]] for u,i,v in edges],
        "hull": [[l-left, y-top, r-left] for l,y,r in hull(owners)] if valid else [],
        "islands": islands,
    }


def main():
    p = argparse.ArgumentParser()
    p.add_argument("checkout", type=Path)
    p.add_argument("-o", "--output", required=True, type=Path)
    args = p.parse_args()
    rows = []
    for path, index, bp, exchange in files(args.checkout, experiments=True):
        stats = analyse(bp)
        diagram = schematic(bp, not stats["exclusions"])
        name = Path(path).stem
        rel = os.path.relpath(args.checkout / path, args.output.parent).replace("\\", "/")
        digest = hashlib.sha256(exchange.encode()).hexdigest()
        key = digest[:14] + "".join(f"-{i}" for i in index)
        scope = path.split("/")[2] if path.startswith("competitions/") else "benchmarks"
        payload = json.dumps(diagram, ensure_ascii=False, separators=(",", ":")).encode()
        rows.append({
            "key": key, "name": name if name != "blueprints" else path.split("/")[1],
            "page": ".".join(str(t+1) for t in index), "label": bp.get("label", ""),
            "scope": scope, "source": f"{REPO}/blob/{REVISION}/{quote(path)}",
            "local": quote(rel), "stats": stats, "hash": digest,
            "rank": FEATURED.index(name) if name in FEATURED else len(FEATURED),
            "diagram": base64.b64encode(gzip.compress(payload, mtime=0)).decode(),
        })
    rows.sort(key=lambda r: (r["rank"], r["scope"], r["name"], r["page"]))
    if not rows:
        raise ValueError("No pages")
    template = Path(__file__).with_name("atlas.html").read_text("utf8")
    data = json.dumps(rows, ensure_ascii=False, separators=(",", ":")).replace("<", "\\u003c")
    args.output.write_text(template.replace("/*CATALOGUE*/[]", data), encoding="utf8")
    print(len(rows), "pages,", len({r["hash"] for r in rows}), "different exchange strings")


if __name__ == "__main__":
    main()
