import { $, button, element, layoutWarning, number, save, showDialog } from "./controls.js";
import { bestMetric, hasDeficit } from "./progress.js";

const fmt = (n) => Number.isFinite(n) ? number.format(n) : "—";
const percent = (n) => Number.isFinite(n) ? fmt(Math.round(n * 1000) / 10) + "%" : "—";

// Restored drawings can lack a search signature. Group matching measurements
// on their card until a candidate carries its own renderable geometry.
function repeatsReference(row, sample) {
  if (!row?.reference || Boolean(row.deficit) !== Boolean(sample.deficit)
      || Boolean(row.relaxed) !== Boolean(sample.relaxed)) return false;
  const m = sample.metrics ?? {};
  if (!["depth", "interface_width", "area", "non_routing_occupancy", "machine_occupancy",
    "belt_tiles", "pipe_tiles", "machines", "arms", "splitters"].every((key) => Number.isFinite(m[key])))
    return false;
  return Object.entries(m).every(([key, value]) => !Number.isFinite(value)
    || Math.abs(row.metrics[key] - value) <= 1e-9 * Math.max(1, Math.abs(value)));
}

// A candidate row outlives the worker that evaluated it. Keep the scalar
// measurements independently of the much larger renderable entity arrays.
export function candidateArchive(capacity = 20, imageLimit = 3) {
  // The original and the selected layout each own a slot.
  capacity = Math.max(2, Math.trunc(capacity));
  const rows = new Map();
  let sequence = 0;
  let leader = null;

  function add(sample, time, layout, reference = false) {
    const key = sample.signature;
    if (!key) return;
    const prior = rows.get(key);
    if (!prior && !layout && !reference && repeatsReference(rows.get("original"), sample)) return;
    const row = prior ?? { number: reference ? 0 : ++sequence, time, reference };
    if (!prior || !reference) {
      const scalars = Object.fromEntries(Object.entries(sample.metrics ?? {})
        .filter(([, value]) => Number.isFinite(value)));
      Object.assign(row, sample, { metrics: { ...prior?.metrics, ...scalars } });
    }
    if (layout) {
      row.layout = layout;
      leader = key;
    }
    rows.set(key, row);

    while (rows.size > capacity) {
      const id = [...rows.keys()].find((k) => k !== leader && !rows.get(k).reference);
      if (id === undefined) break;
      rows.delete(id);
    }
    let images = 0;
    let entities = 0;
    for (const entry of entries()) {
      if (!entry.layout) continue;
      images++;
      entities += entry.layout.layout?.entities?.length ?? 0;
      if (entry.signature !== leader && (images > imageLimit || entities > 16000)) delete entry.layout;
    }
  }

  function entries() {
    const all = [...rows.values()].reverse();
    if (!leader) return all;
    return [rows.get(leader), ...all.filter((r) => r.signature !== leader)];
  }

  return {
    add,
    entries,
    get size() { return rows.size; },
    get leader() { return leader; },
    get count() { return sequence; },
    clear() {
      rows.clear();
      leader = null;
      sequence = 0;
    },
  };
}

