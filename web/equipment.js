import { $, button, element, icon, showDialog, worlds } from "./controls.js";
import { beltLayers } from "./belts.js";

const inheritedGrades = { heating_towers: "machines", burner_inserters: "inserters" };
const production = ["machines", "beacons", "inserters", ...Object.keys(inheritedGrades)];
const moduleNames = { productivity: "机内产能", speed: "机内速度", beacon: "塔内速度" };
const tiers = [1, 2, 3];
const bindingKeys = ["buildings", "productivity_modules", "speed_modules", "equipment"];
const arms = [
  "inserter",
  "fast-inserter",
  "bulk-inserter",
  "stack-inserter",
  "long-handed-inserter",
  "burner-inserter",
];
const switches = {
  beacons: "allow-beacons",
  machine_modules: "machine-modules",
  fill_machine_slots: "fill-machine-slots",
};
const poleFields = { pole: "pole", quality: "power-quality", alignment: "alignment" };
const stackingArm = "stack-inserter";
const availableArms = (config) =>
  beltLayers(config) > 1
    ? arms
    : arms.filter((name) => name !== stackingArm);

export function equipmentError(config, settings) {
  for (const key of ["quality", "modules", ...bindingKeys, "levels"]) {
    const field = config[key];
    if (field !== undefined && (!field || typeof field !== "object" || Array.isArray(field)))
      return key + " 应为 JSON 对象。";
  }
  for (const [key, level] of Object.entries(config.levels ?? {})) {
    const max = settings.research?.[key];
    if (max != null && (!Number.isInteger(level) || level < 0 || level > max)) {
      const name = key === "scrap-recycling" ? "废料回收产能" : "生产力科技";
      return name + "等级应为 0 至 " + max + " 的整数。";
    }
  }
  for (const [key, grade] of Object.entries(config.quality || {})) {
    if ((!production.includes(key) && key !== "modules") || !settings.grades.includes(grade))
      return "不支持的设备品质 " + key + " / " + grade + "。";
  }
  for (const [role, entry] of Object.entries(config.modules || {})) {
    if (!Object.hasOwn(moduleNames, role)) return "未知的插件用途 modules." + role + "。";
    if (!entry || typeof entry !== "object" || Array.isArray(entry))
      return "modules." + role + " 应为 JSON 对象。";
    const unknown = Object.keys(entry).find((k) => k !== "tier" && k !== "quality");
    if (unknown !== undefined) return "未知的插件设置 modules." + role + "." + unknown + "。";
    if ("tier" in entry && !tiers.includes(entry.tier))
      return moduleNames[role] + "插件等级应为 1、2 或 3。";
    if ("quality" in entry && !settings.grades.includes(entry.quality))
      return moduleNames[role] + "插件品质无效。";
  }
  for (const key of Object.keys(switches))
    if (config[key] !== undefined && typeof config[key] !== "boolean") return key + " 应为布尔值。";
  if (config.inserters !== undefined) {
    const names = config.inserters;
    if (!Array.isArray(names) || !names.length) return "至少允许一种机械臂。";
    if (names.some((name) => !arms.includes(name))) return "配置中有不支持的机械臂。";
    if (new Set(names).size !== names.length) return "机械臂列表有重复项。";
  }
  const level = config.inserter_capacity_level;
  if (level !== undefined) {
    if (!Number.isInteger(level) || level < 0 || level > 7)
      return "机械臂运量加成应为 0 至 7 的整数。";
  }
  const size = config.belt_stack_size;
  if (size !== undefined && ![1, 2, 3, 4].includes(size)) return "堆叠层数应为 1 至 4 的整数。";
  if (size === 4 && level < 7) return "四层堆叠需要机械臂运量加成 7 级。";
  if (config.game === "base" && size > 1) return "纯本体不支持传送带堆叠。";
  if (beltLayers(config) === 1 && (config.inserters?.includes(stackingArm) ||
    config.belts?.input?.stacked || config.belts?.output?.stacked))
    return "启用堆叠机械臂或堆叠进出料需要至少两层堆叠科技。";
  if (
    config.furnace_fuel !== undefined &&
    !Object.hasOwn(settings.furnace_fuels ?? {}, config.furnace_fuel)
  )
    return "此物品不能用作石炉或钢炉燃料。";
  for (const [recipe, count] of Object.entries(config.speed_modules ?? {})) {
    if (!Number.isSafeInteger(count) || count < 0) return recipe + " 的速度插件数量应为非负整数。";
  }
  const power = { ...settings.power, ...config.power };
  if (
    Object.keys(power).some((k) => !Object.hasOwn(poleFields, k)) ||
    !Object.hasOwn(settings.poles, power.pole) ||
    !Object.hasOwn(settings.poles[power.pole], power.quality) ||
    !["adaptive", "strict", "free"].includes(power.alignment)
  )
    return "不支持的供电设备、品质或对齐方式。";
}

