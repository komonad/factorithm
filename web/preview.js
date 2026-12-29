import { equipmentLabel, pigment, shortName } from "./materials.js";
import {
  buildTracks,
  drawTracks,
  drawJunction,
  drawSockets,
  socketInset,
  drawWires,
  tunnelPath,
  tunnelVisible,
  drawTunnel,
} from "./tracks.js";

const directions = [
  [0, -1],
  [1, 0],
  [0, 1],
  [-1, 0],
];
const fullPlan = {
  hull: false,
  grid: false,
  beltLinks: false,
  pipeLinks: false,
  wires: false,
  layer: "all",
  trace: "",
};
const clamp = (v, lo, hi) => Math.max(lo, Math.min(hi, v));
const families = {
  assembly: ["生产机器", "#7ccbb4"],
  recycling: ["回收机", "#d0aa48"],
  smelting: ["冶炼", "#e8ab70"],
  refining: ["化工", "#b8a2dc"],
  beacon: ["插件塔", "#849ab8"],
  arm: ["机械臂", "#f4ae82", "#913809"],
  longArm: ["加长机械臂", "#ff998a", "#923326"],
  belt: ["传送带", "#a5bbd1"],
  pipe: ["管道", "#238bb8"],
  power: ["电力", "#a5b4c1"],
  heat: ["供热", "#d95b26"],
  tower: ["供热塔", "#e67432"],
  control: ["控制电路", "#b96695"],
};

function family([, , , , , name, recipe]) {
  if (name === "heat-pipe") return "heat";
  if (name === "heating-tower") return "tower";
  if (name === "beacon") return "beacon";
  if (name === "ee-infinity-loader" || name === "ee-infinity-pipe") return "port";
  if (name.endsWith("inserter")) return "arm";
  if (name.includes("belt") || name.endsWith("splitter")) return "belt";
  if (name.includes("pipe") || name.includes("valve") || name === "storage-tank" || name === "pump")
    return "pipe";
  if (
    name === "substation" ||
    name.includes("electric-pole") ||
    name.includes("accumulator") ||
    name === "lightning-rod"
  )
    return "power";
  if (name.includes("combinator")) return "control";
  if (
    recipe ||
    name.endsWith("mining-drill") ||
    name === "recycler" ||
    name.includes("assembling-machine") ||
    name.endsWith("furnace")
  )
    return "machine";
  return "other";
}

const layer = {
  all: () => true,
  machines: ({ family: f }) => ["machine", "beacon", "arm", "control"].includes(f),
  belts: ({ family: f, mark }) => ["arm", "belt"].includes(f) || mark[5] === "ee-infinity-loader",
  pipes: ({ family: f, mark }) => f === "pipe" || mark[5] === "ee-infinity-pipe",
  power: ({ family: f }) => f === "power",
  beacons: ({ family: f }) => f === "beacon",
  heat: ({ family: f, mark }) => f === "heat" || f === "tower" || mark[5] === "burner-inserter",
};

// Fill and outline match the printable diagrams in tools/paper/figures.rs.
const palette = {
  recycling: ["#f4e5ab", "#886622"],
  smelting: ["#f8c795", "#965329"],
  refining: ["#d1c3eb", "#705a97"],
  assembly: ["#bee8d7", "#007667"],
  beacon: ["#d6e0ed", "#7188a4"],
  arm: families.arm.slice(1),
  longArm: families.longArm.slice(1),
  port: ["#173147", "#173147"],
  tower: ["#ffa567", "#a23c13"],
  control: ["#d1c3eb", "#614296"],
  power: ["#f1f3f6", "#8898a6"],
  splitter: ["#a7bfd9", "#244d78"],
  other: ["#c0cfdf", "#7d92a9"],
};

const qualityColors = {
  normal: "#67778a",
  uncommon: "#208345",
  rare: "#2066ca",
  epic: "#8d36c0",
  legendary: "#be7000",
};

export function upgradeInfo(mark, label) {
  const quality = mark[9] || "normal";
  const modules = mark[11] || [];
  return {
    quality,
    grade: label(quality),
    modules: modules.map(([id, quality, count]) => {
      const name = equipmentLabel(id, label);
      return { name, compact: name.replace(/插件\s*/u, ""), quality, grade: label(quality), count };
    }),
  };
}

function plateGroup(kind, name) {
  if (name === "long-handed-inserter") return "longArm";
  if (name === "recycler") return "recycling";
  if (name === "foundry" || name.endsWith("furnace")) return "smelting";
  if (name === "chemical-plant" || name === "oil-refinery") return "refining";
  return kind === "machine" ? "assembly" : kind;
}

// The center lies on a grid intersection. A mirrored chute is on the right.
export function recyclerDrop(mark) {
  const [x, y, w, h, direction = 0] = mark;
  const [dx, dy] = directions[direction / 4];
  const side = mark[12] ? -0.5 : 0.5;
  return [Math.floor(x + dx * (w + 1) / 2 + dy * side), Math.floor(y + dy * (h + 1) / 2 - dx * side)];
}

