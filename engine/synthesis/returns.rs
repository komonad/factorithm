//! Share a straight supply run with the discharge from its consumers.
//! All contacts and rates come from the local service graph. The outlet
//! remains a single-material port for the rest of the factory.
use super::*;
use crate::fabric::lanes::collector::{Filter, Shared};
use crate::inserters::{self, LONG};
use std::collections::BTreeMap;

#[cfg(test)]
mod tests;

fn along(p: P, d: u8) -> i32 {
    let axis = P(0, 0).step(d, 1);
    p.0 * axis.0 + p.1 * axis.1
}

fn contacts(e: &Entity) -> (P, P) {
    let reach = if e.name == LONG { 2 } else { 1 };
    (e.pos.step(e.d, reach), e.pos.step(e.d, -reach))
}

fn run(b: &Board, p: P, item: &str) -> Option<BTreeSet<P>> {
    let d = b.get(p)?.d;
    let mut line = BTreeSet::new();
    for sign in [-1, 1] {
        let mut at = p;
        while let Some(e) = b.get(at).filter(|e| e.name == TURBO && e.d == d) {
            if e.cargo.iter().any(|name| name != item) {
                return None;
            }
            line.insert(at);
            at = at.step(d, sign);
        }
    }
    // A side branch outside the segment would keep sending items after
    // the splice. Only isolated lines are replaceable as a unit.
    for &q in &line {
        for dir in [N, E, S, W] {
            let prev = q.step(dir, -1);
            if !line.contains(&prev) && crate::fabric::access::feeds(b, prev, dir) {
                return None;
            }
        }
        let next = q.step(d, 1);
        if !line.contains(&next)
            && b.get(next)
                .is_some_and(|e| BeltTier::component(&e.name).is_some())
        {
            return None;
        }
    }
    (!line.is_empty()).then_some(line)
}

struct Row<'a> {
    product: &'a Flow,
    old: BTreeSet<P>,
    // Every producer owns its discharge hands and the taps that supply them.
    machines: BTreeMap<P, Vec<&'a Entity>>,
    arms: Vec<&'a Entity>,
}

impl<'a> Row<'a> {
    fn read(c: &'a Cell, port: usize) -> Option<Self> {
        let b = &c.board;
        let product = c.outputs.get(port)?;
        let old = run(b, product.pin.p, &product.name)?;
        if old.contains(&product.pin.next())
            || b.get(product.pin.p)?.d != product.pin.d
            || c.inputs.iter().any(|f| old.contains(&f.pin.p))
            || c.outputs
                .iter()
                .enumerate()
                .any(|(i, f)| i != port && old.contains(&f.pin.p))
        {
            return None;
        }
        let arms: Vec<_> = b
            .entities
            .iter()
            .filter(|e| e.name.ends_with("inserter"))
            .collect();
        let mut machines = BTreeMap::<P, Vec<&Entity>>::new();
        for &e in &arms {
            let (from, to) = contacts(e);
            if old.contains(&from) {
                return None;
            }
            if old.contains(&to) {
                let m = b.get(from)?;
                if m.recipe.is_empty()
                    || e.name == LONG
                    || e.name == STACK
                    || e.cargo.as_slice() != [product.name.as_str()]
                {
                    return None;
                }
                machines.entry(m.pos).or_default().push(e);
            }
        }
        (!machines.is_empty()).then_some(Self {
            product,
            old,
            machines,
            arms,
        })
    }

