import { $, button, displayRate, element, plannedMachines, quantity, showDialog, worlds } from "./controls.js";
import { facilityLines, facilitySummary } from "./facilities.js";
import { networkEditor } from "./network.js";

const defaults = {
  planner: "fixed",
  towers: 8,
  oil: "crude",
  utilization: 1,
  byproducts: false,
  expected: false,
  recycle_overflow: false,
  surplus_strategy: "auto",
};

export function plannerTitle(config) {
  const method = config.planner === "lp" ? "auto" : (config.planner ?? defaults.planner);
  return [...$("planner").options].find((o) => o.value === method)?.label || method;
}

function table(head, rows) {
  const block = element("div", "plan-table");
  const table = element("table");
  const header = table.createTHead().insertRow();
  for (const name of head) header.append(element("th", "", name));
  const body = table.createTBody();
  for (const row of rows) {
    const tr = body.insertRow();
    for (const value of row) tr.insertCell().textContent = value;
  }
  block.append(table);
  return block;
}

function updatePlannerFields() {
  $("utilization").disabled = $("planner").value === "fixed";
  const recover = $("recycle_overflow").checked;
  $("surplus_strategy").disabled = !recover;
  for (const key of ["byproducts", "expected"]) {
    const field = $(key);
    if (field.disabled === recover) continue;
    if (recover) field.defaultChecked = field.checked;
    field.checked = recover || field.defaultChecked;
    field.disabled = recover;
  }
}

function fillSingle(cfg, label) {
  const goods = Object.entries(cfg.per_min)
    .map(([k, n]) => label(k) + " × " + displayRate(quantity(n))).join("、");
  $("single-goals").textContent = [worlds[cfg.surface], goods && "每分钟 " + goods,
    ...facilitySummary(cfg, label)].filter(Boolean).join(" · ");
  for (const [k, d] of Object.entries(defaults)) {
    const value = cfg[k] ?? d;
    if (typeof d === "boolean") {
      $(k).disabled = false;
      $(k).checked = value;
    } else
      $(k).value =
        k === "utilization"
          ? Number((100 * value).toPrecision(12))
          : k === "planner" && value === "lp"
            ? "auto"
            : value;
  }
  $("towers").disabled = cfg.beacons === false;
  if ($("towers").disabled) $("towers").value = 0;
  updatePlannerFields();
}

function singleConfig(current) {
  const config = structuredClone(current);
  for (const [k, d] of Object.entries(defaults)) {
    const field = $(k);
    if (field.disabled) continue;
    const value =
      typeof d === "boolean"
        ? field.checked
        : typeof d === "number"
          ? field.valueAsNumber / (k === "utilization" ? 100 : 1)
          : field.value;
    if (!field.checkValidity() || value === "" || (k === "utilization" && value <= 0)) {
      const details = field.closest("details");
      if (details) details.open = true;
      field.focus();
      throw new Error("请检查" + field.closest("label").firstChild.textContent + "。");
    }
    if (value === d && !(k in current)) delete config[k];
    else config[k] = value;
  }
  return config;
}

export function recoveryLoads(recovery) {
  const groups = new Map();
  for (const stage of recovery?.manufacturing || []) {
    const { recipe, machine, product, to_mixed_belt, runs_s, capacity_s } = stage;
    const id = JSON.stringify([recipe, machine, to_mixed_belt]);
    const row = groups.get(id) || {
      recipe, machine, product, to_mixed_belt, machines: 0, runs_s: 0, capacity_s: 0,
    };
    row.machines++;
    row.runs_s += runs_s;
    row.capacity_s += capacity_s;
    groups.set(id, row);
  }
  return Array.from(groups.values(), (row) => ({
    ...row,
    fraction: row.capacity_s > 0 ? row.runs_s / row.capacity_s : 0,
  }));
}

function ratesText(entries, label) {
  return Object.entries(entries || {})
    .filter(([, v]) => v > 0)
    .map(([k, v]) => label(k) + " × " + displayRate(v * 60))
    .join("、");
}

export function recoveryLines(recovery, label) {
  const b = recovery?.balance;
  if (!b || !recovery.manufacturing?.length) return [];
  return [
    ["余料制造取料", b.fresh_s],
    ["就地回收返料", b.returned_s],
    ["送往专用回收机", b.local_input_s],
    ["送往混合回收带", b.mixed_input_s],
    ["预计供料缺口", b.short_s],
  ].flatMap(([title, values]) => {
    const rates = ratesText(values, label);
    return rates ? [title + " " + rates] : [];
  });
}

export function recoveryPanel(recovery, label) {
  const lines = recoveryLines(recovery, label);
  if (!lines.length) return;
  const details = element("details", "recovery-flows");
  details.append(element("summary", "", "预计余料流向 · 每分钟"));
  for (const line of lines) details.append(element("p", "plan-note", line));
  return details;
}

