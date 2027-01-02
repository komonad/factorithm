import {
  $,
  button,
  displayRate,
  element,
  icon,
  layoutWarning,
  number,
  plannedMachines,
  quantity,
  save,
  showDialog,
  worlds,
} from "./controls.js";
import { configurePlanner, plannerTitle, recoveryLoads, recoveryPanel } from "./planner.js";
import { densityRows, patternRows } from "./density.js";
import {
  addShipment, editFacilities, facilityError, facilityLines, facilitySummary, hasFacilities, localProducts,
  normalizeFacilities, removeShipment, setShipmentAmount, shipmentAmount, shipmentTargets,
} from "./facilities.js";
import { editOrder, orderSummary, readOrder } from "./objectives.js";
import { configEditor } from "./configs.js";
import { layoutError, renderLayoutSearch, setupLayoutSearch } from "./layout-search.js";
import { searchPanel } from "./progress.js";
import { candidatePanel } from "./candidates.js";
import { budgetError, effortHint, effortNames, exampleDraft, nextEffort, normalizeEffort, selectEffort } from "./effort.js";
import { equipmentLabel, pigment, science, shortName } from "./materials.js";
import { drawExample, makePreview } from "./preview.js";
import { configureEquipment, equipmentError, equipmentSummary, researchLevels } from "./equipment.js";
import { beltError, beltLabel, beltSettings, inputStackLabel, renderBelts, setupBelts } from "./belts.js";

const sixPacks = ["automation", "logistic", "military", "chemical", "production", "utility"].map(
  (name) => name + "-science-pack",
);
const searchNames = {
  "automation-science-pack": "自动化科技包",
  "military-science-pack": "军事科技包",
  "electronic-circuit": "电子电路",
  "advanced-circuit": "高级电路",
  "flying-robot-frame": "飞行机器人框架",
  "copper-cable": "铜线",
  substation: "变电站",
  "big-electric-pole": "大型电线杆",
  beacon: "插件塔",
  "iron-ore": "铁矿石",
  "copper-ore": "铜矿石",
  stone: "石头",
  "stone-wall": "石墙",
  roboport: "机器人平台",
  accumulator: "蓄电池",
  "engine-unit": "引擎",
};
const items = new Map();
const editor = $("editor");
const preview = makePreview($("drawing"), label);
const progress = searchPanel();
let engine, data, draft, original, result, request, planning, configs;
let engineReady = false;
let previewRequest;
let session;
let estimateTimer, estimateTask, estimateKey, clockTimer;
let machines = 0;
let scrapRate;
let perSecond = false;
let toastTimer;

function label(key) {
  const name = items.get(key)?.label;
  const translated = name && name !== key ? name : data?.labels?.[key];
  if (translated) return translated;
  const suffix = "-recycling";
  if (typeof key === "string" && key.endsWith(suffix)) {
    const input = key.slice(0, -suffix.length);
    const material = items.get(input)?.label || data?.labels?.[input];
    if (material && material !== input) return material + "回收";
  }
  return key;
}
const rateValue = (n) =>
  Number.isFinite(n) ? Number((n / (perSecond ? 60 : 1)).toPrecision(12)) : "";
const unit = () => (perSecond ? "每秒" : "每分钟");
const localItems = (cfg) => data.nodes && cfg?.sources?.length ? localProducts(cfg, data.nodes) : new Set();
const supported = (item, site, cfg = draft) =>
  !item.surfaces || (site === "auto" ? item.surfaces.length > 0 : item.surfaces.includes(site)) ||
  localItems(cfg).has(item.name);
const products = () => Object.keys(draft.per_min);

function toast(text) {
  clearTimeout(toastTimer);
  $("toast").textContent = text;
  $("toast").hidden = false;
  toastTimer = setTimeout(() => {
    $("toast").hidden = true;
  }, 3500);
}

function assetStatus(id, state) {
  const box = $(id);
  box.hidden = !state;
  if (!state) return;
  const { label, bytes, size, retry, error, action, hint } = state;
  const progress = box.querySelector("progress");
  const button = box.querySelector("button");
  const amount = box.querySelector("span");
  box.classList.toggle("failed", Boolean(error));
  const heading = box.querySelector("strong");
  const status = (retry ? "正在重试 · " : "") + label;
  if (heading.textContent !== status) heading.textContent = status;
  button.hidden = !action;
  button.onclick = action || null;
  amount.hidden = !size && !error;
  progress.hidden = Boolean(error);
  if (error) {
    const detail = error.message === "Load failed" ? "网络请求失败，请检查网络后重试。" : error.message;
    amount.textContent = [detail, hint].filter(Boolean).join(" ");
    button.textContent = state.button || "重试";
  } else if (size) {
    const scale = size >= 1e6 ? 1e6 : 1e3;
    const format = (n) => (n / scale).toFixed(scale === 1e6 ? 2 : 0);
    amount.textContent = (state.decoded ? "解压后 " : "") + format(bytes) + " / " + format(size) + (scale === 1e6 ? " MB" : " KB") +
      " · " + Math.floor((bytes * 100) / size) + "%";
    progress.max = size;
    progress.value = bytes;
  } else {
    progress.removeAttribute("value");
  }
}

function cancelPreview() {
  if (!previewRequest) return;
  previewRequest.abort();
  previewRequest = null;
  assetStatus("example-loading");
  if (!result) $("empty").textContent = "配置已载入，点击“生成蓝图”开始。";
}

function feedback(text = "") {
  clearTimeout(toastTimer);
  $("toast").hidden = true;
  $("feedback").querySelector("span").textContent = text;
  $("feedback").hidden = !text;
}

function fitMenu(anchor, menu) {
  const box = anchor.getBoundingClientRect();
  const left = menu.id === "layer-options" ? box.left : box.right - menu.offsetWidth;
  menu.style.left = Math.round(Math.max(8, Math.min(innerWidth - menu.offsetWidth - 8, left))) + "px";
  menu.style.top =
    Math.round(Math.max(8, Math.min(innerHeight - menu.offsetHeight - 8, box.bottom + 6))) + "px";
}

function swatch(name) {
  const chip = element("i", "swatch");
  chip.style.backgroundColor = pigment(name);
  chip.setAttribute("aria-hidden", "true");
  return chip;
}

function setupMenus() {
  for (const e of document.querySelectorAll("[data-icon]")) e.prepend(icon(e.dataset.icon));
  for (const b of document.querySelectorAll("[popovertarget]")) {
    const menu = $(b.getAttribute("popovertarget"));
    menu.addEventListener("toggle", (event) => {
      if (event.newState === "open") fitMenu(b, menu);
    });
    menu.addEventListener("click", (event) => {
      if (event.target.closest("button:not([aria-pressed]), a")) menu.hidePopover();
    });
    window.addEventListener("resize", () => {
      if (menu.matches(":popover-open")) fitMenu(b, menu);
    });
  }
  for (const dialog of document.querySelectorAll("dialog")) {
    for (const action of dialog.querySelectorAll("[data-dismiss]"))
      action.onclick = () => dialog.close();
    dialog.addEventListener("click", (event) => {
      if (event.target !== dialog) return;
      const { left, top, right, bottom } = dialog.getBoundingClientRect();
      if (
        event.clientX < left ||
        event.clientX > right ||
        event.clientY < top ||
        event.clientY > bottom
      )
        dialog.close();
    });
  }
  $("help").onclick = () => showDialog("manual");
  $("releases").onclick = () => showDialog("release-log");
  $("verification").onclick = () =>
    showDialog(result?.value.evidence || result?.value.measurement ? "evidence" : "manual");
  $("feedback").querySelector("button").onclick = () => feedback();
  $("expand").onclick = () => {
    const full = $("drawing").classList.toggle("fullscreen");
    const caption = full ? "退出全屏" : "全屏查看";
    $("expand").title = caption;
    $("expand").setAttribute("aria-label", caption);
    $("expand").replaceChildren(icon(full ? "contract" : "expand"));
    for (const block of [
      $("editor"),
      document.querySelector(".masthead"),
      $("report"),
      document.querySelector(".result-header"),
    ])
      block.inert = full;
    if (full) $("canvas").focus({ preventScroll: true });
    else $("expand").focus({ preventScroll: true });
  };
  document.addEventListener("keydown", (event) => {
    if (event.defaultPrevented || document.querySelector("dialog[open]")) return;
    if ($("drawing").classList.contains("fullscreen")) {
      if (event.key === "Escape") $("expand").click();
    } else if (
      event.key === "Enter" &&
      (event.ctrlKey || event.metaKey) &&
      !event.repeat &&
      !request
    ) {
      event.preventDefault();
      $("generate").click();
    }
  });
  if (/Mac|iPhone|iPad/.test(navigator.platform))
    $("generate").querySelector("kbd").firstChild.textContent = "⌘ ";
}

// Store rates in per-minute units, including when the editor displays per-second values.
function normalized(source) {
  if (!source || typeof source !== "object" || Array.isArray(source))
    throw new Error("配置应为 JSON 对象。");
  const cfg = structuredClone(source);
  normalizeEffort(cfg);
  cfg.best_effort ??= true;
  cfg.surface ??= "nauvis";
  cfg.objective ??= "balanced";
  cfg.seed ??= 0;
  if (cfg.game && cfg.game !== "space-age") throw new Error("网页生成器需要太空时代数据集。");
  if (![...$("surface").options].some((o) => o.value === cfg.surface))
    throw new Error("不支持的生产地点 " + cfg.surface);
  if (
    ![...$("objective").options].some((o) => o.id !== "custom-order" && o.value === cfg.objective)
  )
    throw new Error("不支持的优化目标 " + cfg.objective);
  if (cfg.optimize == null) delete cfg.optimize;
  else readOrder(cfg.optimize);
  if (cfg.spm != null) {
    if (cfg.per_min) throw new Error("spm 和 per_min 不能同时使用。");
    cfg.per_min = Object.fromEntries(sixPacks.map((k) => [k, cfg.spm]));
    delete cfg.spm;
  }
  normalizeFacilities(cfg);
  if (!cfg.per_min || Array.isArray(cfg.per_min) || typeof cfg.per_min !== "object")
    throw new Error("需要在 per_min 中指定目标产量。");
  if (cfg.raw != null && (!Array.isArray(cfg.raw) || cfg.raw.some((k) => typeof k !== "string")))
    throw new Error("外部输入 raw 应为物料名称数组。");
  if (cfg.raw == null) delete cfg.raw;
  for (const key of ["constraints", "power"]) if (cfg[key] == null) delete cfg[key];
  for (const name of [...Object.keys(cfg.per_min), ...(cfg.raw || [])]) {
    if (!items.has(name)) throw new Error("未知物料 " + name);
  }

  const error = invalid(cfg);
  if (error) throw new Error(error);
  return cfg;
}

const bounds = [
  { key: "max_interface_width", legacy: "max_interface", label: "最大宽度" },
  { key: "max_depth", legacy: "max_depth", label: "最大进深" },
  { key: "max_area", label: "最大面积" },
  { key: "min_occupancy", label: "最低地面利用率", percent: true },
  { key: "min_machine_occupancy", label: "最低生产建筑占地率", percent: true },
  { key: "min_non_routing_occupancy", label: "最低非管带占地率", percent: true },
  { key: "max_manhattan_hull", label: "最大曼哈顿凸包" },
  { key: "max_splitters", label: "分流器上限", zero: true },
  { key: "max_underground_pairs", label: "地下带上限", zero: true },
];

const candidates = candidatePanel((canvas, value) => drawExample(canvas, value, label), bounds);

function readBound(cfg, { key, legacy }) {
  return cfg.constraints?.[key] ?? (legacy && cfg[legacy]);
}