export function scene(result, label) {
  const {
    width,
    height,
    entities,
    links = [],
    wires = [],
    fluid_ports = [],
    fluid_boxes = [],
    bidirectional_ports,
    heat_ports = [],
    hull_rows = [],
  } = result.layout;
  const lookup = new Map();
  const ports = (result.ports || []).map((p) => ({
    ...p,
    label: p.item ? label(p.item) : p.role === "output" ? "成品" : "原料",
  }));
  const processes = new Map((result.processes || []).map((r) => [r.recipe, r]));
  const materials = new Map();
  const units = entities.map((mark, index) => {
    const drain = result.layout.drains?.[index];
    const [x, y, w, h, , name, recipe, , , , items] = mark;
    const kind = family(mark);
    const group = plateGroup(kind, name);
    const color = name.endsWith("splitter") ? "splitter" : name === "roboport" ? "power" : group;
    const [fill, edge] = palette[color] || palette.other;
    const port =
      kind === "port"
        ? ports.find((p) => Math.abs(p.x - x) < 0.51 && Math.abs(p.y - y) < 0.51)
        : null;
    const process = processes.get(recipe);
    const imported = result.recipe_materials?.[recipe];
    const consumes = drain ? [drain[0]] : process ? Object.keys(process.inputs) : imported?.inputs || [];
    const fallback = port
      ? [port.item]
      : process
        ? Object.keys(process.outputs)
        : imported?.outputs || [];
    const flow = drain ? [] : (items?.length ? items : fallback).filter(Boolean);
    const primary = group === "recycling" ? recipe || name : flow[0];
    const unit = {
      mark,
      family: kind,
      group,
      name: label(name),
      recipe: drain ? "切配方销液" : recipe && label(recipe),
      drain,
      port,
      flow,
      consumes,
      primary,
      fill,
      edge,
      title: drain ? label(drain[0]) + " · 销液" : label(primary || recipe || name),
      code: drain ? "销液" : shortName(primary || recipe || name, label(primary || recipe || name)),
      upgrades: upgradeInfo(mark, label),
    };
    const landing = result.layout.belt_drops?.[index];
    if (landing) {
      unit.landing = landing;
      unit.lane = landing[2] === 1 ? "左道" : "右道";
    }
    if (name === "recycler") unit.drop = recyclerDrop(mark);
    if (landing && name.endsWith("mining-drill")) unit.drop = landing.slice(0, 2);
    for (const key of new Set([...flow, ...consumes])) {
      if (!materials.has(key)) materials.set(key, label(key));
    }
    for (let u = x - w / 2; u < x + w / 2; u++)
      for (let v = y - h / 2; v < y + h / 2; v++) lookup.set(v * width + u, unit);
    return unit;
  });
  const get = (x, y) =>
    x < 0 || y < 0 || x >= width || y >= height
      ? null
      : lookup.get(Math.floor(y) * width + Math.floor(x));
  for (const unit of units) {
    if (!unit.landing) continue;
    const [u, v, side] = unit.landing;
    const belt = get(u, v);
    if (belt?.family !== "belt") continue;
    const [dx, dy] = directions[belt.mark[4] / 4];
    const offset = side === 1 ? 0.23 : -0.23;
    unit.lanePoint = [u + 0.5 + dy * offset, v + 0.5 - dx * offset];
  }
  const groups = [];
  const machines = units
    .filter((e) => e.family === "machine" && e.primary)
    .sort((a, b) => a.mark[1] - b.mark[1] || a.mark[0] - b.mark[0]);
  for (const e of machines) {
    const [x, y, w, h] = e.mark;
    const prev = groups.at(-1);
    if (
      prev &&
      prev.y === y &&
      prev.item === e.primary &&
      prev.h === h &&
      x - w / 2 - prev.right <= w * 2
    ) {
      prev.contiguous &&= prev.right === x - w / 2;
      prev.right = x + w / 2;
      prev.count++;
      prev.members.push(e);
    } else
      groups.push({
        item: e.primary,
        left: x - w / 2,
        right: x + w / 2,
        y,
        h,
        count: 1,
        unit: e,
        contiguous: true,
        members: [e],
      });
  }
  for (const p of groups) {
    if (!p.contiguous || p.count < 3) continue;
    for (const e of p.members) e.cluster = true;
  }
  const plan = {
    width,
    height,
    units,
    ejectors: units.filter((e) => e.drop),
    hull: hull_rows,
    ports,
    groups,
    links: links.map((link) => tunnelPath(link, get)).filter(Boolean),
    wires,
    get,
    materials,
    fluid_ports,
    fluid_boxes,
    bidirectional_ports,
    heat_ports,
  };
  plan.grid = electricGrid(plan, result.layout.power);
  Object.assign(plan, buildTracks(plan));
  for (const { e, host, u, direct } of plan.sockets) {
    if (!u) continue;
    const inset = socketInset(direct);
    host.labelInset = Math.max(host.labelInset || 0, inset);
    if (direct) e.labelInset = inset;
  }
  return plan;
}

function line(g, x1, y1, x2, y2, color, width = 1) {
  g.beginPath();
  g.moveTo(x1, y1);
  g.lineTo(x2, y2);
  g.strokeStyle = color;
  g.lineWidth = width;
  g.stroke();
}

function rect(g, x, y, w, h, fill, radius = 0) {
  g.fillStyle = fill;
  if (radius) {
    g.beginPath();
    g.roundRect(x, y, w, h, radius);
    g.fill();
  } else g.fillRect(x, y, w, h);
}

function arrow(g, x, y, dx, dy, color, width) {
  g.beginPath();
  g.moveTo(x - dx * 0.68 - dy, y - dy * 0.68 + dx);
  g.lineTo(x + dx * 0.68, y + dy * 0.68);
  g.lineTo(x - dx * 0.68 + dy, y - dy * 0.68 - dx);
  g.strokeStyle = color;
  g.lineWidth = width;
  g.stroke();
}

function text(g, label, x, y, size, color, max) {
  g.fillStyle = color;
  g.font = "600 " + size + 'px "Segoe UI","Microsoft YaHei",sans-serif';
  if (g.measureText(label).width > max) {
    while (label.length && g.measureText(label + "…").width > max) label = label.slice(0, -1);
    label += "…";
  }
  g.fillText(label, x, y);
}

function compactLabel(item, full, characters) {
  const name = full.replace(/（.[瓶箱]）$/u, "");
  return name.length <= characters ? name : shortName(item, full);
}

const classTags = { beacon: "塔", power: "电", control: "控", tower: "热", other: "" };

function lettering(g, label, x, y, px, z, available, ink) {
  if (!label || px < 11 || available < 11) return;
  g.font = "600 " + px + 'px "Segoe UI","Microsoft YaHei",sans-serif';
  const measured = g.measureText(label).width;
  if (measured > available) {
    px = Math.floor((px * available) / measured);
    if (px < 11) return;
    g.font = "600 " + px + 'px "Segoe UI","Microsoft YaHei",sans-serif';
  }
  g.save();
  g.translate(x, y);
  g.scale(1 / z, 1 / z);
  g.fillStyle = ink;
  g.fillText(label, 0, 0);
  g.restore();
}

function qualityDot(g, quality, x, y, z) {
  g.beginPath();
  g.arc(x, y, 3.5 / z, 0, 2 * Math.PI);
  g.fillStyle = qualityColors[quality] || qualityColors.normal;
  g.fill();
  g.lineWidth = 0.8 / z;
  g.strokeStyle = "#fffc";
  g.stroke();
}

