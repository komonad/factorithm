import assert from "node:assert/strict";
import { test } from "node:test";
import { recoveryLines, recoveryLoads, surplusLines } from "../web/planner.js";
import { plannedMachines } from "../web/controls.js";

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

test("planned recovery machines replace fractional process estimates", () => {
  const plan = { solver: { counts: { a: 1, b: 3 } } };
  assert.equal(plannedMachines(plan), 4);
  const recovery = { machine_count: 9, fixed_recyclers: 2, mixed_recyclers: 3 };
  assert.equal(plannedMachines({ ...plan, recovery }), 9);
});

test("a local return and a mixed belt account for separate flows", () => {
  const plan = {
    summary: { surplus_s: { steel: 10 } },
    recycle_s: { steel: 10 },
    recovery: {
      manufacturing: [{}],
      balance: {
        fresh_s: { steel: 6 },
        returned_s: { steel: 2 },
        local_input_s: { chest: 1 },
        mixed_input_s: { steel: 4 },
        short_s: {},
      },
    },
  };
  const label = (k) => ({ steel: "钢材", chest: "钢箱" })[k];
  assert.deepEqual(surplusLines(plan, label), []);
  assert.deepEqual(recoveryLines(plan.recovery, label), [
    "余料制造取料 钢材 × 360",
    "就地回收返料 钢材 × 120",
    "送往专用回收机 钢箱 × 60",
    "送往混合回收带 钢材 × 240",
  ]);
});