function optionError(cfg) {
  if (cfg.placement !== undefined && !["standard", "adaptive"].includes(cfg.placement))
    return "排布方式应为 standard 或 adaptive。";
  for (const name of ["constraints", "power"]) {
    if (cfg[name] != null && (typeof cfg[name] !== "object" || Array.isArray(cfg[name])))
      return name + " 应为 JSON 对象。";
  }
  const { construction, heat_network, minimum_input_belts } = cfg.constraints ?? {};
  if (heat_network !== undefined && !["connected", "stackable", "perimeter"].includes(heat_network))
    return "不支持的热网连接方式。";
  if (construction !== undefined && !["connected", "perimeter"].includes(construction))
    return "不支持的机器人平台模式。";
  if (minimum_input_belts !== undefined && typeof minimum_input_belts !== "boolean")
    return "minimum_input_belts 应为布尔值。";
  for (const field of bounds) {
    const n = readBound(cfg, field);
    if (n == null) continue;
    if (field.percent) {
      if (!Number.isFinite(n) || n < 0 || n > 1)
        return field.label + "应在 0% 到 100% 之间，配置文件中的值为 0 到 1。";
    } else if (!Number.isSafeInteger(n) || n < (field.zero ? 0 : 1)) {
      return field.label + (field.zero ? "应为非负整数。" : "应为正整数。");
    }
  }
  return layoutError(cfg.layout_search) || beltError(cfg) || equipmentError(cfg, data.settings);
}

function modifyOption(group, key, value) {
  const target = group ? (draft[group] ??= {}) : draft;
  if (value === undefined) delete target[key];
  else target[key] = value;
  if (group && !Object.keys(target).length) delete draft[group];
}

function summarizeOptions() {
  const values = [];
  if (draft.placement === "adaptive") values.push("自适应");
  $("placement-hint").hidden = draft.placement !== "adaptive";
  for (const field of bounds) {
    const value = readBound(draft, field);
    if (value == null) continue;
    const formatted = field.percent ? number.format(value * 100) + "%" : number.format(value);
    values.push(field.label.replace(/^最[大低]/, "").replace("地面", "") + " " + formatted);
  }
  if (!$("construction-field").hidden && draft.constraints?.construction) values.push("机器人平台");
  if (!$("heat-network-field").hidden && draft.constraints?.heat_network) values.push("热网");
  $("option-count").textContent = values.length ? values.join(" · ") : "默认";
  $("option-count").title = values.join(" · ");
}

function summarizeAdvanced() {
  const n = Object.keys(draft.layout_search ?? {}).length;
  $("advanced-summary").textContent =
    n ? "设备 · 传送带 · 布局 · 分排 " + n + " 项" : "设备 · 传送带 · 布局";
}

function renderEffort() {
  const fixed = draft.effort == null;
  $("effort").value = draft.effort ?? "fixed";
  $("effort-text").textContent = $("effort").selectedOptions[0].label;
  $("attempts-label").textContent = fixed ? "搜索轮数" : "轮数上限";
  $("attempts").required = fixed;
  $("attempts").placeholder = fixed ? "请输入" : "不限";
  $("attempts").value = draft.attempts ?? "";
  $("attempts").setAttribute("aria-invalid", "false");
  $("effort-hint").textContent = effortHint(draft);
}

function renderInfrastructure(surface) {
  $("construction-field").hidden = surface === "space-platform";
  $("equipment-summary").textContent = equipmentSummary({ ...draft, surface }, data.settings, label);
  summarizeOptions();
}

function renderOptions() {
  renderLayoutSearch(draft.layout_search);
  $("placement").value = draft.placement ?? "standard";
  $("best-effort").checked = draft.best_effort;
  renderBelts(draft);
  renderEffort();
  $("construction").value = draft.constraints?.construction === "connected" &&
    draft.constraints?.max_logistics_missing === 0 ? "logistics" : draft.constraints?.construction ?? "";
  $("heat-network-field").hidden =
    draft.surface !== "auto" && !data.heating.includes(draft.surface);
  $("heat_network").value = draft.constraints?.heat_network ?? "";
  $("minimum_input_belts").value = draft.constraints?.minimum_input_belts ? "minimum" : "";
  for (const field of bounds) {
    const input = $(field.key);
    const value = readBound(draft, field);
    input.value =
      field.percent && value != null ? Number((value * 100).toPrecision(15)) : (value ?? "");
    input.setAttribute("aria-invalid", "false");
  }
  renderInfrastructure(draft.surface);
}

function setupOptions() {
  $("placement").onchange = () => {
    modifyOption(null, "placement", $("placement").value === "adaptive" ? "adaptive" : undefined);
    summarizeOptions();
    changed();
  };
  setupLayoutSearch((value) => {
    modifyOption(null, "layout_search", value);
    changed();
  });
  setupBelts(() => draft, changed);
  for (const [value, title] of Object.entries(effortNames))
    $("effort").add(new Option(title, value));
  $("effort").onchange = () => {
    selectEffort(draft, $("effort").value);
    renderEffort();
    if (draft.effort == null) {
      $("attempts").focus();
      $("attempts").select();
    }
    changed();
  };
  $("attempts").oninput = () => {
    const input = $("attempts");
    modifyOption(null, "attempts", input.value || input.validity.badInput ? input.valueAsNumber : undefined);
    input.setAttribute("aria-invalid", String(!input.validity.valid));
    $("effort-hint").textContent = effortHint(draft);
    changed();
  };
  for (const key of ["construction", "heat_network", "minimum_input_belts"]) {
    const field = $(key);
    field.onchange = () => {
      const value = field.value === "minimum" ? true : field.value || undefined;
      if (key === "construction" && value === "logistics") {
        modifyOption("constraints", key, "connected");
        modifyOption("constraints", "max_logistics_missing", 0);
      } else {
        if (key === "construction" && draft.constraints?.construction === "connected" &&
            draft.constraints.max_logistics_missing === 0) modifyOption("constraints", "max_logistics_missing", undefined);
        modifyOption("constraints", key, value);
      }
      summarizeOptions();
      changed();
    };
  }
  $("best-effort").onchange = () => {
    draft.best_effort = $("best-effort").checked;
    changed();
  };
  $("threads").onchange = showWorkload;
  const { auto, max } = engine.threadOptions();
  $("threads").add(new Option("自动（" + auto + "）", "0"));
  for (let i = 1; i <= max; i++) $("threads").add(new Option(String(i), String(i)));
  for (const field of bounds) {
    const input = $(field.key);
    input.oninput = () => {
      let value = input.validity.badInput || input.value !== "" ? input.valueAsNumber : undefined;
      if (field.percent && value !== undefined)
        value = input.validity.valid ? Number((value / 100).toPrecision(15)) : NaN;
      // Imported top-level bounds and nested constraints can refer to the same dimension.
      const legacy = field.legacy && Object.hasOwn(draft, field.legacy);
      if (legacy) modifyOption(null, field.legacy, value);
      if (!legacy || draft.constraints?.[field.key] != null)
        modifyOption("constraints", field.key, value);
      input.setAttribute("aria-invalid", String(!input.validity.valid));
      summarizeOptions();
      changed();
    };
  }
}

function invalid(cfg) {
  const problem = budgetError(cfg) || optionError(cfg);
  if (problem) return problem;
  const issue = facilityError(cfg, data.nodes);
  if (issue) return issue;
  const goals = Object.entries(cfg.per_min ?? {});
  if (!goals.length && !hasFacilities(cfg)) return "请添加目标产物、图内用料设备或供电目标。";
  if (!Number.isInteger(cfg.seed) || cfg.seed < 0 || cfg.seed > 2147483647)
    return "布局种子需为 0 到 2147483647 的整数。";
  for (const [name, n] of goals) {
    if (!Number.isFinite(quantity(n)) || quantity(n) <= 0) return label(name) + "的产量应大于 0。";
    if (!supported(items.get(name), cfg.surface, cfg))
      return label(name) + "在此地无法生产，请更换地点或产物。";
    if (cfg.raw?.includes(name)) return label(name) + "同时出现在产物和外部输入中。";
  }
  if (cfg.raw?.length === 0 && !hasFacilities(cfg)) return "请指定允许外供的物料，或选择自动输入。";
  if (cfg.raw && new Set(cfg.raw).size !== cfg.raw.length) return "自选输入中有重复物料。";
}

function signature(cfg) {
  const keys = Object.keys(cfg.per_min).sort();
  return JSON.stringify({
    ...cfg,
    per_min: keys.map((k) => [k, cfg.per_min[k]]),
    raw: cfg.raw?.slice().sort(),
  });
}

function current() {
  return result && (result.value.source === "import" || signature(draft) === result.signature);
}

function copyLabel() {
  return result?.value.construction_blueprint ? "复制施工图" : "复制蓝图串";
}

function indicate() {
  const badge = $("origin");
  const stale = Boolean(result && !current());
  if (stale && redrawSession) closeRedraw();
  $("viewer").dataset.stale = String(stale);
  $("copy").disabled = $("download").disabled = !result || stale || Boolean(redrawSession?.after);
  const construction = Boolean(result?.value.construction_blueprint);
  $("download-test").hidden = !construction;
  $("copy").title = construction ? "普通传送带和管道接口，需接入外部电网" : "复制当前蓝图串";
  if (!$("copy").classList.contains("done")) $("copy").replaceChildren(icon("copy"), copyLabel());
  $("download-text").replaceChildren(icon("save"), construction ? "下载施工图 " : "下载蓝图串 ", Object.assign(document.createElement("small"), { textContent: "TXT" }));
  $("stale").hidden = !stale;
  $("verification").hidden = !result?.value.verified || stale || Boolean(redrawSession?.after);
  const misses = result?.value.search?.violations;
  const warning = $("layout-warning");
  warning.hidden = stale || !misses?.length || Boolean(redrawSession?.after);
  if (!warning.hidden) {
    warning.textContent = layoutWarning(misses, bounds);
    if (Number.isFinite(result.value.metrics?.connected_supply) && result.value.metrics.connected_supply < 1 - 1e-7)
      warning.textContent += " ｜ 已连通的供料线路可能无法满足目标产量";
  }
  badge.hidden = !result;
  if (!result) return;
  if (misses?.length && !stale) {
    badge.dataset.state = "changed";
    badge.textContent = "近似解";
    badge.title = layoutWarning(misses, bounds);
    $("download-layout").hidden = false;
    return;
  }
  const origin = result.value.source;
  const labels = { import: "导入预览", archive: "论文归档" };
  badge.dataset.state = stale
    ? "changed"
    : labels[origin]
      ? origin
      : result.sample
        ? "sample"
        : "generated";
  const fraction = result.value.metrics?.connected_supply;
  const limited = Number.isFinite(fraction) && fraction < 1 - 1e-7;
  badge.textContent = stale ? "待重新生成" : labels[origin] || (result.sample ? "示例" : limited ? "供料风险" : "静态通过");
  $("download-layout").hidden = Boolean(labels[origin]);
  badge.title = stale
    ? $("stale").textContent
    : badge.dataset.state === "generated"
      ? limited
        ? "分开计算各条供料线路后，估算产能低于目标。"
        : "已检查空间布局、物流连接和理论产能。"
      : "";
}

function showWorkload() {
  const hint = $("workload");
  hint.hidden = Boolean(session) || machines < 48;
  if (hint.hidden) return;
  const threads = Number($("threads").value) || engine.threadOptions().auto;
  const cap = Math.min(threads, draft.attempts ?? Infinity);
  $("workload-size").textContent =
    "预计 " + number.format(machines) + " 台生产设备 · 最多 " + cap + " 线程";
  $("adjust-threads").hidden = cap <= 1;
}

function cancelEstimate() {
  clearTimeout(estimateTimer);
  estimateTask?.abort();
  estimateTask = null;
}

function estimateWorkload() {
  if (session || !engineReady) return;
  const key = signature(draft);
  if (key === estimateKey) return showWorkload();
  cancelEstimate();
  machines = 0;
  scrapRate = undefined;
  showScrapDemand();
  showWorkload();
  if (invalid(draft)) {
    estimateKey = null;
    return;
  }
  estimateKey = key;
  estimateTimer = setTimeout(async () => {
    const task = new AbortController();
    estimateTask = task;
    try {
      const plan = await engine.estimate(structuredClone(draft), task.signal);
      if (estimateTask !== task || session) return;
      if (draft.surface === "auto") renderInfrastructure(plan.surface);
      machines = plannedMachines(plan);
      scrapRate = plan.inputs_s?.scrap;
      showScrapDemand();
      showWorkload();
    } catch {
      // The solver owns error reporting for incomplete and infeasible plans.
      if (estimateTask === task) estimateKey = null;
    } finally {
      if (estimateTask === task) estimateTask = null;
    }
  }, 320);
}

