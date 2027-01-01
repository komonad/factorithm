import { $, element, elapsedTime, number, searchStatus } from "./controls.js";
import { stopMessage } from "./effort.js";

const metrics = {
  balanced: ["balanced", "综合评分", ""],
  area: ["area", "面积", " 格"],
  compact: ["compact", "占地与物流合计", " 格"],
  cohesion_cost: ["cohesion_cost", "内聚排布代价", " 格"],
  beacon_run_score: ["beacon_run_score", "塔排平方分", ""],
  machine_run_score: ["machine_run_score", "机器排平方分", ""],
  arm_run_score: ["arm_run_score", "机械臂排平方分", ""],
  row_score: ["row_score", "成排总分", ""],
  alignment: ["alignment", "设备成排分", ""],
  pattern_score: ["pattern_score", "排布规律度", " 分"],
  layout_complexity: ["layout_complexity", "布局复杂度", ""],
  belt_changes: ["belt_changes", "传送带变化点", "处"],
  double_beacon_span: ["double_beacon_span", "背靠背塔排重叠", " 格"],
  logistics_tiles: ["logistics_tiles", "物流用量", " 格"],
  occupancy: ["occupancy", "地面利用率", "%"],
  machine_occupancy: ["machine_occupancy", "生产建筑占地率", "%"],
  non_routing_occupancy: ["non_routing_occupancy", "非管带占地率", "%"],
  manhattan_hull: ["manhattan_hull", "整厂曼哈顿凸包", " 格"],
  used_fraction: ["used_fraction", "地面利用率", "%"],
  ups: ["ups", "UPS 估算代价", ""],
  ups_entities: ["ups_entities", "设备合计", " 台"],
  belt_hand_contacts: ["belt_hand_contacts", "接带端点", " 个"],
  arms: ["arms", "机械臂", " 个"],
  machines: ["machines", "机器", " 台"],
  entities: ["entities", "实体", " 个"],
  underground: ["underground_pairs", "地下带", " 对"],
  wiring: ["routing_tiles", "走线", " 格"],
  belts: ["belt_tiles", "传送带", " 格"],
  pipes: ["pipe_tiles", "管道", " 格"],
  cost: ["cost_index", "造价指数", ""],
  inputs: ["input_index", "输入指数", ""],
  interface_width: ["interface_width", "接口宽度", " 格"],
  depth: ["depth", "长度", " 格"],
  direct: ["direct", "直插机械臂", " 个"],
  shared_rows: ["across_rows", "跨排共享塔", " 座"],
  beacons: ["beacons", "插件塔", " 座"],
  pipe_entities: ["pipe_entities", "管道实体", " 个"],
  belt_entities: ["belt_entities", "传送带实体", " 个"],
};

export function bestMetric(config, values) {
  if (!values) return null;
  const first = config.optimize?.[0] ?? config.objective ?? "balanced";
  const key = typeof first === "string" ? first : Object.keys(first ?? {})[0];
  const [field, label, unit] = Object.hasOwn(metrics, key)
    ? metrics[key]
    : (Object.values(metrics).find(([k]) => k === key) ?? [key, key, ""]);
  if (!Number.isFinite(values[field])) return null;
  const value = values[field];
  const text = unit === "%" ? number.format(Math.round(value * 10000) / 100) : number.format(value);
  return { label, value, text: text + unit };
}

// The horizontal axis counts completed trials. A parallel worker may return a
// better layout with a lower candidate ID than the current winner.
export function recordBest(points, completed, value) {
  if (!completed || !Number.isFinite(value) || points.at(-1)?.step >= completed) return;
  points.push({ step: completed, value });
  // Preserve the first point and the most recent changes in unbounded runs.
  if (points.length > 192)
    points.splice(0, 128, ...points.slice(0, 128).filter((_, i) => i % 2 === 0));
}

export function bestCurve(points, completed) {
  const from = points[0].step;
  const values = points.map((p) => p.value);
  const low = Math.min(...values);
  const high = Math.max(...values);
  const x = (step) => 4 + Math.round((248 * (step - from)) / Math.max(1, completed - from));
  const y = (v) => (high === low ? 24 : 44 - Math.round((40 * (v - low)) / (high - low)));
  let path = "M4 " + y(values[0]);
  for (const point of points.slice(1)) path += "H" + x(point.step) + "V" + y(point.value);
  return { path: path + "H" + x(completed), x: x(completed), y: y(values.at(-1)) };
}

function write(id, text) {
  const node = $(id);
  if (node.textContent !== text) node.textContent = text;
}

function describe(id, text) {
  const node = $(id);
  node.hidden = !text;
  write(id, text);
}

export function taskText(t) {
  let label = "第 " + number.format(t.round) + " 轮";
  if (t.batch) {
    label += " · " + t.batch.label + " " + number.format(t.batch.index) + "/" + number.format(t.batch.count);
  }
  if (t.label) label += " · " + t.label;
  if (t.index && t.count !== 1) {
    label += " " + number.format(t.index);
    if (t.count) label += " / " + number.format(t.count);
  }
  return label;
}

