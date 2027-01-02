//! Two opposed delivery banks share a refinery, a beacon row for both
//! furnaces and a single fuel line. Local recycling takes half the fuel
//! directly, before the other half enters the line supplying the heaters.

use super::{rows::Frame, supply::attach, *};
use crate::fabric::Link;
use std::collections::BTreeSet;

mod outlet;
mod packing;
mod section;
use section::{contact, Layout};
#[cfg(test)]
mod tests;

fn eligible(c: &Cycle<'_>, f: &Frame) -> bool {
    f.panels == 2
        && [c.product, c.cooling, c.refining, c.smelt, c.makeup]
            .iter()
            .all(|op| op.beacons)
}

/// Compare feasible row footprints while both supply topologies remain open.
/// The full board includes one fixture column on each end.
pub(super) fn precedes_stack(c: &Cycle<'_>, f: &Frame, stack: P, trial: usize) -> bool {
    if trial % 4 == 3 || !eligible(c, f) {
        return false;
    }
    let status = |size: P| {
        let fixtures = if crate::heat::perimeter::preferred(c.job) {
            0
        } else {
            2
        };
        crate::search::span_rank(c.job, size - P(fixtures, 0))
    };
    section::profiles(c, f)
        .iter()
        .find_map(|p| section::layouts(c, p).ok())
        .and_then(|layouts| layouts.first().map(|l| l.f.size()))
        .is_some_and(|size| status(size) < status(stack))
}

fn heaters(b: &mut Board, c: &Cycle<'_>, l: &Layout, trial: usize) -> Answer<i32> {
    let f = &l.f;
    let k = c.combustible;
    let cap = data().belt_rate(k);
    let rate = c.fuel.runs_s * c.fuel.outputs[k];
    if rate > cap + EPS {
        return Err("供热公用带流量超出带宽".into());
    }
    let mut stops = BTreeSet::new();
    let recovery = 2 * dimensions("recycler", E).0;
    let end = if f.inlet_cooling {
        f.size().0 - 3 - recovery
    } else {
        f.last - recovery
    };
    let arm = contact(c.fuel) - 2;
    for (s, at) in [-1, 1].into_iter().zip(l.donor) {
        attach(
            b,
            c.fuel,
            f.at(at, s, contact(c.fuel)),
            E,
            Some(c.exhaust),
            None,
        )?;
        for dx in [-arm, arm] {
            hand(b, f.at(at + dx, s, 1), forward(s), k, true, false)?;
            stops.insert(at + dx);
        }
    }
    let heater = dimensions(TOWER, N);
    let pitch = l.product_pitch;
    // This part of the factory already has both production banks. Reserve
    // enough taps for their measured footprint and one near each end.
    let heat = &data().heat_watts;
    let watts = b
        .entities
        .iter()
        .filter(|e| e.pos.0 >= l.makeup)
        .map(|e| heat.get(&e.name).copied().unwrap_or_default())
        .sum::<f64>();
    let downstream = (watts / crate::heat::tower_watts()).ceil() as i32;
    let mut tower = |target: i32, sign: i32| -> Answer<()> {
        let (col, center) = (target - pitch / 2..=target + pitch / 2)
            .filter(|&x| x > l.start && x < end && !stops.contains(&x))
            .map(|x| (x, f.at(x, sign, heater.1 / 2 + 2)))
            .filter(|&(x, p)| {
                tiles(p, heater)
                    .chain([f.at(x, sign, 1)])
                    .all(|q| b.get(q).is_none())
            })
            .min_by_key(|&(x, _)| (x.abs_diff(target), x))
            .ok_or("供热塔缺少邻接燃料带的空位")?;
        crate::heat::self_fueled::install(b, center, forward(-sign), 0, k, 0)?;
        stops.insert(col);
        Ok(())
    };
    tower(l.first_heat, 1)?;
    tower(l.first_heat + 1, -1)?;
    // Snap each tap to a gap in the shared return line.
    let first = l.makeup + 2 * pitch;
    let run = end - pitch - first;
    let mut intervals = (downstream - 1).max(1);
    if crate::heat::self_fueled::distributed(c.job, trial) {
        // Return risers recur every other machine. Each exposed bay admits
        // a fuel tap so heat can enter both banks along the full header.
        let bay = 2 * pitch;
        intervals = intervals.max((run + bay - 1) / bay);
    }
    let port = contact(c.cooling) - 1;
    let base = f.first - pitch - port;
    for j in 0..=intervals {
        let target = first + run * j / intervals;
        let col = if target >= base - port {
            base + (target - base + pitch) / (2 * pitch) * (2 * pitch)
        } else {
            target
        };
        let sign = if j % 2 == 0 { 1 } else { -1 };
        tower(col, sign)?;
    }
    let pickup = contact(c.makeup) - 2;
    stops.extend([l.makeup - pickup, l.makeup + pickup, l.start]);
    let load = (rate * 0.625).min(cap / 2.);
    let available = outlet::Reach::new(b, f.size(), f.mid);
    let mut pool = Vec::new();
    let mut masks = BTreeSet::new();
    let valid = |p: P| p.0 < f.size().0 - 1 && p.inside(f.size());
    for x in *stops.last().unwrap() + 1..f.size().0 - 1 {
        let start = P(x, f.mid);
        let layouts = crate::recovery::opposed(b, start, E, k, load, c.job).unwrap_or_default();
        for unit in layouts {
            if unit.occ.keys().copied().all(valid)
                && masks.insert(unit.occ.keys().copied().collect::<Vec<_>>())
            {
                let d = available.cost(&unit);
                pool.push(((d, x.abs_diff(end), x), unit));
            }
        }
        if x <= f.size().0 - 3 {
            let mut extra = b.clone();
            let next = extra.entities.len();
            if crate::recovery::install(&mut extra, start, E, -1, k, load, c.job).is_err()
                || crate::recovery::absorb(&mut extra, start.step(E, 1), E, 1, k, load, c.job)
                    .is_err()
            {
                continue;
            }
            let mut unit = Board::default();
            for e in extra.entities.drain(next..) {
                unit.insert(e)?;
            }
            if unit.occ.keys().copied().all(valid) {
                let d = available.cost(&unit);
                pool.push(((d, x.abs_diff(end), x), unit));
            }
        }
    }
    pool.sort_by_key(|v| v.0);
    let mut error = None;
    for ((distance, _, x), unit) in pool {
        let mut candidate = b.clone();
        let taps = stops.iter().copied().chain([x]).collect::<Vec<_>>();
        if supply::span(&mut candidate, P(0, f.mid), &taps, trial).is_err()
            || start::bridge(&mut candidate, f.mid).is_err()
        {
            continue;
        }
        if candidate.append(&unit, P::default()).is_err() {
            continue;
        }
        let mut preview = candidate.clone();
        preview.open_spans()?;
        if let Err(why) = crate::heat::grow(&mut preview, f.size(), &[], &[]) {
            error.get_or_insert(why);
            continue;
        }
        *b = candidate;
        return Ok(distance);
    }
    Err(error.unwrap_or_else(|| "燃料线末端缺少可供热的回收位置".into()))
}

