// Check the built artifacts, including the engine actually loaded by browsers.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync, readdirSync } from "node:fs";
import { gunzipSync, inflateSync } from "node:zlib";
import { pipeFace } from "../web/tracks.js";
import { recyclerDrop } from "../web/preview.js";

const site = "dist/web/";
const read = (path) => readFileSync(site + path, "utf8");
const manifest = JSON.parse(read("version.json"));
const rules = JSON.parse(readFileSync("resources/rules.json", "utf8"));
const producers = new Set(Object.keys(rules.machines));
const { devices } = JSON.parse(readFileSync("resources/nodes.json", "utf8"));
const producingDevices = new Set([
  "mining-drill", "offshore-pump", "lab", "rocket-silo", "generator", "boiler",
  "reactor", "solar-panel", "accumulator", "fusion-generator", "fusion-reactor",
]);
const cargo = readFileSync("Cargo.toml", "utf8");
const version = cargo.match(/^version\s*=\s*"([^"]+)"/m)?.[1];
assert.ok(version);
assert.equal(manifest.version, version);
assert.equal(manifest.releases[0].version, version);
assert.equal(manifest.offline, `Factorithm-${version}.html`);

const wasm = readFileSync(site + "fbg.wasm");
assert.equal(createHash("sha256").update(wasm).digest("hex"), manifest.wasm_sha256);
const { instance } = await WebAssembly.instantiate(wasm, { env: { fbg_event() {} } });
const api = instance.exports;
const n = api.fbg_run(0);
const catalog = JSON.parse(new TextDecoder().decode(new Uint8Array(api.memory.buffer, api.fbg_output(), n)));
assert.equal(catalog.generator_version, version);
assert.equal(catalog.version, manifest.game_version);

const enrichment = JSON.parse(readFileSync("examples/kovarex.json", "utf8"));
for (const objective of ["balanced", "area"]) {
  const input = Buffer.from(JSON.stringify({ ...enrichment, objective, attempts: 1 }));
  const start = api.fbg_alloc(input.length);
  assert.ok(start);
  new Uint8Array(api.memory.buffer, start, input.length).set(input);
  const length = api.fbg_run(2);
  const bytes = new Uint8Array(api.memory.buffer, api.fbg_output(), length);
  const result = JSON.parse(new TextDecoder().decode(bytes));
  assert.deepEqual(result.inputs_s, { "uranium-238": 2 }, result.error);
  assert.deepEqual(result.outputs_s, { "uranium-235": 1 });
  const machines = result.metrics.machines;
  assert.ok(machines > 0);
  assert.deepEqual(result.initial_stock, {
    recipe: "kovarex-enrichment-process", item: "uranium-235", per_machine: 40,
    machines, total: 40 * machines,
  });
}