function changed() {
  configs.update();
  summarizeAdvanced();
  cancelPreview();
  if (session && session.signature !== signature(draft)) endSearch();
  if (!session) $("search-state").hidden = true;
  estimateWorkload();
  feedback();
  const wasStale = $("viewer").dataset.stale;
  indicate();
  if (wasStale !== $("viewer").dataset.stale) renderMaterials();
}

function pickShipment(target) {
  const rules = data.nodes;
  pick(null, false, {
    title: target ? "更换发射货物" : "添加发射货物",
    accept: ({ name }) => rules.payloads[name] > 0 &&
      (!target || !Object.hasOwn(target.manifest, name) || target.item === name),
    apply(name) {
      let silo = target?.silo;
      if (target) {
        if (name === target.item) return;
        const { manifest, item } = target;
        const value = manifest[item];
        delete manifest[item];
        manifest[name] = silo.cargo ? Math.min(value, rules.payloads[name]) : value;
      } else {
        // A first internal facility changes the default grade for imported jobs.
        // Preserve the grade of the production line being edited.
        if (!hasFacilities(draft)) draft.quality ??= structuredClone(data.settings.quality);
        silo = addShipment(draft, name, draft.per_min[name] ?? 60);
      }
      renderTargets();
      renderMaterials();
      changed();
      const index = shipmentTargets(draft).findIndex((s) => s.item === name && s.silo === silo);
      const field = $("targets").querySelectorAll("input")[products().length + index];
      field?.focus();
      field?.select();
    },
  });
}

function renderTargets() {
  const list = $("targets");
  list.replaceChildren();
  const shipments = shipmentTargets(draft);
  const links = new Map();
  function targetRow(name, shipment) {
    const row = element("div", "goal");
    const field = element("div", "field");
    const title = label(name);
    const choose = button((shipment ? "更换发射货物" : "更换产物") + " · " + title);
    const chevron = element("i");
    chevron.dataset.icon = "angle";
    chevron.append(icon("angle"));
    const caption = science[name] ? title.replace(/（.[瓶箱]）$/u, "") : title;
    choose.append(swatch(name), element("span", "", caption), chevron);
    choose.onclick = () => shipment ? pickShipment(shipment) : pick(name);
    field.append(choose);
    const input = element("input");
    input.type = "number";
    input.required = true;
    input.inputMode = shipment?.perLaunch ? "numeric" : "decimal";
    input.step = shipment?.perLaunch ? 1 : "any";
    input.min = shipment?.perLaunch ? 1 : 0;
    if (shipment?.perLaunch) input.max = data.nodes.payloads[name];
    const refresh = () => {
      const amount = shipment ? shipmentAmount(shipment) : quantity(draft.per_min[name]);
      input.value = shipment?.perLaunch ? amount : rateValue(amount);
      validate();
    };
    const validate = () => input.setAttribute("aria-invalid", String(
      !(input.valueAsNumber > 0) || !input.validity.valid || (!shipment && !supported(items.get(name), draft.surface)),
    ));
    if (shipment) {
      const group = shipment.index + 1;
      const badge = element("span", "goal-delivery", shipment.perLaunch ? "件/发" : "发射");
      badge.title = "火箭发射井 · 第 " + group + " 组";
      field.append(badge);
      input.setAttribute("aria-label", title + " " + (shipment.perLaunch ? "每发件数" : unit() + "发射量") + " · 第 " + group + " 组");
      if (!links.has(shipment.silo)) links.set(shipment.silo, []);
      links.get(shipment.silo).push({ input, refresh });
    } else input.setAttribute("aria-label", title + " " + unit() + "产量");
    input.oninput = () => {
      const amount = input.valueAsNumber * (perSecond && !shipment?.perLaunch ? 60 : 1);
      if (shipment) {
        setShipmentAmount(shipment, amount);
        if (shipment.silo.cargo && !shipment.perLaunch) {
          for (const other of links.get(shipment.silo)) if (other.input !== input) other.refresh();
        }
      } else draft.per_min[name] = amount;
      validate();
      changed();
    };
    refresh();
    field.append(input);
    const remove = button((shipment ? "移除发射货物 " : "移除") + title, "close");
    remove.onclick = () => {
      if (shipment) removeShipment(draft, shipment);
      else delete draft.per_min[name];
      renderTargets();
      renderMaterials();
      changed();
    };
    row.append(field, remove);
    list.append(row);
  }
  for (const name of products()) targetRow(name);
  for (const shipment of shipments) targetRow(shipment.item, shipment);
  if (shipments.some(({ silo, perLaunch }) => silo.cargo && !perLaunch && Object.keys(silo.cargo).length > 1))
    list.append(element("p", "cargo-note", "每发载荷固定，调整发射量会同步改变同一井组的其他货量。"));
  $("add-shipment").hidden = !data.nodes?.payloads || draft.surface === "space-platform";
  $("add-target").disabled = !data.items.some(
    (i) =>
      supported(i, draft.surface) &&
      !Object.hasOwn(draft.per_min, i.name) &&
      !draft.raw?.includes(i.name),
  );
  const summary = facilitySummary(draft, label, { includeCargo: false });
  $("facility-count").textContent = summary.length ? summary.length + " 项" : "设置";
  $("facility-summary").hidden = !summary.length;
  $("facility-summary").replaceChildren(...summary.map((s) => element("span", "", s)));
}

function directInputs() {
  const materials = [...products(), ...shipmentTargets(draft).map((s) => s.item)].flatMap((name) => {
    const item = items.get(name);
    return item?.raw_by_surface?.[draft.surface] || item?.default_raw || [];
  });
  const local = localItems(draft);
  return [...new Set(materials)].filter((k) => items.has(k) && !local.has(k) && !Object.hasOwn(draft.per_min, k));
}

function surfaceInputs() {
  const local = localItems(draft);
  return (data.surface_raw?.[draft.surface] || []).filter(
    (k) => items.has(k) && !local.has(k) && !Object.hasOwn(draft.per_min, k),
  );
}

function recommendedInputs() {
  const local = surfaceInputs();
  if (local.length) return local;
  if (current() && result.value.inputs_s) return Object.keys(result.value.inputs_s);
  const direct = directInputs();
  return direct.length
    ? direct
    : (data.base_raw || []).filter((k) => !localItems(draft).has(k) && !Object.hasOwn(draft.per_min, k));
}

function showScrapDemand() {
  const box = $("scrap-demand");
  const rate = scrapRate ?? (current() ? result.value.inputs_s?.scrap : null);
  box.textContent = Number.isFinite(rate) && rate > 0
    ? "预计废料 " + displayRate(rate * (perSecond ? 1 : 60)) + (perSecond ? " / 秒" : " / 分")
    : "";
}

function renderMaterials() {
  const list = $("materials");
  list.replaceChildren();
  const automatic = !draft.raw;
  $("auto").setAttribute("aria-pressed", automatic);
  $("custom").setAttribute("aria-pressed", !automatic);
  const synced = current() && result.value.inputs_s;
  const local = surfaceInputs();
  const materials = draft.raw || (synced ? Object.keys(result.value.inputs_s) : local);
  const level = $("scrap-level");
  const max = data.settings.research["scrap-recycling"];
  const scrap = draft.surface === "fulgora" || materials.includes("scrap") || localItems(draft).has("scrap");
  $("scrap-research").hidden = !scrap || max == null;
  if (!$("scrap-research").hidden) {
    level.max = max;
    if (document.activeElement !== level) level.value = researchLevels(draft, data.settings)["scrap-recycling"] ?? 0;
    level.setAttribute("aria-invalid", String(!level.validity.valid));
    showScrapDemand();
  }
  for (const name of materials) {
    const used = synced && Object.hasOwn(result.value.inputs_s, name);
    const chip = element("span", "chip");
    const item = used ? button("追踪" + label(name)) : element("span");
    item.className = "raw-name";
    item.append(swatch(name), element("span", "", label(name)));
    if (used) {
      item.dataset.item = name;
      item.setAttribute("aria-pressed", String($("material").value === name));
      item.onclick = () => locate(name);
    }
    chip.append(item);
    if (!automatic) {
      const remove = button("移除外供物料 " + label(name), "close");
      remove.className = "raw-remove";
      remove.onclick = () => {
        draft.raw = draft.raw.filter((k) => k !== name);
        renderTargets();
        renderMaterials();
        changed();
      };
      chip.append(remove);
    } else chip.classList.add("automatic");
    list.append(chip);
  }
  if (!automatic) {
    const edit = button("编辑外部输入", "add", "添加输入");
    edit.className = "add-input";
    edit.onclick = () => pick(null, true);
    list.append(edit);
    if (local.length && (local.length !== materials.length || local.some((k) => !materials.includes(k)))) {
      const reset = button("用当地原料替换当前输入", "", "使用" + worlds[draft.surface] + "原料");
      reset.className = "add-input";
      reset.onclick = () => {
        draft.raw = local;
        renderTargets();
        renderMaterials();
        changed();
      };
      list.append(reset);
    }
    const upstream = directInputs();
    if (upstream.length) {
      const direct = button("仅外供产物配方的上游原料", "", "取直接原料");
      direct.className = "add-input";
      direct.onclick = () => {
        draft.raw = upstream;
        renderTargets();
        renderMaterials();
        changed();
      };
      list.append(direct);
    }
  } else if (!synced) {
    list.append(element("small", "", local.length ? "从当地原料中按需取用。" : "生成时按需选择外供物料。"));
  }
  const preset = automatic || (materials.length === local.length && local.every((k) => materials.includes(k)));
  const recovery = ["recycle", "recycle_overflow", "byproducts", "expected"].some((k) => k in draft);
  if (draft.surface === "fulgora" && preset && !recovery)
    list.append(element("small", "", "按废料的期望产量规划，回收混合余料。"));
  if (draft.surface === "aquilo" && preset)
    list.append(element("small", "", "钬板需要从外星运入。"));
  if (draft.surface === "vulcanus" && materials.includes("lava") && !draft.recycle_overflow &&
      !draft.recycle?.length && !materials.includes("stone") && !Object.hasOwn(draft.per_min, "stone")) {
    const note = draft.byproducts
      ? "多余石矿从传送带输出，需要持续接走。"
      : "多余石矿优先制成填埋材料后回收。勾选「允许剩余副产物」可改为输出。";
    list.append(element("small", "", note));
  }
  if (draft.surface === "vulcanus" && materials.includes("lava") && !draft.recycle?.length &&
      !draft.recycle_overflow && !draft.byproducts) {
    const option = element("label", "melt-control");
    const toggle = element("input");
    toggle.type = "checkbox";
    const level = element("input");
    level.type = "number";
    level.min = "1";
    level.max = "99";
    level.step = "1";
    level.value = draft.molten_copper_overflow || 70;
    level.setAttribute("aria-label", "熔融铜管网溢流阈值（%）");
    toggle.checked = draft.molten_copper_overflow !== 0;
    level.disabled = !toggle.checked;
    toggle.onchange = () => {
      level.disabled = !toggle.checked;
      draft.molten_copper_overflow = toggle.checked ? level.valueAsNumber : 0;
      changed();
    };
    level.onchange = () => {
      level.value = Math.max(1, Math.min(99, Math.round(level.valueAsNumber || 70)));
      draft.molten_copper_overflow = level.valueAsNumber;
      changed();
    };
    option.append(toggle, "缺石时允许切配方销毁多余熔融铜");
    const setting = element("div", "melt-control");
    setting.append("管网液位超过", level, "% 时启泵");
    list.append(option, setting);
  }
}

