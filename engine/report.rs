//! Exchange strings, neutral preview geometry, and comparable body metrics.

use crate::board::*;
use crate::catalog::{data, label, Map, Rates};
use crate::exchange;
use crate::plan::{Answer, Job, Plan};
use serde_json::{json, Value};
use std::sync::OnceLock;

mod description;
pub(crate) mod detour;
pub(crate) mod physical;

pub(crate) fn cost(bill: &Map<usize>, overrides: &Rates) -> (f64, Rates) {
    static PRICES: OnceLock<Map<Rates>> = OnceLock::new();
    let prices = PRICES
        .get_or_init(|| serde_json::from_str(include_str!("../resources/prices.json")).unwrap());
    let mut totals = Rates::new();
    for (key, &n) in bill {
        let (name, quality) = key.split_once('@').unwrap();
        let unit = overrides
            .get(name)
            .or_else(|| prices["unit"].get(name))
            .copied()
            .unwrap_or(1.);
        let price = overrides
            .get(key)
            .copied()
            .unwrap_or_else(|| unit * prices["quality"].get(quality).copied().unwrap_or(1.));
        let group = if name.ends_with("-module") || name.contains("-module-") {
            "modules"
        } else if name == BEACON || data().machines.contains_key(name) {
            "production"
        } else if name.ends_with("inserter") {
            "arms"
        } else {
            "infrastructure"
        };
        *totals.entry(group.into()).or_default() += price * n as f64;
    }
    let round = |x: f64| (x * 1e4).round() / 1e4;
    let index = round(totals.values().sum());
    for v in totals.values_mut() {
        *v = round(*v);
    }
    (index, totals)
}

/// Return the top-left tile and extent of a largest empty rectangle.
pub(crate) fn largest_void(b: &Board, start: P, end: P) -> (P, P) {
    let n = (end.0 - start.0) as usize;
    let mut best = (start, P::default());
    let mut heights = vec![0; n + 1];
    for y in start.1..end.1 {
        let mut stack = Vec::<usize>::new();
        for i in 0..=n {
            if i < n {
                let p = P(start.0 + i as i32, y);
                heights[i] = if b.get(p).is_some_and(|e| !e.external() && e.name != POWER) {
                    0
                } else {
                    heights[i] + 1
                };
            }
            while stack.last().is_some_and(|&j| heights[j] > heights[i]) {
                let top = stack.pop().unwrap();
                let left = stack.last().map_or(0, |k| k + 1);
                let size = P((i - left) as i32, heights[top]);
                if size.area() > best.1.area() {
                    best = (P(start.0 + left as i32, y + 1 - size.1), size);
                }
            }
            stack.push(i);
        }
    }
    best
}

pub fn metrics(b: &Board) -> Value {
    body(b, &Rates::new(), false)
}

pub(crate) fn estimate(b: &Board, job: &Job, plan: &Plan, heating: &Value) -> Value {
    let mut m = body(b, &job.build_prices, plan.surface == "space-platform");
    let inputs = description::inputs(plan, heating);
    let index = inputs
        .iter()
        .map(|(k, q)| q * crate::plan::input_price(job, k))
        .sum::<f64>();
    let minimum = inputs
        .iter()
        .filter(|(k, _)| !data().is_fluid(k))
        .map(|(k, q)| {
            (q / plan.belts.input.rate(data(), k) - crate::plan::EPS)
                .ceil()
                .max(1.) as u64
        })
        .sum::<u64>();
    m["input_belt_minimum"] = json!(minimum);
    m["input_index"] = json!(index);
    m
}

