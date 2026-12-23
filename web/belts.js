import { $ } from "./controls.js";

const tiers = {
  basic: ["黄带", 15],
  fast: ["红带", 30],
  express: ["蓝带", 45],
  turbo: ["绿带", 60],
};
const keys = Object.keys(tiers);
const roles = ["input", "output"];
export function inputStackLabel(ports, item) {
  const limits = (ports ?? [])
    .filter((p) => p.role === "input" && p.item === item)
    .sort((a, b) => a.y - b.y)
    .map((p) => p.stack_limit);
  if (!limits.length || !limits.every((v) => Number.isInteger(v) && v >= 1 && v <= 4)) return "";
  if (limits.every((n) => n === limits[0])) return "上限 " + limits[0] + " 层";
  return "各口上限 " + limits.join("、") + " 层";
}

const object = (value) => value !== null && typeof value === "object" && !Array.isArray(value);

export function beltError({ belts }) {
  if (belts === undefined) return;
  if (!object(belts)) return "belts 应为 JSON 对象。";
  const unknown = Object.keys(belts).find((k) => !["allowed", ...roles].includes(k));
  if (unknown !== undefined) return "未知传送带设置 belts." + unknown + "。";
  const allowed = Object.hasOwn(belts, "allowed") ? belts.allowed : keys;
  if (!Array.isArray(allowed) || !allowed.length || allowed.some((k) => !keys.includes(k)))
    return "belts.allowed 应包含至少一种有效的传送带等级。";
  if (new Set(allowed).size !== allowed.length) return "belts.allowed 中的传送带等级重复。";
  for (const role of roles) {
    const side = belts[role];
    if (side === undefined) continue;
    const path = "belts." + role;
    if (!object(side)) return path + " 应为 JSON 对象。";
    const extra = Object.keys(side).find((k) => !["tier", "stacked"].includes(k));
    if (extra !== undefined) return "未知传送带设置 " + path + "." + extra + "。";
    if ("tier" in side && !allowed.includes(side.tier))
      return path + ".tier 必须属于允许使用的传送带等级。";
    if ("stacked" in side && typeof side.stacked !== "boolean")
      return path + ".stacked 应为布尔值。";
  }
}

export function beltLayers(config) {
  if (config.game === "base") return 1;
  return config.belt_stack_size ?? ((config.inserter_capacity_level ?? 7) < 7 ? 3 : 4);
}

export function beltSettings(config) {
  const { belts, inserters } = config;
  const allowed = keys.filter((k) => !belts?.allowed || belts.allowed.includes(k));
  const fastest = allowed.at(-1);
  const limit = beltLayers(config);
  const stackable = limit > 1;
  const stackArm = stackable && (!inserters || inserters.includes("stack-inserter"));
  const side = (role) => {
    const tier = belts?.[role]?.tier ?? fastest;
    const stacked = stackable && (role === "input" || stackArm) && belts?.[role]?.stacked !== false;
    const [name, speed] = tiers[tier];
    return { tier, name, stacked, layers: stacked ? limit : 1, capacity: speed * (stacked ? limit : 1) };
  };
  return { allowed, fastest, stackArm, input: side("input"), output: side("output") };
}

export function setBeltTiers(config, selected) {
  const allowed = keys.filter((tier) => selected.includes(tier));
  if (!allowed.length) throw new Error("至少允许一种传送带。");
  const belts = (config.belts ??= {});
  if (allowed.length === keys.length) delete belts.allowed;
  else belts.allowed = allowed;
  for (const role of roles) {
    const side = belts[role];
    if (!side || !side.tier || allowed.includes(side.tier)) continue;
    delete side.tier;
    if (!Object.keys(side).length) delete belts[role];
  }
  if (!Object.keys(belts).length) delete config.belts;
}

export function beltLabel(side) {
  return side.name + (side.stacked ? " · 最多" + "零一两三四"[side.layers ?? 4] + "层" : " · 单层");
}

export function renderBelts(config) {
  const settings = beltSettings(config);
  const { allowed, fastest, input, output, stackArm } = settings;
  $("belt-summary").textContent = input.name + "进 · " + output.name + "出";
  for (const tier of keys) {
    const field = $("allow-" + tier);
    field.checked = allowed.includes(tier);
    field.disabled = field.checked && allowed.length === 1;
  }
  for (const role of roles) {
    const select = $("belt-" + role);
    select.replaceChildren(
      new Option("自动 · " + tiers[fastest][0], ""),
      ...allowed.map((k) => new Option(tiers[k][0] + " · " + tiers[k][1] + "/秒", k)),
    );
    select.value = config.belts?.[role]?.tier ?? "";
    const check = $("stack-" + role);
    check.checked = settings[role].stacked;
    check.disabled = beltLayers(config) === 1 || (role === "output" && !stackArm);
    $("speed-" + role).textContent = "每条最多 " + settings[role].capacity + " 件/秒";
  }
  $("belt-note").textContent = config.game === "base" ? "本体使用单层传送带。"
    : beltLayers(config) === 1 ? "尚未解锁堆叠。可在“设备与电网 → 机械臂”中调整。"
    : stackArm
    ? "堆叠上限为 " + beltLayers(config) + " 层，受物品堆叠数和实际供料限制。"
    : "出料按单层计算。需要堆叠出料时，请在“设备与电网”中启用堆叠机械臂。";
}

export function setupBelts(read, changed) {
  function update(change) {
    const draft = read();
    change(draft);
    renderBelts(draft);
    changed();
  }
  for (const tier of keys) {
    $("allow-" + tier).onchange = () =>
      update((draft) => setBeltTiers(draft, keys.filter((k) => $("allow-" + k).checked)));
  }
  $("all-belts").onclick = () => update((draft) => setBeltTiers(draft, keys));
  for (const role of roles) {
    const select = $("belt-" + role);
    const check = $("stack-" + role);
    select.onchange = check.onchange = (event) => {
      update((draft) => {
        const belts = (draft.belts ??= {});
        const side = (belts[role] ??= {});
        if (event.target === select) {
          if (select.value) side.tier = select.value;
          else delete side.tier;
        } else {
          side.stacked = check.checked;
        }
        if (!Object.keys(side).length) delete belts[role];
        if (!Object.keys(belts).length) delete draft.belts;
      });
    };
  }
}
