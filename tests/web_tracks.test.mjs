import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { after, test } from "node:test";
import { searchStatus } from "../web/controls.js";
import { createSearch } from "../web/engine.js";
import { coverageBands, coverageWitness, portVector, recyclerDrop, scene, upgradeInfo, useThumbnail } from "../web/preview.js";
import {
  buildTracks,
  drawJunction,
  drawSockets,
  drawTracks,
  drawTunnel,
  pipeFace,
  tunnelPath,
  tunnelVisible,
} from "../web/tracks.js";

// Record the paths submitted for painting so a reversed chevron is observable
// even if the underlying belt still carries the correct direction.
class Path {
  lines = [];
  arcs = [];
  moveTo(x, y) {
    this.lines.push([[x, y]]);
  }
  lineTo(x, y) {
    this.lines.at(-1).push([x, y]);
  }
  arcTo(x, y, u, v, radius) {
    this.arcs.push({ corner: [x, y], end: [u, v], radius });
  }
  addPath(path) {
    this.lines.push(...path.lines);
    this.arcs.push(...path.arcs);
  }
}

const nativePath = globalThis.Path2D;
globalThis.Path2D = Path;
after(() => {
  if (nativePath) globalThis.Path2D = nativePath;
  else delete globalThis.Path2D;
});

const directions = [
  [0, -1],
  [1, 0],
  [0, 1],
  [-1, 0],
];
test("supply arrows follow loader headings and the inlet face of fluid fixtures", () => {
  for (const [i, edge] of ["south", "west", "north", "east"].entries()) {
    const p = { edge, role: "input" };
    const mark = [1, 1, 1, 1, i * 4, "ee-infinity-loader"];
    assert.deepEqual(portVector(p, mark), directions[i]);
    assert.deepEqual(portVector(p, [1, 1, 1, 1, 0, "ee-infinity-pipe"]), directions[i]);
  }
  assert.deepEqual(portVector({ role: "output" }, [0, 0, 1, 1, 0, "ee-infinity-pipe"]), [1, 0]);
});

const add = ([x, y], [u, v]) => [x + u, y + v];
const scale = ([x, y], n) => [x * n, y * n];
const dot = ([x, y], [u, v]) => x * u + y * v;
const near = (a, b) => assert.ok(Math.abs(a - b) < 1e-8, `${a} != ${b}`);

function belt(direction, end = "") {
  const type = end ? "turbo-underground-belt" : "turbo-transport-belt";
  return { family: "belt", mark: [0, 0, 1, 1, direction * 4, type, "", "", end] };
}

function tracks(tile, incoming = []) {
  const get = (x, y) => {
    const d = incoming.find((i) => dot([x, y], directions[i]) === -1);
    return d === undefined ? null : belt(d);
  };
  return buildTracks({ units: [tile], fluid_ports: [], get });
}

function paint(plan, zoom = 8, overview = false) {
  const strokes = [];
  const ctx = {
    stroke(path) {
      strokes.push({ path, color: this.strokeStyle, width: this.lineWidth, cap: this.lineCap });
    },
  };
  drawTracks(ctx, plan, zoom, { layer: "all", trace: "" }, () => true, overview);
  return strokes;
}

test("automatic detail follows the rendered tile size, including when the plan fits", () => {
  assert.equal(useThumbnail("auto", 4.79), true);
  assert.equal(useThumbnail("auto", 4.8), false);
  assert.equal(useThumbnail("auto", 20), false);
  assert.equal(useThumbnail("auto", 2, true), false);
});

test("continuous search resumes the same run and retrieves only new winners", async () => {
  const calls = [];
  const layouts = [];
  let n = 0;
  const search = createSearch(
    {},
    {
      async call(op, input) {
        calls.push(op);
        if (op === 3) return { step: 0, steps: 2 };
        if (op === 9) return { step: n, steps: 2 + input.attempts };
        if (op === 10) return { search: { trial: n - 1, attempts: n } };
        assert.equal(op, 4);
        n++;
        return { step: n, best_trial: n < 3 ? 0 : 2, solved: n };
      },
    },
  );
  const runUntil = (end) =>
    search.run((state) => {
      if (state.layout) layouts.push(state.layout.search.trial);
      if (state.step === end) search.pause();
    }, new AbortController().signal);
  await runUntil(2);
  assert.equal(search.state.paused, true);
  assert.equal(search.state.limit, null);
  await runUntil(4);
  assert.deepEqual(layouts, [0, 2]);
  assert.deepEqual(calls, [3, 4, 10, 9, 4, 4, 10, 4]);
  assert.equal(searchStatus(search.state, "已暂停").winner, "第 3 轮改进");
});

