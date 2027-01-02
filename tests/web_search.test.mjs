import assert from "node:assert/strict";
import { after, test } from "node:test";
import { createSearch, threadOptions } from "../web/engine.js";
import { plannedMachines, elapsedTime, layoutWarning, searchStatus } from "../web/controls.js";
import { candidateArchive } from "../web/candidates.js";
import { bestCurve, bestMetric, journey, recordBest, taskText } from "../web/progress.js";
import { budgetError, exampleDraft, lightDevice, normalizeEffort, nextEffort, selectEffort, effortHint, stopMessage } from "../web/effort.js";

test("one-sided misses and connected supply are distinct from a delivered result", () => {
  const miss = { depth: 61, interface_width: 12, excess: 2 };
  const state = { completed: 3, trial: null, near_miss: miss, reason: "走线失败" };
  assert.match(searchStatus(state, "搜索中").note, /61×12.*超出上限 2 格/);
  state.trial = 2;
  assert.equal(searchStatus(state, "搜索中").note, "");
  state.best_metrics = { connected_supply: 0.94 };
  assert.match(searchStatus(state, "搜索中").note, /94%/);
});

test("search effort uses the active plan and counts whole seconds", () => {
  const summary = { minimum_machines: 159 };
  assert.equal(plannedMachines({ summary }), 159);
  assert.equal(plannedMachines({ summary, solver: { counts: { a: 32, b: 6 } } }), 38);
  assert.equal(plannedMachines(null), 0);
  assert.equal(elapsedTime(59899), "00:59");
  assert.equal(elapsedTime(60200), "01:00");
  assert.equal(elapsedTime(3662999), "01:01:02");
});

const nav = Object.getOwnPropertyDescriptor(globalThis, "navigator");
Object.defineProperty(globalThis, "navigator", {
  configurable: true,
  value: { hardwareConcurrency: 8 },
});
after(() => {
  if (nav) Object.defineProperty(globalThis, "navigator", nav);
  else delete globalThis.navigator;
});

test("automatic search uses half the cores, up to four, with at least one thread", () => {
  for (const [cores, expected] of [
    [1, 1],
    [2, 1],
    [3, 1],
    [5, 2],
    [6, 3],
    [8, 4],
    [23, 4],
  ]) {
    assert.equal(threadOptions(cores).auto, expected);
  }
  assert.deepEqual(threadOptions(null), { auto: 2, max: 4 });
  assert.equal(threadOptions(64).max, 16);
});