pub(crate) fn body(b: &Board, prices: &Rates, platform: bool) -> Value {
    let machine = |e: &Entity| !e.recipe.is_empty() || data().machines.contains_key(&e.name);
    let (mut lo, mut hi) = (P(i32::MAX, i32::MAX), P(i32::MIN, i32::MIN));
    let mut used = 0;
    let mut counts = Map::<usize>::new();
    let mut bill = Map::<usize>::new();
    let mut machines = 0;
    let mut machine_tiles = 0;
    let mut direct = 0;
    for e in b
        .entities
        .iter()
        .filter(|e| !e.external() && e.name != POWER)
    {
        *counts.entry(e.name.clone()).or_default() += 1;
        let quality = e.attrs["quality"].as_str().unwrap_or("normal");
        *bill.entry(format!("{}@{quality}", e.name)).or_default() += 1;
        if let Some(items) = e.attrs["items"].as_array() {
            for t in items {
                let Some(k) = t["id"]["name"].as_str() else {
                    continue;
                };
                if data().thermal.fuels.contains_key(k) {
                    continue;
                }
                let q = t["id"]["quality"].as_str().unwrap_or("normal");
                *bill.entry(format!("{k}@{q}")).or_default() += t["items"]["in_inventory"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|v| v["count"].as_u64().unwrap_or(1) as usize)
                    .sum::<usize>();
            }
        }
        if machine(e) {
            machines += 1;
            machine_tiles += e.size.area();
        }
        if e.name.ends_with("inserter")
            && [-1, 1].iter().all(|&n| {
                b.get(e.pos.step(
                    e.d,
                    if e.name == "long-handed-inserter" {
                        n * 2
                    } else {
                        n
                    },
                ))
                .is_some_and(machine)
            })
        {
            direct += 1;
        }
        for P(x, y) in e.tiles() {
            used += 1;
            lo = P(lo.0.min(x), lo.1.min(y));
            hi = P(hi.0.max(x + 1), hi.1.max(y + 1));
        }
    }
    let size = hi - lo;
    let count = |kind: &str| counts.get(kind).copied().unwrap_or_default();
    let total = |suffix: &str| {
        counts
            .iter()
            .filter_map(|(k, &n)| k.ends_with(suffix).then_some(n))
            .sum::<usize>()
    };
    let external = b
        .ports
        .iter()
        .filter(|(_, k, out)| !*out && !data().is_fluid(k))
        .count();
    let mut diagonal = 0;
    for &[i, k, j, _] in &b.wires {
        let (a, z) = (b.entities[i - 1].pos, b.entities[j - 1].pos);
        if k == 5 && a.0 != z.0 && a.1 != z.1 {
            diagonal += 1;
        }
    }
    let (cost_index, breakdown) = cost(&bill, prices);
    let mut m = json!({"width":size.0,"depth":size.0,"height":size.1,"interface_width":size.1,"area":size.area(),
        "aspect_ratio":size.0.max(size.1)as f64/size.0.min(size.1)as f64,
        "used":used,"empty_tiles":size.area()-used,"occupancy":used as f64/size.area()as f64,
        "machine_tiles":machine_tiles,"machine_occupancy":machine_tiles as f64/size.area().max(1) as f64,
        "used_fraction":used as f64/size.area()as f64,"largest_void":largest_void(b,lo,hi).1.area(),
        "arms":total("inserter"),"machines":machines,"beacons":count(BEACON),"roboports":count("roboport"),
        "splitters":total("splitter"),"surface_belts":total("transport-belt"),"underground_pairs":b.tunnels.iter().filter(|t| t.layer != 3).count(),
        "underground_ends":total("underground-belt"),"belt_entities":total("belt")+total("splitter"),
        "pipe_entities":count("pipe")+count("pipe-to-ground"),"heat_sources":count(TOWER),"heat_pipes":count(HEAT),
        "regularity":crate::regularity::from_board(b),
        "diagonal_wires":diagonal,"input_belts":external,"direct":direct,"entities":counts.values().sum::<usize>(),
        "counts":counts,"bill":bill,"cost_index":cost_index,"cost_breakdown":breakdown});
    let (pairs, loose) = crate::regularity::output_arms(b);
    m["output_arm_pairs"] = json!(pairs);
    m["unpaired_output_arms"] = json!(loose);
    for key in ["arm_pairs", "unpaired_arms"] {
        m[key] = m["regularity"][key].clone();
    }
    physical::extend(b, lo, hi, &mut m, platform);
    // Each visible change is counted once. Straight extensions have zero
    // marginal benefit. Long rows retain their separate alignment score.
    let changes = [
        "belt_turns",
        "inline_merges",
        "opposed_merges",
        "lane_filters",
        "splitters",
        "underground_pairs",
    ]
    .iter()
    .map(|&k| m[k].as_u64().unwrap_or_default())
    .sum::<u64>();
    m["belt_changes"] = json!(changes);
    let lines = ["machine_lines", "beacon_lines"]
        .iter()
        .map(|&k| m["regularity"][k].as_u64().unwrap())
        .sum::<u64>();
    m["layout_complexity"] = json!(changes + lines);
    for key in [
        "machine_run_score",
        "arm_run_score",
        "longest_machine_run",
        "longest_arm_run",
    ] {
        m[key] = m["regularity"][key].clone();
    }
    let scores = [
        ("beacons", "beacon_run_score"),
        ("machines", "machine_run_score"),
        ("arms", "arm_run_score"),
    ];
    let mut total = 0;
    let mut aligned = 0.;
    for (count, score) in scores {
        let n = m[count].as_i64().unwrap_or(0);
        let sum = m[score].as_i64().unwrap_or(0);
        total += sum;
        if n > 0 {
            aligned += (sum - n) as f64 / n as f64;
        }
    }
    m["row_score"] = json!(total);
    // Count the mean number of aligned neighbors separately in each family.
    // This removes the point each isolated entity contributes to its raw score.
    m["alignment"] = json!(
        aligned
            - (2. * m["beacon_stagger"].as_f64().unwrap_or_default()
                + m["double_beacon_score"].as_f64().unwrap_or_default())
                / m["beacons"].as_f64().unwrap_or_default().max(1.)
    );
    m
}