fn bank(b: &mut Board, c: &Cycle<'_>, l: &Layout, s: i32, trial: usize) -> Answer<Pin> {
    let f = &l.f;
    let p = |x, y| f.at(x, s, y);
    let x = l.makeup;
    let m = l.refine;
    let k = solid(c.refining)?;

    let inlet = feed(c.refining)?;
    let toward = forward(-s);
    let away = forward(s);

    let fuel = contact(c.makeup);
    let outlet = contact(c.refining);
    attach(b, c.makeup, p(x, fuel), E, None, Some(c.back))?;
    hand(
        b,
        p(x + (fuel - 2) * s, 1),
        toward,
        c.combustible,
        false,
        false,
    )?;
    hand(b, p(x, 2 * fuel - 1), away, k, false, false)?;
    attach(b, c.refining, p(x, m), E, None, None)?;
    hand(b, p(x, m - outlet + 1), away, k, false, false)?;
    b.underground(p(x, m - outlet), p(x, 2 * fuel), toward, 1)?;
    hand(b, p(x - outlet + 1, m), W, inlet, false, false)?;
    let tap = p(x - outlet, m);
    b.belt(tap, if s < 0 { S } else { E })?;
    for &P(col, dy) in &l.mounts {
        b.beacon(p(col, dy))?;
    }
    // Each furnace row supplies a different product lane. The outer row
    // turns past the shared return before entering the loading belt.
    for side in [-1, 1] {
        let line = m + l.feed_offset * side;
        let furnace = m + l.furnace_offset * side;
        let track = furnace - contact(c.smelt) * side;
        let inside = forward(-side * s);
        let outside = forward(side * s);
        let bend = l.feeder(s, side).p.0;
        hand(b, p(x + outlet - 1, track), W, k, true, false)?;
        b.underground(p(x + outlet, track), p(f.supply - 2, track), E, 1)?;
        b.belt(p(f.supply - 1, track), E)?;
        b.belt(p(bend, line), E)?;
        let mut stops = vec![bend + 1];
        for j in 0..f.furnaces {
            let col = f.supply + l.furnace_pitch * j;
            b.machine(c.smelt, p(col, furnace), N)?;
            hand(
                b,
                p(col, furnace - (contact(c.smelt) - 1) * side),
                inside,
                k,
                false,
                false,
            )?;
            hand(
                b,
                p(col, furnace + (contact(c.smelt) - 1) * side),
                inside,
                solid(c.smelt)?,
                true,
                false,
            )?;
            if j > 0 {
                b.underground(p(col + 1 - l.furnace_pitch, track), p(col, track), E, 1)?;
            } else {
                b.belt(p(col, track), E)?;
            }
            if j == f.furnaces - 1 {
                b.belt(p(col + 1, track), E)?;
            }
            stops.push(col);
        }
        let entry =
            f.first + l.product_pitch - f.feed_edge[usize::from(side > 0)].unwrap_or_default();
        if side < 0 {
            stops.push(entry);
            supply::span(b, p(0, line), &stops, trial)?;
        } else {
            let corner = l.trunk - dimensions(BEACON, N).0 / 2 - 1;
            let offset = l.inner + 2 * l.product_pitch + contact(c.product) - line;
            stops.push(corner);
            supply::span(b, p(0, line), &stops, trial)?;
            b.belt(p(corner, line), outside)?;
            if offset >= 4 {
                b.underground(
                    p(corner, line + 1),
                    p(corner, line + offset - 1),
                    outside,
                    1,
                )?;
            } else {
                for row in 1..offset {
                    b.belt(p(corner, line + row), outside)?;
                }
            }
            b.belt(p(corner, line + offset), E)?;
            let exit = f.first + contact(c.cooling) - 2;
            b.underground(p(corner + 1, line + offset), p(exit, line + offset), E, 1)?;
            for i in exit + 1..entry {
                b.belt(p(i, line + offset), E)?;
            }
        }
    }
    // The makeup pump faces the near bank, with a second hot return
    // dropping through the aisle beside the furnace beacons.
    let near = l.inner - l.product_pitch;
    let far = l.inner + 3 * l.product_pitch;
    let trunk = l.trunk;
    supply::header_at(b, c, f, s, near, Some(trunk))?;
    let mut row = near;
    while row < far {
        let next = (row + 2 * l.product_pitch).min(far);
        let joined = |pos| {
            b.get(pos)
                .is_some_and(|e| e.name == "pipe" && e.cargo.iter().any(|k| k == c.back))
        };
        let first = (row + 1..next)
            .find(|&y| !joined(p(trunk, y)))
            .unwrap_or(next);
        if first + 1 < next {
            tube(b, p(trunk, first), p(trunk, next - 1), away, c.back)?;
        } else if first < next {
            b.pipe(p(trunk, first), c.back)?;
        }
        row = next;
        b.pipe(p(trunk, row), c.back)?;
    }
    for i in trunk + 1..f.first - contact(c.cooling) + 1 {
        b.pipe(p(i, far), c.back)?;
    }
    let support = p(
        x + reach_radius(dimensions(&c.makeup.machine, E).0),
        dimensions(BEACON, N).1 / 2 + 1,
    );
    if tiles(support, dimensions(BEACON, N)).all(|q| b.get(q).is_none()) {
        b.beacon(support)?;
    }
    Ok(Pin::new(tap, E))
}

