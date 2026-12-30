//! Price directed transport paths, transport inventory and shared pipe trees
//! while rearranging movable cells inside the strip envelopes.

use super::anneal::{self, Band, Cell, Floor, Net};
use super::topology::Origin;
use super::{Plan, Settings, Topology, P};
use crate::catalog::data;
use std::collections::BTreeMap;

fn inventory(plan: &Plan) -> BTreeMap<&str, f64> {
    let mut cost = BTreeMap::new();
    let db = data();
    for key in plan
        .inputs_s
        .keys()
        .chain(plan.processes.iter().flat_map(|p| p.inputs.keys()))
    {
        if db.is_fluid(key) {
            cost.insert(
                key.as_str(),
                if key == "water" { 0.001_f64 } else { 0.1_f64 },
            );
        } else if plan.inputs_s.contains_key(key) {
            cost.insert(key.as_str(), 1.);
        }
    }
    // A cyclic group may have no acyclic unit cost. Such paths retain the
    // neutral transport weight and still participate in length minimization.
    for _ in 0..plan.processes.len() {
        let mut total = BTreeMap::<&str, (f64, f64, bool)>::new();
        for step in &plan.processes {
            let value: Option<f64> = step
                .inputs
                .iter()
                .map(|(name, &rate)| cost.get(name.as_str()).map(|v| rate * v))
                .sum();
            for (key, &q) in &step.outputs {
                if db.is_fluid(key) || cost.contains_key(key.as_str()) {
                    continue;
                }
                let row = total.entry(key).or_default();
                row.0 += q * step.runs_s;
                row.1 += value.unwrap_or_default() * step.runs_s;
                row.2 |= value.is_none();
            }
        }
        let before = cost.len();
        for (key, (q, value, unknown)) in total {
            if !unknown && q > 0. && (value / q).is_finite() {
                cost.insert(key, value / q);
            }
        }
        if before == cost.len() {
            break;
        }
    }
    cost
}

pub(super) struct Geometry<'a> {
    pub dims: &'a [Cell],
    pub strips: &'a [Band],
    pub offsets: &'a [P],
    pub size: P,
}

