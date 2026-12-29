//! Compile one graph into shiftable production units. Production work stays
//! with its carrier. Junctions and boundary assignments are deliberately late.
use super::{
    adaptive::pose, orientation, topology::Origin, Answer, Graph, Job, Outline, Plan, Settings,
    Sources, Topology, P,
};
use crate::solver::floor::{End, Floor, Net, Port, Proposal, Shape, Target, Unit};
use crate::synthesis::{Block, Endpoint};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub(crate) struct Assignment {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lateral: Option<bool>,
    #[serde(default)]
    pub free: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pads: Vec<[i32; 2]>,
    original: [i32; 2],
    size: [i32; 2],
    // Production block index, pose, and the new upper-left tile.
    sites: Vec<(usize, u8, i32, i32)>,
}

impl Assignment {
    pub(crate) fn incumbent(job: &Job) -> Option<Proposal> {
        let a: Self = serde_json::from_value(job.floor.get("assignment")?.clone()).ok()?;
        Some(Proposal {
            size: P(a.size[0], a.size[1]),
            cost: 0,
            pads: a.pads.into_iter().map(|[x, y]| P(x, y)).collect(),
            changes: a
                .sites
                .into_iter()
                .map(|(id, code, x, y)| crate::solver::floor::Move {
                    id,
                    code,
                    at: P(x, y),
                })
                .collect(),
        })
    }

    /// Assignments are relative to the source graph. A translation preserves
    /// the site's original pose. Two pose changes require a new implementation.
    pub(crate) fn translated(job: &Job, old: P, proposal: &Proposal) -> Answer<Self> {
        let mut frame = Self::encode(old, proposal);
        if let Some(raw) = job.floor.get("assignment") {
            let base: Self =
                serde_json::from_value(raw.clone()).map_err(|_| "无法读取生产区赋值")?;
            if base.size != [old.0, old.1] || base.lateral.is_some() || base.free {
                return Err("生产区坐标系不一致".into());
            }
            frame.original = base.original;
            let mut sites = base
                .sites
                .into_iter()
                .map(|(i, k, x, y)| (i, (k, x, y)))
                .collect::<BTreeMap<_, _>>();
            for m in &proposal.changes {
                let code = sites.get(&m.id).map_or(0, |e| e.0);
                if code != 0 && m.code != 0 {
                    return Err("生产单元的方向变换重复".into());
                }
                sites.insert(m.id, (code.max(m.code), m.at.0, m.at.1));
            }
            frame.sites = sites
                .into_iter()
                .map(|(i, (k, x, y))| (i, k, x, y))
                .collect();
        }
        Ok(frame)
    }

    pub(crate) fn permutations(
        job: &Job,
        field: &Floor,
        pads: &[P],
        round: usize,
    ) -> Vec<(Self, i64, usize)> {
        let locked = Self::incumbent(job)
            .into_iter()
            .flat_map(|p| p.changes)
            .filter(|m| m.code != 0)
            .map(|m| m.id)
            .collect();
        field
            .permutations(&locked, pads, round)
            .into_iter()
            .filter_map(|p| {
                let n = p.changes.len();
                Some((Self::translated(job, field.size, &p).ok()?, p.cost, n))
            })
            .collect()
    }

    pub fn encode(old: P, proposal: &Proposal) -> Self {
        Self {
            lateral: None,
            free: old == P::default(),
            pads: proposal.pads.iter().map(|p| [p.0, p.1]).collect(),
            original: [old.0, old.1],
            size: [proposal.size.0, proposal.size.1],
            sites: proposal
                .changes
                .iter()
                .map(|m| (m.id, m.code, m.at.0, m.at.1))
                .collect(),
        }
    }
}

pub(crate) fn free(job: &Job) -> bool {
    job.floor
        .get("assignment")
        .is_some_and(|a| a["free"] == true)
}

fn rotatable(block: &Block) -> bool {
    let b = &block.cell.board;
    pose::turnable(block)
        || (matches!(
            block.kind,
            "recovery" | "fluid" | "row" | "transfer" | "coupled" | "plane" | "assembly"
        ) && b.ports.is_empty()
            && (block.kind == "recovery" || !block.cell.services.is_empty()))
}