export function searchPanel() {
  const points = [];
  const log = $("search-log");
  const toggle = $("search-toggle");
  let config, state, best, initial, lastFailures, lastTasks;

  function drawDetails() {
    if (!state || log.hidden) return;
    const tasks = (state.tasks ?? []).map((t) => "线程 " + t.thread + " · " + taskText(t));
    const signature = tasks.join("|");
    if (lastTasks !== signature) {
      lastTasks = signature;
      $("search-tasks").hidden = !tasks.length;
      $("search-tasks").replaceChildren(...tasks.map((text) => element("li", "", text)));
    }
    describe("search-blocked", state.lastConflict ? "最近一次布线受阻 · " + state.lastConflict : "");
    $("search-trend").hidden = !best;
    if (best) {
      const { path, x, y } = bestCurve(points, state.completed);
      const from = points[0].step;
      write("search-initial", "首解 " + initial);
      write(
        "search-improvements",
        number.format(state.improvements) + " 次改进 · 候选 #" + state.trial,
      );
      write("search-from", "第 " + number.format(from) + " 轮");
      write(
        "search-to",
        state.completed > from ? "第 " + number.format(state.completed) + " 轮" : "",
      );
      $("search-chart").setAttribute(
        "aria-label",
        "最优图" + best.label + "，首解 " + initial + "，当前 " + best.text,
      );
      $("search-line").setAttribute("d", path);
      $("search-point").setAttribute("cx", x);
      $("search-point").setAttribute("cy", y);
    }
    const fmt = (value) => (value == null ? "—" : number.format(value));
    write("search-exploring", "探索 " + fmt(state.exploring));
    write("search-refining", "局部改进 " + fmt(state.refining));
    describe(
      "search-gain",
      state.window && Number.isFinite(state.recent_gain)
        ? "近 " + fmt(state.window) + " 轮 · 主指标改善 " + fmt(state.recent_gain * 100) + "%"
        : "",
    );
    const rejected = state.completed - state.solved;
    $("search-failures").hidden = rejected <= 0;
    write("search-rejected", number.format(rejected) + " 轮");
    const failures = state.failures.length
      ? [...state.failures]
      : state.reason
        ? [{ reason: state.reason }]
        : [];
    const other = rejected - state.failures.reduce((n, item) => n + item.count, 0);
    if (other > 0 && state.failures.length) failures.push({ reason: "其他原因", count: other });
    const key = JSON.stringify(failures);
    if (key !== lastFailures) {
      lastFailures = key;
      $("search-reasons").replaceChildren(
        ...failures.map(({ reason, count }) => {
          const row = element("li");
          row.append(
            element("span", "", reason),
            element("span", "", count == null ? "" : number.format(count)),
          );
          return row;
        }),
      );
    }
  }

  toggle.onclick = () => {
    log.hidden = !log.hidden;
    toggle.setAttribute("aria-expanded", String(!log.hidden));
    drawDetails();
  };

  return {
    reset(job) {
      config = job;
      points.length = 0;
      state = best = initial = null;
      describe("search-first-time", "");
      log.scrollTop = 0;
    },
    update(next, phase, running) {
      state = next;
      const status = searchStatus(state, phase);
      $("search-state").hidden = false;
      const focus = running && state.tasks?.[0];
      const provisional = !state.completed && (running || state.previewed);
      const preview = state.previewed && (running ? (state.previews > 1 ? "预览已更新 · 继续优化" : "首图可用 · 继续优化") : "已保留候选图");
      write("search-phase", preview || (focus ? phase : status.title));
      describe("search-work", focus ? taskText(focus) : "");
      const routes = state.routes ? number.format(state.routed) + " / " + number.format(state.routes) : "";
      describe("search-routing", !provisional && routes ? "布线通过 " + routes : "");
      write("search-rounds", status.rounds);
      write("search-solved-label", provisional ? "布线通过" : "出图");
      write("search-unique-label", provisional ? "当前预览" : "去重后");
      write("search-solved", provisional ? routes || "—" : number.format(state.solved));
      const retained = state.unique == null ? "—" : number.format(state.unique);
      write("search-unique", provisional ? state.previewSize?.join(" × ") || "—" : retained);
      best = bestMetric(config, state.best_metrics);
      $("search-best").hidden = !best;
      if (best) {
        const prev = points.at(-1);
        const step =
          prev && prev.value !== best.value && prev.step >= state.last_improvement
            ? state.completed
            : state.last_improvement || state.completed;
        recordBest(points, step, best.value);
        initial ??= best.text;
        write("search-metric", "最优图" + best.label + " " + best.text);
        write("search-last", status.winner);
      }
      describe("search-outcome", phase === "自动停止" ? stopMessage(state) : "");
      describe("search-note", status.note);
      $("search-note").title = status.note;
      const bar = $("progress");
      bar.hidden = !running;
      if (state.limit) {
        bar.setAttribute("aria-valuemax", state.limit);
        bar.setAttribute("aria-valuenow", state.completed);
        bar.style.setProperty("--fraction", state.completed / state.limit);
      } else {
        bar.removeAttribute("aria-valuenow");
        bar.removeAttribute("aria-valuemax");
      }
      drawDetails();
    },
    first(ms) {
      const value = ms < 1000 ? Math.max(1, Math.round(ms)) + " 毫秒" : number.format(Math.round(ms / 100) / 10) + " 秒";
      describe("search-first-time", "首图 " + value);
    },
    clock(current, elapsed, running) {
      write(
        "search-time",
        !running && elapsed > 0 && elapsed < 1000
          ? Math.max(1, Math.round(elapsed)) + " 毫秒"
          : elapsedTime(elapsed),
      );
      const busy = running ? current.active : 0;
      write("search-workers", "线程 " + busy + "/" + current.threads);
      const speed = elapsed > 0 ? (current.completed * 1000) / elapsed : 0;
      write("search-rate", number.format(Number(speed.toPrecision(3))) + " 轮/秒");
      const locally = current.active_refining;
      describe(
        "search-active",
        !busy || locally == null
          ? ""
          : "进行中 · 探索 " + (busy - locally) + " · 局部改进 " + locally,
      );
    },
  };
}