test("an explicit budget finishes on the last response, including an infeasible first trial", async () => {
  const calls = [];
  const search = createSearch(
    { attempts: 2 },
    {
      async call(op) {
        calls.push(op);
        if (op === 3) return { step: 0, steps: 2 };
        return calls.length === 2
          ? { step: 1, best_trial: null, reason: "布线失败", solved: 0 }
          : { search: { trial: 1, attempts: 2, solved: 1 } };
      },
    },
  );
  const snapshots = [];
  const result = await search.run((state) => snapshots.push(state), new AbortController().signal);
  assert.deepEqual(calls, [3, 4, 4]);
  assert.equal(result.step, 2);
  assert.match(searchStatus(snapshots[1], "搜索中").note, /布线失败/);
  assert.equal(snapshots.at(-1).layout.search.trial, 1);
});

test("invalid configurations and aborts cannot enter a retry loop or publish late layouts", async () => {
  const invalid = createSearch({}, { call: async () => ({ error: "面积不足" }) });
  await assert.rejects(
    invalid.run(() => {}, new AbortController().signal),
    /面积不足/,
  );
  assert.equal(invalid.state.step, 0);
  const controller = new AbortController();
  const stopped = createSearch(
    {},
    {
      async call(op) {
        if (op === 3) return { step: 0, steps: 5 };
        controller.abort();
        return { step: 1, best_trial: 0, solved: 1 };
      },
    },
  );
  await assert.rejects(
    stopped.run((state) => assert.equal(state.layout, undefined), controller.signal),
    { name: "AbortError" },
  );
  assert.equal(stopped.state.step, 0);
});

test("underground belts and pipes follow separate toggles through tracing and layer changes", () => {
  for (const trace of ["", "water", "iron-plate"]) {
    for (const beltLinks of [true, false]) {
      for (const pipeLinks of [true, false]) {
        for (const [layer, belts, pipes] of [
          ["all", beltLinks, pipeLinks],
          ["belts", beltLinks, false],
          ["pipes", false, pipeLinks],
          ["power", false, false],
        ]) {
          const settings = { layer, trace, pipeLinks, beltLinks };
          assert.equal(tunnelVisible({ fluid: 0 }, settings), belts);
          assert.equal(tunnelVisible({ fluid: 1 }, settings), pipes);
        }
      }
    }
  }
});

test("a fixed display mode survives zooming, material tracing and redrawing belt paths", () => {
  const plan = tracks(belt(1));
  for (const z of [4, 24, 4]) {
    for (const trace of [false, true]) {
      assert.equal(useThumbnail("thumbnail", z, trace), true);
      assert.equal(useThumbnail("detail", z, trace), false);
      assert.equal(paint(plan, z, useThumbnail("thumbnail", z, trace)).length, 1);
      arrow(paint(plan, z, useThumbnail("detail", z, trace)));
    }
  }
});

test("the overview distinguishes underground endpoints and omits direction marks", () => {
  const samples = [belt(1), belt(1, "input"), belt(1, "output")];
  const plan = buildTracks({ units: samples, get: () => null });
  const strokes = paint(plan, 20, true).map(({ color, width, path }) => [
    color,
    width,
    path.lines.length,
  ]);
  assert.deepEqual(strokes, [
    ["#bbcde0", 0.62, 1],
    ["#809ab6", 0.62, 2],
  ]);
  const closeUp = paint(plan, 20);
  assert.equal(closeUp.at(-1).path.lines.length, 3);
  assert.notEqual(closeUp[0].color, closeUp.at(-1).color);
});

test("equipment preserves mixed module grades and accepts layouts without module data", () => {
  const names = {
    normal: "基础",
    legendary: "传说",
    "speed-module-3": "速度插件 3",
    "productivity-module-3": "产能插件 3",
  };
  const label = (key) => names[key];
  const mark = [1, 1, 3, 3, 0, "assembling-machine-3", "iron-gear-wheel", "", "", "legendary", []];
  assert.deepEqual(upgradeInfo(mark, label), { quality: "legendary", grade: "传说", modules: [] });
  mark.push([
    ["speed-module-3", "normal", 1],
    ["productivity-module-3", "legendary", 3],
  ]);
  const { modules } = upgradeInfo(mark, label);
  assert.deepEqual(
    modules.map((m) => [m.grade, m.compact, m.count]),
    [
      ["基础", "速度3", 1],
      ["传说", "产能3", 3],
    ],
  );
});

test("equipment captions include the tier for unnumbered level-one module IDs", () => {
  const label = (key) =>
    ({
      normal: "普通",
      rare: "稀有",
      "speed-module": "速度插件",
      "productivity-module-2": "产能插件 2",
    })[key];
  const mark = [];
  mark[11] = [
    ["speed-module", "normal", 1],
    ["productivity-module-2", "rare", 2],
  ];
  assert.deepEqual(
    upgradeInfo(mark, label).modules.map((m) => [m.grade, m.name, m.compact, m.count]),
    [
      ["普通", "速度插件 1", "速度1", 1],
      ["稀有", "产能插件 2", "产能2", 2],
    ],
  );
});

