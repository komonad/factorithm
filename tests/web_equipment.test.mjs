import assert from "node:assert/strict";
import { test } from "node:test";
import {
  equipmentError,
  equipmentSummary,
  machineLabel,
  readDomain,
  readModule,
  researchLevels,
  slotOptions,
  setInserters,
  setInserterLevel,
  setBeltLayers,
  setMachineModules,
  writeDomain,
  writeModule,
} from "../web/equipment.js";

const settings = {
  grades: ["normal", "uncommon", "rare", "epic", "legendary"],
  quality: {
    machines: "legendary",
    beacons: "legendary",
    modules: "legendary",
    inserters: "legendary",
  },
  modules: {
    productivity: { tier: 3, quality: "legendary" },
    speed: { tier: 3, quality: "legendary" },
    beacon: { tier: 3, quality: "legendary" },
  },
  poles: { substation: { normal: {} } },
  power: { pole: "substation", quality: "normal", alignment: "adaptive" },
};
const row = {
  recipe: "electronic-circuit",
  machines: [
    { machine: "electromagnetic-plant", slots: 5, max_prod: 5 },
    { machine: "assembling-machine-3", slots: 4, max_prod: 4 },
  ],
  chosen: { machine: "electromagnetic-plant", prod: 4 },
};

test("active equipment remains visible without editable alternatives", () => {
  const fixed = { machines: [], chosen: { machine: "recycler", prod: 0, speed: 4 } };
  assert.equal(machineLabel({}, fixed, String), "recycler · 产能 0 / 速度 4");
  assert.equal(machineLabel({}, { ...fixed, chosen: null }, String), "当前计划未使用");
  assert.equal(machineLabel({}, row, String), "electromagnetic-plant · 产能 4 / 速度 1");
});

test("an explicit domain preserves zero and multiple choices without changing other recipes", () => {
  const config = {
    buildings: { "electronic-circuit": "assembling-machine-3", "copper-cable": "foundry" },
    productivity_modules: { "electronic-circuit": 0 },
  };
  assert.deepEqual(readDomain(config, row), { "assembling-machine-3": [0] });
  const choices = { "electromagnetic-plant": [0, 5], "assembling-machine-3": [0, 2] };
  writeDomain(config, row.recipe, choices);
  assert.deepEqual(readDomain(config, row), choices);
  assert.deepEqual(config.buildings, { "copper-cable": "foundry" });
  assert.equal(config.productivity_modules, undefined);
  writeDomain(config, row.recipe);
  assert.deepEqual(config, { buildings: { "copper-cable": "foundry" } });
  assert.deepEqual(readDomain(config, row), { "electromagnetic-plant": [4] });
});

test("a machine list exposes each legal productivity count including an empty set of modules", () => {
  assert.deepEqual(readDomain({ equipment: { [row.recipe]: ["assembling-machine-3"] } }, row), {
    "assembling-machine-3": [0, 1, 2, 3, 4],
  });
});

test("empty spare slots coexist with explicit counts and equipment domains", () => {
  const config = { fill_machine_slots: false };
  assert.deepEqual(slotOptions(config, row.recipe, row.machines[0]), { max: 5, speed: 0 });
  assert.deepEqual(readDomain(config, row), { "electromagnetic-plant": [0] });
  config.equipment = { [row.recipe]: ["assembling-machine-3"] };
  assert.deepEqual(readDomain(config, row), { "assembling-machine-3": [0] });
  writeDomain(config, row.recipe, { "assembling-machine-3": [1, 2] });
  assert.deepEqual(readDomain(config, row), { "assembling-machine-3": [1, 2] });
  config.speed_modules = { [row.recipe]: 1 };
  assert.deepEqual(slotOptions(config, row.recipe, row.machines[1]), { max: 3, speed: 1 });
  assert.match(equipmentError({ fill_machine_slots: 1 }, settings), /布尔/);
});

