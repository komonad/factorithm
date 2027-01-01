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
  const selected = args.filter((id) => id !== "--on-path");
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
    const search = onPath
      ? searchSession(exampleDraft(config), client(), 1)
      : searchSession(config, client(), 4);
    try {
      let best, digest;
      const result = await search.run(({ layout }) => {
        if (!layout) return;
        best = layout;
        digest = createHash("sha256").update(layout.blueprint).digest("hex");
        if (onPath && digest === records[id].blueprint_sha256) search.pause();
      }, new AbortController().signal);
      assert.equal(result.fallback, false, id);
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