function equipmentLabels(g, e, z, ink) {
  const [x, y, w, h] = e.mark;
  const { quality, grade, modules } = e.upgrades;
  const width = (w - 2 * (e.labelInset || 0)) * z - 10;
  const rows = modules.length + 1;
  if (h * z < rows * 16 + 32) return false;
  const top = y - (rows * 8 + 2) / z;
  const marked = (quality, captions, cy) => {
    g.font = '600 11px "Segoe UI","Microsoft YaHei",sans-serif';
    const line = captions.find((value) => g.measureText(value).width <= width - 12);
    if (!line) return;
    const left = x - (g.measureText(line).width + 4) / (2 * z);
    qualityDot(g, quality, left, cy, z);
    lettering(g, line, x + 6 / z, cy, 11, z, width - 12, ink);
  };
  const name = e.family === "machine" && e.title !== e.name ? grade + " · " + e.name : grade;
  marked(quality, [name, grade], top);
  const title =
    e.family === "machine" ? compactLabel(e.primary, e.title, Math.floor(width / 16)) : e.name;
  lettering(g, title, x, top + 19 / z, 16, z, width, ink);
  modules.forEach((m, i) => {
    const count = " ×" + m.count;
    marked(
      m.quality,
      [m.grade + " · " + m.name + count, m.name + count, m.compact + count],
      top + (38 + 16 * i) / z,
    );
  });
  return true;
}

function pump(g, e, z, selected, overview) {
  // Layout dimensions already include rotation. Keep the caption upright.
  const [x, y, w, h, d] = e.mark;
  const [u, v] = directions[d / 4];
  const edge = selected ? "#173f9e" : "#215f92";
  const body = [x - w / 2 + 0.09 * w, y - h / 2 + 0.09 * h, w * 0.82, h * 0.82];
  rect(g, ...body, selected ? "#aecaff" : overview ? "#469bd1" : "#c6e6fa");
  g.strokeStyle = edge;
  g.lineWidth = clamp(1.25 / z, 0.022, 0.13);
  g.strokeRect(...body);
  if (overview) return;
  const detail = z >= 48;
  const shift = detail ? 0.54 : 0;
  const head = detail ? 0.14 : 0.23;
  const px = x + shift * u, py = y + shift * v;
  const pen = clamp(1.6 / z, 0.048, 0.14);
  line(g, px - u * head * 1.4, py - v * head * 1.4, px + u * head * 0.6, py + v * head * 0.6, edge, pen);
  arrow(g, px, py, u * head, v * head, edge, pen);
  const { quality, grade } = e.upgrades;
  if (detail) {
    const cx = x - u * 0.19, cy = y - v * 0.19;
    const width = (w === 1 ? 0.76 : 1.04) * z;
    const font = clamp(Math.floor(z * 0.24), 11, 15);
    lettering(g, e.name, cx, cy - 0.15, font, z, width, "#163654");
    qualityDot(g, quality, cx - 14 / z, cy + 0.15, z);
    lettering(g, grade, cx + 6 / z, cy + 0.15, 11, z, width - 12, "#163654");
  } else if (z >= 22) {
    qualityDot(g, quality, x - u * 0.53, y - v * 0.53, z);
  }
}

function device(g, e, z, selected, overview, colors) {
  const [x, y, w, h, d, name] = e.mark;
  if (name === "pump") return pump(g, e, z, selected, overview);
  if (overview) {
    if (
      (e.family === "belt" && !name.endsWith("splitter")) ||
      (e.family === "pipe" && w === 1 && h === 1) ||
      e.family === "heat"
    )
      return;
    const pad = Math.min(0.065, 0.25 / z);
    const box = [x - w / 2 + pad, y - h / 2 + pad, w - 2 * pad, h - 2 * pad];
    g.fillStyle = selected ? "#a8c3ff" : e.fill;
    g.fillRect(...box);
    g.strokeStyle = e.edge;
    g.lineWidth = Math.min(0.15, Math.max(0.045, 0.65 / z));
    g.strokeRect(...box);
    return;
  }
  if (e.family === "pipe" || e.family === "heat" || e.family === "belt") {
    drawJunction(g, e, selected, z, colors);
    return;
  }
  if (e.family === "port") {
    rect(g, x - 0.5, y - 0.5, 1, 1, selected ? "#194dd2" : e.fill);
    if (z >= 6) arrow(g, x, y, 0.24, 0, "#fff", 0.13);
    return;
  }
  const machine = e.family === "machine";
  const px = Math.min(w, h) * z;
  const stroke = clamp((machine ? 1.16 : 0.95) / z, 0.023, 0.21);
  const inset = stroke / 2 + clamp(0.52 / z, 0.015, 0.11);
  const box = [x - w / 2 + inset, y - h / 2 + inset, w - 2 * inset, h - 2 * inset];
  rect(g, ...box, selected ? "#a8c3ff" : e.fill);
  g.strokeStyle = selected ? "#254fc2" : e.edge;
  g.lineWidth = stroke;
  g.strokeRect(...box);
  if (e.family === "arm") {
    const [dx, dy] = directions[d / 4];
    const ink = selected ? "#204ab0" : "#6e300f";
    const width = clamp(1.45 / z, 0.063, 0.14);
    line(g, x + 0.28 * dx, y + 0.28 * dy, x - 0.24 * dx, y - 0.24 * dy, ink, width);
    arrow(g, x - 0.14 * dx, y - 0.14 * dy, -dx * 0.23, -dy * 0.23, ink, width);
    if (px >= 44) qualityDot(g, e.upgrades.quality, x - 0.31, y - 0.31, z);
    return;
  }
  if (machine && e.cluster && px < 43) return;
  const ink = selected ? "#11368c" : machine ? "#15243a" : "#40536c";
  if ((machine || e.family === "beacon") && px >= 82 && equipmentLabels(g, e, z, ink)) return;
  const code = machine ? e.code : classTags[e.family];
  const full = machine ? e.title : e.name;
  if (machine || px >= 34) {
    const wide = px >= 80 && machine && e.title !== e.name;
    const available = (w - 2 * (e.labelInset || 0)) * z - (px < 43 ? 4 : 6);
    const font = clamp(Math.floor(px * 0.36), 11, wide ? 17 : 14);
    const capacity = Math.floor(available / font);
    let caption = code;
    if (px >= 58 && full.length <= capacity) caption = full;
    else if (px >= 58 && machine) caption = compactLabel(e.primary, full, capacity);
    lettering(g, caption, x, y - (wide ? 9 / z : 0), font, z, available, ink);
    if (wide) lettering(g, e.name, x, y + 12 / z, 12, z, available, "#324057");
  }
}