#[derive(Clone)]
pub struct Candidate {
    /// Coordinates on the routed floor before the final run exchanges.
    /// The next compaction pass needs its original obstacle constraints.
    pub compaction_sites: Option<Vec<[i32; 2]>>,
    pub b: Board,
    pub metrics: Value,
    pub heating: Value,
    pub trial: usize,
    pub rounds: usize,
    pub loads: Value,
    pub replay: Value,
}

impl Candidate {
    /// Geometry search uses the full targets to decide whether to try
    /// another cut, row count or orientation.
    pub fn check(&self, job: &Job, plan: &Plan) -> Answer<()> {
        self.check_with(job, plan, false)
    }

    /// Only admission to the result set may relax numeric layout targets.
    pub fn admit(&self, job: &Job, plan: &Plan) -> Answer<()> {
        self.check_with(job, plan, job.best_effort)
    }

    fn check_with(&self, job: &Job, plan: &Plan, soft: bool) -> Answer<()> {
        if let Some(p) = crate::fabric::access::curved_meter(&self.b) {
            return Err(format!("出口计量带必须为直线，位置 {p:?}"));
        }
        if job.recycle_overflow && !self.b.ports.is_empty() {
            crate::import::check_edges(&self.b)?;
            for e in self.b.entities.iter().filter(|e| e.name == "recycler") {
                let p = crate::recovery::ejection(e.pos, e.d);
                if !self.b.get(p).is_some_and(|t| {
                    matches!(t.name.as_str(), "recycler" | "steel-chest")
                        || crate::recovery::belt_drop(t, e.d)
                }) {
                    return Err(format!("回收机出料落点无效 · {p:?}"));
                }
            }
        }
        let m = &self.metrics;
        if let Some(k) = self.heating["fuel"]
            .as_str()
            .filter(|_| self.heating["self_fueled"] != true)
        {
            let use_s = plan.inputs_s.get(k).copied().unwrap_or_default()
                + self.heating["fuel_per_s"].as_f64().unwrap();
            if job
                .input_limits_s
                .get(k)
                .is_some_and(|&limit| use_s > limit + crate::plan::EPS)
            {
                return Err(format!("{} 供热需求超出输入上限", label(k)));
            }
        }
        for (key, val) in &job.constraints {
            if key == "heat_network" {
                if !self.heating.is_null() {
                    if self.heating["networks"] != 1 {
                        return Err("供热塔没有全部接通".into());
                    }
                    if val == "stackable"
                        && self.heating["edge_columns"]
                            .as_array()
                            .is_none_or(Vec::is_empty)
                    {
                        return Err("热网上下接口没有对齐".into());
                    }
                }
                continue;
            }
            if key == "construction" || key == "minimum_input_belts" || key == "switches" {
                continue;
            }
            let (op, k) = key
                .split_once('_')
                .ok_or_else(|| format!("未知约束 {key}"))?;
            let limit = val.as_f64().ok_or_else(|| format!("{key} 需要数值"))?;
            let got = m[column(k)]
                .as_f64()
                .ok_or_else(|| format!("无法估计指标 {k}"))?;
            if soft {
                continue;
            }
            match op {
                "max" if got <= limit => (),
                "min" if got >= limit => (),
                "max" | "min" => {
                    return Err(match k {
                        "occupancy" | "machine_occupancy" => format!(
                            "{} {:.1}% 未达到要求的 {:.1}%",
                            if k == "machine_occupancy" {
                                "生产建筑占地率"
                            } else {
                                "地面利用率"
                            },
                            got * 100.,
                            limit * 100.
                        ),
                        "area" => format!("占地面积无法满足 {limit} 格的上限"),
                        "depth" | "width" => format!("工厂进深无法满足 {limit} 格的上限"),
                        "interface_width" | "height" => {
                            format!("接口边长无法满足 {limit} 格的上限")
                        }
                        _ => format!("布局约束 {key} 要求 {limit}，当前 {got:.2}"),
                    })
                }
                _ => return Err(format!("未知约束 {key}")),
            }
        }
        if soft {
            return Ok(());
        }
        for (key, limit) in [
            ("height", job.max_interface.map(|x| x as usize)),
            ("width", job.max_depth.map(|x| x as usize)),
            ("arms", job.max_arms),
            ("entities", job.max_entities),
        ] {
            if let Some(v) = limit {
                if m[key].as_f64().unwrap() > v as f64 {
                    return Err(format!("{key} 超出 {v} 的上限"));
                }
            }
        }
        if job
            .max_cost
            .is_some_and(|cap| m["cost_index"].as_f64().is_some_and(|cost| cost > cap))
        {
            return Err("造价超过限制".into());
        }
        Ok(())
    }
}

