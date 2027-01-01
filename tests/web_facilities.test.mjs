import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { densityRows, patternRows } from "../web/density.js";
import {
  deposits, facilityError, facilityLines, hasFacilities, localProducts, normalizeFacilities, shipTargets,
} from "../web/facilities.js";
import { plannedMachines } from "../web/controls.js";

const data = JSON.parse(readFileSync(new URL("../resources/nodes.json", import.meta.url), "utf8"));
const rules = { ...data, payloads: { "metallurgic-science-pack": 1000, "iron-plate": 1000 } };
const label = (key) => key;

test("electricity as MJ/min normalizes to the same MW target as direct entry", () => {
  const job = { per_min: { electricity: 600 } };
  normalizeFacilities(job);
  assert.equal(job.power_mw, 10);
  assert.deepEqual(job.per_min, {});
  assert.ok(hasFacilities(job));
  assert.equal(facilityError(job, rules), undefined);
  assert.throws(() => normalizeFacilities({ power_mw: 10, per_min: { electricity: 600 } }), /一次/);
});

test("local production follows the machine and the selected surface", () => {
  const config = { surface: "nauvis", sources: [{ entity: "electric-mining-drill", resource: "iron-ore" }] };
  assert.ok(deposits(data, "electric-mining-drill", "nauvis").includes("iron-ore"));
  assert.deepEqual([...localProducts(config, rules)], ["iron-ore"]);
  assert.equal(facilityError(config, rules), undefined);
  config.sources.push({ entity: "offshore-pump" });
  assert.ok(localProducts(config, rules).has("water"));
  config.surface = "vulcanus";
  assert.ok(localProducts(config, rules).has("lava"));
  assert.match(facilityError(config, rules), /矿种/);
});

test("orbital demand and manifest limits are different quantities", () => {
  const config = { per_min: { "metallurgic-science-pack": 28800, water: 500 } };
  shipTargets(config, rules);
  assert.deepEqual(config.per_min, { water: 500 });
  assert.equal(config.sinks[0].cargo_per_min["metallurgic-science-pack"], 28800);
  assert.equal(facilityError(config, rules), undefined);
  const terminal = { entity: "rocket-silo", cargo: { "iron-plate": 1001 } };
  assert.match(facilityError({ sinks: [terminal] }, rules), /火箭容量/);
  terminal.cargo["iron-plate"] = 1000;
  assert.equal(facilityError({ sinks: [terminal] }, rules), undefined);
  terminal.cargo_per_min = { "iron-plate": 1000 };
  assert.match(facilityError({ sinks: [terminal] }, rules), /不能同时/);
});

test("facility-only plans count their devices and describe their service", () => {
  const summary = {
    nodes: [{ entity: "lab", count: 3, unit: "research-units/s", rate_s: 2, details: {} }],
  };
  assert.equal(plannedMachines({ summary, solver: { counts: { "iron-gear-wheel": 2 } } }), 5);
  assert.match(facilityLines(summary, label)[0], /120 研究单位/);
});

test("planned density uses separate products and destinations, with no inferred yield for imports", () => {
  const result = {
    metrics: { area: 200 },
    outputs_s: { copper: 2 },
    orbital_exports_s: { copper: 5, iron: 10 },
  };
  const rows = densityRows(result, label);
  assert.deepEqual(rows.map(d => [d.role, d.item, d.rate]), [
    ["地面", "copper", 60], ["轨道", "copper", 150], ["轨道", "iron", 300],
  ]);
  assert.ok(rows.every(d => !d.actual));
  assert.deepEqual(densityRows({ metrics: result.metrics, source: "import" }, label), []);
  result.measurement = { window_s: 60, products: [{ product: "copper", total: 190, withdrawn: 120 }] };
  assert.deepEqual(densityRows(result, label).map(d => d.rate), [60, 60, 150, 300]);
});

test("surface area, research and power keep distinct units", () => {
  const result = {
    metrics: { area: 200 },
    planned_density: { body_area: 200, research_per_min_per_100_tiles: 30, net_mw_per_100_tiles: 12 },
  };
  assert.deepEqual(densityRows(result, label).map(d => [d.rate, d.unit.trim()]), [[30, "单位/分"], [12, "MW"]]);
  assert.deepEqual(patternRows({}), []);
  const mirror = { mirror_score: 80, mirror_axis: ["x", 9.5], mirror_layers: { pipes: { matched: 4, total: 5, coverage: 80 } } };
  assert.equal(patternRows(mirror)[1][1], 80);
  assert.match(patternRows(mirror)[0][0], /9.5/);
});