function pick(replace = null, raw = false, context) {
  const dialog = $("picker"),
    search = $("query"),
    list = $("choices");
  const selection = new Set(context ? context.selection : draft.raw || []);
  $("picker-title").textContent =
    context?.title || (raw ? "选择外部输入" : replace ? "更换产物" : "添加产物");
  $("confirm-raw").hidden = !raw;
  const local = localItems(draft);
  const records = data.items
    .filter((i) => (context ? context.accept(i) : raw ? !local.has(i.name) : supported(i, draft.surface)))
    .map((item) => {
      const name = item.name;
      const reason = context
        ? ""
        : Object.hasOwn(draft.per_min, name) && name !== replace
          ? "已选产物"
          : !raw && selection.has(name)
            ? "已选输入"
            : "";
      const title = label(name);
      const query = [title, name, shortName(name, title), searchNames[name]]
        .join(" ")
        .toLowerCase();
      return { name, title, query, reason };
    });
  function choose(name) {
    if (context) {
      dialog.close();
      context.apply(name);
      return;
    }
    const previous = replace && draft.per_min[replace];
    if (replace) {
      draft.per_min = Object.fromEntries(
        Object.entries(draft.per_min).map(([k, n]) => [k === replace ? name : k, n]),
      );
    } else {
      draft.per_min[name] = Object.values(draft.per_min).find((n) => quantity(n) > 0) || 60;
    }
    dialog.close();
    renderTargets();
    renderMaterials();
    changed();
    const input = $("targets").querySelectorAll("input")[products().indexOf(name)];
    if (input) {
      input.focus();
      if (!previous) input.select();
    }
  }
  function count(n) {
    $("choice-count").textContent = raw
      ? "已选 " + selection.size + " 种物料"
      : "可选 " + n + " 种产物";
    $("confirm-raw").disabled = !context && selection.size === 0;
  }
  function render() {
    const terms = search.value.trim().toLowerCase().split(/\s+/);
    const matches = records.filter((item) => terms.every((t) => item.query.includes(t)));
    const rank = (item) =>
      item.reason ? 3 : selection.has(item.name) ? 0 : science[item.name] ? 1 : 2;
    matches.sort((a, b) => rank(a) - rank(b));
    const rows = document.createDocumentFragment();
    count(matches.filter((item) => !item.reason).length);
    for (const { name, title, reason } of matches) {
      const b = button(title),
        description = element("span");
      description.append(element("strong", "", title));
      if (title !== name) description.append(element("small", "", name));
      b.append(swatch(name), description);
      if (reason) {
        b.disabled = true;
        b.append(element("small", "", reason));
      }
      if (raw) {
        const mark = () => {
          b.setAttribute("aria-pressed", String(selection.has(name)));
          b.querySelector("svg")?.remove();
          if (selection.has(name)) b.append(icon("check"));
        };
        mark();
        b.onclick = () => {
          if (selection.has(name)) selection.delete(name);
          else selection.add(name);
          mark();
          count();
        };
      } else b.onclick = () => choose(name);
      rows.append(b);
    }
    if (!matches.length) rows.append(element("p", "", "没有匹配项"));
    list.replaceChildren(rows);
    list.scrollTop = 0;
  }
  $("confirm-raw").onclick = () => {
    dialog.close();
    if (context) return context.apply([...selection]);
    draft.raw = [...selection];
    renderTargets();
    renderMaterials();
    changed();
  };
  search.value = "";
  search.oninput = render;
  search.onkeydown = (event) => {
    if (event.isComposing) return;
    if (event.key === "Escape") {
      event.preventDefault();
      dialog.close();
      return;
    }
    if (event.key === "Enter") {
      event.preventDefault();
      list.querySelector("button:enabled")?.click();
    }
    if (event.key === "ArrowDown") {
      event.preventDefault();
      list.querySelector("button:enabled")?.focus();
    }
  };
  list.onkeydown = (event) => {
    if (!["ArrowUp", "ArrowDown"].includes(event.key)) return;
    event.preventDefault();
    const active = [...list.querySelectorAll("button:enabled")];
    const i = active.indexOf(event.target);
    if (i === 0 && event.key === "ArrowUp") search.focus();
    else active[i + (event.key === "ArrowUp" ? -1 : 1)]?.focus();
  };
  render();
  dialog.showModal();
  search.focus();
}

function renderObjective() {
  const ordered = draft.optimize?.length;
  $("custom-order").textContent = ordered ? "自定义 · " + ordered + " 项" : "自定义顺序…";
  const action = ordered ? "编辑优化顺序" : "自定义优化顺序";
  $("open-order").setAttribute("aria-label", action);
  $("open-order").textContent = ordered ? "编辑" : "自定义";
  $("open-order").title = ordered ? orderSummary(draft.optimize) : action;
  $("objective").value = ordered ? "custom" : draft.objective;
  $("objective-text").textContent = $("objective").selectedOptions[0].label;
}

function drawForm() {
  $("plan-method").textContent = plannerTitle(draft);
  $("surface").value = draft.surface;
  $("surface-text").textContent = worlds[draft.surface] || draft.surface;
  renderObjective();
  $("seed").value = draft.seed;
  renderOptions();
  renderTargets();
  renderMaterials();
  changed();
}

function editorConfig(source) {
  return normalized(source.id ? exampleDraft(source.config) : source.config);
}

function isGallery(key) {
  return key === "all" || key === "layouts" || Object.hasOwn(worlds, key);
}

function replaceExampleLink(id, gallery, stage) {
  const url = new URL(location.href);
  if (id) url.searchParams.set("example", id);
  else url.searchParams.delete("example");
  if (gallery || isGallery(url.searchParams.get("gallery"))) {
    if (gallery) url.searchParams.set("gallery", gallery);
    else url.searchParams.delete("gallery");
    if (stage) url.searchParams.set("galleryStage", stage);
    else url.searchParams.delete("galleryStage");
  }
  if (url.href === location.href) return;
  try {
    history.replaceState(history.state, "", url);
  } catch (error) {
    // Browsers may prohibit changing the query of a local file URL.
    if (error.name !== "SecurityError") throw error;
  }
}

function restore(source, updateLink = true) {
  const config = editorConfig(source);
  endSearch();
  draft = config;
  original = source;
  configs.attach(source, draft);
  for (const group of $("settings").querySelectorAll("details")) group.open = false;
  drawForm();
  $("settings").scrollTop = 0;
  if (source.result) display(source.result, source.title, !source.generated);
  else {
    clearResult();
    if (source.preview || source.evidence) openPreview(source);
  }
  if (updateLink) replaceExampleLink(source.id);
}

async function openPreview(source) {
  cancelPreview();
  const task = new AbortController();
  previewRequest = task;
  const report = (state = {}) => {
    if (!task.signal.aborted) assetStatus("example-loading", {
      label: source.evidence ? "解析归档" : source.gzip ? "解压示例" : "下载示例",
      ...state,
    });
  };
  report();
  $("empty").textContent = source.title;
  try {
    const value = source.evidence
      ? await archiveResult(source, task.signal)
      : await engine.loadExample(source, report);
    if (task.signal.aborted) return;
    source.result = value;
    display(value, source.title, true);
  } catch (error) {
    if (task.signal.aborted) return;
    $("empty").textContent = "配置已载入，可以编辑或重新生成。";
    report({ label: "未能打开示例", error, action: () => openPreview(source) });
  }
}

async function archiveResult(source, signal) {
  if (source.result) return source.result;
  const value = await engine.inspect(source.blueprint, signal);
  if (value.blueprint !== source.blueprint) throw new Error("蓝图与归档记录不符。");
  const { evidence } = source;
  return {
    ...value,
    source: "archive",
    surface: source.config.surface || "nauvis",
    evidence,
    verified: true,
    inputs_s: evidence.inputs_s,
    outputs_s: evidence.outputs_s,
  };
}

async function inspectBlueprint(archive) {
  const dialog = $(archive ? "library" : "inspect-dialog");
  const status = $(archive ? "preset-status" : "inspect-status");
  if (dialog.getAttribute("aria-busy") === "true") return;
  const owner = new AbortController();
  const stop = () => owner.abort();
  dialog.addEventListener("close", stop, { once: true });
  dialog.setAttribute("aria-busy", "true");
  const content = $(archive ? "presets" : "inspect-text");
  content.inert = true;
  $("inspect-select").disabled = $("inspect-open").disabled = true;
  status.hidden = false;
  status.textContent = "正在解析蓝图…";
  try {
    const blueprint = archive?.blueprint ?? $("inspect-text").value.trim();
    if (!blueprint) throw new Error("请先粘贴蓝图串或选择文件。");
    const value = archive
      ? await archiveResult(archive, owner.signal)
      : await engine.inspect(blueprint, owner.signal);
    if (owner.signal.aborted || !dialog.open) return;
    if (archive) {
      archive.result = value;
      restore(archive);
      toast("正在查看论文归档。点击“游戏实测”可查看测量记录。");
    } else {
      endSearch();
      feedback();
      display(value, value.label || "蓝图预览", false);
      $("inspect-text").value = "";
      toast("已打开蓝图。生成新图时仍使用当前生产配置。");
    }
    dialog.close();
    if (matchMedia("(max-width:860px)").matches) window.scrollTo({ top: 0 });
  } catch (error) {
    if (!owner.signal.aborted) status.textContent = error.message;
  } finally {
    content.inert = false;
    dialog.removeEventListener("close", stop);
    dialog.setAttribute("aria-busy", "false");
    $("inspect-select").disabled = $("inspect-open").disabled = false;
  }
}

function exampleRates(config) {
  const entries = Object.entries(config.per_min);
  if (!entries.length) return facilitySummary(config, label).join(" · ");
  const show = (rate) => displayRate(rateValue(quantity(rate)));
  const common = entries[0][1];
  if (entries.every(([, rate]) => quantity(rate) === quantity(common)))
    return unit() + (entries.length > 1 ? "各 " : " ") + show(common);
  return unit() + " " + entries.map(([key, rate]) => label(key) + " " + show(rate)).join("、");
}

const measurements = { strict: "逐秒达标", demand: "按需交付", mean: "平均达标", orbit: "轨道实收" };
const thumbnails = new WeakMap();
const layoutTab = "布局对照";
let galleryTab = "全部";

function exampleStats(kind, parts) {
  const line = element("small", kind);
  for (const part of parts) line.append(element("span", "", part));
  return line;
}