function arrow([body, ink]) {
  assert.equal(ink.path.lines.length, 1);
  assert.notEqual(ink.color, body.color);
  assert.ok(ink.width < body.width / 4);
  const [a, tip, b] = ink.path.lines[0];
  const tail = scale(add(a, b), 0.5);
  const travel = add(tip, scale(tail, -1));
  return {
    center: scale(add(tip, tail), 0.5),
    direction: scale(travel, 1 / Math.hypot(...travel)),
  };
}

function capCenter(tile) {
  let rotation = 0;
  const blocks = [];
  drawJunction(
    {
      save() {},
      restore() {},
      translate() {},
      rotate(angle) {
        rotation += angle;
      },
      fillRect(x, y, w, h) {
        const c = Math.cos(rotation),
          s = Math.sin(rotation);
        const u = x + w / 2,
          v = y + h / 2;
        blocks.push({ area: w * h, center: [c * u - s * v, s * u + c * v] });
      },
    },
    tile,
    false,
    8,
  );
  return blocks.sort((a, b) => b.area - a.area)[0].center;
}

for (const [d, travel] of directions.entries()) {
  const name = ["north", "east", "south", "west"][d];
  test(`${name}: a splitter frame spans both moving lanes`, () => {
    const [w, h] = d % 2 ? [1, 2] : [2, 1];
    const e = { family: "belt", mark: [0, 0, w, h, d * 4, "turbo-splitter"] };
    const [, ink] = paint(tracks(e), 18);
    assert.equal(ink.path.lines.length, 2);
    for (const [a, tip, b] of ink.path.lines)
      assert.ok(dot(tip, travel) > Math.max(dot(a, travel), dot(b, travel)));
    let angle, frame;
    drawJunction(
      {
        save() {},
        restore() {},
        translate() {},
        fillRect() {},
        rotate(a) {
          angle = a;
        },
        strokeRect(x, y, width, height) {
          near(x + width / 2, 0);
          near(y + height / 2, 0);
          frame = [width + this.lineWidth, height + this.lineWidth];
        },
      },
      e,
      false,
      18,
    );
    near(Math.cos(angle), travel[0]);
    near(Math.sin(angle), travel[1]);
    if (Math.abs(Math.sin(angle)) > 0.5) frame.reverse();
    near(frame[0], w - 0.02);
    near(frame[1], h - 0.02);
  });

  test(`${name}: paired belt tunnels use full track width and pipes use a single line`, () => {
    const destination = scale(travel, 6);
    const a = belt(d, "input"),
      b = belt(d, "output");
    const from = [0, 0, ...destination, 0];
    const get = (x, y) => (x || y ? b : a);
    const path = tunnelPath(from, get);
    near(path.length, 5.16);
    near(dot([path.x, path.y], travel), 0.42);
    near(Math.cos(path.angle), travel[0]);
    near(Math.sin(path.angle), travel[1]);
    const widths = [];
    const ctx = {
      save() {},
      restore() {},
      translate() {},
      rotate() {},
      beginPath() {},
      moveTo() {},
      lineTo() {},
      setLineDash(dash) {
        assert.ok(dash.every((n) => n > 0));
      },
      fillRect(x, y, w, h) {
        widths.push(h);
      },
      strokeRect(x, y, w, h) {
        widths.push(h + this.lineWidth);
      },
      stroke() {
        widths.push("pipe");
      },
    };
    drawTunnel(ctx, path, 12, false, false);
    drawTunnel(ctx, path, 4, false, true);
    assert.deepEqual(widths, [0.78, 0.78, 0.62, 0.62]);
    b.mark[8] = "input";
    assert.equal(tunnelPath(from, get), null);
    b.mark[8] = "output";
    b.mark[5] = "express-underground-belt";
    assert.equal(tunnelPath(from, get), null);
    b.mark[5] = a.mark[5];
    b.mark[4] = ((d + 2) % 4) * 4;
    assert.equal(tunnelPath(from, get), null);
    const fluid = tunnelPath([0, 0, ...destination, 1], (x, y) =>
      conduit([x, y], "pipe-to-ground", x || y ? d : (d + 2) % 4),
    );
    drawTunnel(ctx, fluid, 12, false, false);
    assert.equal(widths.at(-1), "pipe");
  });

  test(`${name}: straight belts and side loads retain a centered arrow`, () => {
    for (const feeds of [[d], [d, (d + 1) % 4]]) {
      const plan = tracks(belt(d), feeds);
      for (const zoom of [8, 36]) {
        const strokes = paint(plan, zoom);
        assert.equal(strokes[0].path.arcs.length, 0);
        assert.equal(strokes[0].path.lines.length, feeds.length);
        const { center, direction } = arrow(strokes);
        near(Math.hypot(...center), 0);
        near(dot(direction, travel), 1);
      }
    }
  });

  test(`${name}: both turns have an arrow tangent to the arc at its midpoint`, () => {
    for (const from of [(d + 1) % 4, (d + 3) % 4]) {
      const strokes = paint(tracks(belt(d), [from]));
      const { lines, arcs } = strokes[0].path;
      assert.equal(arcs.length, 1);
      const { corner, end, radius } = arcs[0];
      near(Math.hypot(...corner), 0);
      const approach = directions[from];
      near(dot(lines[0][0], approach), -0.5);
      near(dot(end, travel), 0.5);
      const { center, direction } = arrow(strokes);
      const circle = scale(add(travel, scale(approach, -1)), radius);
      const radial = add(center, scale(circle, -1));
      near(Math.hypot(...radial), radius);
      near(dot(direction, radial), 0);
      near(dot(direction, travel), Math.SQRT1_2);
      near(dot(direction, approach), Math.SQRT1_2);
    }
  });

  test(`${name}: underground entrance and exit close on opposite sides`, () => {
    for (const end of ["input", "output"]) {
      const tile = belt(d, end);
      const strokes = paint(tracks(tile, end === "input" ? [d] : [(d + 1) % 4]));
      const { lines, arcs } = strokes[0].path;
      assert.equal(arcs.length, 0);
      const { center, direction } = arrow(strokes);
      const sign = end === "input" ? 1 : -1;
      near(dot(direction, travel), 1);
      assert.ok(sign * dot(capCenter(tile), travel) > 0);
      assert.ok(sign * dot(center, travel) < 0);
      const [start, ...rest] = lines[0];
      const finish = rest.at(-1);
      near(dot(end === "input" ? start : finish, travel), -0.5 * sign);
      assert.ok(Math.abs(dot(end === "input" ? finish : start, travel)) < 0.5);
    }
  });
}