pub(crate) fn column(key: &str) -> &str {
    match key {
        "cost" => "cost_index",
        "inputs" => "input_index",
        "wiring" => "routing_tiles",
        "belts" => "belt_tiles",
        "pipes" => "pipe_tiles",
        "underground" => "underground_pairs",
        "shared_rows" => "across_rows",
        _ => key,
    }
}

pub(crate) fn score(m: &Value, key: &str) -> Answer<f64> {
    let n = |k: &str| m[k].as_f64().unwrap_or_default();
    Ok(match key {
        "balanced" => {
            let base =
                n("area") + 30. * n("arms") + 0.009 * n("cost_index") + 4. * n("underground_pairs");
            let mean = n("alignment");
            // Keep the discount linear up to ten equivalent neighbors per
            // entity. Longer lines can save at most 20% of the base.
            let reward = if mean <= 10. { mean } else { 20. - 100. / mean };
            base * (1. - 0.01 * reward)
        }
        "used_fraction" | "occupancy" | "machine_occupancy" | "direct" | "shared_rows"
        | "across_rows" | "beacon_joins" | "beacon_run_score" | "machine_run_score"
        | "arm_run_score" | "row_score" | "alignment" => -n(column(key)),
        _ => m[column(key)]
            .as_f64()
            .ok_or_else(|| format!("未知优化指标 {key}"))?,
    })
}

