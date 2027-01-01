const thumbnailBeltWidth = 0.62;

const vectors = [
  [0, -1],
  [1, 0],
  [0, 1],
  [-1, 0],
];
const direction = (mark) => mark[4] / 4;

export function tunnelPath([a, b, c, d, fluid], get) {
  const start = get(a, b);
  const end = get(c, d);
  if (!start || !end || start.mark[5] !== end.mark[5]) return null;
  const dir = direction(end.mark);
  if (!vectors[dir]) return null;
  const [u, v] = vectors[dir];
  if (Math.sign(c - a) !== u || Math.sign(d - b) !== v) return null;
  if (fluid) {
    if (start.mark[5] !== "pipe-to-ground" || direction(start.mark) !== (dir + 2) % 4) return null;
  } else if (
    !start.mark[5].endsWith("underground-belt") ||
    direction(start.mark) !== dir ||
    start.mark[8] !== "input" ||
    end.mark[8] !== "output"
  )
    return null;
  return {
    start,
    end,
    fluid,
    x: a + u * 0.42,
    y: b + v * 0.42,
    angle: ((dir - 1) * Math.PI) / 2,
    length: Math.hypot(c - a, d - b) - 0.84,
  };
}

export function tunnelVisible({ fluid }, { layer, pipeLinks, beltLinks }) {
  return fluid
    ? pipeLinks && (layer === "all" || layer === "pipes")
    : beltLinks && (layer === "all" || layer === "belts");
}

export function drawTunnel(g, path, z, traced, overview, colors) {
  const { x, y, angle, length, fluid } = path;
  const period = length / Math.max(1, Math.round(length / Math.max(6 / z, 0.76)));
  const pen = Math.min(0.16, Math.max(0.023, (traced ? 1.45 : 0.92) / z));
  g.save();
  g.translate(x, y);
  g.rotate(angle);
  g.setLineDash([period * 0.61, period * 0.39]);
  if (fluid) {
    g.strokeStyle = traced ? "#145cd4" : colors?.get(path.start.flow[0])?.[1] || "#248abac4";
    g.lineWidth = Math.min(0.34, Math.max(0.06, pen * 1.7));
    g.beginPath();
    g.moveTo(0, 0);
    g.lineTo(length, 0);
    g.stroke();
  } else {
    const width = overview ? thumbnailBeltWidth : 0.78;
    g.fillStyle = traced ? "#2362df30" : "#4278bb19";
    g.strokeStyle = traced ? "#215fdd" : overview ? "#3c689561" : "#365c8ba8";
    g.lineWidth = pen;
    g.fillRect(0, -width / 2, length, width);
    g.strokeRect(0, (pen - width) / 2, length, width - pen);
  }
  g.restore();
}

function beltPath(plan, e, x, y, p, arrows) {
  const d = direction(e.mark),
    [dx, dy] = vectors[d],
    end = e.mark[8];
  const incoming = [];
  // A side-load is an extra incoming connection. An underground exit has no upstream surface tile.
  for (let i = 0; i < 4; i++) {
    if (i === d || end === "output") continue;
    const [u, v] = vectors[i];
    const n = plan.get(x + u, y + v);
    if (!n || n.mark[8] === "input") continue;
    if (n.family === "belt" || n.mark[5] === "ee-infinity-loader") {
      if (direction(n.mark) === (i + 2) % 4) incoming.push([u, v]);
    }
  }
  if (!incoming.length) incoming.push([-dx, -dy]);
  const start = end === "output" ? 0.32 : 0.5;
  const length = end === "input" ? 0.32 : 0.5;
  for (const [u, v] of incoming) {
    p.moveTo(x + start * u, y + start * v);
    if (incoming.length === 1 && !end && u * dx + v * dy === 0) {
      const radius = 0.46;
      p.arcTo(x, y, x + dx * length, y + dy * length, radius);
      p.lineTo(x + dx * length, y + dy * length);
      // The midpoint lies on the bisector. Its tangent follows the sum of the two travel vectors.
      const offset = radius * (1 - Math.SQRT1_2);
      arrows.push([
        x + (dx + u) * offset,
        y + (dy + v) * offset,
        (dx - u) * Math.SQRT1_2,
        (dy - v) * Math.SQRT1_2,
      ]);
      return;
    }
    p.lineTo(x, y);
    p.lineTo(x + dx * length, y + dy * length);
  }
  const shift = (length - start) / 2;
  arrows.push([x + shift * dx, y + shift * dy, dx, dy]);
}

