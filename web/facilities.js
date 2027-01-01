import { $, button, displayRate, element, quantity, showDialog, worlds } from "./controls.js";

const sourceKinds = new Set(["mining-drill", "offshore-pump", "solar-panel", "accumulator", "generator", "boiler", "reactor"]);
const sinkKinds = new Set(["lab", "rocket-silo"]);
const examples = {
  "orbital-metallurgy": "祝融星 · 28,800 橙瓶/分 · 轨道交付",
  mining: "矿区 · 600 铁矿/分",
  "direct-smelting": "矿机直投电炉",
  solar: "光伏与储能 · 10 MW",
  "coal-power": "采煤供电 · 12 MW",
  "steam-power": "锅炉与蒸汽机 · 35.5 MW",
  nuclear: "核电 · 40 MW",
  research: "制瓶与研究 · 90 单位/分",
  launch: "祝融星 · 普通 240 瓶/分发射",
  "launch-legendary": "祝融星 · 传说 480 瓶/分发射",
};
const deviceNames = {
  "electric-mining-drill": "电力采矿机", "big-mining-drill": "大型采矿机", "burner-mining-drill": "热能采矿机",
  "offshore-pump": "近海泵", pumpjack: "抽油机", lab: "研究所", biolab: "生物研究所",
  "rocket-silo": "火箭发射井", "heating-tower": "供热塔", "nuclear-reactor": "核反应堆",
  "steam-engine": "蒸汽机", "steam-turbine": "汽轮机", boiler: "锅炉", "heat-exchanger": "换热器",
  "solar-panel": "太阳能板", accumulator: "蓄电池", lava: "岩浆销毁", "sulfuric-acid-geyser": "硫酸泉",
};
const levelNames = {
  "mining-productivity": "采矿产能", "research-speed": "研究速度",
  "research-productivity": "科研产能", "rocket-part": "火箭组件产能",
  "scrap-recycling": "废料回收产能",
};
const groups = ["sources", "sinks"];
const entries = (config) => groups.flatMap((key) => config[key] || []);
const shown = (k, label) => deviceNames[k] || label(k);
const techLabel = (id, label) => {
  const match = /^(.*)-(\d+)$/.exec(id);
  if (!match) return label(id);
  const title = levelNames[match[1]] || label(match[1]);
  return title === match[1] ? label(id) : title + " " + match[2];
};

export function hasFacilities(cfg) {
  return cfg.power_mw != null || groups.some((k) => cfg[k]?.length);
}

export function normalizeFacilities(cfg) {
  if (cfg.per_min && Object.hasOwn(cfg.per_min, "electricity")) {
    if (cfg.power_mw != null) throw new Error("净外送电力只能指定一次。");
    cfg.power_mw = quantity(cfg.per_min.electricity) / 60;
    delete cfg.per_min.electricity;
  }
  if (!hasFacilities(cfg)) return;
  cfg.per_min ??= {};
  cfg.quality ??= { machines: "normal", modules: "normal", beacons: "normal", inserters: "normal", heating_towers: "normal" };
}

export function facilityError(cfg, rules) {
  if (cfg.power_mw != null && (!Number.isFinite(cfg.power_mw) || cfg.power_mw <= 0))
    return "净外送功率须为正数，单位为 MW。";
  for (const key of groups) {
    const list = cfg[key] ?? [];
    if (!Array.isArray(list)) return "图内设施需要按组填写。";
    for (const n of list) {
      const d = rules?.devices[n?.entity];
      if (n?.count != null && (!Number.isSafeInteger(n.count) || n.count <= 0)) return "设备台数须为正整数。";
      if (n?.per_min != null && !(quantity(n.per_min) > 0)) return "每分钟需求量须为正数。";
      if (n?.entity === "lava" && key === "sinks") {
        if (!n.resource) return "请选择投入岩浆的物品。";
        continue;
      }
      if (!d || !(key === "sources" ? sourceKinds : sinkKinds).has(d.kind)) return "设备与图内供需类型不匹配。";
      if ((n.productivity_modules || 0) + (n.speed_modules || 0) > d.slots)
        return (deviceNames[n.entity] || n.entity) + " 的插件数量超过 " + d.slots + " 槽。";
      if (d.kind === "lab" && !rules.technologies[n.technology]) return "请选择研究项目。";
      if (d.kind === "mining-drill" && !deposits(rules, n.entity, cfg.surface).includes(n.resource))
        return "矿种与设备或地表不相容，请检查开采条件。";
      if (n.cargo_per_min && (n.per_min != null || n.cargo)) return "每分钟发货量与每发载荷不能同时指定。";
      for (const manifest of [n.cargo, n.cargo_per_min]) {
        if (manifest == null) continue;
        if (d.kind !== "rocket-silo" || !Object.keys(manifest).length) return "发射井需要指定货物。";
        for (const [item, amount] of Object.entries(manifest)) {
          const capacity = rules.payloads[item];
          if (!capacity || !(quantity(amount) > 0)) return "请选择可发射的货物并填写正数。";
          if (manifest === n.cargo && (!Number.isSafeInteger(amount) || amount > capacity))
            return "每发件数须为不超过火箭容量的正整数。";
        }
      }
    }
  }
}