export function surplusLines({ summary, recovery, recycle_s = {}, fluid_void_s = {} }, label) {
  const surplus = Object.fromEntries(
    Object.entries(summary.surplus_s).filter(([k]) => !Object.hasOwn(recycle_s, k)),
  );
  const detailed = recovery?.manufacturing?.length && recovery.balance;
  const lines = [];
  for (const [title, values] of [
    ["每分钟送往回收机", detailed ? {} : recycle_s],
    ["每分钟切配方销毁", fluid_void_s],
    ["每分钟剩余", surplus],
  ]) {
    const rates = ratesText(values, label);
    if (rates) lines.push(title + " " + rates);
  }
  return lines;
}

function renderSingle(block, plan, label) {
  const { summary: s, solver, lower_bound } = plan;
  const counts = plan.recovery?.process_counts ?? solver.counts;
  const total = plannedMachines(plan);
  block.append(
    element("h3", "", "工艺计算 · " + worlds[plan.surface]),
    element(
      "p",
      "plan-note",
      `估计 ${total} 台设备 · ` +
        (s.beacons === false ? "禁用插件塔" : `每台 ${s.towers} 塔`) +
        (lower_bound ? " · 面积下界 " + lower_bound.area + " 格" : ""),
    ),
  );
  for (const line of facilityLines(s, label)) block.append(element("p", "plan-note", line));
  const shipments = Object.entries(s.orbital_exports_s || {}).map(([k, rate]) => [label(k), displayRate(rate * 60)]);
  if (shipments.length) block.append(table(["轨道货物", "计划每分钟交付"], shipments));
  for (const [recipe, inputs] of Object.entries(s.startup_blocked || {})) {
    const items = Object.entries(inputs).map(([k, v]) => label(k) + " × " + displayRate(v));
    block.append(element("p", "plan-note", label(recipe) + " · 每台设备启动还需 " + items.join("、")));
  }
  if (plan.layout_limitations.length)
    block.append(element("p", "plan-warning", plan.layout_limitations.join(" · ")));
  const rows = Object.entries(s.materials).map(([k, m]) => [
    label(k),
    displayRate(m.rate_s * 60),
    m.belt_capacity == null ? "—" : displayRate(m.belt_capacity),
    m.minimum_belts ?? "管道",
  ]);
  if (rows.length) block.append(table(["外部输入", "每分钟", "单带上限 / 秒", "最少传送带"], rows));
  const operations = Object.entries(s.operations).map(([key, op]) => [
    label(key),
    label(op.building),
    op.productivity_modules + " / " + op.speed_modules,
    displayRate(op.crafts_s),
    counts?.[key] ?? op.minimum_machines,
  ]);
  if (operations.length) block.append(table(["配方", "设备", "产能 / 速度插件", "合成 / 秒", "台数"], operations));
  for (const line of surplusLines(plan, label)) block.append(element("p", "plan-note", line));
  const recovery = plan.recovery;
  if (recovery?.unavailable) {
    block.append(element("p", "plan-warning", "首个回收方案未能排布 · " + recovery.unavailable));
  } else if (recovery) {
    const extra = recoveryLoads(recovery);
    block.append(element("h3", "", "余料处理预估"));
    block.append(element("p", "plan-note",
      `专用回收机 ${recovery.fixed_recyclers} 台 · 混合回收机 ${recovery.mixed_recyclers} 台。最终配置随布线结果调整。`));
    if (extra.length) {
      block.append(table(["先制造", "设备", "台数", "合成 / 秒", "回收去向"],
        extra.map((r) => [label(r.recipe), label(r.machine), r.machines, displayRate(r.runs_s),
          r.to_mixed_belt ? "混合回收带" : "就地回收返料"])));
      const flows = recoveryPanel(recovery, label);
      if (flows) block.append(flows);
    }
  }
}

function renderNetwork(block, report, label, onSite) {
  block.append(
    element("h3", "", "运输计划 · 每分钟发射 " + displayRate(report.launches_per_min) + " 次"),
  );
  if (report.shipments.length)
    block.append(
      table(
        ["路线", "货物", "每分钟", "发射 / 分"],
        report.shipments.map((s) => [
          worlds[s.origin] + " → " + worlds[s.destination],
          label(s.item),
          displayRate(s.per_min),
          s.per_launch ? displayRate(s.launches_per_min) : "空投",
        ]),
      ),
    );
  else block.append(element("p", "plan-note", "各地可独立满足目标，无需跨地表运输。"));
  for (const [site, record] of Object.entries(report.sites)) {
    const blockTitle = element("div", "network-title");
    blockTitle.append(element("strong", "", worlds[site]));
    if (record.result) {
      const open = button("查看" + worlds[site] + "蓝图", "", "查看蓝图");
      open.className = "plan-action";
      open.onclick = () => onSite(site, record);
      blockTitle.append(open);
    }
    block.append(blockTitle);
    const requirements = Object.entries(record.purchased_s).map(
      ([k, q]) => label(k) + " × " + displayRate(60 * q),
    );
    block.append(element("p", "plan-note", "每分钟外供 " + (requirements.join("、") || "无")));
    for (const [recipe, inputs] of Object.entries(report.startup_blocked?.[site] || {})) {
      const need = Object.entries(inputs)
        .map(([k, q]) => label(k) + " × " + displayRate(q))
        .join("、");
      block.append(element("p", "plan-warning", label(recipe) + " 首次启动需要 " + need));
    }
    const problem = record.layout_error || record.layout_limitations.join(" · ");
    if (problem) block.append(element("p", "plan-warning", problem));
  }
}

