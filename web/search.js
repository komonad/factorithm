import { lightDevice, nextEffort } from "./effort.js";

export function threadOptions(cores = globalThis.navigator?.hardwareConcurrency, light = lightDevice()) {
  const max = Number.isInteger(cores) && cores > 0 ? Math.min(cores, 16) : 4;
  const auto = light ? 1 : Math.max(1, Math.min(4, Math.floor(max / 2)));
  return { auto, max };
}

async function call(client, op, input, signal, progress) {
  signal.throwIfAborted();
  const value = await client.call(op, input, signal, progress);
  signal.throwIfAborted();
  if (value.error) throw new Error(value.error);
  return value;
}

// Throttle open-ended runs whose trials fail before doing expensive geometry work.
async function throttle(started, threads = 1) {
  const interval = Math.max(1000 / 60, 50 / threads);
  const remaining = interval - (performance.now() - started);
  if (remaining > 0) await new Promise((resolve) => setTimeout(resolve, remaining));
}

export function searchSession(config, coordinator, requested, reference) {
  const limit = config.attempts ?? null;
  const { auto, max } = threadOptions();
  const count = Number.isInteger(requested) && requested > 0 ? requested : auto;
  // The latest successful ticket stays in its worker's Wasm memory until replaced.
  const workers = new Map();
  const clients = () => [...workers.keys()];
  let threads = coordinator.fork ? Math.min(count, max, limit ?? Infinity) : 1;
  let parallel = false;
  let fallback = false;
  let step = 0;
  let completed = 0;
  let steps = 0;
  let paused = false;
  let running = false;
  let trial = null;
  let signature = null;
  let solved = 0;
  let reason = "";
  let near_miss = null;
  let unique = 0;
  let placements = 0;
  let improvements = 0;
  let last_improvement = null;
  let best_metrics = null;
  let violations = [];
  let retained = Boolean(reference);
  let exploring = 0;
  let refining = 0;
  let failures = [];
  let effort = config.effort ?? null;
  let stopReason = null;
  let stagnant = 0;
  let recentGain = null;
  let windowSize = 0;
  const active = new Map();
  let previews = 0;
  let previewSize = null;
  let previewRound = null;
  let planned = false;
  let furthest = 0;
  let nearestSupply = 0;
  let placementCount = 0;
  let lastRejected = "";
  let lastUpdate = -Infinity;
  let routes = 0;
  let routed = 0;
  let lastConflict = "";
  const tasks = new Map();
  const state = () => ({
    step,
    completed,
    limit,
    trial,
    solved,
    reason,
    near_miss,
    paused,
    threads: Math.max(threads, active.size),
    fallback,
    unique,
    placements,
    improvements,
    last_improvement,
    best_metrics,
    violations,
    retained,
    exploring,
    refining,
    failures,
    effort,
    stop_reason: stopReason,
    stagnant,
    recent_gain: recentGain,
    window: windowSize,
    previewed: previews > 0 && trial == null,
    previews,
    previewSize: trial == null ? previewSize : null,
    planned,
    furthest,
    placementCount,
    nearestSupply,
    lastRejected,
    tasks: [...tasks.values()].sort((a, b) => b.phase - a.phase),
    routes,
    routed,
    lastConflict,
    active: active.size,
    active_refining: parallel ? [...active.values()].filter(Boolean).length : null,
  });

  // Track work actually in flight. Queued replies and idle workers are not computing trials.
  async function compute(worker, signal, report, task) {
    active.set(worker, task?.refinement);
    const thread = worker === coordinator ? 1 : clients().indexOf(worker) + 1;
    const round = (task?.trial ?? step) + 1;
    const work = { thread, round, phase: 1, label: task?.refinement ? "局部优化" : "排布生产单元" };
    tasks.set(worker, work);
    const notify = (update) => {
      if (signal.aborted || !active.has(worker)) return;
      const transition = update.phase && work.phase !== update.phase;
      if (update.preview) {
        if (trial != null || reference) return;
        if (previewSize && work.round !== previewRound) return;
        previewRound = work.round;
        previews++;
        const { depth, interface_width: width } = update.preview.metrics ?? {};
        previewSize = depth && width ? [depth, width] : null;
      } else if (update.candidate) {
        const { deficit, metrics } = update.candidate;
        if (deficit) {
          if (metrics?.lane_collisions > 0 || metrics?.foreign_contacts > 0) {
            lastRejected = "上次走线有冲突";
          } else {
            nearestSupply = Math.max(nearestSupply, metrics?.connected_supply ?? 0);
            lastRejected = "分支供料不足";
          }
        }
        furthest = Math.max(furthest, 3);
      } else if (update.batch) {
        work.phase = 1;
        work.least = work.conflicts = undefined;
        work.batch = update.batch;
        work.label = "";
        work.index = work.count = undefined;
      } else if (update.route) {
        routes++;
        if (update.failure) {
          lastConflict = update.failure;
          lastRejected = "上次布线未接通";
        } else {
          routed++;
          furthest = Math.max(furthest, 3);
        }
      } else if (update.phase) {
        work.phase = update.phase;
        work.label = update.label;
        work.index = work.count = undefined;
        work.least = work.conflicts = undefined;
        if (transition && work.phase === 1) work.batch = undefined;
        if (update.startPlacement) placementCount++;
        furthest = Math.max(furthest, work.phase);
      } else if (update.conflicts != null) {
        if (work.phase !== 2) return;
        work.conflicts = update.conflicts;
        work.least = update.least;
      } else if (update.label) {
        work.label = update.label;
        work.index = update.index;
        work.count = update.count;
      }
      tasks.set(worker, { ...work });
      // Expensive samples and complete admissions survive display throttling.
      const now = performance.now();
      if (!transition && !update.candidate && !update.preview && !update.batch && now - lastUpdate < 100) return;
      lastUpdate = now;
      const first = tasks.values().next().value;
      report({ label: first?.label, preview: update.preview, candidate: update.candidate });
    };
    try {
      return await call(worker, task ? 13 : 4, task ?? null, signal, notify);
    } finally {
      active.delete(worker);
      tasks.delete(worker);
    }
  }

  function retire(worker) {
    worker.close?.();
    workers.delete(worker);
    threads = Math.max(workers.size, 1);
    fallback = true;
  }

  async function start(signal, report) {
    const init = await call(coordinator, 3, config, signal, report);
    steps = init.steps;
    planned = true;
    furthest = 1;
    // Rust bounds the number of independent branches across the whole search.
    if (Number.isSafeInteger(init.parallelism) && init.parallelism > 0)
      threads = Math.min(threads, init.parallelism);
    parallel = threads > 1;
    if (!parallel) return;
    try {
      for (let i = 0; i < threads; i++) workers.set(coordinator.fork(), null);
      await Promise.all(clients().map((worker) => call(worker, 3, config, signal)));
    } catch {
      signal.throwIfAborted();
      // No tasks have been issued yet. The coordinator can use its serial cursor.
      for (const worker of workers.keys()) retire(worker);
      threads = 1;
      fallback = true;
      parallel = false;
    }
  }

  async function extend(signal) {
    const extra = { attempts: Math.max(steps, 16) };
    ({ steps } = await call(coordinator, 9, extra, signal));
    await Promise.all(
      clients().map(async (worker) => {
        try {
          await call(worker, 9, extra, signal);
        } catch {
          signal.throwIfAborted();
          retire(worker);
        }
      }),
    );
  }

  async function resume(signal) {
    const more = nextEffort(effort);
    if (!more) throw new Error("当前搜索无法继续，请重新生成。");
    // Workers evaluate individual layouts. Only the coordinator monitors convergence.
    const state = await call(coordinator, 15, { effort: more }, signal);
    if (state.effort !== more || state.step !== step || state.steps !== steps)
      throw new Error("继续搜索的进度与当前任务不一致。");
    effort = more;
    stopReason = null;
    recentGain = null;
    windowSize = 0;
    stagnant = 0;
  }

  async function publish(summary, signal, report, owner) {
    if (!summary.search && !Object.hasOwn(summary, "best_trial"))
      throw new Error("计算模块与网页版本不匹配，请刷新页面。");
    const winner = summary.search?.trial ?? summary.best_trial;
    const changed = winner != null && (winner !== trial || (summary.best_signature ?? null) !== signature);
    let layout;
    if (changed && reference) {
      const verdict = await call(coordinator, 17, reference.metrics, signal);
      const restore = verdict.retain && !retained;
      retained = verdict.retain;
      if (restore) layout = reference;
    }
    if (changed && !retained) {
      if (owner) {
        try {
          const hit = await call(
            owner,
            14,
            {
              id: summary.best_id,
              trial: winner,
              committed: step,
              solved: summary.solved,
            },
            signal,
          );
          if (hit.search?.trial === winner) layout = hit;
        } catch {
          signal.throwIfAborted();
        }
      }
      if (!layout) layout = summary.search ? summary : await call(coordinator, 10, null, signal);
    }
    if (layout || retained) violations = (retained ? reference : layout).search?.violations ?? [];
    const stats = summary.search ?? summary;
    solved = stats.solved;
    unique = stats.unique ?? (solved <= 1 ? solved : null);
    placements = stats.placements ?? (unique <= 1 ? unique : null);
    improvements = stats.improvements ?? improvements + Number(changed && trial != null);
    last_improvement = stats.last_improvement ?? (changed ? completed : last_improvement);
    best_metrics = stats.best_metrics ?? summary.metrics ?? layout?.metrics ?? best_metrics;
    exploring = stats.exploring ?? null;
    refining = stats.refining ?? null;
    failures = stats.failures ?? [];
    effort = stats.effort ?? effort;
    stopReason = stats.stop_reason ?? null;
    stagnant = stats.stagnant ?? 0;
    recentGain = stats.recent_gain ?? null;
    windowSize = stats.window ?? 0;
    reason = summary.reason || "";
    near_miss = stats.near_miss ?? null;
    trial = winner;
    signature = summary.best_signature ?? null;
    report({ layout, winner: signature });
  }

  async function serial(signal, report) {
    while (!paused && (limit === null || step < limit)) {
      const started = performance.now();
      if (limit === null && step + 1 >= steps) {
        await extend(signal);
        if (paused) break;
      }
      const summary = await compute(coordinator, signal, report);
      completed = ++step;
      await publish(summary, signal, report);
      if (step === limit && trial === null) await call(coordinator, 10, null, signal);
      if (stopReason) return;
      if (limit === null && !paused) await throttle(started);
    }
  }

  async function dispatch(signal, report) {
    const pending = new Set();
    const ready = [];
    let wake;
    let answers = [];

    // Each worker holds at most one ticket. Queue its answer once, even when
    // the same long-running branch overlaps many short independent trials.
    function evaluate(worker, task) {
      pending.add(worker);
      const finish = (event) => {
        ready.push({ worker, ...event });
        wake?.();
      };
      compute(worker, signal, report, task).then(
        (answer) => finish({ answer }),
        () => finish({ task }),
      );
    }

    while (!paused || pending.size || answers.length) {
      const started = performance.now();
      if (step === steps && !pending.size && !answers.length) {
        if (limit !== null) return;
        await extend(signal);
        if (paused) return;
      }
      const idle = clients().filter((worker) => !pending.has(worker));
      // Draining issued tickets preserves the branch frontier across pauses.
      const slots = paused ? 0 : workers.size ? idle.length : 1;
      const status = await call(coordinator, 12, { slots, answers }, signal);
      if (status.tasks.length > slots) throw new Error("并行搜索返回了过多任务。");
      // A winner read occupies one compute slot even if Rust must replay it.
      const winner = status.best_trial != null &&
        (status.best_trial !== trial || (status.best_signature ?? null) !== signature);
      const owner =
        winner && status.best_id != null
          ? idle.find((worker) => workers.get(worker) === status.best_id)
          : null;
      const reserved = winner ? idle.indexOf(owner || idle[0]) : -1;
      for (const [i, task] of status.tasks.entries()) {
        if (i !== reserved && idle[i]) evaluate(idle[i], task);
      }
      if (answers.length) {
        step = status.committed;
        completed = status.completed;
        await publish(status, signal, report, owner);
      }
      if (reserved >= 0 && status.tasks[reserved]) evaluate(idle[reserved], status.tasks[reserved]);
      answers = [];
      if (step === limit && !pending.size) {
        // Ask Rust for the full diagnostic when the finite budget has no feasible winner.
        if (trial === null) await call(coordinator, 10, null, signal);
        return;
      }
      // In-flight work can improve the winner and reopen dispatch. Only the
      // final summary with an empty queue can suspend the search.
      if (stopReason && !pending.size && !status.tasks.length) return;
      if (limit === null && !paused && status.completed) await throttle(started, threads);
      if (status.done && !pending.size) continue;
      if (!workers.size && status.tasks.length) {
        answers.push(await compute(coordinator, signal, report, status.tasks[0]));
      } else if (pending.size) {
        if (!ready.length)
          await new Promise((resolve) => {
            wake = resolve;
          });
        wake = undefined;
        signal.throwIfAborted();
        const { worker, answer, task } = ready.shift();
        pending.delete(worker);
        if (task) {
          // Evaluations are pure. Recompute only the lost ticket, then commit its ID once.
          retire(worker);
          answers.push(await compute(coordinator, signal, report, task));
        } else {
          if (answer.cached) workers.set(worker, answer.id);
          answers.push(answer);
        }
      } else if (!paused) {
        throw new Error("并行搜索未能分配下一轮任务。");
      }
    }
  }

  function close() {
    active.clear();
    tasks.clear();
    coordinator.close?.();
    for (const worker of workers.keys()) worker.close?.();
    workers.clear();
  }

  return {
    close,
    pause() {
      paused = true;
    },
    get state() {
      return state();
    },
    async run(onProgress, signal) {
      if (running) throw new Error("搜索正在运行。");
      running = true;
      paused = false;
      const report = (update) => {
        signal.throwIfAborted();
        onProgress({ ...state(), ...update });
      };
      try {
        if (!steps) await start(signal, report);
        else if (stopReason && step !== limit) await resume(signal);
        report();
        await (parallel ? dispatch : serial)(signal, report);
        signal.throwIfAborted();
        return state();
      } catch (error) {
        close();
        throw error;
      } finally {
        running = false;
      }
    },
  };
}