function openExamples(locationKey) {
  const panel = $("library");
  const list = $("presets");
  const filters = $("preset-stages");
  const surface = $("preset-surface");
  list.replaceChildren();
  filters.replaceChildren();
  $("preset-status").hidden = true;
  const cards = [];
  const comparisons = new Map();
  const chapters = ["新地星六瓶", "火箭", "三颗星", "玄冥", "传说"];
  const sequence = (entry) => entry.stage ? chapters.indexOf(entry.stage) : chapters.length;
  for (const source of [...data.examples].sort((a, b) => sequence(a) - sequence(b))) {
    if (source.hidden) continue;
    const { evidence, result, preview } = source;
    const stage = source.stage || "论文归档";
    const saved = editorConfig(source);
    const title = source.title;
    const preset = button(title);
    const current = source === original && signature(draft) === signature(saved);
    preset.setAttribute("aria-current", String(current));
    const text = element("span", "example-content");
    const labelLine = element("span", "example-meta");
    labelLine.append(element("b", "", stage), worlds[saved.surface]);
    const dimensions = result?.metrics || preview;
    if (dimensions && !evidence) {
      const { width, height } = dimensions;
      labelLine.append(element("small", "", width + " × " + height + " 格"));
    }
    if (current) labelLine.append(icon("check"));
    text.append(labelLine, element("strong", "", title), element("small", "example-rates", exampleRates(saved)));
    if (source.comparison && dimensions) {
      const { width, height, belt_tiles, pipe_tiles } = dimensions;
      const lengths = ["占地 " + number.format(width * height) + " 格", "带长 " + number.format(belt_tiles) + " 格"];
      if (pipe_tiles) lengths.push("管长 " + number.format(pipe_tiles) + " 格");
      text.append(exampleStats("example-lengths", lengths));
    }
    const focus = evidence
      ? "查看 " + evidence.copies + " 份工厂的逐秒产量和整组更新耗时。"
      : source.focus;
    if (focus) text.append(element("small", "example-focus", focus));
    if (result?.measurement || preview) {
      const { mode, window_s } = result?.measurement || preview;
      text.append(exampleStats("example-tested", [
        "种子 " + saved.seed,
        "搜索 " + number.format(source.config.attempts) + " 轮",
        measurements[mode] + " " + window_s + " 秒",
      ]));
    }
    if (!evidence) {
      const canvas = thumbnails.get(source) || element("canvas");
      const ratio = dimensions.width / dimensions.height;
      const wide = cards.length === 0 && ratio >= 3;
      preset.classList.toggle("example-wide", wide);
      if (!thumbnails.has(source)) {
        canvas.width = wide ? 1600 : 800;
        canvas.height = Math.round(canvas.width / Math.min(wide ? 4.25 : 3.5, Math.max(1.7, ratio)));
      }
      canvas.setAttribute("aria-hidden", "true");
      preset.append(canvas);
    }
    preset.append(text);
    preset.onclick = () => {
      if (!configs.confirmSwitch()) return;
      if (evidence) return inspectBlueprint(source);
      panel.close();
      restore(source);
    };
    cards.push({ stage, preset, source, surface: saved.surface });
    if (source.comparison) {
      const key = source.comparison;
      if (!comparisons.has(key)) {
        const head = element("h3", "comparison-title", key);
        head.append(element("small", "", exampleRates(saved)));
        comparisons.set(key, [head]);
      }
      comparisons.get(key).push(preset);
    }
  }
  function galleryLink(key) {
    const stage = key && key !== "全部" && key !== layoutTab ? key : null;
    const gallery = key === layoutTab ? "layouts" : key && surface.value;
    replaceExampleLink(new URLSearchParams(location.search).get("example"), gallery, stage);
  }
  const matches = (card) => surface.value === "all" || card.surface === surface.value;
  function selectTab(key) {
    galleryTab = key;
    for (const b of filters.children) b.setAttribute("aria-pressed", String(b.textContent === key));
    const paired = key === layoutTab;
    galleryLink(key);
    list.classList.toggle("comparing", paired);
    for (const card of cards)
      card.preset.hidden = paired ? !card.source.comparison : !matches(card) || (key !== "全部" && key !== card.stage);
    const order = paired
      ? [...comparisons.values()].flat().concat(cards.filter((c) => !c.source.comparison).map((c) => c.preset))
      : cards.map((c) => c.preset);
    list.replaceChildren(...order);
    list.scrollTop = 0;
  }
  function showStages(tab) {
    filters.replaceChildren();
    for (const key of ["全部", ...chapters, layoutTab, "论文归档"]) {
      if (key === layoutTab ? !comparisons.size || surface.value !== "all"
        : key !== "全部" && !cards.some((card) => matches(card) && card.stage === key)) continue;
      const filter = button(key, null, key);
      filter.onclick = () => selectTab(key);
      filters.append(filter);
    }
    selectTab([...filters.children].some((b) => b.textContent === tab) ? tab : "全部");
  }
  const place = locationKey || surface.value;
  surface.replaceChildren(new Option("全部地点 · " + cards.length, "all"));
  for (const [key, name] of Object.entries(worlds)) {
    const count = cards.filter((card) => card.surface === key).length;
    if (count) surface.add(new Option(name + " · " + count, key));
  }
  if (cards.some((card) => card.surface === place)) surface.value = place;
  surface.onchange = () => showStages("全部");
  showStages(galleryTab);
  showDialog("library");
  if (galleryTab === layoutTab) list.querySelector('button[aria-current="true"]:not([hidden])')?.scrollIntoView({ block: "nearest" });
  const observer = new IntersectionObserver((entries) => {
    for (const { isIntersecting, target } of entries) {
      if (!isIntersecting || !panel.open) continue;
      const { source } = cards.find((card) => card.preset === target);
      const canvas = target.querySelector("canvas");
      observer.unobserve(target);
      const note = element("small", "example-focus", "正在载入预览…");
      if (!source.result) target.querySelector(".example-content").append(note);
      engine.loadExample(source).then((value) => {
        if (!panel.open || !target.isConnected) return;
        drawExample(canvas, value, label);
        thumbnails.set(source, canvas);
        note.remove();
      }).catch(() => {
        note.textContent = "预览未载入，点击重试";
        canvas.hidden = true;
      });
    }
  }, { root: list });
  for (const { source, preset } of cards) {
    if (!source.evidence && !thumbnails.has(source)) observer.observe(preset);
  }
  panel.addEventListener("close", () => {
    observer.disconnect();
    if (!panel.open) galleryLink(null);
  }, { once: true });
}

function setupEditor() {
  setupOptions();
  const sites = new Set([...data.surfaces, "auto"]);
  for (const site of sites) $("surface").add(new Option(worlds[site] || site, site));
  $("surface").onchange = () => {
    draft.surface = $("surface").value;
    drawForm();
    const wrong = products().filter((k) => !supported(items.get(k), draft.surface));
    if (wrong.length) feedback("请更换此地无法生产的产物，如" + label(wrong[0]) + "。");
  };
  $("open-order").onclick = () => editOrder(draft, (preference, order) => {
    draft.objective = preference;
    if (order.length) draft.optimize = order;
    else delete draft.optimize;
    renderObjective();
    changed();
  });
  $("objective").onchange = () => {
    if ($("objective").value === "custom") {
      renderObjective();
      $("open-order").click();
      return;
    }
    draft.objective = $("objective").value;
    delete draft.optimize;
    renderObjective();
    changed();
  };
  $("seed").oninput = () => {
    draft.seed = $("seed").valueAsNumber;
    changed();
  };
  $("random").onclick = () => {
    draft.seed = crypto.getRandomValues(new Uint32Array(1))[0] & 0x7fffffff;
    $("seed").value = draft.seed;
    changed();
  };
  $("auto").onclick = () => {
    delete draft.raw;
    renderTargets();
    renderMaterials();
    changed();
  };
  $("custom").onclick = () => {
    if (draft.raw) return;
    draft.raw = recommendedInputs();
    renderTargets();
    renderMaterials();
    changed();
  };
  $("minute").onclick = $("second").onclick = (event) => {
    perSecond = event.currentTarget === $("second");
    $("minute").setAttribute("aria-pressed", String(!perSecond));
    $("second").setAttribute("aria-pressed", String(perSecond));
    renderTargets();
    showScrapDemand();
    if (result) renderFlows(result.value);
  };
  $("edit-facilities").hidden = !data.nodes;
  $("edit-facilities").onclick = () => editFacilities(data, draft, label, (next) => {
    draft = normalized(next);
    replaceExampleLink();
    drawForm();
  });
  $("add-target").onclick = () => pick();
  $("add-shipment").onclick = () => pickShipment();
  const scrap = $("scrap-level");
  scrap.oninput = () => {
    const value = scrap.value === "" && !scrap.validity.badInput ? undefined : scrap.valueAsNumber;
    modifyOption("levels", "scrap-recycling", value);
    scrap.setAttribute("aria-invalid", String(!scrap.validity.valid));
    changed();
  };
  scrap.onblur = () => {
    if (scrap.value === "" && !scrap.validity.badInput)
      scrap.value = researchLevels(draft, data.settings)["scrap-recycling"] ?? 0;
  };
  $("reset").onclick = () => {
    if (configs.confirmSwitch()) restore(original);
  };
  $("examples").onclick = () => openExamples();
  $("preview-blueprint").onclick = () => {
    $("inspect-status").hidden = true;
    showDialog("inspect-dialog");
    $("inspect-text").focus();
  };
  $("inspect-open").onclick = () => inspectBlueprint();
  $("inspect-select").onclick = () => $("inspect-file").click();
  $("inspect-file").onchange = async (event) => {
    const file = event.target.files[0];
    event.target.value = "";
    if (!file) return;
    try {
      if (file.size > engine.blueprintLimit) throw new Error("蓝图文件不能超过 10 MiB。");
      const text = await file.text();
      if (!$("inspect-dialog").open) return;
      $("inspect-text").value = text.trim();
      await inspectBlueprint();
    } catch (error) {
      $("inspect-status").textContent = error.message;
      $("inspect-status").hidden = false;
    }
  };
  $("import").onclick = () => $("config-file").click();
  $("config-file").onchange = async (event) => {
    const file = event.target.files[0];
    event.target.value = "";
    if (!file) return;
    try {
      if (file.size > 1024 * 1024) throw new Error("配置文件不能超过 1 MiB。");
      const cfg = JSON.parse(await file.text());
      if (cfg?.blueprint && cfg?.layout)
        throw new Error("这是布局文件。要重新生成蓝图，请导入“配置文件”菜单导出的生产配置。");
      if (cfg?.sites) {
        planning.importNetwork(cfg);
        return;
      }
      if (!configs.confirmSwitch()) return;
      restore({ title: file.name, config: cfg });
      toast("已载入 " + file.name);
    } catch (err) {
      feedback(err instanceof SyntaxError ? "无法解析文件，请选择有效的 JSON 配置。" : err.message);
    }
  };
  $("export").onclick = () => {
    const issue = invalid(draft);
    if (issue) return feedback(issue);
    const json = JSON.stringify(draft, null, 2) + "\n";
    save(new Blob([json], { type: "application/json" }), "factorithm-" + draft.surface + ".json");
  };
}

function renderOverview(value) {
  const { metrics: m, layout, initial_stock: stock } = value;
  const densities = densityRows(value, label);
  const primary = densities.filter((d) => d.actual === densities[0]?.actual);
  const single = primary.length === 1 ? primary[0] : null;
  const envelope = ["manhattan_hull", "non_routing_occupancy"].includes($("objective").value);
  const structure = $("objective").value !== "machine_occupancy" && Number.isFinite(m.non_routing_occupancy);
  const occupancy = structure ? m.non_routing_occupancy : m.machine_occupancy;
  const tiles = structure ? m.non_routing_tiles : m.machine_tiles;
  const details = [
    [
      "进深 × 宽度",
      (m.depth ?? m.width) + " × " + (m.interface_width ?? m.height),
      "格",
      m.heat_perimeter ? `热管外框 ${m.heat_frame_width} × ${m.heat_frame_height} 格`
        : "含接口 " + layout.width + " × " + layout.height + " 格",
    ],
    envelope && Number.isFinite(m.manhattan_hull)
      ? ["曼哈顿凸包", number.format(m.manhattan_hull), "格",
        "矩形占地 " + number.format(m.area) + " 格，凸包外 " + number.format(m.area - m.manhattan_hull) + " 格"]
      : ["占地面积", number.format(m.area), "格"],
    [
      structure ? "非管带占地率" : "生产建筑占地率",
      Number.isFinite(occupancy) ? (occupancy * 100).toFixed(1) : "—",
      "%",
      Number.isFinite(tiles) ? number.format(tiles) + " / " + number.format(m.area) + " 格" : "",
    ],
    single
      ? [(single.actual ? "实测" : "计划") + "每百格", displayRate(single.rate), single.unit,
        single.role + " · " + single.name + " · 主体每 100 格，按占地矩形计算"]
      : ["生产机器", number.format(m.machines), "台"],
    ["传送带总长", Number.isFinite(m.belt_tiles) ? number.format(m.belt_tiles) : "—", "格"],
    stock
      ? ["启动用" + label(stock.item), number.format(stock.total), "个", "每台离心机放入 " + stock.per_machine + " 个，回流库存充足后自动出料。"]
      : ["管道总长", Number.isFinite(m.pipe_tiles) ? number.format(m.pipe_tiles) : "—", "格"],
  ];
  $("overview").replaceChildren(
    ...details.map(([title, value, unit, info]) => {
      const group = element("dl");
      const data = element("dd", "", value);
      if (info) group.title = info;
      data.append(element("small", "", unit));
      group.append(element("dt", "", title), data);
      return group;
    }),
  );
}