// One slow root overlaps independent branches. Scores take effect as they
// arrive, and only a completed parent can release a dependent trial.
function pool({
  attempts,
  parallelism,
  failAtStart,
  failDuring,
  miss,
  noWinner,
  interrupt,
  effort,
  reasonAt,
  threads = 4,
} = {}) {
  const events = {
    issued: [],
    received: [],
    extensions: [],
    recovered: [],
    closed: [],
    reads: [],
    resumes: [],
    peak: 0,
  };
  const config = { seed: 17 };
  if (attempts) config.attempts = attempts;
  if (effort) config.effort = effort;
  const answered = new Set();
  let releaseFirst;
  const firstReply = new Promise((resolve) => {
    releaseFirst = resolve;
  });
  const payload = '{"seed":12593690847326152453,"rate":1.0}';
  let steps = attempts ?? 4,
    committed = 0,
    clients = 0,
    active = 0;
  const best = () => {
    if (!committed || noWinner) return null;
    return answered.has(2) ? 2 : answered.values().next().value;
  };
  const layout = () => ({ search: { trial: best(), solved: committed, attempts: committed } });
  const coordinator = {
    fork() {
      const index = ++clients;
      let cached;
      return {
        close() {
          events.closed.push(index);
        },
        async call(op, value) {
          if (op === 3) {
            if (failAtStart && index === 2) throw new Error("cannot start worker");
            assert.deepEqual(value, config);
            return { steps };
          }
          if (op === 9) {
            events.extensions.push(index);
            return { steps };
          }
          if (op === 14) {
            events.reads.push(op);
            assert.equal(value.id, cached);
            assert.equal(value.trial, best());
            assert.equal(value.committed, answered.size);
            assert.equal(value.solved, answered.size);
            return miss ? { miss: true } : layout();
          }
          assert.equal(op, 13);
          assert.equal(value.payload, payload);
          events.peak = Math.max(++active, events.peak);
          if (value.trial === 0 && threads > 1) await firstReply;
          else await Promise.resolve();
          if (interrupt && value.trial === 1) stop.abort();
          active--;
          if (failDuring === "all" || (failDuring && value.trial === 1))
            throw new Error("worker crash");
          cached = value.id;
          return { ...value, cached: true };
        },
      };
    },
    close() {
      events.closed.push(0);
    },
    async call(op, input) {
      if (op === 3) return { steps, parallelism };
      if (op === 15) {
        effort = input.effort;
        events.resumes.push(effort);
        return { steps, step: committed, effort };
      }
      if (op === 9) {
        events.extensions.push(0);
        steps += input.attempts;
        return { steps };
      }
      if (op === 4) {
        answered.add(committed++);
        return {
          step: committed,
          best_trial: best(),
          solved: noWinner ? 0 : committed,
          effort,
          stop_reason: reasonAt?.(committed, effort),
        };
      }
      if (op === 10) {
        events.reads.push(op);
        return noWinner ? { error: "未找到可行布局" } : layout();
      }
      if (op === 13) {
        events.recovered.push(input.trial);
        return input;
      }
      assert.equal(op, 12);
      for (const answer of input.answers) {
        assert.equal(answer.payload, payload);
        assert.ok(!answered.has(answer.trial));
        answered.add(answer.trial);
        events.received.push(answer.trial);
        releaseFirst();
      }
      committed = answered.size;
      const tasks = [];
      const reason = reasonAt?.(committed, effort);
      for (let trial = 0; !reason && trial < steps && tasks.length < input.slots; trial++) {
        if (events.issued.includes(trial)) continue;
        const parent = trial < 4 ? null : trial - 4;
        if (parent !== null && !answered.has(parent)) continue;
        events.issued.push(trial);
        tasks.push({ trial, id: trial + 100, payload, parent, refinement: parent !== null });
      }
      return {
        tasks,
        effort,
        stop_reason: reason,
        window: committed,
        stagnant: Math.max(0, committed - 2),
        recent_gain: committed > 1 ? 0.1 : null,
        committed,
        completed: answered.size,
        best_trial: best(),
        best_id: best() == null ? null : best() + 100,
        solved: noWinner ? 0 : committed,
        unique: noWinner ? 0 : Math.min(2, committed),
        placements: noWinner ? 0 : Math.min(1, committed),
        improvements: !noWinner && answered.has(2) ? 1 : 0,
        last_improvement: noWinner ? null : answered.has(2) ? 2 : 1,
        best_metrics: best() == null ? null : { area: best() === 2 ? 60 : 72 },
        exploring: Math.min(4, committed),
        refining: Math.max(0, committed - 4),
        failures: noWinner && committed ? [{ reason: "无可用通道", count: committed }] : [],
        done: committed === steps,
      };
    },
  };
  const search = createSearch(config, coordinator, threads);
  const progress = [];
  const stop = new AbortController();
  const run = (callback) =>
    search.run((s) => {
      progress.push(s);
      callback?.(s);
    }, stop.signal);
  return { search, events, progress, stop, run };
}

test("independent branches publish cached winners before a lower-numbered trial finishes", async () => {
  const { search, events, progress, run } = pool({ attempts: 11 });
  const result = await run();
  assert.equal(events.peak, 4);
  assert.deepEqual(
    [...events.issued].sort((a, b) => a - b),
    Array.from({ length: 11 }, (_, i) => i),
  );
  assert.equal(events.received.length, 11);
  assert.equal(events.received[0], 1);
  assert.equal(progress[1].step, 1);
  assert.equal(progress[1].layout.search.trial, 1);
  assert.equal(
    progress.every((s) => s.step === s.completed),
    true,
  );
  assert.equal(result.trial, 2);
  assert.equal(result.step, 11);
  assert.equal(result.solved, 11);
  assert.equal(result.unique, 2);
  assert.equal(result.placements, 1);
  assert.equal(result.improvements, 1);
  assert.equal(result.last_improvement, 2);
  assert.equal(result.best_metrics.area, 60);
  assert.equal(result.exploring, 4);
  assert.equal(result.refining, 7);
  assert.equal(result.active, 0);
  assert.equal(searchStatus(result, "已完成").winner, "第 2 轮改进");
  assert.deepEqual(
    progress.filter((s) => s.layout).map((s) => s.layout.search.trial),
    [1, 2],
  );
  search.close();
  assert.equal(events.closed.length, 5);
});