export function pipeFace(mark, i, x, y) {
  const [cx, cy, , , , name] = mark;
  const d = direction(mark);
  if (name === "pipe-to-ground") return d === i;
  if (name.endsWith("-valve")) return i % 2 === d % 2;
  if (name === "pump") {
    const [u, v] = vectors[i];
    return i % 2 === d % 2 && x === cx + u / 2 && y === cy + v / 2;
  }
  if (name === "storage-tank") {
    // Each of the two diagonally opposite corners presents two sockets.
    return (x - cx) * (y - cy) === (d % 2 ? -1 : 1);
  }
  return true;
}

function connected(e, next, i, x, y) {
  if (!next || !pipeFace(next.mark, (i + 2) % 4, x, y)) return false;
  if (e.mark[5] === "pump" && next.mark[5] === "pump" && direction(e.mark) !== direction(next.mark))
    return false;
  if (e.family === "heat") return next.family === "heat";
  if (next.family !== "pipe" && next.mark[5] !== "ee-infinity-pipe") return false;
  return !e.flow.length || !next.flow.length || e.flow.some((item) => next.flow.includes(item));
}

// External socket coordinates name the pipe tile, with the normal pointing out of the building.
function contacts(plan) {
  const sockets = [];
  const byTile = new Map();
  const mouths = new Map();
  const relay = plan.bidirectional_ports && new Set(plan.bidirectional_ports);
  function add(x, y, d, item, inlet, port) {
    const i = d / 4;
    const [u, v] = vectors[i];
    const e = plan.get(x, y);
    const host = plan.get(x - u, y - v);
    const back = (i + 2) % 4;
    if (!e || !host || !pipeFace(e.mark, back, x, y)) return;
    let sign = 0;
    if (item) {
      if (host.family !== "machine") return;
      if (e.family === "machine" && host !== e) {
        const px = x - 0.5 * u;
        const py = y - 0.5 * v;
        const key = [px, py, item].join(",");
        const opposite = mouths.get(key);
        if (opposite?.i === back) {
          if (opposite.inlet === inlet && relay && (!relay.has(port) || !relay.has(opposite.port))) return;
          const sign = opposite.inlet === inlet ? 0 : inlet ? -1 : 1;
          sockets.push({ e, host, px, py, u, v, item, sign, direct: true });
          mouths.delete(key);
        } else mouths.set(key, { i, inlet, port });
        return;
      }
      if (e.family !== "pipe" && e.mark[5] !== "ee-infinity-pipe") return;
      if (e.flow.length && !e.flow.includes(item)) return;
      sign =
        typeof inlet === "boolean"
          ? inlet
            ? -1
            : 1
          : Number(host.flow.includes(item)) - Number(host.consumes.includes(item));
      if (e.mark[5] === "pump" && sign && direction(e.mark) !== (sign < 0 ? back : i)) return;
    } else if (e.family !== "heat" || host.family !== "tower") return;
    if (!byTile.has(e)) byTile.set(e, new Set());
    byTile.get(e).add(back);
    sockets.push({ e, host, item, px: x - 0.5 * u, py: y - 0.5 * v, u, v, sign });
  }
  for (const [i, [x, y, d, item, inlet]] of (plan.fluid_ports || []).entries()) add(x, y, d, item, inlet, i);
  for (const port of plan.heat_ports || []) add(...port);
  return { sockets, byTile };
}