function equipmentGrade(config, settings, key) {
  const fallback = inheritedGrades[key] ?? key;
  return config.quality?.[key] ?? config.quality?.[fallback] ?? settings.quality[fallback];
}

export function researchLevels(config, settings) {
  const legendary = production.every((key) =>
    (key === "beacons" && config.beacons === false) ||
    equipmentGrade(config, settings, key) === "legendary"
  ) && Object.keys(moduleNames).every((role) =>
    (role === "beacon" ? config.beacons : config.machine_modules) === false ||
    readModule(config, settings, role).quality === "legendary"
  );
  const defaults = legendary ? settings.levels : (settings.standard_levels ?? settings.levels);
  return { ...defaults, ...config.levels };
}

export function equipmentSummary(config, settings, label) {
  const power = { ...settings.power, ...config.power };
  const grades = new Set(
    production
      .filter((key) => !Object.hasOwn(inheritedGrades, key) || ["aquilo", "auto"].includes(config.surface))
      .map((key) => equipmentGrade(config, settings, key)),
  );
  for (const role of Object.keys(moduleNames))
    grades.add(readModule(config, settings, role).quality);
  const grade = grades.size === 1 ? label([...grades][0]) + "设备" : "分项品质";
  if (config.surface === "space-platform") return grade + " · 需另备电源";
  const level = config.inserter_capacity_level;
  return grade + " · " + label(power.quality) + label(power.pole) +
    (level === undefined ? "" : " · 运量 " + level + " 级");
}

export function equipmentHints(config, settings, label) {
  const grades = production
    .filter((key) => key !== "beacons" || config.beacons !== false)
    .map((key) => equipmentGrade(config, settings, key));
  const roles = Object.keys(moduleNames).filter((role) =>
    (role === "beacon" ? config.beacons : config.machine_modules) !== false,
  );
  const modules = roles.map((role) => {
    const { quality, tier } = readModule(config, settings, role);
    return label(quality) + " " + tier + " 级";
  });
  const allowed = config.inserters ?? availableArms(config);
  const capacity = config.inserter_capacity_level;
  const selection = !allowed.length ? "待选择" : allowed.length === arms.length ? "全部"
    : allowed.length > 2 ? "允许 " + allowed.length + " 种" : allowed.map(label).join("、");
  return {
    grades: new Set(grades).size === 1 ? label(grades[0]) : "分项品质",
    modules: !roles.length ? "已禁用"
      : new Set(modules).size === 1
        ? (roles.length === 3 ? "" : (roles[0] === "beacon" ? "仅插件塔 · " : "仅机内 · ")) + modules[0]
        : roles.map((role, i) => moduleNames[role] + " " + modules[i]).join(" · "),
    arms: capacity === undefined ? selection : "运量 " + capacity + " 级 · " + selection,
  };
}

export function readModule(config, settings, role) {
  const defaults = settings.modules?.[role];
  const entry = config.modules?.[role];
  return {
    tier: entry?.tier ?? defaults?.tier ?? 3,
    quality:
      entry?.quality ?? config.quality?.modules ?? defaults?.quality ?? settings.quality.modules,
  };
}

export function writeModule(config, settings, role, key, value) {
  const inherited = readModule({ quality: config.quality }, settings, role);
  const entry = { ...config.modules?.[role] };
  if (value === inherited[key]) delete entry[key];
  else entry[key] = value;
  assign(config, "modules", role, Object.keys(entry).length ? entry : undefined);
}

function assign(config, field, key, value) {
  if (value !== undefined) {
    (config[field] ??= {})[key] = value;
  } else if (config[field]) {
    delete config[field][key];
    if (!Object.keys(config[field]).length) delete config[field];
  }
}

function bound(config, name) {
  return bindingKeys.some((k) => Object.hasOwn(config[k] || {}, name));
}

