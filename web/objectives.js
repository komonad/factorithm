import { $, button, element, showDialog } from "./controls.js";

const labels = {
  recycler_sorting: "机内分料覆盖率",
  ups: "UPS 估算代价", ups_entities: "生产设备、机械臂和分流器合计", belt_hand_contacts: "机械臂接触传送带的端点数",
  compact: "占地与物流合计", logistics_tiles: "物流用量", cohesion_cost: "内聚排布代价",
  edge_recess_tiles: "生产区边缘缺口", detached_site_tiles: "离群设备占地", row_mismatch_tiles: "重复排局部失配",
  remote_tiles: "远离生产设备的面积", remote_depth: "设备外围累计距离", largest_remote_area: "设备外围最大空矩形",
  process_span: "工序总间距", mean_process_gap: "工序平均间距", max_process_gap: "工序最大间距", pattern_loss: "排布失配面积",
  equipment_gaps: "设备间空隙", largest_equipment_gap: "设备间最大空矩形", irregular_tiles: "未成组设备占地",
  beacon_run_score: "塔排平方分",
  machine_run_score: "机器排平方分", arm_run_score: "机械臂排平方分",
  repeat_score: "跨工序平移匹配度", mirror_score: "整体镜像匹配度",
  row_score: "成排总分", alignment: "设备成排分", pattern_score: "排布规律度", arm_symmetry: "抓手镜像占比",
  layout_complexity: "布局复杂度", belt_changes: "传送带变化点",
  double_beacon_span: "背靠背塔排重叠",
  area: "占地面积", interface_width: "接口宽度", depth: "进深", occupancy: "地面利用率",
  machine_occupancy: "生产建筑占地率",
  non_routing_occupancy: "非管带占地率", manhattan_hull: "整厂曼哈顿凸包",
  aspect_ratio: "长宽比", empty_tiles: "空地", largest_void: "最大空矩形", open_area: "4×4 开放空地", receiver_gap_tiles: "接收设备排间隙", open_area_2: "2×2 开放空地", open_area_3: "3×3 开放空地",
  inlet_open_area: "入口空地", used: "实体占地", cost: "造价", inputs: "输入消耗", input_belts: "输入带数",
  wiring: "总走线长度", belts: "传送带长度", pipes: "管线长度", turns: "总转弯数",
  belt_turns: "传送带转弯", pipe_turns: "管道转弯", underground: "地下带对数",
  belt_backtrack: "传送带折返总长", longest_belt_backtrack: "单段最大折返",
  short_belts: "短地下带", short_pipes: "短地下管道", surface_belts: "地面带数",
  underground_ends: "地下带端点", splitters: "分流器", belt_entities: "传送带实体", pipe_entities: "管道实体",
  arms: "机械臂", direct: "直插机械臂", unpaired_arms: "未配对机械臂", unpaired_output_arms: "未配对出料臂",
  machines: "生产机器", entities: "总实体数", beacons: "插件塔", shared_rows: "跨排共享塔",
  production_gap: "生产设备间最大留空", beacon_disorder_area: "塔阵失配面积", beacon_order: "塔阵规则度", beacon_disorder: "不规则塔位与错位对",
  beacon_joins: "相邻塔连接", beacon_stagger: "错位塔", beacon_irregularity: "塔阵不规则度",
  parallel_columns: "平行列", poles: "电杆", pole_axes: "电杆轴线", diagonal_wires: "斜向电线",
  roboports: "机器人指令平台", logistics_missing: "物流未覆盖", construction_missing: "建造未覆盖",
  heat_pipes: "热管", heat_sources: "热源",
};
const aliases = {
  width: "depth", height: "interface_width", used_fraction: "occupancy", across_rows: "shared_rows",
  cost_index: "cost", input_index: "inputs", routing_tiles: "wiring", belt_tiles: "belts",
  pipe_tiles: "pipes", underground_pairs: "underground",
};
const maximize = new Set(["occupancy", "machine_occupancy", "non_routing_occupancy", "shared_rows", "direct", "beacon_order", "beacon_joins", "beacon_run_score",
  "machine_run_score", "arm_run_score", "row_score", "alignment", "pattern_score", "repeat_score", "mirror_score", "arm_symmetry", "recycler_sorting"]);
const metric = (key) => Object.hasOwn(aliases, key) ? aliases[key] : key;