fn ports(b: &mut Board, c: &Cycle<'_>, l: &Layout, plan: &Plan) -> Answer<()> {
    let f = &l.f;
    for item in plan.inputs_s.keys() {
        if b.ports.iter().any(|(_, name, _)| name == item) {
            continue;
        }
        let y = if c.makeup.inputs.contains_key(item) {
            f.mid + l.refine
        } else if c.refining.inputs.contains_key(item) {
            f.mid - l.refine - contact(c.refining)
        } else {
            return Err(format!("供料区缺少 {item} 的接入口"));
        };
        b.port(P(0, y), item, false)?;
    }
    Ok(())
}

/// A header can shift all feed coordinates by the same amount. Compare
/// failed routes relative to the fuel line, including the local obstacles.
/// Repeated conflicts yield the retry budget to a different profile.
type Header = (bool, i32, i32, [Option<i32>; 2]);
type Obstruction = (usize, i32, [P; 2], Vec<(P, u16)>);
#[derive(Default)]
struct History {
    routed: BTreeSet<Header>,
    conflicts: BTreeSet<Obstruction>,
}

impl History {
    fn repeated(
        &mut self,
        b: &Board,
        l: &Layout,
        retry: usize,
        failure: crate::fabric::Conflict,
    ) -> bool {
        let crate::fabric::Conflict::Capacity(points) = failure else {
            return false;
        };
        if points.is_empty() || points.iter().any(|p| p.0 >= l.trunk) {
            return false;
        }
        let mut footprint = points
            .into_iter()
            .map(|p| {
                let mut mask = 0u16;
                for (i, q) in square(p, 3).enumerate() {
                    if b.occ.contains_key(&q) || b.reserved.contains(&q) {
                        mask |= 1 << i;
                    }
                }
                (p - P(0, l.f.mid), mask)
            })
            .collect::<Vec<_>>();
        footprint.sort_unstable();
        let taps = [-1, 1].map(|side| l.feeder(1, side).p - P(0, l.f.mid));
        !self.conflicts.insert((retry, l.inner, taps, footprint))
    }
}

