// Exercise the web coordinator with a separate WebAssembly instance per worker.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { isMainThread, parentPort, Worker, workerData } from "node:worker_threads";
import { searchSession } from "../web/search.js";
import { exampleDraft } from "../web/effort.js";

if (!isMainThread) {
  const api = new WebAssembly.Instance(workerData, { env: { fbg_event() {} } }).exports;
  parentPort.on("message", ([op, value]) => {
    if (value != null) {
      const input = Buffer.from(JSON.stringify(value));
      const start = api.fbg_alloc(input.length);
      assert.ok(start);
      new Uint8Array(api.memory.buffer, start, input.length).set(input);
    }
    const n = api.fbg_run(op);
    const bytes = new Uint8Array(api.memory.buffer, api.fbg_output(), n);
    parentPort.postMessage(JSON.parse(new TextDecoder().decode(bytes)));
  });
} else {
  const wasm = await WebAssembly.compile(readFileSync(process.env.FBG_WASM || "dist/web/fbg.wasm"));
  function client() {
    const thread = new Worker(new URL(import.meta.url), { workerData: wasm });
    return {
      fork: client,
      close: () => thread.terminate(),
      call(op, value) {
        return new Promise((resolve, reject) => {
          thread.once("error", reject);
          thread.once("message", (answer) => {
            thread.off("error", reject);
            resolve(answer);
          });
          thread.postMessage([op, value]);
        });
      },
    };
  }
  const read = (file) => JSON.parse(readFileSync(file, "utf8"));
  const records = read("web/measurements.json");
  const ids = read("web/gallery.json").map(({ id }) => id);
  const args = process.argv.slice(2);
  const onPath = args.includes("--on-path");
  const first = args.includes("--first");
  const bounds = args.find((arg) => arg.startsWith("--bounds="));
  assert.ok(!first || !onPath, "Choose either --first or --on-path");
  assert.ok(!bounds || (first && /^--bounds=[1-9]\d*x[1-9]\d*$/.test(bounds)),
    "Use --first --bounds=DEPTHxWIDTH");
  const scale = args.find((arg) => arg.startsWith("--scale="));
  const offset = args.find((arg) => arg.startsWith("--seed-offset="));
  const level = args.find((arg) => arg.startsWith("--level="));
  assert.ok(!level || (first && /^--level=[a-z][a-z0-9-]*:[0-9]+$/.test(level)),
    "Use --first --level=RESEARCH:N");
  const replay = args.includes("--replay");
  assert.ok(!scale || (first && /^--scale=[0-9]+(?:\.[0-9]+)?$/.test(scale)
    && Number.isFinite(Number(scale.slice(8))) && Number(scale.slice(8)) > 0),
  "Use --first --scale=FACTOR");
  assert.ok(!offset || (first && /^--seed-offset=[0-9]+$/.test(offset)
    && Number.isSafeInteger(Number(offset.slice(14)))), "Use --first --seed-offset=N");
  assert.ok(!replay || first, "Use --first --replay");
  const selected = args.filter((id) =>
    !["--on-path", "--first", "--replay", bounds, scale, offset, level].includes(id));
  for (const id of selected.length ? selected : ids) {
    assert.ok(ids.includes(id), id);
    const config = read("examples/" + id + ".json");
    for (const key of ["strict", "warmup", "seconds", "copies", "sample", "period"]) delete config[key];
    config.seed ??= 0;
    config.surface ??= "nauvis";
    config.objective ??= "balanced";
    if (config.spm != null) {
      const packs = ["automation", "logistic", "military", "chemical", "production", "utility"];
      config.per_min = Object.fromEntries(packs.map((name) => [name + "-science-pack", config.spm]));
      delete config.spm;
    }
    assert.ok(Number.isInteger(config.attempts) && !config.effort, id);
    // A single worker reports each new incumbent in trial order. The editor
    // keeps searching after an example appears, so only the observer pauses.
    const job = first || onPath ? exampleDraft(config) : config;
    if (first) {
      job.effort = "first";
      if (offset) job.seed = (job.seed + Number(offset.slice(14))) >>> 0;
      if (level) {
        const [research, value] = level.slice(8).split(":");
        job.levels = { ...job.levels, [research]: Number(value) };
      }
      if (scale) {
        const factor = Number(scale.slice(8));
        for (const targets of [job.per_min, ...(job.sinks ?? []).map((s) => s.cargo_per_min)]) {
          for (const item of Object.keys(targets ?? {})) targets[item] *= factor;
        }
      }
      if (bounds) {
        const [max_depth, max_interface_width] = bounds.slice(9).split("x").map(Number);
        job.constraints = { ...job.constraints, max_depth, max_interface_width };
        job.best_effort = true;
      }
    }
    const started = performance.now();
    const search = searchSession(job, client(), first || onPath ? 1 : 4);
    try {
      let best, digest;
      const result = await search.run(({ layout }) => {
        if (!layout) return;
        best = layout;
        digest = createHash("sha256").update(layout.blueprint).digest("hex");
        if (onPath && digest === records[id].blueprint_sha256) search.pause();
      }, new AbortController().signal);
      assert.equal(result.fallback, false, id);
      if (first) {
        const seconds = (performance.now() - started) / 1000;
        assert.equal(result.stop_reason, "first", id);
        assert.ok(best?.blueprint && best.construction_blueprint, id);
        const m = best.metrics;
        assert.ok((m.connected_supply ?? 1) >= 1 - 1e-7, id);
        assert.ok(!m.lane_collisions && !m.foreign_contacts, id);
        const misses = new Set((best.search.violations ?? []).map((v) => v.key));
        for (const field of ["depth", "interface_width"]) {
          const key = "max_" + field;
          if (job.constraints?.[key] != null)
            assert.equal(misses.has(key), m[field] > job.constraints[key], id + " " + key);
        }
        for (const [product, rate] of Object.entries(job.per_min ?? {}))
          assert.ok(best.outputs_s[product] * 60 + 1e-6 >= rate, id + " " + product);
        for (const silo of job.sinks ?? []) {
          for (const [product, rate] of Object.entries(silo.cargo_per_min ?? {}))
            assert.ok(best.orbital_exports_s[product] * 60 + 1e-6 >= rate, id + " " + product);
        }
        if (level) {
          const [research, value] = level.slice(8).split(":");
          assert.equal(best.levels?.[research] ?? 0, Number(value), id + " " + research);
        }
        if (replay && best.search.replay?.first_route) {
          const fresh = client();
          try {
            const rebuilt = await fresh.call(2, { ...job, ...best.search.replay, attempts: 1 });
            assert.ok(rebuilt.blueprint, id + " " + rebuilt.error);
            for (const field of ["blueprint", "construction_blueprint"]) {
              const hash = (layout) => createHash("sha256").update(layout[field]).digest("hex");
              assert.equal(hash(rebuilt), hash(best), id + " " + field);
            }
          } finally {
            fresh.close();
          }
        }
        console.log(id, seconds.toFixed(2) + "s", m.depth + "x" + m.interface_width,
          "area", m.area, "misses", [...misses].join(",") || "none", digest.slice(0, 12));
        continue;
      }
      if (onPath) assert.equal(result.limit, null, id);
      else assert.equal(result.step, config.attempts, id);
      assert.equal(best?.search.trial, result.trial, id);
      assert.equal(digest, records[id].blueprint_sha256, id);
      console.log(id, "seed", config.seed, "trials", result.step, "winner", result.trial, digest.slice(0,12));
    } finally {
      search.close();
    }
  }
}
