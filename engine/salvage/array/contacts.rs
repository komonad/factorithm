//! Replace a purchased solid on a production cell with a local recycling
//! operation. The consumer keeps its service contract and port index. Only
//! the raw ingredient crosses the boundary of the resulting cell.

use super::*;
use crate::plan::EPS;
use crate::recovery::pairs::Machine;
use crate::synthesis::{Block as CellBlock, Endpoint, Graph};
use std::collections::BTreeSet;

fn withdraw(block: &mut CellBlock, index: usize, item: &str) -> Option<()> {
    let b = &mut block.cell.board;
    let mut removed = BTreeSet::new();
    for e in &mut b.entities {
        if !e.cargo.iter().any(|k| k == item) {
            continue;
        }
        if e.name.ends_with("inserter") || e.name.ends_with("transport-belt") {
            e.cargo.retain(|k| k != item);
            if e.cargo.is_empty() {
                removed.insert(e.pos);
            }
        } else {
            return None;
        }
    }
    if b.wires.iter().any(|[a, _, z, _]| {
        removed.contains(&b.entities[a - 1].pos) || removed.contains(&b.entities[z - 1].pos)
    }) || block
        .cell
        .inputs
        .iter()
        .enumerate()
        .any(|(i, f)| i != index && removed.contains(&f.pin.p))
        || block
            .cell
            .outputs
            .iter()
            .any(|f| removed.contains(&f.pin.p))
    {
        return None;
    }
    b.remove_unwired(&removed);
    b.hands
        .retain(|(hands, _)| hands.iter().all(|p| !removed.contains(p)));
    block.banks = None;
    block.forms.clear();
    block.full.remove(&index);
    Some(())
}

fn reachable(c: &CellBlock, index: usize, entrance: Pin) -> bool {
    let b = &c.cell.board;
    let clear = |p| !b.occ.contains_key(&p) && !b.reserved.contains(&p);
    let mut free = BTreeSet::from([entrance.before()]);
    if !clear(entrance.before()) {
        return false;
    }
    for (j, p) in c.cell.inputs.iter().enumerate() {
        if j != index && (!clear(p.pin.before()) || p.pin.before() == entrance.before()) {
            return false;
        }
        free.insert(p.pin.before());
    }
    c.cell
        .outputs
        .iter()
        .all(|p| clear(p.pin.next()) && !free.contains(&p.pin.next()))
}

fn add_feed(
    mut block: CellBlock,
    index: usize,
    raw: &str,
    rate: f64,
    arm: P,
    face: u8,
    count: i32,
    along: u8,
) -> Option<CellBlock> {
    let b = &mut block.cell.board;
    let inlet = Pin::new(arm.step(face, 1), along);
    for j in 0..count {
        let p = arm.step(along, j);
        let from = p.step(face, 1);
        if b.reserved.contains(&from) || b.reserved.contains(&p) {
            return None;
        }
        b.add(BULK, p, face, json!({})).ok()?;
        b.belt(from, along).ok()?;
        b.tag(from, raw);
        b.tag(p, raw);
    }
    let end = inlet.p.step(along, count);
    if b.get(end).is_none() {
        b.reserved.insert(end);
    } else if b
        .get(end)
        .is_some_and(|e| BeltTier::component(&e.name).is_some())
    {
        return None;
    }
    if !reachable(&block, index, inlet) {
        return None;
    }
    block.cell.inputs[index] = Flow::new(raw, rate, inlet.p, inlet.d);
    block.full.insert(index);
    block.finish().ok()
}

