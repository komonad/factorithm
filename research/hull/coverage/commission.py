"""Fit external measurement supplies just outside a construction blueprint."""
import argparse
import base64
import hashlib
import json
import zlib
from pathlib import Path

from progression import TEST_RIG, read, verify_build


def decode(text):
    return json.loads(zlib.decompress(base64.b64decode(text[1:])))


def shield_adapters(units, start, radius, top, height):
    """Only measurement ports can receive additional lightning protection."""
    def point(entity):
        return entity["position"]["x"], entity["position"]["y"]

    rods = [point(e) for e in units[:start] if e["name"] == "lightning-rod"]

    def covered(x, y):
        return any((x - u) ** 2 + (y - v) ** 2 <= radius ** 2 for u, v in rods)

    if not all(covered(*point(e)) for e in units[:start]):
        raise ValueError("Construction blueprint lacks lightning coverage")
    limit = len(units)
    left = min(point(e)[0] for e in units[:start])
    for adapter in units[start:limit]:
        x, y = point(adapter)
        if covered(x, y):
            continue
        if adapter["name"] not in ("ee-infinity-loader", "ee-infinity-pipe"):
            raise ValueError("Only external measurement ports can extend the protected area")
        # Both outer columns are reserved for the input and output fixtures.
        row = min((top - 0.5, top + height + 0.5), key=lambda v: abs(v - y))
        pos = (x + (1 if x < left else -1), row)
        if 1 + (row - y) ** 2 > radius ** 2:
            # The build's port column contains only single-tile adapters.
            # The outer column of the measurement rig stays clear for loaders.
            occupied = {point(e) for e in units}
            sites = [(pos[0], y + sign * offset)
                     for offset in range(1, int(radius) + 1) for sign in (-1, 1)
                     if 1 + offset ** 2 <= radius ** 2]
            pos = next((p for p in sites if p not in occupied), None)
            if pos is None:
                raise ValueError("No free lightning rod site within reach of measurement port")
        rods.append(pos)
        units.append(dict(name="lightning-rod", entity_number=len(units) + 1,
                          position=dict(x=pos[0], y=pos[1])))
    return len(units) - limit


def commission(layout):
    original = decode(layout["blueprint"])["blueprint"]
    text = layout["construction_blueprint"]
    verify_build(original, text, layout["belts"])
    doc = decode(text)
    body = doc["blueprint"]
    units = body["entities"]
    wires = body.setdefault("wires", [])
    start = len(units)
    ids = {}
    fixed = iter(units[:start])
    pipes = list(layout["pipes"])
    for e in original["entities"]:
        name = e["name"]
        old = e["entity_number"]
        if name not in TEST_RIG:
            ids[old] = next(fixed)["entity_number"]
            continue
        position = dict(e["position"])
        if name != "ee-infinity-accumulator-primary-output":
            adapter = next(fixed)
            assert adapter["position"] == position
            if name == "ee-infinity-pipe":
                outlet = e["infinity_settings"]["mode"] == "at-most"
                material = e["infinity_settings"]["name"]
                pipes.append([int(position["x"] // 1) + (1 if outlet else -1),
                              int(position["y"] // 1), material])
            else:
                outlet = e["type"] == "input"
            position["x"] += 1 if outlet else -1
        ids[old] = len(units) + 1
        units.append(dict(e, entity_number=ids[old], position=position))
    for a, i, b, j in original.get("wires", []):
        if ids[a] > start or ids[b] > start:
            assert i == j == 5
            wires.append([ids[a], i, ids[b], j])
    assert next(fixed, None) is None
    rules = read(Path(__file__).resolve().parents[3] / "resources/rules.json")
    radius = rules["lightning"].get(layout["surface"])
    test_rods = 0
    if radius:
        first = original["entities"][0]["position"]
        top = first["y"] - layout["layout"]["entities"][0][1]
        test_rods = shield_adapters(units, start, radius, top, layout["layout"]["height"])
    encoded = "0" + base64.b64encode(zlib.compress(json.dumps(doc, ensure_ascii=False,
            separators=(",", ":")).encode())).decode()
    ports = [dict(p, x=p["x"] + (2 if p["role"] == "output" else 0)) for p in layout["ports"]]
    artifact = {k: layout[k] for k in (
        "surface", "belts", "quality", "modules", "processes", "levels", "inserter_capacity_level",
        "belt_stack_size", "outputs_s", "inputs_s", "initial_stock", "guards", "recyclers",
        "recovery", "recycle_s", "fluid_void_s", "orbit", "clear_asteroids") if k in layout}
    return dict(artifact, pipes=pipes, ports=ports, blueprint=encoded, adapter_rods=test_rods,
                commissioned_blueprint=text, construction_sha256=hashlib.sha256(text.encode("ascii")).hexdigest())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("dest", type=Path)
    args = parser.parse_args()
    data = commission(read(args.source / "layout.json"))
    args.dest.mkdir(exist_ok=True, parents=True)
    (args.dest / "layout.json").write_text(json.dumps(data), encoding="utf8")
    (args.dest / "blueprint.txt").write_text(data["blueprint"], encoding="ascii")


if __name__ == "__main__":
    main()
