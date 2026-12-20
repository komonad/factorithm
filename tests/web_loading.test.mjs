import assert from "node:assert/strict";
import { test } from "node:test";
import { gzipSync } from "node:zlib";
import { download, exampleLoader, inflateAsset } from "../web/loading.js";

const asset = new URL("https://example.org/blueprints/fbg.wasm?v=1");

test("offline previews inflate on demand and share one decoded result", async () => {
  const value = { blueprint: "0Z", layout: { entities: [[0, 1]] }, metrics: { width: 6 }, title: "绿板" };
  const bytes = Buffer.from(JSON.stringify(value));
  const source = { gzip: gzipSync(bytes).toString("base64"), preview: { bytes: bytes.length } };
  const load = exampleLoader("data:text/javascript;base64,", () => assert.fail("unexpected download"));
  const first = load(source);
  assert.equal(load(source), first);
  assert.deepEqual(await first, value);
  assert.equal(await load(source), source.result);
  await assert.rejects(inflateAsset(source.gzip, bytes.length + 1), /长度不符/);
});

test("a compressed offline engine starts without a network request", async (t) => {
  const saved = globalThis.Worker;
  t.after(() => {
    delete globalThis.fbgBundle;
    if (saved) globalThis.Worker = saved;
    else delete globalThis.Worker;
  });
  const bytes = Buffer.from([0, 97, 115, 109, 1, 0, 0, 0]);
  globalThis.fbgBundle = {
    wasmGzip: gzipSync(bytes).toString("base64"), wasmBytes: bytes.length, examples: [], worker: "",
  };
  mockFetch(t, () => assert.fail("offline startup made an HTTP request"));
  globalThis.Worker = class {
    postMessage({ wasm }) {
      assert.deepEqual([...wasm], [...bytes]);
      this.onmessage({ data: { result: { version: "v" } } });
    }
    terminate() {}
  };
  const engine = await import("../web/engine.js?embedded-gzip");
  const labels = [];
  const data = await engine.initialize(null, ({ label }) => labels.push(label));
  assert.ok(labels.includes("解压离线生成器"));
  assert.equal(data.version, "v");
});

function mockFetch(t, fake) {
  const original = globalThis.fetch;
  t.after(() => { globalThis.fetch = original; });
  globalThis.fetch = fake;
}

test("download progress uses decoded bytes even when the response length is compressed", async (t) => {
  mockFetch(t, () => new Response(new ReadableStream({
    start(controller) {
      controller.enqueue(Uint8Array.of(1, 2));
      controller.enqueue(Uint8Array.of(3, 4, 5));
      controller.close();
    },
  }), { headers: { "Content-Length": "3", "Content-Encoding": "gzip" } }));
  const states = [];
  const bytes = await download(asset, 5, (state) => states.push(state));
  assert.deepEqual([...bytes], [1, 2, 3, 4, 5]);
  assert.deepEqual(states.map(({ bytes, size }) => [bytes, size]), [[0, 5], [2, 5], [5, 5]]);
});

test("an interrupted or stale response retries once outside the HTTP cache", async (t) => {
  const calls = [];
  mockFetch(t, (url, options) => {
    calls.push([url.href, options.cache]);
    return new Response(calls.length === 1 ? "x" : "abc");
  });
  const states = [];
  const bytes = await download(asset, 3, (state) => states.push(state));
  assert.deepEqual(calls, [[asset.href, "default"], [asset.href, "reload"]]);
  assert.deepEqual(states.at(-1), { bytes: 3, size: 3, retry: true });
  assert.equal(new TextDecoder().decode(bytes), "abc");
});

test("a mobile fetch failure and a stalled download identify the affected file", async (t) => {
  mockFetch(t, () => { throw new TypeError("Load failed"); });
  await assert.rejects(download(asset, 1), /fbg\.wasm.*网络.*重试/);
  mockFetch(t, (_, { signal }) => new Promise((_, reject) => {
    signal.addEventListener("abort", () => reject(signal.reason));
  }));
  await assert.rejects(download(asset, 1, null, 8), /fbg\.wasm.*超时/);
});

