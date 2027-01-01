//! Place production cores before reserving shared beacon and transport corridors.
//! Position vectors use the graph's block indices, independent of packing order.

use crate::board::{Board, Pin, P};
use crate::catalog::data;
use crate::cell::Cell;
use crate::fabric::Link;
use crate::flow::{self, Bus};
use crate::plan::{Answer, Job, Plan};
use crate::synthesis::{Endpoint, Graph};
use serde::de::DeserializeOwned;
use std::collections::BTreeSet;

pub(crate) mod adaptive;
mod anneal;
mod banks;
pub(crate) mod contention;
mod contour;
pub(crate) mod dock;
mod crossings;
pub(crate) mod density;
mod estimate;
pub(crate) mod envelope;
pub(crate) mod explore;
mod feeds;
mod fluids;
mod jitter;
pub(crate) mod joint;
mod junction;
pub(crate) mod lanes;
mod manifold;
pub(crate) mod orientation;
mod pair;
mod ports;
mod redistribute;
pub(crate) const LOAD_ALLOWANCE:f64=0.18;
pub(crate) mod regions;
pub(crate) mod sharing;
mod strips;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod study;
mod supply;
pub(crate) use supply::Sources;
#[cfg(test)]
mod tests;
mod topology;

use topology::Topology;

pub(crate) struct Placement {
    pub b: Board,
    pub size: P,
    pub offsets: Vec<P>,
    pub links: Vec<Link>,
    pub rebalanced: bool,
}

struct Settings {
    supplies: Sources,
    rows: usize,
    gap: i32,
    aisle: i32,
    border: i32,
    aspect: f64,
    seed: u32,
    align: bool,
    contour: bool,
    squeeze: bool,
    stitch: bool,
    align_rows: bool,
    interlock: bool,
    regional: bool,
    supply_order: bool,
    flow_rows: bool,
    span_supply: bool,
    inset: f64,
    trim: i32,
    crop: [i32; 4],
    anneal: usize,
    restarts: usize,
    locality: f64,
    intake: f64,
    exchange: f64,
    spines: f64,
    belt_weight: f64,
    inventory: bool,
    free_outputs: bool,
    rematch: bool,
    reverse: bool,
    compact_sinks: bool,
    pivot: bool,
    escape: f64,
    inlet_phase: Option<usize>,
}

fn setting<T: DeserializeOwned>(job: &Job, key: &str, default: T) -> Answer<T> {
    if let Some(value) = job.floor.get(key) {
        serde_json::from_value(value.clone()).map_err(|_| format!("布局参数 floor.{key} 的值无效"))
    } else {
        Ok(default)
    }
}

pub(crate) fn default_aisle(trial: usize) -> i32 {
    if trial % 5 >= 3 { 5 } else { 4 }
}

