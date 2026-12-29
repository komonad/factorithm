"""Compare the physical bill and modeled research with Factorio technology prototypes."""
import argparse
import base64
import hashlib
import json
import zlib
from collections import Counter, defaultdict
from functools import lru_cache
from pathlib import Path


HERE = Path(__file__).resolve().parent
TEST_RIG = {"ee-infinity-loader", "ee-infinity-pipe", "ee-infinity-accumulator-primary-output"}


def read(path):
    return json.loads(Path(path).read_text(encoding="utf-8-sig"))


def boundaries(path=HERE / "supply.json"):
    policy = {}
    for group in read(path):
        kinds = ["harvest", "intermediates", "imports"]
        by_item = {item: k for k in kinds for item in group.get(k, [])}
        if len(by_item) != sum(len(group.get(k, [])) for k in kinds):
            raise ValueError(f"Ambiguous material source for {group['name']}")
        for key in group["cases"]:
            if key in policy:
                raise ValueError(f"Duplicate supply policy for {key}")
            policy[key] = {"name": group["name"], "sources": by_item}
    return policy


def supplied_items(bp):
    items = set()
    for entity in bp["entities"]:
        if entity["name"] == "ee-infinity-loader" and entity["type"] == "output":
            items.update(f["name"] for f in entity.get("filters", []))
        if entity["name"] == "ee-infinity-pipe":
            config = entity["infinity_settings"]
            if config["mode"] == "at-least":
                items.add(config["name"])
    return items


def profiles(path=HERE / "stages.json", supply=HERE / "supply.json"):
    groups = {}
    inputs = boundaries(supply)
    for group in read(path):
        for name in group["cases"]:
            if name in groups:
                raise ValueError(f"Duplicate stage for {name}")
            groups[name] = dict(group, supply=inputs[name])
    if set(inputs) != set(groups):
        raise ValueError("Supply policies and technology stages differ")
    return groups


