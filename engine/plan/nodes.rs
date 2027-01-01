//! Local supplies, internal consumers and utility flows share the recipe balance.
//! Only the remainder crossing the blueprint boundary becomes a material port.
mod cargo;
mod catalog;
pub(crate) use cargo::shipments;
mod connect;
pub(crate) use connect::{heat_network, heat_ports};
mod coverage;
mod devices;
pub(crate) use coverage::installed;
pub(crate) mod fields;
mod power;
pub(crate) use catalog::{data, Device, DATA};
pub(crate) use power::installed_load;
pub(super) use power::load;
pub use power::Power;

use super::{floats, job::amount, Amounts, Answer, Job};
use crate::catalog::{Map, Rates};
use crate::linear::{add_term, decimal, rounded_up, scalar, whole, Program, Terms, Q};
use crate::quality::Grade;
use num_traits::{One, Zero};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeSet;

pub(crate) const ELECTRICITY: &str = "electricity";
pub(crate) const HEAT: &str = "heat";
pub(crate) fn utility(key: &str) -> bool {
    matches!(key, ELECTRICITY | HEAT)
}

#[derive(Clone, Debug, Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub struct Spec {
    pub entity: String,
    pub count: Option<u32>,
    pub(crate) quality: Option<Grade>,
    pub resource: Option<String>,
    pub yield_percent: Option<f64>,
    pub per_min: Option<Value>,
    pub technology: Option<String>,
    pub cargo: Map<u32>,
    pub cargo_per_min: Map<Value>,
    pub fuel: Option<String>,
    pub temperature: Option<f64>,
    pub towers: Option<usize>,
    pub speed_modules: usize,
    pub productivity_modules: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct Node {
    pub id: String,
    pub entity: String,
    pub role: &'static str,
    pub(crate) quality: Grade,
    pub count: u32,
    pub unit: &'static str,
    pub capacity_s: f64,
    pub rate_s: f64,
    pub utilization: f64,
    pub inputs_s: Rates,
    pub outputs_s: Rates,
    pub speed_modules: usize,
    pub productivity_modules: usize,
    pub load_mw: f64,
    pub details: Value,
    #[serde(skip)]
    pub(crate) profile: Option<coverage::Profile>,
}

impl Node {
    pub(crate) fn ports(
        &self,
        entity: &crate::board::Entity,
    ) -> Vec<(crate::board::P, u8, String)> {
        let db = crate::catalog::data();
        let (x, y) = entity.center();
        data().devices[&self.entity]
            .ports
            .iter()
            .filter_map(|port| {
                let items = if port.output {
                    &self.outputs_s
                } else {
                    &self.inputs_s
                };
                let k = items
                    .keys()
                    .find(|k| db.is_fluid(k) && port.fluid.as_ref().is_none_or(|f| f == *k))?;
                let (mut dx, mut dy) = (port.x, port.y);
                for _ in 0..entity.d {
                    (dx, dy) = (-dy, dx)
                }
                let dir = (port.d + entity.d) % 4;
                let tile =
                    crate::board::P((x + dx).floor() as i32, (y + dy).floor() as i32).step(dir, 1);
                Some((tile, dir, k.clone()))
            })
            .collect()
    }
}

#[derive(Clone, Default)]
pub(super) struct ResultNodes {
    pub items: Vec<Node>,
    pub power: Option<Power>,
    net: Amounts,
}

impl ResultNodes {
    pub fn balance(&self, balances: &mut Amounts) {
        for (k, v) in &self.net {
            *balances.entry(k.clone()).or_default() += v;
        }
    }
    pub fn footprint(&self) -> u64 {
        self.items
            .iter()
            .map(|node| {
                let d = &data().devices[&node.entity];
                u64::from(node.count) * (d.width * d.height) as u64
            })
            .sum()
    }
}