impl Settings {
    fn new(job: &Job, plan: &Plan, g: &Graph, trial: usize) -> Answer<Self> {
        let cold = data().heating.contains(&plan.surface);
        let machines: usize = g.blocks.iter().map(|b| b.cell.count).sum();
        let many = machines >= 48;
        let shared = machines >= 8;
        let crowded = trial % 5 >= 3;
        let [belts, pipes] = job.route_targets();
        let gap = if job.platform() {
            [0, 3, 1, 5, 6][trial % 5]
        } else if many {
            [5, 4, 4, 5, 6][trial % 5]
        } else {
            [4, 3, 2, 5, 6][trial % 5]
        };
        let floor = Self {
            supplies: Sources::default(),
            rows: setting(job, "rows", 0)?,
            gap: setting(job, "gap", gap)?,
            aisle: setting(job, "aisle", default_aisle(trial))?,
            border: setting(job, "border", if cold { 5 } else { 3 })?,
            aspect: setting(job, "aspect", [2.2, 1.8, 2.8, 2.4][trial % 4])?,
            seed: setting(job, "seed", job.seed.wrapping_add(trial as u32))?,
            align: setting(job, "align", trial % 3 != 1)?,
            contour: setting(job, "contour", trial % 3 == 2)?,
            squeeze: setting(job, "squeeze", shared && !crowded)?,
            stitch: setting(job, "stitch", shared && !crowded)?,
            align_rows: setting(job, "align_rows", false)?,
            interlock: setting(job, "interlock", trial % 3 == 2)?,
            regional: setting(job, "regional", trial % 3 == 1)?,
            supply_order: setting(job, "supply_order", true)?,
            flow_rows: setting(job, "flow_rows", false)?,
            span_supply: setting(job, "span_supply", false)?,
            inset: setting(job, "inset", if many { 0.42 } else { 0. })?,
            trim: setting(
                job,
                "trim",
                if shared && trial.is_multiple_of(3) {
                    2
                } else {
                    0
                },
            )?,
            crop: setting(job, "crop", [0; 4])?,
            anneal: setting(
                job,
                "anneal",
                if shared {
                    (g.blocks.len() * 220).clamp(6000, 80000)
                } else {
                    0
                },
            )?,
            restarts: setting(job, "restarts", 1)?,
            locality: setting(job, "locality", if many { 0.67 } else { 0.32 })?,
            intake: setting(job, "intake", if many { 0.63 } else { 0. })?,
            exchange: setting(
                job,
                "exchange",
                if trial.is_multiple_of(3) { 0. } else { 0.45 },
            )?,
            spines: setting::<f64>(job, "spines", 0.)? + if pipes { 1. } else { 0. },
            belt_weight: if belts { 2. } else { 1. },
            inventory: setting(job, "inventory", true)?,
            free_outputs: setting(job, "free_outputs", true)?,
            rematch: setting(job, "rematch", true)?,
            reverse: setting(job, "reverse", false)?,
            compact_sinks: setting(job, "compact_sinks", true)?,
            pivot: setting(job, "pivot", true)?,
            escape: setting(job, "escape", if crowded { 1.5 } else { 1. })?,
            inlet_phase: job.allocation.get("movable_inputs").is_some_and(|v|v==true)
                .then_some(trial),
        };
        if !floor.aspect.is_finite()
            || floor.aspect <= 0.
            || floor.restarts == 0
            || [floor.gap, floor.aisle, floor.border, floor.trim]
                .into_iter()
                .chain(floor.crop)
                .any(|n| !(0..=120_000).contains(&n))
            || ![
                floor.inset,
                floor.locality,
                floor.intake,
                floor.exchange,
                floor.spines,
                floor.escape,
            ]
            .into_iter()
            .all(|x| x.is_finite() && x >= 0.)
            || floor.exchange > 1.
            || floor.inset > 1.
        {
            return Err("布局尺寸、比例或搜索权重无效".into());
        }
        Ok(floor)
    }
}

fn pin(cells: &[Cell], offsets: &[P], e: Endpoint, source: bool) -> Pin {
    let cell = &cells[e.owner];
    let flows = if source { &cell.outputs } else { &cell.inputs };
    flows[e.port].pin.shift(offsets[e.owner])
}

