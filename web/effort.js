import { number } from "./controls.js";

export const effortNames = {
  first: "首个可行解",
  balanced: "均衡",
  deep: "深入优化",
  continuous: "持续搜索",
};

// A short foreground run leaves the board available across tab suspension.
export function lightDevice(
  device = globalThis.navigator,
  narrow = globalThis.matchMedia?.("(max-width:860px)").matches,
) {
  return Boolean(narrow || device?.userAgentData?.mobile || device?.deviceMemory <= 2);
}

function defaultEffort() {
  return lightDevice() ? "first" : "balanced";
}

// A numeric budget without a policy is a fixed-length search in imported jobs.
export function normalizeEffort(config) {
  if (config.attempts == null) delete config.attempts;
  if (config.effort == null) {
    if (config.attempts == null) config.effort = defaultEffort();
    else delete config.effort;
  } else if (typeof config.effort !== "string" || !Object.hasOwn(effortNames, config.effort)) {
    throw new Error("未知搜索强度 " + config.effort + "。");
  }
}

// Gallery budgets describe the published run. Editing starts with an open budget.
export function exampleDraft(config) {
  const draft = structuredClone(config);
  delete draft.attempts;
  draft.effort = defaultEffort();
  return draft;
}

export function selectEffort(config, mode) {
  if (mode === "fixed") {
    delete config.effort;
  } else {
    if (config.effort == null) delete config.attempts;
    config.effort = mode;
  }
}

export function budgetError({ effort, attempts }) {
  if (attempts == null) return effort == null ? "请填写固定搜索轮数。" : "";
  return Number.isSafeInteger(attempts) && attempts > 0 && attempts <= 4294967295
    ? "" : "搜索轮数应为 1 到 4294967295 之间的整数。";
}

export function nextEffort(effort) {
  return { first: "balanced", balanced: "deep", deep: "continuous" }[effort];
}

export function effortHint({ effort, attempts }) {
  if (budgetError({ effort, attempts })) return attempts == null ? "请输入搜索轮数" : "请输入有效的正整数";
  if (!effort) return "共 " + number.format(attempts) + " 轮";
  const policy = {
    first: "找到可行解后停止",
    balanced: "改进放缓时停止",
    deep: "延长改进观察期",
    continuous: "手动停止",
  }[effort];
  return attempts ? policy + "，最多 " + number.format(attempts) + " 轮" : policy;
}

export function stopMessage({ stop_reason, completed, stagnant, solved, reason, violations }) {
  if (stop_reason === "first" && violations?.length) return "已保留完整布局，可继续优化超出的指标";
  if (stop_reason === "first") return "已找到可行布局";
  if (stop_reason === "no_layout") {
    const count = "已尝试 " + number.format(completed) + " 轮";
    if (solved) return count + "，已保留最接近布局目标的完整方案";
    return count + "，尚未完成布局" + (reason ? " · " + reason : "");
  }
  if (stop_reason === "plateau")
    return stagnant
      ? "改进放缓，近 " + number.format(stagnant) + " 轮未找到更优布局"
      : "近期改进放缓";
  return "";
}
