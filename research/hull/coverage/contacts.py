"""Render paired inventory and terminal-lane measurements from the native lab."""
import argparse
import hashlib
import itertools
import json
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
TIERS = [prefix + "transport-belt" for prefix in ("", "fast-", "express-", "turbo-")]
GRADES = ["normal", "uncommon", "rare", "epic", "legendary"]


def read_file(path):
    return json.loads(path.read_text(encoding="utf-8-sig"))


def check(report, name, arms):
    script = (ROOT / "engine/validation/lua" / (name + ".lua")).read_bytes()
    digests = [hashlib.sha256(v).hexdigest() for v in (script, script.replace(b"\r\n", b"\n"))]
    if report["control_sha256"] not in digests:
        raise ValueError("Control script differs from the recorded experiment")
    if report["warmup"] < 1 or report["seconds"] < 1:
        raise ValueError("Invalid observation window")
    if name == "relay_service":
        links = [(belt, d, None) for belt in TIERS for d in range(4)]
        links.extend([("steel-chest", 0, n) for n in (1, 2)])
        expected = set(itertools.product(arms, GRADES, (False, True), links))
    else:
        expected = set(itertools.product(arms, GRADES, TIERS, (1, 2), (1, 2, 3)))
    for case, result in zip(report["cases"], report["observations"], strict=True):
        if result["received"] <= 0:
            raise ValueError("No measured throughput")
        if name == "relay_service":
            key = case["arm"], case["quality"], case["bend"], (case["link"], case["flow"], case["open"])
        else:
            key = case["arm"], case["quality"], case["belt"], case["lane"], case["direction"]
        if key not in expected:
            raise ValueError(f"Missing or duplicate contact {key}")
        expected.remove(key)
    if expected:
        raise ValueError("Incomplete measurement grid")


def render(relay, transfer, output):
    labels = read_file(ROOT / "resources/labels.json")
    rules = read_file(ROOT / "resources/rules.json")
    arms = sorted(rules["inserters"])
    for key in ("dependencies", "version", "warmup", "seconds"):
        if relay[key] != transfer[key]:
            raise ValueError(f"Different measurement contexts for {key}")
    check(relay, "relay_service", arms)
    check(transfer, "belt_transfer", arms)
    model = dict(relay=relay, transfer=transfer, tiers=TIERS, grades=GRADES, arms=arms,
                 slots=rules["steel_chest_slots"],
                 labels={key: labels.get(key, key) for key in arms + TIERS + GRADES})
    template = (HERE / "contacts.html").read_text(encoding="utf8")
    payload = json.dumps(model, ensure_ascii=False, separators=(",", ":")).replace("<", r"\u003c")
    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_text(template.replace("__DATA__", payload), encoding="utf8")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("relay", type=Path)
    cli.add_argument("transfer", type=Path)
    cli.add_argument("-o", "--output", type=Path, required=True)
    args = cli.parse_args()
    render(read_file(args.relay), read_file(args.transfer), args.output)