test("a single explicit trial runs on the coordinator without allocating extra workers", async () => {
  const { run, search, events } = pool({ attempts: 1 });
  const state = await run();
  assert.equal(state.threads, 1);
  assert.equal(state.fallback, false);
  assert.equal(state.trial, 0);
  search.close();
  assert.deepEqual(events.closed, [0]);
});

test("the Rust concurrency hint caps worker allocation without changing the trial budget", async () => {
  for (const [parallelism, expected] of [
    [1, 1],
    [2, 2],
    [128, 4],
  ]) {
    const { search, events, run } = pool({ attempts: 8, parallelism });
    const state = await run();
    assert.equal(state.threads, expected);
    assert.equal(state.step, 8);
    assert.equal(state.fallback, false);
    assert.equal(events.peak, expected === 1 ? 0 : expected);
    search.close();
    assert.equal(events.closed.length, expected === 1 ? 1 : expected + 1);
  }
});

test("a live winner comes from its worker with replay only on a cache miss", async () => {
  for (const miss of [false, true]) {
    const { run, events, search } = pool({ attempts: 3, miss });
    const result = await run();
    assert.equal(result.threads, 3);
    assert.equal(events.peak, 3);
    assert.deepEqual(events.reads, miss ? [14, 10, 14, 10] : [14, 14]);
    search.close();
  }
});

test("pausing drains issued work and resuming extends the shared continuous budget", async () => {
  const { search, events, run, progress } = pool();
  const paused = await run((s) => {
    if (s.completed === 1) search.pause();
  });
  assert.ok(paused.paused);
  assert.equal(paused.step, 4);
  assert.deepEqual(events.issued, [0, 1, 2, 3]);
  assert.deepEqual(events.extensions, []);
  const snapshots = progress.filter((s) => s.layout);
  assert.equal(snapshots.at(-1).trial, 2);
  assert.equal(new Set(snapshots.map((s) => s.trial)).size, snapshots.length);
  const resumed = await run((s) => {
    if (s.step >= 6) search.pause();
  });
  assert.ok(resumed.paused);
  assert.ok(resumed.step >= 6);
  assert.deepEqual(events.extensions, [0, 1, 2, 3, 4]);
  assert.equal(events.issued.length, resumed.step);
  assert.equal(events.received.length, resumed.step);
  assert.deepEqual(
    progress.filter((s) => s.layout),
    snapshots,
  );
  search.close();
});

test("startup failure falls back to serial and a later crash retries only the lost ticket", async () => {
  const startup = pool({ attempts: 5, failAtStart: true });
  const first = await startup.run();
  assert.equal(first.threads, 1);
  assert.ok(first.fallback);
  assert.equal(first.step, 5);
  assert.deepEqual(startup.events.issued, []);
  startup.search.close();
  const crash = pool({ attempts: 7, failDuring: true });
  const second = await crash.run();
  assert.equal(second.threads, 3);
  assert.ok(second.fallback);
  assert.equal(second.step, 7);
  assert.deepEqual(crash.events.recovered, [1]);
  assert.equal(crash.events.received.length, 7);
  crash.search.close();
});

test("the coordinator completes the remaining tickets after all compute workers fail", async () => {
  const { run, search, events } = pool({ attempts: 10, failDuring: "all" });
  const state = await run();
  assert.equal(state.threads, 1);
  assert.equal(state.step, 10);
  assert.equal(state.trial, 2);
  assert.deepEqual(
    [...events.recovered].sort((a, b) => a - b),
    Array.from({ length: 10 }, (_, i) => i),
  );
  search.close();
  assert.equal(events.closed.length, 5);
});