const html = read("index.html");
const standalone = read(manifest.offline);
const license = readFileSync("LICENSE", "utf8").trim();
assert.ok(standalone === readFileSync("dist/Factorithm.html", "utf8"));
for (const page of [html, standalone]) {
  assert.ok(page.includes(license));
  assert.ok(page.includes(`data-version="${version}"`));
  assert.ok(!page.includes("__FBG_"));
  for (const release of manifest.releases) {
    assert.ok(page.includes(`v${release.version}</strong>`));
  }
}
assert.ok(html.includes(`href="./${manifest.offline}"`));
assert.ok(!standalone.includes(`href="./${manifest.offline}"`));
const data = standalone.split("<script>globalThis.fbgBundle=")[1].split("</script>")[0];
const bundle = JSON.parse(data);
assert.equal(bundle.wasmBytes, wasm.byteLength);
assert.ok(gunzipSync(Buffer.from(bundle.wasmGzip, "base64")).equals(wasm));
assert.deepEqual(bundle.network, JSON.parse(read("network.json")));
const examples = JSON.parse(read("examples.json"));
const gallery = JSON.parse(readFileSync("web/gallery.json", "utf8"));
const visible = examples.filter(entry => !entry.hidden);
assert.deepEqual(visible.map(e => e.id), gallery.map(e => e.id));
const ice = visible.filter(({ config }) => config.surface === "aquilo");
for (const [stage, item] of [["玄冥", "ice-platform"], ["玄冥", "cryogenic-science-pack"], ["传说", "cryogenic-science-pack"]]) {
  assert.ok(ice.some((entry) => entry.stage === stage && entry.result.outputs_s[item] > 0),
    `aquilo · ${stage} · ${item}`);
}
// Reconstruct thermal connectivity and the first material crossing
// from the exchange string after test fixtures have been removed.
for (const { id, result, config } of ice) {
  const { metrics: m, ports, heating, construction_blueprint: code } = result;
  if (config.constraints?.heat_network !== "perimeter" && !m.heat_perimeter) continue;
  assert.equal(heating.networks, 1, id);
  const { entities } = JSON.parse(inflateSync(Buffer.from(code.slice(1), "base64"))).blueprint;
  const heat = entities.filter(e => ["heating-tower", "heat-pipe"].includes(e.name));
  const bounds = new Map(), links = new Map();
  const key = (x, y) => x + "," + y;
  for (const e of heat) {
    const { x, y } = e.position, r = e.name === "heat-pipe" ? 0 : 1;
    for (let i = -r; i <= r; i++) {
      for (let j = -r; j <= r; j++) {
        const tile = key(x + i, y + j);
        assert.ok(!bounds.has(tile), id + " · " + tile);
        bounds.set(tile, e);
      }
    }
    links.set(e, new Set());
  }
  assert.equal(bounds.size, m.thermal_tiles, id);
  const sides = [[0, -1], [1, 0], [0, 1], [-1, 0]];
  function socket(e, x, y, dir) {
    return e.name === "heat-pipe" || rules.thermal.ports.some(([dx, dy, d]) =>
      d === dir * 4 && e.position.x + dx === x && e.position.y + dy === y);
  }
  for (const [tile, e] of bounds) {
    const [x, y] = tile.split(",").map(Number);
    sides.forEach(([dx, dy], dir) => {
      const other = bounds.get(key(x + dx, y + dy));
      if (other && other !== e && socket(e, x, y, dir) && socket(other, x + dx, y + dy, dir ^ 2)) {
        links.get(e).add(other);
      }
    });
  }
  const reached = new Set([heat[0]]);
  for (const node of reached) for (const next of links.get(node)) reached.add(next);
  assert.equal(reached.size, heat.length, id);
  const floor = [...bounds.keys()].map(p => p.split(",").map(Number));
  const x = floor.map(p => p[0]), y = floor.map(p => p[1]);
  const left = Math.min(...x), right = Math.max(...x), top = Math.min(...y), bottom = Math.max(...y);
  assert.deepEqual([right - left + 1, bottom - top + 1], [m.heat_frame_width, m.heat_frame_height], id);
  const edge = floor.filter(([i, j]) => i === left || i === right || j === top || j === bottom);
  assert.equal(edge.length, 2 * (right - left + bottom - top), id);
  const towers = edge.filter(([i, j]) => bounds.get(key(i, j)).name === "heating-tower").length;
  const pipes = heat.filter(e => e.name === "heat-pipe");
  assert.equal(m.perimeter_tower_tiles, towers, id);
  assert.equal(m.perimeter_heat_pipes, edge.length - towers, id);
  assert.equal(m.interior_heat_pipes, pipes.length - m.perimeter_heat_pipes, id);
  for (const [i, j] of edge) {
    const e = bounds.get(key(i, j));
    if (e.name === "heat-pipe") continue;
    for (const [dx, dy] of sides) {
      const u = i + dx, v = j + dy;
      if (u !== left && u !== right && v !== top && v !== bottom) continue;
      const q = bounds.get(key(u, v));
      if (!q || q === e) continue;
      assert.ok(links.get(q).has(e) || [...links.get(q)].some(t =>
        t.name === "heat-pipe" && links.get(t).has(e)), id + " · " + key(i, j));
    }
  }
  const outside = entities.filter(e => e.position.x < left || e.position.x > right);
  assert.equal(outside.length, ports.length, id);
  for (const port of ports) {
    const input = port.role === "input", dx = input ? 1 : -1;
    const at = (input ? left : right) - dx;
    const mouth = outside.find(e => e.position.x === at && e.position.y === port.y);
    assert.ok(mouth, id + " · " + port.item);
    const fluid = mouth.name === "pipe-to-ground";
    const tier = mouth.name.replace(/-?underground-belt$/, "") || "basic";
    const reach = fluid ? rules.pipe_reach : rules.belts[tier].reach;
    assert.equal(mouth.direction, fluid && input ? 12 : 4, id);
    if (!fluid) assert.equal(mouth.type, port.role, id);
    const distance = e => (e.position.x - at) * dx;
    const [peer] = entities.filter(e => e.name === mouth.name && e.position.y === port.y
      && distance(e) > 0 && [4, 12].includes(e.direction)).sort((a, b) => distance(a) - distance(b));
    assert.ok(peer && distance(peer) >= 2 && distance(peer) <= reach, id + " · " + port.item);
    assert.equal(peer.direction, fluid && !input ? 12 : 4, id);
    if (!fluid) assert.equal(peer.type, input ? "output" : "input", id);
  }
}
const builds = new Set();
for (const { id, result } of visible) {
  const digest = createHash("sha256").update(result.construction_blueprint).digest("hex");
  assert.equal(result.measurement.construction_sha256, digest, id);
  assert.ok(!builds.has(digest), id + " · duplicate construction blueprint");
  builds.add(digest);
}
const archive = JSON.parse(readFileSync("web/measurements.json", "utf8"));
for (const file of readdirSync("docs/examples/archive").filter(name => name.endsWith(".txt"))) {
  const blueprint = readFileSync("docs/examples/archive/" + file, "utf8").trim();
  const digest = createHash("sha256").update(blueprint).digest("hex");
  assert.equal(archive[file.slice(0, -4)].blueprint_sha256, digest, file);
}
assert.deepEqual(bundle.examples.map(({ gzip, preview, ...entry }) => {
  if (!gzip) return entry;
  const bytes = gunzipSync(Buffer.from(gzip, "base64"));
  assert.equal(preview.bytes, bytes.byteLength, entry.id);
  assert.ok(bytes.equals(readFileSync(site + "examples/" + entry.id + ".json")), entry.id);
  return { ...entry, result: JSON.parse(bytes.toString("utf8")) };
}), examples);
for (const file of readdirSync("docs/examples").filter((name) => name.endsWith(".txt"))) {
  const example = examples.find((entry) => entry.id === file.slice(0, -4));
  assert.equal(example?.result?.blueprint, readFileSync("docs/examples/" + file, "utf8").trim(), file);
}
const idTag = '<script id="fbg-catalog" type="application/json">';
assert.ok(!standalone.includes(idTag));
const bootstrap = JSON.parse(html.split(idTag)[1].split("</script>")[0]);
assert.deepEqual(bundle.examples.map(({ gzip, ...entry }) => entry), bootstrap.examples);
assert.deepEqual(bootstrap.catalog, catalog);
assert.equal(bootstrap.wasmBytes, wasm.byteLength);
assert.deepEqual(bootstrap.examples, examples.map(({ result, ...entry }) => {
  if (!result) return entry;
  const bytes = readFileSync(site + "examples/" + entry.id + ".json");
  assert.deepEqual(JSON.parse(bytes.toString("utf8")), result, entry.id);
  const { width, height, belt_tiles, pipe_tiles } = result.metrics;
  const { mode, window_s } = result.measurement;
  return { ...entry, preview: { width, height, belt_tiles, pipe_tiles, mode, window_s, bytes: bytes.byteLength } };
}));
assert.equal(new Set(examples.map((e) => e.id)).size, examples.length);
const comparisons = new Map();
for (const { comparison, comparison_axis: axis, config, id, result, hidden } of examples) {
  if (!comparison) continue;
  assert.ok(!hidden && result, id);
  const { placement, attempts, keep, seed, constraints, ...production } = config;
  const { max_depth, max_interface_width, ...rules } = constraints ?? {};
  assert.ok(axis == null || axis === "objective", id);
  const { objective, optimize, ...equipment } = production;
  const task = axis === "objective" ? { axis, equipment, constraints } : { production, rules };
  const selection = axis === "objective" ? [objective, optimize] : [max_depth, max_interface_width];
  if (!comparisons.has(comparison)) comparisons.set(comparison, { task, limits: new Set(), shapes: new Set() });
  const group = comparisons.get(comparison);
  assert.deepEqual(group.task, task, id + " · layout comparison must preserve production constraints");
  group.limits.add(JSON.stringify(selection));
  group.shapes.add(JSON.stringify([result.metrics.depth, result.metrics.interface_width]));
  if (max_depth) assert.ok(result.metrics.depth <= max_depth, id);
  if (max_interface_width) assert.ok(result.metrics.interface_width <= max_interface_width, id);
}
for (const [key, { limits, shapes }] of comparisons)
  assert.ok(limits.size >= 2 && shapes.size >= 2, key + " · expected distinct search goals and layouts");