export function slotOptions(config, recipe, machine) {
  const speed = config.machine_modules === false
    ? 0
    : config.speed_modules?.[recipe] ?? (config.fill_machine_slots === false ? 0 : undefined);
  const room = machine.slots - (speed ?? 0);
  const max = config.machine_modules === false ? 0 : Math.min(machine.max_prod, room);
  return { max, speed };
}

export function readDomain(config, { recipe, machines, chosen }) {
  const pinned = config.buildings?.[recipe];
  const count = config.productivity_modules?.[recipe];
  const domain = config.equipment?.[recipe];
  const selected = {};
  for (const option of machines) {
    const { machine } = option;
    const { max } = slotOptions(config, recipe, option);
    if (pinned && machine !== pinned) continue;
    if (
      domain &&
      !(Array.isArray(domain) ? domain.includes(machine) : Object.hasOwn(domain, machine))
    )
      continue;
    if (!pinned && !domain && chosen && machine !== chosen.machine) continue;
    const choices = domain?.[machine];
    const all = Array.from({ length: max + 1 }, (_, i) => i);
    const values = Array.isArray(choices) ? choices
      : choices === "all" ? all
      : config.fill_machine_slots === false ? [0]
      : domain ? all : [chosen?.prod ?? max];
    const counts = count == null ? values : [count];
    const allowed = counts.filter((n) => all.includes(n));
    if (allowed.length) selected[machine] = [...new Set(allowed)].sort((a, b) => a - b);
  }
  return selected;
}

export function writeDomain(config, recipe, selected) {
  for (const key of bindingKeys)
    if (!selected || key !== "speed_modules") assign(config, key, recipe, undefined);
  if (selected) assign(config, "equipment", recipe, structuredClone(selected));
}

export function setMachineModules(config, enabled) {
  if (enabled) {
    delete config.machine_modules;
    return;
  }
  config.machine_modules = false;
  delete config.productivity_modules;
  delete config.speed_modules;
  for (const [recipe, domain] of Object.entries(config.equipment ?? {})) {
    if (!Array.isArray(domain)) config.equipment[recipe] = Object.keys(domain);
  }
}

export function setInserters(config, names) {
  if (names.length === arms.length && arms.every((name) => names.includes(name)))
    delete config.inserters;
  else config.inserters = names.slice();
}

export function setInserterLevel(config, level) {
  if (level === undefined) delete config.inserter_capacity_level;
  else config.inserter_capacity_level = level;
  if (level < 7 && config.belt_stack_size === 4) config.belt_stack_size = 3;
}

export function setBeltLayers(config, size) {
  if (size === undefined) delete config.belt_stack_size;
  else config.belt_stack_size = size;
  if (beltLayers(config) > 1) return;
  if (config.inserters) config.inserters = config.inserters.filter((name) => name !== stackingArm);
  for (const role of ["input", "output"]) {
    const side = config.belts?.[role];
    if (side?.stacked) {
      delete side.stacked;
      if (!Object.keys(side).length) delete config.belts[role];
    }
  }
  if (config.belts && !Object.keys(config.belts).length) delete config.belts;
}

export function machineLabel(config, { recipe, machines, chosen }, label) {
  if (!chosen) return "当前计划未使用";
  const machine = machines.find((m) => m.machine === chosen.machine);
  const name = label(chosen.machine);
  if (!machine?.slots && !chosen.prod && !chosen.speed)
    return machine?.fuel ? name + " · " + label(machine.fuel) : name;
  const speed =
    config.machine_modules === false
      ? 0
      : (chosen.speed ??
        config.speed_modules?.[recipe] ??
        (machine && config.fill_machine_slots !== false ? machine.slots - chosen.prod : 0));
  const empty = machine ? machine.slots - chosen.prod - speed : 0;
  return name + " · 产能 " + chosen.prod + " / 速度 " + speed + (empty ? " / 空 " + empty : "");
}

function checkbox(label, caption, checked) {
  const wrap = element("label");
  const input = element("input");
  input.type = "checkbox";
  input.checked = checked;
  input.setAttribute("aria-label", label);
  wrap.append(input, element("span", "", caption));
  return { input, wrap };
}