test("zooming back in restores an arrow on each splitter lane", () => {
  const splitter = { family: "belt", mark: [0, 0, 1, 2, 4, "turbo-splitter", "", "", ""] };
  const plan = tracks(splitter);
  assert.equal(paint(plan, 2).length, 1);
  const [, ink] = paint(plan, 12);
  assert.equal(ink.path.lines.length, 2);
  const [upper, lower] = ink.path.lines;
  near(upper[1][1], -0.5);
  near(lower[1][1], 0.5);
  for (const [a, tip, b] of ink.path.lines) assert.ok(tip[0] > Math.max(a[0], b[0]));
});

const rules = JSON.parse(
  readFileSync(new URL("../resources/rules.json", import.meta.url), "utf8"),
);

function conduit([x, y], name = "pipe", d = 0, item = "water") {
  const heat = name === "heat-pipe";
  return {
    family: heat ? "heat" : "pipe",
    mark: [x, y, 1, 1, d * 4, name],
    flow: heat ? [] : [item],
  };
}

function plumbing(units, fluid_ports = [], heat_ports = [], fluid_boxes = [], bidirectional_ports) {
  const get = (x, y) =>
    units.find(({ mark: [cx, cy, w, h] }) => Math.abs(x - cx) < w / 2 && Math.abs(y - cy) < h / 2);
  return buildTracks({ units, get, fluid_ports, heat_ports, fluid_boxes, bidirectional_ports });
}

test("the overview preserves pipe elbows and separates fluid from heat without arrows", () => {
  const pipes = [
    [0, 0],
    [1, 0],
    [1, 1],
  ].map((p) => conduit(p));
  const heat = [
    [0, 1],
    [0, 2],
    [1, 2],
  ].map((p) => conduit(p, "heat-pipe"));
  const plan = plumbing([...pipes, ...heat]);
  const close = paint(plan, 20);
  const whole = paint(plan, 8, true);
  assert.deepEqual(
    whole.map((s) => s.color),
    ["#70abe3", "#de671a"],
  );
  assert.deepEqual(whole.map((s) => s.width), [0.48, 0.36]);
  assert.equal(whole[0].color, close[0].color);
  assert.equal(whole[0].width, close[0].width);
  for (const [i, stroke] of whole.entries()) {
    assert.equal(stroke.cap, "round");
    assert.equal(stroke.path.arcs.length, 1);
    assert.deepEqual(stroke.path, close[i].path);
  }
  assert.deepEqual(paint(plan, 20), close);
});

test("the recycler outlet rotates around the tile intersection at the machine center", () => {
  assert.deepEqual(recyclerDrop([5, 6, 2, 4]), [4, 3]);
  assert.deepEqual(recyclerDrop([5, 6, 2, 4, 0]), [4, 3]);
  assert.deepEqual(recyclerDrop([5, 6, 4, 2, 4]), [7, 5]);
  assert.deepEqual(recyclerDrop([5, 6, 2, 4, 8]), [5, 8]);
  assert.deepEqual(recyclerDrop([5, 6, 4, 2, 12]), [2, 6]);
});