test("a failed finite search returns the coordinator diagnostic", async () => {
  const { run, events, search } = pool({ attempts: 4, noWinner: true });
  await assert.rejects(run(), /未找到可行布局/);
  assert.deepEqual(events.reads, [10]);
  assert.equal(events.closed.length, 5);
  assert.equal(search.state.completed, 4);
  assert.deepEqual(search.state.failures, [{ reason: "无可用通道", count: 4 }]);
  assert.equal(search.state.unique, 0);
  assert.equal(search.state.placements, 0);
  assert.equal(search.state.active, 0);
});

test("aborting parallel evaluation closes every worker and suppresses stale winners", async () => {
  const { run, events, progress } = pool({ attempts: 8, interrupt: true });
  await assert.rejects(run(), { name: "AbortError" });
  assert.equal(events.closed.length, 5);
  assert.equal(progress.filter((s) => s.layout).length, 0);
});

test("a slow serial trial exposes its live slot and retains the final diagnostic", async () => {
  let release;
  const gate = new Promise((resolve) => {
    release = resolve;
  });
  const ops = [];
  const search = createSearch(
    { attempts: 1 },
    {
      async call(op) {
        ops.push(op);
        if (op === 3) return { steps: 1 };
        if (op === 10) return { error: "无可行解" };
        assert.equal(op, 4);
        await gate;
        return {
          step: 1,
          best_trial: null,
          solved: 0,
          unique: 0,
          exploring: 1,
          refining: 0,
          failures: [{ reason: "尺寸超限", count: 1 }],
        };
      },
    },
  );
  const pending = search.run(() => {}, new AbortController().signal);
  await new Promise(setImmediate);
  assert.equal(search.state.active, 1);
  assert.equal(search.state.active_refining, null);
  assert.equal(search.state.completed, 0);
  release();
  await assert.rejects(pending, /无可行解/);
  assert.deepEqual(ops, [3, 4, 10]);
  assert.equal(search.state.active, 0);
  assert.equal(search.state.completed, 1);
  assert.equal(search.state.failures[0].reason, "尺寸超限");
});

test("the last serial summary can finish without materializing an unchanged winner", async () => {
  let n = 0;
  const ops = [];
  const search = createSearch(
    { attempts: 2 },
    {
      async call(op) {
        ops.push(op);
        if (op === 3) return { steps: 2 };
        if (op === 10)
          return { search: { trial: 0, attempts: 1, solved: 1 }, metrics: { area: 40 } };
        assert.equal(op, 4);
        return {
          step: ++n,
          best_trial: 0,
          solved: n,
          unique: 1,
          improvements: 0,
          last_improvement: 1,
          best_metrics: { area: 40 },
          exploring: 1,
          refining: n - 1,
        };
      },
    },
  );
  const state = await search.run(() => {}, new AbortController().signal);
  assert.deepEqual(ops, [3, 4, 10, 4]);
  assert.equal(searchStatus(state, "已完成").winner, "第 1 轮首解");
  assert.equal(state.unique, 1);
  assert.equal(state.placements, 1);
  assert.equal(state.solved, 2);
  assert.equal(state.completed, 2);
  assert.equal(state.refining, 1);
});

test("the displayed metric uses the primary objective, including tolerance keys", () => {
  const values = {
    area: 3072,
    cost_index: 503.75,
    occupancy: 0.73452,
    machine_occupancy: 0.35721,
    input_index: 2.25,
    routing_tiles: 912,
    underground_pairs: 82,
  };
  assert.equal(bestMetric({ objective: "balanced" }, values), null);
  assert.equal(
    bestMetric({ objective: "balanced" }, { ...values, balanced: 9123.4 }).value,
    9123.4,
  );
  assert.equal(bestMetric({ objective: "cost" }, values).value, 503.75);
  assert.equal(bestMetric({ objective: "machine_occupancy" }, values).text, "35.72%");
  assert.equal(bestMetric({ objective: "alignment" }, { alignment: 7.5 }).value, 7.5);
  assert.equal(bestMetric({ optimize: ["arm_run_score"] }, { arm_run_score: 32 }).value, 32);
  assert.equal(bestMetric({ objective: "inputs" }, values).value, 2.25);
  assert.equal(bestMetric({ objective: "wiring" }, values).value, 912);
  assert.equal(bestMetric({ objective: "underground" }, values).value, 82);
  assert.equal(
    bestMetric({ objective: "area", optimize: [{ occupancy: 0.02 }, "area"] }, values).text,
    "73.45%",
  );
  assert.equal(bestMetric({ objective: "area" }, null), null);
});