class Research:
    def __init__(self, raw):
        self.technology = raw["technology"]
        self.natural = defaultdict(dict)
        for site, planet in raw.get("planet", {}).items():
            settings=planet.get("map_gen_settings", {}).get("autoplace_settings", {})
            for name in settings.get("entity", {}).get("settings", {}):
                src=raw["resource"].get(name, {}).get("minable", {})
                for result in src.get("results", []):
                    self.natural[site][result["name"]] = name
                if "result" in src:
                    self.natural[site][src["result"]] = name
            for name in settings.get("tile", {}).get("settings", {}):
                if fluid := raw["tile"].get(name, {}).get("fluid"):
                    self.natural[site][fluid] = "offshore-pump"
        self.recipes = raw["recipe"]
        self.unlocks = defaultdict(set)
        self.production = defaultdict(set)
        self.qualities = {}
        self.layers = {}
        self.items = {}
        self.hidden = {k for k, item in raw["item"].items() if item.get("hidden")}
        self.sources = defaultdict(set)
        for name, recipe in self.recipes.items():
            if not recipe.get("hidden"):
                for result in recipe.get("results", []):
                    self.sources[result["name"]].add(name)
        height = 1
        for name, tech in self.technology.items():
            for effect in tech.get("effects") or ():
                kind = effect["type"]
                if kind == "unlock-recipe":
                    self.unlocks[effect["recipe"]].add(name)
                elif kind == "unlock-quality":
                    self.qualities[effect["quality"]] = name
                elif kind == "change-recipe-productivity":
                    self.production[name].add(effect["recipe"])
        for name in ("stack-inserter", "transport-belt-capacity-1", "transport-belt-capacity-2"):
            if name not in self.technology:
                continue
            for effect in self.technology[name]["effects"]:
                if effect["type"] == "belt-stack-size-bonus":
                    height += effect["modifier"]
                    self.layers[height] = name
        for name, item in raw["item"].items():
            if item.get("place_result"):
                self.items[item["place_result"]] = name

    @lru_cache(maxsize=None)
    def closure(self, name):
        parents = self.technology[name].get("prerequisites") or ()
        return frozenset([name]).union(*(self.closure(k) for k in parents))

    def needs(self, nodes):
        packs, planets = set(), set()
        for key in nodes:
            if key.startswith("planet-discovery-"):
                planets.add(key.removeprefix("planet-discovery-"))
            spec = self.technology[key]
            for entry in spec.get("unit", {}).get("ingredients", []):
                item = entry[0] if isinstance(entry, list) else entry["name"]
                packs.add(item.removesuffix("-science-pack"))
        return packs, planets

    def recipe(self, name):
        if name not in self.recipes:
            return None
        recipe = self.recipes[name]
        if recipe.get("enabled", True):
            return [frozenset()]
        if recipe.get("hidden") and name.endswith("-recycling") and "recycling" in self.technology:
            return [self.closure("recycling")]
        techs = self.unlocks.get(name, ())
        return [self.closure(t) for t in sorted(techs)] or None

    def audit(self, layout, stage):
        bp = json.loads(zlib.decompress(base64.b64decode(layout["blueprint"][1:])))["blueprint"]
        equipment, installed = Counter(), Counter()
        quality, recipes = {"normal"}, set()
        for e in bp["entities"]:
            if e["name"] in TEST_RIG:
                continue
            equipment[self.items.get(e["name"], e["name"])] += 1
            quality.add(e.get("quality", "normal"))
            if e.get("recipe"):
                recipes.add(e["recipe"])
                quality.add(e.get("recipe_quality", "normal"))
            for slot in e.get("items") or ():
                part = slot["id"]
                installed[part["name"]] += sum(s.get("count", 1) for s in slot["items"]["in_inventory"])
                quality.add(part.get("quality", "normal"))
        recipes.update(p["recipe"] for p in layout["processes"])
        allowed = stage["packs"]
        extra_packs = lambda p: set() if allowed == "*" else p.difference(allowed)
        extra_planets = lambda p: set() if allowed == "*" else p.difference(stage.get("planets", []))
        assumptions, unknown, missing, techs = {}, [], {}, set()

        def require(key, choices):
            if not choices:
                unknown.append(key)
                return

            def rank(nodes):
                packs, planets = self.needs(nodes)
                return (len(extra_packs(packs)) + len(extra_planets(planets)), len(nodes))

            chosen = min(choices, key=rank)
            techs.update(chosen)
            a, b = self.needs(chosen)
            diff = extra_packs(a) | extra_planets(b)
            if diff:
                missing[key] = sorted(diff)

        def tech(key, name):
            require(key, [self.closure(name)] if name in self.technology else None)

        for kind, group in (("build", equipment), ("install", installed), ("craft", recipes)):
            for name in sorted(group):
                options = self.recipe(name)
                if kind != "craft" and not options:
                    options = [chain for src in sorted(self.sources[name])
                               for chain in self.recipe(src) or ()]
                require(kind + "/" + name, options)
        if bp.get("wires") and any(w[1] in (1, 2, 3, 4) for w in bp["wires"]):
            tech("build/circuit-network", "circuit-network")
        hidden = sorted(self.hidden.intersection(set(equipment) | set(installed)))
        if hidden:
            assumptions["hidden"] = hidden
        for e in bp["entities"]:
            if e["name"] == "constant-combinator":
                for bank in e.get("control_behavior", {}).get("sections", {}).get("sections", []):
                    for entry in bank.get("filters", []):
                        if entry.get("type") == "recipe":
                            require("selector/" + entry["name"], self.recipe(entry["name"]))
        for grade in sorted(quality - {"normal"}):
            tech("quality/" + grade, self.qualities.get(grade))
        if layout["surface"] != "nauvis":
            surface = layout["surface"]
            tech("surface/" + surface, "space-platform" if surface == "space-platform" else "planet-discovery-" + surface)
        origins, invalid = {}, []
        boundary = stage.get("supply")
        if boundary is not None:
            encoded = supplied_items(bp)
            declared = {p["item"] for p in layout["ports"] if p["role"] == "input"}
            if encoded != set(layout["inputs_s"]) or encoded != declared:
                raise ValueError("Inlet filters, flow balance and port manifest differ")
        for name in layout["inputs_s"]:
            natural=self.natural[layout["surface"]].get(name)
            if natural:
                origins[name]=natural
                if natural in ("fluorine-vent", "crude-oil", "sulfuric-acid-geyser", "lithium-brine"):
                    require("supply/" + name, self.recipe("pumpjack"))
                elif natural in ("offshore-pump", "tungsten-ore"):
                    source = "big-mining-drill" if natural=="tungsten-ore" else natural
                    require("supply/" + name, self.recipe(source))
            else:
                choices=[chain for src in sorted(self.sources[name]) if "barrel" not in src
                         for chain in self.recipe(src) or ()]
                origin = boundary["sources"].get(name) if boundary else None
                if boundary and origin is None:
                    invalid.append(name)
                origins[name] = origin or "processed"
                if layout["surface"] == "space-platform" and origin == "harvest":
                    choices = [chain for src in sorted(self.sources[name]) if "asteroid-crushing" in src
                               for chain in self.recipe(src) or ()]
                require("supply/" + name, choices)
        if invalid:
            assumptions["supply"] = sorted(invalid)
        for name, n in sorted(layout["levels"].items()):
            key = name + "-productivity"
            if n and self.production[key] & recipes:
                tech("bonus/" + name, key)
        if not stage.get("legendary") and quality != {"normal"}:
            assumptions["quality"] = sorted(quality - {"normal"})
        # Unspecified research uses the same limits as Job::parse. Ordinary
        # inserters receive an extra stack slot at the fourth belt layer.
        capacity = layout.get("inserter_capacity_level", 7)
        layers = layout.get("belt_stack_size", 4 if "stack-inserter" in self.technology else 1)
        if capacity:
            tech("model/capacity", f"inserter-capacity-bonus-{capacity}")
        if layers > 1:
            tech("model/layers", self.layers.get(layers))
        if capacity > stage.get("capacity", 7):
            assumptions["capacity"] = [capacity, stage["capacity"]]
        if layers > stage.get("layers", 4):
            assumptions["layers"] = [layers, stage["layers"]]
        packs, planets = self.needs(techs)
        # The external factory can select any permitted non-barrel source.
        # The blueprint does not describe its upstream transport network.
        ignition = (layout.get("heating") or {}).get("seed", 0)
        if text := layout.get("construction_blueprint"):
            ignition = verify_build(bp, text, layout["belts"])
        return dict(sha=hashlib.sha256(layout["blueprint"].encode()).hexdigest(),
                    stage=stage["name"], packs=sorted(packs), planets=sorted(planets),
                    equipment=equipment, installed=installed, quality=sorted(quality),
                    supply=layout["inputs_s"], production=layout["outputs_s"],
                    technologies=sorted(techs), origins=origins,
                    boundary=boundary["name"] if boundary else None,
                    ignition=ignition,
                    capacity=capacity, layers=layers, implicit="inserter_capacity_level" not in layout,
                    assumptions=assumptions, beyond=missing, unknown=unknown,
                    constraints=layout["search"].get("violations", []),
                    fits=not (missing or unknown or assumptions or layout["search"].get("violations")))