test("mirrored recycler outlets are reflected before rotation", () => {
  for (const [d, expected] of [[0, [5, 3]], [4, [7, 6]], [8, [4, 8]], [12, [2, 5]]]) {
    const [w, h] = d % 8 ? [4, 2] : [2, 4];
    const mark = [5, 6, w, h, d, "recycler", "", "", "", "normal", [], [], true];
    assert.deepEqual(recyclerDrop(mark), expected);
  }
});

test("recycler captions identify the process and keep every product traceable", () => {
  const products = ["advanced-circuit", "ice", "iron-gear-wheel"];
  const layout = {
    width: 8,
    height: 2,
    entities: [
      [2, 1, 4, 2, 4, "recycler", "scrap-recycling", "", "", "legendary", products],
      [
        6,
        1,
        4,
        2,
        4,
        "recycler",
        "",
        "",
        "",
        "legendary",
        [],
        [["speed-module-3", "legendary", 4]],
      ],
    ],
  };
  const processes = [{ recipe: "scrap-recycling", inputs: { scrap: 1 }, outputs: {} }];
  const plan = scene({ layout, processes }, (key) => key);
  const [feed, mixed] = plan.units;
  assert.deepEqual(plan.ejectors, [feed, mixed]);
  assert.equal(plan.get(...feed.drop), mixed);
  assert.equal(feed.title, "scrap-recycling");
  assert.deepEqual(feed.flow, products);
  assert.deepEqual(feed.consumes, ["scrap"]);
  assert.equal(mixed.title, "recycler");
  assert.equal(mixed.family, "machine");
  assert.equal(mixed.group, feed.group);
  assert.equal(mixed.upgrades.modules[0].count, 4);
});

test("pole proximity includes unwired pairs and uses center distance", () => {
  const sites = [[.5, .5], [1.5, .5], [2.5, 1.5], [.5, 2.5]];
  const layout = {
    width: 3,
    height: 3,
    entities: sites.map(([x, y]) => [x, y, 1, 1, 0, "small-electric-pole"]),
    power: { sources: sites.map((_, i) => [i, 2.5, 7.5]), loads: [] },
  };
  const { grid } = scene({ layout }, (key) => key);
  assert.equal(grid.links.length, 0);
  assert.deepEqual(grid.close.map((p) => p.distance), [1, Math.SQRT2, 2]);
});

test("direct pipe connections reserve caption space in both machines", () => {
  const layout = {
    width: 8,
    height: 4,
    entities: [2, 6].map((x) => [x, 2, 4, 4, 0, "electromagnetic-plant", "supercapacitor"]),
    fluid_ports: [
      [4.5, 1.5, 4, "water", true],
      [3.5, 1.5, 12, "water", true],
    ],
  };
  const { units } = scene({ layout }, (key) => key);
  assert.ok(units[0].labelInset > 0);
  assert.equal(units[0].labelInset, units[1].labelInset);
});

test("adjacent fluid boxes join once at reciprocal machine faces", () => {
  const machines = [2, 6].map((x) => ({
    family: "machine",
    mark: [x, 2, 4, 4, 0, "electromagnetic-plant"],
  }));
  const east = [4.5, 1.5, 4, "water", true];
  const west = [3.5, 1.5, 12, "water", true];
  for (const ports of [[east, west], [west, east]]) {
    const plan = plumbing(machines, ports);
    assert.equal(plan.sockets.length, 1);
    const [s] = plan.sockets;
    assert.deepEqual([s.px, s.py, s.direct, s.sign], [4, 1.5, true, 0]);
    assert.deepEqual(socketArrows(plan), []);
  }
  assert.equal(plumbing(machines, [east, west], [], [], [0]).sockets.length, 0);
  assert.equal(plumbing(machines, [east, west], [], [], [0, 1]).sockets.length, 1);
  const outlet = [...west.slice(0, 4), false];
  assert.equal(plumbing(machines, [east, outlet], [], [], []).sockets.length, 1);
  for (const other of [[3.5, 2.5, 12, "water", true], [3.5, 1.5, 12, "steam", true]]) {
    assert.equal(plumbing(machines, [east, other]).sockets.length, 0);
  }
});

test("the two sides of a direct contact can each feed a shared box", () => {
  const hosts = [2, 6].map((x) => ({
    family: "machine",
    mark: [x, 2, 4, 4, 0, "electromagnetic-plant"],
  }));
  const ports = [
    [-0.5, 2.5, 12, "water", true],
    [4.5, 1.5, 4, "water", true],
    [3.5, 1.5, 12, "water", true],
    [8.5, 2.5, 4, "water", true],
  ];
  const boxes = [[0, 1], [2, 3]];
  const west = conduit(ports[0]);
  const east = (d) => conduit(ports[3], "pipe-to-ground", d);
  const full = plumbing([...hosts, west, east(3)], ports, [], boxes);
  assert.equal(full.boxes.length, 2);
  assert.equal(full.boxes[0][1], full.boxes[1][0]);
  assert.equal(full.sockets.filter((s) => s.shared).length, 3);
  assert.equal(plumbing([...hosts, west, east(2)], ports, [], boxes).boxes.length, 1);
  assert.equal(plumbing(hosts, ports, [], boxes).boxes.length, 0);
  assert.equal(plumbing([...hosts, west, east(3)], ports).boxes.length, 0);
});

