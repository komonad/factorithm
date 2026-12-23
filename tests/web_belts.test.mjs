import assert from "node:assert/strict";
import { test } from "node:test";
import { beltError, beltLabel, beltSettings, inputStackLabel, setBeltTiers } from "../web/belts.js";

test("loader limits follow the input ports from top to bottom", () => {
  const first = { role: "input", item: "iron-ore", y: 4, stack_limit: 2 };
  const last = { ...first, y: 12, stack_limit: 1 };
  const outlet = { ...first, role: "output" };
  assert.equal(inputStackLabel([last, outlet, first], "iron-ore"), "各口上限 2、1 层");
  assert.equal(inputStackLabel([first, first], "iron-ore"), "上限 2 层");
  assert.equal(inputStackLabel([outlet], "iron-ore"), "");
  assert.equal(inputStackLabel([{ ...first, stack_limit: undefined }], "iron-ore"), "");
  assert.equal(inputStackLabel(undefined, "iron-ore"), "");
});

test("automatic tiers use the fastest permitted belt in either list order", () => {
  for (const allowed of [["express", "basic"], ["basic", "express"]]) {
    const { input, output } = beltSettings({ belts: { allowed } });
    assert.equal(input.capacity, 180);
    assert.equal(output.capacity, 180);
    assert.equal(input.tier, "express");
  }
  assert.equal(beltSettings({}).input.capacity, 240);
});

test("unstacked discharge has no effect on stacked external supply", () => {
  const config = {
    inserters: ["bulk-inserter"],
    belts: { input: { tier: "basic" }, output: { tier: "fast", stacked: true } },
  };
  const { input, output } = beltSettings(config);
  assert.equal(input.capacity, 60);
  assert.equal(output.capacity, 30);
  assert.match(beltLabel(output), /单层/);
  config.inserters.push("stack-inserter");
  assert.equal(beltSettings(config).output.capacity, 120);
  config.belts.output.stacked = false;
  assert.equal(beltSettings(config).output.capacity, 30);
});

test("removing a tier resets only the affected port and preserves its layer limit", () => {
  const config = { belts: { input: { tier: "fast" }, output: { tier: "turbo", stacked: false } } };
  setBeltTiers(config, ["fast", "basic"]);
  assert.deepEqual(config.belts.input, { tier: "fast" });
  assert.deepEqual(config.belts.output, { stacked: false });
  assert.equal(beltSettings(config).output.capacity, 30);
  assert.equal(beltError(config), undefined);
  assert.throws(() => setBeltTiers(config, []), /传送带/);
  setBeltTiers(config, ["basic", "fast", "express", "turbo"]);
  assert.equal(config.belts.allowed, undefined);
});

test("import checks belt and stack selections before starting workers", () => {
  for (const belts of [
    null,
    { allowed: [] },
    { allowed: ["basic", "basic"] },
    { allowed: ["fast"], output: { tier: "express" } },
    { input: { tier: "other" } },
    { input: { stacked: null } },
    { output: { stacks: 2 } },
    { tiers: ["basic"] },
  ]) {
    assert.match(beltError({ belts }), /belts/);
  }
});

test("belt layer research caps both ports independently of the allowed output hands", () => {
  for (const [n, size] of [[0, 2], [2, 3], [7, 4], [7, 1]]) {
    const cfg = { inserter_capacity_level: n, belt_stack_size: size };
    assert.equal(beltSettings(cfg).input.capacity, 60 * size);
    assert.equal(beltSettings(cfg).output.capacity, 60 * size);
    cfg.inserters = ["bulk-inserter"];
    assert.equal(beltSettings(cfg).input.capacity, 60 * size);
    assert.equal(beltSettings(cfg).output.capacity, 60);
  }
});