struct Column {
    spec: Spec,
    id: String,
    quality: Grade,
    role: &'static str,
    unit: &'static str,
    inputs: Amounts,
    outputs: Amounts,
    capacity: Q,
    profile: Option<coverage::Profile>,
    fixed: Option<Q>,
    load_w: f64,
    details: Value,
}

impl Column {
    fn variable(&self, program: &mut Program, rows: &mut Map<Terms>) -> usize {
        let max = self.spec.count.map(|n| whole(n) * &self.capacity);
        let index = program.variable(scalar(&self.capacity.recip()), max, false);
        if let Some(fixed) = &self.fixed {
            program.equal(Terms::from([(index, Q::one())]), fixed.clone());
        }
        for (k, q) in &self.inputs {
            add_term(rows.entry(k.clone()).or_default(), index, -q);
        }
        for (k, q) in &self.outputs {
            add_term(rows.entry(k.clone()).or_default(), index, q.clone());
        }
        index
    }

    fn resolve(&self, rate: &Q, out: &mut ResultNodes) -> Answer<()> {
        let (count, towers) = self.population(rate);
        let count = u32::try_from(count).map_err(|_| format!("{} 数量超出范围", self.id))?;
        if rate > &(whole(count) * &self.capacity) || count == 0 {
            return Err(format!("{} 产能不足", self.id));
        }
        let scale = |a: &Amounts| {
            a.iter()
                .map(|(k, v)| (k.clone(), rate * v))
                .collect::<Amounts>()
        };
        let inputs = scale(&self.inputs);
        let outputs = scale(&self.outputs);
        for (k, q) in &inputs {
            *out.net.entry(k.clone()).or_default() -= q;
        }
        for (k, q) in &outputs {
            *out.net.entry(k.clone()).or_default() += q;
        }
        let mut node = Node {
            id: self.id.clone(),
            entity: self.spec.entity.clone(),
            quality: self.quality,
            role: self.role,
            count,
            unit: self.unit,
            capacity_s: self
                .profile
                .as_ref()
                .map_or_else(|| scalar(&self.capacity), |p| p.capacity[towers]),
            rate_s: scalar(rate),
            utilization: 0.,
            inputs_s: floats(&inputs),
            outputs_s: floats(&outputs),
            speed_modules: self.spec.speed_modules,
            productivity_modules: self.spec.productivity_modules,
            load_mw: self
                .profile
                .as_ref()
                .map_or(self.load_w, |p| p.watts[towers])
                * f64::from(count)
                / 1e6,
            profile: self.profile.clone(),
            details: self.details.clone(),
        };
        node.utilization = node.rate_s / (node.capacity_s * f64::from(count));
        if let Some(profile) = &self.profile {
            node.details["planned_beacons"] = json!(towers);
            node.details["bare_capacity_s"] = json!(profile.capacity[0]);
            node.details["planned_capacity_s"] = json!(node.capacity_s);
            node.update_limits();
        }
        if let Some(drain) = node.details["depletion_per_cycle"].as_f64() {
            node.details["depletion_s"] = json!(drain * node.rate_s);
        }
        if let Some(cost) = node.details["research_units"].as_f64() {
            node.details["seconds_per_technology"] = json!(cost / node.rate_s);
        }
        out.items.push(node);
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct System {
    columns: Vec<Column>,
    pub supplied: BTreeSet<String>,
    pub requirements: BTreeSet<String>,
    pub targets: Amounts,
    pub generates: bool,
    pub export: Q,
    storage: Option<Spec>,
    site: String,
}

impl System {
    pub fn compile(job: &Job, site: &str) -> Answer<Self> {
        let mut system = Self {
            targets: job.exact_rates.clone(),
            ..Default::default()
        };
        if !job.has_nodes() {
            return Ok(system);
        }
        if data().version != job.rules().version {
            return Err("设备与配方原型版本不一致".into());
        }
        system.site = site.to_owned();
        system.export = decimal(job.power_mw.unwrap_or_default());
        let mut specs = job.sources.clone();
        let temperature = power::complete(job, site, &mut specs)?;
        let mut research = None;
        let mut sinks = job.sinks.clone();
        if let Some(value) = job.design.get("sink_population") {
            let [s] = sinks.as_mut_slice() else {
                return Err("sink_population 需要单组消费设备".into());
            };
            let count = value
                .as_u64()
                .and_then(|v| u32::try_from(v).ok())
                .filter(|&n| n != 0)
                .ok_or("sink_population 需要正整数")?;
            if s.count.is_some_and(|v| v != count)
                || s.per_min.is_none() && s.cargo_per_min.is_empty()
            {
                return Err("消费设备已按台数指定".into());
            }
            s.count = Some(count);
        }
        for (role, list) in [("source", specs.as_slice()), ("sink", sinks.as_slice())] {
            for (index, s) in list.iter().enumerate() {
                let id = format!("{role}-{}", index + 1);
                if s.count == Some(0) {
                    return Err(format!("{id} 的设备数量须为正整数"));
                }
                if s.entity == "accumulator" && role == "source" {
                    s.check("accumulator")?;
                    if system.storage.replace(s.clone()).is_some() {
                        return Err("同一电网只能指定一组蓄电池".into());
                    }
                    continue;
                }
                if let Some(tech) = s.technology.as_deref() {
                    if research.replace(tech).is_some_and(|t| t != tech) {
                        return Err("同一阵营只能同时研究一项科技".into());
                    }
                }
                let col = Column::compile(job, site, &s.shipment()?, role, id, temperature)?;
                if role == "source" {
                    system.supplied.extend(col.outputs.keys().cloned());
                }
                if role == "source" || col.fixed.is_some() {
                    system.requirements.extend(col.inputs.keys().cloned());
                }
                system.columns.push(col);
            }
        }
        system.generates = system.supplied.contains(ELECTRICITY);
        if system.storage.is_some()
            && !system
                .columns
                .iter()
                .any(|c| c.spec.entity == "solar-panel")
        {
            return Err("蓄电池需要光伏电源".into());
        }
        // A source census with no separate demand exports the terminal streams at capacity.
        if job.per_min.is_empty() && job.sinks.is_empty() && job.power_mw.is_none() {
            for c in &system.columns {
                for (k, q) in &c.outputs {
                    if system.requirements.contains(k) || k == HEAT {
                        continue;
                    }
                    let full = q * &c.capacity * whole(c.spec.count.unwrap_or(1));
                    if k == ELECTRICITY {
                        system.export += full;
                    } else {
                        *system.targets.entry(k.clone()).or_default() += full;
                    }
                }
            }
        }
        if system.targets.is_empty()
            && system.export.is_zero()
            && !system.columns.iter().any(|c| c.fixed.is_some())
        {
            return Err("缺少产出目标或明确的图内消耗".into());
        }
        for k in &system.supplied {
            if job.recipes.contains_key(k) {
                return Err(format!("{k} 不能同时指定生产配方和图内来源"));
            }
            if job.input_limits_s.contains_key(k) {
                return Err(format!("图内供应的 {k} 不使用外供限额"));
            }
        }
        Ok(system)
    }

    pub fn variables(&self, program: &mut Program, rows: &mut Map<Terms>) -> Vec<usize> {
        self.columns
            .iter()
            .map(|c| c.variable(program, rows))
            .collect()
    }
    pub fn resolve(
        &self,
        job: &Job,
        indices: Vec<usize>,
        values: &[Q],
        load: &Q,
    ) -> Answer<ResultNodes> {
        let mut out = ResultNodes::default();
        for (c, j) in self.columns.iter().zip(indices) {
            if !values[j].is_zero() {
                c.resolve(&values[j], &mut out)?;
            } else if c.role == "source" {
                return Err(format!(
                    "{} 没有对应需求，请检查产物、目标和其它来源",
                    c.spec.entity
                ));
            }
        }
        if self.generates {
            *out.net.entry(ELECTRICITY.into()).or_default() -= &self.export + load;
            self.power(job, &mut out, load)?;
        }
        Ok(out)
    }
}

impl Spec {
    fn check(&self, kind: &str) -> Answer<()> {
        let allow = |field: &str, present: bool, allowed: &[&str]| {
            if present && !allowed.contains(&kind) {
                Err(format!("{} 不适用参数 {field}", self.entity))
            } else {
                Ok(())
            }
        };
        allow(
            "towers",
            self.towers.is_some(),
            &["mining-drill", "lab", "rocket-silo"],
        )?;
        allow(
            "resource",
            self.resource.is_some(),
            &["mining-drill", "offshore-pump", "lava"],
        )?;
        allow("technology", self.technology.is_some(), &["lab"])?;
        allow(
            "yield_percent",
            self.yield_percent.is_some(),
            &["mining-drill"],
        )?;
        allow("cargo", !self.cargo.is_empty(), &["rocket-silo"])?;
        allow(
            "fuel",
            self.fuel.is_some(),
            &["boiler", "mining-drill", "reactor"],
        )?;
        allow("temperature", self.temperature.is_some(), &["generator"])?;
        allow(
            "per_min",
            self.per_min.is_some(),
            &["lab", "rocket-silo", "lava"],
        )?;
        allow(
            "modules",
            self.speed_modules > 0 || self.productivity_modules > 0,
            &["mining-drill", "lab", "rocket-silo"],
        )?;
        Ok(())
    }
    fn requested(&self, capacity: &Q) -> Answer<Option<Q>> {
        if let Some(v) = &self.per_min {
            let q = amount(v)? / whole(60);
            if q <= Q::zero() || !scalar(&q).is_finite() {
                return Err(format!("{} 的 per_min 须为正数", self.entity));
            }
            if let Some(n) = self.count {
                if q > whole(n) * capacity {
                    return Err(format!(
                        "{} × {n} 每分钟上限为 {:.6}，无法达到需求",
                        self.entity,
                        scalar(capacity) * 60. * n as f64
                    ));
                }
            }
            Ok(Some(q))
        } else if self.entity == "lava" {
            Ok(None)
        } else {
            Ok(Some(whole(self.count.unwrap_or(1)) * capacity))
        }
    }
}

impl Node {
    pub(crate) fn terrain(&self, e: &crate::board::Entity) -> Vec<crate::board::P> {
        if self.entity == "offshore-pump" {
            let rotate = |[mut x, mut y]: [i32; 2]| {
                for _ in 0..e.d {
                    (x, y) = (-y, x)
                }
                e.pos + crate::board::P(x, y)
            };
            let device = &data().devices[&self.entity];
            let mut wet = device
                .shore_tiles
                .iter()
                .copied()
                .map(rotate)
                .collect::<Vec<_>>();
            if let Some(offset) = device.fluid_source_offset {
                let intake = rotate(offset);
                if !wet.contains(&intake) {
                    wet.push(intake)
                }
            }
            return wet;
        }
        if self.details["tile"].is_string() {
            return e.stroke().map(|s| s.drop.tile).into_iter().collect();
        }
        self.details["deposit"]
            .as_str()
            .map(|_| e.pos)
            .into_iter()
            .collect()
    }
}

pub(crate) fn terrain(b: &crate::board::Board, plan: &super::Plan) -> Value {
    let mut entries = Vec::new();
    let fields = fields::planned(b, plan).expect("validated deposit locations");
    let mut sites = BTreeSet::new();
    for e in &b.entities {
        let Some(id) = e.attrs["tags"]["factorithm_node"].as_str() else {
            continue;
        };
        let Some(n) = plan.nodes.iter().find(|n| n.id == id) else {
            continue;
        };
        for p in n.terrain(e) {
            let p = fields.deposits.get(&e.pos).copied().unwrap_or(p);
            if sites.insert(p) {
                entries.push(json!({"node":id,"x":p.0,"y":p.1,"tile":n.details["tile"],"deposit":n.details["deposit"],"amount":n.details["resource_amount"]}));
            }
        }
    }
    json!(entries)
}

pub(crate) fn inlet_materials(b: &crate::board::Board) -> BTreeSet<&str> {
    let mut actual = BTreeSet::new();
    for e in &b.entities {
        if let Some(pair) = e.lane_items() {
            actual.extend(pair);
        }
        if e.name == crate::board::FLUID && e.attrs["infinity_settings"]["mode"] == "at-least" {
            if let Some(fluid) = e.attrs["infinity_settings"]["name"].as_str() {
                actual.insert(fluid);
            }
        }
    }
    actual
}

pub(crate) fn check(b: &crate::board::Board, plan: &super::Plan) -> Answer<()> {
    crate::import::check_edges(b)?;
    let supplied = inlet_materials(b);
    let expected = plan
        .inputs_s
        .keys()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    if supplied != expected && !crate::catalog::data().heating.contains(&plan.surface) {
        return Err(format!(
            "外部供料口与计划不符，物料差异 {:?}",
            supplied.symmetric_difference(&expected).collect::<Vec<_>>()
        ));
    }
    check_shores(b)?;
    fields::planned(b, plan)?;
    if let Some(s) = data()
        .shore
        .get(&plan.surface)
        .filter(|s| !s.blocked_underground.is_empty())
    {
        let mut barriers = BTreeSet::new();
        for n in plan.nodes.iter().filter(|n| n.details["tile"] == s.tile) {
            for e in b
                .entities
                .iter()
                .filter(|e| e.attrs["tags"]["factorithm_node"] == n.id)
            {
                barriers.extend(n.terrain(e));
            }
        }
        let mask = s.blocked_layers();
        for t in b.tunnels.iter().filter(|t| mask & (1 << t.layer) != 0) {
            if let Some(p) = t.inside().find(|q| barriers.contains(q)) {
                let kind = if t.layer == 3 {
                    "地下管"
                } else {
                    "地下带"
                };
                return Err(format!(
                    "{kind} {:?} 到 {:?} 不能穿过 {} {p:?}",
                    t.a, t.b, s.tile
                ));
            }
        }
    }
    for n in &plan.nodes {
        let mut count = 0;
        for e in &b.entities {
            if e.attrs["tags"]["factorithm_node"] != n.id {
                continue;
            }
            count += 1;
            if e.name != n.entity || e.attrs["quality"] != n.quality.name() {
                return Err(format!("{} 设备或品质与计划不符", n.id));
            }
            if n.details["tile"].is_string()
                && (n.terrain(e).is_empty() || n.terrain(e).into_iter().any(|p| b.get(p).is_some()))
            {
                return Err(format!("{} 地形接触点被占用", n.entity));
            }
            if let Some(drop) = e.ejection().filter(|_| n.details["deposit"].is_string()) {
                let target = b
                    .get(drop.tile)
                    .ok_or_else(|| format!("{} 出料口悬空", n.entity))?;
                let receives = |inputs: &Rates| n.outputs_s.keys().all(|k| inputs.contains_key(k));
                let direct = plan.nodes.iter().any(|c| {
                    target.attrs["tags"]["factorithm_node"] == c.id && receives(&c.inputs_s)
                }) || plan
                    .processes
                    .iter()
                    .any(|c| target.recipe == c.recipe && receives(&c.inputs));
                if drop.on_belt(target).is_none() && !direct {
                    return Err(format!("{} 落点没有接收设备", n.entity));
                }
            }
        }
        if count != n.count {
            return Err(format!("{} 计划 {} 台，实际 {count} 台", n.entity, n.count));
        }
    }
    heat_network(b)?;
    connect::check(b, plan)
}

pub(crate) fn check_shores(b: &crate::board::Board) -> Answer<()> {
    let device = &data().devices["offshore-pump"];
    for e in b.entities.iter().filter(|e| e.name == "offshore-pump") {
        for &offset in &device.shore_tiles {
            let p = e.pos + catalog::rotate(offset, e.d);
            if b.get(p).is_some() {
                return Err(format!("近海泵 {:?} 的取液地块被占用 {p:?}", e.pos));
            }
        }
        let r = device.interaction_radius();
        for p in crate::board::square(e.pos, r * 2 + 1) {
            let Some(t) = b.get(p).filter(|t| t.name == e.name && t.pos > e.pos) else {
                continue;
            };
            let delta = t.pos - e.pos;
            let relative = catalog::rotate([delta.0, delta.1], (4 - e.d) % 4);
            if !device.compatible(relative, (4 + t.d - e.d) % 4) {
                return Err(format!("近海泵建造间距不足 {:?} / {:?}", e.pos, t.pos));
            }
        }
    }
    Ok(())
}

pub(crate) fn preview(b: &crate::board::Board, plan: &super::Plan, layout: &mut Value) {
    let (lo, _) = b.bounds();
    let mut terrain = terrain(b, plan);
    for t in terrain.as_array_mut().unwrap() {
        t["x"] = json!(t["x"].as_i64().unwrap() - i64::from(lo.0));
        t["y"] = json!(t["y"].as_i64().unwrap() - i64::from(lo.1));
    }
    layout["terrain"] = terrain;
    let mut placements = Map::new();
    for (i, e) in b.entities.iter().enumerate() {
        let Some(id) = e.attrs["tags"]["factorithm_node"].as_str() else {
            continue;
        };
        let Some(n) = plan.nodes.iter().find(|n| n.id == id) else {
            continue;
        };
        let mut info = json!({"id":id});
        if let Some(drop) = e.ejection() {
            let p = drop.tile - lo;
            info["drop"] = json!([p.0, p.1]);
        }
        placements.insert(i.to_string(), info);
        let mut groups = Map::<Vec<usize>>::new();
        for (tile, d, k) in n.ports(e) {
            let ports = layout["fluid_ports"].as_array_mut().unwrap();
            let q = tile - lo;
            groups.entry(k.clone()).or_default().push(ports.len());
            ports.push(json!([
                q.0 as f64 + 0.5,
                q.1 as f64 + 0.5,
                4 * d,
                k,
                n.inputs_s.contains_key(&k)
            ]));
        }
        for group in groups.into_values().filter(|v| v.len() > 1) {
            for key in ["fluid_boxes", "bidirectional_ports"] {
                if !layout[key].is_array() {
                    layout[key] = json!([])
                }
            }
            layout["fluid_boxes"]
                .as_array_mut()
                .unwrap()
                .push(json!(group));
            layout["bidirectional_ports"]
                .as_array_mut()
                .unwrap()
                .extend(group.into_iter().map(Value::from));
        }
    }
    layout["node_sites"] = json!(placements);
}

pub(crate) fn catalog(db: &crate::catalog::Catalog) -> Value {
    let mut value: Value = serde_json::from_str(DATA).expect("bundled nodes");
    let payloads = db
        .cargo
        .keys()
        .filter_map(|key| super::payload(key).ok().map(|n| (key, n)))
        .collect::<std::collections::BTreeMap<_, _>>();
    value["payloads"] = json!(payloads);
    macro_rules! examples {
        ($($id:literal),+) => {
            [$(($id,include_str!(concat!("../../examples/facilities/",$id,".json")))),+]
        };
    }
    let cases = examples!(
        "mining",
        "direct-smelting",
        "solar",
        "coal-power",
        "steam-power",
        "nuclear",
        "research",
        "launch",
        "launch-legendary",
        "orbital-metallurgy"
    );
    value["examples"] = json!(cases
        .into_iter()
        .map(|(id, raw)| {
            let job: Value = serde_json::from_str(raw).expect("facility example");
            (id, job)
        })
        .collect::<std::collections::BTreeMap<_, _>>());
    value
}