    fn inputs(&self, b: &Board) -> Vec<&'a Entity> {
        let Some((&first, _)) = self.machines.first_key_value() else {
            return vec![];
        };
        self.arms
            .iter()
            .copied()
            .filter(|e| {
                let (p, m) = contacts(e);
                e.cargo.len() == 1
                    && b.get(p).is_some_and(|v| v.name == TURBO)
                    && b.get(m).is_some_and(|v| v.pos == first)
            })
            .collect()
    }

    fn fold(
        &self,
        original: &Cell,
        plan: &Plan,
        port: usize,
        hand: &Entity,
        d: u8,
        filter: Filter,
    ) -> Option<Cell> {
        let c = original;
        let b = &c.board;
        let material = hand.cargo.first()?.as_str();
        let item = &self.product.name;
        let toward = hand.d;
        let start = contacts(hand).0;
        let feed = run(b, start, material)?;
        let feed_dir = b.get(start)?.d;
        if feed_dir % 2 != d % 2
            || toward % 2 == d % 2
            || c.outputs.iter().any(|f| feed.contains(&f.pin.p))
            || inserters::stacked(material)
            || inserters::stacked(item)
        {
            return None;
        }
        let mut pickups = Vec::new();
        let mut suppliers = Vec::new();
        let mut served = BTreeSet::new();
        for &e in &self.arms {
            let (p, z) = contacts(e);
            if feed.contains(&p) {
                let m = b.get(z)?;
                if e.d != toward
                    || !self.machines.contains_key(&m.pos)
                    || e.cargo.as_slice() != [material]
                {
                    return None;
                }
                served.insert(m.pos);
                pickups.push(e);
            }
            if feed.contains(&z) {
                if e.cargo.as_slice() != [material] || e.name == LONG || e.name == STACK {
                    return None;
                }
                suppliers.push(e);
            }
        }
        if served.len() != self.machines.len() {
            return None;
        }
        let ports = c
            .inputs
            .iter()
            .enumerate()
            .filter(|(_, f)| feed.contains(&f.pin.p))
            .collect::<Vec<_>>();
        let input = match (ports.as_slice(), suppliers.is_empty()) {
            ([(i, f)], true) if f.name == material => Some(*i),
            ([], false) if b.get(start)?.d == d => None,
            _ => return None,
        };
        let recipe = &b.get(*served.first()?)?.recipe;
        let op = plan.processes.iter().find(|op| &op.recipe == recipe)?;
        if served
            .iter()
            .any(|&p| b.get(p).is_none_or(|m| &m.recipe != recipe))
        {
            return None;
        }
        let qty = self.product.rate * op.inputs.get(material)? / op.outputs.get(item)?;
        if op.inputs.contains_key(item) {
            return None;
        }
        let automatic = data().machines.get(&op.machine)?.automatic;
        let rate = input.map_or(qty, |i| c.inputs[i].rate);
        let shared = Shared::side_feed(
            d,
            (material, toward, rate),
            (item, toward, self.product.rate),
        )?;
        let line = hand.pos.step(toward, 1);
        let mut relocated = Vec::new();
        let mut occupied = BTreeSet::new();
        let mut removed = self.old.union(&feed).copied().collect::<BTreeSet<_>>();
        for (&center, drops) in &self.machines {
            let m = b.get(center)?;
            let mut pads = m
                .tiles()
                .map(|q| q.step(toward, 1))
                .filter(|&p| along(p - line, toward) == -1)
                .filter(|&p| {
                    !b.reserved.contains(&p)
                        && (b.get(p).is_none() || drops.iter().any(|e| e.pos == p))
                })
                .collect::<Vec<_>>();
            for &arm in drops {
                removed.insert(arm.pos);
                let (i, &p) = pads
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, p)| (p.distance(arm.pos), along(**p, d)))?;
                pads.remove(i);
                let mut moved = arm.clone();
                moved.pos = p;
                moved.d = toward ^ 2;
                occupied.insert(p.step(toward, 1));
                relocated.push(moved);
            }
        }
        for e in pickups {
            let p = e.pos.step(toward, 1);
            if along(p - line, toward) != 0 || !occupied.insert(p) {
                return None;
            }
            if !automatic && e.name != LONG {
                continue;
            }
            let mut short = if e.name == LONG {
                let kind = inserters::pickup();
                if kind == STACK
                    || !inserters::allowed(kind)
                    || inserters::speed(kind, "feed") + EPS < inserters::speed(LONG, "feed")
                {
                    return None;
                }
                let mut replacement = Entity::new(kind, e.pos, e.d, json!({}));
                replacement.cargo = e.cargo.clone();
                replacement
            } else {
                e.clone()
            };
            // An automatic machine can accept the downstream product as a
            // new recipe input even when the two lanes stay separated.
            if automatic {
                short.attrs["use_filters"] = json!(true);
                short.attrs["filter_mode"] = json!("whitelist");
                short.attrs["filters"] =
                    json!([{"index":1,"name":material,"quality":"normal","comparator":"="}]);
            }
            removed.insert(e.pos);
            relocated.push(short);
        }
        let first = *occupied.iter().min_by_key(|&&p| along(p, d))?;
        let last = *occupied.iter().max_by_key(|&&p| along(p, d))?;
        let mut next = original.clone();
        let c = &mut next;
        let reserve_out = c.board.reserved.remove(&self.product.pin.next());
        let reserve_in = input.is_some_and(|i| c.board.reserved.remove(&c.inputs[i].pin.before()));
        c.board
            .hands
            .retain(|(anchors, _)| anchors.iter().all(|p| !removed.contains(p)));
        c.board.remove_unwired(&removed);
        for e in relocated {
            c.board.insert(e).ok()?;
        }
        let tail = feed.iter().map(|&p| along(p - start, feed_dir)).max()?;
        c.board.reserved.remove(&start.step(feed_dir, tail + 1));
        let join = if let Some(i) = input {
            // The rear tile forces a side load even if the feeder is the
            // only incoming belt. Leave its approach clear for the router.
            let p = (0..=2).map(|j| first.step(d, -j)).find(|&q| {
                let approach = q.step(toward, -1);
                c.board.get(approach).is_none() && !c.board.reserved.contains(&approach)
            })?;
            let bend = p.step(toward, -1);
            let approach = bend.step(d, -1);
            let through = plan
                .inputs_s
                .get(material)
                .is_some_and(|q| (*q - rate).abs() <= EPS)
                && feed_dir == d
                && c.board.get(approach).is_none()
                && !c.board.reserved.contains(&approach);
            c.inputs[i].pin = if through {
                c.board.belt(bend, toward).ok()?;
                c.board.tag(bend, material);
                Pin::new(bend, d)
            } else {
                Pin::new(p, toward)
            };
            p
        } else {
            let edge = self
                .machines
                .keys()
                .filter_map(|&p| b.get(p))
                .flat_map(Entity::tiles)
                .map(|p| along(p - first, d))
                .min()?;
            if suppliers.iter().any(|e| {
                let Some(m) = b.get(contacts(e).0) else {
                    return true;
                };
                plan.processes
                    .iter()
                    .find(|op| op.recipe == m.recipe)
                    .is_none_or(|op| {
                        op.inputs
                            .keys()
                            .chain(op.outputs.keys())
                            .any(|k| data().is_fluid(k))
                    })
            }) {
                return None;
            }
            bridge(
                c,
                &suppliers,
                first.step(d, edge.min(0)),
                d,
                toward,
                material,
            )?
        };
        let b = &mut c.board;
        for j in -1..=join.distance(last) {
            let p = join.step(d, j);
            if b.reserved.contains(&p) {
                return None;
            }
            b.belt(p, d).ok()?;
            b.tag(p, material);
            if j >= 0 {
                b.tag(p, item);
            }
        }
        let end = last.step(d, 1);
        if b.reserved.contains(&end) {
            return None;
        }
        if filter == Filter::Splitter {
            let closed = end.step(toward, -1).step(d, 1);
            if b.get(closed).is_some()
                || b.reserved.contains(&end.step(toward, -1))
                || b.reserved.contains(&end.step(d, 1))
            {
                return None;
            }
            b.reserved.insert(closed);
        }
        let meter = shared.separate(b, end, filter)?;
        if filter == Filter::Entrance {
            b.check_belt_spans().ok()?;
        }
        c.outputs[port].pin = Pin::new(meter, d);
        if b.get(meter.step(d, 1)).is_some() || b.reserved.contains(&meter.step(d, 1)) {
            return None;
        }
        let belts = |b: &Board| {
            b.entities
                .iter()
                .filter(|e| BeltTier::component(&e.name).is_some())
                .map(|e| e.size.area())
                .sum::<i32>()
                + b.tunnels
                    .iter()
                    .filter(|t| t.layer != 3)
                    .map(|t| t.a.distance(t.b) - 1)
                    .sum::<i32>()
        };
        if belts(b) >= belts(&original.board) {
            return None;
        }
        if reserve_out {
            b.reserved.insert(c.outputs[port].pin.next());
        }
        if let Some(i) = input.filter(|_| reserve_in) {
            b.reserved.insert(c.inputs[i].pin.before());
        }
        let (lo, hi) = b.bounds();
        c.origin = lo;
        c.size = hi - lo;
        Some(next)
    }
}