pub(crate) fn variant(block: &Block, code: u8) -> Option<Block> {
    let stride = crate::synthesis::forms::STRIDE;
    let implementation = code / stride;
    let code = code % stride;
    let mut selected;
    let block = if implementation > 0 {
        selected = block.clone();
        selected.cell = (**block.forms.get(&implementation)?).clone();
        selected.forms.clear();
        &selected
    } else {
        block
    };
    match code {
        0 => Some(block.clone()),
        1..=3 if rotatable(block) => {
            let mut b = block.clone();
            for _ in 0..code {
                pose::quarter_turn(&mut b).ok()?;
            }
            Some(b)
        }
        4..=6 => {
            let (top, bottom) = (code != 5, code != 4);
            if !orientation::can_reflect(block, top, bottom) {
                return None;
            }
            orientation::reflect(block, top, bottom).map(|(v, _)| v)
        }
        _ => None,
    }
}

pub(super) fn apply(graph: &mut Graph, size: &mut P, offsets: &mut [P], raw: &Value) -> Answer<()> {
    let a: Assignment = serde_json::from_value(raw.clone()).map_err(|_| "布局赋值格式无效")?;
    if a.original != [size.0, size.1] || a.free != (*size == P::default()) {
        return Err("生产区尺寸与布局赋值不匹配".to_owned());
    }
    let bounds = P(a.size[0], a.size[1]);
    crate::fabric::check_grid(bounds)?;
    let ids = Topology::new(graph)?.shelves;
    let mut available = ids.iter().copied().collect::<BTreeSet<_>>();
    for (id, code, x, y) in a.sites {
        let at = P(x, y);
        if !available.remove(&id) || !at.inside(bounds) {
            return Err("布局赋值中的生产单元重复或越界".into());
        }
        let block = &mut graph.blocks[id];
        if code != 0 {
            *block = variant(block, code).ok_or("生产单元不支持指定的方向或进出料面")?;
        }
        offsets[id] = at - block.cell.origin;
    }
    if a.free && !available.is_empty() {
        return Err("自由布局缺少生产单元的位置".into());
    }
    for id in ids {
        let c = &graph.blocks[id].cell;
        let lo = c.origin + offsets[id];
        let hi = lo + c.size;
        if lo.0 < 1 || lo.1 < 0 || hi.0 >= bounds.0 || hi.1 > bounds.1 {
            return Err("布局赋值侵入厂区边界".into());
        }
    }
    *size = bounds;
    Ok(())
}

fn shape(plan: &Plan, block: &Block, code: u8, fluids: &BTreeMap<&str, usize>) -> Shape {
    let c = &block.cell;
    let by = P::default() - c.origin;
    let b = &c.board;
    let inputs = c.inputs.iter().map(|p| p.pin.shift(by)).collect::<Vec<_>>();
    let outputs = c
        .outputs
        .iter()
        .map(|p| p.pin.shift(by))
        .collect::<Vec<_>>();
    let clear = b
        .reserved
        .iter()
        .copied()
        .map(|p| p + by)
        .chain(inputs.iter().map(|p| p.before()))
        .chain(outputs.iter().map(|p| p.next()))
        .collect();
    let mut beacon_load = Vec::new();
    for group in &c.services {
        let op = &plan.processes[group.step];
        let towers = (0..=crate::catalog::data().beacon.profile.len())
            .find(|&t| {
                op.capacity(t) * group.centers.len() as f64 + crate::plan::EPS >= group.required
            })
            .unwrap_or(0);
        if towers > 0 {
            let side = crate::catalog::data().machines[&op.machine].size;
            beacon_load.extend(group.centers.iter().map(|p| (*p + by, side, towers)));
        }
    }
    Shape {
        west: b
            .entities
            .iter()
            .filter(|e| e.d == crate::board::W && e.name.ends_with("belt"))
            .count() as i32
            + b.tunnels
                .iter()
                .filter(|t| t.layer != 3 && t.d == crate::board::W)
                .map(|t| (t.a.distance(t.b) - 1).max(0))
                .sum::<i32>(),
        local_cost: b.entities.len() as i32
            + b.entities
                .iter()
                .filter(|e| e.name.ends_with("inserter") || e.name.ends_with("-chest"))
                .count() as i32
                * 3,
        beacon_load,
        beacons: b
            .entities
            .iter()
            .filter(|e| e.name == crate::board::BEACON)
            .map(|e| e.pos + by)
            .collect(),
        code,
        size: c.size,
        inputs,
        pickup_rows:crate::fabric::terminals::pickups::common(c,by),
        intake:c.inputs.iter().map(|flow|{
            let id=plan.inputs_s.keys().position(|k|k==&flow.name)?;
            Some((id,flow.rate/plan.belts.input.rate(crate::catalog::data(),&flow.name)))
        }).collect(),
        outputs,
        clear,
        body: b.occ.keys().map(|&p| p + by).collect(),
        wet: b
            .pipes
            .iter()
            .flat_map(|(k, ps)| ps.iter().map(move |&p| (p + by, fluids[k.as_str()])))
            .collect(),
        openings: b
            .openings
            .iter()
            .map(|(p, k)| (*p + by, fluids[k.as_str()]))
            .collect(),
        pipes: b.terminals.values().flatten().map(|&p| p + by).collect(),
    }
}

