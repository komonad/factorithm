import assert from "node:assert/strict";
import { test } from "node:test";
import { orderSummary, readOrder, writeOrder } from "../web/objectives.js";

test("machine footprint and total occupancy remain separate priorities", () => {
  const order = [{ machine_occupancy: 0.01 }, "area", "occupancy"];
  assert.deepEqual(writeOrder(readOrder(order)), order);
  assert.equal(orderSummary(order), "生产建筑占地率 1% › 占地面积 › 地面利用率");
});

test("pattern scores can refine a bounded area without changing the tolerance", () => {
  const order = [{ area: 0.035 }, "pattern_score", "arm_symmetry", "wiring"];
  assert.deepEqual(writeOrder(readOrder(order)), order);
  assert.equal(orderSummary(order), "占地面积 3.5% › 排布规律度 › 抓手镜像占比 › 总走线长度");
});

test("whole-layout complexity and equipment alignment are separate criteria", () => {
  const order = ["layout_complexity", "belt_changes", "alignment"];
  assert.deepEqual(writeOrder(readOrder(order)), order);
  assert.equal(orderSummary(order), "布局复杂度 › 传送带变化点 › 设备成排分");
});

test("alignment and each equipment family retain their order and tolerances", () => {
  const keys = [{ alignment: 0.05 }, "row_score", "machine_run_score", "arm_run_score", "beacon_run_score"];
  assert.deepEqual(writeOrder(readOrder(keys)), keys);
  assert.equal(orderSummary(["row_score", "beacon_run_score"]), "成排总分 › 塔排平方分");
});

test("ordered criteria keep the original precision and aliases when moved", () => {
  const order = [{ width: 0.012345678901234567 }, "underground_pairs", { occupancy: 0.07 }];
  const rows = readOrder(order);
  assert.equal(rows[2].percent, "7");
  assert.deepEqual(writeOrder(rows.reverse()), order.reverse());
  assert.equal(orderSummary([{ area: 0.02 }, "underground_pairs", "direct"]), "占地面积 2% › 地下带对数 › 直插机械臂");
});

test("the editor stores fractional tolerances and strict ties", () => {
  const rows = readOrder(["area", { wiring: 0.01 }]);
  rows[0].percent = "2.3";
  rows[1].percent = "0";
  rows.push({ key: "arms", percent: "100" });
  assert.deepEqual(writeOrder(rows), [{ area: 0.023 }, "wiring", { arms: 1 }]);
  assert.deepEqual(writeOrder(readOrder()), []);
});

test("invalid orders fail before starting the worker", () => {
  for (const spec of [
    "area", [null], [[]], [{}], ["__proto__"], ["constructor"], ["tick_us"], ["area", { area: 0.1 }],
    [{ area: 0.1, direct: 0.05 }], [{ area: "2" }], [{ area: -1 }], [{ area: 1.01 }], [{ area: NaN }],
  ]) assert.throws(() => readOrder(spec));
  for (const percent of ["", " ", "1x", "-0.01", "100.1", "Infinity"]) {
    assert.throws(() => writeOrder([{ key: "area", percent }]));
  }
});

test("inventory sorting can precede the routing and area criteria", () => {
  const order = ["recycler_sorting", "wiring", "area"];
  assert.deepEqual(writeOrder(readOrder(order)), order);
  assert.equal(orderSummary(order), "机内分料覆盖率 › 总走线长度 › 占地面积");
});