// Make room for the two turns of a perpendicular discharge. Only an
// independent bank with its own straight raw feed can slide as a unit.
fn bridge(c: &mut Cell, suppliers: &[&Entity], first: P, d: u8, toward: u8, k: &str) -> Option<P> {
    let b = &c.board;
    if suppliers
        .iter()
        .any(|e| e.d != toward ^ 2 || along(contacts(e).1 - first, toward) != 0)
    {
        return None;
    }
    let last = suppliers
        .iter()
        .map(|e| along(contacts(e).1 - first, d))
        .max()?;
    let depth = (last + 4).max(0);
    let head = suppliers
        .iter()
        .map(|e| along(contacts(e).1 - first, d))
        .min()?
        - depth;
    if depth > 0 {
        let mut centers = BTreeSet::new();
        let mut carry = BTreeSet::new();
        for e in suppliers {
            let m = b.get(contacts(e).0)?;
            if m.recipe.is_empty() {
                return None;
            }
            centers.insert(m.pos);
            carry.extend([m.pos, e.pos]);
        }
        let mut inputs = BTreeSet::new();
        for e in b.entities.iter().filter(|e| e.name.ends_with("inserter")) {
            let (p, z) = contacts(e);
            if b.get(p).is_some_and(|v| centers.contains(&v.pos)) && !carry.contains(&e.pos) {
                return None;
            }
            if b.get(z).is_some_and(|v| centers.contains(&v.pos)) {
                let [raw] = e.cargo.as_slice() else {
                    return None;
                };
                let line = run(b, p, raw)?;
                if b.get(p)?.d != d
                    || !c
                        .inputs
                        .iter()
                        .any(|f| line.contains(&f.pin.p) && f.name == *raw)
                {
                    return None;
                }
                inputs.extend(line);
                carry.insert(e.pos);
            }
        }
        if inputs.is_empty() || c.outputs.iter().any(|f| inputs.contains(&f.pin.p)) {
            return None;
        }
        for e in b
            .entities
            .iter()
            .filter(|e| e.name.ends_with("inserter") && !carry.contains(&e.pos))
        {
            let (p, z) = contacts(e);
            if inputs.contains(&p) || inputs.contains(&z) {
                return None;
            }
        }
        carry.extend(&inputs);
        let delta = P(0, 0).step(d, -depth);
        let moving = carry
            .iter()
            .map(|&p| b.get(p).cloned())
            .collect::<Option<Vec<_>>>()?;
        for f in &mut c.inputs {
            if inputs.contains(&f.pin.p) {
                f.pin = f.pin.shift(delta);
            }
        }
        for svc in &mut c.services {
            for p in &mut svc.centers {
                if centers.contains(p) {
                    *p = *p + delta;
                }
            }
        }
        let b = &mut c.board;
        b.hands
            .retain(|(ps, _)| ps.iter().all(|p| !carry.contains(p)));
        b.remove_unwired(&carry);
        for &p in &inputs {
            if !inputs.contains(&p.step(d, 1)) {
                let old = p.step(d, 1);
                b.reserved.remove(&old);
                b.reserved.insert(old + delta);
            }
        }
        for mut e in moving {
            e.pos = e.pos + delta;
            if e.tiles().any(|p| b.reserved.contains(&p)) {
                return None;
            }
            b.insert(e).ok()?;
        }
    }
    let b = &mut c.board;
    let mut add = |p: P, dir: u8| {
        if b.reserved.contains(&p) {
            return None;
        }
        b.belt(p, dir).ok()?;
        b.tag(p, k);
        Some(())
    };
    for j in head..-3 {
        add(first.step(d, j), d)?;
    }
    add(first.step(d, -3), toward ^ 2)?;
    for j in -3..=-1 {
        add(
            first.step(d, j).step(toward, -1),
            if j == -1 { toward } else { d },
        )?;
    }
    Some(first.step(d, -1))
}