function recipeControl(config, row, label, changed) {
  const { recipe, machines } = row;
  const box = element("details", "recipe-setting");
  box.dataset.recipe = recipe;
  const title = element("summary");
  const result = machineLabel(config, row, label);
  const status = element("small");
  const updateStatus = () => {
    const custom = bound(config, recipe);
    status.textContent = custom ? "已限定" : "自动";
    status.classList.toggle("restricted", custom);
  };
  updateStatus();
  const name = element("span", "recipe-name", label(recipe));
  name.title = recipe;
  title.append(name, element("span", "recipe-choice", result), status, icon("angle"));
  const options = element("div", "recipe-domains");
  if (!machines.length && !bound(config, recipe)) {
    options.append(element("small", "", "此工序没有可切换的设备或插件配置。"));
    box.append(title, options);
    return box;
  }
  const selected = readDomain(config, row);
  const header = element("div", "machine-line");
  const reset = button("恢复" + label(recipe) + "的自动选择", null, "自动选择");
  header.append(element("small", "", "允许的设备"), element("small", "", "产能插件数量"), reset);
  reset.onclick = () => {
    writeDomain(config, recipe);
    box.classList.remove("invalid-domain");
    updateStatus();
    changed();
  };
  options.append(header);
  for (const option of machines) {
    const { machine, slots } = option;
    const { max, speed } = slotOptions(config, recipe, option);
    const text = label(recipe) + "，" + label(machine);
    const line = element("div", "machine-line");
    const pick = checkbox(text, label(machine), Boolean(selected[machine]));
    const chips = element("div", "module-chips");
    const counts = Array.from({ length: max + 1 }, (_, i) => i);
    pick.input.disabled = max < 0;
    const draw = () => {
      const current = selected[machine] || [];
      pick.input.checked = current.length > 0;
      for (const control of chips.querySelectorAll("input"))
        control.checked = current.includes(Number(control.value));
      const valid = Object.keys(selected).length > 0;
      box.classList.toggle("invalid-domain", !valid);
      if (valid) writeDomain(config, recipe, selected);
      updateStatus();
      changed();
    };
    pick.input.onchange = () => {
      if (pick.input.checked) selected[machine] = [config.fill_machine_slots === false ? 0 : max];
      else delete selected[machine];
      draw();
    };
    for (const n of counts) {
      const desc = text + "，" + n + " 个产能插件，" + (speed ?? slots - n) + " 个速度插件";
      const option = checkbox(desc, String(n), selected[machine]?.includes(n) || false);
      option.input.value = String(n);
      option.wrap.title = desc;
      option.input.onchange = () => {
        const values = new Set(selected[machine] || []);
        if (option.input.checked) values.add(n);
        else values.delete(n);
        if (values.size) selected[machine] = [...values].sort((a, b) => a - b);
        else delete selected[machine];
        draw();
      };
      chips.append(option.wrap);
    }
    const all = button("比较" + text + "的全部产能插件数量", null, "全选");
    all.onclick = () => {
      selected[machine] = counts;
      draw();
    };
    if (max <= 0) {
      const info =
        max < 0
          ? "速度插件超出槽位"
          : option.fuel
            ? label(option.fuel)
            : !slots
              ? "无插件槽"
              : config.machine_modules === false
                ? "空槽"
                : "速度 " + (speed ?? slots);
      chips.replaceChildren(element("small", "", info));
      all.hidden = true;
    }
    line.append(pick.wrap, chips, all);
    options.append(line);
  }
  if (config.machine_modules !== false && machines.some((m) => m.slots)) {
    const controls = element("div", "slot-controls");
    const caption = element("label", "", "速度插件");
    const speed = element("select");
    speed.setAttribute("aria-label", label(recipe) + "的速度插件数量");
    speed.add(new Option(config.fill_machine_slots === false ? "默认留空" : "填满余槽", ""));
    const limit = Math.max(...machines.map((m) => m.slots));
    for (let n = 0; n <= limit; n++) {
      const entry = new Option(n + " 个", String(n));
      entry.disabled = machines.some((m) => selected[m.machine]?.some((p) => p + n > m.slots));
      speed.add(entry);
    }
    speed.value = config.speed_modules?.[recipe] ?? "";
    speed.onchange = () => {
      assign(config, "speed_modules", recipe, speed.value === "" ? undefined : Number(speed.value));
      updateStatus();
      changed();
    };
    const bare = button(label(recipe) + "不装插件", null, "不装插件");
    bare.onclick = () => {
      for (const key of Object.keys(selected)) selected[key] = [0];
      writeDomain(config, recipe, selected);
      assign(config, "speed_modules", recipe, 0);
      updateStatus();
      changed();
    };
    caption.append(speed);
    controls.append(caption, bare);
    options.append(controls);
  }
  box.append(title, options);
  return box;
}