function socketArrows(plan, overview = false) {
  const triangles = [];
  let rotation, points;
  const g = {
    save() {},
    restore() {},
    translate() {},
    stroke() {},
    closePath() {},
    rotate(angle) {
      rotation = angle;
    },
    beginPath() {
      points = [];
    },
    moveTo(x, y) {
      this.lineTo(x, y);
    },
    lineTo(x, y) {
      const c = Math.cos(rotation),
        s = Math.sin(rotation);
      points.push([x * c - y * s, x * s + y * c]);
    },
    fill() {
      triangles.push(points);
    },
  };
  drawSockets(g, plan, 20, { trace: "" }, () => true, overview);
  return triangles;
}

test("rotated cryogenic plant ports meet each occupied tile and indicate fluid travel", () => {
  const kind = "cryogenic-plant";
  const plant = rules.machines[kind];
  const recipe = rules.recipes["fluoroketone-cooling"];
  const machine = {
    family: "machine",
    mark: [0.5, 0.5, plant.size, plant.size, 0, kind],
    flow: Object.keys(recipe.outputs),
    consumes: Object.keys(recipe.inputs),
  };
  for (let rotation = 0; rotation < 4; rotation++) {
    for (const [stream, dir, ax, ay] of plant.fluid_ports) {
      const inlet = stream === "input";
      const item = inlet ? machine.consumes[0] : machine.flow[0];
      let offset = [ax, ay];
      for (let turn = 0; turn < rotation; turn++) offset = [-offset[1], offset[0]];
      machine.mark[4] = rotation * 4;
      const d = (dir / 4 + rotation) % 4;
      const outward = directions[d];
      const tile = add(add([0.5, 0.5], offset), outward);
      const face = [...tile, d * 4, item, inlet];
      const boundary = add(tile, scale(outward, -0.5));
      for (const name of ["pipe", "pipe-to-ground"]) {
        const e = conduit(tile, name, (d + 2) % 4, item);
        const plan = plumbing([machine, e], [face]);
        const [s] = plan.sockets;
        assert.equal(plan.sockets.length, 1);
        assert.deepEqual([s.px, s.py], boundary);
        assert.deepEqual(paint(plan)[0].path.lines, [[tile, boundary]]);
        assert.deepEqual(socketArrows(plan, true), []);
        const [[tip, a, b]] = socketArrows(plan);
        const arrow = add(tip, scale(add(a, b), -0.5));
        assert.ok(dot(arrow, outward) * (inlet ? -1 : 1) > 0);
        if (name === "pipe-to-ground") {
          assert.ok(dot(capCenter(e), outward) > 0);
          e.mark[4] = d * 4;
          assert.equal(plumbing([machine, e], [face]).sockets.length, 0);
        }
      }
      assert.equal(plumbing([machine, conduit(tile)], [face]).sockets.length, 0);
      assert.equal(plumbing([machine], [face]).sockets.length, 0);
    }
  }
});

test("a circulating fluid has distinct inlet and outlet arrows on the same machine", () => {
  const machine = {
    family: "machine",
    mark: [0, 0, 3, 3, 0, "chemical-plant"],
    consumes: ["heavy-oil"],
    flow: ["heavy-oil"],
  };
  const ports = [
    [-1, -2, 0, "heavy-oil", true],
    [1, -2, 0, "heavy-oil", false],
  ];
  const plan = plumbing([machine, ...ports.map((p) => conduit(p, "pipe", 0, "heavy-oil"))], ports);
  const [[inlet], [outlet]] = socketArrows(plan);
  assert.ok(inlet[1] > 0 && outlet[1] < 0);
});

test("thermal contacts use the heating tower's sockets and exclude adjacent corners", () => {
  const tower = { family: "tower", mark: [0.5, 0.5, 3, 3, 0, "heating-tower"] };
  const ports = rules.thermal.ports.map(([dx, dy, d]) => [
    ...add([dx + 0.5, dy + 0.5], directions[d / 4]),
    d,
  ]);
  const pipes = ports.map((p) => conduit(p, "heat-pipe"));
  const side = conduit([1.5, -1.5], "heat-pipe");
  const plan = plumbing([tower, ...pipes, side], [], ports);
  assert.equal(plan.sockets.length, ports.length);
  assert.equal(socketArrows(plan).length, 0);
  assert.ok(!plan.sockets.some((s) => s.e === side));
  for (const s of plan.sockets) {
    const path = plan.tracks.find((t) => t.e === s.e).p;
    const boundary = [s.px, s.py];
    assert.ok(path.lines.flat().some(([x, y]) => x === boundary[0] && y === boundary[1]));
    near(Math.hypot(...boundary.map((v) => v - 0.5)), 1.5);
  }
});