test("a bounded step trace retains first and latest observations without linear interpolation", () => {
  const points = [];
  recordBest(points, 8, 24);
  recordBest(points, 8, 24);
  assert.equal(points.length, 1);
  assert.equal(bestCurve(points, 8).path, "M4 24H4");
  recordBest(points, 10, 12);
  assert.equal(bestCurve(points, 12).path, "M4 4H128V44H252");
  for (let i = 11; i <= 50000; i++) recordBest(points, i, i % 123);
  assert.ok(points.length <= 192);
  assert.equal(points[0].step, 8);
  assert.equal(points.at(-1).step, 50000);
  assert.ok(points.slice(1).every((p, i) => p.step > points[i].step));
  assert.doesNotMatch(bestCurve(points, 50000).path, /NaN|Infinity/);
});

test("editing a gallery job preserves the seed and does not inherit a replay budget", () => {
  const stored = { seed: 7, attempts: 1, per_min: { iron: 100 }, constraints: { max_area: 64 } };
  const draft = exampleDraft(stored);
  draft.per_min.iron = 120;
  draft.constraints.max_area = 80;
  assert.equal(draft.effort, "balanced");
  assert.equal(draft.seed, 7);
  assert.ok(!Object.hasOwn(draft, "attempts"));
  assert.deepEqual(stored, { seed: 7, attempts: 1, per_min: { iron: 100 }, constraints: { max_area: 64 } });
});

test("fixed rounds require a positive count and never silently limit another effort", () => {
  const draft = { effort: "balanced" };
  selectEffort(draft, "fixed");
  assert.ok(budgetError(draft));
  for (const attempts of [-1, 0, NaN, 2.5, 4294967296]) assert.ok(budgetError({ attempts }));
  draft.attempts = 23;
  assert.equal(budgetError(draft), "");
  assert.deepEqual(draft, { attempts: 23 });
  selectEffort(draft, "continuous");
  assert.deepEqual(draft, { effort: "continuous" });
  draft.attempts = 40;
  for (const mode of ["first", "balanced", "deep", "continuous"]) {
    selectEffort(draft, mode);
    assert.deepEqual(draft, { effort: mode, attempts: 40 });
  }
});

test("new editor jobs default to balanced, imported numeric budgets remain exact", () => {
  for (const [input, expected] of [
    [{}, { effort: "balanced" }],
    [{ attempts: null, effort: null }, { effort: "balanced" }],
    [{ attempts: 49 }, { attempts: 49 }],
    [
      { attempts: 13, effort: "first" },
      { attempts: 13, effort: "first" },
    ],
    [{ effort: "continuous" }, { effort: "continuous" }],
  ]) {
    normalizeEffort(input);
    assert.deepEqual(input, expected);
  }
  assert.throws(() => normalizeEffort({ effort: "fixed" }), /搜索强度/);
  assert.equal(effortHint({ attempts: 32 }), "共 32 轮");
  assert.equal(effortHint({ attempts: 32, effort: "balanced" }), "改进放缓时停止，最多 32 轮");
  assert.match(effortHint({ effort: "continuous", attempts: 70 }), /最多 70 轮/);
  assert.match(effortHint({}), /输入搜索轮数/);
  assert.deepEqual(["first", "balanced", "deep"].map(nextEffort), [
    "balanced",
    "deep",
    "continuous",
  ]);
});