export function deposits(rules, machine, surface) {
  const p = rules.devices[machine];
  return Object.keys(rules.deposits).filter((k) => {
    const r = rules.deposits[k];
    return (surface === "auto" || r.sites.includes(surface)) &&
      p.resource_categories.includes(r.category) && !(r.fluid && p.burner);
  });
}

export function localProducts(cfg, rules) {
  return new Set((cfg.sources || []).flatMap((n) => {
    if (n.entity === "offshore-pump") {
      if (cfg.surface === "auto") return Object.values(rules.shore).map((v) => v.fluid);
      return [rules.shore[cfg.surface]?.fluid].filter(Boolean);
    }
    return [rules.deposits[n.resource]?.product].filter(Boolean);
  }));
}

export function shipTargets(cfg, rules) {
  for (const [k, v] of Object.entries(cfg.per_min || {})) {
    if (!(rules.payloads[k] > 0 && quantity(v) > 0)) continue;
    addShipment(cfg, k, v);
    delete cfg.per_min[k];
  }
}

// Ground deliveries and silo cargo can name the same item. Each shipment
// belongs to its own silo group, including when several groups share a product.
export function shipmentTargets(cfg) {
  return (cfg.sinks ?? []).flatMap((silo, index) => {
    if (silo.entity !== "rocket-silo") return [];
    const manifest = silo.cargo_per_min ?? silo.cargo ?? {};
    const perLaunch = !silo.cargo_per_min && silo.per_min == null;
    return Object.keys(manifest).map((item) => ({ silo, index, manifest, item, perLaunch }));
  });
}

export function shipmentAmount({ silo, manifest, item, perLaunch }) {
  const amount = quantity(manifest[item]);
  return perLaunch || silo.cargo_per_min ? amount : amount * quantity(silo.per_min);
}

export function setShipmentAmount({ silo, manifest, item, perLaunch }, amount) {
  if (perLaunch || silo.cargo_per_min) manifest[item] = amount;
  else silo.per_min = amount / manifest[item];
}

export function addShipment(cfg, item, amount) {
  const silo = { entity: "rocket-silo", cargo_per_min: { [item]: amount } };
  (cfg.sinks ??= []).push(silo);
  return silo;
}

export function removeShipment(cfg, { silo, manifest, item }) {
  delete manifest[item];
  if (Object.keys(manifest).length) return;
  cfg.sinks = cfg.sinks.filter((n) => n !== silo);
  if (!cfg.sinks.length) delete cfg.sinks;
}

export function facilitySummary(cfg, label, { includeCargo = true } = {}) {
  return [
    ...(cfg.power_mw ? ["净供电 " + displayRate(cfg.power_mw) + " MW"] : []),
    ...entries(cfg).map((n) => {
      const title = shown(n.entity, label);
      if (n.technology) return title + " · " + techLabel(n.technology, label);
      if (n.resource) return title + " · " + shown(n.resource, label);
      if (includeCargo && n.cargo_per_min) return Object.entries(n.cargo_per_min).map(([k, q]) =>
        "发射" + label(k) + " " + displayRate(quantity(q)) + "/分").join("、");
      return title + (n.count ? " × " + n.count : "");
    }),
  ];
}