def heating_settings(row, built, fuels):
    """The physical belt draws heat and the first pickup needs cold-start fuel."""
    name = row["name"]
    if name == "heating-tower" and "items" not in row and "items" in built:
        request, = built["items"]
        fuel = request["id"]["name"]
        if fuel not in fuels or fuel not in {"coal", "solid-fuel", "rocket-fuel"}:
            raise ValueError("Invalid tower ignition item")
        limit = read(HERE.parents[2] / "resources/rules.json")["stack_sizes"][fuel]
        count = sum(v["count"] for v in request["items"]["in_inventory"])
        if not 0 < count <= 2 * limit:
            raise ValueError("Invalid tower ignition charge")
        slots = [dict(inventory=1, stack=i, count=min(limit, count - i * limit))
                 for i in range((count + limit - 1) // limit)]
        row["items"] = [dict(id=dict(name=fuel, quality="normal"), items=dict(in_inventory=slots))]
    if name == "burner-inserter" and "filters" not in row:
        control = row.get("control_behavior", {})
        condition = control.get("circuit_condition", {})
        if condition.get("first_signal") == {"type":"virtual", "name":"signal-T"}:
            degrees = built["control_behavior"]["circuit_condition"]["constant"]
            if not condition["constant"] <= degrees < 1000 or degrees % 10:
                raise ValueError("Invalid tower temperature")
            row["control_behavior"] = dict(control, circuit_condition=dict(condition, constant=degrees))


def verify_build(measured, text, belts):
    target=json.loads(zlib.decompress(base64.b64decode(text[1:])))["blueprint"]
    index, entities, wires = {}, [], []
    fuels = {f["name"] for e in measured["entities"] if e["name"] == "ee-infinity-loader"
             and e["type"] == "output" for f in e.get("filters", [])}
    for source in measured["entities"]:
        name=source["name"]
        if name=="ee-infinity-accumulator-primary-output":
            continue
        row=dict(source)
        if name in TEST_RIG:
            if name=="ee-infinity-pipe":
                row=dict(name="pipe",position=source["position"])
            else:
                role="input" if source["type"]=="output" else "output"
                tier=belts[role]["tier"]
                kind=("" if tier=="basic" else tier+"-")+"transport-belt"
                row=dict(name=kind,position=source["position"],direction=source.get("direction",0))
        if fuels and name in ("heating-tower", "burner-inserter"):
            heating_settings(row, target["entities"][len(entities)], fuels)
        index[source["entity_number"]]=row["entity_number"]=len(entities)+1
        entities.append(row)
    for a, c, b, d in measured.get("wires",[]):
        if a in index and b in index:
            wires.append([index[a],c,index[b],d])
        elif c!=5 or d!=5:
            raise ValueError("A circuit wire depends on a fixture")
    if entities!=target["entities"] or wires!=target.get("wires",[]):
        raise ValueError("Construction geometry differs from the measured factory")
    if any(e["name"] in TEST_RIG for e in target["entities"]):
        raise ValueError("Simulation equipment present in construction output")
    return sum(slot["count"] for e in entities if e["name"] == "heating-tower"
               for request in e.get("items", []) for slot in request["items"]["in_inventory"])


def inspect(raw, layouts, catalog, stages):
    policy = profiles(stages)
    ids = [entry["id"] for entry in read(catalog)]
    if set(policy) != set(ids) or len(ids) != len(policy):
        raise ValueError("Stage list and gallery differ")
    model = Research(read(raw))
    return {k: model.audit(read(layouts / k / "layout.json"), policy[k]) for k in ids}


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("prototypes", type=Path)
    cli.add_argument("layouts", type=Path)
    cli.add_argument("-o", "--output", type=Path, required=True)
    cli.add_argument("--gallery", type=Path, default=HERE.parents[2] / "web/gallery.json")
    cli.add_argument("--stages", type=Path, default=HERE / "stages.json")
    cli.add_argument("--check", action="store_true")
    args = cli.parse_args()
    cases = inspect(args.prototypes, args.layouts, args.gallery, args.stages)
    args.output.write_text(json.dumps(cases, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    failed = [k for k, v in cases.items() if not v["fits"]]
    print(f"{len(cases) - len(failed)} / {len(cases)} within stage")
    for key in failed:
        row = cases[key]
        print(key, list(row["beyond"]), row["assumptions"], row["unknown"], row["constraints"])
    if args.check and failed:
        raise SystemExit(1)


if __name__ == "__main__":
    main()
