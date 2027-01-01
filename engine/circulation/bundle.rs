//! Two opposed delivery banks share a refinery, a beacon row for both
//! furnaces and a single fuel line. Local recycling takes half the fuel
//! directly, before the other half enters the line supplying the heaters.

use super::{rows::Frame, supply::attach, *};
use crate::fabric::Link;
use std::collections::BTreeSet;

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

fn heaters(b: &mut Board, c: &Cycle<'_>, l: &Layout, trial: usize) -> Answer<()> {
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
    if f.inlet_cooling && crate::heat::self_fueled::distributed(c.job, trial) {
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
    stops.extend([l.makeup - pickup, l.makeup + pickup, l.start, end]);
    supply::span(
        b,
        P(0, f.mid),
        &stops.into_iter().collect::<Vec<_>>(),
        trial,
    )?;
    let load = (rate * 0.625).min(cap / 2.);
    crate::recovery::install(b, P(end, f.mid), E, -1, k, load, c.job)?;
    crate::recovery::absorb(b, P(end + 1, f.mid), E, 1, k, load, c.job)?;
    start::bridge(b, f.mid)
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
    b.beacon(p(
        x + reach_radius(dimensions(&c.makeup.machine, E).0),
        dimensions(BEACON, N).1 / 2 + 1,
    ))?;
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
        if side < 0 {
            stops.push(f.first + l.product_pitch);
            supply::span(b, p(0, line), &stops, trial)?;
        } else {
            let corner = l.trunk - dimensions(BEACON, N).0 / 2 - 1;
            let offset = l.inner + 2 * l.product_pitch + contact(c.product) - line;
            stops.push(corner);
            supply::span(b, p(0, line), &stops, trial)?;
            b.belt(p(corner, line), outside)?;
            b.underground(
                p(corner, line + 1),
                p(corner, line + offset - 1),
                outside,
                1,
            )?;
            b.belt(p(corner, line + offset), E)?;
            let exit = f.first + contact(c.cooling) - 2;
            b.underground(p(corner + 1, line + offset), p(exit, line + offset), E, 1)?;
            for i in exit + 1..f.first + l.product_pitch {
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
        tube(b, p(trunk, row + 1), p(trunk, next - 1), away, c.back)?;
        row = next;
        b.pipe(p(trunk, row), c.back)?;
    }
    for i in trunk + 1..f.first - contact(c.cooling) + 1 {
        b.pipe(p(i, far), c.back)?;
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
    let Ok(candidates) = section::layouts(c, template) else {
        return Ok(None);
    };
    let l = &candidates[trial / 4 % candidates.len()];
    let f = &l.f;
    let size = f.size();
    start::reserve(b, f.mid, c.job)?;
    let mut taps = Vec::new();
    for s in [-1, 1] {
        strip::fold::product(b, c, f, l.inner, s)?;
        taps.push(bank(b, c, l, s, trial)?);
    }
    heaters(b, c, l, trial)?;
    let raw = feed(c.refining)?;
    let origin = P(0, f.mid - l.refine);
    b.port(origin, raw, false)?;
    // A failed header route rules out another attempt with the same fuel
    // machine anchors. Every retry starts before placing the supply pieces.
    let mut excluded = BTreeSet::new();
    let mut first = None;
    // The opening varies the entire bank before revisiting fuel anchors.
    let retries = if c.job.first_route.is_some() { 1 } else { 4 };
    for retry in 0..retries {
        let mut candidate = b.clone();
        match connect(
            &mut candidate,
            c,
            l,
            plan,
            trial.wrapping_add(retry),
            &taps,
            &mut excluded,
        ) {
            Ok(rounds) => {
                *b = candidate;
                return Ok(Some((size, rounds)));
            }
            Err(reason) => {
                first.get_or_insert(reason);
                if excluded.is_empty() && retry > 0 {
                    break;
                }
            }
        }
    }
    Err(first.unwrap())
}

fn connect(
    b: &mut Board,
    c: &Cycle<'_>,
    l: &Layout,
    plan: &Plan,
    trial: usize,
    taps: &[Pin],
    excluded: &mut BTreeSet<P>,
) -> Answer<usize> {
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
    // Both coolant headers are already routed and balanced per bank. Their
    // taps stay outside the search for the remaining external supplies.
    let hot = b.pipes.remove(c.back).ok_or("未找到回流总管")?;
    let cold = b.pipes.remove(c.flow).ok_or("未找到冷却总管")?;
    b.reserved.extend(rect(P(l.trunk + 1, 0), size));
    let rounds = crate::heat::negotiate_headers(b, size, &links, c.job, trial)?;
    b.pipes.insert(c.back.into(), hot);
    b.pipes.insert(c.flow.into(), cold);
    b.reserved.clear();
    Ok(rounds)
}