// A belt crossing above or below a pipe contributes no fluid connection.
function checkPipeEnds({ entities, fluid_ports = [], links = [] }, id) {
  const key = (x, y) => x + "," + y;
  const pipes = new Map();
  const sockets = new Set();
  const directions = [[0, -1], [1, 0], [0, 1], [-1, 0]];
  for (const [x, y, , , d, name, , , , , items] of entities) {
    if (!["pipe", "pipe-to-ground", "ee-infinity-pipe"].includes(name)) continue;
    pipes.set(key(x, y), {
      x, y, side: name === "pipe-to-ground" ? d / 4 : null,
      item: items?.[0], external: name === "ee-infinity-pipe", paired: false,
    });
  }
  for (const [x, y, d, item] of fluid_ports) {
    const pipe = pipes.get(key(x, y));
    if (pipe && (!pipe.item || pipe.item === item))
      sockets.add(key(x, y) + "/" + ((d / 4 + 2) % 4));
  }
  // Pump ends and tank corners can terminate either surface or buried runs.
  for (const mark of entities) {
    const [cx, cy, w, h, , name, , , , , items] = mark;
    if (name !== "pump" && name !== "storage-tank" && !name.endsWith("-valve")) continue;
    for (let x = cx - (w - 1) / 2; x < cx + w / 2; x++) {
      for (let y = cy - (h - 1) / 2; y < cy + h / 2; y++) {
        for (const [i, [dx, dy]] of directions.entries()) {
          if (!pipeFace(mark, i, x, y)) continue;
          const pos = key(x + dx, y + dy);
          const pipe = pipes.get(pos);
          if (pipe && (!pipe.item || !items?.length || items.includes(pipe.item)))
            sockets.add(pos + "/" + ((i + 2) % 4));
        }
      }
    }
  }
  for (const [a, b, x, y, fluid] of links) {
    if (!fluid) continue;
    for (const [u, v, i, j] of [[a, b, x, y], [x, y, a, b]]) {
      const pipe = pipes.get(key(u, v));
      const side = directions.findIndex(([dx, dy]) => dx === Math.sign(u - i) && dy === Math.sign(v - j));
      assert.ok(side >= 0 && pipe?.side === side && !pipe.paired, id + " · pipe span " + key(u, v));
      pipe.paired = true;
    }
  }
  for (const pipe of pipes.values()) {
    if (pipe.external) continue;
    const { x, y, item, side } = pipe;
    if (side != null) assert.ok(pipe.paired, id + " · unpaired pipe at " + key(x, y));
    let degree = Number(pipe.paired);
    for (const [i, [dx, dy]] of directions.entries()) {
      if (side != null && side !== i) continue;
      const other = pipes.get(key(x + dx, y + dy));
      if (sockets.has(key(x, y) + "/" + i) ||
          (other && (other.side == null || other.side === (i + 2) % 4) &&
           (!item || !other.item || other.item === item)))
        degree++;
    }
    assert.ok(degree >= 2, id + " · unused " + item + " pipe at " + key(x, y));
  }
}