pub(crate) fn place(job: &Job, plan: &Plan, g: &mut Graph, trial: usize) -> Answer<Placement> {
    let settings = Settings::new(job, plan, g, trial)?;
    let topology = Topology::new(g)?;
    let (mut size, mut offsets) = strips::arrange(job, plan, &topology, &settings)?;
    if let Some(value) = job.floor.get("assignment") {
        if crate::synthesis::forms::selected(job)
            .iter()
            .any(|&id| crate::synthesis::forms::local(id))
        {
            crate::synthesis::forms::shared(g, job, plan);
        }
        joint::apply(g, &mut size, &mut offsets, value)?;
    }
    let topology = Topology::new(g)?;
    let mut cells = g.blocks.iter().map(|b| b.cell.clone()).collect::<Vec<_>>();
    let mut b = Board::default();
    for &id in &topology.shelves {
        b.append(&cells[id].board, offsets[id])?;
    }
    ports::goals(&topology, &settings, &mut b, size, &mut offsets)?;
    let cold = data().heating.contains(&plan.surface);
    if cold {
        crate::heat::reserve(&mut b, size, plan, trial, job)?;
    }
    let mut edges = g.edges.clone();
    if settings.rematch {
        ports::rematch(&topology, &offsets, &mut edges);
    }
    junction::place(
        &topology,
        &settings,
        &mut b,
        size,
        &mut cells,
        &mut offsets,
        &edges,
    )?;
    let mut links = edges
        .into_iter()
        .map(|(a, z)| {
            let item = g.source(a);
            Link {
                from: pin(&cells, &offsets, a, true),
                to: pin(&cells, &offsets, z, false),
                item: item.name.clone(),
                rate: item.rate,
            }
        })
        .collect::<Vec<_>>();
    let mut bus = Bus::default();
    for &endpoint in &g.external {
        let c = &cells[endpoint.owner];
        bus.add(
            c.inputs[endpoint.port].clone(),
            offsets[endpoint.owner],
            false,
        );
    }
    let minimum = job
        .constraints
        .get("minimum_input_belts")
        .is_some_and(|v| v == true);
    crate::floor::banks(plan, &mut b, size, &mut bus, false, !minimum)?;
    links.extend(flow::connect_avoiding(bus, &mut b, size, &links)?);
    let mut claimed = BTreeSet::new();
    for l in &links {
        if l.from.next() == l.to.p {
            continue;
        }
        let approaches = [l.from.next(), l.to.before()];
        for (i, p) in approaches.into_iter().enumerate() {
            if i > 0 && p == approaches[0] {
                continue;
            }
            if p.0 < 1 || p.0 >= size.0 - 1 || !p.inside(size) || b.occ.contains_key(&p) {
                return Err(format!("{} 的带端进出受阻 {p:?}", l.item));
            }
            if !claimed.insert(p) {
                return Err(format!("{} 的带端位置冲突 {p:?}", l.item));
            }
            b.reserved.remove(&p);
        }
    }
    crate::towers::assign_compact(&mut b, size, &links, plan, &cells, &offsets, trial)?;
    if !cold && (links.len() >= 256 || job.connected()) {
        crate::power::reserve(&mut b, size, job, &links)?;
    }
    Ok(Placement {
        b,
        size,
        offsets,
        links,
        rebalanced: false,
    })
}

/// Place the graph and its boundary networks. Junction insertion and removal
/// change block indices, so the returned offsets refer to the updated graph.
/// Beacon allocation, grid reservation and routing consume this same snapshot.
/// A strip order and its orientation are shared by all boundary choices.
pub(crate) struct Outline {
    size: P,
    offsets: Vec<P>,
    order: Vec<usize>,
    minimum: i32,
}

impl Outline {
    pub(crate) fn order(&self) -> &[usize] {
        &self.order
    }

    fn positions(&self, t: &Topology, job: &Job, plan: &Plan, f: &Settings) -> Answer<(P, Vec<P>)> {
        let (mut size, mut offsets) =
            strips::finish(t, f, self.size, self.offsets.clone(), self.minimum)?;
        if let Some(value) = job.floor.get("compaction") {
            adaptive::cut::refine(t, plan, &mut offsets, &mut size, value)?;
        }
        Ok((size, offsets))
    }

