export const $ = (id) => document.getElementById(id);
export const worlds = {
  nauvis: "新地星",
  vulcanus: "祝融星",
  fulgora: "雷神星",
  gleba: "句芒星",
  aquilo: "玄冥星",
  "space-platform": "太空平台",
  auto: "自动选择",
};

export const number = new Intl.NumberFormat("zh-CN", { maximumFractionDigits: 3 });

export function plannedMachines(plan) {
  const installed = plan?.recovery?.machine_count;
  if (Number.isSafeInteger(installed) && installed > 0) return installed;
  const counts = plan?.solver?.counts;
  if (counts) {
    const devices = (plan?.summary?.nodes ?? []).reduce((n, node) => n + node.count, 0);
    return Object.values(counts).reduce((n, count) => n + count, devices);
  }
  return plan?.summary?.minimum_machines ?? 0;
}

export function elapsedTime(ms) {
  const seconds = Math.floor(ms / 1000);
  const parts = [Math.floor(seconds / 60) % 60, seconds % 60];
  if (seconds >= 3600) parts.unshift(Math.floor(seconds / 3600));
  return parts.map((n) => String(n).padStart(2, "0")).join(":");
}

export function layoutWarning(violations, fields, brief = false) {
  const names = {
    max_arms: "机械臂", max_cost: "造价", max_entities: "实体",
    max_input_belts: "输入带", minimum_input_belts: "输入带",
    max_width: "进深", max_height: "宽度",
  };
  const parts = violations.map(({ key, limit, actual, delta }) => {
    const field = fields.find((f) => f.key === key);
    const format = (n) => field?.percent ? number.format(n * 100) + "%" : number.format(n);
    const diff = delta ?? Math.abs(actual - limit);
    const margin = field?.percent ? number.format(diff * 100) + " 个百分点" : number.format(diff);
    const op = key.startsWith("min_") ? "差" : "超出";
    const name = field?.label.replace(/^(最大|最低)|上限$/g, "") || names[key] || key;
    if (brief) {
      const unit = ["max_interface_width", "max_width", "max_depth", "max_height", "max_area"].includes(key) ? " 格" : "";
      return (key === "max_interface_width" ? "接口宽度" : name) + op + " " + margin + unit;
    }
    return name + " " + format(actual) + "（目标 " + format(limit) + "，" + op + " " + margin + "）";
  });
  return brief ? parts.join(" · ") : "近似解 · " + parts.join(" ｜ ");
}

export function searchStatus(state, phase) {
  const { step, completed, limit, trial, label, reason, last_improvement, fallback } = state;
  const count = number.format(completed ?? step);
  const total = limit == null ? "" : " / " + number.format(limit);
  const notes = [];
  if (fallback) notes.push("部分线程不可用，已自动调低并发数");
  if (trial == null && state.near_miss) {
    const { depth, interface_width, excess } = state.near_miss;
    notes.push("最接近的已布线候选为 " + depth + "×" + interface_width + "，超出上限 " + excess + " 格");
  } else if (trial == null && reason && state.stop_reason !== "no_layout") notes.push(reason);
  const fraction = state.best_metrics?.connected_supply;
  if (trial != null && Number.isFinite(fraction) && fraction < 1 - 1e-7)
    notes.push(fraction <= 0
      ? "供料检查未找到完整通路，请检查原料到目标的连接和筛选条件"
      : "按线路与设备容量估算，供料上限为目标的 " + number.format(fraction * 100) + "%");
  return {
    title: phase === "搜索中" && label ? label : phase,
    rounds: count + total,
    winner: last_improvement
      ? "第 " + number.format(last_improvement) + (state.improvements ? " 轮改进" : " 轮首解")
      : "",
    note: notes.join("。"),
  };
}

export function element(tag, className, content) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (content != null) node.textContent = content;
  return node;
}

export function icon(name) {
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  svg.setAttribute("class", "icon");
  svg.setAttribute("aria-hidden", "true");
  const use = document.createElementNS(ns, "use");
  use.setAttribute("href", "./icons.svg#" + name);
  svg.append(use);
  return svg;
}

export function button(title, symbol, caption = "") {
  const b = element("button");
  b.type = "button";
  b.title = title;
  b.setAttribute("aria-label", title);
  if (symbol) b.append(icon(symbol));
  if (caption) b.append(caption);
  return b;
}

export const displayRate = (n) =>
  number.format(n) === "0" && n ? n.toPrecision(3) : number.format(n);

export function save(blob, name) {
  const url = URL.createObjectURL(blob);
  const a = element("a");
  a.href = url;
  a.download = name;
  document.body.append(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 10000);
}

export function showDialog(id) {
  if (!$(id).open) $(id).showModal();
}

export function quantity(value) {
  if (typeof value === "number") return value;
  if (typeof value !== "string") return NaN;
  const text = value.trim();
  if (/^\+?(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?$/.test(text)) return Number(text);
  const ratio = text.match(/^(\d+)\s*\/\s*(\d+)$/);
  return ratio ? Number(ratio[1]) / Number(ratio[2]) : NaN;
}