impl Candidate {
    pub fn report(&self, p: &Plan, attempts: usize, solved: usize) -> Value {
        let b = &self.b;
        let icons = p
            .outputs_s
            .keys()
            .take(4)
            .enumerate()
            .map(|(i, k)| {
                let kind = if data().is_fluid(k) { "fluid" } else { "item" };
                json!({"index":i+1,"signal":{"type":kind,"name":k}})
            })
            .collect::<Vec<_>>();
        let title = p
            .outputs_s
            .keys()
            .map(|s| label(s))
            .collect::<Vec<_>>()
            .join(" · ");
        let entities = b
            .entities
            .iter()
            .enumerate()
            .map(|(i, e)| e.serialized(i))
            .collect::<Vec<_>>();
        let version = (2u64 << 48) | (1u64 << 32) | (25u64 << 16) | 10u64;
        let inputs = description::inputs(p, &self.heating);
        let ports = ports(b);
        let stock = crate::catalyst::initial_stock(b);
        let description = description::usage(p, &inputs, &ports, &self.heating, stock.as_ref());
        let blueprint = {
            // Move the full entity array into the exchange document and
            // release it before allocating another array for the preview.
            let mut doc = json!({"blueprint":{"item":"blueprint","version":version,
                "label":title,"description":description,"entities":null,"wires":b.wires,"icons":icons}});
            doc["blueprint"]["entities"] = Value::Array(entities);
            exchange::encode(&doc)
        };
        let fluids = b
            .pipes
            .iter()
            .flat_map(|(k, ps)| ps.iter().map(move |q| json!([q.0, q.1, k])))
            .collect::<Vec<_>>();
        let mut search =
            json!({"trial":self.trial,"rounds":self.rounds,"attempts":attempts,"solved":solved});
        if let Some(round) = self.replay.get("unrestricted_trial") {
            search["unrestricted_trial"] = round.clone();
            if let Some(key) = self.replay.get("retained_bound") {
                search["retained_bound"] = key.clone();
            }
        } else if !self.replay.is_null() {
            search["replay"] = self.replay.clone();
        }
        let mut result = json!({"blueprint":blueprint,"guards":crate::switching::guards(b),"recyclers":crate::recovery::probes(b),"layout":null,
          "ports":ports,"metrics":self.metrics,"heating":self.heating,"inputs_s":inputs,"outputs_s":p.outputs_s,"recycle_s":p.recycle_s,
          "surface":p.surface,"quality":p.quality,"modules":p.modules,"belts":p.belts,"verified":false,"processes":p.processes,"levels":p.levels,"loads":self.loads,
          "pipes":fluids,"search":search,"generator_version":crate::GENERATOR_VERSION});
        if let Some(level) = p.inserter_capacity_level {
            result["inserter_capacity_level"] = json!(level);
            result["belt_stack_size"] = json!(p.belt_stack_size);
        }
        if let Some(stock) = stock {
            result["initial_stock"] = stock;
        }
        if p.processes.iter().any(|op| op.machine == "recycler") {
            let fixed = b
                .entities
                .iter()
                .filter(|e| e.name == "recycler" && !e.recipe.is_empty())
                .map(|e| {
                    let (x, y) = e.center();
                    json!({"x":x,"y":y,"recipe":e.recipe})
                })
                .collect::<Vec<_>>();
            let feed = p
                .processes
                .iter()
                .filter(|op| op.machine == "recycler")
                .flat_map(|op| op.inputs.keys())
                .find(|k| p.inputs_s.contains_key(*k));
            let mut recovery = crate::salvage::manifest([b], &p.recycle_s, true);
            recovery["feed"] = json!(feed);
            recovery["fixed"] = json!(fixed);
            recovery["expected_surplus_s"] = json!(p.recycle_s);
            result["recovery"] = recovery;
        }
        if !p.fluid_void_s.is_empty() {
            result["fluid_void_s"] = json!(p.fluid_void_s);
        }
        result["layout"] = preview(b);
        result
    }
}

fn module_slots(e: &Entity) -> Vec<(&str, &str, u64)> {
    let mut counts = std::collections::BTreeMap::new();
    for entry in e.attrs["items"].as_array().into_iter().flatten() {
        let Some(name) = entry["id"]["name"].as_str() else {
            continue;
        };
        if !(name.ends_with("-module") || name.contains("-module-")) {
            continue;
        }
        let grade = entry["id"]["quality"].as_str().unwrap_or("normal");
        for slot in entry["items"]["in_inventory"]
            .as_array()
            .into_iter()
            .flatten()
        {
            let count = slot["count"].as_u64().unwrap_or(1);
            let total = counts.entry((name, grade)).or_insert(0_u64);
            *total = total.saturating_add(count);
        }
    }
    counts
        .into_iter()
        .map(|((name, grade), n)| (name, grade, n))
        .collect()
}