function locate(key) {
  preview.trace($("material").value === key ? "" : key);
}

function renderFlows(value) {
  const { inputs_s, outputs_s, orbital_exports_s, recycle_s, fluid_void_s, evidence, ports, initial_stock: stock, recovery, measurement } = value;
  const lists = [
    [inputs_s, evidence ? "实测消耗" : "外部输入"],
    [outputs_s, evidence ? "实测输出" : "计划输出"],
    [orbital_exports_s, "轨道计划交付"],
    [recycle_s && Object.keys(recycle_s).length ? recycle_s : null, "计划回收"],
    [fluid_void_s, "切配方销毁"],
  ].filter(([rates]) => rates && Object.keys(rates).length);
  const notes = facilityLines(value, label).map((s) => element("p", "stock-note", s));
  document.querySelector('[aria-controls="flows"]').hidden = !lists.length && !notes.length;
  const feed = recovery?.feed;
  if (!evidence && feed && inputs_s?.[feed] > 0) {
    const rate = n => displayRate(n * (perSecond ? 1 : 60)) + (perSecond ? " / 秒" : " / 分");
    const belts = ports?.filter(p => p.role === "input" && p.item === feed).length;
    const observed = measurement?.recovery;
    const actual = observed?.feed === feed && measurement.window_s > 0
      ? "，实测消耗 " + rate(observed.consumed / measurement.window_s) : "";
    const count = belts ? "，共 " + belts + " 条进料带" : "";
    notes.push(element("p", "stock-note", label(feed) + "理论需求 " + rate(inputs_s[feed]) +
      actual + count + "。随机回收的短期产量会波动，供料需留余量。"));
  }
  $("flows").replaceChildren(
    ...notes,
    ...(stock
      ? [element("p", "stock-note", "启动时向每台离心机放入 " + stock.per_machine + " 个" + label(stock.item) + "，共 " + stock.total + " 个。回流库存充足后自动出料。")]
      : []),
    ...lists.map(([rates, role]) => {
      const list = element("dl", "list");
      list.append(element("dt", "", role + " · " + unit()));
      for (const [key, value] of Object.entries(rates)) {
        const row = element("dd");
        const stack = rates === inputs_s ? inputStackLabel(ports, key) : "";
        row.title = [label(key), key, stack].filter(Boolean).join(" · ");
        const action = button("追踪" + label(key));
        action.className = "flow-link";
        action.dataset.item = key;
        action.setAttribute("aria-pressed", String($("material").value === key));
        action.append(
          swatch(key),
          element("span", "", stack ? label(key) + " · " + stack : label(key)),
          element("b", "", displayRate(value * (perSecond ? 1 : 60))),
        );
        action.onclick = () => locate(key);
        row.append(action);
        list.append(row);
      }
      return list;
    }),
  );
}

function renderMeasurement({ products, mode, window_s, warmup_s, game, period_s = 1, recovery }) {
  $("evidence-title").textContent = "示例实测 · Factorio " + game;
  $("delivery-title").textContent = measurements[mode];
  const demand = mode === "demand";
  const orbit = mode === "orbit";
  $("delivery-expected").textContent = orbit ? "目标总量" : demand ? "应取总量" : "最低 / 秒";
  $("delivery-actual").textContent = orbit ? "轨道实收" : demand ? "实取总量" : "平均 / 秒";
  $("delivery-run").textContent =
    "预热 " + warmup_s + " 秒，连续测量 " + window_s + " 秒。" +
    (orbit ? "" : demand ? "每 " + period_s + " 秒核对一次各出口的累计取货量。" : "按物料汇总各出口的到货量。");
  for (const p of products.filter((row) => row.channel === "orbit")) {
    $("delivery-run").textContent += label(p.product) + "净生产 " + number.format(p.net_produced) +
      "，装载 " + number.format(p.loaded) + "，轨道收到 " + number.format(p.arrivals) +
      " 批，平均 " + displayRate(p.total * 60 / window_s) + " / 分。";
  }
  if (recovery) {
    $("delivery-run").textContent += "实测消耗 " + number.format(recovery.consumed) + " " +
      label(recovery.feed) + "，平均 " + number.format(recovery.consumed / window_s) + " / 秒。";
  }
  $("delivery-data").replaceChildren(...products.map(({ product, target, minimum, total, withdrawn, channel }) => {
    const row = element("tr");
    const values = channel === "orbit" ? [target, target * window_s, total] : demand ? [target, target * window_s, withdrawn] : [target, minimum, total / window_s];
    row.append(element("th", "", shortName(product, label(product))),
      ...values.map((v) => element("td", "", number.format(v))));
    return row;
  }));
  $("timing-title").textContent = "验收方式";
  $("timing-run").textContent = {
    strict: "不限速取货，每个出口每秒都达到目标。",
    demand: "按目标速率定时取货。每个出口在每个周期结束时都要交齐应取数量，出口缓存可以吸收生产波动。",
    mean: "不限速取货，按整个测量窗口内各出口的平均产量验收。",
    orbit: "按测量时段核对净生产量、装载量和平台接收量，三项都须达到目标。",
  }[mode];
}

function renderEvidence({ products, copies, warmup_s, window_s, outputs_s, tick_ms, blocks }) {
  $("delivery-expected").textContent = "最低 / 秒";
  $("delivery-actual").textContent = "平均 / 秒";
  $("evidence-title").textContent = "论文归档 · 游戏实测";
  $("delivery-title").textContent = "逐秒交付";
  $("timing-title").textContent = "整组更新耗时";
  $("delivery-run").textContent =
    copies +
    " 份工厂各预热 " +
    warmup_s +
    " 秒，再连续测量 " +
    window_s +
    " 秒。每种产物共有 " +
    number.format(copies * window_s) +
    " 个单厂秒样本。";
  $("delivery-data").replaceChildren(
    ...products.map(({ product, target, minimum }) => {
      const row = element("tr");
      row.append(
        element("th", "", shortName(product, label(product))),
        ...[target, minimum, outputs_s[product]].map((n) => element("td", "", number.format(n))),
      );
      return row;
    }),
  );
  $("timing-run").textContent =
    copies +
    " 份工厂同时运行，" +
    blocks +
    " 轮计时的中位数为 " +
    number.format(tick_ms) +
    " 毫秒 / 刻。此值包含整份存档的更新开销，受测试硬件影响。";
}

function renderDetails(value) {
  const { layout, metrics: m, surface, search, heating, belts, belt_stack_size, power } = value;
  const ports = belts && beltSettings({ belts, belt_stack_size });
  const rows = [
    ["生产地点", worlds[surface] || surface],
    m.heat_perimeter
      ? ["施工尺寸（含接头）", `${m.depth} × ${m.interface_width} 格`]
      : ["放置尺寸（含接口）", layout.width + " × " + layout.height + " 格"],
    ["含测试接口", m.heat_perimeter ? `${layout.width} × ${layout.height} 格` : null],
    ...densityRows(value, label).map((d) => [
      d.name + " · " + d.role + (d.actual ? "实测" : "计划") + "每百格", d.rate, d.unit.trim(),
    ]),
    ["生产机器", m.machines, "台"],
    ["生产建筑占地", m.machine_tiles, "格"],
    ["生产建筑占地率", Number.isFinite(m.machine_occupancy) ? 100 * m.machine_occupancy : null, "%"],
    ["非管带占地", m.non_routing_tiles, "格"],
    ["非管带占地率", Number.isFinite(m.non_routing_occupancy) ? 100 * m.non_routing_occupancy : null, "%"],
    ["整厂曼哈顿凸包", m.manhattan_hull, "格"],
    ["凸包内空地", Number.isFinite(m.manhattan_hull) ? m.manhattan_hull - m.used : null, "格"],
    ["地面利用率", Number.isFinite(m.occupancy) ? 100 * m.occupancy : null, "%"],
    ["主体占用", m.used, "格"],
    ["主体空地", m.empty_tiles ?? (m.used == null ? null : m.area - m.used), "格"],
    ["传送带地表占地", m.surface_belt_tiles, "格"],
    ["管道地表占地", m.surface_pipe_tiles, "格"],
    ["输入分段缺口", m.input_breaks, "处"],
    ["合并同料入口的最小横移", m.input_gather_length, "格"],
    ...patternRows(m),
    ["本体造价指数", m.cost_index],
    ["本体实体数", m.entities],
    ["插件塔", m.beacons, "座"],
    ["连续成排的插件塔", m.regularity?.in_run, "座"],
    ["塔阵规则度", m.beacon_order, "%"],
    ["等距或成对重复的塔", m.beacon_supported, "座"],
    ["最大设备间隙", m.largest_equipment_gap, "格"],
    ["生产设备间最大留空", m.production_gap, "格"],
    ["生产区边缘缺口", m.edge_recess_tiles, "格"],
    ["外围管带内侧空隙", m.route_gap_tiles, "格"],
    ["最长连续空隙", m.longest_route_gap, "格"],
    ["离群设备占地", m.detached_site_tiles, "格"],
    ["重复排局部失配", m.row_mismatch_tiles, "格"],
    ["内聚排布代价", m.cohesion_cost, "格"],
    ["UPS 估算代价", m.ups, ""],
    ["生产设备、机械臂和分流器合计", m.ups_entities, "个"],
    ["机械臂接带端点", m.belt_hand_contacts, "个"],
    ["可容纳 3 × 3 设备的空地", m.open_area_3, "格"],
    ["同排接收设备间隙", m.receiver_gap_tiles, "格"],
    ["错位塔对", m.beacon_stagger, "对"],
    ["背靠背塔排重叠", m.double_beacon_span, "格"],
    ["布局复杂度（越低越好）", m.layout_complexity],
    ["机器排数", m.regularity?.machine_lines, "排"],
    ["插件塔排数", m.regularity?.beacon_lines, "排"],
    ["传送带变化点", m.belt_changes, "处"],
    ["排布规律度", m.pattern_score, " 分"],
    ["重复排列占比", m.pattern_coverage, "%"],
    ["跨排对齐率", m.pattern_alignment, "%"],
    ["接口相似度", m.pattern_detail, "%"],
    ["镜像成组抓手", m.mirrored_arms, " 个"],
    ["抓手镜像占比", m.arm_symmetry, "%"],
    ["设备成排分", m.alignment],
    ["最长连续塔排", m.longest_beacon_run, "座"],
    ["塔排平方分", m.beacon_run_score],
    ["机器排平方分", m.machine_run_score],
    ["机械臂排平方分", m.arm_run_score],
    ["沿机器中线对称的插件塔", m.reflected_beacons, "座"],
    ["机械臂", m.arms, "个"],
    ["相邻同向机械臂", m.arm_pairs, "对"],
    ["直插机械臂", m.direct, "个"],
    ...(m.multi_product_recyclers ? [
      ["机内分料覆盖率", m.recycler_sorting, "%"],
      ["机内分料回收机", m.sorting_recyclers, " 台"],
      ["多产物定料回收机", m.multi_product_recyclers, " 台"],
      ["回收机直取臂", m.recycler_pickups, " 个"],
      ["直送工厂的回收机", m.recycler_receivers, " 台"],
    ] : []),
    ["共享带出货批量调整", m.staggered_discharges, "处"],
    ...(m.metered_pickups || []).map(({ recipe, pickup, batch }) => [
      label(recipe) + " · 混带限流",
      "(" + pickup.join(", ") + ") 每次最多 " + batch + " 件",
    ]),
    ["分支供料上限估计", Number.isFinite(m.connected_supply) && m.connected_supply < 1 - 1e-7 ? 100 * m.connected_supply : null, "%"],
    ["走线总长", m.routing_tiles, "格"],
    ["占地与物流合计", m.compact, "格"],
    ["物流用量", m.logistics_tiles, "格"],
    ["传送带总长", m.belt_tiles, "格"],
    ["入口传送带", m.input_belts, "条"],
    ["输入带上限", ports && beltLabel(ports.input)],
    ["输出带上限", ports && beltLabel(ports.output)],
    ["地上传送带", m.surface_belts, "格"],
    ["地下传送带", m.underground_pairs, "对"],
    ["对向合流", m.opposed_merges, "处"],
    ["单侧并入", m.inline_merges, "处"],
    ["地下带分道", m.lane_filters, "处"],
    ["分流器", m.splitters, "个"],
    ["管道总长", m.pipe_tiles, "格"],
    ["管道与地下管口", m.pipe_entities, "个"],
    ...(surface === "space-platform"
      ? [
          ["供电", "地板配电，需另备电源"],
          ["建造", "平台自动建造"],
        ]
      : [
          ["供电", power ? "图内发电" : layout.entities.some((e) => e[5] === "ee-infinity-accumulator-primary-output") ? "图内有测试电源" : "需接入外部电网"],
          ["机器人平台", m.roboports, "座"],
          ...(m.roboports ? [["建造未覆盖", m.construction_missing, "格"], ["物流未覆盖", m.logistics_missing, "格"]] : []),
          ["斜向电线", m.diagonal_wires, "条"],
        ]),
    ["供热塔", m.heat_sources, "座"],
    ["供热占地（含塔）", m.thermal_tiles, "格"],
    ["热管", m.heat_pipes, "格"],
    ["外圈热管", m.perimeter_heat_pipes, "格"],
    ["外圈供热塔占地", m.perimeter_tower_tiles || null, "格"],
    ["内部热管", m.interior_heat_pipes, "格"],
    ["独立热网", heating?.networks, "个"],
    ["热管外框", m.heat_frame_width && m.heat_frame_height ? `${m.heat_frame_width} × ${m.heat_frame_height}` : null, "格"],
    ["热网对接", m.heat_perimeter && heating?.networks === 1 ? "四边闭合，地下进出料"
      : heating?.edge_columns?.length ? "上下第 " + heating.edge_columns.map((x) => x + 1).join("、") + " 列" : null],
    ["热源到最远热管", heating?.longest_path, "节"],
    ["供热塔总功率", heating?.capacity_watts > 0 ? heating.capacity_watts / 1e6 : null, "MW"],
    ["燃料产能折合供热上限", m.fuel_power_watts > 0 ? m.fuel_power_watts / 1e6 : null, "MW"],
    ["点火链最远供热距离", m.ignition_depth, "节"],
    ["补料链同时解冻（估算）", m.ignition_overlap_s, "秒"],
    ["首批燃料生产与投料（估算）", m.ignition_cycle_s, "秒"],
    ["出图轮数", search && search.solved + " / " + search.attempts, "", "search-count"],
  ];
  $("details").replaceChildren(
    ...rows
      .filter(([, v]) => v != null)
      .map(([title, value, unit = "", id]) => {
        const group = element("dl");
        const text = typeof value === "number" ? number.format(value) : value;
        const entry = element("dd", "", text + (unit ? " " + unit : ""));
        if (id) entry.id = id;
        group.append(element("dt", "", title), entry);
        return group;
      }),
  );
}