function pipePath(plan, e, x, y, sockets) {
  const p = new Path2D();
  const ends = [];
  for (const [i, [u, v]] of vectors.entries()) {
    if (!pipeFace(e.mark, i, x, y)) continue;
    if (!sockets?.has(i) && !connected(e, plan.get(x + u, y + v), i, x + u, y + v)) continue;
    ends.push([x + 0.5 * u, y + 0.5 * v]);
  }
  if (ends.length === 2) {
    const [a, b] = ends;
    p.moveTo(...a);
    if (a[0] !== b[0] && a[1] !== b[1]) p.arcTo(x, y, ...b, 0.33);
    p.lineTo(...b);
  } else {
    for (const end of ends) {
      p.moveTo(x, y);
      p.lineTo(...end);
    }
    if (!ends.length) {
      p.moveTo(x - 0.07, y);
      p.lineTo(x + 0.07, y);
    }
  }
  return p;
}

function pumpPath(plan, e, sockets) {
  const [x, y] = e.mark;
  const d = direction(e.mark);
  const p = new Path2D();
  for (const i of [d, (d + 2) % 4]) {
    const [u, v] = vectors[i];
    const a = x + 1.5 * u;
    const b = y + 1.5 * v;
    if (!sockets?.has(i) && !connected(e, plan.get(a, b), i, a, b)) continue;
    p.moveTo(x + 0.5 * u, y + 0.5 * v);
    p.lineTo(x + u, y + v);
  }
  return p;
}

// A box can have several mouths. Only the faces with an actual connection
// participate in a path. A direct junction belongs to both adjacent hosts.
export function fluidBoxes(plan, sockets) {
  if (!plan.fluid_boxes?.length) return [];
  const key = (x, y, item) => [x, y, item].join(",");
  const live = new Map(sockets.filter(s => s.item).map(s => [key(s.px, s.py, s.item), s]));
  const boxes = [];
  for (const group of plan.fluid_boxes) {
    const used = [];
    for (const index of group) {
      const port = plan.fluid_ports[index];
      if (!port) continue;
      const [x, y, d, item] = port;
      const [u, v] = vectors[d / 4];
      const face = live.get(key(x - 0.5 * u, y - 0.5 * v, item));
      if (face) used.push(face);
    }
    if (used.length > 1) {
      boxes.push(used);
      for (const s of used) s.shared = true;
    }
  }
  return boxes;
}

export function buildTracks(plan) {
  const tracks = [];
  const { sockets, byTile } = contacts(plan);
  for (const e of plan.units) {
    const [x, y, w, h] = e.mark;
    if (e.family === "belt") {
      const p = new Path2D(),
        arrows = [];
      // Splitters span two tiles in the direction perpendicular to the belt.
      for (let u = x - (w - 1) / 2; u < x + w / 2; u++)
        for (let v = y - (h - 1) / 2; v < y + h / 2; v++) beltPath(plan, e, u, v, p, arrows);
      tracks.push({ e, p, arrows });
    } else if (e.mark[5] === "pump") {
      tracks.push({ e, p: pumpPath(plan, e, byTile.get(e)) });
    } else if (e.family === "pipe" || e.family === "heat") {
      if (w === 1 && h === 1) tracks.push({ e, p: pipePath(plan, e, x, y, byTile.get(e)) });
    }
  }
  return { tracks, sockets, boxes: fluidBoxes(plan, sockets) };
}

const tones = {
  belt: ["#c3cedb", "#465e77"],
  pipe: ["#70abe3", "#2b71ad"],
  heat: ["#eb893d", "#b75b23"],
  trace: ["#92b8ff", "#173f9e"],
};

function stroke(g, path, color, width) {
  g.strokeStyle = color;
  g.lineWidth = width;
  g.stroke(path);
}