pub(crate) fn preview(b: &Board) -> Value {
    let (lo, hi) = b.bounds();
    let preview = b
        .entities
        .iter()
        .map(|e| {
            let (x, y) = e.center();
            let kind = if e.attrs["infinity_settings"]["mode"] == "at-most" {
                "input"
            } else {
                e.attrs["type"].as_str().unwrap_or_default()
            };
            let mut mark = json!([
                x - lo.0 as f64,
                y - lo.1 as f64,
                e.size.0,
                e.size.1,
                e.d * 4,
                e.name,
                e.recipe,
                e.color(),
                kind,
                e.attrs["quality"].as_str().unwrap_or("normal"),
                e.cargo
            ]);
            if e.attrs.get("items").is_some() {
                mark.as_array_mut().unwrap().push(json!(module_slots(e)));
            }
            mark
        })
        .collect::<Vec<_>>();
    let links = b
        .tunnels
        .iter()
        .map(|t| {
            let (a, z) = (t.a - lo, t.b - lo);
            json!([
                a.0 as f64 + 0.5,
                a.1 as f64 + 0.5,
                z.0 as f64 + 0.5,
                z.1 as f64 + 0.5,
                u8::from(t.layer == 3)
            ])
        })
        .collect::<Vec<_>>();
    let mut faces = Vec::new();
    let mut heat_ports = Vec::new();
    for e in &b.entities {
        let P(x, y) = e.pos - lo;
        let socket = |dx, dy| ((x + dx) as f64 + 0.5, (y + dy) as f64 + 0.5);
        if e.name == TOWER {
            for (dx, dy, dir) in crate::geometry::heating_sockets() {
                let (u, v) = socket(dx, dy);
                heat_ports.push(json!([u, v, dir * 4]));
            }
        } else if !e.recipe.is_empty() {
            let ports = e.sockets().unwrap_or_default();
            for port in ports {
                let (u, v) = socket(port.dx, port.dy);
                faces.push(json!([u, v, port.direction * 4, port.fluid, port.inlet]));
            }
        }
    }
    let wires = b
        .wires
        .iter()
        .map(|&[i, kind, j, _]| {
            let (x, y) = b.entities[i - 1].center();
            let (u, v) = b.entities[j - 1].center();
            json!([
                x - lo.0 as f64,
                y - lo.1 as f64,
                u - lo.0 as f64,
                v - lo.1 as f64,
                kind
            ])
        })
        .collect::<Vec<_>>();

    let mut layout = json!({"width":hi.0-lo.0,"height":hi.1-lo.1});
    layout["entities"] = Value::Array(preview);
    layout["links"] = Value::Array(links);
    layout["wires"] = Value::Array(wires);
    layout["fluid_ports"] = Value::Array(faces);
    layout["heat_ports"] = Value::Array(heat_ports);
    layout
}

pub(crate) fn ports(b: &Board) -> Vec<Value> {
    let (lo, _) = b.bounds();
    b.ports.iter().map(|(p,k,out)|{
        let mut port=json!({"x":(p.0-lo.0) as f64+0.5,"y":(p.1-lo.1) as f64+0.5,"item":k,"role":if *out{"output"}else{"input"}});
        if !out {
            if let Some(loader)=b.get(*p).filter(|e|e.name==LOAD){
                let layers=loader.attrs["belt_stack_size_override"].as_u64().unwrap_or(4);
                port["stack_limit"]=json!(layers.min(data().stack(k) as u64));
            }
        }
        port
    }).collect()
}

#[cfg(test)]
mod footprint {
    use super::*;

    #[test]
    fn only_production_geometry_contributes_to_machine_occupancy() -> Answer<()> {
        let mut b = Board::default();
        b.add("assembling-machine-2", P(1, 1), N, json!({}))?;
        b.add("oil-refinery", P(5, 2), E, json!({}))?;
        b.add(BEACON, P(9, 1), N, json!({}))?;
        b.add("inserter", P(0, 3), N, json!({}))?;
        b.add("medium-electric-pole", P(1, 3), N, json!({}))?;
        b.add("steel-chest", P(2, 3), N, json!({}))?;
        b.add("pipe", P(0, 4), N, json!({}))?;
        b.add(LOAD, P(-1, 4), E, json!({"type":"output"}))?;
        let base = metrics(&b);
        assert_eq!(base["area"], 55);
        assert_eq!(base["machine_tiles"], 34);
        assert_eq!(base["machine_occupancy"], json!(34. / 55.));
        b.belt(P(1, 4), E)?;
        let wire = metrics(&b);
        assert_eq!(wire["machine_occupancy"], base["machine_occupancy"]);
        assert_ne!(wire["occupancy"], base["occupancy"]);
        b.belt(P(11, 4), E)?;
        let wider = metrics(&b);
        assert!(score(&base, "machine_occupancy")? < score(&wider, "machine_occupancy")?);
        Ok(())
    }
}