for (const name of ["pipe", "heat-pipe"]) {
  test(`${name}: elbows meet adjacent strokes at both tile edges without node markers`, () => {
    const center = conduit([0, 0], name);
    drawJunction({}, center, false, 28);
    for (const [i, a] of directions.entries()) {
      const b = directions[(i + 1) % 4];
      const plan = plumbing([center, conduit(a, name), conduit(b, name)]);
      const [{ path }] = paint(plan, 26);
      assert.equal(path.arcs.length, 1);
      const [arc] = path.arcs;
      assert.deepEqual(arc.corner, [0, 0]);
      assert.ok(arc.radius > 0 && arc.radius < 0.5);
      for (const v of [a, b]) {
        const edge = add([0, 0], scale(v, 0.5));
        assert.equal(
          path.lines.flat().filter(([x, y]) => x === edge[0] && y === edge[1]).length,
          2,
        );
      }
    }
  });
}

test("a buried pipe has one open side and does not connect across its tunnel", () => {
  for (const [d, v] of directions.entries()) {
    const tile = conduit([0, 0], "pipe-to-ground", d);
    const adjacent = directions.map((a) => conduit(a));
    const plan = plumbing([tile, ...adjacent]);
    const [{ path }] = paint(plan);
    const edges = path.lines.flat().filter(([x, y]) => Math.hypot(x, y) === 0.5);
    assert.equal(edges.length, 2);
    for (const edge of edges) near(dot(edge, v), 0.5);
  }
});

test("thermal lines are narrower than fluid pipes at both scales", () => {
  for (const overview of [true, false]) {
    const widths = (name) => {
      const plan = plumbing([conduit([0, 0], name), conduit([0, 1], name)]);
      return paint(plan, 16, overview)[0].width;
    };
    assert.ok(widths("heat-pipe") < widths("pipe"));
  }
});

test("bulk and stack inserters share the arm legend while long hands have their own key", () => {
  const layout = {
    width: 4,
    height: 1,
    entities: [
      [0.5, 0.5, 1, 1, 0, "long-handed-inserter"],
      [1.5, 0.5, 1, 1, 8, "bulk-inserter"],
      [2.5, 0.5, 1, 1, 4, "stack-inserter"],
      [3.5, 0.5, 1, 1, 12, "fast-inserter"],
    ],
  };
  const [long, bulk, stack, fast] = scene({ layout }, (name) => name).units;
  assert.equal(long.family, "arm");
  assert.equal(long.group, "longArm");
  for (const arm of [bulk, stack, fast]) {
    assert.equal(arm.family, "arm");
    assert.equal(arm.group, "arm");
    assert.equal(arm.fill, "#f4ae82");
    assert.equal(arm.edge, fast.edge);
  }
  assert.notEqual(long.fill, bulk.fill);
});

test("only paired corners, axial valves and exposed pump ends admit fluid", () => {
  for (const [direction, [dx, dy]] of directions.entries()) {
    const angle = direction * 4;
    const tank = [0, 0, 3, 3, angle, "storage-tank"];
    const valve = [0, 0, 1, 1, angle, "one-way-valve"];
    const pump = [0, 0, 1, 2, angle, "pump"];
    assert.equal(pipeFace(pump, direction, dx / 2, dy / 2), true);
    assert.equal(pipeFace(pump, direction, -dx / 2, -dy / 2), false);
    assert.equal(pipeFace(valve, direction, 0, 0), true);
    assert.equal(pipeFace(valve, (direction + 1) % 4, 0, 0), false);
    const sign = direction % 2 ? -1 : 1;
    assert.equal(pipeFace(tank, 1, 1, sign), true);
    assert.equal(pipeFace(tank, 1, 1, -sign), false);
    assert.equal(pipeFace(tank, 1, 1, 0), false);
    assert.equal(pipeFace(tank, 3, -1, -sign), true);
  }
});