function renderLoads({ loads, processes, recovery }) {
  const tab = document.querySelector('[aria-controls="loads"]');
  tab.hidden = !loads?.length;
  $("loads").replaceChildren();
  if (tab.hidden) return;
  const recipes = new Map((processes || []).map((p) => [p.recipe, p]));
  const head = element("div", "load-row");
  for (const field of ["配方", "机器", "次数 / 秒", "理论上限 / 秒", "负载率"])
    head.append(element("span", "", field));
  $("loads").append(head);
  const additional = recoveryLoads(recovery);
  for (const p of [...loads, ...additional]) {
    const recipe = recipes.get(p.recipe);
    if (p === additional[0]) {
      $("loads").append(element("strong", "", "余料制造 · 预计负载"));
    }
    const title = label(p.recipe),
      output = p.product || Object.keys(recipe?.outputs || {})[0];
    const row = element("div", "load-row");
    const name = output ? button("追踪" + label(output)) : element("span");
    if (output) {
      name.append(swatch(output));
      name.dataset.item = output;
      name.onclick = () => locate(output);
      name.setAttribute("aria-pressed", String($("material").value === output));
    }
    const tool = p.machine || recipe?.machine;
    const feed = p.product ? (p.to_mixed_belt ? " · 送往混合回收带" : " · 独立回收并返料") : "";
    name.title = title + (tool ? " · " + label(tool) : "") + feed + " · " + p.recipe;
    name.append(element("span", "", title));
    const pct = element("span", "fraction", (p.fraction * 100).toFixed(1) + "%");
    pct.style.setProperty("--load", Math.min(100, p.fraction * 100) + "%");
    row.append(
      name,
      element("span", "", p.machines + " 台"),
      element("span", "", displayRate(p.runs_s)),
      element("span", "", displayRate(p.capacity_s)),
      pct,
    );
    $("loads").append(row);
  }
  const flows = recoveryPanel(recovery, label);
  if (flows) $("loads").append(flows);
}

function renderBill({ layout, metrics }) {
  const stats = new Map();
  for (const [, , , , , name, , , , quality = "normal"] of layout.entities) {
    const key = name + "@" + quality;
    if (!stats.has(key)) stats.set(key, { name, quality, count: 0 });
    stats.get(key).count++;
  }
  let modules = 0;
  for (const [part, count] of Object.entries(metrics.bill || {})) {
    if (!part.includes("@") || stats.has(part)) continue;
    const [name, quality] = part.split("@");
    stats.set(part, { name, count, quality });
    modules += count;
  }
  const list = element("dl", "list");
  for (const { name, quality, count } of [...stats.values()].sort((a, b) => b.count - a.count)) {
    const row = element("dd");
    const caption = equipmentLabel(name, label);
    row.title = caption + " · " + name;
    const grade = element("small", "", label(quality));
    grade.dataset.quality = quality;
    row.append(element("span", "", caption), grade, element("b", "", number.format(count)));
    list.append(row);
  }
  const title =
    number.format(layout.entities.length) +
    " 个实体（含接口）" +
    (modules ? " · " + number.format(modules) + " 个插件" : "");
  $("bill").replaceChildren(element("small", "", title), list);
}

function showReport(control) {
  for (const b of document.querySelectorAll(".report-nav nav button")) {
    b.setAttribute("aria-pressed", String(b === control));
    const tab = $(b.getAttribute("aria-controls"));
    tab.hidden = b !== control;
    tab.scrollTop = 0;
  }
}

function productNames(names) {
  return names
    .map((key) => (names.length > 2 ? shortName(key, label(key)) : label(key)))
    .join(" · ");
}

let redrawSession, undoRedraw;
function closeRedraw(restore = true) {
  if (!redrawSession) return;
  redrawSession.controller.abort();
  if (restore && redrawSession.after && result === redrawSession.base) preview.set(result.value, true);
  preview.selectRect(null);
  redrawSession = null;
  $("redraw-review").hidden = true;
  $("redraw-tools").hidden = false;
  indicate();
}

function startRedraw() {
  if (!current() || request) return toast("请先停止搜索并打开蓝图。");
  const edit = { base: result, controller: new AbortController() };
  redrawSession = edit;
  $("redraw-tools").hidden = true;
  $("redraw-review").hidden = false;
  $("redraw-apply").hidden = $("redraw-before").hidden = true;
  $("redraw-status").textContent = "拖框选中绕路两端 · 仅重布地面带和管道，固定机器与接点";
  preview.trace("");
  preview.selectRect(async (rect) => {
    if (edit.busy) return;
    edit.busy = true;
    $("redraw-status").textContent = "正在重布线路…";
    try {
      const next = await engine.inspect(edit.base.value.blueprint, edit.controller.signal, rect);
      if (edit !== redrawSession || result !== edit.base) return;
      const { runs, belts, pipes, turns } = next.redraw;
      edit.after = next;
      preview.selectRect(null);
      preview.set(next, true);
      $("verification").hidden = true;
      $("layout-warning").hidden = true;
      $("copy").disabled = $("download").disabled = true;
      $("redraw-before").hidden = $("redraw-apply").hidden = false;
      $("redraw-before").textContent = "看原图";
      $("redraw-status").textContent = `预览 · ${runs} 段，少 ${belts} 格带、${pipes} 格管，转弯 ${turns > 0 ? "−" : turns < 0 ? "+" : ""}${Math.abs(turns)}`;
    } catch (err) {
      if (edit === redrawSession) $("redraw-status").textContent = err.message;
    } finally {
      edit.busy = false;
    }
  });
}

function setupRedraw() {
  $("redraw").onclick = startRedraw;
  $("redraw-cancel").onclick = () => closeRedraw();
  $("redraw-before").onclick = () => {
    const edit = redrawSession;
    if (!edit?.after) return;
    edit.original = !edit.original;
    preview.set(edit.original ? edit.base.value : edit.after, true);
    $("redraw-before").textContent = edit.original ? "看新图" : "看原图";
  };
  $("redraw-apply").onclick = () => {
    if (!redrawSession?.after || !current()) return;
    const { base, after } = redrawSession;
    const title = $("name").textContent;
    endSearch();
    display(after, "局部重绘", false, true);
    undoRedraw = { base, title };
    $("redraw-undo").hidden = false;
    toast("已应用。请在游戏中确认供料与交付。");
  };
  $("redraw-undo").onclick = () => {
    if (!undoRedraw) return;
    const { base, title } = undoRedraw;
    display(base.value, title, base.sample, true);
    result.signature = base.signature;
    indicate();
  };
  document.addEventListener("keydown", (event) => {
    if (event.key === "Escape" && redrawSession) {
      event.preventDefault();
      event.stopImmediatePropagation();
      closeRedraw();
    }
  }, true);
}

function display(value, title, sample, refresh = false) {
  closeRedraw(false);
  undoRedraw = null;
  $("redraw-undo").hidden = true;
  if (!value?.blueprint || !value.layout?.entities?.length || !value.metrics)
    throw new Error("求解器没有返回有效的工厂布局。");
  cancelPreview();
  result = {
    value,
    signature: signature(draft),
    sample,
    filename:
      value.source === "import"
        ? "factorithm-preview"
        : value.evidence
          ? "factorithm-compact"
          : "factorithm-" + draft.surface + "-" + (products()[0] || draft.sinks?.[0]?.entity || "electricity"),
  };
  const name = productNames(products()) || facilitySummary(draft, label).join(" · ");
  $("name").textContent = title || name;
  if (draft.surface === "auto" && worlds[value.surface]) {
    $("name").textContent += " · " + worlds[value.surface];
    renderInfrastructure(value.surface);
  }
  $("name").title = title || name;
  $("verification").dataset.checked = String(Boolean(value.verified));
  $("verification").textContent = "游戏实测";
  if (value.measurement) renderMeasurement(value.measurement);
  else if (value.evidence) renderEvidence(value.evidence);
  preview.set(value, refresh);
  $("report").hidden = false;
  renderOverview(value);
  renderFlows(value);
  renderBill(value);
  renderLoads(value);
  renderDetails(value);
  if (!refresh || document.querySelector('.report-nav nav button[aria-pressed="true"]')?.hidden)
    showReport(document.querySelector(".report-nav nav button"));
  renderMaterials();
  indicate();
}

function clearResult() {
  closeRedraw(false);
  result = null;
  $("name").textContent = "蓝图预览";
  $("name").title = "";
  $("empty").textContent = "配置已载入，点击“生成蓝图”开始。";
  $("report").hidden = true;
  for (const id of ["overview", "bill", "flows", "loads", "details"]) $(id).replaceChildren();
  preview.set(null);
  renderMaterials();
  indicate();
}

