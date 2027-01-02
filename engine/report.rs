//! Exchange strings, neutral preview geometry, and comparable body metrics.

use crate::board::*;
use crate::catalog::{data, label, Map, Rates};
use crate::exchange;
use crate::plan::{Answer, Job, Plan};
use serde_json::{json, Value};
use std::sync::OnceLock;

mod description;
pub(crate) mod density;
mod construction;
pub(crate) mod detour;
pub(crate) mod hull;
pub(crate) mod physical;
mod spacing;
mod edge;
pub(crate) mod proximity;
pub(crate) mod pattern;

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
    rectangle(start,end, |p| b.get(p).is_none_or(|e|e.external() || e.name==POWER))
}

fn rectangle(start:P, end:P, mut empty:impl FnMut(P)->bool)->(P,P) {
    let n = (end.0 - start.0).max(0) as usize;
    let mut best = (start, P::default());
    let mut heights = vec![0; n + 1];
    for y in start.1..end.1 {
        let mut stack = Vec::<usize>::new();
        for i in 0..=n {
            if i < n {
                let p = P(start.0 + i as i32, y);
                heights[i] = if empty(p) { heights[i] + 1 } else { 0 };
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

pub(crate) fn archived_terms(b:&Board,layout:&Value,m:&mut Value){
    proximity::archived(b,layout,m);
    m["balanced_terms"]=json!(proximity::terms(m));
}

pub fn metrics(b: &Board) -> Value {
    let mut m=body(b, &Rates::new(), false);
    archived_terms(b,&Value::Null,&mut m);
    m
}

pub(crate) fn estimate(b: &Board, job: &Job, plan: &Plan, heating: &Value) -> Value {
    let mut m = body(b, &job.build_prices, plan.surface == "space-platform");
    if let Some(seconds) = heating["estimated_startup_s"].as_u64() {
        m["estimated_startup_s"] = json!(seconds);
    }
    proximity::flows(b, plan, &mut m);
    m["balanced_terms"]=json!(proximity::terms(&m));
    let inputs = description::inputs(plan, heating);
    let index = inputs
        .iter()
        .map(|(k, q)| q * crate::plan::input_price(job, k))
        .sum::<f64>();
    let lane_bound = inputs
        .iter()
        .filter(|(k, _)| !data().is_fluid(k))
        .map(|(k, q)| {
            (2.*q / plan.belts.input.rate(data(), k) - crate::plan::EPS)
                .ceil()
                .max(1.) as u64
        })
        .sum::<u64>().div_ceil(2);
    // A dedicated inlet budget rounds each material separately. Splitting
    // the two lanes can lower the physical count when their endpoints agree.
    let minimum=inputs.iter().filter(|(k,_)|!data().is_fluid(k))
        .map(|(k,q)|(q/plan.belts.input.rate(data(),k)-crate::plan::EPS).ceil().max(1.)as u64)
        .sum::<u64>();
    m["input_belt_minimum"] = json!(minimum);
    m["input_lane_bound"] = json!(lane_bound);
    m["input_index"] = json!(index);
    m["saturated_feeds"] = json!(crate::contacts::paths::Paths::saturated_feeds(b, plan));
    let mut counts = std::collections::BTreeMap::new();
    for op in &plan.processes {
        let Some(required) = op.fueled_population(job.utilization, 1) else {
            continue;
        };
        if counts.is_empty() {
            for e in b.entities.iter().filter(|e| !e.recipe.is_empty()) {
                *counts.entry((&e.recipe, &e.name)).or_insert(0usize) += 1;
            }
        }
        let installed = counts.get(&(&op.recipe, &op.machine)).copied().unwrap_or(0);
        let gap = required.saturating_sub(installed) as f64 / required as f64;
        m["fuel_load_excess"] = json!(gap.max(m["fuel_load_excess"].as_f64().unwrap_or(0.)));
    }
    m
}

/// One work unit per production site, hand or splitter, plus one for
/// each pickup/drop on a moving transport line. Time is measured separately.
pub(crate) fn update_counts(b: &Board) -> (usize, usize) {
    let mut devices = 0;
    let mut contacts = 0;
    for e in &b.entities {
        if let Some(h) = e.stroke() {
            devices += 1;
            for p in [h.pickup.tile, h.drop.tile] {
                if b.get(p).is_some_and(|t| t.name.ends_with("belt") || t.name.ends_with("splitter")) {
                    contacts += 1;
                }
            }
        } else if e.name.ends_with("splitter") || e.production_site() {
            devices += 1;
        }
    }
    (devices, contacts)
}

pub(crate) fn update_work(b: &Board) -> usize {
    let (devices, contacts) = update_counts(b);
    devices + contacts
}

pub(crate) fn body(b: &Board, prices: &Rates, platform: bool) -> Value {
    let machine = Entity::production_site;
    let (lo, hi) = b.body_bounds().unwrap_or_else(|| b.bounds());
    let mut used = 0;
    let mut counts = Map::<usize>::new();
    let mut bill = Map::<usize>::new();
    let mut machines = 0;
    let mut machine_tiles = 0;
    let mut direct = 0;
    let mut automatic = 0;
    let mut inventory_arms=0;
    let mut factory_chutes=0;
    let mut sorting_sources=std::collections::BTreeSet::new();
    let mut multiple = Vec::new();
    let mut storage = 0;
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
        storage+=e.open_slots().unwrap_or_default();
        if e.name == "recycler" {
            if let Some(op) = data().recipes.get(&e.recipe).filter(|r|r.outputs.len() > 1) {
                multiple.push((e, op));
            }
        }
        if e.ejection().is_some_and(|p|b.get(p.tile).is_some_and(machine)) {
            automatic+=1;
            if e.name=="recycler" && b.get(e.recycler_drop()).is_some_and(|z|z.name!="recycler") {
                factory_chutes+=1;
            }
        }
        if let Some(h)=e.stroke() {
            if let Some(from)=b.get(h.pickup.tile).filter(|e|machine(e)){
                if b.get(h.drop.tile).is_some_and(machine){ direct+=1; }
                if from.name=="recycler" && !from.recipe.is_empty(){
                    inventory_arms+=1;
                    if e.attrs["use_filters"]==true {sorting_sources.insert(from.pos);}
                }
            }
        }
        used += e.size.area();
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
        "automatic_transfers":automatic,"open_chest_slots":storage,
        "diagonal_wires":diagonal,"input_belts":external,"direct":direct,"entities":counts.values().sum::<usize>(),
        "counts":counts,"bill":bill,"cost_index":cost_index,"cost_breakdown":breakdown});

    let (devices, contacts) = update_counts(b);
    m["ups_entities"] = json!(devices);
    m["belt_hand_contacts"] = json!(contacts);
    m["ups"] = json!(devices + contacts);
    let (breaks,gaps,travel)=proximity::inlet_gaps(b);
    m["input_gather_length"]=json!(travel);
    m["input_breaks"]=json!(breaks);
    m["input_gaps"]=json!(gaps);
    let (pairs, loose) = crate::regularity::output_arms(b);
    let (chutes, paired, opposed) = crate::contacts::pairing::measure(b);
    m["recycler_pickups"]=json!(inventory_arms);
    m["recycler_receivers"]=json!(factory_chutes);
    // A filtered pickup covers the source only if the entire co-product
    // set is partitioned across independent inventory contacts.
    let sorted = multiple.iter().filter(|(e, op)| {
        if !sorting_sources.contains(&e.pos) { return false; }
        let sink = b.get(e.recycler_drop()).and_then(|dest|data().recipes.get(&dest.recipe));
        crate::contacts::recycling::extractions(b, e, op, sink).is_some_and(|arms| {
            let Some(first) = arms.first() else {return false};
            arms.iter().any(|a|a.arm.attrs["use_filters"] == true && !a.products.is_empty())
                && (sink.is_some() || arms.iter().any(|a|a.destination.pos != first.destination.pos))
        })
    }).count();
    m["sorting_recyclers"]=json!(sorted);
    m["multi_product_recyclers"]=json!(multiple.len());
    m["recycler_sorting"]=json!(100. * sorted as f64 / multiple.len().max(1) as f64);
    m["belt_chutes"] = json!(chutes);
    m["paired_chutes"] = json!(paired);
    m["opposed_discharge_pairs"] = json!(opposed);
    m["unpaired_chutes"] = json!(chutes - paired);
    m["output_arm_pairs"] = json!(pairs);
    m["unpaired_output_arms"] = json!(loose);
    for key in ["arm_pairs", "unpaired_arms"] {
        m[key] = m["regularity"][key].clone();
    }
    physical::extend(b, lo, hi, &mut m, platform);
    pattern::measure(b, &mut m);
    proximity::measure(b, lo, hi, &mut m);
    spacing::measure(b,lo,hi,&mut m);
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
    /// Generator populations depend on the powered equipment on this floor.
    pub dispatch: Option<std::sync::Arc<Plan>>,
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

    /// Physical feasibility before service connections and adapters have
    /// determined the final footprint. Soft bounds are ranked after routing.
    pub(crate) fn check_placement(&self, job: &Job, plan: &Plan) -> Answer<()> {
        self.check_with(job, plan, job.best_effort)
    }

    /// An alternating-axis contraction can require more than one move
    /// to enter the target rectangle. Retain the physical checks between
    /// moves, and never leave a region that is already feasible.
    pub(crate) fn check_step(&self, from: &Self, job: &Job, plan: &Plan) -> Answer<()> {
        let complete = self.check(job, plan);
        if complete.is_ok() || from.check(job, plan).is_ok() {
            return complete;
        }
        self.check_with(job, plan, true)
    }

    /// Admission applies the requested feasibility policy to the final layout.
    pub fn admit(&self, job: &Job, plan: &Plan) -> Answer<()> {
        if job
            .constraints
            .get("heat_network")
            .is_some_and(|v| v == "perimeter")
            && data().heating.contains(&plan.surface)
            && (self.heating["networks"] != 1 || crate::heat::coupling::outline(&self.b).is_none())
        {
            return Err("工厂需有连续闭合的热管外框".into());
        }
        if job.connected() && plan.surface != "space-platform" {
            if self.metrics["construction_missing"] != 0 {
                return Err(format!("建造范围有 {} 格未覆盖", self.metrics["construction_missing"]));
            }
            if self.metrics["robot_networks"] != 1 {
                return Err("机器人平台没有接入同一网络".into());
            }
        }
        self.b.check_belt_spans()?;
        if crate::contacts::warehouse::rail_phase(&self.b)? != crate::board::P::default() {
            return Err("直轨需要落在建造网格上".into());
        }
        self.check_placement(job, plan)
    }

    fn check_with(&self, job: &Job, plan: &Plan, soft: bool) -> Answer<()> {
        let plan=self.dispatch.as_deref().unwrap_or(plan);
        crate::power::check_lattice(&self.b, job)?;
        crate::contacts::warehouse::rail_phase(&self.b)?;
        if !plan.nodes.is_empty(){ crate::plan::nodes::check(&self.b,plan)?; }
        if !job.platform() && self.b.entities.iter().any(|e|e.is_pole()){
            crate::power::check_consumers(&self.b)?;
        }
        if let Some(p) = crate::fabric::access::curved_meter(&self.b) {
            return Err(format!("出口计量带必须为直线，位置 {p:?}"));
        }
        if job.recycle_overflow && !self.b.ports.is_empty() {
            crate::import::check_edges(&self.b)?;
            crate::contacts::recycling::check_supplied(&self.b,plan)?;
            for e in self.b.entities.iter().filter(|e| e.name == "recycler") {
                let p = e.recycler_drop();
                if !self.b.get(p).is_some_and(|t| {
                    matches!(t.name.as_str(), "recycler" | "steel-chest")
                        || e.ejection().and_then(|p|p.on_belt(t)).is_some()
                        || crate::contacts::recycling::fixed_contact(&self.b,e,t)
                        || crate::recovery::pickup_receiver(&self.b, e).is_some()
                }) {
                    return Err(format!("回收机 {} {:?} 出料落点无效 · {p:?} · {}",e.recipe,e.pos,self.b.get(p).map_or("空地",|t| t.name.as_str())));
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
                    if val != "perimeter" && self.heating["networks"] != 1 {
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
                        "occupancy" | "machine_occupancy" | "non_routing_occupancy" => format!(
                            "{} {:.1}% 未达到要求的 {:.1}%",
                            match k {
                                "machine_occupancy" => "生产建筑占地率",
                                "non_routing_occupancy" => "非管带占地率",
                                _ => "地面利用率",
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
        "edge_recess_tiles" | "detached_site_tiles" | "row_mismatch_tiles" |
        "production_gap" | "beacon_disorder" | "beacon_disorder_area" | "saturated_feeds" | "unpaired_chutes" | "equipment_gaps" | "input_breaks" | "input_gaps" => n(key),
        "route_shape" => {
            // Count the two legs adjacent to each turn. A backward step
            // consumes length and an additional tile to recover its progress.
            // A lost pair creates two separate discharge positions.
            n("routing_tiles") + 2. * n("turns") + n("belt_backtrack")
                + 4. * n("underground_pairs") + 0.5 * n("unpaired_output_arms")
        }
        "balanced" => proximity::terms(m).total(),
        "non_routing_occupancy" => -m[key].as_f64().ok_or_else(||format!("缺少优化指标 {key}"))?,
        "used_fraction"
        | "occupancy"
        | "machine_occupancy"
        | "direct"
        | "shared_rows"
        | "across_rows"
        | "beacon_joins"
        | "beacon_run_score"
        | "beacon_periodic_links"
        | "beacon_order" | "beacon_periodic_sites"
        | "longest_periodic_run"
        | "machine_run_score"
        | "arm_run_score"
        | "row_score"
        | "arm_symmetry"
        | "recycler_sorting"
        | "mirror_score"
        | "repeat_score"
        | "pattern_score"
        | "alignment" => -n(column(key)),
        _ => m[column(key)]
            .as_f64()
            .ok_or_else(|| format!("未知优化指标 {key}"))?,
    })
}

impl Candidate {
    pub fn report(&self, p: &Plan, attempts: usize, solved: usize) -> Value {
        let p=self.dispatch.as_deref().unwrap_or(p);
        let b = &self.b;
        let mut icons = p
            .outputs_s
            .keys()
            .take(4)
            .enumerate()
            .map(|(i, k)| {
                let kind = if data().is_fluid(k) { "fluid" } else { "item" };
                json!({"index":i+1,"signal":{"type":kind,"name":k}})
            })
            .collect::<Vec<_>>();
        let mut title = p
            .outputs_s
            .keys()
            .map(|s| label(s))
            .collect::<Vec<_>>()
            .join(" · ");
        if let Some(power)=&p.power{
            let plant=p.nodes.iter().find(|n|n.outputs_s.contains_key("electricity"));
            if let Some(n)=plant.filter(|_|icons.len()<4){icons.push(json!({"index":icons.len()+1,"signal":{"type":"item","name":n.entity}}));}
            if !title.is_empty(){title.push_str(" · ");}
            title.push_str(&format!("净供电 {} MW",power.target_mw));
        }
        if title.is_empty(){
            if let Some(n)=p.nodes.iter().find(|n|n.role=="sink"){
                title=label(&n.entity).to_owned();
                icons.push(json!({"index":1,"signal":{"type":"item","name":n.entity}}));
            }
        }
        let entities = b
            .entities
            .iter()
            .enumerate()
            .map(|(i, e)| e.serialized(i))
            .collect::<Vec<_>>();
        let version = exchange::BLUEPRINT_VERSION;
        let inputs = description::inputs(p, &self.heating);
        let ports = ports(b);
        let stock = crate::catalyst::initial_stock(b);
        let description = description::usage(p, &inputs, &ports, &self.heating, stock.as_ref());
        let (blueprint, construction) = {
            // Move the full entity array into the exchange document and
            // release it before allocating another array for the preview.
            let mut doc = json!({"blueprint":{"item":"blueprint","version":version,
                "label":title,"description":description,"entities":null,"wires":b.wires,"icons":icons}});
            doc["blueprint"]["entities"] = Value::Array(entities);
            construction::rolling_stock(&mut doc);
            let original = exchange::encode(&doc);
            let build = construction::encode(doc, b, p);
            (original, build)
        };
        let fluids = fluid_probes(b);
        let mut search =
            json!({"trial":self.trial,"rounds":self.rounds,"attempts":attempts,"solved":solved});
        if let Some(round) = self.replay.get("unrestricted_trial") {
            search["unrestricted_trial"] = round.clone();
            if let Some(key) = self.replay.get("retained_bound") {
                search["retained_bound"] = key.clone();
            }
        } else if !self.replay.is_null() {
            search["replay"] = self.replay.clone();
            if self.replay["floor"]["variant"].is_u64() {
                search["replay"]["floor"]["resolved"] = json!(true);
            }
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
            let receivers=b.entities.iter().filter_map(|e|b.get(e.ejection()?.tile))
                .filter(|e|e.name!="recycler" && !e.recipe.is_empty())
                .map(|e|(e.pos.0,e.pos.1,&e.recipe)).collect::<std::collections::BTreeSet<_>>();
            if !receivers.is_empty(){recovery["receivers"]=json!(receivers);}
            recovery["expected_surplus_s"] = json!(p.recycle_s);
            result["recovery"] = recovery;
        }
        if !p.fluid_void_s.is_empty() {
            result["fluid_void_s"] = json!(p.fluid_void_s);
        }
        if let Some(text) = construction {
            result["construction_blueprint"] = json!(text);
        }
        result["belt_spans"] = density::belt_spans(b);
        let cargo = crate::plan::nodes::shipments(&p.nodes);
        if let Some((lo, hi)) = b.body_bounds() {
            result["planned_density"] = density::planned((hi - lo).area(), p, &cargo);
        }
        if !p.nodes.is_empty(){
            result["nodes"]=json!(p.nodes);
            if !cargo.is_empty(){result["orbital_exports_s"]=json!(cargo)}
            result["terrain"]=crate::plan::nodes::terrain(b,p);
            if let Some(power)=&p.power{result["power"]=json!(power);}
        }
        result["layout"] = preview(b);
        if !p.nodes.is_empty(){
            crate::plan::nodes::preview(b,p,&mut result["layout"]);
        }
        if let Some(grades)=crate::belts::grades(b,p){
            result["layout"]["belt_grades"]=grades;
        }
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
            let mirrored = e.attrs["mirror"] == true;
            if mirrored || e.attrs.get("items").is_some() {
                mark.as_array_mut().unwrap().push(json!(module_slots(e)));
            }
            if mirrored {
                mark.as_array_mut().unwrap().push(json!(true));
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
    let mut shared=Vec::new();
    let mut bidirectional=Vec::new();
    let mut heat_ports = Vec::new();
    for e in &b.entities {
        let P(x, y) = e.pos - lo;
        let socket = |dx, dy| ((x + dx) as f64 + 0.5, (y + dy) as f64 + 0.5);
        if e.attrs["tags"]["factorithm_node"].is_string() && (e.name==TOWER || e.name=="heat-exchanger" || e.name=="nuclear-reactor") {
            for (p,d) in crate::plan::nodes::heat_ports(e){
                let P(u,v)=p.step(d,1)-lo;
                heat_ports.push(json!([u as f64+0.5,v as f64+0.5,d*4]));
            }
        }else if e.name == TOWER {
            for (dx, dy, dir) in crate::geometry::heating_sockets() {
                let (u, v) = socket(dx, dy);
                heat_ports.push(json!([u, v, dir * 4]));
            }
        } else if !e.recipe.is_empty() {
            let ports = e.sockets().unwrap_or_default();
            let mut group = Vec::new();
            for port in ports {
                if port.primary {
                    if group.len() > 1 {
                        shared.push(std::mem::take(&mut group));
                    } else {
                        group.clear();
                    }
                }
                if port.bidirectional {
                    group.push(faces.len());
                    bidirectional.push(faces.len());
                }
                let (u, v) = socket(port.dx, port.dy);
                faces.push(json!([u, v, port.direction * 4, port.fluid, port.inlet]));
            }
            if group.len() > 1 {
                shared.push(group);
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
    let mut drops = serde_json::Map::new();
    for (i, e) in b.entities.iter().enumerate() {
        let Some(point) = e.stroke().map(|s| s.drop).or_else(|| e.ejection()) else { continue };
        let Some(lane) = b.get(point.tile).and_then(|v| point.landing(b, v)) else { continue };
        let P(x, y) = point.tile - lo;
        let side = if lane == crate::contacts::Lane::Left { 1 } else { 2 };
        drops.insert(i.to_string(), json!([x, y, side]));
    }
    if !drops.is_empty() {
        layout["belt_drops"] = Value::Object(drops);
    }
    let drains = crate::synthesis::overflow::drains(b);
    if !drains.is_empty() {
        layout["drains"] = json!(drains);
    }
    layout["hull_rows"] = json!(hull::preview(b, lo, hi));
    spacing::annotate(b,lo,hi,&mut layout);
    pattern::annotate(b, &mut layout);
    layout["links"] = Value::Array(links);
    layout["wires"] = Value::Array(wires);
    if let Some(service) = crate::power::service(b) {
        layout["power"] = service;
    }
    layout["fluid_ports"] = Value::Array(faces);
    if !shared.is_empty(){layout["fluid_boxes"]=json!(shared);}
    if layout["fluid_ports"].as_array().is_some_and(|v|!v.is_empty()) {
        layout["bidirectional_ports"]=json!(bidirectional);
    }
    layout["heat_ports"] = Value::Array(heat_ports);
    layout
}

pub(crate) fn fluid_probes(b:&Board)->Vec<Value> {
    let mut probes=b.pipes.iter().flat_map(|(k, ps)| ps.iter().map(move |q| json!([q.0,q.1,k]))).collect::<Vec<_>>();
    // Self-contained fluid segments have no global routing terminals.
    for e in b.entities.iter().filter(|e|e.name=="pipe"){
        if let [k]=e.cargo.as_slice(){
            if data().is_fluid(k) && !b.pipes.contains_key(k){
                probes.push(json!([e.pos.0,e.pos.1,k]));
            }
        }
    }
    probes
}

pub(crate) fn ports(b: &Board) -> Vec<Value> {
    let (lo, _) = b.bounds();
    b.ports.iter().map(|(p,k,out)|{
        let mut port=json!({"x":(p.0-lo.0) as f64+0.5,"y":(p.1-lo.1) as f64+0.5,"item":k,"role":if *out{"output"}else{"input"}});
        if !out {
            if let Some(loader)=b.get(*p).filter(|e|e.name==LOAD){
                let layers=loader.attrs["belt_stack_size_override"].as_u64().unwrap_or(4);
                port["stack_limit"]=json!(layers.min(data().stack(k) as u64));
                if let Some(right)=loader.attrs["filters"][1]["name"].as_str().filter(|&v|v!=k){
                    port["lanes"]=json!([k,right]);
                }
            }
        }
        port
    }).collect()
}

#[cfg(test)]
mod footprint {
    use super::*;

    #[test]
    fn alternating_cuts_can_cross_an_infeasible_intermediate_frame() -> Answer<()> {
        let job = Job::parse(r#"{"per_min":{"iron-gear-wheel":60},"raw":["iron-plate"],
            "best_effort":false,"constraints":{"max_depth":30,"max_interface_width":20}}"#)?;
        let plan = crate::plan::for_layout(&job)?;
        let frame = |x: i32, y: i32| Candidate {
            b: Board::default(),
            metrics: json!({"width":x,"depth":x,"height":y,"interface_width":y}),
            dispatch: None,
            compaction_sites: None,
            trial: 0,
            rounds: 0,
            loads: Value::Null,
            replay: Value::Null,
            heating: Value::Null,
        };
        let start = frame(32, 21);
        let east = frame(30, 21);
        let both = frame(30, 20);
        east.check_step(&start, &job, &plan)?;
        assert!(east.admit(&job, &plan).is_err());
        both.check_step(&east, &job, &plan)?;
        both.admit(&job, &plan)?;
        assert!(east.check_step(&both, &job, &plan).is_err());
        Ok(())
    }

    #[test]
    fn hardware_prices_increase_with_belt_speed() {
        let mut last = [0.; 3];
        for tier in BeltTier::ALL.into_iter().rev() {
            for (i, name) in [tier.ground, tier.underground, tier.splitter].iter().enumerate() {
                let mut bill = Map::new();
                bill.insert(format!("{name}@normal"), 1);
                let price = cost(&bill, &Rates::new()).0;
                assert!(price > last[i], "{name}: {price}");
                last[i] = price;
            }
        }
    }

    #[test]
    fn balanced_weights_charge_for_both_space_and_routing() {
        let short = json!({"area":396,"arms":44,"routing_tiles":74});
        let long = json!({"area":429,"arms":38,"routing_tiles":152});
        assert!(score(&short, "balanced").unwrap() < score(&long, "balanced").unwrap());
    }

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