    // An edit is relative to the mounted production cells. Supply-tree
    // insertion may later renumber nodes and widen the inlet boundary.
    fn arrange(&self, job: &Job, plan: &Plan, g: &mut Graph, f: &Settings) -> Answer<(P, Vec<P>)> {
        let mut t = Topology::new(g)?;
        t.shelves.clone_from(&self.order);
        let (mut size, mut offsets) = self.positions(&t, job, plan, f)?;
        if job.floor.contains_key("inlet_faces")
            || job.floor.contains_key("tighten")
            || job.design.contains_key("return_lanes")
        {
            crate::synthesis::orient_feeds(job, plan, g, &mut offsets)?;
            if job.floor.contains_key("tighten") {
                let variant = setting(job, "tighten", 0usize)?;
                if variant >= explore::compaction::STEPS
                    || !crate::fabric::lanes::flexible_feeds(job)
                {
                    return Err("生产排收紧参数无效".into());
                }
                explore::compaction::apply(g, &self.order, &mut offsets, &mut size, variant)?;
                explore::manifolds::optimize(g, plan, &offsets, variant % 2)?;
            }
            if let Some(value) = job.design.get("return_lanes") {
                crate::synthesis::returns::apply(g, plan, value)?;
            }
        }
        if let Some(value) = job.floor.get("refit") {
            let adjustment = serde_json::from_value::<Refit>(value.clone())
                .map_err(|e| format!("floor.refit 格式无效 {e}"))?;
            size = adjustment.apply(size, &self.order, &mut offsets)?;
        }
        Ok((size, offsets))
    }
    pub(crate) fn prepare(job: &Job, plan: &Plan, g: &mut Graph, trial: usize) -> Answer<Self> {
        let f = Settings::new(job, plan, g, trial)?;
        if let Some(value) = job.floor.get("sequence") {
            return adaptive::sequence::frame(g, &f, value);
        }
        if !plan.nodes.is_empty() && job.design.get("shared_casting").is_some_and(|v|v==true) {
            if let Some(order)=adaptive::sequence::stack(g,&f,trial,false){
                return adaptive::sequence::frame(g,&f,&order)
            }
        }
        Self::frame(job, plan, g, &f)
    }

    fn frame(job: &Job, plan: &Plan, g: &mut Graph, f: &Settings) -> Answer<Self> {
        let initial = Topology::new(g)?;
        let mut turns = Vec::new();
        let (size, mut offsets, order, minimum) =
            strips::initial(job, plan, &initial, f, Some(&mut turns))?;
        adaptive::pose::apply(g, &turns)?;
        if f.reverse {
            orientation::choose(g, &order, &mut offsets, size.0)?;
        }

        Ok(Self {
            size,
            offsets,
            order,
            minimum,
        })
    }

    pub(crate) fn margins(
        &self,
        job: &Job,
        plan: &Plan,
        g: &Graph,
        trial: usize,
    ) -> Answer<Vec<[i32; 4]>> {
        let f = Settings::new(job, plan, g, trial)?;
        let mut t = Topology::new(g)?;
        t.shelves.clone_from(&self.order);
        let (size, offsets) = self.positions(&t, job, plan, &f)?;
        Ok(contour::margins(&t, size, &offsets, self.minimum))
    }
}

// A replay records translations relative to the selected strip or sequence
// solution. Junctions, supply banks, output pins and routes are rebuilt.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Refit {
    #[serde(default)]
    shrink: [i32; 2],
    moves: Vec<(usize, i32, i32)>,
}

impl Refit {
    fn apply(&self, size: P, order: &[usize], offsets: &mut [P]) -> Answer<P> {
        let [x, y] = self.shrink;
        if x < 0 || y < 0 || x > size.0 - 4 || y >= size.1 {
            return Err("floor.refit 的裁边超出布局范围".into());
        }
        let mut allowed = order.iter().copied().collect::<BTreeSet<_>>();
        for &(id, dx, dy) in &self.moves {
            if !allowed.remove(&id)
                || dx.unsigned_abs() >= size.0 as u32
                || dy.unsigned_abs() >= size.1 as u32
            {
                return Err(format!("floor.refit 的生产单元编号或位移无效 {id}"));
            }
            offsets[id] = offsets[id] + P(dx, dy);
        }
        Ok(size - P(x, y))
    }
}

pub(crate) fn layout(job: &Job, plan: &Plan, g: &mut Graph, trial: usize) -> Answer<Placement> {
    if joint::free(job) {
        let f = Settings::new(job, plan, g, trial)?;
        return mount_cells(job, plan, g, None, f);
    }
    let frame = Outline::prepare(job, plan, g, trial)?;
    mount(job, plan, g, trial, &frame)
}

pub(crate) fn mount(
    job: &Job,
    plan: &Plan,
    g: &mut Graph,
    trial: usize,
    frame: &Outline,
) -> Answer<Placement> {
    let f = Settings::new(job, plan, g, trial)?;
    mount_cells(job, plan, g, Some(frame), f)
}