fn folded(cell: &Cell, plan: &Plan, port: usize, reverse: bool, filter: Filter) -> Option<Cell> {
    let b = &cell.board;
    if !b.wires.is_empty() || !b.tails.is_empty() {
        return None;
    }
    let row = Row::read(cell, port)?;
    let d = row.product.pin.d ^ if reverse { 2 } else { 0 };
    row.inputs(b)
        .into_iter()
        .filter_map(|hand| row.fold(cell, plan, port, hand, d, filter))
        .min_by_key(|v| v.board.entities.len())
}

pub(super) fn changes(cell: &Cell, plan: &Plan, filter: Filter) -> Option<(i64, Cell)> {
    let mut edited = None;
    let mut score = 0;
    for i in 0..cell.outputs.len() {
        let current = edited.as_ref().unwrap_or(cell);
        let best = [false, true]
            .into_iter()
            .filter_map(|rev| {
                let next = folded(current, plan, i, rev, filter)?;
                let a = current;
                let z = &next;
                // Moving a distant supply entry can consume the entire saving
                // before the first pickup. Charge its displacement up front.
                let moved: i64 = a
                    .inputs
                    .iter()
                    .zip(&z.inputs)
                    .map(|(f, g)| i64::from(f.pin.p.distance(g.pin.p)))
                    .sum();
                let gain = a.board.entities.len() as i64 - z.board.entities.len() as i64 - moved;
                Some((gain, rev, next))
            })
            .max_by_key(|(gain, rev, _)| (*gain, !rev));
        if let Some((gain, _, next)) = best.filter(|v| v.0 > 0) {
            score += gain;
            edited = Some(next);
        }
    }
    edited.map(|next| (score, next))
}