pub(super) fn improve(
    t: &Topology,
    plan: &Plan,
    settings: &Settings,
    geometry: Geometry<'_>,
    members: Vec<Vec<usize>>,
) -> Vec<Vec<usize>> {
    let Geometry {
        dims,
        strips,
        offsets,
        size,
    } = geometry;
    let g = t.g;
    // The annealer compares hundredths and traverses groups in creation
    // order. Both affect which proposals the seeded walk accepts.
    let hundredths = |v: f64| (v * 100.).round_ties_even() / 100.;
    let mut model = Floor {
        cells: dims.to_vec(),
        lock_rows: settings.flow_rows,
        bands: strips.to_vec(),
        gap: settings.gap,
        pos: offsets.iter().map(|p| (p.0, p.1)).collect(),
        locality: hundredths(settings.locality),
        exchange: hundredths(settings.exchange),
        spines: hundredths(settings.spines),
        ..Default::default()
    };
    if !crate::inserters::allowed(crate::board::STACK)
        && plan.processes.iter().all(|op| !op.beacons)
    {
        model.conversions = super::fluids::Connections::build(plan, g, 1. + settings.spines * 2.);
    }
    let mut arms = BTreeMap::<(&str, u64), Vec<usize>>::new();
    let mut supplied = BTreeMap::<&str, super::supply::Transport>::new();
    for &a in &g.supply {
        let flow = g.source(a);
        supplied
            .entry(&flow.name)
            .or_insert_with(|| {
                super::supply::Transport::new(
                    settings.supplies.pins(&flow.name, size),
                    settings.belt_weight,
                )
            })
            .add(
                a.owner,
                flow.pin.p,
                -flow.rate / data().belt_rate(&flow.name),
            );
    }
    let mut banks = BTreeMap::<&str, Vec<usize>>::new();
    let mut goals = BTreeMap::<usize, Vec<(usize, i32)>>::new();
    for &id in t.goals.iter().chain(&t.nodes) {
        model.cells[id] = Cell::default();
    }
    for (i, &id) in t.goals.iter().enumerate() {
        model.pos[id] = (
            size.0 - 5,
            ((2 * i + 1) * size.1 as usize / (2 * t.goals.len())) as i32,
        );
        goals.insert(id, Vec::new());
    }
    for &(a, z) in &g.edges {
        if let Some(feeds) = goals.get_mut(&z.owner) {
            if !super::topology::junction(g.blocks[a.owner].kind) {
                let pin = g.source(a).pin;
                feeds.push((a.owner, pin.p.1 - g.sink(z).pin.p.1));
                if g.blocks[a.owner].kind == "fan" {
                    model.pos[z.owner].1 = offsets[a.owner].1 + pin.p.1;
                }
            }
        }
    }
    let costs = if settings.inventory {
        inventory(plan)
    } else {
        BTreeMap::new()
    };
    for path in &t.paths {
        let z = path.end;
        let sink = g.sink(z).pin;
        let id = model.nets.len();
        let (from, pin, weight) = match path.start {
            Origin::Local(a) => {
                let src = g.source(a);
                if g.blocks[z.owner].kind != "goal" && path.weight == 1. && settings.exchange > 0. {
                    arms.entry((&src.name, src.rate.to_bits()))
                        .or_default()
                        .push(id);
                }
                let weight = costs
                    .get(src.name.as_str())
                    .map_or(1., |q| 1. + 0.38 * q.ln_1p());
                (a.owner, src.pin, weight)
            }
            Origin::External(e) => {
                let flow = g.sink(e);
                let pins = settings.supplies.pins(&flow.name, size);
                if !pins.is_empty() || supplied.contains_key(flow.name.as_str()) {
                    let load = flow.rate * path.share / data().belt_rate(&flow.name);
                    supplied
                        .entry(&flow.name)
                        .or_insert_with(|| {
                            super::supply::Transport::new(pins, settings.belt_weight)
                        })
                        .add(z.owner, sink.p, load);
                    continue;
                }
                banks.entry(&flow.name).or_default().push(id);
                let weight = 0.75
                    + settings.locality * 0.5
                    + settings.intake * (0.65 + flow.rate / data().belt_rate(&flow.name));
                (
                    g.blocks.len(),
                    super::Pin::new(P(0, sink.p.1), crate::board::E),
                    weight,
                )
            }
        };
        if settings.reverse
            && settings.exchange < 0.92
            && !crate::inserters::allowed(crate::board::STACK)
            && !plan.processes.iter().any(|op| op.beacons)
        {
            let alternative = |e: super::Endpoint, is_input, p: super::Pin| {
                super::orientation::lanes::available(&g.blocks[e.owner], is_input, e.port)
                    .map(|q| (q.p.0 - p.p.0, q.d as usize))
            };
            let source = match path.start {
                Origin::Local(a) => alternative(a, false, pin),
                _ => None,
            };
            model
                .alternatives
                .push([source, alternative(z, true, sink)]);
        }
        let delta = sink.p - pin.p;
        model.nets.push(Net {
            from,
            to: z.owner,
            dx: delta.0,
            dy: delta.1,
            weight: hundredths(weight * path.weight * settings.belt_weight),
        });
        model.pins.push(anneal::Pin {
            x: pin.p.0,
            y: pin.p.1,
            start: pin.d as usize,
            end: sink.d as usize,
        });
    }
    if settings.free_outputs {
        model.outputs = goals.into_iter().collect();
    }
    model.movable = arms.into_values().filter(|v| v.len() > 1).collect();
    model.banks = banks.into_values().collect();
    model.supplies = supplied.into_values().collect();
    model.movable.sort_by_key(|v| v[0]);
    model.banks.sort_by_key(|v| v[0]);
    let mut fluids = BTreeMap::<&str, Vec<(usize, i32, i32)>>::new();
    for (i, b) in g.blocks.iter().enumerate() {
        for (k, pts) in &b.cell.board.terminals {
            fluids
                .entry(k)
                .or_default()
                .extend(pts.iter().map(|p| (i, p.0, p.1)));
        }
    }
    let mut fluids = fluids.into_iter().collect::<Vec<_>>();
    fluids.sort_by_key(|(_, taps)| {
        let (owner, x, y) = taps[0];
        (
            owner,
            g.blocks[owner]
                .cell
                .board
                .occ
                .get(&P(x, y))
                .copied()
                .unwrap_or(usize::MAX),
        )
    });
    for (key, taps) in fluids {
        model.fluids.push(taps);
        model.raw.push(plan.inputs_s.contains_key(key));
    }
    if settings.restarts == 1 {
        return anneal::optimize(model, members, settings.seed, settings.anneal).1;
    }
    (0..settings.restarts)
        .map(|run| {
            anneal::optimize(
                model.clone(),
                members.clone(),
                settings.seed.wrapping_add((run as u32).wrapping_mul(9277)),
                settings.anneal,
            )
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .unwrap()
        .1
}