export function readOrder(order = []) {
  if (!Array.isArray(order)) throw new Error("优化顺序 optimize 应为指标数组。");
  const seen = new Set();
  return order.map((spec) => {
    const entries = typeof spec === "string" ? [[spec, 0]]
      : spec && typeof spec === "object" && !Array.isArray(spec) ? Object.entries(spec) : [];
    if (entries.length !== 1) throw new Error("每项需填写一个指标和可选的相对容差。");
    const [[key, tolerance]] = entries;
    if (key === "tick_us") throw new Error("tick_us 需要在本地游戏中计时。");
    if (!Object.hasOwn(labels, metric(key))) throw new Error("不支持的优化指标 " + key);
    if (seen.has(key)) throw new Error("优化指标重复 " + key);
    if (!Number.isFinite(tolerance) || tolerance < 0 || tolerance > 1)
      throw new Error("优化指标 " + key + " 的相对容差应在 0 到 1 之间。");
    seen.add(key);
    const percent = String(Number((100 * tolerance).toPrecision(15)));
    return { key, percent, tolerance, initial: percent };
  });
}

export function writeOrder(rows) {
  return rows.map(({ key, percent, initial, tolerance }) => {
    const n = Number(percent);
    if (String(percent).trim() === "" || !Number.isFinite(n) || n < 0 || n > 100)
      throw new Error("允许偏差应在 0% 到 100% 之间。");
    const value = initial === percent ? tolerance : Number((n / 100).toPrecision(15));
    return value === 0 ? key : { [key]: value };
  });
}

export function orderSummary(order) {
  return readOrder(order).map(({ key, percent }) =>
    labels[metric(key)] + (percent === "0" ? "" : " " + percent + "%")).join(" › ");
}

export function editOrder(draft, apply) {
  const preference = $("order-preference");
  preference.replaceChildren(...[...$("objective").options]
    .filter((opt) => opt.value !== "custom").map((opt) => new Option(opt.label, opt.value)));
  preference.value = draft.objective;
  const rows = readOrder(draft.optimize);
  if (!rows.length) rows.push({ key: Object.hasOwn(labels, draft.objective) ? draft.objective : "area", percent: "0" });
  const list = $("order-list");
  const visible = Object.keys(labels).filter((key) => key !== "largest_void");
  const remaining = () => visible.filter((key) => !rows.some((r) => metric(r.key) === key));
  function render(focus) {
    const available = remaining();
    $("order-add").disabled = !available.length;
    $("order-clear").disabled = !rows.length;
    list.replaceChildren();
    if (!rows.length) list.append(element("p", "", "使用搜索偏好的默认排序。"));
    rows.forEach((row, i) => {
      const card = element("div", "order-row");
      const title = "优先级 " + (i + 1);
      const select = element("select");
      select.setAttribute("aria-label", title + " 指标");
      for (const key of Object.keys(labels)) {
        const current = key === metric(row.key);
        if (!current && !visible.includes(key)) continue;
        const option = new Option(labels[key] + (maximize.has(key) ? " ↑" : " ↓"), current ? row.key : key);
        option.disabled = !current && !available.includes(key);
        select.add(option);
      }
      select.value = row.key;
      select.onchange = () => {
        row.key = select.value;
        render(i);
      };
      const input = element("input");
      Object.assign(input, { type: "number", inputMode: "decimal", required: true,
        min: "0", max: "100", step: "any", value: row.percent });
      input.setAttribute("aria-label", title + " 允许偏差百分比");
      input.oninput = () => { row.percent = input.value; };
      const tolerance = element("label", "order-tolerance", "偏差");
      tolerance.append(input, "%");
      const controls = element("div", "order-buttons");
      for (const [step, text, symbol] of [[-1, "上移", "↑"], [1, "下移", "↓"], [0, "移除", "×"]]) {
        const action = button(text + title, "", symbol);
        action.disabled = i + step < 0 || i + step >= rows.length;
        action.onclick = () => {
          rows.splice(i, 1);
          if (step) rows.splice(i + step, 0, row);
          render(Math.min(i + step, rows.length - 1));
        };
        controls.append(action);
      }
      card.append(element("strong", "", String(i + 1)), select, tolerance, controls);
      list.append(card);
    });
    if (focus != null) (list.children[focus]?.querySelector("select") || $("order-add")).focus();
  }
  $("order-add").onclick = () => {
    rows.push({ key: remaining()[0], percent: "0" });
    render(rows.length - 1);
  };
  $("order-clear").onclick = () => {
    rows.length = 0;
    render(-1);
  };
  $("order-form").onsubmit = (event) => {
    event.preventDefault();
    apply(preference.value, writeOrder(rows));
    $("order-dialog").close();
  };
  render();
  showDialog("order-dialog");
}
