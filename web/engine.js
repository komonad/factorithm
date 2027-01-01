import { searchSession } from "./search.js";
import { download, exampleLoader, inflateAsset } from "./loading.js";
export { threadOptions } from "./search.js";

// A layout search retains its own Wasm instance across pauses and extensions.
const bundle = globalThis.fbgBundle;
const requestLimit = 1 << 20;
export const blueprintLimit = 10 << 20;
const encoded = new TextEncoder();
let compiled, downloaded, ready;

function connection() {
  const url = bundle
    ? URL.createObjectURL(new Blob([bundle.worker], { type: "text/javascript" }))
    : new URL("./worker.js", import.meta.url);
  let worker;
  let rejectPending;
  let closed = false;
  function close() {
    if (closed) return;
    closed = true;
    rejectPending?.(new DOMException("搜索已结束。", "AbortError"));
    worker?.terminate();
    if (bundle) URL.revokeObjectURL(url);
  }
  async function call(operation, config, signal, onProgress) {
    if (signal?.aborted) throw signal.reason;
    if (closed) throw new Error("搜索已结束。");
    const input = config == null ? null : encoded.encode(JSON.stringify(config));
    if (![8, 12, 13].includes(operation) && input?.byteLength > requestLimit)
      throw new Error("配置文件请求不能超过 1 MiB。");
    if (operation !== 0 && ready) {
      await ready;
      if (signal?.aborted) throw signal.reason;
      if (closed) throw new DOMException("搜索已结束。", "AbortError");
    }
    const bytes = downloaded ?? bundle?.wasm;
    const wasm = worker ? undefined : (compiled ?? bytes);
    let cancel;
    try {
      worker ??= new Worker(url, { name: "Factorithm" });
      return await new Promise((resolve, reject) => {
        rejectPending = reject;
        cancel = () => reject(signal.reason);
        signal?.addEventListener("abort", cancel, { once: true });
        worker.onerror = (event) => reject(new Error(event.message || "无法启动蓝图生成器。"));
        worker.onmessageerror = () => reject(new Error("无法读取生成结果。"));
        worker.onmessage = ({ data }) => {
          if (data.module) compiled = data.module;
          if (data.error) reject(new Error(data.error));
          else if (data.progress) onProgress?.(data.progress);
          else resolve(data.result);
        };
        const transfer = input ? [input.buffer] : [];
        try {
          worker.postMessage({ operation, input, wasm }, transfer);
        } catch (error) {
          if (error.name !== "DataCloneError" || !compiled || !bytes) throw error;
          compiled = undefined;
          worker.postMessage({ operation, input, wasm: bytes }, transfer);
        }
      });
    } catch (error) {
      close();
      throw error;
    } finally {
      rejectPending = undefined;
      if (cancel) signal?.removeEventListener("abort", cancel);
    }
  }
  return {
    call,
    close,
    fork: connection,
    get closed() {
      return closed;
    },
  };
}

function unpack(value) {
  if (value.error) throw new Error(value.error);
  return value;
}

async function run(operation, config, signal, onProgress) {
  const client = connection();
  try {
    return unpack(await client.call(operation, config, signal, onProgress));
  } finally {
    client.close();
  }
}

export const loadExample = exampleLoader(import.meta.url);

export function catalog() {
  if (bundle) return null;
  const manifest = JSON.parse(document.getElementById("fbg-catalog").textContent);
  return { ...manifest.catalog, examples: manifest.examples, wasmBytes: manifest.wasmBytes };
}

export function initialize(index, notify) {
  // All workers wait on the same download. Searches share the compiled module,
  // or the original bytes when a browser cannot clone modules.
  ready = (async () => {
    if (!globalThis.WebAssembly || !globalThis.Worker)
      throw new Error("当前浏览器无法运行 WebAssembly 或工作线程。请用新版浏览器打开。");
    if (bundle?.wasmGzip && !downloaded) {
      notify({ label: "解压离线生成器" });
      downloaded = await inflateAsset(bundle.wasmGzip, bundle.wasmBytes);
    } else if (!bundle && !downloaded) {
      downloaded = await download(new URL("./fbg.wasm", import.meta.url), index.wasmBytes,
        (state) => notify({ label: "加载求解器", decoded: true, ...state }));
    }
    notify({ label: "启动计算线程" });
    const startup = new AbortController();
    const timeout = setTimeout(() => startup.abort(new Error("计算线程启动超时，请重试。")), 45000);
    let active;
    try {
      active = await run(0, {}, startup.signal, notify);
    } catch (error) {
      downloaded = undefined;
      compiled = undefined;
      throw error;
    } finally {
      clearTimeout(timeout);
    }
    if (index && active.generator_version !== index.generator_version) {
      downloaded = compiled = undefined;
      throw new Error("网页与生成器版本不一致，请刷新网页。");
    }
    return index ?? { ...active, examples: bundle.examples };
  })();
  return ready;
}

export function estimate(config, signal) {
  return run(16, config, signal);
}

export async function plan(config, signal) {
  return run(1, config, signal);
}

export function equipment(config, signal) {
  return run(11, config, signal);
}

export async function inspect(blueprint, signal, redraw) {
  blueprint = blueprint.trim();
  if (blueprint.length > blueprintLimit || encoded.encode(blueprint).byteLength > blueprintLimit)
    throw new Error("蓝图串不能超过 10 MiB。");
  return run(8, { blueprint, redraw }, signal);
}

export async function networkExample() {
  if (bundle) return structuredClone(bundle.network);
  const response = await fetch(new URL("./network.json", import.meta.url));
  if (!response.ok) throw new Error("无法读取运输网络示例。");
  return response.json();
}

export async function network(config, generate, signal) {
  return run(generate ? 7 : 6, config, signal);
}

export function createSearch(config, client = connection(), threads = 0, reference) {
  return searchSession(config, client, threads, reference);
}