export function candidatePanel(draw, bounds = []) {
  const archive = candidateArchive();
  const dialog = $("candidate-dialog");
  const list = $("candidate-list");
  const trigger = $("search-candidates");
  const refresh = $("candidate-refresh");
  let config, version = 0, rendered = 0, frame;

  function card(row, best) {
    const m = row.metrics;
    const selected = row.signature === archive.leader;
    const item = element("article", "candidate-card");
    const header = element("div", "candidate-heading");
    const name = row.reference ? "原图" : "#" + row.number;
    const tag = row.deficit ? (m.foreign_contacts > 0 || m.lane_collisions > 0 ? "线路冲突" : "供料不足")
      : selected ? (row.reference ? "保留" : "当前最佳") : row.relaxed ? "近似解" : row.layout ? "可用" : "已接通";
    const flag = element("span", "candidate-tag", tag);
    item.dataset.status = row.deficit ? "deficit" : selected ? "best" : row.relaxed ? "relaxed" : "";
    header.append(
      element("span", "candidate-id", name),
      element("strong", "", fmt(m.depth) + " × " + fmt(m.interface_width)),
      flag,
    );
    if (row.relaxed && selected) header.append(element("span", "candidate-caveat", "超限"));
    if (!row.reference) header.append(element("time", "", fmt(Math.round(row.time / 100) / 10) + " 秒"));
    item.append(header);
    const metrics = element("dl");
    const metric = (name, value) => {
      const pair = element("div");
      pair.append(element("dt", "", name), element("dd", "", value));
      metrics.append(pair);
    };
    metric("面积", fmt(m.area));
    metric("非管带占比", percent(m.non_routing_occupancy));
    metric("生产占比", percent(m.machine_occupancy));
    metric("带长", fmt(m.belt_tiles));
    metric("管长", fmt(m.pipe_tiles));
    if (m.thermal_tiles > 0 && !Number.isFinite(m.connected_supply))
      metric("供热占地", fmt(m.thermal_tiles));
    else metric("供料估算", percent(m.connected_supply));
    metric("生产机器", fmt(m.machines));
    metric("机械臂", fmt(m.arms));
    metric("分流器", fmt(m.splitters));
    item.append(metrics);
    const line = element("div", "candidate-score");
    const score = bestMetric(config, m);
    if (score && !["面积", "非管带占地率", "生产建筑占地率"].includes(score.label))
      line.append(element("span", "", score.label + " " + score.text));
    if (!selected && best?.area > 0 && Number.isFinite(m.area)) {
      const delta = m.area - best.area;
      line.append(element("span", "", delta === 0 ? "与当前图等大"
        : "比当前图" + (delta > 0 ? "大 " : "小 ") + fmt(Math.abs(delta)) + " 格"));
    }
    if (Number.isFinite(m.pattern_score) && score?.label !== "排布规律度")
      line.append(element("span", "", "规律度 " + fmt(Math.round(m.pattern_score * 10) / 10)));
    if (m.thermal_tiles > 0 && Number.isFinite(m.connected_supply))
      line.append(element("span", "", "供热占地 " + fmt(m.thermal_tiles) + " 格"));
    if (m.perimeter_tower_tiles > 0)
      line.append(element("span", "", "供热塔占外框 " + fmt(m.perimeter_tower_tiles) + " 格"));
    if (line.childElementCount) item.append(line);
    if (row.violations?.length)
      item.append(element("div", "candidate-limits", layoutWarning(row.violations, bounds, true)));
    if (row.layout) {
      const value = row.layout;
      const code = value.construction_blueprint || value.blueprint;
      const details = element("details", "candidate-picture");
      const canvas = element("canvas");
      canvas.setAttribute("aria-label", name + " 布局缩略图");
      details.append(element("summary", "", "查看布局"), canvas);
      details.ontoggle = () => {
        if (!details.open || canvas.dataset.ready) return;
        canvas.width = Math.round(canvas.clientWidth * Math.min(window.devicePixelRatio || 1, 2));
        canvas.height = Math.round(canvas.width * 0.62);
        draw(canvas, value);
        canvas.dataset.ready = "true";
      };
      const buttons = element("div", "candidate-actions");
      const copy = button("复制" + name, "", value.construction_blueprint ? "复制施工图" : "复制蓝图串");
      copy.onclick = async () => {
        try {
          await navigator.clipboard.writeText(code);
          copy.textContent = "已复制";
        } catch {
          $("exchange-text").value = code;
          showDialog("exchange");
          $("exchange-text").select();
        }
      };
      const download = button("下载" + name, "save", "下载");
      download.onclick = () => save(new Blob([code], { type: "text/plain" }), "factorithm-" + name + ".txt");
      buttons.append(copy, download);
      details.append(buttons);
      item.append(details);
    }
    return item;
  }

  function render() {
    const rows = archive.entries();
    const best = archive.leader && rows[0].metrics;
    list.replaceChildren(...rows.map((row) => card(row, best)));
    const original = rows.some((row) => row.reference);
    const count = archive.count + Number(original);
    $("candidate-caption").textContent = "共 " + fmt(count) + " 组" +
      (count > archive.size ? " · 展示 " + fmt(archive.size) + " 组" : original ? " · 含原图" : "");
    refresh.hidden = true;
    rendered = version;
  }

  function change() {
    version++;
    trigger.hidden = !archive.size;
    $("candidate-count").textContent = fmt(archive.size);
    if (!dialog.open || frame) return;
    frame = requestAnimationFrame(() => {
      frame = null;
      if (!dialog.open || rendered === version) return;
      if (list.querySelector("details[open]") || dialog.scrollTop > 8 || list.contains(document.activeElement)) {
        refresh.hidden = false;
      } else render();
    });
  }

  trigger.onclick = () => {
    render();
    showDialog(dialog.id);
    dialog.scrollTop = 0;
  };
  $("close-candidates").onclick = () => dialog.close();
  refresh.onclick = () => {
    render();
    dialog.scrollTop = 0;
  };
  dialog.addEventListener("close", () => list.replaceChildren());

  return {
    reset(job, reference) {
      archive.clear();
      config = job;
      if (reference) {
        archive.add({
          signature: reference.search.signature ?? "original",
          metrics: reference.metrics,
          relaxed: Boolean(reference.search.violations?.length),
          violations: reference.search.violations,
          deficit: hasDeficit(reference.metrics),
        }, 0, reference, true);
      }
      change();
    },
    update(state, time) {
      if (state.candidate) {
        archive.add(state.candidate, time);
        change();
      }
      const layout = state.layout ?? state.preview;
      if (layout) {
        const m = layout.metrics;
        const signature = layout.search?.signature ?? state.winner ?? (state.retained ? "original" : null);
        if (signature) {
          archive.add({
            signature,
            metrics: state.retained ? m : { ...m, balanced: state.best_metrics?.balanced ?? m.balanced },
            relaxed: Boolean(layout.search?.violations?.length),
            violations: layout.search?.violations,
            deficit: hasDeficit(m),
          }, time, layout);
          change();
        }
      }
    },
  };
}
