"""Render a matched cohort and the independently enumerated local domains."""
import argparse
import base64
import zlib
import html
import json
from pathlib import Path
from audit import load, report, identity, dump, save

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]


def boundary(groups, data, keys):
    positions = {key: i for i, key in enumerate(keys)}
    visited = set()
    rows = []
    for source in groups:
        meta = load(source)
        members = set(meta["keys"])
        contested = set(meta["contested"])
        if len(members) != len(meta["keys"]) or not contested <= members or not members <= positions.keys():
            raise ValueError("The placement manifest does not match the cohort")
        visited.update(members)
        row = [meta["shrink"], meta["drift"], meta["parents"], len(members), len(contested)]
        for group in data:
            valid = {k for k in members if "area" in group["cases"][positions[k]]["result"]}
            row.extend([len(valid), len(valid & contested)])
        rows.append(row)
    if rows and len(visited) != len(keys):
        raise ValueError("Some placements are missing from the manifests")
    return rows


def build(jobs, before, after, spaces, out, *, versions="", witness="", related=None, windows=()):
    data = [report(r["cases"]) for r in [before, after]]
    keys = list(map(identity, jobs))
    if not jobs or any(keys != [r["key"] for r in group["cases"]] for group in data):
        raise ValueError("Candidate sets differ")
    labels = load(ROOT / "resources/labels.json")
    local = []
    for source in spaces:
        props = load(source)
        rows = [r for r in props["processes"] if "crosscheck" in r]
        refs = [r["crosscheck"] for r in rows]
        shared = [r["shared_crosscheck"] for r in rows if "shared_crosscheck" in r]
        transfers = []
        for pair in props.get("exchanges", []):
            if "crosscheck" not in pair:
                continue
            checks = pair["crosscheck"]
            transfers.append(dict(start=labels.get(pair["from"], pair["from"]),
                                  end=labels.get(pair["to"], pair["to"]),
                                  cargo=labels.get(pair["item"], pair["item"]),
                                  locations=pair["relative_placements"],
                                  long_only=pair["long_only"],
                                  arms=checks["pivots"]["reference"],
                                  automatic=checks["automatic"]["reference"],
                                  missing=sum(c["missing"] for c in checks.values()),
                                  extra=sum(c["extra"] for c in checks.values())))
        local.append(dict(name=source.stem, transfers=transfers, total=len(props["processes"]), audited=len(rows),
                          reference=sum(r["reference"] for r in refs),
                          missing=sum(r["missing"] for r in refs),
                          extra=sum(r["extra"] for r in refs),
                          families=len(props["common_output"]["families"]),
                          selections=props["common_output"].get("disjoint_sets"),
                          exposed=sum(c["reference"] for c in shared) if shared else None,
                          uncovered=sum(c["missing"]+c["extra"] for c in shared) if shared else None,
                          cuts=props["cut_positions"],
                          rows=[dict(name=labels.get(r["recipe"], r["recipe"]),
                                     checked=r.get("crosscheck"), stats=r.get("straight_faces"))
                                for r in props["processes"]]))
    def view(c):
        s = c["result"]
        return [c["stage"], c["conflicts"], s.get("width"), s.get("height"),
                s.get("routing_tiles"), s.get("manhattan_hull"), s.get("diagonal_wires"),
                c.get("reason"), s.get("error"), s.get("sha", "")[:12], s.get("reproduced")]

    cases = [[i, [w-2, h], view(a), view(b)]
             for i, (job, a, b) in enumerate(zip(jobs, *[r["cases"] for r in data]))
             for w, h in [job["floor"]["assignment"]["size"]]]
    # Preserve the real input for each downloadable counterexample. A common
    # prefix is stored once and shallow section patches retain explicit nulls.
    base = {}
    patches = [{} for _ in jobs]
    for k in sorted(set().union(*(j.keys() for j in jobs))):
        if all(k in j and j[k] == jobs[0].get(k) for j in jobs):
            base[k] = jobs[0][k]
        else:
            for j, patch in zip(jobs, patches):
                if k in j:
                    patch[k] = j[k]
    for k in ("floor", "design", "allocation"):
        if all(isinstance(p.get(k), dict) for p in patches):
            values = [p.pop(k) for p in patches]
            common = {t: v for t, v in values[0].items()
                      if all(t in x and x[t] == v for x in values)}
            base[k] = common
            for p, val in zip(patches, values):
                p[k] = {t: v for t, v in val.items() if t not in common}
    for job, patch in zip(jobs, patches):
        trial = dict(base)
        for k, v in patch.items():
            trial[k] = {**base[k], **v} if k in base else v
        if identity(trial) != identity(job):
            raise ValueError("Incomplete replay patch")
    model = dict(reference=local, cases=cases, base=base, patches=patches,
                 versions=versions, related=related, witness=witness, windows=boundary(windows, data, keys))
    text = (HERE / "audit.html").read_text(encoding="utf8")
    # Only publish inputs and results from this paired run. A sibling
    # comparison can have the same file names with different cohorts.
    out.parent.mkdir(exist_ok=True, parents=True)
    folder = out.stem + "-data"
    for name, value in zip(("candidates", "before", "after"), (jobs, before, after)):
        save(out.parent / folder / f"{name}.json.gz", value)
    contacts = '<a href="contacts.html">机械臂与钢箱实测</a>' if (out.parent / "contacts.html").exists() else ""
    folds = ('<a href="folds.html">联合收缩试验</a>'
             if out.name != "folds.html" and (out.parent / "folds.html").exists() else "")
    text = text.replace("__CONTACTS__", contacts).replace("__FOLDS__", folds)
    encoded = base64.b64encode(zlib.compress(dump(model).encode(), 6)).decode("ascii")
    text = (text.replace("__TITLE__", html.escape("求解空间检查"))
            .replace("__FOLDER__", html.escape(folder, quote=True)).replace("__MODEL__", encoded))
    out.write_text(text, encoding="utf8")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    for key in ["jobs", "before", "after"]:
        cli.add_argument(key, type=Path)
    cli.add_argument("--space", type=Path, nargs="*", default=[])
    cli.add_argument("--windows", type=Path, nargs="*", default=[])
    cli.add_argument("--versions", default="")
    cli.add_argument("--witness", default="")
    cli.add_argument("--related", nargs=2, metavar=("PATH", "LABEL"))
    cli.add_argument("-o", type=Path, required=True)
    args = cli.parse_args()
    build(*map(load, (args.jobs, args.before, args.after)), args.space, args.o,
          versions=args.versions, witness=args.witness, related=args.related, windows=args.windows)