fn local(
    graph: &Graph,
    ep: Endpoint,
    raw: &str,
    op: &Process,
    branch: Branch,
    hand: bool,
    phase: usize,
) -> Option<CellBlock> {
    let flow = graph.sink(ep);
    let mut base = graph.blocks[ep.owner].clone();
    let rules = crate::catalog::data();
    let mut machines = base.cell.board.entities.iter().filter(|e| {
        rules
            .recipes
            .get(&e.recipe)
            .is_some_and(|r| r.inputs.iter().any(|(k, _)| k == &flow.name))
    });
    let consumer = machines.next()?.clone();
    if machines.next().is_some() || consumer.attrs["control_behavior"]["set_recipe"] == true {
        return None;
    }
    withdraw(&mut base, ep.port, &flow.name)?;
    let mut options = std::collections::BTreeMap::new();
    for direction in [N, E, S, W] {
        for receive in consumer.tiles() {
            let discharge = receive.step(direction ^ 2, i32::from(hand));
            for pose in Machine::outlets(P::default(), direction) {
                let pose = Machine {
                    pos: discharge - pose.drop_tile(),
                    ..pose
                };
                let body = pose.footprint().collect::<BTreeSet<_>>();
                let mut block = base.clone();
                let b = &mut block.cell.board;
                if body.iter().any(|p| b.reserved.contains(p)) || pose.process(b, op).is_err() {
                    continue;
                }
                let index = b.occ[&pose.pos];
                b.entities[index].recovery =
                    Some(std::sync::Arc::new(crate::salvage::Role::Outlet {
                        capacity_s: branch.rate,
                        outputs_s: products(op, branch.rate),
                    }));
                if hand {
                    if b.reserved.contains(&discharge)
                        || b.add(BULK, discharge, direction ^ 2, json!({})).is_err()
                    {
                        continue;
                    }
                    b.tag(discharge, &flow.name);
                }
                for &tile in &body {
                    for face in [N, E, S, W] {
                        let arm = tile.step(face, 1);
                        if block.cell.board.get(arm).is_some() {
                            continue;
                        }
                        let span = branch.contacts;
                        let along = [(face + 1) % 4, (face + 3) % 4, face ^ 2];
                        for d in along.into_iter().take(if span == 1 { 3 } else { 2 }) {
                            if !body.contains(&tile.step(d, span - 1)) {
                                continue;
                            }
                            let Some(choice) = add_feed(
                                block.clone(),
                                ep.port,
                                raw,
                                op.runs_s,
                                arm,
                                face,
                                span,
                                d,
                            ) else {
                                continue;
                            };
                            let c = &choice.cell;
                            let P(w, h) = c.size;
                            let pin = c.inputs[ep.port].pin;
                            let depth = match pin.d {
                                N => c.origin.1 + h - 1 - pin.p.1,
                                E => pin.p.0 - c.origin.0,
                                S => pin.p.1 - c.origin.1,
                                _ => c.origin.0 + w - 1 - pin.p.0,
                            };
                            let guide = phase % 4;
                            let shape = match guide {
                                1 => h,
                                2 => w,
                                _ => 0,
                            };
                            let turn = if guide == 3 {
                                (4 + direction - S) % 4
                            } else {
                                0
                            };
                            let perimeter = body
                                .iter()
                                .flat_map(|p| p.neighbors())
                                .filter(|p| {
                                    base.cell
                                        .board
                                        .get(*p)
                                        .is_some_and(|e| e.pos == consumer.pos)
                                })
                                .count();
                            let key = (
                                depth,
                                shape,
                                turn,
                                w * h,
                                w + h,
                                std::cmp::Reverse(perimeter),
                                pin.before().distance(consumer.pos),
                            );
                            options.entry(key).or_insert(choice);
                        }
                    }
                }
            }
        }
    }
    options.into_values().next()
}

impl Plant<'_> {
    pub(super) fn fit_consumer(
        &self,
        graph: &mut Graph,
        i: usize,
        job: &Job,
        policy: &str,
    ) -> bool {
        let (raw, op) = self.net.branches[i];
        let branch = self.branches[i];
        if branch.sides != 1 || op.outputs.len() != 1 {
            return false;
        }
        let (item, yield_each) = op.outputs.first_key_value().unwrap();
        let mut inputs = graph
            .external
            .iter()
            .copied()
            .filter(|&e| graph.sink(e).name == *item);
        let Some(ep) = inputs.next() else {
            return false;
        };
        let flow = graph.sink(ep);
        let hand = policy == "pickup";
        if inputs.next().is_some()
            || (op.runs_s * yield_each - flow.rate).abs() > EPS
            || op.runs_s > branch.rate + EPS
            || hand
                && flow.rate
                    > crate::inserters::throughput(BULK, "direct") * job.utilization.min(0.9)
        {
            return false;
        }
        let phase = job
            .floor
            .get("variant")
            .and_then(|v| v.as_u64())
            .unwrap_or_default() as usize;
        let Some(c) = local(graph, ep, raw, op, branch, hand, phase) else {
            return false;
        };
        graph.blocks[ep.owner] = c;
        true
    }
}

fn filter(item: &str, exclude: bool) -> serde_json::Value {
    json!({"use_filters":true,"filter_mode":if exclude {"blacklist"} else {"whitelist"},
        "filters":[{"index":1,"name":item,"quality":"normal","comparator":"="}]})
}