function groupStrokes(plan, filter, active, scale, overview, colors) {
  if (plan.tracksFor !== filter || plan.trackColors !== colors) {
    const paths = new Map();
    for (const { e, p, arrows } of plan.tracks) {
      const type = overview && e.family === "belt" && e.mark[8] ? "underground" : e.family;
      const color = type === "pipe" && colors?.get(e.flow[0]);
      const key = (active(e) ? "+" : "-") + type + (color ? e.flow[0] : "");
      if (!paths.has(key)) paths.set(key, { body: new Path2D(), flow: new Path2D(), type, color });
      const { body, flow } = paths.get(key);
      body.addPath(p);
      if (!arrows || !scale || key[0] !== "+") continue;
      for (const [x, y, u, v] of arrows) {
        const h = scale * 0.58;
        flow.moveTo(x - h * u + scale * v, y - h * v - scale * u);
        flow.lineTo(x + h * u, y + h * v);
        flow.lineTo(x - h * u - scale * v, y - h * v + scale * u);
      }
    }
    plan.trackColors = colors;
    plan.tracksFor = filter;
    plan.paths = paths;
  }
  return plan.paths;
}

const overviewTones = {
  belt: "#bbcde0",
  underground: "#809ab6",
  heat: "#de671a",
};

export function drawTracks(g, plan, z, options, active, overview = false) {
  // A small chevron spans 0.41 tiles. Suppress subpixel marks even in detail mode.
  const scale = overview || z < 2.5 ? 0 : z < 10 ? 0.205 : 0.16;
  const paths = groupStrokes(
    plan,
    options.layer + "@" + options.trace + "@" + (overview ? "overview" : scale),
    active,
    scale,
    overview,
    options.fluidColors,
  );
  g.lineJoin = "round";
  for (const [id, { body, flow, type, color }] of paths) {
    const belt = type === "belt" || type === "underground";
    const highlight = id[0] === "+" && options.trace;
    g.globalAlpha = id[0] === "+" ? 1 : 0.14;
    g.lineCap = belt ? "butt" : "round";
    if (overview && type !== "pipe") {
      const fill = highlight ? tones.trace[0] : overviewTones[type];
      stroke(g, body, fill, belt ? thumbnailBeltWidth : 0.36);
      continue;
    }
    const [fill, ink] = highlight ? tones.trace : color || tones[type];
    stroke(g, body, fill, belt ? 0.78 : type === "heat" ? 0.26 : 0.48);
    if (belt && scale) {
      g.lineCap = "round";
      stroke(g, flow, ink, Math.max(0.034, Math.min(0.13, 1 / z)));
    }
  }
  g.lineCap = "butt";
  g.globalAlpha = 1;
}

const connectorDepth = 0.4;
const socketDepth = 0.28;

export function socketInset(direct) {
  return direct ? connectorDepth : socketDepth;
}