export function facilityLines(result, label) {
  const info = [];
  const { nodes = [], power, terrain = [] } = result;
  if (power?.target_mw != null) {
    info.push("净外送 " + displayRate(power.target_mw) + " MW · 内部预留 " + displayRate(power.internal_mw) + " MW");
    if (power.cycle_s > 0)
      info.push("昼夜周期 " + displayRate(power.cycle_s) + " 秒 · 储能 " + displayRate(power.storage_mj) + " MJ");
  }
  for (const n of nodes) {
    const d = n.details || {};
    const target = d.deposit || d.fluid || d.technology;
    const part = d.disposal ? "岩浆销毁" : shown(n.entity, label);
    const grade = n.quality ? label(n.quality) : "";
    const title = [grade + part + " × " + n.count, target && techLabel(target, (k) => shown(k, label))].filter(Boolean);
    if (n.unit === "MW") title.push(displayRate(n.rate_s) + " MW");
    if (n.unit === "launches/s") title.push(displayRate(n.rate_s * 60) + " 发/分");
    if (n.unit === "research-units/s") title.push(displayRate(n.rate_s * 60) + " 研究单位/分");
    if (n.unit === "items/s") title.push(displayRate(n.rate_s * 60) + " 件/分");
    if (n.unit === "cycles/s" || n.unit === "fluid/s") {
      for (const [k, v] of Object.entries(n.outputs_s)) title.push(label(k) + " " + displayRate(v * 60) + "/分");
    }
    if (d.coverage?.length) {
      const lo = Math.min(...d.coverage), hi = Math.max(...d.coverage);
      title.push("覆盖 " + (lo === hi ? lo : lo + "–" + hi) + " 塔");
    } else if (d.planned_beacons) title.push("估计 " + d.planned_beacons + " 塔");
    if (n.unit !== "MW" && n.utilization != null) title.push("计划负载 " + displayRate(n.utilization * 100) + "%");
    info.push(title.join(" · "));
  }
  const deps = new Set(terrain.map((v) => v.deposit).filter(Boolean));
  const wet = terrain.filter((v) => v.tile).length;
  if (wet) info.push("需预备 " + wet + " 格液面，位置见图。");
  if (deps.size > 1) info.push("需同址满足 " + deps.size + " 种矿床或资源点，施工前请核对实际矿区。");
  return info;
}

function field(title, control) {
  const wrap = element("label", "facility-field", title);
  wrap.append(control);
  return wrap;
}

function select(title, values, selected, change) {
  const menu = element("select");
  for (const [key, caption] of values) menu.add(new Option(caption, key));
  if (selected != null) menu.value = selected;
  menu.onchange = () => change(menu.value);
  return field(title, menu);
}

function numeric(name, obj, key, { min = 0, max, integer, placeholder = "自动", required, change } = {}) {
  const input = element("input");
  input.type = "number";
  input.min = min;
  if (max != null) input.max = max;
  input.step = integer ? 1 : "any";
  input.placeholder = placeholder;
  input.required = Boolean(required);
  input.value = obj[key] != null ? quantity(obj[key]) : "";
  input.oninput = () => {
    if (input.value === "") delete obj[key];
    else obj[key] = input.valueAsNumber;
    change?.();
  };
  return field(name, input);
}

function action(title, run, kind = "secondary") {
  const b = button(title, null, title);
  b.className = kind;
  b.onclick = run;
  return b;
}

