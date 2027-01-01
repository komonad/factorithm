// Capture one native run per blueprint. Packaging binds the summary to the
// exchange string and productivity levels before exposing it in the browser.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const read = (path) => JSON.parse(readFileSync(path, "utf8"));
const records = read("web/measurements.json");
const runs = read("web/sample-runs.json");
const ids = new Set(read("web/gallery.json").map((item) => item.id));

function summarize(path) {
  const layout = read(join(path, "layout.json"));
  const run = read(join(path, "measurement.json"));
  assert.ok(run.passed && run.copies === 1 && run.cases.length === 1 && run.seconds > 0);
  const sample = run.cases[0];
  const digest = createHash("sha256").update(layout.blueprint).digest("hex");
  assert.equal(digest, sample.blueprint_sha256);
  assert.deepEqual(run.levels, layout.levels);
  const handLimits = sample.environment?.hand_limits;
  if (layout.inserter_capacity_level != null) {
    assert.equal(handLimits?.level, layout.inserter_capacity_level);
    assert.equal(handLimits?.layers, layout.belt_stack_size ?? 1);
  }
  const build = layout.construction_blueprint;
  const construction = build ? createHash("sha256").update(build).digest("hex") : undefined;
  assert.ok(sample.passed && !sample.errors.length);
  const cargo = Object.entries(layout.orbital_exports_s ?? {});
  const mode = !Object.keys(layout.outputs_s).length && cargo.length ? "orbit"
    : sample.delivery ? "demand" : run.strict ? "strict" : "mean";
  const products = [];
  for (const [product, target] of Object.entries(layout.outputs_s)) {
    const ports = sample.outputs.filter((p) => p.name === product);
    assert.ok(ports.length && ports.every((p) => p.passed));
    assert.ok(Math.abs(ports.reduce((v, p) => v + p.target, 0) - target) < 1e-6);
    const series = new Array(run.seconds).fill(0);
    for (const port of ports) {
      assert.ok(port.series.length >= run.seconds);
      port.series.slice(-run.seconds).forEach((v, i) => (series[i] += v));
    }
    const total = series.reduce((s, v) => s + v, 0);
    const minimum = series.reduce((a, b) => Math.min(a, b));
    const measured = { product, target, minimum, total };
    if (mode === "demand") {
      assert.ok(Number.isSafeInteger(run.period) && run.period > 0 && run.seconds % run.period === 0);
      assert.equal(sample.delivery.period_s, run.period);
      assert.ok(sample.delivery.passed && sample.delivery.cycles === run.seconds / run.period);
      for (const port of ports) {
        assert.equal(port.demand.late_ticks, 0);
        assert.ok(port.delivery.passed && port.delivery.end_debt < 1e-6);
        assert.equal(port.demand.series.length, run.seconds);
        assert.ok(port.demand.series.every((v, i) =>
          (i + 1) % run.period !== 0 || Math.abs(v - port.target * (i + 1)) < 1e-6));
      }
      measured.withdrawn = ports.reduce((s, p) => s + p.delivery.withdrawn, 0);
    } else if (mode === "strict") {
      assert.ok(run.strict_passed && minimum >= target);
    } else {
      assert.ok(total >= target * run.seconds);
    }
    products.push(measured);
  }
  for (const [product, target] of cargo) {
    const transfer = sample.services.filter((v) => v.id === "orbit" && v.item === product);
    assert.equal(transfer.length, 1, product);
    const [{ target_s, received, loaded, net_produced, receiver, arrivals }] = transfer;
    assert.ok(Math.abs(target_s - target) < 1e-6);
    assert.equal(receiver.observed_ticks, run.seconds * 60);
    assert.equal(receiver.blocked_ticks, 0);
    assert.equal(receiver.full_ticks, 0);
    assert.ok(Number.isSafeInteger(arrivals) && arrivals > 0);
    assert.ok([received, loaded, net_produced].every((v) => Number.isFinite(v) && v >= target * run.seconds - 1e-6));
    products.push({ product, target, channel: "orbit", total: received, loaded, net_produced, arrivals });
  }
  assert.ok(products.length);
  let recovery;
  if (sample.recovery) {
    const { feed, consumed, feed_s } = sample.recovery;
    assert.equal(layout.recovery?.feed, feed);
    assert.ok(layout.inputs_s[feed] > 0 && consumed > 0);
    assert.equal(sample.flows[feed].used, consumed);
    assert.ok(Math.abs(feed_s * run.seconds - consumed) < 1e-6);
    recovery = { feed, consumed };
  }
  return {
    blueprint_sha256: digest,
    construction_sha256: construction,
    hand_limits: handLimits,
    levels: run.levels,
    game: run.version.base,
    mode,
    warmup_s: run.warmup,
    window_s: run.seconds,
    ...(mode === "demand" || mode === "orbit" ? { period_s: run.period } : {}),
    ...(recovery ? { recovery } : {}),
    products,
  };
}

const pairs = process.argv.slice(2);
assert.ok(pairs.length, "node tools/record-examples.mjs example-id=validation-directory …");
for (const arg of pairs) {
  const i = arg.indexOf("=");
  const id = arg.slice(0, i);
  assert.ok(i > 0 && ids.has(id), arg);
  const path = arg.slice(i + 1);
  const record = summarize(path);
  const source = readFileSync(`examples/${id}.json`, "utf8").replaceAll("\r\n", "\n");
  const { search } = read(join(path, "layout.json"));
  const task = JSON.parse(source);
  assert.equal(task.attempts, search.attempts, id + " · search budget");
  assert.equal(task.seconds, record.window_s, id);
  assert.equal(task.warmup, record.warmup_s, id);
  assert.equal(task.period, record.period_s, id);
  records[id] = record;
  runs[id] = {
    config_sha256: createHash("sha256").update(source).digest("hex"),
    blueprint_sha256: record.blueprint_sha256,
    construction_sha256: record.construction_sha256,
    search,
  };
}
for (const [path, items] of [["web/measurements.json", records], ["web/sample-runs.json", runs]]) {
  const sorted = Object.fromEntries(Object.keys(items).sort().map((k) => [k, items[k]]));
  writeFileSync(path, JSON.stringify(sorted, null, 2) + "\n");
}
