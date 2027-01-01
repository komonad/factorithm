//! A block owns local geometry. Each solid pin belongs to exactly one edge
//! or one external feed. Fluid ports join their material's global network.
use crate::{
    board::*,
    catalog::data,
    cell::{Cell, Service},
    plan::{Answer, Plan, EPS},
};
use serde_json::{json, Value};
use std::collections::BTreeSet;

mod batch;
mod branches;
mod casting;
mod spans;
pub(crate) use casting::{stone_loop,repeatable_bays};
mod clusters;
mod contact;
mod coupled;
mod duplex;
mod flank;
pub(crate) mod forms;
mod hands;
mod headers;
mod inline;
mod island;
mod lower;
pub(crate) mod overflow;
pub(crate) mod parallel;
mod plane;
pub(crate) mod returns;
mod rows;
mod continuous;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use rows::oriented_machine;
mod sharing;
mod transfer_rows;
mod upstream;

pub(crate) use lower::resized;
pub(crate) use lower::{
    bank_sets, Estimate, can_contact, line_groups, lower, orient_feeds, paired_rows, row_moves, unfed,
};

pub(crate) fn composed(job:&crate::plan::Job)->bool{
    job.design.get("choices").and_then(Value::as_array).is_some_and(|edits|
        edits.iter().any(|v|v[1]=="compose"))
}

#[derive(Clone)]
struct Policy {
    towers: usize,
    margin: f64,
    hand_use: f64,
    lane: f64,
    taps: usize,
    objective: String,
    direct: bool,
    dense: bool,
    contact: Option<String>,
    series: Option<usize>,
    island_depth: usize,
    compose: Option<(usize,usize)>,
    row_limit: Option<f64>,
    duplex: bool,
    banks: Option<plane::banks::Choice>,
    allow_spur: bool,
    counter: bool,
    switches: bool,
    grouped: bool,
    variant: usize,
    fan: bool,
    fan_layout: clusters::FanLayout,
    star: bool,
    star_layout: clusters::StarLayout,
    bridge: usize,
    shared: bool,
    islands: bool,
    casters: bool,
    individual: bool,
    outlets: usize,
    bulk_outlets: usize,
    opposed: usize,
    pair_bus: bool,
    pooled_buses: bool,
    bus_rows: usize,
    facing_suppliers: bool,
    side_ports: bool,
    independent_feeds: bool,
    flexible: bool,
}

#[derive(Clone)]
pub(crate) struct Block {
    pub kind: &'static str,
    pub quarter_turns: u8,
    pub banks: Option<std::sync::Arc<[Cell]>>,
    pub forms: std::collections::BTreeMap<u8, std::sync::Arc<Cell>>,
    pub cell: Cell,
    pub full: BTreeSet<usize>,
    pub details: Value,
}

impl Block {
    pub fn new(kind: &'static str, step: usize) -> Self {
        Self {
            kind,
            quarter_turns: 0,
            banks: None,
            forms: Default::default(),
            cell: Cell {
                board: Board::default(),
                inputs: Vec::new(),
                outputs: Vec::new(),
                services: Vec::new(),
                origin: P(0, 0),
                size: P(0, 0),
                step,
                count: 0,
                required: 0.,
            },
            full: BTreeSet::new(),
            details: json!({}),
        }
    }
    pub fn machine(
        &mut self,
        plan: &Plan,
        step: usize,
        center: P,
        d: u8,
        required: f64,
    ) -> Answer<usize> {
        let id = self.cell.board.machine(&plan.processes[step], center, d)?;
        self.cell.services.push(Service {
            step,
            required,
            centers: vec![center],
        });
        Ok(id)
    }
    pub fn inlet(&mut self, name: &str, rate: f64, pin: Pin, full: bool) {
        if full {
            self.full.insert(self.cell.inputs.len());
        }
        self.cell.inputs.push(Flow::new(name, rate, pin.p, pin.d));
    }
    pub fn outlet(&mut self, name: &str, rate: f64, pin: Pin) {
        self.cell.outputs.push(Flow::new(name, rate, pin.p, pin.d));
    }
    pub fn finish(mut self) -> Answer<Self> {
        let c = &mut self.cell;
        if c.board.occ.is_empty() {
            return Err(format!("空生产单元 {}", self.kind));
        }
        for f in c.inputs.iter().chain(&c.outputs) {
            if !f.rate.is_finite() || f.rate <= 0. || f.rate > data().belt_rate(&f.name) + EPS {
                return Err(format!("{} 的端口流量超限 {}", f.name, f.rate));
            }
            if c.board.get(f.pin.p).is_none() {
                return Err(format!("端口 {} 缺少带段 {:?}", f.name, f.pin.p));
            }
            c.board.tag(f.pin.p, &f.name);
        }
        let (lo, hi) = c.board.bounds();
        c.origin = lo;
        c.size = hi - lo;
        c.count = c
            .board
            .entities
            .iter()
            .filter(|e| !e.recipe.is_empty())
            .count();
        c.required = c
            .services
            .iter()
            .filter(|s| s.step == c.step)
            .map(|s| s.required)
            .sum();
        Ok(self)
    }
}