/// Leave external pins available for supplies distributed through the floor.
pub(crate) fn open(
    job: &Job,
    plan: &Plan,
    g: &mut Graph,
    trial: usize,
    supplies: Sources,
) -> Answer<Placement> {
    let f = joint::open_settings(job, plan, g, trial, supplies)?;
    let frame = (!joint::free(job))
        .then(|| Outline::frame(job, plan, g, &f))
        .transpose()?;
    mount_cells(job, plan, g, frame.as_ref(), f)
}

fn mount_cells(
    job: &Job,
    plan: &Plan,
    g: &mut Graph,
    frame: Option<&Outline>,
    f: Settings,
) -> Answer<Placement> {
    use crate::plan::EPS;
    use std::collections::BTreeMap;
    let edge_inputs = f.supplies.ports.is_empty();
    let through = setting(job, "through", serde_json::Value::Bool(false))?;
    if !through.is_boolean() && through != "full" {
        return Err("floor.through 需要布尔值或 full".into());
    }
    let trunk = setting(job, "trunk", 0.)?;
    let bundle = setting(job, "bundle", 0.)?;
    let capacity = setting(job, "source_capacity", 0.)?;
    let saving = setting(job, "source_saving", 0.)?;
    let reserve = job
        .design
        .get("reserve")
        .and_then(|x| x.as_f64())
        .unwrap_or(0.06);
    let hand_use = job
        .design
        .get("hand_use")
        .and_then(|x| x.as_f64())
        .unwrap_or(0.93);
    let rebalance = setting(job, "rebalance", 0.)?;
    if !(0.0..=1.0).contains(&rebalance) {
        return Err("floor.rebalance 需要 0 到 1 之间的负荷调节比例".into());
    }
    let pickup_routes = setting(job, "pickup_routes", 0usize)?;
    let paired_feeds=setting(job,"paired_feeds",false)?;
    let residual = setting(job, "residual", String::from(if pickup_routes>0{"optimize_all"}else{"off"}))?;
    let collect = setting(job, "collect", false)?;
    let mut inlets = setting(job, "inlets", BTreeMap::<String, usize>::new())?;
    if job
        .constraints
        .get("minimum_input_belts")
        .is_some_and(|v| v == true)
    {
        for (k, &rate) in &plan.inputs_s {
            if !data().is_fluid(k) && rate > EPS {
                inlets.entry(k.clone()).or_insert_with(|| {
                    ((rate / plan.belts.input.rate(data(), k) - EPS).ceil() as usize).max(1)
                });
            }
        }
    }
    if inlets
        .iter()
        .any(|(k, n)| *n == 0 || !plan.inputs_s.contains_key(k) || data().is_fluid(k))
    {
        return Err("floor.inlets 需要正数个外供固体入口".to_owned());
    }
    let balance = setting(job, "balance_ports", false)?;
    let inlet_reserve = setting(job, "inlet_reserve", None::<f64>)?;
    let weight = setting(job, "bank_weight", 1.)?;
    if !matches!(
        &*residual,
        "off" | "tight" | "all" | "optimize" | "optimize_all"
    ) || !(0.0..=240.).contains(&capacity)
        || trunk < 0.
        || bundle < 0.
        || weight < 0.
        || hand_use <= 0.
        || inlet_reserve.is_some_and(|v| !(0.0..1.0).contains(&v))
    {
        return Err("入口容量、余量或合流参数无效".into());
    }
    if !f.pivot && (capacity > 0. || trunk > 0. || bundle > 0. || residual != "off") {
        return Err("共享支路需要 floor.pivot".into());
    }
    let tight = inlets
        .iter()
        .filter_map(|(k, &count)| {
            ((1. + reserve) * plan.inputs_s[k] > data().belt_rate(k) * count as f64 + EPS)
                .then_some(k.clone())
        })
        .collect::<BTreeSet<_>>();
    let empty = BTreeSet::new();
    let balanced = if balance { &tight } else { &empty };
    let inlet_policy = banks::InletPolicy {
        inlets: &inlets,
        balanced,
        reserve: inlet_reserve,
        weight,
        optimize: matches!(&*residual, "optimize" | "optimize_all"),
    };

    let (mut size, mut offsets) = if let Some(frame) = frame {
        frame.arrange(job, plan, g, &f)?
    } else {
        (P::default(), vec![P::default(); g.blocks.len()])
    };
    if let Some(value) = job.floor.get("assignment") {
        if crate::synthesis::forms::selected(job)
            .iter()
            .any(|&id| crate::synthesis::forms::local(id))
        {
            crate::synthesis::forms::shared(g, job, plan);
        }
        joint::apply(g, &mut size, &mut offsets, value)?;
    }
    if setting(job,"feed_ends", !edge_inputs && !plan.nodes.is_empty())? {
        orientation::rails::assign(g,&offsets,size,&f.supplies)?;
    }
    let mut t = Topology::new(g)?;
    if let Some(frame) = frame {
        t.shelves.clone_from(&frame.order);
    }
    let mut b = Board::default();
    for &id in &t.shelves {
        append(&mut b, &g.blocks[id].cell.board, offsets[id])?;
    }
    if job.floor.get("assignment").is_some_and(|a|a["free"]==true) {
        clip_stops(&mut b,size);
    }
    if f.crop != [0; 4]
        || job.floor.contains_key("refit")
        || job.floor.contains_key("tighten")
        || job.floor.contains_key("assignment")
    {
        if let Some(p)=b.occ.keys().find(|p|!p.inside(size)||p.0==0||p.0>=size.0-1) {
            return Err(format!("裁边后有生产单元穿过接口 {p:?}"));
        }
        if let Some(p)=b.reserved.iter().find(|p|!p.inside(size)){
            return Err(format!("设备预留位置越界 {p:?}"));
        }
    }
    ports::assign_slots(&t, &f, &b, size, &mut offsets)?;
    if f.rematch {
        ports::match_pins(g, &offsets, hand_use)?;
    }
    let rebalanced = rebalance > 0. && redistribute::reassign(g, &offsets, plan, job, rebalance)?;
    if pickup_routes!=0 || paired_feeds{
        feeds::consumers(g,&mut offsets,&inlets);
    }
    if f.pivot && through != false {
        feeds::cascade(g, &mut b, size, &mut offsets, false, &BTreeMap::new())?;
    }
    if trunk > 0. {
        feeds::combine(g, &mut offsets, trunk)?;
    }
    if bundle > 0. {
        feeds::bundle(g, &mut offsets, bundle)?;
    }
    if paired_feeds {
        feeds::pair_rows(g,&mut b,size,&offsets,&inlets)?;
    }
    if residual != "off" {
        feeds::apply(
            g,
            &mut b,
            size,
            &mut offsets,
            inlet_policy,
            matches!(&*residual, "tight" | "optimize").then_some(&tight),
            collect,
            pickup_routes,
        )?;
    }
    if capacity > 0. {
        let spans = setting(job, "source_span", BTreeMap::new())?;
        if setting(job, "spatial_inputs", false)? && inlets.is_empty() {
            feeds::forest::connect(g, &mut offsets, capacity, saving, &spans)?;
        } else {
            feeds::pair_sources(g, &mut offsets, capacity, saving, balanced)?;
        }
        if through == "full" {
            feeds::cascade(g, &mut b, size, &mut offsets, true, &spans)?;
        }
    }
    if setting(job, "opposed_outlets", false)? {
        feeds::separate(g, plan, &mut b, &mut offsets, hand_use, reserve)?;
    }
    g.audit(plan)?;
    if job
        .allocation
        .get("branch_reserve")
        .is_some_and(|v| v == true)
    {
        contention::protect(g);
    }
    let frontage = edge_inputs && setting(job, "frontage", false)?;
    if frontage {
        banks::reserve_frontage(g, &mut b, &mut size, &mut offsets, inlet_policy)?;
    }
    for id in 0..g.blocks.len() {
        if g.blocks[id].kind != "goal" {
            continue;
        }
        if f.compact_sinks {
            ports::fold(g, id, &b, size, &mut offsets)?;
        }
        b.append(&g.blocks[id].cell.board, offsets[id])?;
    }
    let t = Topology::new(g)?;
    if !t.nodes.is_empty() {
        let mut cells = g.blocks.iter().map(|b| b.cell.clone()).collect::<Vec<_>>();
        junction::place(&t, &f, &mut b, size, &mut cells, &mut offsets, &g.edges)?;
        for (block, cell) in g.blocks.iter_mut().zip(cells) {
            block.cell = cell;
        }
    }
    let mut approaches = Vec::new();
    if frontage {
        // The routing pass reserves both ends of each connection. Resolve
        // the inlet intervals against those same mandatory cells.
        for &(a, z) in &g.edges {
            let from = g.source(a).pin.shift(offsets[a.owner]);
            let to = g.sink(z).pin.shift(offsets[z.owner]);
            if from.next() != to.p {
                for p in [from.next(), to.before()] {
                    if b.reserved.insert(p) {
                        approaches.push(p);
                    }
                }
            }
        }
        for &z in &g.external {
            let p = g.sink(z).pin.before() + offsets[z.owner];
            if b.reserved.insert(p) {
                approaches.push(p);
            }
        }
    }
    let inlet_run=job.allocation.get("inlet_run").and_then(|n|n.as_u64()).map(|n|n as usize);
    let mut links = if edge_inputs {
        banks::connect(g, plan, &mut b, size, &offsets, inlet_policy,Some(job))?
    } else {
        banks::internal(g, &offsets)
    };
    for p in approaches {
        b.reserved.remove(&p);
    }
    if f.compact_sinks {
        crate::fabric::lanes::dock(&b, size, &mut links);
    }
    if f.reverse
        && f.contour
        && !job.beacons
        && !crate::inserters::allowed(crate::board::STACK)
        && !data().heating.contains(&plan.surface)
    {
        crossings::open(&mut b, size, &links);
    }
    if job.floor.contains_key("refit") {
        crate::fabric::check_fluids(&b, size)?;
    }
    if edge_inputs && inlet_run.is_some() && crate::belts::outside_row(&b,false) {
        let draft=crate::floor::Draft{b,size,links,offsets:vec![]};
        let staged=crate::fabric::lanes::straight(&draft).ok_or("入口缺少换速直段")?;
        b=staged.b;
        links=staged.links;
    }
    Ok(Placement {
        b,
        size,
        offsets,
        links,
        rebalanced,
    })
}