function bounds(entities) {
  const box = [Infinity, Infinity, -Infinity, -Infinity];
  for (const [x, y, w, h] of entities) {
    box[0] = Math.min(box[0], x - w / 2);
    box[1] = Math.min(box[1], y - h / 2);
    box[2] = Math.max(box[2], x + w / 2);
    box[3] = Math.max(box[3], y + h / 2);
  }
  return box;
}
for (const { id, result, config, evidence } of examples) {
  if (evidence) continue;
  checkPipeEnds(result.layout, id);
  assert.equal(result.generator_version, version, id);
  const recyclers = result.layout.entities.filter((e) => e[5] === "recycler");
  assert.equal(recyclers.length, result.recyclers?.length ?? 0, id);
  recyclers.forEach((mark, i) => {
    const { machine, drop } = result.recyclers[i];
    // Game probes and the preview use different origins.
    assert.deepEqual(recyclerDrop(mark), drop.map((v, axis) => v - machine[axis] + mark[axis]), id);
  });
  assert.equal(result.search.attempts, config.attempts, id);
  assert.ok(Number.isSafeInteger(config.seed) && config.attempts > 0 && !config.effort, id);
  const digest = createHash("sha256").update(result.blueprint).digest("hex");
  const record = result.measurement;
  assert.equal(record?.blueprint_sha256, digest, id);
  assert.deepEqual(record.levels, result.levels, id);
  assert.equal(record.game, manifest.game_version, id);
  const orbital = result.orbital_exports_s ?? {};
  const onlyCargo = Object.keys(orbital).length && !Object.keys(result.outputs_s).length;
  assert.equal(record.mode, onlyCargo ? "orbit" : "demand", id);
  const job = JSON.parse(readFileSync(`examples/${id}.json`, "utf8"));
  assert.equal(job.warmup, record.warmup_s, id);
  assert.equal(job.seconds, record.window_s, id);
  assert.ok(Number.isSafeInteger(job.period) && job.period > 0 && job.seconds % job.period === 0, id);
  assert.equal(job.period, record.period_s, id);
  assert.equal(record.products.length, Object.keys(result.outputs_s).length + Object.keys(orbital).length, id);
  assert.equal(new Set(record.products.map((p) => (p.channel || "belt") + "/" + p.product)).size,
    record.products.length, id);
  if (result.recovery?.feed) {
    assert.equal(record.recovery.feed, result.recovery.feed, id);
    assert.ok(record.recovery.consumed > 0 && result.inputs_s[record.recovery.feed] > 0, id);
  }
  for (const { product, target, withdrawn, channel, total, loaded, net_produced, arrivals } of record.products) {
    if (channel === "orbit") {
      assert.equal(orbital[product], target, id + " " + product);
      assert.ok(Number.isSafeInteger(arrivals) && arrivals > 0);
      assert.ok([total, loaded, net_produced].every((v) => Number.isFinite(v) && v >= target * record.window_s - 1e-6), id);
      continue;
    }
    assert.equal(result.outputs_s[product], target, id + " " + product);
    assert.ok(Math.abs(withdrawn - target * record.window_s) < 1e-6, id + " " + product);
  }
  const plant = result.layout.entities.filter((e) => !e[5].startsWith("ee-"));
  // Thermal services generate heat without an explicit node assignment.
  // A silo used for inventory has no launch site or production capacity.
  const machines = result.layout.entities.filter((e, i) => {
    const kind = devices[e[5]]?.kind;
    const active = kind !== "rocket-silo" || result.layout.node_sites?.[i];
    return !e[5].startsWith("ee-") && (e[6] || producers.has(e[5]) ||
      (active && producingDevices.has(kind)));
  });
  const tiles = machines.reduce((sum, e) => sum + e[2] * e[3], 0);
  assert.equal(result.metrics.machines, machines.length, id);
  assert.equal(result.metrics.machine_tiles, tiles, id);
  assert.ok(Math.abs(result.metrics.machine_occupancy - tiles / result.metrics.area) < 1e-12, id);
  const body = plant.filter((e) => !e[5].endsWith("electric-pole") && e[5] !== "substation");
  assert.deepEqual(bounds(plant), bounds(body), id + " · pole beyond production footprint");
}

const files = readdirSync(site);
for (const file of files.filter((f) => f === "index.html" || f.endsWith(".js"))) {
  const refs = read(file).matchAll(/"\.\/([\w.-]+\.(?:json|js|css|wasm|svg))([^"#]*)/g);
  for (const [, path, query] of refs) {
    assert.ok(files.includes(path), `${file} → ${path}`);
    assert.equal(query, "?v=" + version, `${file} → ${path}`);
  }
}
console.log(`v${version} · Factorio ${catalog.version} · ${examples.length} examples · ${manifest.wasm_sha256}`);
