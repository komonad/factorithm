import assert from "node:assert/strict";
import { test } from "node:test";
import { recoveryLoads, surplusLines } from "../web/planner.js";

test("fluid disposal has a separate flow from recycling and export", () => {
  const plan = { summary: { surplus_s: {} }, fluid_void_s: { "molten-copper": 42 } };
  assert.deepEqual(surplusLines(plan, () => "熔融铜"), ["每分钟切配方销毁 熔融铜 × 2,520"]);
});

test("recovered material is listed once alongside the remaining surplus", () => {
  const summary = { surplus_s: { ice: 1.5, stone: 3 } };
  const label = (key) => ({ ice: "冰", stone: "石矿" })[key];
  assert.deepEqual(surplusLines({ summary, recycle_s: { ice: 1.5 } }, label), [
    "每分钟送往回收机 冰 × 90",
    "每分钟剩余 石矿 × 180",
  ]);
  assert.deepEqual(surplusLines({ summary, recycle_s: summary.surplus_s }, label), [
    "每分钟送往回收机 冰 × 90、石矿 × 180",
  ]);
  assert.deepEqual(surplusLines({ summary }, label), ["每分钟剩余 冰 × 90、石矿 × 180"]);
});

test("secondary assemblies report total cycle rates grouped by tool and return path", () => {
  assert.deepEqual(recoveryLoads(), []);
  const base = { machine: "assembling-machine-3", recipe: "substation", product: "substation",
    to_mixed_belt: true, runs_s: 1, capacity_s: 4 };
  const rows = recoveryLoads({ manufacturing: [
    base, { ...base, runs_s: 2 }, { ...base, to_mixed_belt: false },
  ] });
  assert.deepEqual(rows.map(r => [r.machines, r.runs_s, r.capacity_s, r.fraction]),
    [[2, 3, 8, 3 / 8], [1, 1, 4, 1 / 4]]);
});