/// A reserved empty tile outside the routing grid is already clear. A
/// discharge channel can later receive real belts, so its entire footprint
/// remains mandatory. Link endpoints are checked with their final headings.
fn clip_stops(b: &mut Board, size: P) {
    b.reserved.retain(|p| p.inside(size)
        || b.heat_clearance.contains(p)
        || b.tails.iter().any(|t| t.channel().chain([t.drop.step(t.forward,-2).step(t.toward,1)]).any(|q|q==*p)));
}

pub(crate) fn append(b: &mut Board, cell: &Board, by: P) -> Answer<()> {
    let base = b.hands.len();
    b.append(cell, by)?;
    // Moving a hand is legal only along the original face and tier. Inspect
    // the local board before another cell supplies an unrelated belt nearby.
    b.hands.truncate(base);
    for (anchors, slots) in &cell.hands {
        let Some(&first) = anchors.first() else {
            continue;
        };
        let Some(hand) = cell.get(first) else {
            continue;
        };
        let Some(station) = crate::contacts::Station::at(cell, hand) else {
            continue;
        };
        let legal = slots
            .iter()
            .copied()
            .filter(|&p| station.permits(cell, p))
            .collect::<Vec<_>>();
        if legal.len() > anchors.len() && anchors.iter().all(|p| legal.contains(p)) {
            b.hands.push((
                anchors.iter().map(|&p| p + by).collect(),
                legal.into_iter().map(|p| p + by).collect(),
            ));
        }
    }
    Ok(())
}
