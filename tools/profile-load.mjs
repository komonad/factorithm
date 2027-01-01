// Convert a native measurement to entity-indexed observations for the preview.
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { inflateSync } from "node:zlib";

const rounded = (n) => Math.round(n * 1e5) / 1e5;
const center = (x, y) => x + "," + y;

export function profile(layout, report) {
  const digest = createHash("sha256").update(layout.blueprint).digest("hex");
  const c = report.cases.find((v) => v.blueprint_sha256 === digest);
  if (!c?.transport?.samples || !report.seconds) throw new Error("需要同一蓝图的 --transport-load 测量记录");
  const marks = layout.layout.entities;
  const blueprint = JSON.parse(inflateSync(Buffer.from(layout.blueprint.slice(1), "base64"))).blueprint;
  const at = new Map(), origins = new Map();
  for (const [i, e] of blueprint.entities.entries()) {
    const marker = marks[i];
    if (marker?.[5] !== e.name) continue;
    const x = e.position.x - marker[0], y = e.position.y - marker[1];
    const key = center(x, y);
    const vote = origins.get(key) || { x, y, count: 0 };
    vote.count++;
    origins.set(key, vote);
  }
  const origin = [...origins.values()].sort((a, b) => b.count - a.count)[0];
  if (!origin) throw new Error("无法配准观测坐标");
  marks.forEach(([x, y], i) => at.set(center(x + origin.x, y + origin.y), i));
  function index({ x, y }, name) {
    const id = at.get(center(x, y));
    if (id == null || (name && marks[id][5] !== name)) throw new Error(`测点没有对应设备 (${x}, ${y})`);
    return id;
  }
  const sec = report.seconds, ticks = sec * 60, samples = c.transport.samples;
  const units = {};
  for (const m of c.machines) {
    const id = index(m.position, m.name);
    units[id] = {
      type: "factory", task: marks[id][6] || m.name, beacons: m.beacons, speed: m.speed,
      busy: rounded(m.busy_fraction ?? (m.states?.working || 0) / ticks),
      load: m.utilization == null ? null : rounded(m.utilization),
      crafts: m.crafts, rate: rounded(m.crafts / sec), states: m.states, completed: m.completions,
    };
  }
  for (const v of c.device_observations?.devices || []) {
    if (v.name !== "rocket-silo" || !v.ticks) continue;
    const states = v.states;
    const flight = ((states.launching_rocket || 0) + (states.preparing_rocket_for_launch || 0)) / v.ticks;
    units[index(v.position, v.name)] = { type: "launch", task: v.name, states, busy: rounded(flight),
      load: rounded(flight), crafts: v.launches, rate: rounded(v.launches / sec) };
  }
  for (const h of c.hands) {
    if (h.moving_ticks == null) throw new Error("缺少机械臂运动记录");
    units[index(h.position, h.name)] = {
      type: "arm", task: h.name, from: h.source_name, to: h.destination_name, items: h.items,
      rate: rounded(h.moved / sec), transfers: h.transfers, moved: h.moved, peak: h.peak,
      load: rounded(h.moving_ticks / ticks), held: rounded(h.occupied_ticks / ticks),
      waiting: rounded(h.held_still_ticks / ticks), states: h.states,
    };
  }
  for (const v of c.recovery?.shared_inventories || []) {
    const [x, y] = v.center;
    units[index({ x, y }, v.name)] = {type:"stock", task:v.name, samples:v.samples, items:v.items,
      mean:rounded(v.mean_kg), peak:rounded(v.peak_kg)};
  }
  for (const v of c.transport.lanes) {
    const id = index(v);
    const u = units[id] ||= {type:"belt", task:marks[id][5], lanes:[]};
    if (u.type !== "belt") throw new Error("车道测点与设备重叠");
    const rate = v.items * 60 / samples;
    const capacity = 60 * v.speed / .25;
    u.lanes[v.index-1] = {
      rate:rounded(rate), load:rounded(rate / (4 * capacity)), slots:rounded(v.stacks*60/samples/capacity),
      waiting:rounded(v.stationary/samples), present:rounded(v.present/samples), items:v.materials, stopped:v.stopped,
    };
  }
  for (const u of Object.values(units)) {
    if (!u.lanes) continue;
    // Serial tunnel segments and splitter outputs describe the same flow as
    // the inlet. Aggregate only the inlet section when comparing equipment.
    const lanes = u.lanes.slice(0, u.task.endsWith("splitter") ? 4 : 2).filter(Boolean);
    if (!lanes.length) throw new Error("缺少入口截面");
    for (const field of ["rate","load","slots","waiting"]) {
      u[field] = rounded(lanes.reduce((a,l) => a + l[field], 0) / (field === "rate" ? 1 : lanes.length));
    }
  }
  return { seconds:sec, warmup:report.warmup, samples, sha256:digest, origin:[origin.x, origin.y], units };
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  const [, , src, output] = process.argv;
  const read = (name) => JSON.parse(readFileSync(join(src, name), "utf8"));
  const data = profile(read("layout.json"), read("measurement.json"));
  writeFileSync(output || join(src, "profile.json"), JSON.stringify(data) + "\n");
  console.log(`${Object.keys(data.units).length} 个设备 · ${data.samples} 组车道采样 · ${data.seconds} 秒`);
}
