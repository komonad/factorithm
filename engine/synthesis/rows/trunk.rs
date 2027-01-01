use super::*;
use std::collections::BTreeMap;

/// Adjacent tunnel exits and entrances are permitted; one tile cannot
/// simultaneously be the exit of one span and the entrance of the next.
pub(in crate::synthesis) fn run(
    b: &mut Board,
    k: &str,
    y: i32,
    low: i32,
    taps: &BTreeSet<i32>,
) -> Option<Pin> {
    let high = *taps.last()?;
    let reach = crate::inserters::tiers().primary().reach();
    let at = |x| P(x, y);
    let free = |x| b.get(at(x)).is_none() && !b.reserved.contains(&at(x));
    let mut next = BTreeMap::from([(high + 1, (0, high + 1))]);
    for x in (low..=high).rev() {
        if !free(x) {
            continue;
        }
        let mut best = next.get(&(x + 1)).map(|v| (v.0 + 2, x));
        let last = taps
            .range(x + 1..)
            .next()
            .copied()
            .unwrap_or(high)
            .min(x + reach);
        for end in x + 2..=last {
            if !free(end) {
                continue;
            }
            let Some(&(tail, _)) = next.get(&(end + 1)) else {
                continue;
            };
            let fee = tail + 5;
            if best.is_none_or(|v| v.0 > fee) {
                best = Some((fee, end));
            }
        }
        if let Some(v) = best {
            next.insert(x, v);
        }
    }
    let mut x = low;
    while x <= high {
        let end = next.get(&x)?.1;
        if end == x {
            b.belt(at(x), E).ok()?;
        } else {
            b.underground(at(x), at(end), E, 1).ok()?;
            b.tag(at(end), k);
        }
        b.tag(at(x), k);
        x = end + 1;
    }
    let stop = at(high + 1);
    if b.get(stop).is_none() {
        b.reserved.insert(stop);
    }
    Some(Pin::new(at(low), E))
}

/// Translate a row of independent pickup modules as a unit. All existing
/// hands must reach the same item on the replacement line. A failed fit
/// leaves the parent and its port numbering intact.
pub(in crate::synthesis) fn gather(
    group: &mut Block,
    pieces: Vec<(P, Block)>,
    start: i32,
    offsets: impl IntoIterator<Item = i32>,
) -> Option<()> {
    let mut strip = Block::new("row", group.cell.step);
    let mut supply = 0.;
    let mut taps = BTreeSet::new();
    let (offset, first) = pieces.first()?;
    let inlet = first.cell.inputs.first()?;
    let item = inlet.name.clone();
    let limit = data().belt_rate(&item);
    let y = inlet.pin.p.1 + offset.1;
    for (shift, mut piece) in pieces {
        let c = &mut piece.cell;
        let [flow] = c.inputs.as_slice() else {
            return None;
        };
        if !c.outputs.is_empty()
            || flow.name != item
            || flow.pin.p.1 + shift.1 != y
            || flow.pin.d % 2 != 1
        {
            return None;
        }
        supply += flow.rate;
        if supply > limit + EPS {
            return None;
        }
        let b = &mut c.board;
        let mut remove = BTreeSet::new();
        let mut local = BTreeSet::new();
        for e in &b.entities {
            if !e.cargo.contains(&item) {
                continue;
            }
            if let Some(stroke) = e.stroke() {
                if stroke.pickup.tile.1 + shift.1 != y {
                    return None;
                }
                local.insert(stroke.pickup.tile);
            } else if e.pos.1 + shift.1 == y && BeltTier::by_name(&e.name).is_some() {
                remove.insert(e.pos);
            }
        }
        if local.is_empty() || !local.is_subset(&remove) {
            return None;
        }
        taps.extend(local.iter().map(|p| p.0 + shift.0));
        for &at in &remove {
            let next = at.step(flow.pin.d, 1);
            if !remove.contains(&next) {
                b.reserved.remove(&next);
            }
        }
        b.remove_unwired(&remove);
        b.tunnels.retain(|t| !remove.contains(&t.a));
        strip.cell.board.append(b, shift).ok()?;
        for mut service in c.services.drain(..) {
            for p in &mut service.centers {
                *p = *p + shift;
            }
            strip.cell.services.push(service);
        }
    }
    let first = *taps.first()?;
    let last = *taps.last()?;
    for dy in offsets {
        let row = y + dy;
        let delta = P(0, dy);
        let mut b = group.cell.board.clone();
        if strip
            .cell
            .board
            .occ
            .keys()
            .any(|&p| b.reserved.contains(&(p + delta)))
            || b.append(&strip.cell.board, delta).is_err()
        {
            continue;
        }
        if b.tunnels.iter().any(|t| {
            t.layer == 1
                && t.a.1 == row
                && t.b.1 == row
                && t.a.0.min(t.b.0) <= last
                && t.a.0.max(t.b.0) >= start.min(first)
        }) {
            continue;
        }
        for x in start.min(first)..=first {
            let before = P(x - 1, row);
            if b.get(before).is_some() || b.reserved.contains(&before) {
                continue;
            }
            let Some(pin) = run(&mut b, &item, row, x, &taps) else {
                continue;
            };
            group.cell.board = b;
            for mut s in strip.cell.services {
                for p in &mut s.centers {
                    p.1 += dy;
                }
                group.cell.services.push(s);
            }
            group.inlet(&item, supply, pin, supply > limit / 2. + EPS);
            return Some(());
        }
    }
    None
}