export function editFacilities(data, draft, label, commit) {
  const rules = data.nodes;
  const host = $("facility-config");
  const problem = $("facility-error");
  let cfg = structuredClone(draft);
  const choices = (keys) => keys.map((k) => [k, shown(k, label)]);
  const items = data.items.filter((v) => !v.fluid).map((v) => v.name);
  const cargo = items.filter((k) => rules.payloads[k] > 0);
  const options = (group) => [
    ...Object.keys(rules.devices).filter((k) => {
      const d = rules.devices[k];
      if (d.kind === "mining-drill" && !deposits(rules, k, cfg.surface).length) return false;
      if (d.kind === "offshore-pump" && cfg.surface !== "auto" && !rules.shore[cfg.surface]) return false;
      return (group === "sources" ? sourceKinds : sinkKinds).has(d.kind);
    }),
    ...(group === "sinks" && (cfg.surface === "auto" || rules.shore[cfg.surface]?.destroy) ? ["lava"] : []),
  ];
  function add(group, entity) {
    if (!entity) return;
    const n = { entity };
    if (rules.devices[entity]?.kind === "mining-drill") n.resource = deposits(rules, entity, cfg.surface)[0];
    if (entity === "lava") n.resource = "stone";
    if (rules.devices[entity]?.kind === "lab") n.technology = "mining-productivity-1";
    (cfg[group] ??= []).push(n);
    render();
  }
  function shipment(box, n) {
    const mode = n.cargo_per_min ? "cargo_per_min" : n.cargo ? "cargo" : "parts";
    const modes = [["parts", "仅发射组件"], ["cargo_per_min", "按每分钟货量"], ["cargo", "按每发载荷"]];
    box.append(select("发射方式", modes, mode, (k) => {
      delete n.cargo_per_min;
      delete n.cargo;
      if (k === "cargo_per_min") delete n.per_min;
      if (k !== "parts") {
        const product = Object.keys(cfg.per_min).find((v) => cargo.includes(v)) ||
          cargo.find((v) => v.endsWith("science-pack") && data.items.find((i) => i.name === v)?.surfaces?.includes(cfg.surface)) ||
          cargo[0];
        n[k] = { [product]: k === "cargo" ? rules.payloads[product] : 60 };
      }
      render();
    }));
    if (mode !== "cargo_per_min") box.append(numeric("发射次数/分", n, "per_min"));
    if (mode === "parts") return;
    const manifest = n[mode];
    const keys = Object.keys(manifest);
    for (const item of keys) {
      box.append(select("货物", choices(cargo.filter((v) => v === item || !keys.includes(v))), item, (v) => {
        manifest[v] = mode === "cargo" ? rules.payloads[v] : manifest[item];
        delete manifest[item];
        render();
      }));
      box.append(numeric(mode === "cargo" ? "每发件数" : "发货件数/分", manifest, item, {
        required: true, integer: mode === "cargo", min: mode === "cargo" ? 1 : 0, max: mode === "cargo" ? rules.payloads[item] : undefined,
      }));
      if (keys.length > 1) box.append(action("移除" + label(item), () => {delete manifest[item]; render();}));
    }
    const next = cargo.find((k) => !keys.includes(k));
    if (next) box.append(action("添加货物", () => {manifest[next] = 1; render();}));
  }
  function card(group, n, i) {
    const d = rules.devices[n.entity] || {};
    const card = element("section", "facility-card");
    const head = element("div", "facility-heading");
    head.append(element("strong", "", shown(n.entity, label)), action("移除", () => {
      cfg[group].splice(i, 1); render();
    }, "facility-remove"));
    const box = element("div", "facility-fields");
    card.append(head, box);
    const role = d.kind;
    if (role === "mining-drill") {
      box.append(select("矿床", choices(deposits(rules, n.entity, cfg.surface)), n.resource, (v) => {n.resource = v; delete n.yield_percent; render();}));
      if (rules.deposits[n.resource]?.normal)
        box.append(numeric("丰度 %", n, "yield_percent", { placeholder: "100" }));
    }
    if (role === "offshore-pump") card.append(element("p", "", "取液 · " + label(rules.shore[cfg.surface]?.fluid || n.resource || "按地表选择")));
    if (role === "lab") {
      const all = Object.entries(rules.technologies).filter(([, t]) => Object.keys(t.packs).every((k) => d.inputs.includes(k)));
      box.append(select("研究项目", all.map(([k]) => [k, techLabel(k, label)]), n.technology, (k) => {n.technology = k; render();}));
      box.append(numeric("研究单位/分", n, "per_min"));
      const tech = rules.technologies[n.technology];
      if (tech) card.append(element("p", "", "每单位 " + tech.time + " 秒 · " + Object.entries(tech.packs).map(([k, v]) => label(k) + " ×" + v).join("、")));
    }
    if (role === "rocket-silo") shipment(box, n);
    if (n.entity === "lava") {
      box.append(select("投放物品", choices(items), n.resource, (k) => {n.resource = k;}));
      box.append(numeric("销毁件数/分", n, "per_min", { placeholder: "自动处理余料" }));
      return card;
    }
    if (d.burner && n.entity !== "nuclear-reactor") {
      const fuels = Object.keys(rules.fuels || {});
      box.append(select("燃料", choices(fuels.length ? fuels : ["coal", "solid-fuel", "rocket-fuel"]), n.fuel || "coal", (k) => {n.fuel = k;}));
    }
    if (role === "generator") box.append(numeric("外供蒸汽 ℃", n, "temperature"));
    box.append(numeric("设备台数", n, "count", { min: 1, integer: true }));
    box.append(select("设备品质", [["", "随生产设备"], ...choices(data.settings.grades)], n.quality || "", (v) => {if (v) n.quality = v; else delete n.quality;}));
    if (d.slots && !d.burner) {
      for (const [key, title] of [["productivity_modules", "产能插件"], ["speed_modules", "速度插件"]]) {
        box.append(numeric(title + " / " + d.slots, n, key, { integer: true, max: d.slots, placeholder: "0" }));
      }
      box.append(numeric("估计塔数", n, "towers", { integer: true }));
    }
    return card;
  }
  function render() {
    problem.hidden = true;
    host.replaceChildren();
    const top = element("div", "facility-fields");
    top.append(select("生产地点", [...data.surfaces, "auto"].map((k) => [k, worlds[k] || k]), cfg.surface || "nauvis", (k) => {
      cfg.surface = k;
      for (const n of cfg.sources || []) if (n.entity === "offshore-pump") delete n.resource;
      render();
    }));
    top.append(numeric("净外送功率 MW", cfg, "power_mw", { placeholder: "无外送目标" }));
    host.append(top, element("p", "", "净功率扣除厂内用电。光伏按当地昼夜周期配蓄电池。设备数量留空时按需求计算。"));
    const targets = Object.entries(cfg.per_min || {});
    if (targets.length) {
      host.append(element("p", "", "地面目标 · " + targets.map(([k, v]) => label(k) + " " + displayRate(quantity(v)) + "/分").join("、")));
      if (targets.some(([k]) => cargo.includes(k))) host.append(action("把地面物品目标转为火箭交付", () => {shipTargets(cfg, rules); render();}));
    }
    for (const group of groups) {
      const head = element("div", "facility-heading");
      const title = group === "sources" ? "图内供给" : "图内消耗";
      head.append(element("h3", "", title), select("添加", [["", "选择设备…"], ...choices(options(group))], "", (k) => add(group, k)));
      host.append(head);
      (cfg[group] || []).forEach((n, i) => host.append(card(group, n, i)));
    }
    const ore = new Set((cfg.sources || []).filter((n) => rules.devices[n.entity]?.kind === "mining-drill").map((n) => n.resource));
    if (ore.size > 1) host.append(element("p", "facility-warn", "多种资源点需要同址满足。可改为单独矿区开采，主厂通过外部输入接收原料。"));
    const levels = element("div", "facility-fields");
    cfg.levels ??= {};
    for (const [k, title] of Object.entries(levelNames)) levels.append(numeric(title, cfg.levels, k, {
      integer: true, max: k === "research-speed" ? rules.research_speed.length : data.settings?.research?.[k], placeholder: "随科技配置",
    }));
    host.append(element("h3", "", "科技等级"), levels);
  }
  const presets = $("facility-presets");
  presets.replaceChildren(select("载入整套配置", [["", "当前编辑内容"], ...Object.keys(rules.examples).map((k) => [k, examples[k] || k])], "", (k) => {
    cfg = structuredClone(k ? rules.examples[k] : draft);
    cfg.surface ??= "nauvis";
    cfg.per_min ??= {};
    render();
  }));
  $("apply-facilities").onclick = () => {
    for (const node of host.querySelectorAll("input")) if (!node.reportValidity()) return;
    const next = structuredClone(cfg);
    for (const key of groups) if (!next[key]?.length) delete next[key];
    if (!Object.keys(next.levels || {}).length) delete next.levels;
    normalizeFacilities(next);
    const local = localProducts(next, rules);
    if (next.raw) next.raw = next.raw.filter((k) => !local.has(k));
    try {
      const error = facilityError(next, rules);
      if (error) throw new Error(error);
      commit(next);
      $("facility-editor").close();
    } catch (error) {
      problem.textContent = error.message;
      problem.hidden = false;
      problem.scrollIntoView({block: "nearest"});
    }
  };
  render();
  showDialog("facility-editor");
}