test("automatic stop drains issued tickets then increases only the coordinator's effort", async () => {
  const { search, events, run } = pool({
    effort: "first",
    attempts: 16,
    reasonAt(n, level) {
      if (n && level === "first") return "first";
      if (n >= 5 && level === "balanced") return "plateau";
      if (n >= 9 && level === "deep") return "plateau";
      return null;
    },
  });
  const first = await run();
  assert.equal(first.completed, 4);
  assert.equal(first.stop_reason, "first");
  assert.equal(first.active, 0);
  assert.deepEqual(events.issued, [0, 1, 2, 3]);
  assert.match(stopMessage(first), /可行/);
  const second = await run();
  assert.equal(second.effort, "balanced");
  assert.equal(second.completed, 8);
  assert.equal(second.recent_gain, 0.1);
  assert.equal(second.window, 8);
  assert.equal(second.stagnant, 6);
  assert.match(stopMessage(second), /6 轮/);
  assert.equal((await run()).effort, "deep");
  const end = await run();
  assert.equal(end.completed, 16);
  assert.equal(end.stop_reason, null);
  assert.equal(end.effort, "continuous");
  assert.deepEqual(events.resumes, ["balanced", "deep", "continuous"]);
  assert.equal(new Set(events.received).size, 16);
  assert.deepEqual(events.closed, []);
  search.close();
});

test("a result arriving during automatic drain can reopen dispatch", async () => {
  const { search, run, events, progress } = pool({
    attempts: 8,
    effort: "balanced",
    reasonAt: (n) => (n === 1 ? "plateau" : null),
  });
  const state = await run();
  assert.ok(progress.some((s) => s.stop_reason === "plateau"));
  assert.equal(state.completed, 8);
  assert.equal(state.stop_reason, null);
  assert.deepEqual(events.resumes, []);
  search.close();
});

test("an open-ended serial search can resume after no layout without throwing or rerunning any trial", async () => {
  const { search, run, events } = pool({
    threads: 1,
    effort: "balanced",
    noWinner: true,
    reasonAt: (n, effort) => (n >= 2 && effort === "balanced" ? "no_layout" : null),
  });
  const state = await run();
  assert.equal(state.completed, 2);
  assert.equal(state.trial, null);
  assert.equal(state.stop_reason, "no_layout");
  assert.match(stopMessage(state), /2 轮/);
  assert.deepEqual(events.reads, []);
  const paused = await run((s) => {
    if (s.step === 4) search.pause();
  });
  assert.equal(paused.completed, 4);
  assert.equal(paused.stop_reason, null);
  assert.equal(paused.paused, true);
  const resumed = await run((s) => {
    if (s.step === 5) search.pause();
  });
  assert.equal(resumed.completed, 5);
  assert.deepEqual(events.extensions, [0]);
  assert.deepEqual(events.resumes, ["deep"]);
  search.close();
});

test("a new winning layout can come from a previous trial", async () => {
  let step = 0;
  const client = {
    async call(op) {
      if (op === 3) return { steps: 3 };
      if (op === 4) return {
        step: ++step, solved: step, best_trial: 0,
        best_signature: step === 1 ? "abc" : "def",
      };
      if (op === 10) return { search: { trial: 0 }, blueprint: "layout-" + step };
      assert.fail("unexpected engine call " + op);
    },
  };
  const seen = [];
  await createSearch({ attempts: 3 }, client, 1).run(({ layout }) => {
    if (layout) seen.push(layout.blueprint);
  }, new AbortController().signal);
  assert.deepEqual(seen, ["layout-1", "layout-2"]);
});

test("layout targets report excess, percentage points and minimum inlet counts", () => {
  const message = layoutWarning(
    [
      { key: "max_depth", actual: 34, limit: 30, delta: 4 },
      { key: "min_machine_occupancy", actual: 0.35, limit: 0.4, delta: 0.05 },
      { key: "minimum_input_belts", actual: 4, limit: 3 },
    ],
    [
      { key: "max_depth", label: "最大进深" },
      { key: "min_machine_occupancy", label: "最低生产建筑占地率", percent: true },
    ],
  );
  assert.match(message, /进深 34（目标 30，超出 4）/);
  assert.match(message, /生产建筑占地率 35%（目标 40%，差 5 个百分点）/);
  assert.match(message, /输入带 4（目标 3，超出 1）/);
  assert.equal(layoutWarning([
    { key: "max_interface_width", actual: 26, limit: 25, delta: 1 },
    { key: "max_depth", actual: 110, limit: 70, delta: 40 },
    { key: "minimum_input_belts", actual: 4, limit: 3 },
  ], [{ key: "max_depth", label: "最大进深" }], true),
  "接口宽度超出 1 格 · 进深超出 40 格 · 输入带超出 1");
  const state = { completed: 3, stop_reason: "no_layout", reason: "布线剩余 2 处冲突" };
  assert.match(stopMessage(state), /2 处冲突/);
  assert.match(stopMessage({ ...state, solved: 1 }), /已保留/);
});