function showDrops(g, plan, z, active, hot) {
  for (const e of plan.ejectors) {
    if (e !== hot && (z < 2.6 || !active(e))) continue;
    const [dx, dy] = directions[e.mark[4] / 4];
    const x = e.drop[0] + 0.5, y = e.drop[1] + 0.5;
    const ink = e === hot ? "#154ad5" : "#82430d";
    const width = clamp(1.8 / z, 0.082, 0.29);
    const head = clamp(3.7 / z, 0.19, 0.38);
    const lead = z >= 7 || e === hot ? 0.22 : 0.4;
    for (const [color, weight] of [["#fff9e9", width * 1.95], [ink, width]]) {
      line(g, x - dx * 0.96, y - dy * 0.96, x - dx * lead, y - dy * lead, color, weight);
      arrow(g, x - dx * lead, y - dy * lead, dx * head, dy * head, color, weight);
    }
    if (e.lanePoint && (z >= 15 || e === hot)) {
      g.beginPath();
      g.arc(...e.lanePoint, 0.14, 0, 2 * Math.PI);
      g.fillStyle = e.landing[2] === 1 ? "#1464c2" : "#a54509";
      g.fill();
      g.lineWidth = 0.045;
      g.strokeStyle = "#ffffff";
      g.stroke();
    } else if (z >= 10 || e === hot) {
      g.lineWidth = clamp(1.3 / z, 0.04, 0.14);
      g.strokeStyle = ink;
      g.strokeRect(x - 0.43, y - 0.43, 0.86, 0.86);
    }
  }
}

function groupedLabels(g, plan, z, options, active) {
  if (options.layer !== "machines" && options.layer !== "all") return;
  for (const p of plan.groups) {
    const e = p.unit;
    if (!e.cluster || !active(e) || p.h * z >= 43 || p.h * z < 12) continue;
    const x = (p.left + p.right) / 2;
    const ink = options.trace ? "#123e95" : "#283648";
    const code = e.code + " ×" + p.count;
    const font = p.h * z >= 18 ? 13 : 11;
    const w = Math.min((p.right - p.left) * z - 4, font * (e.code.length + 2.4) + 8);
    rect(
      g,
      x - w / 2 / z,
      p.y - (font + 3) / 2 / z,
      w / z,
      (font + 3) / z,
      options.trace ? "#a8c3ff" : e.fill,
    );
    lettering(g, code, x, p.y, font, z, w, ink);
  }
}

function guides(g, frame, plan, grid) {
  const { width, height, x, y, z } = frame;
  rect(g, 0, 0, width, height, "#ffffff");
  const w = plan.width * z,
    h = plan.height * z;
  if (grid) {
    const step = z * (z < 5 ? 10 : z < 18 ? 5 : 1);
    for (let i = Math.floor(-x / step); x + i * step < width; i++) {
      const u = Math.round(x + i * step) + 0.5;
      line(g, u, 0, u, height, i % 5 ? "#dde4ef60" : "#d7deea96");
    }
    for (let i = Math.floor(-y / step); y + i * step < height; i++) {
      const v = Math.round(y + i * step) + 0.5;
      line(g, 0, v, width, v, i % 5 ? "#dde4ef60" : "#d7deea96");
    }
  }
  g.strokeStyle = "#8fa5b1";
  g.lineWidth = 1;
  g.strokeRect(x, y, w, h);
}

function annotatePorts(g, frame, plan, options) {
  const { width, height, x, y, z } = frame;
  const boxes = [];
  if (frame.margin < 76) return boxes;
  const trace = options.trace;
  for (const inlet of [true, false]) {
    const items = plan.ports
      .filter((p) => (p.role === "input") === inlet && (!trace || trace === p.item))
      .sort((a, b) => a.y - b.y);
    const groups = [];
    for (const item of items) {
      const last = groups.at(-1);
      if (last && last.item === item.item && last.end + 1 === item.y) {
        last.end = item.y;
        last.count++;
      } else groups.push({ ...item, end: item.y, count: 1 });
    }
    if (!groups.length || groups.length * 30 > height - 120) continue;
    const edge = inlet ? x : x + plan.width * z;
    const sign = inlet ? -1 : 1;
    const margin = Math.min(frame.margin, (inlet ? edge : width - edge) - 4);
    if (margin < 76 || edge < 0 || edge > width) continue;
    let prev = 43;
    const entries = groups.map((p) => ({ p, base: y + ((p.y + p.end) * z) / 2 }));
    for (const [i, { p, base }] of entries.entries()) {
      if (base < 0 || base > height) continue;
      const mid = clamp(base, prev + 36, height - 68 - (groups.length - 1 - i) * 36);
      prev = mid;
      const c = trace ? "#2252e7" : pigment(p.item);
      const side = edge + 27 * sign;
      const count = p.count > 1 ? " ×" + p.count : "";
      const title =
        compactLabel(p.item, p.label, Math.floor((margin - 41) / 12) - count.length) + count;
      line(g, edge, base, edge + 6 * sign, base, c, 1.5);
      line(g, edge + 6 * sign, base, edge + 18 * sign, mid, c, 1.5);
      line(g, edge + 18 * sign, mid, side, mid, c, 1.5);
      arrow(g, inlet ? edge - 4 : side, mid === base || !inlet ? mid : base, 3.7, 0, c, 1.6);
      g.textAlign = inlet ? "right" : "left";
      text(g, title, side + 6 * sign, mid, 12, trace ? "#244ed0" : "#40516b", margin - 41);
      g.textAlign = "center";
      const e = plan.get(p.x, p.y);
      if (e) boxes.push({ e, cx: side + (sign * (margin - 30)) / 2, cy: mid, w: margin - 26 });
    }
  }
  return boxes;
}

export function useThumbnail(mode, pixelsPerTile, tracing = false) {
  return mode === "thumbnail" || (mode === "auto" && !tracing && pixelsPerTile < 4.8);
}

function viewBox(width, height, plan, zoom = 1, pan = [0, 0], exporting = false) {
  const margin = width < 620 || !plan.ports.length ? 30 : clamp(width * 0.109, 108, 135);
  const padding = exporting ? 16 : width < 620 ? 14 : 26;
  const availableHeight = height - (exporting ? 32 : 150);
  const scale = Math.min(
    (width - padding * 2) / plan.width,
    Math.max(exporting ? 1 : 54, availableHeight) / plan.height,
  );
  const z = Math.max(0.03, scale) * zoom;
  return {
    width,
    height,
    z,
    margin,
    x: (width - plan.width * z) / 2 + pan[0],
    y: (height - plan.height * z) / 2 + pan[1] + (exporting ? 0 : 5),
  };
}