// The count determines the routing budget. Placement can reverse a row or
// change a contact, so only the mounted geometry determines which ones fit.
pub(crate) fn alternatives(g: &Graph, plan: &Plan, filter: Filter) -> Vec<Value> {
    let n = g
        .blocks
        .iter()
        .filter(|b| b.banks.is_none() && changes(&b.cell, plan, filter).is_some())
        .count();
    (1..=n)
        .filter(|k| k.is_power_of_two() || *k == n)
        .map(|k| json!({"count":k,"filter":filter}))
        .collect()
}

pub(crate) fn independent(cells: &[Cell], plan: &Plan, filter: Filter) -> Option<Vec<Cell>> {
    let mut replacement = None;
    for (i, cell) in cells.iter().enumerate() {
        if let Some((_, next)) = changes(cell, plan, filter) {
            replacement.get_or_insert_with(|| cells.to_vec())[i] = next;
        }
    }
    replacement
}

pub(crate) fn filters(job: &crate::plan::Job) -> impl Iterator<Item = Filter> + '_ {
    [Filter::Splitter, Filter::Entrance]
        .into_iter()
        .filter(|&f| {
            let cap = match f {
                Filter::Splitter => "max_splitters",
                Filter::Entrance => "max_underground_pairs",
            };
            job.constraints.get(cap).is_none_or(|n| n != 0)
        })
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Selection {
    pub(crate) count: u32,
    filter: Filter,
}

pub(crate) fn selection(value: &Value) -> Answer<Selection> {
    if let Some(n) = value.as_u64().and_then(|v| u32::try_from(v).ok()) {
        return Ok(Selection {
            count: n,
            filter: Filter::Splitter,
        });
    }
    serde_json::from_value(value.clone()).map_err(|_| "共带生产单元数或分离方式无效".into())
}

pub(crate) fn apply(g: &mut Graph, plan: &Plan, value: &Value) -> Answer<()> {
    let Selection { count, filter } = selection(value)?;
    if count == 0 {
        return Ok(());
    }
    let count = count as usize;
    let mut gains = g
        .blocks
        .iter()
        .enumerate()
        .filter_map(|(i, b)| {
            if b.banks.is_some() {
                return None;
            }
            let (score, next) = changes(&b.cell, plan, filter)?;
            Some((std::cmp::Reverse(score), i, next))
        })
        .collect::<Vec<_>>();
    gains.sort_unstable_by_key(|v| (v.0, v.1));
    if count > gains.len() {
        return Err("可共带的生产单元数不足".into());
    }
    for (_, id, cell) in gains.into_iter().take(count) {
        g.blocks[id].cell = cell;
    }
    Ok(())
}