export function configurePlanner({ engine, data, label, pick, read, apply, openSite }) {
  const dialog = $("planning"),
    output = $("plan-output"),
    status = $("plan-status");
  let network = false,
    controller,
    lastNetwork;
  const settings = $("plan-fields"),
    compute = $("compute"),
    primary = $("apply-plan");
  function note(message = "") {
    $("plan-error").textContent = message;
    $("plan-error").hidden = !message;
    if (message) $("plan-error").scrollIntoView({ block: "nearest" });
  }
  function clear() {
    note();
    if (network) lastNetwork = null;
    status.textContent = "";
    output.replaceChildren();
    output.hidden = true;
  }
  const editor = networkEditor({ data, label, pick, changed: clear, error: note });
  function pending(task) {
    controller = task;
    settings.disabled =
      $("single-mode").disabled =
      $("network-mode").disabled =
      primary.disabled =
        !!task;
    compute.textContent = task ? "停止" : network ? "计算运输" : "计算工艺";
    primary.textContent = network ? "生成各地蓝图" : "应用设置";
    status.textContent = task ? (network ? "正在计算运输网络…" : "正在计算物料平衡…") : "";
    dialog.setAttribute("aria-busy", String(Boolean(task)));
  }
  function present(value) {
    output.replaceChildren();
    if (network) {
      lastNetwork = value;
      renderNetwork(output, value, label, (name, record) => {
        try {
          openSite(name, record);
          dialog.close();
        } catch (err) {
          note(err.message);
        }
      });
    } else renderSingle(output, value, label);
    output.hidden = false;
    status.textContent = "计算完成";
    $("plan-body").scrollTop = 0;
  }
  async function open(multi = false) {
    network = multi;
    $("single-settings").hidden = network;
    $("network-settings").hidden = !network;
    $("single-mode").setAttribute("aria-pressed", String(!network));
    $("network-mode").setAttribute("aria-pressed", String(network));
    output.hidden = true;
    note();
    pending(null);
    if (!dialog.open) fillSingle(read(), label);
    showDialog("planning");
    $("plan-body").scrollTop = 0;
    if (!network) return;
    if (lastNetwork) {
      present(lastNetwork);
      return;
    }
    if (!editor.value) {
      const task = new AbortController();
      pending(task);
      try {
        const preset = await engine.networkExample();
        if (task === controller) editor.load(preset);
      } catch (err) {
        if (task === controller) note(err.message);
      } finally {
        if (task === controller) pending(null);
      }
    }
  }
  function stop() {
    controller?.abort();
    pending(null);
  }
  async function solve(generate) {
    if (controller) {
      stop();
      return;
    }
    clear();
    const task = new AbortController();
    try {
      const config = network ? editor.value : singleConfig(read());
      if (!config) throw new Error("请先导入运输网络。");
      if (network && !editor.valid()) return;
      pending(task);
      const value = network
        ? await engine.network(config, generate, task.signal)
        : await engine.plan(config, task.signal);
      if (task !== controller) return;
      pending(null);
      present(value);
    } catch (err) {
      if (task.signal.aborted) return;
      pending(null);
      note(err.message);
    }
  }

  $("open-plan").onclick = () => open(false);
  $("single-mode").onclick = () => {
    if (network) open(false);
  };
  $("network-mode").onclick = () => {
    if (!network) open(true);
  };
  $("open-network").onclick = () => open(true);
  $("single-settings").oninput = clear;
  $("plan-body").addEventListener("focusin", (event) => {
    if (!output.hidden && settings.contains(event.target))
      event.target.scrollIntoView({ block: "nearest" });
  });
  $("planner").onchange = updatePlannerFields;
  $("recycle_overflow").onchange = updatePlannerFields;
  dialog.addEventListener("close", stop);
  compute.onclick = () => solve(false);
  primary.onclick = () => {
    if (network) return solve(true);
    try {
      apply(singleConfig(read()));
      dialog.close();
    } catch (err) {
      note(err.message);
    }
  };
  return {
    importNetwork(config) {
      editor.load(config);
      lastNetwork = null;
      open(true);
    },
  };
}