/// An underground belt and an underground pipe may occupy the same
/// interval. Their surface contacts and mouths are mutually exclusive.
/// A positive state counts down to an exit. A pipe exit must be followed
/// by a surface junction, represented by state -1.
#[derive(Clone, Copy)]
struct Step {
    next: i32,
    exposed: bool,
    cost: i32,
}

struct Line<'a> {
    lo: i32,
    hi: i32,
    reach: i32,
    taps: &'a BTreeSet<i32>,
    fluid: bool,
}

impl Line<'_> {
    fn steps(&self, b: &Board, item: &str, p: P, left: i32) -> Vec<Step> {
        let x = p.0;
        let tap = self.taps.contains(&x);
        if x < self.lo || x > self.hi || left > 1 {
            return vec![Step {
                next: (left - 1).max(0),
                exposed: false,
                cost: 0,
            }];
        }
        let fixed = self.fluid && tap;
        if !fixed && (b.get(p).is_some() || b.reserved.contains(&p)) {
            return vec![];
        }
        if left == 1 {
            return vec![Step {
                next: if self.fluid { -1 } else { 0 },
                exposed: true,
                cost: 0,
            }];
        }
        let mut options = Vec::new();
        if !self.fluid
            || fixed
            || b.openings.get(&p).is_none_or(|k| k == item)
                && p.neighbors()
                    .iter()
                    .all(|q| b.pipes.iter().all(|(k, ps)| k == item || !ps.contains(q)))
        {
            options.push(Step {
                next: 0,
                exposed: true,
                cost: 2,
            });
        }
        if !fixed && left == 0 {
            let stop =
                self.taps.range(x + 1..).next().copied().unwrap_or(self.hi) - i32::from(self.fluid);
            for len in 2..=self.reach.min(stop - x) {
                options.push(Step {
                    next: len,
                    exposed: true,
                    cost: if self.fluid { 6 } else { 5 },
                });
            }
        }
        options
    }
}