pub(super) fn try_place(
    b: &mut Board,
    c: &Cycle<'_>,
    template: &Frame,
    plan: &Plan,
    trial: usize,
) -> Answer<Option<(P, usize)>> {
    if trial % 4 == 3 || !eligible(c, template) {
        return Ok(None);
    }
    let mut error = None;
    let mut history = History::default();
    let profiles = section::profiles(c, template);
    for (i, profile) in profiles.iter().enumerate() {
        if c.job.first_route.is_some() && history.routed.len() >= 2 {
            break;
        }
        let key = (
            profile.inlet_cooling,
            profile.inner_header,
            profile.outer_header,
            profile.feed_edge,
        );
        if history.routed.contains(&key) {
            continue;
        }
        crate::progress::batch("匹配回流管与供热走廊", i + 1, profiles.len());
        let Ok(candidates) = section::layouts(c, profile) else {
            continue;
        };
        let cursor = trial / 4 % candidates.len();
        let mut aisles = BTreeSet::new();
        let order = candidates[cursor..]
            .iter()
            .chain(&candidates[..cursor])
            .filter(|l| aisles.insert((l.makeup, l.f.supply, l.trunk)));
        match try_profile(b, c, order, plan, trial, &mut history) {
            Ok(Some(r)) => return Ok(Some(r)),
            Ok(None) => (),
            Err(why) => {
                error.get_or_insert(why);
            }
        }
    }
    match error {
        Some(e) => Err(e),
        None => Ok(None),
    }
}

struct Aisle {
    layout: Layout,
    base: Board,
    taps: Vec<Pin>,
    excluded: BTreeSet<P>,
    reached_heat: bool,
    exhausted: bool,
}

fn prepare_aisle(b: &Board, c: &Cycle<'_>, original: &Layout, trial: usize) -> Answer<Aisle> {
    let alternatives = if crate::heat::perimeter::preferred(c.job) {
        dimensions("recycler", N).0
    } else {
        0
    };
    let mut choices = Vec::new();
    for gap in 0..=alternatives {
        let mut l = original.clone();
        l.f.outlet_space = gap;
        let f = &l.f;
        let size = f.size();
        let mut base = b.clone();
        let mut taps = Vec::new();
        let proposal = || -> Answer<_> {
            start::reserve(&mut base, f.mid, c.job)?;
            for s in [-1, 1] {
                strip::fold::product(&mut base, c, f, l.inner, s)?;
                taps.push(bank(&mut base, c, &l, s, trial)?);
            }
            if crate::heat::perimeter::preferred(c.job) {
                crate::heat::perimeter::reserve_face(&mut base, size, true)?;
            }
            let distance = heaters(&mut base, c, &l, trial)?;
            Ok((distance, base, taps))
        };
        let Ok((distance, base, taps)) = proposal() else {
            continue;
        };
        choices.push((size.area() + distance * 2, l, base, taps));
        if distance <= size.1 / 2 {
            break;
        }
    }
    let (_, layout, placed, taps) = choices
        .into_iter()
        .min_by_key(|v| v.0)
        .ok_or("回流排末端无法供热")?;
    let l = &layout;
    let f = &l.f;
    let mut base = placed;
    let origin = P(0, f.mid - l.refine);
    base.port(origin, feed(c.refining)?, false)?;
    Ok(Aisle {
        layout,
        base,
        taps,
        excluded: BTreeSet::new(),
        reached_heat: false,
        exhausted: false,
    })
}