// Only an occupied socket gets a collar. At high zoom a triangle shows the fluid's travel.
export function drawSockets(g, plan, z, options, active, overview = false) {
  if (z < 3.5) return;
  g.save();
  g.lineCap = "butt";
  if (options.layer === "pipes" && plan.boxes?.length) {
    g.save();
    g.setLineDash([0.17, 0.13]);
    g.lineWidth = Math.max(0.095, 1.3 / z);
    for (const box of plan.boxes) {
      const first = box[0];
      const paint = options.fluidColors?.get(first.item) || tones.pipe;
      g.strokeStyle = options.trace === first.item ? tones.trace[1] : paint[1];
      g.globalAlpha = options.trace && options.trace !== first.item ? 0.14 : 0.85;
      g.beginPath();
      for (const face of box.slice(1)) {
        g.moveTo(first.px, first.py);
        g.lineTo(face.px, face.py);
      }
      g.stroke();
    }
    g.restore();
  }
  for (const { e, host, px, py, u, v, sign, item, direct, shared } of plan.sockets) {
    if (overview && !item) continue;
    const match = options.trace ? item === options.trace : active(e) || active(host);
    g.globalAlpha = match ? 1 : 0.16;
    g.save();
    g.translate(px, py);
    g.rotate(Math.atan2(v, u));
    const arrow = !overview && z >= 10 && sign && !(shared && options.layer === "pipes");
    const paint = item ? options.fluidColors?.get(item) || tones.pipe : tones.heat;
    g.strokeStyle = match && options.trace ? tones.trace[1] : paint[1];
    if (direct) {
      const edge = g.strokeStyle;
      g.beginPath();
      g.moveTo(-connectorDepth, 0);
      g.lineTo(connectorDepth, 0);
      g.lineWidth = 0.51;
      g.stroke();
      g.strokeStyle = match && options.trace ? tones.trace[0] : paint[0];
      g.lineWidth = 0.32;
      g.stroke();
      g.strokeStyle = edge;
      if (!arrow) {
        g.restore();
        continue;
      }
    }
    g.lineWidth = arrow ? 2 * socketDepth : Math.min(0.38, Math.max(0.18, 1.7 / z));
    g.beginPath();
    g.moveTo(0, -0.34);
    g.lineTo(0, 0.34);
    g.stroke();
    if (arrow) {
      g.fillStyle = "#ffffff";
      g.beginPath();
      g.moveTo(sign * 0.17, 0);
      g.lineTo(-sign * 0.13, -0.195);
      g.lineTo(-sign * 0.13, 0.195);
      g.closePath();
      g.fill();
    }
    g.restore();
  }
  g.restore();
}

export function drawJunction(g, e, selected, z, colors) {
  const [x, y, w, h, , name, , , end] = e.mark;
  if (name === "pipe" || name === "heat-pipe" || name.endsWith("transport-belt")) return;
  const color = e.family === "pipe" && colors?.get(e.flow[0]);
  const [fill, ink] = selected ? tones.trace : color || tones[e.family];
  g.save();
  g.translate(x, y);
  g.rotate(((direction(e.mark) - 1) * Math.PI) / 2);
  g.fillStyle = ink;
  if (name.endsWith("splitter")) {
    // In local coordinates the two belt arrows are centered at y = ±0.5.
    const pen = Math.max(0.022, Math.min(0.12, 1.2 / z));
    g.strokeStyle = selected ? ink : e.edge;
    g.lineWidth = pen;
    g.strokeRect(-0.49 + pen / 2, -0.99 + pen / 2, 0.98 - pen, 1.98 - pen);
    g.fillRect(-0.46, -0.065, 0.92, 0.13);
    if (z >= 8) g.fillRect(-0.12, -0.14, 0.24, 0.28);
  } else if (name === "pipe-to-ground" || end) {
    const fluid = name === "pipe-to-ground";
    if (end === "input") g.rotate(Math.PI);
    const depth = fluid ? 0.32 : 0.45;
    if (fluid) {
      g.fillStyle = fill;
      g.fillRect(-0.34, -0.24, 0.35, 0.48);
      g.fillStyle = ink;
    }
    g.fillRect(-0.42, -depth, 0.16, 2 * depth);
    g.fillRect(-0.42, -depth, 0.39, 0.09);
    g.fillRect(-0.42, depth - 0.09, 0.39, 0.09);
  } else {
    g.fillStyle = fill;
    g.fillRect(-w / 2 + 0.04, -h / 2 + 0.04, w - 0.08, h - 0.08);
  }
  g.restore();
}

export function drawWires(g, wires, z) {
  for (const [x, y, u, v, kind] of wires) {
    const bend = Math.min(0.8, Math.hypot(u - x, v - y) * 0.05);
    const c = kind === 5 ? "#bd601dce" : kind === 1 ? "#d8454e" : "#00885e";
    g.beginPath();
    g.moveTo(x, y);
    g.quadraticCurveTo((x + u) / 2, (y + v) / 2 + bend, u, v);
    g.strokeStyle = c;
    g.lineWidth = Math.max(1.25 / z, 0.065);
    g.stroke();
  }
}