test("a candidate index survives route stages while trial progress stays separate", async () => {
  const client = {
    async call(op, input, signal, update) {
      if (op === 3) return { steps: 1 };
      if (op === 4) {
        update({ batch: { label: "排布", index: 2, count: 7 } });
        update({ label: "布线", index: 4, count: 12 });
        update({ route: true, failure: "通路冲突" });
        update({ preview: { blueprint: "p", metrics: { depth: 30, interface_width: 22 } } });
        update({ preview: { blueprint: "p2", metrics: { depth: 29, interface_width: 22 } } });
        return { step: 1, solved: 1, best_trial: 0 };
      }
      if (op === 10) return { search: { trial: 0 }, blueprint: "q" };
      assert.fail("unexpected call " + op);
    },
  };
  const events = [];
  const search = createSearch({ attempts: 1 }, client, 1);
  const last = await search.run((event) => events.push(event), new AbortController().signal);
  const first = events.find((v) => v.preview);
  assert.equal(first.completed, 0);
  assert.equal(first.routes, 1);
  assert.equal(first.lastConflict, "通路冲突");
  const previews = events.filter((v) => v.preview);
  assert.deepEqual(previews.map((e) => e.preview.blueprint), ["p", "p2"]);
  assert.deepEqual(previews.map((e) => e.previewSize), [[30, 22], [29, 22]]);
  assert.equal(previews[1].completed, 0);
  assert.equal(previews[1].previews, 2);
  assert.equal(last.previewed, false);
  assert.equal(last.previewSize, null);
  assert.equal(taskText(first.tasks[0]), "第 1 轮 · 排布 2/7 · 布线 4 / 12");
  assert.equal(last.completed, 1);
  assert.equal(last.tasks.length, 0);
  search.close();
});

test("a constrained device uses one automatic slot and still permits an explicit thread count", () => {
  assert.equal(lightDevice({ userAgentData: { mobile: true } }, false), true);
  assert.equal(lightDevice({ deviceMemory: 2 }, false), true);
  assert.equal(lightDevice({ deviceMemory: 8 }, true), true);
  assert.equal(lightDevice({ deviceMemory: 8 }, false), false);
  assert.deepEqual(threadOptions(8, true), { auto: 1, max: 8 });
  assert.deepEqual(threadOptions(8, false), { auto: 4, max: 8 });
});

test("a displayed layout survives a weaker first pass and retains its search record", async () => {
  const reference = { metrics: { area: 90 }, search: { attempts: 5, solved: 4 } };
  const calls = [];
  const events = [];
  const search = createSearch({ effort: "first" }, {
    async call(op, data, signal, onProgress) {
      calls.push(op);
      if (op === 3) return { steps: 5 };
      if (op === 4) {
        onProgress({ preview: { metrics: { area: 121 } } });
        return { best_trial: 0, solved: 1, stop_reason: "first", best_metrics: { area: 110 } };
      }
      assert.equal(op, 17);
      assert.deepEqual(data, reference.metrics);
      return { retain: true };
    },
  }, 1, reference);
  await search.run((e) => events.push(e), new AbortController().signal);
  assert.deepEqual(calls, [3, 4, 17]);
  assert.equal(events.at(-1).retained, true);
  assert.ok(events.every((e) => !e.preview && !e.layout));
  assert.deepEqual(reference.search, { attempts: 5, solved: 4 });
});