/// A single-item pickup can wait for a full hand. Its belt only receives
/// one lane regardless of the number of accessible downstream lanes.
pub(super) fn single_capacity(item: &str) -> f64 {
    let arm = crate::inserters::output(item);
    let layers = if arm == STACK { crate::inserters::stack_height() } else { 1 };
    let lane = super::super::production::lane_rate() * layers.min(crate::catalog::data().stack(item)) as f64;
    crate::inserters::drop_limit(item).min(lane)
}

pub(super) fn take_product<'a>(
    op: &'a Process,
    demand: &Rates,
    n: usize,
    branch: Branch,
) -> Option<&'a String> {
    if branch.sides != 1 || op.outputs.len() < 2 {
        return None;
    }
    let duty = op.runs_s / n as f64;
    let (item, qty) = op
        .outputs
        .iter()
        .filter(|(k, q)| {
            demand
                .get(*k)
                .is_some_and(|r| (r - op.runs_s * **q).abs() < EPS)
        })
        .max_by(|a, b| a.1.total_cmp(b.1))?;
    let other = op.outputs.values().sum::<f64>() - qty;
    let limit =
        crate::inserters::throughput(BULK, "extract").min(super::super::production::lane_rate());
    let swing =
        crate::inserters::throughput(BULK, "direct") / crate::inserters::hand_capacity(BULK) as f64;
    let moves = op
        .outputs
        .iter()
        .filter(|(k, _)| *k != item)
        .map(|(_, v)| v.min(1.))
        .sum::<f64>();
    if qty * duty > single_capacity(item) + EPS || other * duty > limit + EPS || moves * duty > swing + EPS {
        return None;
    }
    Some(item)
}

impl Plant<'_> {
    /// Take the limiting product before the co-products enter the residue
    /// stream. If its downstream inventory fills, the branch can stop.
    /// Other demanded products still need an overflow path.
    pub(super) fn separate(&self, i: usize, item: &str) -> Option<Block> {
        let (raw, op) = self.net.branches[i];
        let branch = self.branches[i];
        let demand = &self.net.factory.inputs_s;
        let mut options = Vec::new();
        let P(width, height) = dimensions(&op.machine, E);
        let center = P(1 + width / 2, 2 + height / 2);
        for pose in Machine::outlets(center, E) {
            let mut unit = Block::default();
            let b = &mut unit.board;
            east(b, 0, 0, 1 + branch.contacts, raw).ok()?;
            let chute = pose.process(b, op).ok()?;
            for x in 1..=branch.contacts {
                let arm = P(x, 1);
                b.add(BULK, arm, N, json!({})).ok()?;
                b.tag(arm, raw);
            }
            // The discharge arm occupies the automatic drop tile. The
            // other arm owns the complementary filter on a free face.
            b.add(BULK, chute, W, filter(item, true)).ok()?;
            let waste = chute.step(E, 1);
            b.belt(waste, E).ok()?;
            for k in op.outputs.keys().filter(|k| *k != item) {
                b.tag(chute, k);
                b.tag(waste, k);
            }
            let pin = pose
                .footprint()
                .filter(|p| p.1 == 2 && p.0 > branch.contacts + 1)
                .map(|p| p.step(N, 2))
                .max()?;
            let arm = pin.step(S, 1);
            b.add(crate::inserters::output(item), arm, S, filter(item, false)).ok()?;
            b.tag(arm, item);
            b.belt(pin, N).ok()?;
            b.tag(pin, item);
            unit.exits.insert(item.to_owned(), pin);
            let mut tip = waste.step(E, 1);
            if let Some(sorter) = &self.taps[i] {
                tip = sorter
                    .without(item)
                    .place(b, tip, N, &mut unit.exits)
                    .ok()?;
            } else {
                for k in op
                    .outputs
                    .keys()
                    .filter(|k| *k != item && demand.contains_key(*k))
                {
                    unit.exits.insert(k.clone(), tap(b, tip, k, N).ok()?);
                    tip.0 += 4;
                }
            }
            let mix = &self.returns[i];
            if self
                .sinks
                .install(b, tip, &mix.peak, &mix.available)
                .is_err()
            {
                continue;
            }
            let (lo, hi) = b.bounds();
            unit.seal();
            options.push(((hi - lo).area(), unit));
        }
        options.into_iter().min_by_key(|p| p.0).map(|p| p.1)
    }
}