pub(in crate::synthesis) fn parallel(
    b: &mut Board,
    solid: &str,
    pickups: &BTreeSet<i32>,
    fluid: &str,
    ports: &BTreeSet<i32>,
    y: i32,
) -> Option<Pin> {
    let belt = Line {
        lo: pickups.first().copied().unwrap_or(*ports.first()?),
        hi: pickups.last().copied().unwrap_or(*ports.first()? - 1),
        reach: crate::inserters::tiers().primary().reach(),
        taps: pickups,
        fluid: false,
    };
    let pipe = Line {
        lo: *ports.first()?,
        hi: *ports.last()?,
        reach: data().pipe_reach,
        taps: ports,
        fluid: true,
    };
    let start = belt.lo.min(pipe.lo);
    let last = belt.hi.max(pipe.hi);
    let mut levels = vec![BTreeMap::from([((0, 0), (0, (0, 0)))])];
    for x in start..=last {
        let mut next = BTreeMap::new();
        for (&state, &(cost, _)) in levels.last()? {
            let dry = belt.steps(b, solid, P(x, y), state.0);
            let wet = pipe.steps(b, fluid, P(x, y), state.1);
            for a in &dry {
                for z in &wet {
                    if a.exposed && z.exposed {
                        continue;
                    }
                    let target = (a.next, z.next);
                    let price = cost + a.cost + z.cost;
                    if next.get(&target).is_none_or(|&(old, _)| old > price) {
                        next.insert(target, (price, state));
                    }
                }
            }
        }
        if next.is_empty() {
            return None;
        }
        levels.push(next);
    }
    let mut key = (0, 0);
    for x in (start..=last).rev() {
        let prev = levels.pop()?.get(&key)?.1;
        let p = P(x, y);
        for (line, before, after, k, layer) in [
            (&belt, prev.0, key.0, solid, 1),
            (&pipe, prev.1, key.1, fluid, 3),
        ] {
            if x < line.lo || x > line.hi || before > 0 {
                continue;
            }
            if after > 0 {
                let end = p.step(E, after);
                b.underground(p, end, E, layer).ok()?;
                for point in [p, end] {
                    b.tag(point, k);
                    if line.fluid {
                        b.pipes.get_mut(k)?.push(point);
                    }
                }
            } else if line.fluid {
                b.pipe(p, k).ok()?;
            } else {
                b.belt(p, E).ok()?;
                b.tag(p, k);
            }
        }
        key = prev;
    }
    let stop = P(belt.hi + 1, y);
    if !pickups.is_empty() && b.get(stop).is_none() {
        b.reserved.insert(stop);
    }
    Some(Pin::new(P(belt.lo, y), E))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feeder(k: &str, q: f64) -> Block {
        let mut u = Block::new("row", 0);
        let b = &mut u.cell.board;
        b.add("assembling-machine-2", P(0, 0), N, json!({}))
            .unwrap();
        b.add("fast-inserter", P(0, 2), S, json!({})).unwrap();
        b.belt(P(0, 3), E).unwrap();
        b.tag(P(0, 2), k);
        b.tag(P(0, 3), k);
        u.inlet(k, q, Pin::new(P(0, 3), E), false);
        u.finish().unwrap()
    }

    #[test]
    fn gathered_inlets_use_the_first_clear_row_and_keep_the_total_load() {
        let mut group = Block::new("row", 0);
        let item = "copper-plate";
        let cap = data().belt_rate(item);
        let parts = vec![
            (P(1, 1), feeder(item, cap * 0.3)),
            (P(10, 1), feeder(item, cap * 0.4)),
        ];
        group
            .cell
            .board
            .add("steel-chest", P(0, 0), N, json!({}))
            .unwrap();
        gather(&mut group, parts, 0, [0, 1]).unwrap();
        assert_eq!(group.cell.inputs.len(), 1);
        assert!((group.cell.inputs[0].rate - cap * 0.7).abs() < EPS);
        assert!(group.full.contains(&0));
        for x in [1, 10] {
            assert_eq!(group.cell.board.get(P(x, 5)).unwrap().cargo, [item]);
            assert_eq!(
                group
                    .cell
                    .board
                    .get(P(x, 4))
                    .unwrap()
                    .stroke()
                    .unwrap()
                    .pickup
                    .tile,
                P(x, 5)
            );
        }
    }

    #[test]
    fn gather_rejects_mixed_or_over_capacity_runs_without_claiming_tiles() {
        for (key, scale) in [("iron-plate", 0.1), ("copper-plate", 0.9)] {
            let mut group = Block::new("row", 0);
            let cap = data().belt_rate("copper-plate");
            let parts = vec![
                (P(0, 0), feeder("copper-plate", cap * 0.3)),
                (P(5, 0), feeder(key, cap * scale)),
            ];
            assert!(gather(&mut group, parts, 0, [0]).is_none());
            assert!(group.cell.board.occ.is_empty());
            assert!(group.cell.inputs.is_empty());
        }
    }

    #[test]
    fn one_axis_allows_separate_underground_layers() {
        let mut board = Board::default();
        let pickups = BTreeSet::from([0, 8, 14]);
        let ports = BTreeSet::from([2, 11, 17]);
        for &x in &ports {
            board.pipe(P(x, 1), "water").unwrap();
        }
        let pin = parallel(&mut board, "coal", &pickups, "water", &ports, 1).unwrap();
        assert_eq!(pin.p, P(0, 1));
        for x in pickups {
            assert!(board
                .get(P(x, 1))
                .unwrap()
                .cargo
                .iter()
                .any(|s| s == "coal"));
        }
        for x in ports {
            assert_eq!(board.get(P(x, 1)).unwrap().name, "pipe");
        }
        assert!(board.tunnels.iter().any(|t| t.layer == 1));
        assert!(board.tunnels.iter().any(|t| t.layer == 3));
        crate::pipeline::check(&board, 120).unwrap();
    }

    #[test]
    fn simultaneous_pickup_and_junction_is_infeasible() {
        let mut b = Board::default();
        let taps = BTreeSet::from([1, 4]);
        for x in taps.iter() {
            b.pipe(P(*x, 1), "water").unwrap();
        }
        assert!(parallel(&mut b, "coal", &taps, "water", &taps, 1).is_none());
        assert_eq!(b.entities.len(), 2);
    }
}