test("quality and pole options follow the active catalog", () => {
  const config = { quality: { inserters: "normal" } };
  assert.equal(equipmentError(config, settings), undefined);
  assert.match(
    equipmentSummary(config, settings, (x) => x),
    /分项品质/,
  );
  assert.match(equipmentError({ quality: { beacons: "invalid" } }, settings), /品质/);
  assert.match(equipmentError({ quality: { heating_towers: "invalid" } }, settings), /品质/);
  assert.ok(!equipmentError({ quality: { heating_towers: "normal" } }, settings));
  assert.match(equipmentError({ quality: { burner_inserters: "no" } }, settings), /品质/);
  const cold = { surface: "aquilo", quality: { burner_inserters: "normal" } };
  assert.ok(!equipmentError(cold, settings));
  assert.match(equipmentSummary(cold, settings, String), /分项品质/);
  assert.match(equipmentError({ power: { quality: "rare" } }, settings), /供电/);
  assert.match(equipmentError({ equipment: [] }, settings), /JSON/);
});

test("platform equipment keeps the planet grid settings for a later surface change", () => {
  const config = { surface: "space-platform", power: { pole: "substation", alignment: "strict" } };
  const summary = equipmentSummary(config, settings, String);
  assert.match(summary, /需另备电源/);
  assert.doesNotMatch(summary, /substation/);
  config.surface = "nauvis";
  assert.match(equipmentSummary(config, settings, String), /substation/);
  assert.equal(config.power.alignment, "strict");
});

test("production grades select research values without overwriting explicit levels", () => {
  const levels = { "steel-plate": 10, "plastic-bar": 10 };
  const standard_levels = { "steel-plate": 6, "plastic-bar": 0 };
  const db = { ...settings, levels, standard_levels };
  assert.deepEqual(researchLevels({ power: { quality: "normal" } }, db), levels);
  assert.deepEqual(researchLevels({ quality: { machines: "normal" } }, db), standard_levels);
  assert.deepEqual(researchLevels({ modules: { beacon: { quality: "rare" } } }, db), standard_levels);
  const job = { levels: { "plastic-bar": 0 }, quality: { beacons: "epic" } };
  assert.deepEqual(researchLevels(job, db), standard_levels);
  assert.deepEqual(researchLevels({ ...job, beacons: false }, db), { ...levels, "plastic-bar": 0 });
});

test("module defaults apply per field and respect a shared quality", () => {
  const config = {
    quality: { modules: "uncommon" },
    modules: { productivity: { tier: 2 }, speed: { quality: "normal" } },
  };
  const original = structuredClone(config);
  assert.equal(equipmentError(config, settings), undefined);
  assert.deepEqual(readModule(config, settings, "productivity"), { tier: 2, quality: "uncommon" });
  assert.deepEqual(readModule(config, settings, "speed"), { tier: 3, quality: "normal" });
  assert.deepEqual(readModule(config, settings, "beacon"), { tier: 3, quality: "uncommon" });
  assert.deepEqual(config, original);
  writeModule(config, settings, "speed", "tier", 1);
  writeModule(config, settings, "beacon", "quality", "legendary");
  assert.deepEqual(config.modules, {
    productivity: { tier: 2 },
    speed: { tier: 1, quality: "normal" },
    beacon: { quality: "legendary" },
  });
  writeModule(config, settings, "speed", "tier", 3);
  writeModule(config, settings, "beacon", "quality", "uncommon");
  assert.deepEqual(config, original);
});

test("editing a module leaves unrelated explicit defaults intact", () => {
  const config = { modules: { productivity: { tier: 3, quality: "legendary" } } };
  writeModule(config, settings, "productivity", "quality", "epic");
  assert.deepEqual(config.modules.productivity, { tier: 3, quality: "epic" });
  writeModule(config, settings, "productivity", "tier", 1);
  writeModule(config, settings, "productivity", "quality", "legendary");
  assert.deepEqual(config, { modules: { productivity: { tier: 1 } } });
  writeModule(config, settings, "productivity", "tier", 3);
  assert.deepEqual(config, {});
});

test("equipment summary uses effective module grades, excluding a fully shadowed default", () => {
  const config = { quality: { modules: "normal" }, modules: settings.modules };
  assert.match(
    equipmentSummary(config, settings, (x) => x),
    /legendary设备/,
  );
  assert.match(
    equipmentSummary({ modules: { speed: { quality: "rare" } } }, settings, (x) => x),
    /分项品质/,
  );
});

test("module roles, tier ranges and qualities are checked at import", () => {
  for (const modules of [
    null,
    [],
    { beacon: null },
    { speed: [] },
    { tower: {} },
    { speed: { level: 2 } },
  ])
    assert.match(equipmentError({ modules }, settings), /modules/);
  for (const tier of [-1, 0, 1.5, 4, "2", true, null])
    assert.match(equipmentError({ modules: { productivity: { tier } } }, settings), /等级/);
  for (const quality of ["rarely", null, 1])
    assert.match(equipmentError({ modules: { speed: { quality } } }, settings), /品质/);
});