// Rows use half-open intervals. Shared edges cancel, including at steps
// where one row is strictly contained inside the next.
export function hullEdges(rows) {
  const edges = [];
  let previous;
  for (const [y, l, r] of rows) {
    edges.push([l, y, l, y + 1], [r, y, r, y + 1]);
    if (previous) {
      const [p, a, b] = previous;
      if (y !== p + 1 || l >= b || a >= r) {
        edges.push([a, p + 1, b, p + 1], [l, y, r, y]);
      } else {
        if (a !== l) edges.push([a, y, l, y]);
        if (b !== r) edges.push([b, y, r, y]);
      }
    } else edges.push([l, y, r, y]);
    previous = [y, l, r];
  }
  if (previous) {
    const [p, a, b] = previous;
    edges.push([a, p + 1, b, p + 1]);
  }
  return edges;
}

function electricGrid(plan, power) {
  if (!power?.sources?.length) return null;
  const poles = [];
  const loads = power.loads.map((i) => plan.units[i]);
  for (const u of loads) u.suppliers = [];
  for (const [i, radius, reach] of power.sources) {
    const p = plan.units[i];
    const [x, y] = p.mark;
    const served = new Set();
    // A single occupied tile in the square connects the entire receiver.
    for (let j = y - radius; j < y + radius; j++) {
      for (let k = x - radius; k < x + radius; k++) {
        const unit = plan.get(k, j);
        if (unit?.suppliers) served.add(unit);
      }
    }
    p.supply = { radius, reach, served: [...served], links: [] };
    poles.push(p);
    for (const u of served) u.suppliers.push(p);
  }
  for (const p of poles) {
    p.supply.exclusive = p.supply.served.filter((u) => u.suppliers.length === 1).length;
  }
  const links = [];
  for (const [x, y, u, v, kind] of plan.wires) {
    if (kind !== 5) continue;
    const a = plan.get(x, y);
    const b = plan.get(u, v);
    if (!a?.supply || !b?.supply) continue;
    const link = { a, b, diagonal: x !== u && y !== v, length: Math.hypot(x - u, y - v) };
    a.supply.links.push(link);
    b.supply.links.push(link);
    links.push(link);
  }
  const seen = new Set();
  let components = 0;
  for (const pole of poles) {
    if (seen.has(pole)) continue;
    components++;
    const visit = [pole];
    while (visit.length) {
      const p = visit.pop();
      if (seen.has(p)) continue;
      seen.add(p);
      for (const { a, b } of p.supply.links) visit.push(a === p ? b : a);
    }
  }
  const close = [];
  const sorted = [...poles].sort((a, b) => a.mark[0] - b.mark[0]);
  for (const [i, a] of sorted.entries()) {
    const [x, y] = a.mark;
    for (let j = i + 1; j < sorted.length && sorted[j].mark[0] <= x + 2; j++) {
      const b = sorted[j];
      const distance = Math.hypot(x - b.mark[0], y - b.mark[1]);
      if (distance <= 2) close.push({ a, b, distance });
    }
  }
  close.sort((a, b) => a.distance - b.distance);
  return { poles, loads, links, components, close };
}

export function electricInfo(e) {
  if (e.supply) {
    const { radius, reach, served, exclusive, links } = e.supply;
    return [
      '供电 ' + 2 * radius + ' × ' + 2 * radius + ' 格 · 跨距 ' + reach + ' 格',
      '覆盖 ' + served.length + ' 台 · 独立供电 ' + exclusive + ' 台 · 铜线 ' + links.length + ' 段',
    ];
  }
  return e.suppliers ? ['由 ' + e.suppliers.length + ' 处供电'] : [];
}

function drawSupply(g, plan, z, hot) {
  const { poles, links, loads, close } = plan.grid;
  const selected = hot?.supply ? [hot] : hot?.suppliers;
  const active = selected?.length ? new Set(selected) : null;
  const point = (p) => p.mark.slice(0, 2);
  g.save();
  g.beginPath();
  g.rect(0, 0, plan.width, plan.height);
  g.clip();
  for (const p of poles) {
    const [x, y] = p.mark;
    const r = p.supply.radius;
    const show = active?.has(p);
    g.fillStyle = show ? "#129f9b36" : active ? "#3192a005" : "#139f9b21";
    g.strokeStyle = show ? "#007b73" : active ? "#639ca315" : "#38868965";
    g.lineWidth = (show ? 2 : 0.85) / z;
    g.fillRect(x - r, y - r, 2 * r, 2 * r);
    g.strokeRect(x - r, y - r, 2 * r, 2 * r);
  }
  for (const u of loads) {
    const [x, y, w, h] = u.mark;
    const served = u.suppliers.length;
    if (served && !u.suppliers.some((p) => active?.has(p))) continue;
    const ink = !served ? "#c5352a" : served === 1 ? "#1455bb" : "#0a978c";
    g.fillStyle = ink + "38";
    g.strokeStyle = ink;
    g.lineWidth = 1.5 / z;
    g.fillRect(x - w / 2, y - h / 2, w, h);
    g.strokeRect(x - w / 2, y - h / 2, w, h);
  }
  g.lineCap = "round";
  for (const { a, b } of links) {
    const show = active?.has(a) || active?.has(b);
    const width = show ? 3 : Math.max(1.4, Math.min(2.8, z * 0.19));
    g.globalAlpha = !active || show ? 1 : 0.32;
    g.beginPath();
    g.moveTo(...point(a));
    g.lineTo(...point(b));
    g.strokeStyle = "#ffffffd8";
    g.lineWidth = (width + 1.6) / z;
    g.stroke();
    g.strokeStyle = "#164e83";
    g.lineWidth = width / z;
    g.stroke();
  }
  for (const { a, b } of close) {
    if (active && !active.has(a) && !active.has(b)) continue;
    g.globalAlpha = 1;
    g.beginPath();
    g.arc((a.mark[0] + b.mark[0]) / 2, (a.mark[1] + b.mark[1]) / 2,
      Math.hypot(a.mark[0] - b.mark[0], a.mark[1] - b.mark[1]) / 2 + Math.max(5 / z, .53),
      0, Math.PI * 2);
    g.strokeStyle = "#cf4614";
    g.lineWidth = 2 / z;
    g.stroke();
  }
  for (const p of poles) {
    g.globalAlpha = !active || active.has(p) ? 1 : 0.5;
    g.beginPath();
    g.arc(...point(p), Math.max(2.6 / z, Math.min(0.38 * p.mark[2], 7 / z)), 0, Math.PI * 2);
    g.fillStyle = active?.has(p) ? "#00665c" : "#183b5b";
    g.fill();
    g.strokeStyle = "#fff";
    g.lineWidth = 1.35 / z;
    g.stroke();
  }
  g.restore();
}