fn raw_source(supplies: &Sources, k: &str, at: P, size: P) -> Target {
    supplies
        .pins(k, size)
        .into_iter()
        .min_by_key(|p| at.distance(*p))
        .map_or(Target::Input, Target::Source)
}

/// Each fluid component contributes a spanning tree on actual terminals.
/// Its arcs price pose changes without imposing that tree on the router.
fn fluid_nets(model: &mut Floor, plan: &Plan, graph: &Graph) {
    let mut groups = BTreeMap::<&str, Vec<(P, End)>>::new();
    for (i, unit) in model.units.iter().enumerate() {
        let block = &graph.blocks[unit.id];
        let mut j = 0;
        for (name, points) in &block.cell.board.terminals {
            for _ in points {
                groups
                    .entry(name)
                    .or_default()
                    .push((unit.at + unit.shapes[0].pipes[j], End(i, Port::Pipe(j))));
                j += 1;
            }
        }
    }
    for (k, points) in groups {
        if let Some(&(_, start)) = points
            .iter()
            .min_by_key(|(p, _)| p.0)
            .filter(|_| plan.inputs_s.contains_key(k))
        {
            model.nets.push(Net {
                start,
                to: Target::Input,
                weight: 1,
            });
        }
        if let Some(&(_, start)) = points
            .iter()
            .max_by_key(|(p, _)| p.0)
            .filter(|_| plan.outputs_s.contains_key(k))
        {
            model.nets.push(Net {
                start,
                to: Target::Output,
                weight: 1,
            });
        }
        if points.len() < 2 {
            continue;
        }
        let mut distance = vec![(i32::MAX, 0); points.len()];
        let mut active = vec![true; points.len()];
        let mut src = 0;
        for _ in 1..points.len() {
            active[src] = false;
            let mut nearest = None;
            for (j, &(p, _)) in points.iter().enumerate().filter(|(i, _)| active[*i]) {
                distance[j] = distance[j].min((points[src].0.distance(p), src));
                nearest = Some(
                    nearest.map_or((distance[j], j), |v: ((i32, usize), usize)| {
                        v.min((distance[j], j))
                    }),
                );
            }
            let ((_, a), z) = nearest.unwrap();
            if points[a].1 .0 != points[z].1 .0 {
                model.nets.push(Net {
                    start: points[a].1,
                    to: Target::Peer(points[z].1),
                    weight: 1,
                });
            }
            src = z;
        }
    }
}

fn compile(g: &Graph, plan: &Plan, size: P, offsets: &[P], supplies: &Sources) -> Answer<Floor> {
    let topology = Topology::new(g)?;
    if topology.shelves.len() > 192 {
        return Err("生产单元数超过单次联合求解窗口".into());
    }
    let mut map = vec![None; g.blocks.len()];
    let mut model = Floor {
        size,
        units: Vec::new(),
        nets: Vec::new(),
    };
    let fluids = g
        .blocks
        .iter()
        .flat_map(|b| {
            let board = &b.cell.board;
            board
                .pipes
                .keys()
                .chain(board.openings.values())
                .map(String::as_str)
        })
        .enumerate()
        .map(|(i, k)| (k, i))
        .collect::<BTreeMap<_, _>>();
    for &id in &topology.shelves {
        let b = &g.blocks[id];
        let mut shapes = Vec::new();
        for form in std::iter::once(0).chain(b.forms.keys().copied()) {
            for transform in 0..=6 {
                let code = form * crate::synthesis::forms::STRIDE + transform;
                if let Some(v) = variant(b, code) {
                    shapes.push(shape(plan, &v, code, &fluids));
                }
            }
        }
        let minimum = shapes.iter().map(|s| s.local_cost).min().unwrap();
        for s in &mut shapes {
            s.local_cost -= minimum;
        }
        map[id] = Some(model.units.len());
        model.units.push(Unit {
            id,
            at: offsets[id] + b.cell.origin,
            shapes,
        });
    }
    let out = |e: Endpoint| map[e.owner].map(|id| End(id, Port::Out(e.port)));
    let input = |e: Endpoint| map[e.owner].map(|id| End(id, Port::In(e.port)));
    for path in &topology.paths {
        let sink = input(path.end);
        let weight = (path.direction_weight * 2.).round().max(1.) as i32;
        let start = match path.start {
            Origin::Local(src) => out(src),
            Origin::External(src) => {
                let name = &g.sink(src).name;
                let dest = g.sink(path.end).pin.p + offsets[path.end.owner];
                let local = g
                    .supply
                    .iter()
                    .filter(|&&s| g.source(s).name == *name)
                    .min_by_key(|&&s| (g.source(s).pin.p + offsets[s.owner]).distance(dest))
                    .and_then(|&s| out(s));
                if local.is_none() {
                    if let Some(start) = sink {
                        model.nets.push(Net {
                            start,
                            to: raw_source(supplies, name, dest, size),
                            weight,
                        });
                    }
                }
                local
            }
        };
        if let Some(start) = start {
            model.nets.push(Net {
                start,
                to: sink.map_or(Target::Output, Target::Peer),
                weight,
            });
        }
    }
    fluid_nets(&mut model, plan, g);
    Ok(model)
}