test("a missing file reports its HTTP status without repeating a 404 request", async (t) => {
  let attempts = 0;
  mockFetch(t, () => {
    attempts++;
    return new Response(null, { status: 404 });
  });
  await assert.rejects(download(asset, 10), /fbg\.wasm.*HTTP 404/);
  assert.equal(attempts, 1);
});

test("thumbnail and deep link share a versioned request and can retry after failure", async () => {
  const source = { id: "science-75", preview: { bytes: 100 } };
  const result = { blueprint: "0abcdef", layout: { entities: [[0]] }, metrics: { depth: 216 } };
  const calls = [];
  const load = exampleLoader("https://example.org/project/engine.js?v=123", async (url, size) => {
    calls.push([url.href, size]);
    if (calls.length === 1) throw new Error("interrupted");
    return new TextEncoder().encode(JSON.stringify(result));
  });
  const thumbnail = load(source);
  assert.equal(load(source), thumbnail);
  await assert.rejects(thumbnail, /interrupted/);
  assert.deepEqual(await load(source), result);
  assert.equal(await load(source), source.result);
  assert.deepEqual(calls, Array(2).fill(["https://example.org/project/examples/science-75.json?v=123", 100]));
  assert.equal(await load({ result }), result);
});

test("failed engine initialization leaves an embedded example readable and retry starts one download", async (t) => {
  const worker = globalThis.Worker;
  t.after(() => {
    if (worker) globalThis.Worker = worker;
    else delete globalThis.Worker;
  });
  const operations = [];
  globalThis.Worker = class {
    postMessage({ operation, wasm }) {
      operations.push(operation);
      assert.deepEqual([...wasm], [1, 2]);
      this.onmessage({ data: { result: { generator_version: "1" } } });
    }
    terminate() {}
  };
  const engine = await import("../web/engine.js?initialization");
  let downloads = 0;
  mockFetch(t, () => {
    downloads++;
    if (downloads === 1) return new Response(null, { status: 404 });
    return new Response(Uint8Array.of(1, 2));
  });
  const index = { generator_version: "1", wasmBytes: 2, examples: [{ result: { id: "visible" } }] };
  await assert.rejects(engine.initialize(index, () => {}), /HTTP 404/);
  assert.equal((await engine.loadExample(index.examples[0])).id, "visible");
  const init = engine.initialize(index, () => {});
  const plan = engine.plan({});
  assert.equal(await init, index);
  await plan;
  assert.deepEqual(operations, [0, 1]);
  assert.equal(downloads, 2);
});

test("an offline worker can reuse embedded bytes when the browser cannot clone a compiled module", async (t) => {
  const worker = globalThis.Worker;
  t.after(() => {
    delete globalThis.fbgBundle;
    if (worker) globalThis.Worker = worker;
    else delete globalThis.Worker;
  });
  mockFetch(t, () => assert.fail("offline startup made an HTTP request"));
  const module = {};
  const attempts = [];
  globalThis.fbgBundle = { worker: "", wasm: "embedded", examples: [{ result: {} }] };
  globalThis.Worker = class {
    postMessage({ operation, wasm }) {
      attempts.push(wasm);
      if (wasm === module) throw new DOMException("Unavailable", "DataCloneError");
      this.onmessage({ data: { result: {}, module: operation === 0 ? module : null } });
    }
    terminate() {}
  };
  const engine = await import("../web/engine.js?offline");
  assert.equal(engine.catalog(), null);
  const index = await engine.initialize(null, () => {});
  assert.equal(index.examples[0].result, await engine.loadExample(index.examples[0]));
  await engine.plan({});
  assert.deepEqual(attempts, ["embedded", module, "embedded"]);
});