function paint(g, frame, plan, options, hot, overview) {
  const { z, x, y, width, height } = frame;
  const trace = options.trace;
  const active = trace
    ? (e) => e.flow.includes(trace) || e.consumes.includes(trace)
    : layer[options.layer];
  g.save();
  g.textBaseline = "middle";
  g.textAlign = "center";
  guides(g, frame, plan, options.grid);
  g.save();
  g.translate(x, y);
  g.scale(z, z);
  g.lineJoin = "round";
  drawTracks(g, plan, z, options, active, overview);
  for (const e of plan.units) {
    const [a, b, w, h] = e.mark;
    if (
      x + (a + w / 2) * z < 0 ||
      x + (a - w / 2) * z > width ||
      y + (b + h / 2) * z < 0 ||
      y + (b - h / 2) * z > height
    )
      continue;
    const on = active(e);
    g.globalAlpha = on || e === hot ? 1 : 0.16;
    device(g, e, z, trace && on, overview, options.fluidColors);
  }
  g.globalAlpha = 1;
  if (options.beltLinks || options.pipeLinks) {
    for (const link of plan.links) {
      if (!tunnelVisible(link, options)) continue;
      if (trace && !(active(link.start) && active(link.end))) continue;
      drawTunnel(g, link, z, Boolean(trace), overview, options.fluidColors);
    }
  }
  if (!overview) {
    groupedLabels(g, plan, z, options, active);
    drawSockets(g, plan, z, options, active);
  }
  if (options.wires) drawWires(g, plan.wires, z);
  if (options.layer === "power" && plan.grid) drawSupply(g, plan, z, hot);
  else showDrops(g, plan, z, active, hot);
  if (options.hull) {
    g.save();
    g.lineCap = "round";
    g.beginPath();
    for (const [l, t, r, b] of hullEdges(plan.hull)) {
      g.moveTo(l, t);
      g.lineTo(r, b);
    }
    g.strokeStyle = "#fffffff0";
    g.lineWidth = 4 / z;
    g.stroke();
    g.strokeStyle = "#a32979";
    g.lineWidth = 2 / z;
    g.stroke();
    g.restore();
  }
  if (hot) {
    const [a, b, w, h] = hot.mark;
    g.strokeStyle = "#154ad5";
    g.lineWidth = 1.8 / z;
    g.strokeRect(a - w / 2, b - h / 2, w, h);
  }
  g.restore();
  frame.boxes = overview ? [] : annotatePorts(g, frame, plan, options);
  g.restore();
}

function description(e, label) {
  const [x, y, w, h, , name] = e.mark;
  const title = document.createElement("strong");
  title.textContent = e.recipe || e.name;
  const info = document.createElement("small");
  const grade = ({ quality, grade }) => {
    const tag = document.createElement("span");
    tag.className = "grade";
    tag.style.setProperty("--grade", qualityColors[quality] || qualityColors.normal);
    tag.textContent = grade;
    return tag;
  };
  const items = [];
  if (e.recipe) items.push(e.name);
  if (e.supply) items.push(...electricInfo(e));
  if (e.drop) items.push("出货格 (" + e.drop.join(", ") + ")");
  if (e.lane) items.push("沿带前进方向的" + e.lane);
  if (e.mark[12]) items.push("已翻转");
  if (e.port) items.push(e.port.role === "input" ? "输入" : "输出");
  if (e.port?.stack_limit) items.push("堆叠上限 " + e.port.stack_limit + " 层");
  if (!e.recipe && e.flow.length) items.push(e.flow.map(label).join("、"));
  items.push(w + " × " + h + " 格", "(" + x + ", " + y + ")");
  info.append(grade(e.upgrades), " · " + items.join(" · "));
  title.title = name;
  const lines = [title, info];
  for (const module of e.upgrades.modules) {
    const row = document.createElement("small");
    row.append(grade(module), " · " + module.name + " ×" + module.count);
    lines.push(row);
  }
  if (!e.flow.length) return lines;
  const tip = document.createElement("small");
  tip.className = "trace-hint";
  tip.textContent = e.flow.length > 1 ? "点击依次追踪物料" : "点击追踪" + label(e.flow[0]);
  return [...lines, tip];
}

function readPreference(key) {
  try {
    return localStorage.getItem("fbg.preview." + key);
  } catch {
    return null;
  }
}

function savePreference(key, value) {
  try {
    localStorage.setItem("fbg.preview." + key, String(value));
  } catch {
    // Offline documents and restricted browsing contexts may deny storage.
  }
}

// Shared scenes can use the same world-to-screen transform in several panes.
export function drawScene(context, frame, plan, options = {}, hot = null) {
  const view = { ...fullPlan, ...options };
  const overview = useThumbnail(view.mode || "auto", frame.z, Boolean(view.trace));
  paint(context, frame, plan, view, hot, overview);
}

export function drawExample(canvas, result, label) {
  const plan = scene(result, label);
  const frame = viewBox(canvas.width, canvas.height, plan, 1, [0, 0], true);
  const scale = (canvas.clientWidth || canvas.width) / canvas.width;
  paint(canvas.getContext("2d"), frame, plan, fullPlan, null, useThumbnail("auto", frame.z * scale));
}