fn try_profile<'a>(
    b: &mut Board,
    c: &Cycle<'_>,
    layouts: impl Iterator<Item = &'a Layout>,
    plan: &Plan,
    trial: usize,
    history: &mut History,
) -> Answer<Option<(P, usize)>> {
    let mut first = None;
    let mut aisles = Vec::new();
    for l in layouts {
        match prepare_aisle(b, c, l, trial) {
            Ok(aisle) => aisles.push(aisle),
            Err(why) => {
                first.get_or_insert(why);
            }
        }
    }
    let Some(initial) = aisles.first() else {
        return Err(first.unwrap_or_else(|| "没有可用的供料走廊".into()));
    };
    let f = &initial.layout.f;
    history
        .routed
        .insert((f.inlet_cooling, f.inner_header, f.outer_header, f.feed_edge));
    // Compare distinct aisle geometries before spending the next pass on
    // a new feeder pose. A material route reaching heat negotiation has
    // fewer remaining constraints than one with a blocked material port.
    let phases = 4;
    let attempts = (0..phases)
        .flat_map(|i| {
            let pose = trial.wrapping_add(i);
            [true, false].into_iter().filter_map(move |fresh| {
                (!fresh || i > 0 && pose.is_multiple_of(2)).then_some((pose, fresh))
            })
        })
        .collect::<Vec<_>>();
    let retries = attempts.len() * aisles.len();
    for (retry, (phase, fresh)) in attempts.into_iter().enumerate() {
        aisles.sort_by_key(|v| !v.reached_heat);
        let count = aisles.len();
        for (i, aisle) in aisles.iter_mut().enumerate() {
            if aisle.exhausted {
                continue;
            }
            crate::progress::step("连接原料入口和回流供给", retry * count + i + 1, retries);
            let mut candidate = aisle.base.clone();
            let mut failure = crate::fabric::Conflict::default();
            match aisle.connect(&mut candidate, c, plan, phase, fresh, &mut failure) {
                Ok(rounds) => {
                    crate::progress::route(None);
                    *b = candidate;
                    return Ok(Some((aisle.layout.f.size(), rounds)));
                }
                Err(reason) => {
                    crate::progress::route(Some(&reason));
                    first.get_or_insert(reason);
                    aisle.reached_heat = matches!(failure, crate::fabric::Conflict::Unknown)
                        && !aisle.excluded.is_empty();
                    aisle.exhausted = history.repeated(&candidate, &aisle.layout, retry, failure)
                        || aisle.excluded.is_empty() && retry > 0;
                }
            }
        }
    }
    Err(first.unwrap())
}

impl Aisle {
    fn connect(
        &mut self,
        b: &mut Board,
        c: &Cycle<'_>,
        plan: &Plan,
        trial: usize,
        fresh: bool,
        failure: &mut crate::fabric::Conflict,
    ) -> Answer<usize> {
        let l = &self.layout;
        let taps = &self.taps;
        let mut local = BTreeSet::new();
        let excluded = if fresh {
            &mut local
        } else {
            &mut self.excluded
        };
        let f = &l.f;
        let size = f.size();
        let raw = feed(c.refining)?;
        let origin = P(0, f.mid - l.refine);
        let mut from = Pin::new(origin, E);
        let mut links = packing::fill(b, c, l, taps, trial, excluded)?;
        let per_tap = c.refining.runs_s * c.refining.inputs[raw];
        for (j, &to) in taps.iter().enumerate() {
            links.push(Link {
                from,
                to,
                item: raw.into(),
                rate: per_tap * (2 - j) as f64,
            });
            from = Pin::new(to.p, S);
        }
        ports(b, c, l, plan)?;
        if crate::heat::perimeter::preferred(c.job) {
            crate::heat::perimeter::reserve_face(b, size, false)?;
        }
        // Both coolant headers are already routed and balanced per bank. Their
        // taps stay outside the search for the remaining external supplies.
        let hot = b.pipes.remove(c.back).ok_or("未找到回流总管")?;
        let cold = b.pipes.remove(c.flow).ok_or("未找到冷却总管")?;
        b.reserved.extend(rect(P(l.trunk + 1, 0), size));
        let rounds = crate::heat::header_report(b, size, &links, c.job, trial, failure)?;
        b.pipes.insert(c.back.into(), hot);
        b.pipes.insert(c.flow.into(), cold);
        b.reserved.clear();
        if crate::heat::perimeter::preferred(c.job) {
            crate::heat::perimeter::reserve(b, size)?;
            crate::heat::perimeter::bridge(b)?;
        }
        Ok(rounds)
    }
}