export function configureEquipment({ settings, engine, label, read, layout, apply }) {
  const dialog = $("equipment");
  const list = $("machine-options");
  const notice = $("machine-notice");
  const status = $("equipment-status");
  const save = $("apply-equipment");
  const filter = $("filter-recipes");
  let draft, initial, calculation, timer;
  const fields = [...production.map((k) => $("grade-" + k)), $("power-quality")];
  const armFields = new Map();
  for (const name of arms) {
    const choice = checkbox(label(name), label(name), true);
    choice.input.value = name;
    choice.input.onchange = () => {
      setInserters(
        draft,
        arms.filter((id) => armFields.get(id).checked),
      );
      refresh();
    };
    armFields.set(name, choice.input);
    $("arm-options").append(choice.wrap);
  }
  const capacity = $("inserter-capacity-level");
  const layers = $("belt-stack-size");
  for (let level = 0; level <= 7; level++) capacity.add(new Option(level + " 级", String(level)));
  function syncArms() {
    const level = draft.inserter_capacity_level;
    capacity.value = level ?? "";
    layers.value = draft.game === "base" ? "1" : draft.belt_stack_size ?? "";
    layers.disabled = draft.game === "base";
    layers.options[4].disabled = level < 7;
    const allowed = availableArms(draft);
    for (const [name, field] of armFields) {
      field.disabled = !allowed.includes(name);
      field.checked = !field.disabled && (draft.inserters === undefined || draft.inserters.includes(name));
    }
    const n = level ?? 7;
    const height = beltLayers(draft);
    const normal = 1 + Number(n >= 2) + Number(n >= 7) + Number(height === 4);
    const bulk = [2, 3, 4, 5, 6, 8, 10, 12][n];
    $("capacity-note").textContent = "每次最多取放 " + normal + " 件，集装机械臂 " + bulk + " 件" +
      (height > 1 ? "，堆叠机械臂 " + (bulk + 4) + " 件" : "") +
      "。带上最多 " + height + " 层。" + (n < 7 && draft.game !== "base" ? "四层需要运量加成 7 级。" : "");
  }
  layers.onchange = () => {
    setBeltLayers(draft, layers.value === "" ? undefined : Number(layers.value));
    syncArms();
    refresh();
  };
  capacity.onchange = () => {
    setInserterLevel(draft, capacity.value === "" ? undefined : Number(capacity.value));
    syncArms();
    refresh();
  };
  $("all-inserters").onclick = () => {
    delete draft.inserters;
    syncArms();
    refresh();
  };
  const fuel = $("furnace-fuel");
  $("fuel-setting").hidden = !settings.furnace_fuels;
  for (const [item, joules] of Object.entries(settings.furnace_fuels ?? {})) {
    fuel.add(new Option(label(item) + " · " + joules / 1e6 + " MJ", item));
  }
  fuel.onchange = () => {
    if (fuel.value === settings.furnace_fuel) delete draft.furnace_fuel;
    else draft.furnace_fuel = fuel.value;
    gridStats();
    refresh();
  };
  function syncModules() {
    $("grade-beacons").disabled = draft.beacons === false;
    $("fill-machine-slots").disabled = draft.machine_modules === false;
    $("fill-machine-slots").checked = draft.machine_modules !== false && draft.fill_machine_slots !== false;
    for (const role of Object.keys(moduleNames)) {
      const enabled = role === "beacon" ? draft.beacons !== false : draft.machine_modules !== false;
      for (const part of ["quality", "tier"]) $("module-" + role + "-" + part).disabled = !enabled;
    }
  }
  for (const [key, id] of Object.entries(switches)) {
    $(id).onchange = () => {
      const enabled = $(id).checked;
      if (key === "machine_modules") {
        setMachineModules(draft, enabled);
        list.replaceChildren();
      } else if (enabled) delete draft[key];
      else draft[key] = false;
      if (key === "fill_machine_slots") list.replaceChildren();
      syncModules();
      syncResearch();
      refresh();
    };
  }
  for (const [role, name] of Object.entries(moduleNames)) {
    const row = element("tr");
    const header = element(
      "th",
      "",
      role === "beacon" ? name + " ×" + settings.beacon_slots : name,
    );
    header.scope = "row";
    row.append(header);
    for (const key of ["tier", "quality"]) {
      const field = element("select");
      field.id = "module-" + role + "-" + key;
      const tier = key === "tier";
      field.setAttribute("aria-label", name + "插件" + (tier ? "等级" : "品质"));
      if (tier) {
        for (const n of tiers) field.add(new Option(n + " 级", n));
      } else fields.push(field);
      field.onchange = () => {
        writeModule(draft, settings, role, key, tier ? Number(field.value) : field.value);
        syncResearch();
        refresh();
      };
      const cell = element("td");
      cell.append(field);
      row.append(cell);
    }
    $("module-options").append(row);
  }
  for (const field of fields) {
    for (const grade of settings.grades) field.add(new Option(label(grade), grade));
  }
  function gridStats(surface = draft.surface) {
    $("power-fields").hidden = surface === "space-platform";
    if ($("power-fields").hidden) {
      $("power-hint").textContent = "平台地板配电";
      $("grid-stats").textContent = "平台自动建造，地板配电。发电设备需另备。";
      return;
    }
    const power = { ...settings.power, ...draft.power };
    $("power-hint").textContent = label(power.quality) + label(power.pole) +
      (fuel.value ? " · " + label(fuel.value) : "");
    const pole = settings.poles[power.pole][power.quality];
    const width = pole.supply * 2;
    $("grid-stats").textContent =
      "供电 " + width + " × " + width + " 格 · 线长 " + pole.reach + " 格";
  }
  function filterRows() {
    const key = filter.value.trim().toLowerCase();
    let shown = 0;
    for (const row of list.children) {
      row.hidden =
        !row.dataset.recipe.includes(key) && !row.textContent.toLowerCase().includes(key);
      if (!row.hidden) shown++;
    }
    $("filter-empty").hidden = !list.children.length || shown > 0;
  }
  const empty = element("p", "", "没有匹配的配方或设备。");
  empty.id = "filter-empty";
  empty.hidden = true;
  list.after(empty);
  filter.oninput = filterRows;

  function message(value, error = false) {
    notice.textContent = value;
    notice.classList.toggle("problem", error);
    notice.hidden = !value;
  }
  function cancel() {
    clearTimeout(timer);
    calculation?.abort();
    calculation = null;
  }
  async function compute() {
    const controller = new AbortController();
    calculation = controller;
    const config = structuredClone(draft);
    try {
      const plan = await engine.equipment(config, controller.signal);
      if (calculation !== controller || !dialog.open) return;
      if (draft.surface === "auto") gridStats(plan.surface);
      const actual = JSON.stringify(config) === initial && layout();
      const choices = new Map((actual || []).map((op) => [op.recipe, op]));
      const open = new Set(
        Array.from(list.querySelectorAll("details[open]"), (el) => el.dataset.recipe),
      );
      const previous = document.activeElement;
      const focus = previous.closest?.(".recipe-setting") && previous.getAttribute("aria-label");
      list.replaceChildren();
      for (const row of plan.options) {
        if (actual) row.chosen = choices.get(row.recipe);
        const box = recipeControl(draft, row, label, refresh);
        if (open.has(row.recipe)) box.open = true;
        list.append(box);
      }
      filterRows();
      if (focus) {
        const target = [...list.querySelectorAll("[aria-label]")].find(
          (el) => el.getAttribute("aria-label") === focus,
        );
        target?.focus({ preventScroll: true });
      }
      message(plan.layout_limitations.join(" · "), true);
      $("recipe-hint").textContent = plan.options.length + " 种配方";
      status.textContent =
        (actual ? "图中配置" : "规划预估") +
        " · " +
        worlds[plan.surface] +
        " · " +
        plan.options.filter((r) => r.chosen).length +
        " 道工序";
      save.disabled = false;
    } catch (error) {
      if (controller.signal.aborted || calculation !== controller) return;
      status.textContent = "工艺规划失败";
      $("recipe-hint").textContent = "无法规划";
      message(error.message, true);
      // A production target may be incomplete. Allow other settings to be saved.
      save.disabled = false;
      if (!list.children.length && bindingKeys.some((k) => draft[k])) {
        const clear = button("清除配方设备限制", null, "清除配方设备限制");
        clear.onclick = () => {
          for (const key of bindingKeys) delete draft[key];
          refresh();
        };
        notice.append(clear);
      }
    }
  }
  function refresh(delay = 180) {
    cancel();
    save.disabled = true;
    for (const [id, hint] of Object.entries(equipmentHints(draft, settings, label))) {
      $(id + "-hint").textContent = hint;
      $(id + "-hint").title = hint;
    }
    $("recipe-hint").textContent = "计算中…";
    if (draft.inserters?.length === 0) {
      $("recipe-hint").textContent = "待选择机械臂";
      status.textContent = "至少允许一种机械臂";
      return;
    }
    const badLevel = $("research-levels").querySelector("input:invalid");
    const missing = list.querySelector(".invalid-domain");
    if (badLevel || missing) {
      $("recipe-hint").textContent = "配置未完成";
      status.textContent = "配置未完成";
      message(
        badLevel
          ? "科技等级必须为范围内的整数。"
          : label(missing.dataset.recipe) + " 至少需要一种设备和一种插件配置。",
        true,
      );
      return;
    }
    message("");
    status.textContent = "正在计算工艺…";
    timer = setTimeout(compute, delay);
  }
  for (const key of production) {
    const field = $("grade-" + key);
    field.onchange = () => {
      assign(
        draft,
        "quality",
        key,
        field.value === (Object.hasOwn(inheritedGrades, key) ? "" : settings.quality[key]) ? undefined : field.value,
      );
      syncResearch();
      refresh();
    };
  }
  for (const [key, id] of Object.entries(poleFields)) {
    $(id).onchange = () => {
      const value = $(id).value;
      assign(draft, "power", key, value === settings.power[key] ? undefined : value);
      gridStats();
    };
  }
  const techName = (name) => (name === "asteroid" ? "星岩处理" : label(name));
  function syncResearch() {
    const levels = researchLevels(draft, settings);
    for (const input of $("research-levels").querySelectorAll("input")) {
      if (!input.validity.badInput) input.value = levels[input.name] ?? 0;
    }
    hint();
  }
  function hint() {
    const text = Object.entries(researchLevels(draft, settings))
      .filter(([, value]) => value > 0)
      .map(([key, value]) => techName(key) + " " + value)
      .join(" · ");
    $("research-hint").title = text;
    $("research-hint").textContent = text || "均为 0 级";
  }
  function fill() {
    for (const [key, id] of Object.entries(switches)) $(id).checked = draft[key] !== false;
    syncArms();
    fuel.value = draft.furnace_fuel ?? settings.furnace_fuel ?? "";
    syncModules();
    const levels = $("research-levels");
    levels.replaceChildren();
    for (const [key, maximum] of Object.entries(settings.research)) {
      const row = element("label", "", techName(key));
      const value = element("input");
      value.type = "number";
      value.min = "0";
      value.max = String(maximum);
      value.required = true;
      value.name = key;
      value.oninput = () => {
        if (value.validity.valid) assign(draft, "levels", key, value.valueAsNumber);
        hint();
        refresh(360);
      };
      row.append(value);
      levels.append(row);
    }
    syncResearch();
    for (const key of production)
      $("grade-" + key).value =
        draft.quality?.[key] ?? (Object.hasOwn(inheritedGrades, key) ? "" : settings.quality[key]);
    for (const role of Object.keys(moduleNames)) {
      const entry = readModule(draft, settings, role);
      $("module-" + role + "-tier").value = entry.tier;
      $("module-" + role + "-quality").value = entry.quality;
    }
    for (const [key, id] of Object.entries(poleFields))
      $(id).value = draft.power?.[key] ?? settings.power[key];
    gridStats();
    list.replaceChildren();
    filter.value = "";
    empty.hidden = true;
    refresh(0);
  }
  $("open-equipment").onclick = () => {
    draft = structuredClone(read());
    for (const group of $("equipment-body").children) if (group.tagName === "DETAILS") group.open = false;
    initial = JSON.stringify(draft);
    fill();
    showDialog("equipment");
    $("equipment-body").scrollTop = 0;
  };
  $("reset-equipment").onclick = () => {
    for (const key of [
      ...bindingKeys,
      ...Object.keys(switches),
      "quality",
      "modules",
      "power",
      "levels",
      "inserters",
      "inserter_capacity_level",
      "belt_stack_size",
      "furnace_fuel",
    ])
      delete draft[key];
    fill();
  };
  save.onclick = () => {
    try {
      apply(draft);
      dialog.close();
    } catch (error) {
      message(error.message, true);
    }
  };
  dialog.addEventListener("close", cancel);
}