fn providers<'a>(plan: &'a Plan, item: &'a str) -> impl Iterator<Item = usize> + 'a {
    plan.processes
        .iter()
        .enumerate()
        .filter_map(move |(i, r)| r.outputs.contains_key(item).then_some(i))
}

/// A raw input and a local producer for the same solid are distinct suppliers.
fn provider(plan: &Plan, item: &str) -> Option<usize> {
    if plan.inputs_s.contains_key(item) {
        return None;
    }
    let mut rows = providers(plan, item);
    let i = rows.next()?;
    rows.next().is_none().then_some(i)
}

fn needs(plan: &Plan, step: usize, item: &str, qty: f64) -> f64 {
    qty / plan.processes[step].outputs[item]
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct Endpoint {
    pub owner: usize,
    pub port: usize,
}

#[derive(Default, Clone)]
pub(crate) struct Graph {
    pub mixed_inlets:bool,
    pub blocks: Vec<Block>,
    pub edges: Vec<(Endpoint, Endpoint)>,
    /// Consumers whose supplier is assigned after spatial placement.
    pub external: Vec<Endpoint>,
    /// Local production available to the shared distribution network.
    pub supply: Vec<Endpoint>,
}

impl Graph {
    pub fn source(&self, e: Endpoint) -> &Flow {
        &self.blocks[e.owner].cell.outputs[e.port]
    }
    pub fn sink(&self, e: Endpoint) -> &Flow {
        &self.blocks[e.owner].cell.inputs[e.port]
    }
    pub(crate) fn audit(&self, plan: &Plan) -> Answer<()> {
        let mut src = BTreeSet::new();
        let mut dst = BTreeSet::new();
        let mut external = crate::catalog::Rates::new();
        let mut produced = crate::catalog::Rates::new();
        for &(a, z) in &self.edges {
            let (x, y) = (self.source(a), self.sink(z));
            if x.name != y.name || (x.rate - y.rate).abs() > EPS || !src.insert(a) || !dst.insert(z)
            {
                return Err(format!("{} 与 {} 的端口不守恒 {a:?} {z:?}", x.name, y.name));
            }
        }
        for &e in &self.supply {
            let f = self.source(e);
            if !src.insert(e) {
                return Err(format!("{} 的供给口重复 {e:?}", f.name));
            }
            *external.entry(f.name.clone()).or_default() -= f.rate;
        }
        for &e in &self.external {
            let f = self.sink(e);
            if !dst.insert(e)
                || !(plan.inputs_s.contains_key(&f.name) || external.contains_key(&f.name))
            {
                return Err(format!("外购入口无效 {e:?}"));
            }
            *external.entry(f.name.clone()).or_default() += f.rate;
        }
        for (k, &rate) in &external {
            if (rate - plan.inputs_s.get(k).copied().unwrap_or_default()).abs() > EPS {
                return Err(format!("{k} 的分配净需求与计划不符"));
            }
        }
        for (owner, b) in self.blocks.iter().enumerate() {
            let complete = |n, set: &BTreeSet<Endpoint>| {
                (0..n).all(|port| set.contains(&Endpoint { owner, port }))
            };
            if !complete(b.cell.inputs.len(), &dst) || !complete(b.cell.outputs.len(), &src) {
                return Err(format!("未连接的端口，单元 {owner}"));
            }
            if b.kind == "goal" {
                for f in &b.cell.inputs {
                    *produced.entry(f.name.clone()).or_default() += f.rate;
                }
            }
        }
        for (demand, total) in [(&plan.inputs_s, &external), (&plan.outputs_s, &produced)] {
            for (k, &rate) in demand {
                if !data().is_fluid(k)
                    && (rate - total.get(k).copied().unwrap_or_default()).abs() > EPS
                {
                    return Err(format!("{k} 与边界供需不符"));
                }
            }
        }
        Ok(())
    }
}