pub(crate) fn independent(g: &Graph, plan: &Plan) -> Answer<Floor> {
    let offsets = g
        .blocks
        .iter()
        .map(|b| P::default() - b.cell.origin)
        .collect::<Vec<_>>();
    compile(g, plan, P::default(), &offsets, &Sources::default())
}

pub(crate) fn prepare(
    job: &Job,
    plan: &Plan,
    g: Graph,
    trial: usize,
    supplies: Sources,
) -> Answer<Floor> {
    prepared(job, plan, g, trial, supplies, false)
}

pub(crate) fn matched(job: &Job, plan: &Plan, g: Graph, trial: usize) -> Answer<Floor> {
    prepared(job, plan, g, trial, Default::default(), true)
}

fn prepared(
    job: &Job,
    plan: &Plan,
    mut g: Graph,
    trial: usize,
    supplies: Sources,
    matched: bool,
) -> Answer<Floor> {
    let f = if supplies.ports.is_empty() {
        Settings::new(job, plan, &g, trial)?
    } else {
        open_settings(job, plan, &g, trial, supplies)?
    };
    let (mut size, mut offsets) = if crate::catalog::data().heating.contains(&plan.surface) {
        super::strips::arrange(job, plan, &Topology::new(&g)?, &f)?
    } else {
        let frame = if f.supplies.ports.is_empty() {
            Outline::prepare(job, plan, &mut g, trial)?
        } else {
            Outline::frame(job, plan, &mut g, &f)?
        };
        frame.arrange(job, plan, &mut g, &f)?
    };
    crate::synthesis::forms::shared(&mut g, job, plan);
    if let Some(value) = job.floor.get("assignment") {
        apply(&mut g, &mut size, &mut offsets, value)?;
    }
    if matched {
        let mut board = crate::board::Board::default();
        let topology = Topology::new(&g)?;
        for &id in &topology.shelves {
            super::append(&mut board, &g.blocks[id].cell.board, offsets[id])?;
        }
        let hand_use = job
            .design
            .get("hand_use")
            .and_then(Value::as_f64)
            .unwrap_or(0.93);
        super::ports::assign_slots(&topology, &f, &board, size, &mut offsets)?;
        if f.rematch {
            super::ports::match_pins(&mut g, &offsets, hand_use)?;
        }
        let allowance = super::setting(job, "rebalance", 0.)?;
        if allowance > 0. {
            super::redistribute::reassign(&mut g, &offsets, plan, job, allowance)?;
        }
    }
    compile(&g, plan, size, &offsets, &f.supplies)
}

pub(super) fn open_settings(
    job: &Job,
    plan: &Plan,
    g: &Graph,
    trial: usize,
    supplies: Sources,
) -> Answer<Settings> {
    let mut f = Settings::new(job, plan, g, trial)?;
    if supplies.lateral && trial % 3 != 2 {
        f.gap = super::setting(job, "gap", 1)?;
        f.aisle = super::setting(job, "aisle", 2)?;
        f.border = super::setting(job, "border", 1)?;
    }
    f.supplies = supplies;
    f.intake = super::setting(job, "intake", 0.)?;
    Ok(f)
}