export function makePreview(root, label) {
  const canvas = root.querySelector("canvas");
  const tooltip = root.querySelector("#tooltip");
  const legend = root.querySelector("#legend");
  const scaleLabel = root.querySelector("#scale");
  const mode = root.querySelector("#view-mode");
  const modeLabel = root.querySelector("#view-label");
  mode.value = readPreference("mode") || "auto";
  if (!mode.value) mode.value = "auto";
  mode.onchange = () => {
    cancelHint();
    paintNext();
    savePreference("mode", mode.value);
  };
  const context = canvas.getContext("2d");
  const options = { ...fullPlan };
  let plan,
    frame,
    zoom = 1,
    pan = [0, 0],
    hot = null,
    pending = false;
  const pointers = new Map();
  let selectRect = null, drag = null, rect = null;
  function tile(event) {
    const [x, y] = local(event);
    return [clamp(Math.floor((x - frame.x) / frame.z), 0, plan.width - 1),
      clamp(Math.floor((y - frame.y) / frame.z), 0, plan.height - 1)];
  }
  function updateRect(event) {
    const [x, y] = tile(event);
    rect = [Math.min(x, drag.x), Math.min(y, drag.y), Math.max(x, drag.x) + 1, Math.max(y, drag.y) + 1];
    paintNext();
  }

  function paintNext() {
    if (pending) return;
    pending = true;
    requestAnimationFrame(() => {
      pending = false;
      if (!plan) return;
      const { width, height } = canvas.getBoundingClientRect();
      if (width < 1 || height < 1) return;
      const ratio = Math.min(devicePixelRatio || 1, 3);
      const w = Math.round(width * ratio),
        h = Math.round(height * ratio);
      if (w !== canvas.width || h !== canvas.height) {
        canvas.width = w;
        canvas.height = h;
      }
      context.setTransform(ratio, 0, 0, ratio, 0, 0);
      frame = viewBox(width, height, plan, zoom, pan);
      const overview = useThumbnail(mode.value, frame.z, options.trace);
      paint(context, frame, plan, options, hot, overview);
      if (rect) {
        const [x,y,u,v] = rect;
        const box = [frame.x+x*frame.z, frame.y+y*frame.z, (u-x)*frame.z, (v-y)*frame.z];
        context.save();
        context.fillStyle = "#2768ff18";
        context.strokeStyle = "#2058eb";
        context.lineWidth = 2;
        context.fillRect(...box);
        context.strokeRect(...box);
        context.restore();
      }
      modeLabel.textContent =
        mode.value === "auto"
          ? overview
            ? "自动 · 缩略"
            : "自动 · 完整"
          : mode.selectedOptions[0].label;
      scaleLabel.textContent = Math.round(zoom * 100) + "%";
    });
  }

  function cancelHint() {
    canvas.style.cursor = "";
    if (!hot) return;
    tooltip.hidden = true;
    hot = null;
    paintNext();
  }

  function hit(x, y) {
    if (!frame || !plan) return null;
    const box = frame.boxes.find((b) => Math.abs(b.cx - x) <= b.w / 2 && Math.abs(b.cy - y) < 14);
    return box?.e || plan.get((x - frame.x) / frame.z, (y - frame.y) / frame.z);
  }

  function showHint(x, y) {
    const e = hit(x, y);
    canvas.style.cursor = e?.flow.length ? "pointer" : "";
    if (!e) return cancelHint();
    if (e !== hot) {
      hot = e;
      tooltip.replaceChildren(...description(hot, label));
      tooltip.hidden = false;
      paintNext();
    }
    const right = x + 15 + tooltip.offsetWidth < frame.width;
    const bottom = y + 14 + tooltip.offsetHeight < frame.height - 45;
    tooltip.style.left = Math.max(5, right ? x + 15 : x - 15 - tooltip.offsetWidth) + "px";
    tooltip.style.top = Math.max(5, bottom ? y + 14 : y - 14 - tooltip.offsetHeight) + "px";
  }

  function clipPan() {
    if (!plan) return;
    const { width, height } = canvas.getBoundingClientRect();
    const { z } = viewBox(width, height, plan, zoom);
    const maxX = (width + plan.width * z) / 2 - Math.min(60, plan.width * z);
    const maxY = (height + plan.height * z) / 2 - Math.min(60, plan.height * z);
    pan = [clamp(pan[0], -maxX, maxX), clamp(pan[1], -maxY, maxY)];
  }

  function resize(factor, at) {
    if (!frame) return;
    const next = clamp(zoom * factor, 0.35, Math.max(12, Math.min(96, (64 * zoom) / frame.z)));
    const pivot = at ? [at[0] - frame.width / 2, at[1] - frame.height / 2 - 5] : [0, 0];
    pan = pan.map((p, i) => pivot[i] + ((p - pivot[i]) * next) / zoom);
    zoom = next;
    clipPan();
    cancelHint();
    paintNext();
  }

  function fit() {
    zoom = 1;
    pan = [0, 0];
    cancelHint();
    paintNext();
  }

  const local = (event) => {
    const bounds = canvas.getBoundingClientRect();
    return [event.clientX - bounds.left, event.clientY - bounds.top];
  };
  const pinch = () => {
    const [[x, y], [u, v]] = [...pointers.values()].map((p) => p.at);
    return { center: [(x + u) / 2, (y + v) / 2], distance: Math.hypot(x - u, y - v) };
  };
  canvas.addEventListener(
    "wheel",
    (event) => {
      if (!plan) return;
      event.preventDefault();
      resize(
        Math.exp(-clamp(event.deltaY * (event.deltaMode ? 22 : 1), -150, 150) * 0.0019),
        local(event),
      );
    },
    { passive: false },
  );
  canvas.addEventListener("pointerdown", (event) => {
    if (event.button !== 0 || !plan) return;
    cancelHint();
    canvas.setPointerCapture(event.pointerId);
    if (selectRect && frame) {
      if (!drag) {
        const [x,y] = tile(event);
        drag = { id: event.pointerId, x, y };
        updateRect(event);
      }
      return;
    }
    const at = local(event);
    pointers.set(event.pointerId, { at, start: at, moved: false });
    canvas.classList.add("dragging");
  });
  canvas.addEventListener("pointermove", (event) => {
    if (selectRect) {
      if (drag?.id === event.pointerId) updateRect(event);
      return;
    }
    const now = local(event),
      pointer = pointers.get(event.pointerId);
    if (!pointer) {
      if (event.pointerType !== "touch") showHint(...now);
      return;
    }
    if (pointers.size > 1) {
      const old = pinch();
      pointer.at = now;
      const next = pinch();
      if (old.distance > 0) resize(next.distance / old.distance, old.center);
      for (const p of pointers.values()) p.moved = true;
      pan = pan.map((u, i) => u + next.center[i] - old.center[i]);
    } else {
      const moved = Math.hypot(now[0] - pointer.start[0], now[1] - pointer.start[1]);
      if (!pointer.moved && moved < 4) return;
      pan = pan.map((v, i) => v + now[i] - pointer.at[i]);
      pointer.at = now;
      pointer.moved = true;
    }
    clipPan();
    paintNext();
  });
  const release = (event) => {
    if (drag?.id === event.pointerId) {
      if (event.type === "pointerup") updateRect(event);
      else rect = null;
      drag = null;
      if (rect) selectRect(rect);
      paintNext();
      return;
    }
    const pointer = pointers.get(event.pointerId);
    if (pointer && !pointer.moved && event.type === "pointerup") {
      const point = local(event);
      const target = hit(...point);
      if (target?.flow.length) activate(target);
      else if (target) showHint(...point);
      else if (options.trace) trace("");
    }
    pointers.delete(event.pointerId);
    if (!pointers.size) canvas.classList.remove("dragging");
  };
  for (const type of ["pointerup", "pointercancel", "lostpointercapture"])
    canvas.addEventListener(type, release);
  canvas.addEventListener("pointerleave", (event) => {
    if (event.pointerType !== "touch") cancelHint();
  });
  canvas.addEventListener("dblclick", (event) => {
    if (!frame || hit(...local(event))?.flow.length) return;
    if (zoom <= 1 || useThumbnail("auto", frame.z)) resize(Math.max(2, 15 / frame.z), local(event));
    else fit();
  });
  canvas.addEventListener("keydown", (event) => {
    const arrowKeys = {
      ArrowLeft: [24, 0],
      ArrowRight: [-24, 0],
      ArrowUp: [0, 24],
      ArrowDown: [0, -24],
    };
    if (Object.hasOwn(arrowKeys, event.key)) {
      event.preventDefault();
      pan = pan.map((p, i) => p + arrowKeys[event.key][i]);
      clipPan();
      cancelHint();
      paintNext();
    } else if (event.key === "+" || event.key === "=") resize(1.25);
    else if (event.key === "-") resize(0.8);
    else if (event.key === "0") fit();
    else if (event.key === "Escape") cancelHint();
  });
  root.querySelector("#plus").onclick = () => resize(1.25);
  root.querySelector("#minus").onclick = () => resize(0.8);
  root.querySelector("#fit").onclick = fit;
  root.querySelector("#scale").onclick = fit;
  for (const key of ["beltLinks", "pipeLinks", "grid", "wires", "hull"]) {
    const toggle = root.querySelector("#" + key);
    const persist = key === "pipeLinks";
    if (persist) {
      options[key] = readPreference(key) === "true";
      toggle.setAttribute("aria-pressed", String(options[key]));
    }
    toggle.onclick = () => {
      options[key] = !options[key];
      toggle.setAttribute("aria-pressed", String(options[key]));
      paintNext();
      if (persist) savePreference(key, options[key]);
    };
  }

  const layers = root.querySelector("#layer");
  const track = root.querySelector("#material");
  const summary = root.querySelector("#tracking");
  const untie = root.querySelector("#untrack");

  function trace(key) {
    if (key && !plan?.materials.has(key)) return false;
    options.trace = key || "";
    track.value = options.trace;
    summary.hidden = !key;
    root.dataset.tracing = String(Boolean(key));
    if (key) {
      layers.value = "all";
      summary.querySelector("span").textContent = plan.materials.get(key);
    }
    selectLayer();
    root.dispatchEvent(new CustomEvent("trace", { detail: options.trace }));
    return true;
  }

  function activate(e) {
    if (!e?.flow.length) return;
    const i = e.flow.indexOf(options.trace);
    trace(e.flow[i + 1] || "");
  }

  track.onchange = () => trace(track.value);
  untie.onclick = () => trace("");
  document.addEventListener("keydown", (event) => {
    if (
      !event.defaultPrevented &&
      event.key === "Escape" &&
      options.trace &&
      !document.querySelector("dialog[open],:popover-open")
    ) {
      event.preventDefault();
      trace("");
    }
  });

  function selectLayer() {
    options.layer = layers.value;
    root.querySelector("#layer-text").textContent = layers.selectedOptions[0].label;
    legend.replaceChildren();
    if (!plan) return;
    const kinds = new Set(plan.units.filter(layer[options.layer]).map((e) => e.group));
    for (const [family, [title, color]] of Object.entries(families)) {
      if (!kinds.has(family)) continue;
      const key = document.createElement("span");
      key.style.setProperty("--swatch", color);
      key.textContent = title;
      legend.append(key);
    }
    cancelHint();
    paintNext();
  }
  layers.onchange = () => trace("");
  new ResizeObserver(() => {
    clipPan();
    cancelHint();
    paintNext();
  }).observe(canvas);

  return {
    trace,
    selectRect(callback) {
      cancelHint();
      selectRect = callback;
      rect = drag = null;
      root.classList.toggle("selecting", Boolean(callback));
      paintNext();
    },
    set(result, refresh = false) {
      plan = result && scene(result, label);
      hot = null;
      track.replaceChildren(new Option("全部物料", ""));
      if (plan) for (const [key, title] of plan.materials) track.add(new Option(title, key));
      frame = null;
      tooltip.hidden = true;
      canvas.hidden = !plan;
      root.querySelector("#empty").hidden = Boolean(plan);
      for (const el of root.querySelectorAll("button,select")) el.disabled = !plan;
      if (!plan) {
        context.clearRect(0, 0, canvas.width, canvas.height);
        scaleLabel.textContent = "100%";
        canvas.setAttribute("aria-label", "暂无蓝图");
      } else {
        canvas.setAttribute(
          "aria-label",
          "工厂平面图，含接口 " +
            plan.width +
            " × " +
            plan.height +
            " 格。完整图可查看物料和方向。方向键平移，加减号缩放，0 复位。",
        );
      }
      for (const option of layers.options) {
        option.hidden = option.value !== "all" && (!plan || !plan.units.some(layer[option.value]));
      }
      root.querySelector("#beltLinks").disabled = !plan?.links.some((link) => !link.fluid);
      root.querySelector("#pipeLinks").disabled = !plan?.links.some((link) => link.fluid);
      root.querySelector("#wires").disabled = !plan?.wires.length;
      root.querySelector("#hull").disabled = !plan?.hull.length;
      if (!refresh || layers.selectedOptions[0]?.hidden) layers.value = "all";
      if (!refresh || !plan) {
        fit();
        trace("");
      } else {
        clipPan();
        if (!trace(options.trace)) trace("");
      }
    },
    image() {
      if (!plan) return Promise.reject(new Error("没有可保存的蓝图"));
      const output = document.createElement("canvas");
      const side = Math.max(plan.width, plan.height);
      const scale = clamp(38 * side, 1568, 4064) / side;
      output.width = Math.round(plan.width * scale) + 32;
      output.height = Math.round(plan.height * scale) + 32;
      const page = viewBox(output.width, output.height, plan, 1, [0, 0], true);
      const overview = useThumbnail(mode.value, page.z);
      paint(output.getContext("2d"), page, plan, fullPlan, null, overview);
      return new Promise((resolve, reject) =>
        output.toBlob((b) => (b ? resolve(b) : reject(new Error("图片编码失败")))),
      );
    },
  };
}