test("speed module counts reserve slots and preserve the choice of zero", () => {
  const config = { speed_modules: { [row.recipe]: 0 } };
  writeDomain(config, row.recipe, { "electromagnetic-plant": [2] });
  assert.equal(slotOptions(config, row.recipe, row.machines[0]).speed, 0);
  assert.deepEqual(readDomain(config, row), { "electromagnetic-plant": [2] });
  config.speed_modules[row.recipe] = 3;
  assert.deepEqual(slotOptions(config, row.recipe, row.machines[0]), { max: 2, speed: 3 });
  assert.equal(slotOptions(config, row.recipe, row.machines[1]).max, 1);
  writeDomain(config, row.recipe);
  assert.deepEqual(config, {});
});

test("a machine without modules keeps its equipment domain and independent beacon setting", () => {
  const config = { beacons: false, speed_modules: { [row.recipe]: 1 } };
  writeDomain(config, row.recipe, { "assembling-machine-3": [1, 2] });
  setMachineModules(config, false);
  assert.deepEqual(readDomain(config, row), { "assembling-machine-3": [0] });
  assert.deepEqual(slotOptions(config, row.recipe, row.machines[0]), { max: 0, speed: 0 });
  assert.equal(config.speed_modules, undefined);
  setMachineModules(config, true);
  assert.equal(config.machine_modules, undefined);
  assert.equal(config.beacons, false);
});

test("inserter selections round trip independently of arm quality", () => {
  const config = { quality: { inserters: "normal" } };
  setInserters(config, ["fast-inserter", "bulk-inserter"]);
  assert.equal(equipmentError(config, settings), undefined);
  assert.deepEqual(config.inserters, ["fast-inserter", "bulk-inserter"]);
  setInserters(config, [
    "inserter",
    "bulk-inserter",
    "long-handed-inserter",
    "fast-inserter",
    "burner-inserter",
    "stack-inserter",
  ]);
  assert.deepEqual(config, { quality: { inserters: "normal" } });
  for (const invalid of [[], ["other"], ["inserter", "inserter"], "inserter", null])
    assert.match(equipmentError({ inserters: invalid }, settings), /机械臂/);
});

test("equipment validation rejects unsupported furnace fuels and malformed counts", () => {
  const fuels = { ...settings, furnace_fuels: { coal: 4000000 } };
  assert.equal(equipmentError({ furnace_fuel: "coal" }, fuels), undefined);
  assert.match(equipmentError({ furnace_fuel: "water" }, fuels), /燃料/);
  assert.match(equipmentError({ speed_modules: { gears: -1 } }, settings), /非负整数/);
  assert.match(equipmentError({ machine_modules: 0 }, settings), /布尔/);
  assert.match(equipmentError({ beacons: "false" }, settings), /布尔/);
});

test("hand research permits two and three layers before level seven", () => {
  const config = { inserters: ["stack-inserter", "bulk-inserter"], belts: { input: { stacked: true } } };
  setInserterLevel(config, 2);
  for (const n of [2, 3]) {
    setBeltLayers(config, n);
    assert.equal(equipmentError(config, settings), undefined);
    assert.ok(config.inserters.includes("stack-inserter"));
    assert.equal(config.belts.input.stacked, true);
  }
  assert.match(equipmentError({ ...config, belt_stack_size: 4 }, settings), /7/);
  setBeltLayers(config, 1);
  assert.deepEqual(config.inserters, ["bulk-inserter"]);
  assert.equal(config.belts, undefined);
  assert.match(equipmentError({ inserter_capacity_level: 8 }, settings), /运量/);
  setBeltLayers(config, undefined);
  setInserterLevel(config, undefined);
  assert.deepEqual(config, { inserters: ["bulk-inserter"] });
});

test("scrap productivity uses the prototype ceiling and keeps an explicit zero", () => {
  const db = { ...settings, research: { "scrap-recycling": 30 } };
  for (const level of [0, 10, 30])
    assert.equal(equipmentError({ levels: { "scrap-recycling": level } }, db), undefined);
  for (const level of [-1, 0.5, 31, NaN])
    assert.match(equipmentError({ levels: { "scrap-recycling": level } }, db), /废料回收产能/);
});
