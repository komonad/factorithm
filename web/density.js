// Densities use the construction body, excluding measurement ports. Cargo
// and ground outputs remain separate even when they carry the same item.
export function densityRows(result, label) {
  const { planned_density: plan, measured_density: proof, metrics, measurement, evidence } = result;
  const area = metrics?.area;
  if (!(area > 0)) return [];
  const items = [];
  const append = (role, item, rate, actual, unit = " /分", name = label(item)) => {
    if (!Number.isFinite(rate)) return;
    items.push({ role, item, name, rate, actual, unit });
  };
  const collect = (values, actual) => {
    if (!values || values.body_area !== area) return;
    for (const [key, rate] of Object.entries(values.outputs_per_min_per_100_tiles ?? {}))
      append("地面", key, rate, actual);
    for (const [key, rate] of Object.entries(values.orbital_per_min_per_100_tiles ?? {}))
      append("轨道", key, rate, actual);
    append("研究", "research", values.research_per_min_per_100_tiles, actual, " 单位/分", "研究进度");
    append("电力", "electricity", values.net_mw_per_100_tiles, actual, " MW", "净外送电力");
  };
  collect(proof, true);
  if (!items.length && measurement?.window_s > 0) {
    for (const row of measurement.products ?? []) {
      const received = row.withdrawn ?? row.total;
      const role = row.channel === "orbit" ? "轨道" : "地面";
      append(role, row.product, received * 6000 / measurement.window_s / area, true);
    }
  }
  if (plan?.body_area === area) collect(plan, false);
  else {
    for (const [item, rate] of Object.entries(result.outputs_s ?? {}))
      append("地面", item, rate * 6000 / area, Boolean(evidence));
    for (const [item, rate] of Object.entries(result.orbital_exports_s ?? {}))
      append("轨道", item, rate * 6000 / area, false);
  }
  return items;
}

export function patternRows(metrics) {
  const roles = { sites: "生产设备", arms: "机械臂", beacons: "插件塔", pipes: "管道", belts: "传送带" };
  const rows = [];
  for (const [key, title] of [["repeat", "平移"], ["mirror", "镜像"]]) {
    const score = metrics[key + "_score"];
    if (score == null) continue;
    const pitch = metrics.repeat_pitch;
    const axis = metrics.mirror_axis;
    const where = key === "repeat"
      ? pitch && (pitch[0] ? "横向 " + pitch[0] : "纵向 " + pitch[1]) + " 格"
      : axis && (axis[0] === "x" ? "距左侧 " : "距上侧 ") + axis[1] + " 格";
    rows.push([title + "匹配度" + (where ? " · " + where : ""), score, "分"]);
    for (const [role, data] of Object.entries(metrics[key + "_layers"] ?? {})) {
      rows.push([roles[role] + title + " · " + data.matched + " / " + data.total, data.coverage, "%"]);
    }
  }
  return rows;
}