function setupResult() {
  setupRedraw();
  $("drawing").addEventListener("trace", (event) => {
    for (const b of document.querySelectorAll("button[data-item]"))
      b.setAttribute("aria-pressed", String(event.detail === b.dataset.item));
  });
  for (const button of document.querySelectorAll(".report-nav nav button"))
    button.onclick = () => showReport(button);
  $("copy").onclick = async () => {
    if (!current()) return;
    const shown = result;
    const blueprint = shown.value.construction_blueprint || shown.value.blueprint;
    try {
      await navigator.clipboard.writeText(blueprint);
      if (shown !== result || !current()) return;
      $("copy").classList.add("done");
      $("copy").replaceChildren(icon("check"), "已复制");
      setTimeout(() => {
        $("copy").classList.remove("done");
        $("copy").replaceChildren(icon("copy"), copyLabel());
      }, 1800);
    } catch {
      if (shown !== result || !current()) return;
      $("exchange-text").value = blueprint;
      showDialog("exchange");
      $("exchange-text").focus();
      $("exchange-text").select();
    }
  };
  $("download-text").onclick = () => {
    if (!current()) return;
    const blueprint = result.value.construction_blueprint || result.value.blueprint;
    save(new Blob([blueprint], { type: "text/plain" }), result.filename + ".txt");
  };
  $("download-test").onclick = () => {
    if (!current() || !result.value.construction_blueprint) return;
    save(new Blob([result.value.blueprint], { type: "text/plain" }), result.filename + "-test.txt");
  };
  $("download-layout").onclick = () => {
    if (!current()) return;
    const file = new Blob([JSON.stringify(result.value)], { type: "application/json" });
    save(file, result.filename + "-layout.json");
  };
  $("download-image").onclick = async () => {
    if (!current()) return;
    const filename = result.filename + ".png";
    try {
      save(await preview.image(), filename);
    } catch (err) {
      feedback(err.message);
    }
  };
}

function trackTime(running) {
  clearInterval(clockTimer);
  if (!session) return;
  if (session.started != null) session.elapsed += performance.now() - session.started;
  session.started = running ? performance.now() : null;
  const update = () => {
    const active = session.started == null ? 0 : performance.now() - session.started;
    progress.clock(session.search.state, session.elapsed + active, running);
  };
  update();
  if (running) clockTimer = setInterval(update, 400);
}

function endSearch(phase) {
  trackTime(false);
  const state = session?.search.state;
  request?.abort();
  session?.search.close();
  session = null;
  if (data) busy(null);
  if (phase && state) {
    $("workload").hidden = true;
    progress.update(state, phase, false);
  }
}

function busy(controller) {
  if (controller) closeRedraw();
  request = controller;
  const running = Boolean(controller);
  const state = session?.search.state;
  const more = !running && state?.stop_reason ? nextEffort(state.effort) : null;
  $("settings").disabled = $("config-menu").disabled = false;
  $("threads").disabled = Boolean(session);
  $("threads").title = session ? "停止搜索后可调整线程数" : "";
  $("examples").disabled = !data.examples.length;
  $("generate").disabled = !engineReady;
  $("generate").classList.toggle("busy", running);
  $("generate").querySelector("span").textContent = running
    ? "停止搜索"
    : more
      ? "继续 · " + effortNames[more]
      : session
        ? "继续搜索"
        : "生成蓝图";
  $("pause").hidden = !session;
  $("preview-blueprint").hidden = Boolean(session);
  $("preview-blueprint").disabled = false;
  $("pause").disabled = false;
  $("pause").textContent = running ? "暂停" : more ? "结束" : "停止";
  $("pause").title = running ? "已分配的任务完成后暂停" : "结束搜索，保留已生成的蓝图";
  $("search-state").hidden = !session;
  showWorkload();
  if (session) trackTime(running);
  if (session) progress.update(state, running ? "搜索中" : more ? "自动停止" : "已暂停", running);
  $("generate")
    .querySelector("i")
    .replaceChildren(icon(running ? "stop" : "generate"));
  if (!result && !previewRequest) $("empty").textContent = running ? "正在搜索可行布局…" : "尚未生成蓝图";
  indicate();
}

function updateSearch(state) {
  if (state.effort && state.effort !== draft.effort) {
    draft.effort = state.effort;
    session.signature = signature(draft);
    if (session.best) session.best.signature = session.signature;
    if (session.reference && result?.value === session.reference.value) {
      result.signature = session.signature;
    }
    renderEffort();
    configs.update();
    indicate();
  }
  const elapsed = session.elapsed + (session.started == null ? 0 : performance.now() - session.started);
  candidates.update(state, elapsed);
  const candidate = state.layout ?? state.preview;
  if (candidate && state.retained) {
    display(session.reference.value, session.reference.title, session.reference.sample, true);
    session.best = null;
  } else if (candidate) {
    const match = data.examples.find(({ result: saved }) =>
      saved?.measurement && saved.blueprint === candidate.blueprint &&
      saved.construction_blueprint === candidate.construction_blueprint &&
      saved.inserter_capacity_level === candidate.inserter_capacity_level &&
      saved.belt_stack_size === candidate.belt_stack_size &&
      saved.surface === candidate.surface &&
      JSON.stringify(saved.levels) === JSON.stringify(candidate.levels) &&
      JSON.stringify(saved.outputs_s) === JSON.stringify(candidate.outputs_s) &&
      JSON.stringify(saved.orbital_exports_s) === JSON.stringify(candidate.orbital_exports_s));
    if (match) {
      candidate.measurement = match.result.measurement;
      candidate.verified = true;
    }
    if (session.best && session.best.value.blueprint === candidate.blueprint && state.layout) {
      session.best.value.search = candidate.search;
      $("search-count").textContent = candidate.search.solved + " / " + candidate.search.attempts;
    } else {
      display(candidate, null, false, Boolean(session.best));
    }
    if (!session.best) progress.first(elapsed);
    session.best = result;
  } else if (session.best && !state.previewed && !state.retained) {
    const stats = session.best.value.search;
    stats.attempts = state.step;
    stats.solved = state.solved;
    $("search-count").textContent = stats.solved + " / " + stats.attempts;
  }
  progress.update(state, $("pause").disabled ? "暂停中" : "搜索中", true);
}

async function solve(event) {
  event.preventDefault();
  if (!engineReady) return;
  if (request) {
    endSearch("已停止");
    return;
  }
  const issue = invalid(draft);
  if (issue) {
    if (!$("scrap-level").validity.valid) $("scrap-level").focus();
    else if (budgetError(draft)) $("attempts").focus();
    else if (optionError(draft)) {
      $("advanced").open = true;
      const group = layoutError(draft.layout_search) ? "layout-search" : beltError(draft) ? "belts" : "options";
      $(group).open = true;
      $(group).querySelector('[aria-invalid="true"], :invalid')?.focus();
    } else if (!$("seed").validity.valid) $("seed").focus();
    else if (draft.raw?.length === 0) $("materials").querySelector("button")?.focus();
    else $("targets").querySelector('[aria-invalid="true"]')?.focus();
    return feedback(issue);
  }
  feedback();
  cancelPreview();
  cancelEstimate();
  if (!machines) estimateKey = null;
  if (!session) {
    progress.reset(draft);
    const reference = draft.effort && !draft.attempts && current() && !result.value.source && result.value.search
      ? { ...result, title: $("name").textContent } : null;
    candidates.reset(draft, reference?.value);
    session = {
      elapsed: 0,
      signature: signature(draft),
      reference,
      search: engine.createSearch(structuredClone(draft), undefined, Number($("threads").value), reference?.value),
    };
  }
  const task = new AbortController();
  busy(task);
  if (matchMedia("(max-width:860px)").matches) window.scrollTo({ top: 0 });
  try {
    const state = await session.search.run((state) => {
      if (task === request) updateSearch(state);
    }, task.signal);
    if (task !== request) return;
    if ((state.paused || state.stop_reason) && (state.limit === null || state.step < state.limit))
      busy(null);
    else endSearch("已完成");
  } catch (err) {
    if (task !== request || task.signal.aborted) return;
    endSearch("搜索结束");
    feedback(err.message || "未能生成蓝图，请检查输入配置。");
  }
}

async function prepareEngine(index) {
  const notify = (state) => assetStatus("engine-loading", state);
  try {
    const active = await engine.initialize(index, notify);
    engineReady = true;
    notify();
    if (draft) {
      $("generate").disabled = false;
      estimateWorkload();
      if (original?.evidence && !result && previewRequest && $("example-loading").classList.contains("failed"))
        openPreview(original);
    }
    return active;
  } catch (error) {
    notify({
      label: "生成器未能启动",
      error,
      hint: index ? "仍可浏览和下载示例。" : "",
      action: index ? () => prepareEngine(index) : () => location.reload(),
    });
    return null;
  }
}

async function start() {
  $("loading").removeAttribute("data-boot");
  try {
    setupMenus();
    setupResult();
    preview.set(null);
    assetStatus("engine-loading", { label: "读取生产数据" });
    engine = await import("./engine.js");
    const index = engine.catalog();
    data = index || await prepareEngine(null);
    if (!data) return;
    const version = $("generator-version").dataset.version;
    if (version !== data.generator_version) {
      throw new Error("网页与生成器版本不一致。请刷新页面，或重新下载完整的离线版。");
    }
    for (const item of data.items) items.set(item.name, item);
    $("version").textContent = "太空时代 " + data.version;
    const localSource = (entry) => ({ entry, title: entry.name, config: entry.config });
    configs = configEditor({
      read: () => draft,
      signature,
      toast,
      validate: invalid,
      describe(cfg) {
        const names = Object.keys(cfg.per_min ?? {});
        if (!names.length) return [worlds[cfg.surface], ...facilitySummary(cfg, label)].filter(Boolean).join(" · ");
        const goal = names.length === 1 ? label(names[0]) : names.length + " 种产物";
        return [worlds[cfg.surface], goal, exampleRates(cfg)].join(" · ");
      },
      open: (entry) => restore(localSource(entry)),
      saved(entry) {
        original = entry ? localSource(entry) : { title: original.title, config: original.config };
        replaceExampleLink();
      },
      apply(config) {
        draft = normalized(config);
        drawForm();
      },
    });
    setupEditor();
    configureEquipment({
      settings: data.settings,
      engine,
      label,
      read: () => draft,
      layout: () => (current() && !result.value.source ? result.value.processes : null),
      apply(config) {
        draft = normalized(config);
        drawForm();
      },
    });
    $("adjust-threads").onclick = () => {
      $("advanced").open = true;
      $("threads").focus();
    };
    $("pause").onclick = () => {
      if (!request) {
        endSearch("已停止");
        return;
      }
      session.search.pause();
      $("pause").disabled = true;
      progress.update(session.search.state, "暂停中", true);
    };
    planning = configurePlanner({
      engine,
      data,
      label,
      read: () => draft,
      apply(config) {
        draft = normalized(config);
        drawForm();
      },
      pick: (options) => pick(null, options.multiple, options),
      openSite(site, record) {
        if (!configs.confirmSwitch()) return;
        restore({
          title: worlds[site] + " · " + productNames(Object.keys(record.job.per_min)),
          config: record.job,
          result: record.result,
          generated: true,
        });
        if (matchMedia("(max-width:860px)").matches) window.scrollTo({ top: 0 });
      },
    });
    const params = new URLSearchParams(location.search);
    const id = params.get("example");
    const selected = data.examples.find((source) => source.id === id);
    if (index) prepareEngine(index);
    let local;
    if (!id) {
      try {
        local = configs.last();
      } catch (error) {
        toast(error.message);
      }
    }
    if (local) {
      try {
        restore(localSource(local), false);
      } catch (error) {
        restore(data.examples[0], false);
        toast("已保存的配置无法载入。" + error.message);
      }
    } else restore(selected || data.examples[0], false);
    if (id && !selected) {
      replaceExampleLink();
      toast("未找到指定示例，已打开默认示例。");
    }
    editor.onsubmit = solve;
    busy(null);
    const gallery = params.get("gallery");
    if (isGallery(gallery)) {
      galleryTab = gallery === "layouts" ? layoutTab : params.get("galleryStage") || "全部";
      openExamples(gallery);
    }
  } catch (error) {
    $("empty").textContent = "无法载入生成器，请刷新页面重试。";
    assetStatus("engine-loading", {
      label: "网页载入失败",
      error,
      action: () => location.reload(),
      button: "重新加载",
    });
  }
}

start();