test("the candidate journey follows retries, supply and the first usable layout", () => {
  const state = { trial: null, tasks: [], effort: "first" };
  const step = () => journey(state, "搜索中", true);
  assert.match(step().title, /物料.*1\/5/);
  state.planned = true;
  state.tasks.push({ phase: 1, batch: { index: 2, count: 8 } });
  assert.match(step().detail, /2 \/ 8/);
  state.tasks[0] = { phase: 2, conflicts: 9, least: 4 };
  assert.match(step().title, /管带.*3\/5/);
  assert.match(step().work, /9 处/);
  assert.match(step().detail, /4 处/);
  state.tasks[0] = { phase: 3 };
  assert.match(step().title, /校核.*4\/5/);
  state.trial = 0;
  state.best_metrics = { connected_supply: 0.875 };
  state.nearestSupply = 0.875;
  state.furthest = 3;
  state.tasks[0] = { phase: 1 };
  assert.match(step().next, /87.5%/);
  assert.match(journey(state, "停止", false).work, /校核/);
  state.best_metrics = { connected_supply: 1, foreign_contacts: 1 };
  assert.equal(step().current, 1);
  state.best_metrics = { connected_supply: null };
  assert.equal(step().current, 5);
  state.best_metrics = { connected_supply: 1 };
  assert.equal(journey(state, "完成", false).title, "蓝图可用");
  state.retained = true;
  assert.match(journey(state, "完成", false).title, /保留/);
  state.trial = null;
  state.retained = false;
  state.previewed = true;
  assert.equal(step().current, 5);
  state.effort = "balanced";
  state.stagnant = 6;
  assert.match(step().detail, /6 轮/);
});

test("candidate history preserves the incumbent and scalar metrics under eviction", () => {
  const history = candidateArchive(4, 2);
  const sample = (signature, area) => ({
    signature, metrics: { area, pipe_tiles: 0, ignored: [1], connected_supply: null },
  });
  const board = { layout: { entities: [1, 2, 3] } };
  history.add(sample("original", 20), 0, board, true);
  history.add(sample("winner", 16), 15);
  history.add({ signature: "winner", metrics: { arms: 4 } }, 30, board);
  assert.equal(history.count, 1);
  assert.deepEqual(history.entries()[0].metrics, { area: 16, pipe_tiles: 0, arms: 4 });
  assert.equal(history.entries()[0].time, 15);
  for (let i = 1; i <= 5; i++) history.add(sample("other" + i, 20 + i), 40 + i);
  assert.equal(history.size, 4);
  assert.deepEqual(history.entries().map((row) => row.signature), ["winner", "other5", "other4", "original"]);
  history.add(sample("other5", 25), 100, board);
  assert.equal(history.count, 6);
  assert.equal(history.leader, "other5");
  assert.equal(history.entries().filter((row) => row.layout).length, 2);
  assert.equal(history.entries().find((row) => row.reference).layout, undefined);
  history.clear();
  assert.equal(history.size, 0);
  assert.equal(history.count, 0);
  assert.equal(history.leader, null);
});

test("restored drawings group repeated measurements while preserving distinct routes and promotions", () => {
  const history = candidateArchive();
  const metrics = {
    depth: 32, interface_width: 20, area: 640, non_routing_occupancy: 0.6, machine_occupancy: 0.3,
    belt_tiles: 85, pipe_tiles: 0, machines: 21, arms: 32, splitters: 3, pattern_score: 80,
  };
  const layout = { layout: { entities: [] } };
  history.add({ signature: "original", metrics }, 0, layout, true);
  history.add({ signature: "a", metrics: { ...metrics, machine_occupancy: 0.1 + 0.2 } }, 80);
  assert.equal(history.size, 1);
  assert.equal(history.count, 0);
  history.add({ signature: "b", metrics: { ...metrics, pattern_score: 79 } }, 90);
  history.add({ signature: "c", metrics, deficit: true }, 100);
  history.add({ signature: "d", metrics: { area: 640 } }, 110);
  history.add({ signature: "a", metrics }, 120, layout);
  assert.deepEqual(history.entries().map((row) => row.signature), ["a", "d", "c", "b", "original"]);
  history.clear();
  history.add({ signature: "known", metrics }, 0, layout, true);
  history.add({ signature: "other", metrics }, 10);
  assert.equal(history.size, 2);
});

test("large blueprints keep the selected drawing while limiting historical entities", () => {
  const history = candidateArchive(1);
  const layout = { layout: { entities: new Array(8200) } };
  history.add({ signature: "reference" }, 0, layout, true);
  history.add({ signature: "large" }, 10, layout);
  history.add({ signature: "other" }, 20);
  const [selected, previous] = history.entries();
  assert.equal(selected.layout, layout);
  assert.equal(previous.reference, true);
  assert.equal(previous.layout, undefined);
});