test("pump endpoints follow the rotated footprint and ignore adjacent pipes on the sides", () => {
  for (const [d, axis] of directions.entries()) {
    const side = directions[(d + 1) % 4];
    const pump = conduit([0, 0], "pump", d);
    pump.mark[2] = d % 2 ? 2 : 1;
    pump.mark[3] = d % 2 ? 1 : 2;
    const rear = conduit(scale(axis, -1.5));
    const front = conduit(scale(axis, 1.5), "pipe-to-ground", (d + 2) % 4);
    const above = conduit(add(scale(axis, 0.5), side));
    const plan = plumbing([pump, rear, front, above]);
    const segments = plan.tracks[0].p.lines;
    assert.equal(segments.length, 2);
    for (const [a, b] of segments) {
      near(Math.abs(dot(a, axis)), 0.5);
      near(Math.abs(dot(b, axis)), 1);
      near(dot(a, side), 0);
      near(dot(b, side), 0);
    }
    assert.equal(plan.tracks[3].p.lines[0].length, 2);
    const [a, b] = plan.tracks[3].p.lines[0];
    near(Math.hypot(b[0] - a[0], b[1] - a[1]), 0.14);
    front.mark[4] = d * 4;
    assert.equal(plumbing([pump, front]).tracks[0].p.lines.length, 0);
    assert.equal(plumbing([pump, conduit(scale(axis, 1.5), "pipe", 0, "crude-oil")]).tracks[0].p.lines.length, 0);
  }
});

test("a machine socket connects only to the matching pump end and flow direction", () => {
  for (const [d, axis] of directions.entries()) {
    const pump = conduit([0, 0], "pump", d);
    pump.mark[2] = d % 2 ? 2 : 1;
    pump.mark[3] = d % 2 ? 1 : 2;
    for (const inlet of [true, false]) {
      const sign = inlet ? 1 : -1;
      const machine = { family: "machine", mark: [...scale(axis, sign * 2.5), 3, 3, 0, "chemical-plant"] };
      const port = [...scale(axis, sign * 0.5), ((d + (inlet ? 2 : 0)) % 4) * 4, "water", inlet];
      const plan = plumbing([machine, pump], [port]);
      assert.equal(plan.sockets.length, 1);
      const { px, py } = plan.sockets[0];
      near(dot([px, py], axis), sign);
      assert.equal(plan.tracks[0].p.lines.length, 1);
      const [[tip, a, b]] = socketArrows(plan);
      assert.ok(dot(add(tip, scale(add(a, b), -0.5)), axis) > 0);
      port[4] = !inlet;
      assert.equal(plumbing([machine, pump], [port]).sockets.length, 0);
    }
  }
});

test("a pump joins a storage tank only at its rotated corner sockets", () => {
  const tank = conduit([0, 0], "storage-tank");
  tank.mark[2] = tank.mark[3] = 3;
  for (const y of [-1, 0, 1]) {
    const pump = conduit([2.5, y], "pump", 1);
    pump.mark[2] = 2;
    for (const d of [0, 1, 2, 3]) {
      tank.mark[4] = 4 * d;
      const path = plumbing([tank, pump]).tracks[0].p;
      assert.equal(path.lines.length, Number(y === (d % 2 ? -1 : 1)));
    }
  }
});

test("roboport coverage distinguishes construction and logistics without double counting", () => {
  const cells = [[20, 20], [55, 14], [71, 32]];
  const plan = scene({
    layout: { width: 96, height: 60, entities: cells.map(([x, y]) => [x, y, 4, 4, 0, "roboport", ""]) },
  }, (key) => key);
  assert.equal(plan.roboports.length, cells.length);
  assert.ok(plan.roboports.every((e) => e.family === "roboport"));
  for (const radius of [25, 55]) {
    const bands = coverageBands(plan, radius);
    const tiles = new Set();
    for (const [x, y, w, h, covered] of bands) {
      for (let j = y; j < y + h; ++j) for (let i = x; i < x + w; ++i) {
        const index = j * plan.width + i;
        assert.ok(!tiles.has(index));
        tiles.add(index);
        assert.equal(covered, cells.some(([u, v]) =>
          u - radius <= i && i < u + radius && v - radius <= j && j < v + radius));
      }
    }
    assert.equal(tiles.size, plan.width * plan.height);
  }
});

test("no available station can cover two distinct witness tiles", () => {
  const stations = [[17, 18], [61, 18], [65, 54], [23, 53]];
  const plan = scene({
    layout: {
      width: 86, height: 74,
      entities: [...stations.map(([x, y]) => [x, y, 4, 4, 0, "roboport", ""]),
        [38.5, 19.5, 9, 9, 0, "rocket-silo", ""]],
    },
  }, (key) => key);
  const proof = coverageWitness(plan, 25);
  assert.equal(proof.points.length, 4);
  let candidates = 0;
  for (let y = 2; y <= plan.height - 2; ++y) for (let x = 2; x <= plan.width - 2; ++x) {
    if (x - 2 < 43 && x + 2 > 34 && y - 2 < 24 && y + 2 > 15) continue;
    ++candidates;
    assert.ok(proof.points.filter(([u, v]) => x - 25 <= u && u < x + 25 && y - 25 <= v && v < y + 25).length <= 1);
  }
  assert.equal(candidates, proof.sites);
  assert.equal(coverageWitness({ ...plan, roboports: plan.roboports.slice(0, 1) }, 25), null);
});
